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
    if let Ok(obj) = parsed {
        let v = Value::Object(obj);
        assert_eq!(
            v["response"]["error"]["code"], "rate_limit_exceeded",
            "429 response.failed error.code 必须用 OpenAI 词表 rate_limit_exceeded: {data}"
        );
    }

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

#[test]
fn test_responses_reasoning_effort_pure_helpers() {
    use p429_proxy::{
        force_responses_reasoning_effort, responses_reasoning_effort_word,
        responses_reasoning_label,
    };

    assert_eq!(responses_reasoning_effort_word("low"), "low");
    assert_eq!(responses_reasoning_effort_word("mid"), "medium");
    assert_eq!(responses_reasoning_effort_word("high"), "high");
    assert_eq!(responses_reasoning_effort_word("max"), "xhigh");
    assert_eq!(responses_reasoning_effort_word(""), "");
    assert_eq!(responses_reasoning_effort_word("bogus"), "");

    let body = br#"{"model":"k3","reasoning":{"effort":"low","summary":"auto"},"input":"hi"}"#;
    let (nb, level, changed) = force_responses_reasoning_effort(body, "max");
    assert!(changed && level == "xhigh");
    let v: Value = serde_json::from_slice(&nb).unwrap();
    assert_eq!(v["reasoning"]["effort"], json!("xhigh"));
    assert_eq!(v["reasoning"]["summary"], json!("auto"));
    assert_eq!(v["input"], json!("hi"));
    assert!(!v.as_object().unwrap().contains_key("thinking"));
    assert!(!v.as_object().unwrap().contains_key("output_config"));

    let same_body = br#"{"model":"k3","reasoning":{"effort":"medium"}}"#;
    let (nb_same, lvl_same, ch_same) = force_responses_reasoning_effort(same_body, "mid");
    assert!(!ch_same && lvl_same == "medium" && nb_same == same_body);

    let no_r = br#"{"model":"k3","input":"hi"}"#;
    let (nb_nr, lvl_nr, ch_nr) = force_responses_reasoning_effort(no_r, "high");
    assert!(ch_nr && lvl_nr == "high");
    let v_nr: Value = serde_json::from_slice(&nb_nr).unwrap();
    assert_eq!(v_nr["reasoning"]["effort"], json!("high"));

    let null_r = br#"{"model":"k3","reasoning":null}"#;
    let (nb_null, _, ch_null) = force_responses_reasoning_effort(null_r, "low");
    assert!(ch_null);
    let v_null: Value = serde_json::from_slice(&nb_null).unwrap();
    assert_eq!(v_null["reasoning"]["effort"], json!("low"));

    for off in ["none", "off", "disabled"] {
        let b = format!(r#"{{"reasoning":{{"effort":"{off}"}}}}"#);
        let (nb_off, lvl_off, ch_off) = force_responses_reasoning_effort(b.as_bytes(), "max");
        assert!(!ch_off && lvl_off.is_empty() && nb_off == b.as_bytes());
    }

    assert_eq!(responses_reasoning_label(no_r), "");
    assert_eq!(responses_reasoning_label(body), "low");
    assert_eq!(
        responses_reasoning_label(br#"{"reasoning":{"effort":"none"}}"#),
        "关"
    );
}

#[test]
fn test_responses_reasoning_fallback_ladder_pure() {
    use p429_proxy::next_responses_reasoning_fallback;

    let head = br#"{"error":{"message":"Unsupported value for reasoning.effort","param":"reasoning.effort"}}"#;
    let orig: Option<Vec<u8>> = Some(br#"{"effort":"xhigh","summary":"auto"}"#.to_vec());

    let mut stage: u8 = 0;
    let b0 = br#"{"model":"m","reasoning":{"effort":"xhigh","summary":"auto"}}"#;
    let (b1, l1) = next_responses_reasoning_fallback(b0, orig.as_deref(), head, 400, &mut stage)
        .expect("stage 1 drops summary");
    assert!(l1.contains("summary"), "label={l1}");
    assert_eq!(stage, 2);
    let v1: Value = serde_json::from_slice(&b1).unwrap();
    assert_eq!(v1["reasoning"]["effort"], json!("xhigh"));
    assert!(v1["reasoning"].get("summary").is_none());

    let (b2, l2) = next_responses_reasoning_fallback(&b1, orig.as_deref(), head, 400, &mut stage)
        .expect("stage 2 downshifts xhigh");
    assert!(l2.contains("high"), "label={l2}");
    assert_eq!(stage, 3);
    let v2: Value = serde_json::from_slice(&b2).unwrap();
    assert_eq!(v2["reasoning"]["effort"], json!("high"));

    let (b3, _l3) = next_responses_reasoning_fallback(&b2, orig.as_deref(), head, 400, &mut stage)
        .expect("stage 3 drops effort");
    assert_eq!(stage, 4);
    let v3: Value = serde_json::from_slice(&b3).unwrap();
    assert!(
        v3.get("reasoning").is_none(),
        "empty reasoning object must be removed: {v3}"
    );

    let none_next = next_responses_reasoning_fallback(&b3, orig.as_deref(), head, 400, &mut stage);
    assert!(
        none_next.is_none(),
        "ladder exhausted after reasoning removed"
    );
    assert_eq!(stage, 5);

    let mut s0: u8 = 0;
    let pinned = br#"{"model":"m","reasoning":{"effort":"xhigh"}}"#;
    let orig_low: Option<Vec<u8>> = Some(br#"{"effort":"low"}"#.to_vec());
    let (rb, _) =
        next_responses_reasoning_fallback(pinned, orig_low.as_deref(), head, 400, &mut s0)
            .expect("stage 0 reverts override");
    let rv: Value = serde_json::from_slice(&rb).unwrap();
    assert_eq!(rv["reasoning"]["effort"], json!("low"));

    let mut ns: u8 = 0;
    let non_reasoning_head = br#"{"error":{"message":"Invalid input length","param":"input"}}"#;
    assert!(next_responses_reasoning_fallback(
        b0,
        orig.as_deref(),
        non_reasoning_head,
        400,
        &mut ns
    )
    .is_none());
    assert_eq!(ns, 0, "unrelated 400 must not consume ladder stages");
    assert!(next_responses_reasoning_fallback(b0, orig.as_deref(), head, 429, &mut ns).is_none());
}

#[tokio::test]
async fn test_responses_raw_route_priority_and_effort_pin() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let mock_raw = spawn_sync_upstream(|_req| MockResp::sse(RESPONSES_RAW_SSE)).await;
    let mock_other = spawn_sync_upstream(|_req| MockResp::sse(RESPONSES_RAW_SSE)).await;

    rig.app.config.store(Config {
        upstream: format!("{}/default", mock_other.base_url),
        max_retries: 0,
        total_budget_s: 10.0,
        classifier_route: Some(ClassifierRoute {
            url: format!("{}/cls", mock_other.base_url),
            api: "cls-key".to_string(),
            model: "cls-model".to_string(),
            classifier_thinking: "low".to_string(),
            ..Default::default()
        }),
        fast_route: Some(FastRoute {
            url: format!("{}/fast", mock_other.base_url),
            api: "fast-key".to_string(),
            model: "fast-model".to_string(),
            ..Default::default()
        }),
        routes: vec![
            RouteRule {
                pattern: "k3*".to_string(),
                url: format!("{}/anth", mock_other.base_url),
                model: "wrong-model".to_string(),
                ..Default::default()
            },
            RouteRule {
                pattern: "k3-coding".to_string(),
                url: format!("{}/anth2", mock_other.base_url),
                url_response_api: format!("{}/coding", mock_raw.base_url),
                api: "raw-key".to_string(),
                model: "upstream-raw-model".to_string(),
                effort: "max".to_string(),
                ..Default::default()
            },
        ],
        ..Default::default()
    });

    let proxy = serve_responses_router(&rig.app).await;
    let req_body = r#"{"model":"k3-coding","instructions":"Be helpful.","input":"hi","stream":true,"speed":"fast","reasoning":{"effort":"low","summary":"auto"}}"#;
    let resp = http_post_json(&proxy.endpoint("/v1/responses"), req_body).await;
    assert_eq!(resp.status, 200, "resp: {}", resp.text());
    assert!(
        resp.text().contains(r#""model":"k3-coding""#),
        "model write-back missing: {}",
        resp.text()
    );

    assert!(
        mock_other.requests_snapshot().is_empty(),
        "classifier/fast/default upstream must not receive responses-raw requests, got {}",
        mock_other.requests_snapshot().len()
    );
    let reqs = mock_raw.requests_snapshot();
    assert_eq!(
        reqs.len(),
        1,
        "passthrough route must receive exactly 1 request"
    );
    assert_eq!(reqs[0].path, "/coding/v1/responses");
    assert_eq!(reqs[0].header("authorization"), "Bearer raw-key");
    let body: Value = serde_json::from_slice(&reqs[0].body).unwrap();
    assert_eq!(body["model"], json!("upstream-raw-model"));
    assert_eq!(body["reasoning"]["effort"], json!("xhigh"));
    assert_eq!(body["reasoning"]["summary"], json!("auto"));
    assert_eq!(
        body["speed"],
        json!("fast"),
        "fast_route remove_speed_field must not touch responses-raw"
    );
    assert!(body.get("thinking").is_none());
    assert!(body.get("output_config").is_none());
    assert!(body.get("reasoning_effort").is_none());

    let ok = wait_until(Duration::from_secs(5), || async {
        !rig.app.recorder.finished.snapshot().is_empty()
    })
    .await;
    assert!(ok);
    let rows = rig.app.recorder.finished.snapshot();
    let ff = &rows[rows.len() - 1];
    assert_eq!(ff.translated, TRANSLATED_RESPONSES_RAW);
    assert_eq!(ff.think, "xhigh");
    assert_eq!(ff.think_from, "low");
    assert_eq!(ff.think_to, "xhigh");
}

#[tokio::test]
async fn test_responses_raw_internal_classifier_body_untouched() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let mock_raw = spawn_sync_upstream(|_req| MockResp::sse(RESPONSES_RAW_SSE)).await;
    let mock_cls = spawn_sync_upstream(|_req| MockResp::sse(RESPONSES_RAW_SSE)).await;

    rig.app.config.store(Config {
        max_retries: 0,
        total_budget_s: 10.0,
        classifier_route: Some(ClassifierRoute {
            url: mock_cls.base_url.clone(),
            model: "cls-model".to_string(),
            classifier_thinking: "low".to_string(),
            ..Default::default()
        }),
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url_response_api: mock_raw.base_url.clone(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let next = main_next_handler(&rig.app);
    let proxy = serve_custom_handler(&rig.app, move |mut req: ProxyRequest| {
        let next = next.clone();
        req.meta.translated = TranslatedKind::ResponsesRaw;
        async move { next(req).await }
    })
    .await;

    let req_body = r#"{"model":"k3-coding","system":"You are a security monitor","messages":[{"role":"user","content":"hi"}],"reasoning":{"effort":"high"},"thinking":{"type":"adaptive"},"stream":true}"#;
    let resp = http_post_json(&proxy.endpoint("/v1/responses"), req_body).await;
    assert_eq!(resp.status, 200, "resp: {}", resp.text());
    assert!(mock_cls.requests_snapshot().is_empty());
    let bodies = mock_raw.bodies();
    assert_eq!(bodies.len(), 1);
    let body: Value = serde_json::from_slice(&bodies[0]).unwrap();
    assert_eq!(
        body["reasoning"]["effort"],
        json!("high"),
        "classifier rewrite must not delete reasoning on responses-raw"
    );
    assert!(body.get("reasoning_effort").is_none());
}

#[tokio::test]
async fn test_responses_raw_reasoning_400_fallback_ladder_success() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let mock = spawn_sync_upstream(|req| {
        let v = req.json().unwrap_or(Value::Null);
        let r = v.get("reasoning").and_then(|r| r.as_object());
        let eff = r
            .and_then(|r| r.get("effort"))
            .and_then(|e| e.as_str())
            .unwrap_or("");
        let has_summary = r.map(|m| m.contains_key("summary")).unwrap_or(false);
        if has_summary || eff == "xhigh" {
            return MockResp::json(
                400,
                r#"{"error":{"message":"Unsupported value for reasoning.effort or reasoning.summary","type":"invalid_request_error","param":"reasoning.effort"}}"#,
            );
        }
        MockResp::sse(RESPONSES_RAW_SSE)
    })
    .await;

    rig.app.config.store(Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            model: "k3-256k".to_string(),
            url_response_api: mock.base_url.clone(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let proxy = serve_responses_router(&rig.app).await;
    let resp = http_post_json(
        &proxy.endpoint("/v1/responses"),
        r#"{"model":"k3-coding","input":"hi","stream":true,"reasoning":{"effort":"xhigh","summary":"auto"}}"#,
    )
    .await;
    assert_eq!(
        resp.status,
        200,
        "expected fallback to succeed: {}",
        resp.text()
    );
    assert!(resp.text().contains("response.completed"));

    let bodies = mock.bodies();
    assert_eq!(
        bodies.len(),
        3,
        "expected 1 initial + 2 fallback retries, got {bodies:?}"
    );
    let b0: Value = serde_json::from_slice(&bodies[0]).unwrap();
    let b1: Value = serde_json::from_slice(&bodies[1]).unwrap();
    let b2: Value = serde_json::from_slice(&bodies[2]).unwrap();
    assert_eq!(b0["reasoning"]["summary"], json!("auto"));
    assert_eq!(b1["reasoning"]["effort"], json!("xhigh"));
    assert!(b1["reasoning"].get("summary").is_none());
    assert_eq!(b2["reasoning"]["effort"], json!("high"));

    let sr = rig.app.recorder.stats.status_retries.load(Ordering::SeqCst);
    assert_eq!(sr, 2, "status_retries = {sr}, want 2");
}

#[tokio::test]
async fn test_responses_raw_reasoning_400_fallback_exhausted_passthrough() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let err_json = r#"{"error":{"message":"persistent reasoning.effort rejection","type":"invalid_request_error","param":"reasoning.effort"}}"#;
    let mock = spawn_sync_upstream(move |_req| MockResp::json(400, err_json)).await;

    rig.app.config.store(Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url_response_api: mock.base_url.clone(),
            effort: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let proxy = serve_responses_router(&rig.app).await;
    let resp = http_post_json(
        &proxy.endpoint("/v1/responses"),
        r#"{"model":"k3-coding","input":"hi","stream":false,"reasoning":{"effort":"medium"}}"#,
    )
    .await;
    assert_eq!(
        resp.status,
        400,
        "exhausted ladder must pass 400 through: {}",
        resp.text()
    );
    assert!(
        resp.text()
            .contains("persistent reasoning.effort rejection"),
        "400 body must be intact: {}",
        resp.text()
    );
    assert_eq!(
        mock.bodies().len(),
        3,
        "pin xhigh on client medium: initial -> revert medium -> drop effort: exactly 3 upstream calls expected"
    );
}

#[tokio::test]
async fn test_responses_raw_non_reasoning_400_no_fallback() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let err_json = r#"{"error":{"message":"Invalid value for input parameter","type":"invalid_request_error","param":"input"}}"#;
    let mock = spawn_sync_upstream(move |_req| MockResp::json(400, err_json)).await;

    rig.app.config.store(Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url_response_api: mock.base_url.clone(),
            effort: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let proxy = serve_responses_router(&rig.app).await;
    let resp = http_post_json(
        &proxy.endpoint("/v1/responses"),
        r#"{"model":"k3-coding","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(resp.status, 400, "{}", resp.text());
    assert_eq!(
        mock.bodies().len(),
        1,
        "non-reasoning 400 must pass through once"
    );
}

const RESPONSES_RAW_STREAMIFY_SSE: &str = r#"event: response.created
data: {"type":"response.created","response":{"id":"resp_1","object":"response","status":"in_progress","model":"k3-256k"}}

event: response.output_item.added
data: {"type":"response.output_item.added","output_index":0,"item":{"id":"fc_1","type":"function_call","name":"exec_command","arguments":"","call_id":"c1"}}

event: response.function_call_arguments.delta
data: {"type":"response.function_call_arguments.delta","item_id":"fc_1","output_index":0,"delta":"{\"cmd\":\"ls\"}"}

event: response.output_item.done
data: {"type":"response.output_item.done","output_index":0,"item":{"id":"fc_1","type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"ls\"}","call_id":"c1"}}

event: response.output_item.added
data: {"type":"response.output_item.added","output_index":1,"item":{"id":"msg_1","type":"message","role":"assistant","content":[]}}

event: response.output_text.delta
data: {"type":"response.output_text.delta","item_id":"msg_1","output_index":1,"delta":"done"}

event: response.output_item.done
data: {"type":"response.output_item.done","output_index":1,"item":{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"output_text","text":"done","annotations":[]}]}}

event: response.completed
data: {"type":"response.completed","response":{"id":"resp_1","object":"response","status":"completed","model":"k3-256k","output":[],"usage":{"input_tokens":110,"input_tokens_details":{"cached_tokens":100},"output_tokens":7,"total_tokens":117}}}

"#;

#[tokio::test]
async fn test_responses_raw_convert_all_to_stream() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let mock = spawn_sync_upstream(|_req| MockResp::sse(RESPONSES_RAW_STREAMIFY_SSE)).await;

    rig.app.config.store(Config {
        max_retries: 0,
        total_budget_s: 10.0,
        convert_all_to_stream: true,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url_response_api: mock.base_url.clone(),
            api: "route-key".to_string(),
            model: "k3-256k".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let proxy = serve_responses_router(&rig.app).await;
    let resp = http_post_json(
        &proxy.endpoint("/v1/responses"),
        r#"{"model":"k3-coding","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(resp.status, 200, "streamified resp: {}", resp.text());
    let ct = resp
        .headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.contains("application/json"), "content-type = {ct}");
    assert!(
        !resp.text().contains("data:"),
        "client must get one-piece JSON, not SSE"
    );

    let v: Value = resp.json();
    assert_eq!(v["object"], json!("response"));
    assert_eq!(v["status"], json!("completed"));
    assert_eq!(v["id"], json!("resp_1"));
    assert_eq!(v["model"], json!("k3-coding"), "model must be written back");
    let out = v["output"].as_array().expect("output array rebuilt");
    assert_eq!(out.len(), 2, "output rebuilt from output_item.done: {v}");
    assert_eq!(out[0]["type"], json!("function_call"));
    assert_eq!(out[0]["name"], json!("exec_command"));
    assert_eq!(out[0]["arguments"], json!("{\"cmd\":\"ls\"}"));
    assert_eq!(out[1]["type"], json!("message"));
    assert_eq!(out[1]["content"][0]["text"], json!("done"));

    let bodies = mock.bodies();
    assert_eq!(bodies.len(), 1);
    let up_body: Value = serde_json::from_slice(&bodies[0]).unwrap();
    assert_eq!(
        up_body["stream"],
        json!(true),
        "upstream must get stream:true"
    );
    assert_eq!(up_body["model"], json!("k3-256k"));

    let (in_tok, cr, out_tok) = rig
        .app
        .recorder
        .stats
        .with_inner(|st| (st.input_tokens, st.cache_read, st.output_tokens));
    assert_eq!(
        (in_tok, cr, out_tok),
        (10, 100, 7),
        "usage counted once: in={in_tok} cr={cr} out={out_tok}"
    );

    let ok = wait_until(Duration::from_secs(5), || async {
        !rig.app.recorder.finished.snapshot().is_empty()
    })
    .await;
    assert!(ok, "flight should archive");
    let rows = rig.app.recorder.finished.snapshot();
    let ff = &rows[rows.len() - 1];
    assert_eq!(ff.status, 200);
    assert_eq!(ff.translated, TRANSLATED_RESPONSES_RAW);
    assert_eq!((ff.in_tokens, ff.cache_read, ff.out_tokens), (10, 100, 7));
    assert!(
        ff.tools.contains("exec_command"),
        "tools tag = {:?}",
        ff.tools
    );

    let req_down: Value = serde_json::from_slice(ff.req_down.as_deref().unwrap_or(b"")).unwrap();
    assert_eq!(
        req_down["stream"],
        json!(false),
        "side=down request must be the client's original stream:false body"
    );
    let req_up: Value = serde_json::from_slice(ff.req_body.as_deref().unwrap_or(b"")).unwrap();
    assert_eq!(
        req_up["stream"],
        json!(true),
        "side=up request must carry stream:true"
    );
    let down_resp: Value = serde_json::from_slice(&ff.content_down).unwrap();
    assert_eq!(down_resp["model"], json!("k3-coding"));
    assert_eq!(down_resp["output"].as_array().map(|a| a.len()), Some(2));
}

#[tokio::test]
async fn test_responses_raw_convert_all_to_stream_incomplete_retry() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    let mock = spawn_sync_upstream(move |_req| {
        let n = calls_c.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            return MockResp::sse(
                "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"status\":\"in_progress\",\"model\":\"k3-256k\"}}\n\nevent: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"id\":\"resp_1\",\"status\":\"failed\",\"error\":{\"code\":\"server_error\",\"message\":\"boom\"}}}\n\n",
            );
        }
        if n == 1 {
            return MockResp::sse(
                "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"status\":\"in_progress\",\"model\":\"k3-256k\"}}\n\nevent: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"fc_1\",\"type\":\"function_call\",\"name\":\"exec_command\",\"arguments\":\"\"}}\n\n",
            );
        }
        MockResp::sse(RESPONSES_RAW_STREAMIFY_SSE)
    })
    .await;

    rig.app.config.store(Config {
        max_retries: 3,
        total_budget_s: 20.0,
        ping_interval_s: 0.05,
        convert_all_to_stream: true,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url_response_api: mock.base_url.clone(),
            model: "k3-256k".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let proxy = serve_responses_router(&rig.app).await;
    let resp = http_post_json(
        &proxy.endpoint("/v1/responses"),
        r#"{"model":"k3-coding","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(
        resp.status,
        200,
        "retry after failed/incomplete stream: {}",
        resp.text()
    );
    let v: Value = resp.json();
    assert_eq!(v["status"], json!("completed"));
    assert_eq!(v["model"], json!("k3-coding"));
    assert_eq!(v["output"].as_array().map(|a| a.len()), Some(2));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "response.failed and EOF-without-completed each trigger whole-request retry"
    );
    let (in_tok, cr, out_tok) = rig
        .app
        .recorder
        .stats
        .with_inner(|st| (st.input_tokens, st.cache_read, st.output_tokens));
    assert_eq!((in_tok, cr, out_tok), (10, 100, 7));
}

#[tokio::test]
async fn test_responses_raw_convert_all_to_stream_incomplete_status_ok() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let sse = "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_inc\",\"status\":\"in_progress\",\"model\":\"k3-256k\"}}\n\nevent: response.incomplete\ndata: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"resp_inc\",\"object\":\"response\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"model\":\"k3-256k\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"partial\",\"annotations\":[]}]}],\"usage\":{\"input_tokens\":20,\"input_tokens_details\":{\"cached_tokens\":5},\"output_tokens\":50,\"total_tokens\":70}}}\n\n";
    let mock = spawn_sync_upstream(move |_req| MockResp::sse(sse)).await;

    rig.app.config.store(Config {
        max_retries: 3,
        total_budget_s: 10.0,
        convert_all_to_stream: true,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url_response_api: mock.base_url.clone(),
            model: "k3-256k".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let proxy = serve_responses_router(&rig.app).await;
    let resp = http_post_json(
        &proxy.endpoint("/v1/responses"),
        r#"{"model":"k3-coding","input":"hi"}"#,
    )
    .await;
    assert_eq!(resp.status, 200, "{}", resp.text());
    let v: Value = resp.json();
    assert_eq!(v["status"], json!("incomplete"));
    assert_eq!(v["id"], json!("resp_inc"));
    assert_eq!(v["model"], json!("k3-coding"));
    assert_eq!(v["output"][0]["content"][0]["text"], json!("partial"));
    assert_eq!(
        mock.bodies().len(),
        1,
        "response.incomplete is terminal, no retry"
    );
    let (in_tok, cr, out_tok) = rig
        .app
        .recorder
        .stats
        .with_inner(|st| (st.input_tokens, st.cache_read, st.output_tokens));
    assert_eq!((in_tok, cr, out_tok), (15, 5, 50));
}

fn sse_responses_with_echoed_max_out(sse: &str, mot: i64) -> usize {
    sse.lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
        .filter_map(|v| v.get("response").cloned())
        .filter(|r| r.get("max_output_tokens").and_then(|x| x.as_i64()) == Some(mot))
        .count()
}

fn sse_response_reasoning_efforts(sse: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in sse.lines() {
        let Some(d) = line.strip_prefix("data:") else {
            continue;
        };
        let payload = d.trim();
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }
        let v: Value = serde_json::from_str(payload).unwrap_or_else(|e| {
            panic!("every data: line must be single-line valid JSON, got {payload:?}: {e}")
        });
        if let Some(r) = v.get("response") {
            if let Some(e) = r
                .get("reasoning")
                .and_then(|rn| rn.get("effort"))
                .and_then(|x| x.as_str())
            {
                out.push(e.to_string());
            }
        }
    }
    out
}

#[tokio::test]
async fn test_responses_raw_effort_pin_strips_max_output_tokens_e2e() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let mock_raw = spawn_sync_upstream(|_req| MockResp::sse(RESPONSES_RAW_SSE)).await;
    rig.app.config.store(Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url_response_api: mock_raw.base_url.clone(),
            effort: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let proxy = serve_responses_router(&rig.app).await;

    let r1 = http_post_json(
        &proxy.endpoint("/v1/responses"),
        r#"{"model":"k3-coding","input":"hi","stream":true,"max_output_tokens":1024,"reasoning":{"effort":"low"}}"#,
    )
    .await;
    assert_eq!(r1.status, 200, "{}", r1.text());
    let r2 = http_post_json(
        &proxy.endpoint("/v1/responses"),
        r#"{"model":"k3-coding","input":"hi","stream":true,"max_output_tokens":1024,"reasoning":{"effort":"xhigh"}}"#,
    )
    .await;
    assert_eq!(r2.status, 200, "{}", r2.text());
    let r3 = http_post_json(
        &proxy.endpoint("/v1/responses"),
        r#"{"model":"k3-coding","input":"hi","stream":true,"max_output_tokens":1024,"reasoning":{"effort":"none"}}"#,
    )
    .await;
    assert_eq!(r3.status, 200, "{}", r3.text());

    let r1_out = r1.text();
    assert!(
        sse_responses_with_echoed_max_out(&r1_out, 1024) >= 2,
        "client must still see its max_output_tokens echoed on response objects: {r1_out}"
    );
    assert!(r1_out.contains("completed"));
    let r1_efforts = sse_response_reasoning_efforts(&r1_out);
    assert!(
        !r1_efforts.is_empty() && r1_efforts.iter().all(|e| e == "low"),
        "client response reasoning.effort must stay client's original low (pin xhigh is upstream-only): {r1_efforts:?}"
    );

    let r2_out = r2.text();
    assert!(
        sse_responses_with_echoed_max_out(&r2_out, 1024) >= 2,
        "already-at-pin client echo: {r2_out}"
    );
    let r2_efforts = sse_response_reasoning_efforts(&r2_out);
    assert!(
        r2_efforts.is_empty(),
        "pin max maps to xhigh which already equals client's xhigh, so upstream reasoning request is untouched and response.reasoning passes through verbatim (absent here): {r2_efforts:?}"
    );
    assert!(
        sse_responses_with_echoed_max_out(&r3.text(), 1024) >= 2,
        "explicit effort=none also gets its max_output_tokens removed upstream and echoed downstream: {}",
        r3.text()
    );

    let recent =
        poll_recent_flights_until(&rig.app, |s| s.contains(r#""model":"k3-coding""#), 100).await;
    let bs = mock_raw.bodies();
    assert_eq!(
        bs.len(),
        3,
        "all three requests must reach the native upstream"
    );

    let v1: Value = serde_json::from_slice(&bs[0]).unwrap();
    assert!(
        v1.get("max_output_tokens").is_none(),
        "max_output_tokens must be stripped: {v1}"
    );
    assert_eq!(v1["reasoning"]["effort"], json!("xhigh"));

    let v2: Value = serde_json::from_slice(&bs[1]).unwrap();
    assert!(
        v2.get("max_output_tokens").is_none(),
        "already-at-pin bodies must still have max_output_tokens stripped: {v2}"
    );
    assert_eq!(v2["reasoning"]["effort"], json!("xhigh"));

    let v3: Value = serde_json::from_slice(&bs[2]).unwrap();
    assert!(
        v3.get("max_output_tokens").is_none(),
        "even explicit reasoning.effort=none gets max_output_tokens removed on the upstream request: {v3}"
    );
    assert_eq!(v3["reasoning"]["effort"], json!("none"));

    assert_eq!(
        recent.matches(r#""thinkTo":"xhigh""#).count(),
        1,
        "only the first row should carry a rewrite badge: {recent}"
    );

    let rig_no_pin = ProxyRig::new();
    reset_stats(&rig_no_pin.app);
    let mock_np = spawn_sync_upstream(|_req| MockResp::sse(RESPONSES_RAW_SSE)).await;
    rig_no_pin.app.config.store(Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url_response_api: mock_np.base_url.clone(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let proxy_np = serve_responses_router(&rig_no_pin.app).await;
    let r_np = http_post_json(
        &proxy_np.endpoint("/v1/responses"),
        r#"{"model":"k3-coding","input":"hi","stream":true,"max_output_tokens":1024,"reasoning":{"effort":"low"}}"#,
    )
    .await;
    assert_eq!(r_np.status, 200, "{}", r_np.text());
    assert!(
        sse_responses_with_echoed_max_out(&r_np.text(), 1024) >= 2,
        "client sees original max_output_tokens even though upstream cap was removed: {}",
        r_np.text()
    );
    let bs_np = mock_np.bodies();
    assert_eq!(bs_np.len(), 1);
    assert!(
        sse_response_reasoning_efforts(&r_np.text()).is_empty(),
        "when upstream request reasoning was untouched by proxy, response.reasoning passes upstream verbatim (none here)"
    );
    let v_np: Value = serde_json::from_slice(&bs_np[0]).unwrap();
    assert!(
        v_np.get("max_output_tokens").is_none(),
        "native Responses adjustable effort is uncapped by default even without a route effort pin: {v_np}"
    );
}

#[tokio::test]
async fn test_responses_translated_and_raw_downstream_token_cap_stealth_e2e() {
    // Translated Responses budget model (gpt-5-codex): effort medium -> budget 8192; previously a
    // max_output_tokens of 1000 shrank budget_tokens to 500 (<1024) and dropped thinking entirely.
    let rig = ProxyRig::new();
    let cfg = Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "gpt-5*".to_string(),
            model: "deepseek-flash".to_string(),
            thinking: "budget".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };

    let (up_s, client_sse, _) = run_responses_lane(
        &rig,
        &cfg,
        r#"{"model":"gpt-5-codex","input":"hi","stream":true,"max_output_tokens":1000,"reasoning":{"effort":"medium"}}"#,
    )
    .await;
    let uv: Value = serde_json::from_str(&up_s).unwrap();
    assert_eq!(
        uv["max_tokens"],
        json!(131072),
        "upstream max_tokens lifted to target: {uv}"
    );
    assert_eq!(
        uv["thinking"]["type"],
        json!("enabled"),
        "thinking enabled despite tiny client cap: {uv}"
    );
    assert_eq!(
        uv["thinking"]["budget_tokens"],
        json!(8192),
        "budget_tokens is no longer clamped by tiny max_output_tokens: {uv}"
    );
    assert!(
        client_sse.contains(r#""max_output_tokens":1000"#),
        "stream response must echo client max_output_tokens: {client_sse}"
    );
    assert!(
        client_sse.contains(r#""status":"completed""#),
        "status completed: {client_sse}"
    );

    let (_up_ns, client_json, _) = run_responses_lane(
        &rig,
        &cfg,
        r#"{"model":"gpt-5-codex","input":"hi","stream":false,"max_output_tokens":1000,"reasoning":{"effort":"medium"}}"#,
    )
    .await;
    let cv: Value = serde_json::from_str(&client_json)
        .unwrap_or_else(|e| panic!("client JSON parse: {e}: {client_json}"));
    assert_eq!(
        cv["max_output_tokens"],
        json!(1000),
        "non-stream JSON echoes max_output_tokens: {cv}"
    );
    assert_eq!(cv["status"], json!("completed"));

    // Native responses-raw with convertAlltoStream=true: upstream gets stream:true without max_output_tokens;
    // client asked stream:false + max_output_tokens:1024 and receives JSON with its max_output_tokens echoed.
    let rig_raw = ProxyRig::new();
    reset_stats(&rig_raw.app);
    let mock_raw = spawn_sync_upstream(|_req| MockResp::sse(RESPONSES_RAW_SSE)).await;
    rig_raw.app.config.store(Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        convert_all_to_stream: true,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url_response_api: mock_raw.base_url.clone(),
            effort: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let proxy_raw = serve_responses_router(&rig_raw.app).await;
    let resp_raw = http_post_json(
        &proxy_raw.endpoint("/v1/responses"),
        r#"{"model":"k3-coding","input":"hi","stream":false,"max_output_tokens":1024}"#,
    )
    .await;
    assert_eq!(resp_raw.status, 200, "{}", resp_raw.text());
    let rv: Value = serde_json::from_str(&resp_raw.text())
        .unwrap_or_else(|e| panic!("raw rebuilt JSON: {e}: {}", resp_raw.text()));
    assert_eq!(
        rv["max_output_tokens"],
        json!(1024),
        "convertAlltoStream rebuilt JSON echoes max_output_tokens: {rv}"
    );
    assert_eq!(rv["status"], json!("completed"));
    let ups = mock_raw.bodies();
    assert_eq!(ups.len(), 1);
    let upv: Value = serde_json::from_slice(&ups[0]).unwrap();
    assert_eq!(upv["stream"], json!(true));
    assert!(
        upv.get("max_output_tokens").is_none(),
        "upstream has no cap: {upv}"
    );
}

#[tokio::test]
async fn test_no_max_token_cap_false_legacy_responses_chat_and_raw_e2e() {
    let anth_mock = spawn_sync_upstream(move |req: MockReq| {
        let v: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let mt = v.get("max_tokens").and_then(|x| x.as_i64()).unwrap_or(32000);
        let (stop, out_toks) = if mt <= 1024 { ("max_tokens", mt) } else { ("end_turn", 120) };
        let sse = format!(
            "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_r\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"deepseek-flash\",\"content\":[],\"usage\":{{\"input_tokens\":5,\"output_tokens\":1}}}}}}\n\nevent: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\nevent: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"hello from model\"}}}}\n\nevent: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\nevent: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{stop}\"}},\"usage\":{{\"output_tokens\":{out_toks}}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
        );
        MockResp::sse(&sse)
    })
    .await;

    let raw_resp_json = r#"{"id":"resp_raw_1","object":"response","created_at":1,"status":"completed","model":"k3-coding","output":[],"usage":{"input_tokens":5,"output_tokens":50,"total_tokens":55}}"#;
    let raw_mock = spawn_sync_upstream(move |_req| MockResp::text(200, raw_resp_json)).await;

    for (no_cap, is_legacy) in [(Some(false), true), (None, false)] {
        let rig = ProxyRig::new_with_cfg(Config {
            upstream: anth_mock.base_url.clone(),
            max_retries: 0,
            total_budget_s: 10.0,
            no_max_token_cap: no_cap,
            routes: vec![
                RouteRule {
                    pattern: "gpt-5*".to_string(),
                    model: "deepseek-flash".to_string(),
                    thinking: "budget".to_string(),
                    convert_off2low: "translate".to_string(),
                    ..Default::default()
                },
                RouteRule {
                    pattern: "k3*".to_string(),
                    url_response_api: raw_mock.base_url.clone(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        reset_stats(&rig.app);
        let srv = serve_responses_router(&rig.app).await;

        // Translated Responses: budget clamp and max_tokens pass-through on legacy.
        let r_mid = http_post_json(
            &srv.endpoint("/v1/responses"),
            r#"{"model":"gpt-5-codex","input":"hi","stream":false,"max_output_tokens":3000,"reasoning":{"effort":"medium"}}"#,
        )
        .await;
        assert_eq!(r_mid.status, 200, "{}", r_mid.text());
        let c_mid: Value = serde_json::from_str(&r_mid.text()).unwrap();
        let bs = anth_mock.bodies();
        let u_mid: Value = serde_json::from_slice(&bs[bs.len() - 1]).unwrap();
        assert_eq!(c_mid["status"], json!("completed"));
        if is_legacy {
            assert_eq!(
                u_mid["max_tokens"],
                json!(3000),
                "legacy passes cap: {u_mid}"
            );
            assert_eq!(
                u_mid["thinking"]["budget_tokens"],
                json!(1500),
                "legacy clamps budget to max_tokens/2: {u_mid}"
            );
            assert!(
                !c_mid.as_object().unwrap().contains_key("max_output_tokens"),
                "v2026.12.28.3 translated response carries no max_output_tokens field: {c_mid}"
            );
        } else {
            assert_eq!(u_mid["max_tokens"], json!(131072));
            assert_eq!(u_mid["thinking"]["budget_tokens"], json!(8192));
            assert_eq!(c_mid["max_output_tokens"], json!(3000));
        }

        // Tiny max_output_tokens: legacy disables budget 500 (<1024) and stops with max_tokens ->
        // downstream status incomplete / reason max_output_tokens; uncapped keeps 8192 and completed.
        let r_tiny = http_post_json(
            &srv.endpoint("/v1/responses"),
            r#"{"model":"gpt-5-codex","input":"hi","stream":false,"max_output_tokens":1000,"reasoning":{"effort":"medium"}}"#,
        )
        .await;
        assert_eq!(r_tiny.status, 200);
        let c_tiny: Value = serde_json::from_str(&r_tiny.text()).unwrap();
        let bs = anth_mock.bodies();
        let u_tiny: Value = serde_json::from_slice(&bs[bs.len() - 1]).unwrap();
        if is_legacy {
            assert_eq!(u_tiny["max_tokens"], json!(1000));
            assert!(
                u_tiny.get("thinking").is_none(),
                "legacy 500 budget (<1024) disables thinking: {u_tiny}"
            );
            assert_eq!(c_tiny["status"], json!("incomplete"));
            assert_eq!(
                c_tiny["incomplete_details"]["reason"],
                json!("max_output_tokens")
            );
        } else {
            assert_eq!(u_tiny["max_tokens"], json!(131072));
            assert_eq!(u_tiny["thinking"]["budget_tokens"], json!(8192));
            assert_eq!(c_tiny["status"], json!("completed"));
            assert_eq!(c_tiny["max_output_tokens"], json!(1000));
        }

        // Translated stream SSE with stream:true: no synthetic max_output_tokens when legacy.
        let r_sse = http_post_json(
            &srv.endpoint("/v1/responses"),
            r#"{"model":"gpt-5-codex","input":"hi","stream":true,"max_output_tokens":3000,"reasoning":{"effort":"medium"}}"#,
        )
        .await;
        assert_eq!(r_sse.status, 200);
        let sse_txt = r_sse.text();
        assert!(sse_txt.contains(r#""status":"completed""#), "{sse_txt}");
        if is_legacy {
            assert!(
                !sse_txt.contains(r#""max_output_tokens":"#),
                "legacy stream must not inject max_output_tokens: {sse_txt}"
            );
        } else {
            assert!(sse_txt.contains(r#""max_output_tokens":3000"#), "{sse_txt}");
        }

        // Translated off->low (none2low) on tiny cap: legacy abandons low budget (<1024).
        let r_n2l = http_post_json(
            &srv.endpoint("/v1/responses"),
            r#"{"model":"gpt-5-codex","input":"hi","stream":false,"max_output_tokens":1000,"reasoning":{"effort":"none"}}"#,
        )
        .await;
        assert_eq!(r_n2l.status, 200);
        let bs = anth_mock.bodies();
        let u_n2l: Value = serde_json::from_slice(&bs[bs.len() - 1]).unwrap();
        if is_legacy {
            assert_eq!(u_n2l["max_tokens"], json!(1000));
            assert_eq!(
                u_n2l["thinking"]["type"],
                json!("disabled"),
                "tiny n2l budget abandoned, stays disabled: {u_n2l}"
            );
        } else {
            assert_eq!(u_n2l["max_tokens"], json!(131072));
            assert_eq!(u_n2l["thinking"]["type"], json!("enabled"));
            assert_eq!(u_n2l["thinking"]["budget_tokens"], json!(2048));
        }

        // Native responses-raw: max_output_tokens untouched upstream and no echo rewrite on legacy.
        let r_raw = http_post_json(
            &srv.endpoint("/v1/responses"),
            r#"{"model":"k3-coding","input":"hi","stream":false,"max_output_tokens":1024}"#,
        )
        .await;
        assert_eq!(r_raw.status, 200);
        let rbs = raw_mock.bodies();
        let u_raw: Value = serde_json::from_slice(&rbs[rbs.len() - 1]).unwrap();
        let c_raw: Value = serde_json::from_str(&r_raw.text()).unwrap();
        if is_legacy {
            assert_eq!(u_raw["max_output_tokens"], json!(1024), "{u_raw}");
            assert!(
                !c_raw.as_object().unwrap().contains_key("max_output_tokens"),
                "legacy responses-raw passes upstream JSON without echo injection: {c_raw}"
            );
        } else {
            assert!(u_raw.get("max_output_tokens").is_none(), "{u_raw}");
            assert_eq!(c_raw["max_output_tokens"], json!(1024));
        }

        // Chat Completions lane: legacy max_tokens cap + finish_reason "length" + default 32000.
        let chat_srv = serve_chat_lane(&rig.app).await;
        let c_explicit = http_post_json(
            &chat_srv.endpoint("/v1/chat/completions"),
            r#"{"model":"plain-m","max_tokens":1000,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(c_explicit.status, 200);
        let cj_e: Value = serde_json::from_str(&c_explicit.text()).unwrap();
        let cbs = anth_mock.bodies();
        let uc: Value = serde_json::from_slice(&cbs[cbs.len() - 1]).unwrap();
        if is_legacy {
            assert_eq!(uc["max_tokens"], json!(1000));
            assert_eq!(cj_e["choices"][0]["finish_reason"], json!("length"));
        } else {
            assert_eq!(uc["max_tokens"], json!(131072));
            assert_eq!(cj_e["choices"][0]["finish_reason"], json!("stop"));
        }

        let c_omit = http_post_json(
            &chat_srv.endpoint("/v1/chat/completions"),
            r#"{"model":"plain-m","messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(c_omit.status, 200);
        let cbs = anth_mock.bodies();
        let uco: Value = serde_json::from_slice(&cbs[cbs.len() - 1]).unwrap();
        assert_eq!(
            uco["max_tokens"],
            json!(if is_legacy { 32000 } else { 131072 }),
            "Chat omitted max_tokens: legacy default 32000 vs uncapped 131072: {uco}"
        );
    }
}
