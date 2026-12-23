use crate::support::*;

/// `responsesRawSSE` (`responses_raw_test.go:180`): the Responses SSE stream the fake upstream returns:
/// function_call tool call + text + terminal usage (input 110 including cached 100, output 7). The model in
/// response.completed is the upstream's real model name, for the pipeline to write back as the client's original name.
const RESPONSES_RAW_SSE: &str = r#"event: response.created
data: {"type":"response.created","response":{"id":"resp_1","object":"response","status":"in_progress","model":"k3-256k"}}

event: response.output_item.added
data: {"type":"response.output_item.added","output_index":0,"item":{"id":"fc_1","type":"function_call","name":"exec_command","arguments":"","call_id":"c1"}}

event: response.function_call_arguments.delta
data: {"type":"response.function_call_arguments.delta","item_id":"fc_1","delta":"{\"cmd\":\"ls\"}"}

event: response.output_item.done
data: {"type":"response.output_item.done","output_index":0,"item":{"id":"fc_1","type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"ls\"}","call_id":"c1"}}

event: response.output_text.delta
data: {"type":"response.output_text.delta","item_id":"m_1","delta":"done"}

event: response.completed
data: {"type":"response.completed","response":{"id":"resp_1","object":"response","status":"completed","model":"k3-256k","output":[],"usage":{"input_tokens":110,"input_tokens_details":{"cached_tokens":100},"output_tokens":7,"total_tokens":117}}}

"#;

const RESPONSES_RAW_NON_STREAM_JSON: &str = r#"{"id":"resp_9","object":"response","status":"completed","model":"k3-256k","output":[{"type":"message","content":[{"type":"output_text","text":"hi"}]}],"usage":{"input_tokens":55,"input_tokens_details":{"cached_tokens":50},"output_tokens":2}}"#;

#[test]
fn test_responses_api_path() {
    let cases: &[(&str, &str)] = &[
        ("https://api.kimi.com/coding", "/v1/responses"),
        ("https://api.kimi.com/coding/", "/v1/responses"),
        ("https://api.kimi.com/coding/v1", "/responses"),
        ("https://api.kimi.com/coding/v1/responses", ""),
        ("https://api.kimi.com/coding/v1/responses/", ""),
    ];
    for &(base, want) in cases {
        let got = p429_proxy::responses_api_path(base);
        assert_eq!(
            got, want,
            "responsesAPIPath({base:?})={got:?}, want {want:?}"
        );
    }
}

