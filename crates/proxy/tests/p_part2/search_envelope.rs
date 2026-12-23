use crate::support::*;

const TOOL_CALL_ID_400: &str = r#"{"type":"error","error":{"type":"invalid_request_error","message":"tool_call_id srvtoolu_1 is not found"}}"#;

const DEEPSEEK_THINKING_MASK_BODY: &str = r#"{"type":"error","error":{"type":"invalid_request_error","message":"The `content[].thinking` in the thinking mode must be passed back to the API."}}"#;

// testSearchBlockPair builds a pair of real search blocks (server_tool_use with query + result block with encrypted_content).
fn test_search_block_pair() -> (
    serde_json::Map<String, Value>,
    serde_json::Map<String, Value>,
) {
    let use_blk = serde_json::json!({
        "type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search",
        "input": {"query": "测试查询"},
    });
    let res_blk = serde_json::json!({
        "type": "web_search_tool_result", "tool_use_id": "srvtoolu_1",
        "content": [{
            "type": "web_search_result", "title": "测试结果",
            "url": "https://example.com/a", "encrypted_content": "ENC_BLOB_123",
        }],
    });
    (
        use_blk.as_object().expect("use block").clone(),
        res_blk.as_object().expect("res block").clone(),
    )
}

fn responses_req_body(model: &str, conv_id: &str, enc: &str) -> String {
    let mut b = String::new();
    b.push_str("{\"model\":\"");
    b.push_str(model);
    b.push_str("\",\"prompt_cache_key\":\"");
    b.push_str(conv_id);
    b.push_str("\",\"input\":[{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"input_text\",\"text\":\"搜下X\"}]},{\"type\":\"reasoning\",\"encrypted_content\":\"");
    b.push_str(enc);
    b.push_str("\"},{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"input_text\",\"text\":\"追问\"}]}]}");
    b
}

async fn do_responses_req(proxy: &RunningServer, model: &str, conv_id: &str, enc: &str) -> RespOut {
    let body = responses_req_body(model, conv_id, enc);
    http_client_call(
        "POST",
        &proxy.endpoint("/v1/responses"),
        &[
            ("Content-Type", "application/json"),
            ("Authorization", "sk-test"),
        ],
        body.as_bytes(),
    )
    .await
}

fn cutoff_unix(rig: &ProxyRig, conv_id: &str) -> Option<i64> {
    rig.app
        .translate
        .search_cutoff_for(conv_id)
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
}

async fn wait_last_stripped(rig: &ProxyRig, want_rows: usize) -> i32 {
    let ok = wait_until(Duration::from_secs(5), || async {
        rig.app.recorder.finished.snapshot().len() >= want_rows
    })
    .await;
    let rows = rig.app.recorder.finished.snapshot();
    assert!(
        ok,
        "finished rows {}/{} were not archived",
        rows.len(),
        want_rows
    );
    rows.last().expect("finished row").search_stripped
}

