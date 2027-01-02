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
    let body: serde_json::Map<String, Value> = serde_json::from_str(
        r#"{"model":"k3-256k","instructions":"dev-friendly instructions","input":[{"role":"developer","content":"keep me native"}]}"#,
    )
    .unwrap();
    let c = Config {
        prefer_native_protocol: true,
        routes: vec![
            // Reserved name, must be skipped
            RouteRule {
                pattern: "fast_route".to_string(),
                response_api_url: "https://x.example.com".to_string(),
                ..Default::default()
            },
            // No responseAPI_URL -> translation
            RouteRule {
                pattern: "k3-other".to_string(),
                url: "https://a.example.com".to_string(),
                ..Default::default()
            },
            RouteRule {
                pattern: "k3-256k".to_string(),
                url: "https://b.example.com".to_string(),
                response_api_url: "https://b.example.com/coding".to_string(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    assert!(
        !p429_translate::should_prefer_native_responses(&c, "fast_route", &body, "", false),
        "reserved fast_route never hits native gate"
    );
    assert!(
        !p429_translate::should_prefer_native_responses(&c, "k3-other", &body, "", false),
        "route without responseAPI_URL must keep translation"
    );
    assert!(
        p429_translate::should_prefer_native_responses(&c, "k3-256k", &body, "", false),
        "route with responseAPI_URL and preferNativeProtocol must use native"
    );
    assert!(
        !p429_translate::should_prefer_native_responses(&c, "", &body, "", false),
        "empty model never uses native"
    );
    assert!(
        !p429_translate::should_prefer_native_responses(&c, "k3-256k", &body, "", true),
        "alpha_search stays on translation"
    );
    let mut off_cfg = c.clone();
    off_cfg.prefer_native_protocol = false;
    assert!(
        !p429_translate::should_prefer_native_responses(&off_cfg, "k3-256k", &body, "", false),
        "preferNativeProtocol=false must disable native lane"
    );

    // Ordered first-match on match_route_rule: first matching route lacking responseAPI_URL keeps translation.
    let c2 = Config {
        prefer_native_protocol: true,
        routes: vec![
            RouteRule {
                pattern: "k3*".to_string(),
                url: "https://wide-anth.example.com".to_string(),
                ..Default::default()
            },
            RouteRule {
                pattern: "k3-256k".to_string(),
                response_api_url: "https://narrow.example.com".to_string(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    assert!(
        !p429_translate::should_prefer_native_responses(&c2, "k3-256k", &body, "", false),
        "first matching route (k3*) without responseAPI_URL governs the model -> translation"
    );

    // Self-made thinking envelope in history -> translation fallback (clean session cut).
    let env_block: serde_json::Map<String, Value> = serde_json::from_value(
        json!({"type": "thinking", "thinking": "prior translated thought", "signature": "sig123"}),
    )
    .unwrap();
    let self_enc = p429_translate::encode_thinking_envelope(&env_block);
    let hist_body: serde_json::Map<String, Value> = serde_json::from_value(json!({
        "model": "k3-256k",
        "input": [
            {"type": "reasoning", "summary": [], "encrypted_content": self_enc},
            {"role": "user", "content": "continue"}
        ]
    }))
    .unwrap();
    assert!(
        p429_translate::input_has_proxy_minted_envelopes(&c, "k3-256k", "", "", &hist_body),
        "self-made thinking envelope detected"
    );
    assert!(
        !p429_translate::should_prefer_native_responses(&c, "k3-256k", &hist_body, "", false),
        "history with self-made envelopes falls back to translation"
    );

    // Pure OpenAI native encrypted_content -> NOT self-made -> native full-blood preserved.
    let openai_hist: serde_json::Map<String, Value> = serde_json::from_value(json!({
        "model": "k3-256k",
        "input": [
            {"type": "reasoning", "summary": [], "encrypted_content": "gAAAAABkF2x9OpaqueOpenAIciphertext_0123456789abcdef"},
            {"role": "user", "content": "continue"}
        ]
    }))
    .unwrap();
    assert!(
        !p429_translate::input_has_proxy_minted_envelopes(&c, "k3-256k", "", "", &openai_hist),
        "OpenAI ciphertext must never be misclassified as proxy-minted"
    );
    assert!(
        p429_translate::should_prefer_native_responses(&c, "k3-256k", &openai_hist, "", false),
        "history with only genuine OpenAI ciphertext stays 100% native"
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
        prefer_native_protocol: true,
        // Must not be used once the passthrough route hits
        upstream: "http://default-upstream.invalid".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url: "http://anthropic-url.invalid".to_string(),
            api: "route-key".to_string(),
            model: "k3-256k".to_string(),
            response_api_url: format!("{}/coding", mock.base_url),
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
        prefer_native_protocol: true,
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            url: "http://anthropic-url.invalid".to_string(),
            model: "k3-256k".to_string(),
            response_api_url: mock.base_url.clone(),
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
        // No responseAPI_URL on matched route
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
        "状态码={}, want 502（原生通道路由丢失 responseAPI_URL 应明说）: {}",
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
    assert!(changed && level == "max");
    let v: Value = serde_json::from_slice(&nb).unwrap();
    assert_eq!(v["reasoning"]["effort"], json!("max"));
    assert_eq!(v["reasoning"]["summary"], json!("auto"));
    assert_eq!(v["input"], json!("hi"));
    assert!(!v.as_object().unwrap().contains_key("thinking"));
    assert!(!v.as_object().unwrap().contains_key("output_config"));

    let abc_body = br#"{"model":"k3","reasoning":{"effort":"high"},"input":"hi"}"#;
    let (nb_abc, lvl_abc, ch_abc) = force_responses_reasoning_effort(abc_body, "abc");
    assert!(ch_abc && lvl_abc == "abc");
    assert_eq!(
        serde_json::from_slice::<Value>(&nb_abc).unwrap()["reasoning"]["effort"],
        json!("abc")
    );

    let mid_body = br#"{"model":"k3","reasoning":{"effort":"high"}}"#;
    let (nb_mid, lvl_mid, ch_mid) = force_responses_reasoning_effort(mid_body, "mid");
    assert!(ch_mid && lvl_mid == "mid");
    assert_eq!(
        serde_json::from_slice::<Value>(&nb_mid).unwrap()["reasoning"]["effort"],
        json!("mid")
    );

    let same_body = br#"{"model":"k3","reasoning":{"effort":"mid"}}"#;
    let (nb_same, lvl_same, ch_same) = force_responses_reasoning_effort(same_body, "mid");
    assert!(!ch_same && lvl_same == "mid" && nb_same == same_body);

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

    let mock_fast = spawn_sync_upstream(|_req| {
        MockResp::sse("event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_fast\",\"model\":\"fast-model\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\nevent: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"fast lane answer\"}}\n\nevent: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":6}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n")
    })
    .await;

    rig.app.config.store(Config {
        prefer_native_protocol: true,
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
            url: format!("{}/fast", mock_fast.base_url),
            api: "fast-key".to_string(),
            model: "fast-model".to_string(),
            ..Default::default()
        }),
        routes: vec![
            RouteRule {
                pattern: "other-model*".to_string(),
                url: format!("{}/anth", mock_other.base_url),
                model: "wrong-model".to_string(),
                ..Default::default()
            },
            RouteRule {
                pattern: "k3-coding".to_string(),
                url: format!("{}/anth2", mock_other.base_url),
                response_api_url: format!("{}/coding", mock_raw.base_url),
                api: "raw-key".to_string(),
                model: "upstream-raw-model".to_string(),
                effort: "max".to_string(),
                ..Default::default()
            },
        ],
        ..Default::default()
    });

    let proxy = serve_responses_router(&rig.app).await;
    // With preferNativeProtocol on: `model: "fast_route"` (the reserved Codex fast alias) takes the
    // fast translation lane, while a normal model carrying its own `speed` field passes natively.
    let req_fast =
        r#"{"model":"fast_route","instructions":"Be helpful.","input":"hi","stream":true}"#;
    let resp_fast = http_post_json(&proxy.endpoint("/v1/responses"), req_fast).await;
    assert_eq!(
        resp_fast.status,
        200,
        "fast fallback status: {}",
        resp_fast.text()
    );
    assert!(
        !mock_fast.requests_snapshot().is_empty(),
        "model=fast_route with configured fast_route must engage fast/translation lane"
    );
    assert!(
        mock_raw.requests_snapshot().is_empty(),
        "fast alias did not touch native upstream"
    );
    mock_fast.clear();

    // Without fast alias and with non-classifier body, native passthrough wins over Anthropic url,
    // keeps client speed field verbatim, rewrites model + effort, and writes model + original
    // reasoning back downstream.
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
    assert_eq!(body["reasoning"]["effort"], json!("max"));
    assert_eq!(body["reasoning"]["summary"], json!("auto"));
    assert_eq!(
        body["speed"],
        json!("fast"),
        "client speed field on normal model is preserved verbatim on native passthrough"
    );
    assert!(
        mock_fast.requests_snapshot().is_empty(),
        "native request bypasses fast_route"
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
    assert_eq!(ff.think, "max");
    assert_eq!(ff.think_from, "low");
    assert_eq!(ff.think_to, "max");
}

#[tokio::test]
async fn test_responses_raw_internal_classifier_body_untouched() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let mock_raw = spawn_sync_upstream(|_req| MockResp::sse(RESPONSES_RAW_SSE)).await;
    let mock_cls = spawn_sync_upstream(|_req| MockResp::sse(RESPONSES_RAW_SSE)).await;

    rig.app.config.store(Config {
        prefer_native_protocol: true,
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
            response_api_url: mock_raw.base_url.clone(),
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
        prefer_native_protocol: true,
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            model: "k3-256k".to_string(),
            response_api_url: mock.base_url.clone(),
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
        prefer_native_protocol: true,
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            response_api_url: mock.base_url.clone(),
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
    let got_bodies = mock.bodies();
    assert_eq!(
        got_bodies.len(),
        6,
        "pin max on client medium: max -> high -> medium -> low -> revert medium -> drop effort: 6 upstream calls expected: {got_bodies:?}"
    );
    let effs: Vec<String> = got_bodies
        .iter()
        .map(|b| {
            let v: Value = serde_json::from_slice(b).unwrap();
            v["reasoning"]["effort"]
                .as_str()
                .unwrap_or("<none>")
                .to_string()
        })
        .collect();
    assert_eq!(
        effs,
        vec!["max", "high", "medium", "low", "medium", "<none>"],
        "monotonic effort step-down sequence before late fallback"
    );
}

#[tokio::test]
async fn test_responses_raw_non_reasoning_400_no_fallback() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let err_json = r#"{"error":{"message":"Invalid value for input parameter","type":"invalid_request_error","param":"input"}}"#;
    let mock = spawn_sync_upstream(move |_req| MockResp::json(400, err_json)).await;

    rig.app.config.store(Config {
        prefer_native_protocol: true,
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            response_api_url: mock.base_url.clone(),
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
        prefer_native_protocol: true,
        max_retries: 0,
        total_budget_s: 10.0,
        convert_all_to_stream: true,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            response_api_url: mock.base_url.clone(),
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
        prefer_native_protocol: true,
        max_retries: 3,
        total_budget_s: 20.0,
        ping_interval_s: 0.05,
        convert_all_to_stream: true,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            response_api_url: mock.base_url.clone(),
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
        prefer_native_protocol: true,
        max_retries: 3,
        total_budget_s: 10.0,
        convert_all_to_stream: true,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            response_api_url: mock.base_url.clone(),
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
        prefer_native_protocol: true,
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            response_api_url: mock_raw.base_url.clone(),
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
        r2_efforts.iter().all(|e| e == "xhigh"),
        "pin max writes literal max (differs from client xhigh), so client original xhigh is echoed downstream: {r2_efforts:?}"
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
    assert_eq!(v1["reasoning"]["effort"], json!("max"));

    let v2: Value = serde_json::from_slice(&bs[1]).unwrap();
    assert!(
        v2.get("max_output_tokens").is_none(),
        "already-at-pin bodies must still have max_output_tokens stripped: {v2}"
    );
    assert_eq!(v2["reasoning"]["effort"], json!("max"));

    let v3: Value = serde_json::from_slice(&bs[2]).unwrap();
    assert!(
        v3.get("max_output_tokens").is_none(),
        "even explicit reasoning.effort=none gets max_output_tokens removed on the upstream request: {v3}"
    );
    assert_eq!(v3["reasoning"]["effort"], json!("none"));

    assert_eq!(
        recent.matches(r#""thinkTo":"max""#).count(),
        2,
        "r1 (low->max) and r2 (xhigh->max) both rewrite upstream effort to literal max: {recent}"
    );

    let rig_no_pin = ProxyRig::new();
    reset_stats(&rig_no_pin.app);
    let mock_np = spawn_sync_upstream(|_req| MockResp::sse(RESPONSES_RAW_SSE)).await;
    rig_no_pin.app.config.store(Config {
        prefer_native_protocol: true,
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            response_api_url: mock_np.base_url.clone(),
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
    // Translated Responses budget model: effort medium on live uncapped lane -> theoretical budget
    // ceiling max_tokens - 1 (131071); tiny client max_output_tokens never squeezes thinking.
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
        json!(131071),
        "budget_tokens uses uncapped theoretical maximum max_tokens-1: {uv}"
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
        prefer_native_protocol: true,
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        convert_all_to_stream: true,
        routes: vec![RouteRule {
            pattern: "k3*".to_string(),
            response_api_url: mock_raw.base_url.clone(),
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
async fn test_responses_chat_and_raw_uncapped_ignores_removed_cap_switch() {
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

    let base_cfg = Config {
        prefer_native_protocol: true,
        upstream: anth_mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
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
                response_api_url: raw_mock.base_url.clone(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let mut legacy_json: Value = serde_json::to_value(&base_cfg).unwrap();
    legacy_json
        .as_object_mut()
        .unwrap()
        .insert("noMaxTokenCap".to_string(), json!(false));
    let legacy_cfg = p429_config::parse_config(legacy_json.to_string().as_bytes())
        .expect("legacy config parses")
        .0;

    for cfg in [base_cfg, legacy_cfg] {
        let rig = ProxyRig::new_with_cfg(cfg);
        reset_stats(&rig.app);
        let srv = serve_responses_router(&rig.app).await;

        // Translated Responses: uncapped budget ceiling and lifted max_tokens.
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
        assert_eq!(u_mid["max_tokens"], json!(131072));
        assert_eq!(u_mid["thinking"]["budget_tokens"], json!(131071));
        assert_eq!(c_mid["max_output_tokens"], json!(3000));

        // Tiny max_output_tokens: uncapped ceiling keeps the full theoretical medium budget and completed status.
        let r_tiny = http_post_json(
            &srv.endpoint("/v1/responses"),
            r#"{"model":"gpt-5-codex","input":"hi","stream":false,"max_output_tokens":1000,"reasoning":{"effort":"medium"}}"#,
        )
        .await;
        assert_eq!(r_tiny.status, 200);
        let c_tiny: Value = serde_json::from_str(&r_tiny.text()).unwrap();
        let bs = anth_mock.bodies();
        let u_tiny: Value = serde_json::from_slice(&bs[bs.len() - 1]).unwrap();
        assert_eq!(u_tiny["max_tokens"], json!(131072));
        assert_eq!(u_tiny["thinking"]["budget_tokens"], json!(131071));
        assert_eq!(c_tiny["status"], json!("completed"));
        assert_eq!(c_tiny["max_output_tokens"], json!(1000));

        // Translated stream SSE with stream:true echoes the client's max_output_tokens.
        let r_sse = http_post_json(
            &srv.endpoint("/v1/responses"),
            r#"{"model":"gpt-5-codex","input":"hi","stream":true,"max_output_tokens":3000,"reasoning":{"effort":"medium"}}"#,
        )
        .await;
        assert_eq!(r_sse.status, 200);
        let sse_txt = r_sse.text();
        assert!(sse_txt.contains(r#""status":"completed""#), "{sse_txt}");
        assert!(sse_txt.contains(r#""max_output_tokens":3000"#), "{sse_txt}");

        // Translated off->low (none2low) on tiny cap: uncapped budget keeps full 2048 low thinking.
        let r_n2l = http_post_json(
            &srv.endpoint("/v1/responses"),
            r#"{"model":"gpt-5-codex","input":"hi","stream":false,"max_output_tokens":1000,"reasoning":{"effort":"none"}}"#,
        )
        .await;
        assert_eq!(r_n2l.status, 200);
        let bs = anth_mock.bodies();
        let u_n2l: Value = serde_json::from_slice(&bs[bs.len() - 1]).unwrap();
        assert_eq!(u_n2l["max_tokens"], json!(131072));
        assert_eq!(u_n2l["thinking"]["type"], json!("enabled"));
        assert_eq!(u_n2l["thinking"]["budget_tokens"], json!(131071));

        // Native responses-raw: max_output_tokens deleted upstream and echoed on completed response.
        let r_raw = http_post_json(
            &srv.endpoint("/v1/responses"),
            r#"{"model":"k3-coding","input":"hi","stream":false,"max_output_tokens":1024}"#,
        )
        .await;
        assert_eq!(r_raw.status, 200);
        let rbs = raw_mock.bodies();
        let u_raw: Value = serde_json::from_slice(&rbs[rbs.len() - 1]).unwrap();
        let c_raw: Value = serde_json::from_str(&r_raw.text()).unwrap();
        assert!(u_raw.get("max_output_tokens").is_none(), "{u_raw}");
        assert_eq!(c_raw["max_output_tokens"], json!(1024));

        // Chat Completions lane: uncapped max_tokens and stop finish_reason.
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
        assert_eq!(uc["max_tokens"], json!(131072));
        assert_eq!(cj_e["choices"][0]["finish_reason"], json!("stop"));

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
            json!(131072),
            "Chat omitted max_tokens uses uncapped 131072: {uco}"
        );
    }
}

fn r1_p2_last_data_json(text: &str) -> Value {
    let last = text
        .split('\n')
        .filter_map(|l| l.trim_end_matches('\r').strip_prefix("data:"))
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "[DONE]")
        .last()
        .unwrap_or_else(|| panic!("no data: line found in stream: {text}"));
    serde_json::from_str::<Value>(last)
        .unwrap_or_else(|e| panic!("data payload not valid single-line JSON ({e}): {last}"))
}

fn r1_p2_assert_all_data_single_line_json(text: &str) {
    for raw in text.split('\n') {
        let line = raw.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("data:") {
            let p = rest.trim();
            assert!(!p.is_empty(), "empty data: line in {text}");
            if p != "[DONE]" {
                serde_json::from_str::<Value>(p)
                    .unwrap_or_else(|e| panic!("bad SSE data JSON ({e}): {p}"));
            }
        }
    }
}

#[test]
fn redline_r1_p2_slug_swap_preserves_urls_and_swaps_outside_text() {
    let f = p429_proxy::test_internals::replace_model_slugs_in_text;
    let got = f(
        "gpt-5 quota; see https://platform.example.com/docs/models/gpt-5?token=abc and http://h/v1/gpt-5 plus (https://x.io/gpt-5) end gpt-5. Also gpt-5.1 and v1.gpt-5.",
        &["gpt-5"],
        "client-m",
    );
    assert_eq!(
        got,
        "client-m quota; see https://platform.example.com/docs/models/gpt-5?token=abc and http://h/v1/gpt-5 plus (https://x.io/gpt-5) end client-m. Also gpt-5.1 and v1.gpt-5."
    );

    let got2 = f(
        "gpt-5 rate limit; see https://x.example/gpt-5?m=gpt-5 now gpt-5",
        &["gpt-5"],
        "client-m",
    );
    assert_eq!(
        got2,
        "client-m rate limit; see https://x.example/gpt-5?m=gpt-5 now client-m"
    );

    let got3 = f(
        "for gpt-5. See https://a.example/gpt-5, https://b.example/gpt-5?q=gpt-5? and https://c.io/gpt-5/中文?m=gpt-5 end",
        &["gpt-5"],
        "client-m",
    );
    assert_eq!(
        got3,
        "for client-m. See https://a.example/gpt-5, https://b.example/gpt-5?q=gpt-5? and https://c.io/gpt-5/中文?m=gpt-5 end"
    );

    let msg = p429_proxy::test_internals::sanitize_error_model_message(
        "model gpt-5 failed; docs https://platform.example.com/models/gpt-5",
        "client-m",
        "gpt-5",
        "",
    );
    assert_eq!(
        msg,
        "model client-m failed; docs https://platform.example.com/models/gpt-5"
    );

    let got4 = f(
        "gpt-5 relay wss://gateway.example/gpt-5/stream and ftp://files.example/gpt-5; retry gpt-5",
        &["gpt-5"],
        "client-m",
    );
    assert_eq!(
        got4,
        "client-m relay wss://gateway.example/gpt-5/stream and ftp://files.example/gpt-5; retry client-m"
    );
}

#[test]
fn redline_r1_p2_model_writeback_duplicate_and_escaped_keys() {
    use p429_proxy::{rewrite_nonstream_response_model, rewrite_response_model};

    let (out, cur, modified) = rewrite_nonstream_response_model(
        br#"{"model":"client-m","model":"up-secret"}"#,
        "client-m",
    );
    assert!(
        modified,
        "duplicate model keys must be collapsed and rewritten"
    );
    assert_eq!(cur, "up-secret");
    let text = String::from_utf8_lossy(&out);
    assert!(
        !text.contains("up-secret"),
        "stale duplicate leaked: {text}"
    );
    assert_eq!(
        text.matches("\"model\"").count(),
        1,
        "expected single model key: {text}"
    );
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["model"], json!("client-m"));

    let (out2, cur2, m2) =
        rewrite_nonstream_response_model(br#"{"mo\u0064el":"up-secret"}"#, "client-m");
    assert!(m2 && cur2 == "up-secret");
    let v2: Value = serde_json::from_slice(&out2).unwrap();
    assert_eq!(v2["model"], json!("client-m"));
    assert_eq!(
        String::from_utf8_lossy(&out2).matches("\"model\"").count(),
        1
    );

    let (out3, _, m3) = rewrite_nonstream_response_model(
        br#"{"model":"client-m","model":"up-secret-2","other":7}"#,
        "client-m",
    );
    assert!(m3);
    let v3: Value = serde_json::from_slice(&out3).unwrap();
    assert_eq!(v3["model"], json!("client-m"));
    assert_eq!(v3["other"], json!(7));

    let sse_dup = b"data: {\"type\":\"message\",\"message\":{\"model\":\"up-secret\",\"model\":\"up-secret-2\",\"content\":[]}}\r\n";
    let (sout, scur, sm) = rewrite_response_model(sse_dup, "client-m");
    assert!(sm && scur == "up-secret-2");
    assert!(sout.starts_with(b"data: ") && sout.ends_with(b"\r\n"));
    let sstr = String::from_utf8_lossy(&sout);
    assert!(!sstr[..sstr.len() - 2].contains('\r') && !sstr[..sstr.len() - 2].contains('\n'));
    let sv: Value = serde_json::from_str(sstr[6..sstr.len() - 2].trim()).unwrap();
    assert_eq!(sv["message"]["model"], json!("client-m"));
    assert_eq!(sstr.matches("\"model\"").count(), 1);

    let sse_esc =
        b"data: {\"type\":\"response.created\",\"response\":{\"mod\\u0065l\":\"up-resp-model\"}}\n";
    let (eout, ecur, em) = rewrite_response_model(sse_esc, "client-m");
    assert!(em && ecur == "up-resp-model");
    let ev: Value = serde_json::from_slice(&eout[6..eout.len() - 1]).unwrap();
    assert_eq!(ev["response"]["model"], json!("client-m"));

    let (same, _, smod) = rewrite_response_model(b"data: {\"model\":\"up\"}", "");
    assert!(!smod && same == b"data: {\"model\":\"up\"}");

    let (clean_out, clean_cur, clean_mod) = rewrite_response_model(
        b"data: {\"type\":\"message_start\",\"message\":{\"model\":\"up-x\"}}",
        "client-m",
    );
    assert!(clean_mod && clean_cur == "up-x");
    assert_eq!(
        clean_out,
        b"data: {\"type\":\"message_start\",\"message\":{\"model\":\"client-m\"}}"
    );
    let (ns_out, ns_cur, ns_mod) =
        rewrite_nonstream_response_model(b"{ \"model\" : \"up-x\", \"other\": 1 }", "client-m");
    assert!(ns_mod && ns_cur == "up-x");
    assert_eq!(ns_out, b"{ \"model\" : \"client-m\", \"other\": 1 }");
}

#[test]
fn redline_r1_p2_echo_max_tokens_and_reasoning_dup_escaped_keys() {
    use p429_proxy::{
        echo_max_output_tokens_in_json_object, echo_max_output_tokens_in_sse_line,
        restore_reasoning_in_json_object, restore_reasoning_in_sse_line,
    };

    let dup_line =
        b"data: {\"type\":\"response.created\",\"response\":{\"max_output_tokens\":1024,\"max_output_tokens\":9999}}\n";
    let out = echo_max_output_tokens_in_sse_line(dup_line, 1024);
    let s = String::from_utf8_lossy(&out);
    assert_eq!(s.matches("\"max_output_tokens\"").count(), 1, "{s}");
    assert!(
        s.starts_with("data: ")
            && s.ends_with("\n")
            && s[..s.len() - 1].trim_end().lines().count() == 1
    );
    let v: Value = serde_json::from_slice(&out[6..out.len() - 1]).unwrap();
    assert_eq!(v["response"]["max_output_tokens"], json!(1024));

    let esc_only = b"data: {\"response\":{\"max\\u005foutput_tokens\":888}}";
    let out_esc = echo_max_output_tokens_in_sse_line(esc_only, 1024);
    let ve: Value = serde_json::from_slice(&out_esc[6..]).unwrap();
    assert_eq!(ve["response"]["max_output_tokens"], json!(1024));
    assert_eq!(ve["response"].as_object().unwrap().len(), 1);

    let esc_resp = b"data: {\"\\u0072esponse\":{\"max_output_tokens\":5}}";
    let out_er = echo_max_output_tokens_in_sse_line(esc_resp, 1024);
    let ver: Value = serde_json::from_slice(&out_er[6..]).unwrap();
    assert_eq!(ver["response"]["max_output_tokens"], json!(1024));

    let j_esc = br#"{"max\u005foutput_tokens":888}"#;
    let out_j = echo_max_output_tokens_in_json_object(j_esc, 512);
    let vj: Value = serde_json::from_slice(&out_j).unwrap();
    assert_eq!(vj["max_output_tokens"], json!(512));

    let carve = b"data: {\"response\":{\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"max_output_tokens\":4096}}\n";
    assert_eq!(echo_max_output_tokens_in_sse_line(carve, 1024), carve);
    let carve_esc = b"data: {\"response\":{\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"max\\u005foutput_tokens\":4096}}";
    assert_eq!(
        echo_max_output_tokens_in_sse_line(carve_esc, 1024),
        carve_esc
    );
    let carve_dup = b"data: {\"response\":{\"status\":\"completed\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"max_output_tokens\":4096}}";
    assert_eq!(
        echo_max_output_tokens_in_sse_line(carve_dup, 1024),
        carve_dup
    );

    let restore = Some(br#"{"effort":"high"}"#.to_vec());
    let r_line = b"data: {\"response\":{\"reasoning\":{\"effort\":\"low\"},\"reasoning\":{\"effort\":\"low\"},\"status\":\"completed\"}}\n";
    let r_out = restore_reasoning_in_sse_line(r_line, &restore);
    let rs = String::from_utf8_lossy(&r_out);
    assert_eq!(rs.matches("\"reasoning\"").count(), 1, "{rs}");
    let rv: Value = serde_json::from_slice(&r_out[6..r_out.len() - 1]).unwrap();
    assert_eq!(rv["response"]["reasoning"]["effort"], json!("high"));

    let none_out = restore_reasoning_in_sse_line(r_line, &None);
    let nv: Value = serde_json::from_slice(&none_out[6..none_out.len() - 1]).unwrap();
    assert!(nv["response"].get("reasoning").is_none());

    let esc_rj = br#"{"re\u0061soning":{"effort":"low"},"status":"completed"}"#;
    let esc_rj_out = restore_reasoning_in_json_object(esc_rj, &None);
    let erv: Value = serde_json::from_slice(&esc_rj_out).unwrap();
    assert!(erv.get("reasoning").is_none(), "{erv}");
}

#[test]
fn redline_r1_p2_sanitize_error_json_dup_escaped_and_url_safe() {
    use p429_proxy::test_internals::sanitize_error_json_bytes;

    let dup = br#"{"type":"error","error":{"type":"rate_limit_error","code":"rate_limit_exceeded","message":"gpt-5 first","message":"gpt-5 limit at https://up.example/gpt-5?m=gpt-5"}}"#;
    let out = sanitize_error_json_bytes(dup, &["gpt-5"], "client-m");
    let s = String::from_utf8_lossy(&out);
    assert_eq!(s.matches("\"message\"").count(), 1, "{s}");
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["type"], json!("error"));
    assert_eq!(v["error"]["type"], json!("rate_limit_error"));
    assert_eq!(v["error"]["code"], json!("rate_limit_exceeded"));
    assert_eq!(
        v["error"]["message"],
        json!("client-m limit at https://up.example/gpt-5?m=gpt-5")
    );

    let esc = b"{\"error\":{\"type\":\"rate_limit_error\",\"code\":\"custom_code\",\"message\":\"x\",\"\\u006dessage\":\"fail for gpt-5 see https://a.io/gpt-5\"}}";
    let eout = sanitize_error_json_bytes(esc, &["gpt-5"], "client-m");
    let ev: Value = serde_json::from_slice(&eout).unwrap();
    assert_eq!(ev["error"]["type"], json!("rate_limit_error"));
    assert_eq!(ev["error"]["code"], json!("custom_code"));
    assert_eq!(
        ev["error"]["message"],
        json!("fail for client-m see https://a.io/gpt-5")
    );

    let esc_type = b"{\"\\u0074ype\":\"error\",\"message\":\"bad model gpt-5\"}\n";
    let tout = sanitize_error_json_bytes(esc_type, &["gpt-5"], "client-m");
    assert!(tout.ends_with(b"\n"));
    let tv: Value = serde_json::from_slice(&tout).unwrap();
    assert_eq!(tv["type"], json!("error"));
    assert_eq!(tv["message"], json!("bad model client-m"));
}

#[test]
fn redline_r1_p2_sse_error_body_with_code_for_openai_literals() {
    use p429_proxy::sse_error_body_with_code_for;

    let b = sse_error_body_with_code_for(
        "rate_limit_error",
        "rate_limit_exceeded",
        "too many requests",
        true,
        "client-m",
    );
    let s = String::from_utf8_lossy(&b);
    assert!(s.starts_with("event: response.failed\ndata: ") && s.ends_with("\n\n"));
    assert_eq!(s.matches('\n').count(), 3, "must be single-line data: {s}");
    let v = r1_p2_last_data_json(&s);
    assert_eq!(v["type"], json!("response.failed"));
    assert_eq!(v["sequence_number"], json!(0));
    assert_eq!(v["response"]["status"], json!("failed"));
    assert_eq!(v["response"]["output"], json!([]));
    assert_eq!(v["response"]["error"]["code"], json!("rate_limit_exceeded"));
    assert_eq!(
        v["response"]["error"]["message"],
        json!("too many requests")
    );
    assert_eq!(v["response"]["model"], json!("client-m"));
    assert!(v["response"]["created_at"].as_i64().unwrap_or(0) > 0);
    let id = v["response"]["id"].as_str().unwrap();
    assert!(id.starts_with("resp_") && id.len() == 29);
    assert!(id[5..].chars().all(|c| c.is_ascii_hexdigit()));
    assert!(!s.contains("p429") && !s.contains("proxy429"));

    let ctx = sse_error_body_with_code_for(
        "invalid_request_error",
        "context_length_exceeded",
        "too long",
        true,
        "client-m",
    );
    let cv = r1_p2_last_data_json(&String::from_utf8_lossy(&ctx));
    assert_eq!(cv["response"]["error"]["code"], json!("invalid_prompt"));

    for c in ["server_error", "invalid_prompt"] {
        let b = sse_error_body_with_code_for("api_error", c, "m", true, "client-m");
        let v = r1_p2_last_data_json(&String::from_utf8_lossy(&b));
        assert_eq!(v["response"]["error"]["code"], json!(c));
    }

    let ov = sse_error_body_with_code_for("overloaded_error", "", "busy", true, "");
    let ovv = r1_p2_last_data_json(&String::from_utf8_lossy(&ov));
    assert_eq!(ovv["response"]["error"]["code"], json!("server_error"));
    assert!(ovv["response"].get("model").is_none());

    let ant = sse_error_body_with_code_for(
        "rate_limit_error",
        "rate_limit_exceeded",
        "slow down",
        false,
        "client-m",
    );
    let ant_s = String::from_utf8_lossy(&ant);
    assert!(ant_s.starts_with("event: error\ndata: "));
    let av = r1_p2_last_data_json(&ant_s);
    assert_eq!(av["type"], json!("error"));
    assert_eq!(av["error"]["type"], json!("rate_limit_error"));
    assert_eq!(av["error"]["message"], json!("slow down"));

    let legacy = p429_proxy::sse_error_body_with_type("rate_limit_error", "m", true);
    let lv = r1_p2_last_data_json(&String::from_utf8_lossy(&legacy));
    assert_eq!(lv["sequence_number"], json!(0));
    assert_eq!(
        lv["response"]["error"]["code"],
        json!("rate_limit_exceeded")
    );
}

#[tokio::test]
async fn redline_r1_p2_collectors_catch_error_object_without_type_and_late_failed() {
    let rig = ProxyRig::new();
    let stats = &rig.app.recorder.stats;

    let ant_sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-m\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "data: {\"error\":{\"type\":\"rate_limit_error\",\"message\":\"rate limited raw\"}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let f1 = rig.app.recorder.new_flight();
    let mut r1 = StreamLineReader::from_bytes(ant_sse.as_bytes().to_vec());
    let cancel1 = CancellationToken::new();
    let (ok1, _, body1, err1) =
        p429_proxy::collect_stream_to_json_with_cancel(&mut r1, &[], &f1, stats, 200, &cancel1)
            .await;
    assert!(
        !ok1 && body1.is_empty(),
        "collector must never fake 200 JSON"
    );
    assert_eq!(
        err1,
        Some((
            "rate_limit_error".to_string(),
            "rate limited raw".to_string()
        ))
    );

    let flat_sse = b"data: {\"type\":\"error\",\"code\":\"rate_limit_exceeded\",\"message\":\"flat rate\"}\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n";
    let f2 = rig.app.recorder.new_flight();
    let mut r2 = StreamLineReader::from_bytes(flat_sse.to_vec());
    let cancel2 = CancellationToken::new();
    let (ok2, _, _, err2) =
        p429_proxy::collect_stream_to_json_with_cancel(&mut r2, &[], &f2, stats, 200, &cancel2)
            .await;
    assert!(!ok2);
    assert_eq!(
        err2,
        Some(("rate_limit_error".to_string(), "flat rate".to_string()))
    );

    let resp_sse = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\",\"status\":\"in_progress\",\"model\":\"m\"}}\n\n",
        "data: {\"error\":{\"type\":\"rate_limit_error\",\"message\":\"resp rate raw\"}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"status\":\"completed\",\"output\":[]}}\n\n"
    );
    let f3 = rig.app.recorder.new_flight();
    let mut r3 = StreamLineReader::from_bytes(resp_sse.as_bytes().to_vec());
    let cancel3 = CancellationToken::new();
    let (ok3, _, body3, err3) = p429_proxy::collect_responses_stream_to_json_with_cancel(
        &mut r3,
        &[],
        &f3,
        stats,
        200,
        &cancel3,
    )
    .await;
    assert!(!ok3 && body3.is_empty());
    let (t3, m3) = err3.expect("inband_err present");
    assert_eq!(t3, "rate_limit_error");
    assert_eq!(m3, "resp rate raw");

    let failed_then_completed = concat!(
        "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"id\":\"r2\",\"status\":\"failed\",\"error\":{\"code\":\"rate_limit_exceeded\",\"message\":\"failed real\"}}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r2\",\"status\":\"completed\",\"output\":[]}}\n\n"
    );
    // Both lines in head batch and in stream tail must stop at the first terminal failure.
    let f4 = rig.app.recorder.new_flight();
    let mut r4 = StreamLineReader::from_bytes(Vec::new());
    let cancel4 = CancellationToken::new();
    let (ok4, _, body4, err4) = p429_proxy::collect_responses_stream_to_json_with_cancel(
        &mut r4,
        failed_then_completed.as_bytes(),
        &f4,
        stats,
        200,
        &cancel4,
    )
    .await;
    assert!(!ok4 && body4.is_empty());
    let (t4, m4) = err4.expect("failed inband_err present");
    assert_eq!(t4, "rate_limit_exceeded");
    assert_eq!(m4, "failed real");

    let f5 = rig.app.recorder.new_flight();
    let mut r5 = StreamLineReader::from_bytes(failed_then_completed.as_bytes().to_vec());
    let cancel5 = CancellationToken::new();
    let (ok5, _, body5, err5) = p429_proxy::collect_responses_stream_to_json_with_cancel(
        &mut r5,
        &[],
        &f5,
        stats,
        200,
        &cancel5,
    )
    .await;
    assert!(!ok5 && body5.is_empty());
    assert_eq!(err5, Some((t4, m4)));
}

#[test]
fn redline_r1_p2_sse_error_lines_use_body_model_slug() {
    let rig = ProxyRig::new();
    let f = rig.app.recorder.new_flight();
    f.set_models("client-m", "client-m");
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );
    let opts = ForwardOpts::default();
    let mut proc = ForwardProcessor::new(200, &headers, &f, &rig.app.recorder.stats, &opts);

    let frame = concat!(
        "event: error\ndata: {\"model\":\"up-body-only-model\",\"error\":{\"type\":\"rate_limit_error\",\"code\":\"rate_limit_exceeded\",\"message\":\"limit for up-body-only-model at https://x.io/up-body-only-model\"}}\n\n",
        "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"model\":\"up-resp-secret\",\"status\":\"failed\",\"error\":{\"code\":\"rate_limit_exceeded\",\"message\":\"rate limit on up-resp-secret\"}}}\n\n"
    );
    let mut out = proc.push(frame.as_bytes(), &f, &rig.app.recorder.stats);
    out.extend_from_slice(&proc.finish(true, true, &f, &rig.app.recorder.stats));
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("limit for client-m at https://x.io/up-body-only-model"),
        "{s}"
    );
    assert!(s.contains("rate limit on client-m"), "{s}");
    assert!(!s.contains("limit for up-body-only-model"), "{s}");
    assert!(
        s.contains("\"type\":\"rate_limit_error\"")
            && s.contains("\"code\":\"rate_limit_exceeded\"")
    );
    r1_p2_assert_all_data_single_line_json(&s);
}

#[test]
fn redline_r1_p2_forward_processor_premature_eof_emits_terminal_error() {
    let rig = ProxyRig::new();
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );

    let partial = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"client-m\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n"
    );
    let f1 = rig.app.recorder.new_flight();
    f1.set_models("client-m", "client-m");
    let mut p1 = ForwardProcessor::new(
        200,
        &headers,
        &f1,
        &rig.app.recorder.stats,
        &ForwardOpts::default(),
    );
    let mut all = p1.push(partial.as_bytes(), &f1, &rig.app.recorder.stats);
    all.extend_from_slice(&p1.finish(true, false, &f1, &rig.app.recorder.stats));
    let s1 = String::from_utf8_lossy(&all);
    assert!(s1.contains("message_start") && s1.contains("\"text\":\"hi\""));
    assert!(!s1.contains("message_stop"));
    assert_eq!(s1.matches("event: error").count(), 1, "{s1}");
    assert!(s1.rfind("event: error").unwrap() > s1.rfind("content_block_delta").unwrap());
    let v1 = r1_p2_last_data_json(&s1);
    assert_eq!(v1["type"], json!("error"));
    assert_eq!(v1["error"]["type"], json!("api_error"));
    assert!(v1["error"]["message"].as_str().unwrap().len() > 0);
    assert!(!f1.delivered.load(Ordering::SeqCst));
    let (no_stop1, gave_up1) = f1.with_inner(|i| (i.no_stop, i.gave_up));
    assert!(no_stop1 && !gave_up1);

    let complete = format!("{partial}event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n");
    let f2 = rig.app.recorder.new_flight();
    f2.set_models("client-m", "client-m");
    let mut p2 = ForwardProcessor::new(
        200,
        &headers,
        &f2,
        &rig.app.recorder.stats,
        &ForwardOpts::default(),
    );
    let mut all2 = p2.push(complete.as_bytes(), &f2, &rig.app.recorder.stats);
    all2.extend_from_slice(&p2.finish(true, false, &f2, &rig.app.recorder.stats));
    let s2 = String::from_utf8_lossy(&all2);
    assert!(s2.contains("message_stop") && !s2.contains("event: error"));
    assert!(f2.delivered.load(Ordering::SeqCst));
    assert!(!f2.with_inner(|i| i.no_stop));

    // Genuine upstream event: error already forwarded -> never append a second generic api_error masking it.
    let up_err = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m2\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"client-m\",\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\n",
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"real upstream 429\"}}\n\n"
    );
    let f3 = rig.app.recorder.new_flight();
    f3.set_models("client-m", "client-m");
    let mut p3 = ForwardProcessor::new(
        200,
        &headers,
        &f3,
        &rig.app.recorder.stats,
        &ForwardOpts::default(),
    );
    let mut all3 = p3.push(up_err.as_bytes(), &f3, &rig.app.recorder.stats);
    all3.extend_from_slice(&p3.finish(true, false, &f3, &rig.app.recorder.stats));
    let s3 = String::from_utf8_lossy(&all3);
    assert_eq!(s3.matches("event: error").count(), 1, "{s3}");
    let v3 = r1_p2_last_data_json(&s3);
    assert_eq!(v3["error"]["type"], json!("rate_limit_error"));
    assert_eq!(v3["error"]["message"], json!("real upstream 429"));

    // Downstream cancel must not synthesize a terminal error or set no_stop.
    let f4 = rig.app.recorder.new_flight();
    f4.set_models("client-m", "client-m");
    let mut p4 = ForwardProcessor::new(
        200,
        &headers,
        &f4,
        &rig.app.recorder.stats,
        &ForwardOpts::default(),
    );
    let mut all4 = p4.push(partial.as_bytes(), &f4, &rig.app.recorder.stats);
    all4.extend_from_slice(&p4.finish(true, true, &f4, &rig.app.recorder.stats));
    assert!(!String::from_utf8_lossy(&all4).contains("event: error"));
    assert!(!f4.with_inner(|i| i.no_stop));
}

#[test]
fn redline_r1_p2_forward_processor_responses_raw_premature_eof_failed_frame() {
    let rig = ProxyRig::new();
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );
    let f = rig.app.recorder.new_flight();
    f.set_models("client-m", "up-secret-m");
    f.set_translated(TRANSLATED_RESPONSES_RAW);

    let upstream = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"sequence_number\":0,\"response\":{\"id\":\"resp_up1\",\"object\":\"response\",\"created_at\":1700000123,\"status\":\"in_progress\",\"model\":\"up-secret-m\",\"output\":[]}}\n\n",
        "event: response.in_progress\ndata: {\"type\":\"response.in_progress\",\"sequence_number\":1,\"response\":{\"id\":\"resp_up1\",\"object\":\"response\",\"created_at\":1700000123,\"status\":\"in_progress\",\"model\":\"up-secret-m\"}}\n\n",
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"sequence_number\":2,\"item_id\":\"m1\",\"delta\":\"hi\"}\n\n"
    );
    let mut proc = ForwardProcessor::new(
        200,
        &headers,
        &f,
        &rig.app.recorder.stats,
        &ForwardOpts::default(),
    );
    let mut all = proc.push(upstream.as_bytes(), &f, &rig.app.recorder.stats);
    all.extend_from_slice(&proc.finish(true, false, &f, &rig.app.recorder.stats));
    let s = String::from_utf8_lossy(&all);
    r1_p2_assert_all_data_single_line_json(&s);
    assert!(s.contains("event: response.failed"));
    let v = r1_p2_last_data_json(&s);
    assert_eq!(v["type"], json!("response.failed"));
    assert_eq!(v["sequence_number"], json!(3));
    assert_eq!(v["response"]["status"], json!("failed"));
    assert_eq!(v["response"]["error"]["code"], json!("server_error"));
    assert_eq!(v["response"]["created_at"], json!(1700000123));
    assert_eq!(v["response"]["model"], json!("client-m"));
    let id = v["response"]["id"].as_str().unwrap();
    assert!(id.starts_with("resp_") && id[5..].chars().all(|c| c.is_ascii_hexdigit()));
    assert!(!id.contains("p429") && !id.contains("proxy429"));
    assert!(!f.delivered.load(Ordering::SeqCst));
    assert!(!f.with_inner(|i| i.gave_up));
}

#[test]
fn redline_r1_p2_replace_request_model_value_handles_duplicates_and_escapes() {
    let a = p429_proxy::replace_request_model_value(
        br#"{"model":"old-a","model":"old-b","stream":true}"#,
        "new-m",
    )
    .expect("object with model returns Some");
    let av: Value = serde_json::from_slice(&a).unwrap();
    assert_eq!(av["model"], json!("new-m"));
    assert_eq!(av["stream"], json!(true));
    assert_eq!(String::from_utf8_lossy(&a).matches("\"model\"").count(), 1);

    let b = p429_proxy::request::replace_request_model_value(br#"{"\u006dodel":"old"}"#, "new-m")
        .expect("escaped model key returns Some");
    let bv: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(bv["model"], json!("new-m"));

    assert!(p429_proxy::replace_request_model_value(br#"{"stream":true}"#, "new-m").is_none());
    assert!(p429_proxy::replace_request_model_value(b"[1,2]", "new-m").is_none());
}

#[tokio::test]
async fn redline_r1_p2_test_support_502_errors_are_native_json_not_plain() {
    let rig = ProxyRig::new();
    let srv = serve_custom_handler(&rig.app, |_req| async {
        Err(ProxyError::Message(
            "dial tcp http://internal-secret.example:9000 failed".to_string(),
        ))
    })
    .await;

    let r_ant = http_post_json(
        &srv.endpoint("/v1/messages"),
        r#"{"model":"m","max_tokens":16,"messages":[]}"#,
    )
    .await;
    assert_eq!(r_ant.status, 502);
    assert!(
        r_ant.header("content-type").contains("application/json"),
        "content-type was {}",
        r_ant.header("content-type")
    );
    let vt: Value = serde_json::from_str(&r_ant.text()).unwrap();
    assert_eq!(vt["type"], json!("error"));
    assert_eq!(vt["error"]["type"], json!("api_error"));
    assert_eq!(vt["error"]["message"], json!("Internal server error"));
    assert!(!r_ant.text().contains("internal-secret"));

    let r_resp = http_post_json(
        &srv.endpoint("/v1/responses"),
        r#"{"model":"m","input":"hi"}"#,
    )
    .await;
    assert_eq!(r_resp.status, 502);
    assert!(r_resp.header("content-type").contains("application/json"));
    let vr: Value = serde_json::from_str(&r_resp.text()).unwrap();
    assert_eq!(vr["error"]["type"], json!("api_error"));
    assert_eq!(vr["error"]["message"], json!("Internal server error"));
    assert!(!r_resp.text().contains("internal-secret"));
}

#[test]
fn redline_cc1_forward_processor_saw_stop_requires_terminal_event_type() {
    let rig = ProxyRig::new();
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );

    let prose = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"client-m\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"In SSE message_stop ends the stream\"}}\n\n"
    );
    let f1 = rig.app.recorder.new_flight();
    f1.set_models("client-m", "client-m");
    let mut p1 = ForwardProcessor::new(
        200,
        &headers,
        &f1,
        &rig.app.recorder.stats,
        &ForwardOpts::default(),
    );
    let mut all = p1.push(prose.as_bytes(), &f1, &rig.app.recorder.stats);
    all.extend_from_slice(&p1.finish(true, false, &f1, &rig.app.recorder.stats));
    let s1 = String::from_utf8_lossy(&all);
    assert_eq!(
        s1.matches("event: error").count(),
        1,
        "prose mentioning message_stop before premature EOF must still emit terminal error: {s1}"
    );
    assert!(
        s1.contains("upstream stream closed before completion"),
        "{s1}"
    );
    assert!(!f1.delivered.load(Ordering::SeqCst));
    assert!(f1.with_inner(|i| i.no_stop));

    let full = format!("{prose}event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n");
    let f2 = rig.app.recorder.new_flight();
    f2.set_models("client-m", "client-m");
    let mut p2 = ForwardProcessor::new(
        200,
        &headers,
        &f2,
        &rig.app.recorder.stats,
        &ForwardOpts::default(),
    );
    let mut all2 = p2.push(full.as_bytes(), &f2, &rig.app.recorder.stats);
    all2.extend_from_slice(&p2.finish(true, false, &f2, &rig.app.recorder.stats));
    let s2 = String::from_utf8_lossy(&all2);
    assert!(!s2.contains("event: error"), "{s2}");
    assert!(f2.delivered.load(Ordering::SeqCst));
    assert!(!f2.with_inner(|i| i.no_stop));

    let raw_prose = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"sequence_number\":0,\"response\":{\"id\":\"resp_prose\",\"object\":\"response\",\"created_at\":1700000123,\"status\":\"in_progress\",\"model\":\"client-m\",\"output\":[]}}\n\n",
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"sequence_number\":1,\"item_id\":\"m1\",\"delta\":\"response.completed is the terminal event\"}\n\n"
    );
    let f3 = rig.app.recorder.new_flight();
    f3.set_models("client-m", "client-m");
    f3.set_translated("responses-raw");
    let mut p3 = ForwardProcessor::new(
        200,
        &headers,
        &f3,
        &rig.app.recorder.stats,
        &ForwardOpts::default(),
    );
    let mut all3 = p3.push(raw_prose.as_bytes(), &f3, &rig.app.recorder.stats);
    all3.extend_from_slice(&p3.finish(true, false, &f3, &rig.app.recorder.stats));
    let s3 = String::from_utf8_lossy(&all3);
    assert!(s3.contains("event: response.failed"), "{s3}");
    assert!(!f3.delivered.load(Ordering::SeqCst));
    assert!(f3.with_inner(|i| i.no_stop));
}

#[test]
fn redline_cc1_forward_processor_guard_not_replaced_still_emits_premature_eof_error() {
    let rig = ProxyRig::new();
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );
    let sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"client-m\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"web_search_tool_result\",\"tool_use_id\":\"srvtoolu_1\",\"content\":[{\"type\":\"web_search_result\",\"url\":\"https://a.example\",\"title\":\"A\"}]}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Partial answer\"}}\n\n"
    );
    let f = rig.app.recorder.new_flight();
    f.set_models("client-m", "client-m");
    f.set_search_guard_armed(true);
    let mut p = ForwardProcessor::new(
        200,
        &headers,
        &f,
        &rig.app.recorder.stats,
        &ForwardOpts::default(),
    );
    let mut all = p.push(sse.as_bytes(), &f, &rig.app.recorder.stats);
    all.extend_from_slice(&p.finish(true, false, &f, &rig.app.recorder.stats));
    let s = String::from_utf8_lossy(&all);
    assert!(s.contains("web_search_tool_result"), "{s}");
    assert!(s.contains("Partial answer"), "{s}");
    assert_eq!(
        s.matches("event: error").count(),
        1,
        "guard armed but never replaced must still emit premature-EOF error: {s}"
    );
    assert!(
        s.rfind("event: error").unwrap() > s.rfind("content_block_delta").unwrap(),
        "{s}"
    );
    assert!(!f.delivered.load(Ordering::SeqCst));
}

#[test]
fn redline_cc1_forward_processor_multiline_data_rewrite_and_slug() {
    let rig = ProxyRig::new();
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );
    let f = rig.app.recorder.new_flight();
    f.set_models("client-m", "up-secret");
    let upstream = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\n",
        "data: \"message\":{\"id\":\"m1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-secret\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"code\":\"rate_limit_exceeded\",\n",
        "data: \"message\":\"limit for up-secret\"}}\n\n"
    );
    let mut p = ForwardProcessor::new(
        200,
        &headers,
        &f,
        &rig.app.recorder.stats,
        &ForwardOpts::default(),
    );
    let mut all = p.push(upstream.as_bytes(), &f, &rig.app.recorder.stats);
    all.extend_from_slice(&p.finish(true, false, &f, &rig.app.recorder.stats));
    let s = String::from_utf8_lossy(&all);
    r1_p2_assert_all_data_single_line_json(&s);
    assert!(s.contains("\"model\":\"client-m\""), "{s}");
    assert!(!s.contains("up-secret"), "{s}");
    assert!(s.contains("\"type\":\"rate_limit_error\""), "{s}");
    assert!(s.contains("limit for client-m"), "{s}");
    assert_eq!(s.matches("event: error").count(), 1, "{s}");
    assert!(!f.delivered.load(Ordering::SeqCst));
}

#[tokio::test]
async fn redline_cc1_collectors_treat_bare_event_error_as_inband_error() {
    let rig = ProxyRig::new();
    let stats = &rig.app.recorder.stats;

    let sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"model\":\"up\"}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: error\ndata: {\"message\":\"quota exhausted for up-secret\"}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let f1 = rig.app.recorder.new_flight();
    let mut r1 = StreamLineReader::from_bytes(sse.as_bytes().to_vec());
    let cancel1 = CancellationToken::new();
    let (ok1, _, body1, err1) =
        p429_proxy::collect_stream_to_json_with_cancel(&mut r1, &[], &f1, stats, 200, &cancel1)
            .await;
    assert!(
        !ok1 && body1.is_empty(),
        "bare event: error must never become 200 message JSON"
    );
    let (t1, m1) = err1.expect("inband err");
    assert_eq!(t1, "api_error");
    assert_eq!(m1, "quota exhausted for up-secret");

    let resp_sse = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"sequence_number\":0,\"response\":{\"id\":\"r1\",\"status\":\"in_progress\",\"model\":\"up\"}}\n\n",
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"sequence_number\":1,\"delta\":\"hi\"}\n\n",
        "event: error\ndata: upstream exploded text\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"sequence_number\":2,\"response\":{\"id\":\"r1\",\"status\":\"completed\",\"output\":[]}}\n\n"
    );
    let f2 = rig.app.recorder.new_flight();
    let mut r2 = StreamLineReader::from_bytes(resp_sse.as_bytes().to_vec());
    let cancel2 = CancellationToken::new();
    let (ok2, _, body2, err2) = p429_proxy::collect_responses_stream_to_json_with_cancel(
        &mut r2,
        &[],
        &f2,
        stats,
        200,
        &cancel2,
    )
    .await;
    assert!(
        !ok2 && body2.is_empty(),
        "bare event: error must never become 200 completed JSON"
    );
    let (t2, m2) = err2.expect("inband err2");
    assert_eq!(t2, "api_error");
    assert_eq!(m2, "upstream exploded text");
}

#[tokio::test]
async fn redline_cc1_peek_error_head_reads_past_leading_keepalive_blocks() {
    let body = concat!(
        ": keepalive\n\n",
        "event: ping\ndata: {\"type\":\"ping\"}\n\n",
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"RPM quota of 50 exceeded for org X\"}}\n\n"
    );
    let cancel = CancellationToken::new();
    let mut r = StreamLineReader::from_bytes(body.as_bytes().to_vec());
    let h = p429_proxy::peek_error_head_cancellable(&mut r, 65536, &cancel).await;
    let det = p429_translate::extract_upstream_error_detail(&h)
        .expect("real error detail found past leading blocks");
    assert_eq!(det.message, "RPM quota of 50 exceeded for org X");
    let (_, m) = p429_translate::extract_upstream_error(&h).expect("error pair");
    assert_eq!(m, "RPM quota of 50 exceeded for org X");
}

#[test]
fn redline_cc1_forward_processor_responses_raw_upstream_event_error_not_double_terminal() {
    let rig = ProxyRig::new();
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );
    let f = rig.app.recorder.new_flight();
    f.set_models("client-m", "up-secret");
    f.set_translated("responses-raw");
    let upstream = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"sequence_number\":0,\"response\":{\"id\":\"resp_e1\",\"object\":\"response\",\"created_at\":1700000123,\"status\":\"in_progress\",\"model\":\"up-secret\",\"output\":[]}}\n\n",
        "event: error\ndata: {\"type\":\"error\",\"code\":\"rate_limit_exceeded\",\"message\":\"limit on up-secret\"}\n\n"
    );
    let mut p = ForwardProcessor::new(
        200,
        &headers,
        &f,
        &rig.app.recorder.stats,
        &ForwardOpts::default(),
    );
    let mut all = p.push(upstream.as_bytes(), &f, &rig.app.recorder.stats);
    all.extend_from_slice(&p.finish(true, false, &f, &rig.app.recorder.stats));
    let s = String::from_utf8_lossy(&all);
    assert!(s.contains("event: error"), "{s}");
    assert!(
        !s.contains("response.failed") && !s.contains("upstream stream closed before completion"),
        "must not append a generic terminal after upstream event: error: {s}"
    );
    assert!(!s.contains("up-secret"), "{s}");
    assert!(s.contains("limit on client-m"), "{s}");
    assert!(!f.delivered.load(Ordering::SeqCst));
    assert!(f.with_inner(|i| i.no_stop));
}

#[tokio::test]
async fn redline_cc4_responses_collector_observes_error_after_completed() {
    let rig = ProxyRig::new();
    let stats = &rig.app.recorder.stats;
    let sse = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"sequence_number\":0,\"response\":{\"id\":\"r_tr\",\"status\":\"in_progress\",\"model\":\"up\"}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"sequence_number\":1,\"response\":{\"id\":\"r_tr\",\"status\":\"completed\",\"model\":\"up\",\"output\":[]}}\n\n",
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"late error after completed\"}}\n\n"
    );
    let f = rig.app.recorder.new_flight();
    let mut r = StreamLineReader::from_bytes(sse.as_bytes().to_vec());
    let cancel = CancellationToken::new();
    let (ok, _, body, err) = p429_proxy::collect_responses_stream_to_json_with_cancel(
        &mut r,
        &[],
        &f,
        stats,
        200,
        &cancel,
    )
    .await;
    assert!(
        !ok && body.is_empty(),
        "a trailing in-band error after response.completed must never become 200 JSON"
    );
    let (typ, msg) = err.expect("trailing error must surface as inband error");
    assert_eq!(typ, "rate_limit_error");
    assert_eq!(msg, "late error after completed");
}

#[tokio::test]
async fn redline_cc4_responses_collector_trailing_failed_after_completed() {
    let rig = ProxyRig::new();
    let stats = &rig.app.recorder.stats;
    let sse = concat!(
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"sequence_number\":0,\"response\":{\"id\":\"r_tr2\",\"status\":\"completed\",\"model\":\"up\",\"output\":[]}}\n\n",
        "event: response.failed\ndata: {\"type\":\"response.failed\",\"sequence_number\":1,\"response\":{\"id\":\"r_tr2\",\"status\":\"failed\",\"model\":\"up\",\"output\":[],\"error\":{\"code\":\"server_error\",\"message\":\"late failed after completed\"}}}\n\n"
    );
    let f = rig.app.recorder.new_flight();
    let mut r = StreamLineReader::from_bytes(sse.as_bytes().to_vec());
    let cancel = CancellationToken::new();
    let (ok, _, body, err) = p429_proxy::collect_responses_stream_to_json_with_cancel(
        &mut r,
        &[],
        &f,
        stats,
        200,
        &cancel,
    )
    .await;
    assert!(
        !ok && body.is_empty(),
        "a trailing response.failed after response.completed must never become 200 JSON"
    );
    let (typ, msg) = err.expect("trailing response.failed must surface as inband error");
    assert_eq!(typ, "server_error");
    assert_eq!(msg, "late failed after completed");
}