#[test]
fn test_match_passthrough_responses_route() {
    let c = Config {
        routes: vec![
            // Reserved name, must be skipped
            RouteRule {
                pattern: "fast_route".to_string(),
                url_response_api: "https://x.example.com".to_string(),
                ..Default::default()
            },
            // No url_response_api, no passthrough
            RouteRule {
                pattern: "k3*".to_string(),
                url: "https://a.example.com".to_string(),
                ..Default::default()
            },
            RouteRule {
                pattern: "k3-256k".to_string(),
                url: "https://b.example.com".to_string(),
                url_response_api: "https://b.example.com/coding".to_string(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let got = p429_translate::match_passthrough_responses_route(&c, "fast_route");
    assert!(
        got.is_none(),
        "fast_route 保留名不应命中透传, got {:?}",
        got
    );
    let got = p429_translate::match_passthrough_responses_route(&c, "k3-other");
    assert!(
        got.is_none(),
        "命中路由无 url_response_api 不应透传, got {:?}",
        got
    );
    let got = p429_translate::match_passthrough_responses_route(&c, "k3-256k");
    assert!(
        got.map_or(false, |r| r.url_response_api
            == "https://b.example.com/coding"),
        "k3-256k 应命中第二条路由的 url_response_api, got {:?}",
        got
    );
    let got = p429_translate::match_passthrough_responses_route(&c, "");
    assert!(got.is_none(), "空 model 不应命中, got {:?}", got);

    // Ordering: a wide wildcard listed first with the passthrough field intercepts a narrower wildcard (same rule as the handler's route loop).
    let c2 = Config {
        routes: vec![
            RouteRule {
                pattern: "k3*".to_string(),
                url_response_api: "https://wide.example.com".to_string(),
                ..Default::default()
            },
            RouteRule {
                pattern: "k3-256k".to_string(),
                url_response_api: "https://narrow.example.com".to_string(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let got = p429_translate::match_passthrough_responses_route(&c2, "k3-256k");
    assert!(
        got.map_or(false, |r| r.url_response_api == "https://wide.example.com"),
        "有序首个命中应截胡, got {:?}",
        got
    );
}

#[test]
fn test_parse_responses_stream_stats() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let stats = &rig.app.recorder.stats;
    let mut last = 0i64;
    let mut last_in = 0i64;
    let mut last_cr = 0i64;
    let mut last_cc = 0i64;
    let mut saw = false;

    // Non-terminal event (no usage): ignored, saw not set.
    parse_responses_stream_stats_go(
        stats,
        br#"data: {"type":"response.created","response":{"id":"r1","status":"in_progress"}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    parse_responses_stream_stats_go(
        stats,
        br#"data: {"type":"response.output_text.delta","delta":"hi"}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    let (in_tok, out_tok) = stats.with_inner(|s| (s.input_tokens, s.output_tokens));
    assert!(
        in_tok == 0 && out_tok == 0 && !saw,
        "非终局事件不应计数/置位: in={in_tok} out={out_tok} saw={saw}"
    );

    // Terminal response.completed: input 110 including cached 100 → fresh=10, cr=100, out=7.
    parse_responses_stream_stats_go(
        stats,
        br#"data: {"type":"response.completed","response":{"id":"r1","status":"completed","usage":{"input_tokens":110,"input_tokens_details":{"cached_tokens":100},"output_tokens":7,"total_tokens":117}}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    assert!(saw, "终局 usage 到达应置 sawDeltaUsage");
    let (in_tok, cr, out_tok) =
        stats.with_inner(|s| (s.input_tokens, s.cache_read, s.output_tokens));
    assert!(
        in_tok == 10 && cr == 100 && out_tok == 7,
        "拆分错误: in={in_tok}(want 10) cr={cr}(want 100) out={out_tok}(want 7)"
    );
    assert!(
        last_in == 10 && last_cr == 100 && last == 7,
        "追踪器: lastIn={last_in} lastCR={last_cr} last={last}"
    );

    // response.incomplete also counts (max_tokens truncation); the abnormal case of cache exceeding input clamps fresh to zero instead of going negative.
    // The same trackers get a second terminal event, also verifying "later overwrites earlier": this event has fresh=0 (50-80<0 clamped),
    // cr=80 — global in 10→0, cr 100→80.
    parse_responses_stream_stats_go(
        stats,
        br#"data: {"type":"response.incomplete","response":{"id":"r2","status":"incomplete","usage":{"input_tokens":50,"input_tokens_details":{"cached_tokens":80},"output_tokens":3}}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    let (in_tok, cr) = stats.with_inner(|s| (s.input_tokens, s.cache_read));
    assert!(
        in_tok == 0,
        "负 fresh 应归零: in={in_tok} want 0（fresh 0 覆盖 10，全局加 -10）"
    );
    assert!(cr == 80, "cr 后值覆盖: {cr} want 80（全局加 80-100=-20）");
}

#[test]
fn test_parse_responses_tool_name() {
    let cases: &[(&str, &str)] = &[
        (
            r#"data: {"type":"response.output_item.added","item":{"id":"fc1","type":"function_call","name":"exec_command","arguments":""}}"#,
            "exec_command",
        ),
        (
            r#"data: {"type":"response.output_item.added","item":{"id":"c1","type":"custom_tool_call","name":"apply_patch"}}"#,
            "apply_patch",
        ),
        (
            r#"data: {"type":"response.output_item.added","item":{"id":"ws1","type":"web_search_call","status":"in_progress"}}"#,
            "web_search",
        ),
        (
            r#"data: {"type":"response.output_item.added","item":{"id":"m1","type":"message","content":[]}}"#,
            "",
        ),
        // done doesn't count
        (
            r#"data: {"type":"response.output_item.done","item":{"id":"fc1","type":"function_call","name":"exec_command"}}"#,
            "",
        ),
        (
            r#"data: {"type":"response.output_text.delta","delta":"x"}"#,
            "",
        ),
        ("event: response.completed", ""),
    ];
    for &(line, want) in cases {
        let got = parse_responses_tool_name(line.as_bytes());
        assert_eq!(
            got, want,
            "parseResponsesToolName({line:?})={got:?}, want {want:?}"
        );
    }
}

#[test]
fn test_parse_non_stream_usage_responses() {
    let (input, cache_read, cache_creation, output, ok) = parse_non_stream_usage_go(
        br#"{"object":"response","usage":{"input_tokens":110,"input_tokens_details":{"cached_tokens":100},"output_tokens":7}}"#,
    );
    assert!(
        ok && input == 10 && cache_read == 100 && cache_creation == 0 && output == 7,
        "Responses 拆分: in={input} cr={cache_read} cc={cache_creation} out={output} ok={ok}, want 10/100/0/7/true"
    );
    // The Anthropic shape still goes through the original branch (no input_tokens_details).
    let (input, cache_read, cache_creation, output, ok) = parse_non_stream_usage_go(
        br#"{"usage":{"input_tokens":110,"cache_read_input_tokens":100,"cache_creation_input_tokens":2,"output_tokens":7}}"#,
    );
    assert!(
        ok && input == 110 && cache_read == 100 && cache_creation == 2 && output == 7,
        "Anthropic 分支: in={input} cr={cache_read} cc={cache_creation} out={output} ok={ok}, want 110/100/2/7/true"
    );
}

#[test]
fn test_write_sse_ping_raw_shape() {
    let rig = ProxyRig::new();
    let f_raw = rig.app.recorder.new_flight();
    f_raw.set_translated(TRANSLATED_RESPONSES_RAW);
    let mut out = Vec::new();
    test_internals::writeSSEPing(&mut out, Some(f_raw.as_ref()));
    assert_eq!(
        out,
        b": ping\n\n".to_vec(),
        "透传流 ping={:?}, want SSE 注释行",
        String::from_utf8_lossy(&out)
    );

    let f_tr = rig.app.recorder.new_flight();
    f_tr.set_translated(TRANSLATED_RESPONSES);
    let mut out2 = Vec::new();
    test_internals::writeSSEPing(&mut out2, Some(f_tr.as_ref()));
    let s2 = String::from_utf8_lossy(&out2).into_owned();
    assert!(
        s2.contains(r#""type":"ping""#),
        "翻译流 ping={s2:?}, want Anthropic ping 事件"
    );
}

#[test]
fn test_write_sse_error_raw_shape() {
    let rig = ProxyRig::new();
    let f_raw = rig.app.recorder.new_flight();
    f_raw.set_translated(TRANSLATED_RESPONSES_RAW);
    let mut out = Vec::new();
    test_internals::writeSSEError(&mut out, "upstream status 429", Some(f_raw.as_ref()));
    let s = String::from_utf8_lossy(&out).into_owned();
    assert!(
        s.starts_with("event: response.failed\n")
            && s.contains(r#""type":"response.failed""#)
            && s.contains("upstream status 429"),
        "透传流 error={s:?}, want response.failed 事件含消息"
    );
    // The data part must be legal JSON (containing response.error.message).
    let nl = s
        .find('\n')
        .expect("response.failed event must have a newline");
    let rest = &s[nl + 1..];
    let data = rest
        .strip_prefix("data:")
        .unwrap_or(rest)
        .trim()
        .to_string();
    let parsed: Result<JsonMap<String, Value>, _> = serde_json::from_str(&data);
    assert!(
        parsed.is_ok(),
        "response.failed data 非合法 JSON: {:?} ({data})",
        parsed.err()
    );

    let f_plain = rig.app.recorder.new_flight();
    let mut out2 = Vec::new();
    test_internals::writeSSEError(&mut out2, "x", Some(f_plain.as_ref()));
    let s2 = String::from_utf8_lossy(&out2).into_owned();
    assert!(
        s2.starts_with("event: error\n"),
        "Anthropic 流 error={s2:?}, want event: error"
    );
}

#[tokio::test]
async fn test_responses_raw_passthrough() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let mock = spawn_sync_upstream(|_req| MockResp::sse(RESPONSES_RAW_SSE)).await;

    rig.app.config.store(Config {
        // Must not be used once the passthrough route hits
        upstream: "http://default-upstream.invalid".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url: "http://anthropic-url.invalid".to_string(),
            api: "route-key".to_string(),
            model: "k3-256k".to_string(),
            url_response_api: format!("{}/coding", mock.base_url),
            ..Default::default()
        }],
        ..Default::default()
    });

    let proxy = serve_responses_lane(&rig.app).await;

    let req_body =
        r#"{"model":"k3-coding","instructions":"Be helpful.","input":"hi","stream":true}"#;
    let resp = http_post_json(&proxy.endpoint("/v1/responses"), req_body).await;
    assert_eq!(
        resp.status,
        200,
        "状态码 = {}（应 200），响应: {}",
        resp.status,
        resp.text()
    );

    let reqs = mock.requests_snapshot();
    assert!(!reqs.is_empty(), "upstream never received a request");
    let got = &reqs[reqs.len() - 1];
    let got_body = got.body.clone();

    // What the upstream receives should be the Responses original (only model rewritten by routing): no translation traces (no messages/system fields),
    // stream keeps the client's value (unlike the translation port, which forces true and converts to Anthropic).
    assert_eq!(
        got.path, "/coding/v1/responses",
        "上游路径={:?}, want /coding/v1/responses（base 补差额拼接）",
        got.path
    );
    assert_eq!(
        got.header("authorization"),
        "Bearer route-key",
        "Authorization={:?}, want Bearer route-key（路由 key 覆盖）",
        got.header("authorization")
    );
    let upstream_body: JsonMap<String, Value> = parse_body(&got_body);
    assert_eq!(
        upstream_body.get("model"),
        Some(&json!("k3-256k")),
        "上游 model={:?}, want 路由改写 k3-256k",
        upstream_body.get("model")
    );
    assert!(
        !upstream_body.contains_key("messages"),
        "透传不应翻译成 Anthropic（出现 messages 字段）: {}",
        String::from_utf8_lossy(&got_body)
    );
    assert!(
        upstream_body.get("instructions") == Some(&json!("Be helpful."))
            && upstream_body.get("input") == Some(&json!("hi")),
        "Responses 原文字段应原样透传: {}",
        String::from_utf8_lossy(&got_body)
    );

    // The client receives verbatim Responses SSE; the model in response.completed is written back to the client's original name.
    let s = resp.text();
    assert!(
        s.contains("response.completed") && s.contains("function_call_arguments.delta"),
        "客户端应收到 Responses SSE 原文: {s}"
    );
    assert!(
        s.contains(r#""model":"k3-coding""#),
        "响应 model 应回写客户端原名 k3-coding: {s}"
    );

    // Stats semantics: input 110 splits into fresh 10 + cached-hit 100, output 7.
    let (in_tok, cr, out_tok) = rig
        .app
        .recorder
        .stats
        .with_inner(|st| (st.input_tokens, st.cache_read, st.output_tokens));
    assert!(
        in_tok == 10 && cr == 100 && out_tok == 7,
        "聚合统计 in={in_tok} cr={cr} out={out_tok}, want 10/100/7"
    );

    // Finished archive: responses-raw flag, token split, tool tags, delivered (recorded as 200, not 499).
    let ok = wait_until(Duration::from_secs(5), || async {
        !rig.app.recorder.finished.snapshot().is_empty()
    })
    .await;
    let rows = rig.app.recorder.finished.snapshot();
    assert!(
        ok && !rows.is_empty(),
        "完成流列表为空（handler defer 应已归档本流）"
    );
    let ff = &rows[rows.len() - 1];
    assert_eq!(
        ff.translated, TRANSLATED_RESPONSES_RAW,
        "translated={:?}, want {:?}（网页 API 列显示 [Response]）",
        ff.translated, TRANSLATED_RESPONSES_RAW
    );
    assert!(
        ff.in_tokens == 10 && ff.cache_read == 100 && ff.out_tokens == 7,
        "完成流 token in={} cr={} out={}, want 10/100/7",
        ff.in_tokens,
        ff.cache_read,
        ff.out_tokens
    );
    assert_eq!(
        ff.tools, "[exec_command*1]",
        "工具标签={:?}, want [exec_command*1]（单次调用带参显 *1）",
        ff.tools
    );
    assert_eq!(
        ff.status, 200,
        "状态={}, want 200（response.completed 已标记 delivered，不应误记 499）",
        ff.status
    );
}

#[tokio::test]
async fn test_responses_raw_passthrough_non_stream() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let mock = spawn_sync_upstream(|_req| {
        MockResp::new(200, RESPONSES_RAW_NON_STREAM_JSON.as_bytes().to_vec())
            .with_header("Content-Type", "application/json")
    })
    .await;

    rig.app.config.store(Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url: "http://anthropic-url.invalid".to_string(),
            model: "k3-256k".to_string(),
            url_response_api: mock.base_url.clone(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let proxy = serve_responses_lane(&rig.app).await;

    let resp = http_post_json(
        &proxy.endpoint("/v1/responses"),
        r#"{"model":"k3-coding","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(
        resp.status,
        200,
        "状态码 = {}，响应: {}",
        resp.status,
        resp.text()
    );
    assert!(
        resp.text().contains(r#""object":"response""#),
        "客户端应拿到原样 Responses JSON: {}",
        resp.text()
    );
    let (in_tok, cr, out_tok) = rig
        .app
        .recorder
        .stats
        .with_inner(|st| (st.input_tokens, st.cache_read, st.output_tokens));
    assert!(
        in_tok == 5 && cr == 50 && out_tok == 2,
        "非流式聚合 in={in_tok} cr={cr} out={out_tok}, want 5/50/2"
    );
}

#[tokio::test]
async fn test_responses_raw_route_lost() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    // Precheck and the route loop read the same cfg, so no config swap can slip in between; equivalent verification path:
    // build an internal request carrying the responses-raw flag straight into the handler; the route loop sees a route without the field → 502.
    rig.app.config.store(Config {
        max_retries: 0,
        total_budget_s: 10.0,
        // No url_response_api
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url: "http://a.invalid".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let app = rig.app.clone();
    let next = main_next_handler(&app);
    let proxy = serve_custom_handler(&rig.app, move |mut req: ProxyRequest| {
        let next = next.clone();
        req.meta.translated = TranslatedKind::ResponsesRaw;
        async move { next(req).await }
    })
    .await;

    let resp = http_post_json(
        &proxy.endpoint("/v1/responses"),
        r#"{"model":"k3-coding","input":"hi"}"#,
    )
    .await;
    assert_eq!(
        resp.status,
        502,
        "状态码={}, want 502（路由丢失 url_response_api 应明说）: {}",
        resp.status,
        resp.text()
    );
}