// TestSearchEnvelopeFailSoftRetry end-to-end fail-soft: a request carrying a replayed search block, the upstream first
// 400s with tool_call_id (registry doesn't recognize the old id) → the proxy strips blocks and retries immediately → the client gets 200,
// and the second upstream request body contains no search blocks.
#[tokio::test]
async fn test_search_envelope_fail_soft_retry() {
    let raw_bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let rb = raw_bodies.clone();
    let mock = spawn_sync_upstream(move |req: MockReq| {
        let body = req.body_str();
        let first = {
            let mut v = rb.lock();
            v.push(body);
            v.len() == 1
        };
        if first {
            MockResp::json(400, TOOL_CALL_ID_400)
        } else {
            MockResp::sse(&test_sse_all_blocks())
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    rig.reset_stats();
    let proxy = serve_handler(&rig.app).await;

    let req_body = concat!(
        r#"{"model":"k3-256k","stream":true,"messages":["#,
        r#"{"role":"user","content":[{"type":"text","text":"搜下X"}]},"#,
        r#"{"role":"assistant","content":["#,
        r#"{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search","input":{"query":"X"}},"#,
        r#"{"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[{"type":"web_search_result","title":"t","url":"https://a.cn","encrypted_content":"ENC"}]}]},"#,
        r#"{"role":"user","content":[{"type":"text","text":"追问"}]}]}"#,
    );
    let resp = http_post_json(&proxy.endpoint("/v1/messages"), req_body).await;

    // The 400 isn't passed to the client: the fail-soft retry succeeds with 200.
    assert_eq!(
        resp.status,
        200,
        "客户端状态码={}, want 200（fail-soft 应兜底）: {}",
        resp.status,
        resp.text()
    );
    // The upstream receives exactly 2 requests: the first with search blocks, the retry stripped bare.
    let bodies = raw_bodies.lock().clone();
    assert_eq!(bodies.len(), 2, "上游请求数={}, want 2", bodies.len());
    assert!(
        bodies[0].contains("server_tool_use"),
        "首次请求应带搜索块: {}",
        bodies[0]
    );
    assert!(
        !bodies[1].contains("server_tool_use") && !bodies[1].contains("web_search_tool_result"),
        "重试请求应剥光搜索块: {}",
        bodies[1]
    );
    assert!(
        bodies[1].contains("搜下X") && bodies[1].contains("追问"),
        "重试请求丢了正文: {}",
        bodies[1]
    );

    // [剥N] counting: the finished archive should record 2 400-fallback strips (stu+result each count 1).
    let ok = wait_until(Duration::from_secs(5), || async {
        !rig.app.recorder.finished.snapshot().is_empty()
    })
    .await;
    assert!(ok, "finished stream was not archived");
    let ff = rig
        .app
        .recorder
        .finished
        .snapshot()
        .last()
        .cloned()
        .expect("finished row");
    assert_eq!(
        ff.search_stripped, 2,
        "完成流剥块计数={}, want 2（400 兜底剥 stu+result）",
        ff.search_stripped
    );
}

// TestSearchEnvelopeCutoffLearning end-to-end: the Responses port replays an envelope → upstream 400
// tool_call_id → fallback stripping retries and learns the conversation watermark; same-conversation envelopes older than or exactly at the watermark get
// watermark-stripped directly next turn (upstream 200 on first shot, no search blocks, no 400), envelopes newer than the watermark restore as usual.
// [剥N] counting includes both watermark strips and 400-fallback strips.
#[tokio::test]
async fn test_search_envelope_cutoff_learning() {
    let raw_bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let rb = raw_bodies.clone();
    let mock = spawn_sync_upstream(move |req: MockReq| {
        let body = req.body_str();
        let first = {
            let mut v = rb.lock();
            v.push(body);
            v.len() == 1
        };
        if first {
            MockResp::json(400, TOOL_CALL_ID_400)
        } else {
            MockResp::sse(&test_sse_all_blocks())
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    rig.reset_stats();
    let proxy = serve_responses_lane(&rig.app).await;

    let tri = p429_translate::new_search_triple(&mock.base_url, "k3-256k", "sk-test");
    let (use_blk, res_blk) = test_search_block_pair();
    // A per-run conversation id keeps the watermark table hermetic without reaching into translate's test hooks.
    let conv_id = format!("cutoff-learn-{}", unix_nanos_now());

    // First round: a new envelope restores upstream → upstream 400 → fallback strips 2 blocks, retry 200, watermark set to the envelope's sealing moment.
    let t0 = unix_secs_now();
    let enc = p429_translate::encode_search_envelope_at(&tri, &use_blk, &res_blk, t0);
    let resp = do_responses_req(&proxy, "k3-256k", &conv_id, &enc).await;
    assert_eq!(
        resp.status,
        200,
        "客户端状态码={}, want 200: {}",
        resp.status,
        resp.text()
    );
    {
        let b = raw_bodies.lock().clone();
        assert_eq!(
            b.len(),
            2,
            "第一轮上游请求数={}, want 2（400+兜底重试）",
            b.len()
        );
        assert!(
            b[0].contains("server_tool_use") && !b[1].contains("server_tool_use"),
            "第一轮：首发应带搜索块、重试应剥光: {} / {}",
            b[0],
            b[1]
        );
    }
    let n = wait_last_stripped(&rig, 1).await;
    assert_eq!(n, 2, "第一轮剥块计数={}, want 2（400 兜底）", n);
    assert_eq!(
        cutoff_unix(&rig, &conv_id),
        Some(t0),
        "对话水位={:?}, want 封入时刻 {}",
        cutoff_unix(&rig, &conv_id),
        t0
    );

    // Second round: an older envelope from the same conversation → watermark-stripped directly; upstream 200 on first shot with no search blocks (zero 400s).
    let enc = p429_translate::encode_search_envelope_at(&tri, &use_blk, &res_blk, t0 - 60);
    let resp = do_responses_req(&proxy, "k3-256k", &conv_id, &enc).await;
    assert_eq!(
        resp.status,
        200,
        "客户端状态码={}, want 200: {}",
        resp.status,
        resp.text()
    );
    {
        let b = raw_bodies.lock().clone();
        assert_eq!(
            b.len(),
            3,
            "第二轮后上游请求数={}, want 3（水位剥不撞 400）",
            b.len()
        );
        assert!(
            !b[2].contains("server_tool_use") && !b[2].contains("web_search_tool_result"),
            "第二轮：水位剥后不应带搜索块上行: {}",
            b[2]
        );
    }
    let n = wait_last_stripped(&rig, 2).await;
    assert_eq!(n, 2, "第二轮剥块计数={}, want 2（水位剥）", n);

    // Equal-to-watermark round: an envelope sealed exactly at the watermark → watermark-stripped the same (same-age ones are certainly dead; no 400 hit).
    let enc = p429_translate::encode_search_envelope_at(&tri, &use_blk, &res_blk, t0);
    let resp = do_responses_req(&proxy, "k3-256k", &conv_id, &enc).await;
    assert_eq!(
        resp.status,
        200,
        "客户端状态码={}, want 200: {}",
        resp.status,
        resp.text()
    );
    {
        let b = raw_bodies.lock().clone();
        assert_eq!(
            b.len(),
            4,
            "等于水位轮后上游请求数={}, want 4（水位剥不撞 400）",
            b.len()
        );
        assert!(
            !b[3].contains("server_tool_use") && !b[3].contains("web_search_tool_result"),
            "等于水位轮：水位剥后不应带搜索块上行: {}",
            b[3]
        );
    }
    let n = wait_last_stripped(&rig, 3).await;
    assert_eq!(n, 2, "等于水位轮剥块计数={}, want 2（水位剥）", n);

    // Third round: an envelope newer than the watermark → restored as usual (search blocks go upstream; the mock already returns 200, no more stripping).
    let enc = p429_translate::encode_search_envelope_at(&tri, &use_blk, &res_blk, t0 + 60);
    let resp = do_responses_req(&proxy, "k3-256k", &conv_id, &enc).await;
    assert_eq!(
        resp.status,
        200,
        "客户端状态码={}, want 200: {}",
        resp.status,
        resp.text()
    );
    {
        let b = raw_bodies.lock().clone();
        assert_eq!(b.len(), 5, "第三轮后上游请求数={}, want 5", b.len());
        assert!(
            b[4].contains("server_tool_use"),
            "第三轮：新于水位的信封应还原上行: {}",
            b[4]
        );
    }
    let n = wait_last_stripped(&rig, 4).await;
    assert_eq!(n, 0, "第三轮剥块计数={}, want 0（还原被上游收下）", n);
}

// TestSearchEnvelopeThinkingMaskFailSoft: a passthrough request carries Anthropic search blocks, the upstream 400s with
// DeepSeek's thinking-mask wording instead of Kimi's tool_call_id → the same fail-soft fires: blocks stripped, retry, client 200.
#[tokio::test]
async fn test_search_envelope_thinking_mask_fail_soft() {
    let raw_bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let rb = raw_bodies.clone();
    let mock = spawn_sync_upstream(move |req: MockReq| {
        let body = req.body_str();
        let first = {
            let mut v = rb.lock();
            v.push(body);
            v.len() == 1
        };
        if first {
            MockResp::json(400, DEEPSEEK_THINKING_MASK_BODY)
        } else {
            MockResp::sse(&test_sse_all_blocks())
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    rig.reset_stats();
    let proxy = serve_handler(&rig.app).await;

    let req_body = concat!(
        r#"{"model":"deepseek-flash","stream":true,"thinking":{"type":"adaptive"},"messages":["#,
        r#"{"role":"user","content":[{"type":"text","text":"搜下X"}]},"#,
        r#"{"role":"assistant","content":["#,
        r#"{"type":"thinking","thinking":"Let me search.","signature":"1e94f341-772c-4081-8738-757f77937915"},"#,
        r#"{"type":"server_tool_use","id":"call_00_x","name":"web_search","input":{"query":"X"}},"#,
        r#"{"type":"web_search_tool_result","tool_use_id":"call_00_x","content":[{"type":"web_search_result","title":"t","url":"https://a.cn"}]}]},"#,
        r#"{"role":"user","content":[{"type":"text","text":"追问"}]}]}"#,
    );
    let resp = http_post_json(&proxy.endpoint("/v1/messages"), req_body).await;

    assert_eq!(
        resp.status,
        200,
        "客户端状态码={}, want 200（thinking 签名兜底应剥块重试）: {}",
        resp.status,
        resp.text()
    );
    let bodies = raw_bodies.lock().clone();
    assert_eq!(bodies.len(), 2, "上游请求数={}, want 2", bodies.len());
    assert!(
        !bodies[1].contains("server_tool_use") && !bodies[1].contains("web_search_tool_result"),
        "重试请求应剥光搜索块: {}",
        bodies[1]
    );
    assert!(
        bodies[1].contains(r#""type":"thinking""#) && bodies[1].contains("追问"),
        "重试请求应保留 thinking 与正文: {}",
        bodies[1]
    );
}

// TestSearchEnvelopeThinkingMaskWatermark: the Responses port restores an envelope, the upstream 400s with the thinking-mask
// wording, the stripped retry succeeds → the watermark is learned at the clean head and later older envelopes are
// watermark-stripped without another 400.
#[tokio::test]
async fn test_search_envelope_thinking_mask_watermark() {
    let raw_bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let rb = raw_bodies.clone();
    let mock = spawn_sync_upstream(move |req: MockReq| {
        let body = req.body_str();
        let first = {
            let mut v = rb.lock();
            v.push(body);
            v.len() == 1
        };
        if first {
            MockResp::json(400, DEEPSEEK_THINKING_MASK_BODY)
        } else {
            MockResp::sse(&test_sse_all_blocks())
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    rig.reset_stats();
    let proxy = serve_responses_lane(&rig.app).await;

    let tri = p429_translate::new_search_triple(&mock.base_url, "deepseek-flash", "sk-test");
    let (use_blk, res_blk) = test_search_block_pair();
    let conv_id = format!("thinking-mask-water-{}", unix_nanos_now());

    let t0 = unix_secs_now();
    let enc = p429_translate::encode_search_envelope_at(&tri, &use_blk, &res_blk, t0);
    let resp = do_responses_req(&proxy, "deepseek-flash", &conv_id, &enc).await;
    assert_eq!(
        resp.status, 200,
        "第一轮状态码={}, want 200（剥块重试应兜底）",
        resp.status
    );
    {
        let b = raw_bodies.lock().clone();
        assert_eq!(b.len(), 2, "第一轮上游请求数={}, want 2", b.len());
    }
    assert_eq!(
        cutoff_unix(&rig, &conv_id),
        Some(t0),
        "对话水位={:?}, want 剥块重试成功后的封入时刻 {}",
        cutoff_unix(&rig, &conv_id),
        t0
    );

    let enc = p429_translate::encode_search_envelope_at(&tri, &use_blk, &res_blk, t0 - 60);
    let resp = do_responses_req(&proxy, "deepseek-flash", &conv_id, &enc).await;
    assert_eq!(resp.status, 200, "第二轮状态码={}, want 200", resp.status);
    let b = raw_bodies.lock().clone();
    assert_eq!(
        b.len(),
        3,
        "第二轮后上游请求数={}, want 3（水位剥不撞 400）",
        b.len()
    );
    assert!(
        !b[2].contains("server_tool_use"),
        "第二轮：水位剥后不应带搜索块上行: {}",
        b[2]
    );
}

// TestSearchEnvelopeThinkingMaskNoWatermark: the upstream keeps returning the thinking-mask 400 even after the strip
// (the error really was about a missing thinking block) → the client sees the error and no watermark is learned,
// so a later turn still attempts the restore instead of permanently degrading the conversation.
#[tokio::test]
async fn test_search_envelope_thinking_mask_no_watermark() {
    let raw_bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let rb = raw_bodies.clone();
    let mock = spawn_sync_upstream(move |req: MockReq| {
        rb.lock().push(req.body_str());
        MockResp::json(400, DEEPSEEK_THINKING_MASK_BODY)
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    rig.reset_stats();
    let proxy = serve_responses_lane(&rig.app).await;

    let tri = p429_translate::new_search_triple(&mock.base_url, "deepseek-flash", "sk-test");
    let (use_blk, res_blk) = test_search_block_pair();
    let conv_id = format!("thinking-mask-nowater-{}", unix_nanos_now());
    let enc = p429_translate::encode_search_envelope_at(&tri, &use_blk, &res_blk, unix_secs_now());
    let resp = do_responses_req(&proxy, "deepseek-flash", &conv_id, &enc).await;

    assert_eq!(
        resp.status, 400,
        "客户端状态码={}, want 400（剥块没修好，错误应透传）",
        resp.status
    );
    let b = raw_bodies.lock().clone();
    assert_eq!(
        b.len(),
        2,
        "上游请求数={}, want 2（首发+剥块重试）",
        b.len()
    );
    assert!(
        rig.app.translate.search_cutoff_for(&conv_id).is_none(),
        "对话水位={:?}, want 零值（剥块没修好不得学习水位）",
        rig.app.translate.search_cutoff_for(&conv_id)
    );
}

// TestSearchEnvelopeThinkingMaskN2LRescueNoWatermark: the stripped retry is rejected with the same thinking-mask 400
// (the strip did not fix the request), then the n2l fallback disables thinking and that retry succeeds. The success is
// attributable to the n2l retreat, not the strip, so the pending watermark must be dropped, not learned - otherwise
// this conversation's future envelopes would be silently stripped for a cause that was never the search registry.
#[tokio::test]
async fn test_search_envelope_thinking_mask_n2l_rescue_no_watermark() {
    let raw_bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let rb = raw_bodies.clone();
    let mock = spawn_sync_upstream(move |req: MockReq| {
        let body = req.body_str();
        let n = {
            let mut v = rb.lock();
            v.push(body);
            v.len()
        };
        if n <= 2 {
            MockResp::json(400, DEEPSEEK_THINKING_MASK_BODY)
        } else {
            MockResp::sse(&test_sse_all_blocks())
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    rig.reset_stats();

    let conv_id = format!("thinking-mask-n2l-{}", unix_nanos_now());
    let restored = SystemTime::now()
        .checked_sub(Duration::from_secs(90))
        .expect("restored timestamp");
    // The Responses translation port hands these down via ctx; a native-port request with the same values
    // exercises the shared forwarding loop (strip → rejected again → n2l retreat → clean head).
    let next = main_next_handler(&rig.app);
    let conv_id_w = conv_id.clone();
    let proxy = serve_custom_handler(&rig.app, move |mut req: ProxyRequest| {
        let next = next.clone();
        let conv_id_w = conv_id_w.clone();
        async move {
            req.meta.n2l = N2LMode::TryOn;
            req.meta.search_replay = Some(SearchReplayCtx {
                conv_id: conv_id_w,
                proactive_cutoff: 0,
                restored: vec![restored],
            });
            next(req).await
        }
    })
    .await;

    let req_body = concat!(
        r#"{"model":"deepseek-flash","stream":true,"max_tokens":4096,"thinking":{"type":"enabled","budget_tokens":2048},"messages":["#,
        r#"{"role":"user","content":[{"type":"text","text":"搜下X"}]},"#,
        r#"{"role":"assistant","content":["#,
        r#"{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search","input":{"query":"X"}},"#,
        r#"{"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[{"type":"web_search_result","title":"t","url":"https://a.cn","encrypted_content":"ENC"}]}]},"#,
        r#"{"role":"user","content":[{"type":"text","text":"追问"}]}]}"#,
    );
    let resp = http_post_json(&proxy.endpoint("/v1/messages"), req_body).await;

    assert_eq!(
        resp.status,
        200,
        "客户端状态码={}, want 200（n2l 兜底应救活）: {}",
        resp.status,
        resp.text()
    );
    let b = raw_bodies.lock().clone();
    assert_eq!(
        b.len(),
        3,
        "上游请求数={}, want 3（首发+剥块重试+n2l 重试）",
        b.len()
    );
    assert!(
        !b[1].contains("server_tool_use"),
        "第二次请求应剥光搜索块: {}",
        b[1]
    );
    assert!(
        b[2].contains("disabled") && b[2].contains("thinking"),
        "第三次请求应携带 thinking disabled: {}",
        b[2]
    );
    assert!(
        rig.app.translate.search_cutoff_for(&conv_id).is_none(),
        "对话水位={:?}, want 零值（n2l 救活的成功不得归因于剥块）",
        rig.app.translate.search_cutoff_for(&conv_id)
    );
}
