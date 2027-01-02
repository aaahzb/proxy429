use crate::support::*;
use p429_jsonutil::to_int64;

const EFFORT_NONE_BODY: &str =
    r#"{"model":"gpt-5-codex","input":"hi","reasoning":{"effort":"none"}}"#;

const TOOL_CONTINUATION_EFFORT_MAX: &str = r#"{"model":"gpt-5-codex","input":[
		{"type":"message","role":"user","content":"查天气"},
		{"type":"function_call","call_id":"c1","name":"get_weather","arguments":"{\"city\":\"北京\"}"},
		{"type":"function_call_output","call_id":"c1","output":"晴"}
	],"reasoning":{"effort":"max"}}"#;

async fn spawn_recording_mock<F>(
    reply: F,
) -> (
    RunningMockServer,
    Arc<Mutex<Vec<JsonMap<String, Value>>>>,
    Arc<AtomicUsize>,
)
where
    F: Fn(usize, &JsonMap<String, Value>) -> MockResp + Send + Sync + 'static,
{
    let bodies = Arc::new(Mutex::new(Vec::<JsonMap<String, Value>>::new()));
    let bodies_c = bodies.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    let reply = Arc::new(reply);
    let server = spawn_custom_upstream(move |req: MockReq| {
        let bodies = bodies_c.clone();
        let calls = calls_c.clone();
        let reply = reply.clone();
        async move {
            let m = match serde_json::from_slice::<Value>(&req.body) {
                Ok(Value::Object(m)) => m,
                _ => JsonMap::new(),
            };
            let idx = calls.fetch_add(1, Ordering::SeqCst);
            bodies.lock().push(m.clone());
            reply(idx, &m)
        }
    })
    .await;
    (server, bodies, calls)
}

fn thinking_obj(m: &JsonMap<String, Value>) -> Option<&JsonMap<String, Value>> {
    m.get("thinking").and_then(|v| v.as_object())
}

fn thinking_type(m: &JsonMap<String, Value>) -> String {
    thinking_obj(m)
        .and_then(|t| t.get("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn thinking_budget(m: &JsonMap<String, Value>) -> i64 {
    thinking_obj(m)
        .and_then(|t| t.get("budget_tokens"))
        .map(to_int64)
        .unwrap_or(0)
}

fn parse_response_json(resp: &RespOut) -> JsonMap<String, Value> {
    match serde_json::from_slice::<Value>(&resp.body) {
        Ok(Value::Object(m)) => m,
        Ok(other) => panic!(
            "响应不是 JSON: expected object, got {other} ({})",
            resp.text()
        ),
        Err(e) => panic!("响应不是 JSON: {} ({})", e, resp.text()),
    }
}

fn output_has_reasoning(out: &JsonMap<String, Value>) -> bool {
    out.get("output")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .any(|it| it.get("type").and_then(|v| v.as_str()) == Some("reasoning"))
        })
        .unwrap_or(false)
}

fn translate_route_cfg(base: &str) -> Config {
    Config {
        upstream: base.to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "gpt-5*".to_string(),
            url: base.to_string(),
            model: "deepseek-v4-flash".to_string(),
            convert_off2low: "translate".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    }
}

fn default_route_cfg(base: &str) -> Config {
    Config {
        upstream: base.to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "gpt-5*".to_string(),
            url: base.to_string(),
            model: "deepseek-v4-flash".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    }
}

#[test]
fn test_disable_thinking_in_body_compact_change_value_delete_tail_key() {
    let src = r#"{"model":"x","thinking":{"type":"enabled","budget_tokens":2048},"output_config":{"effort":"low"}}"#;
    let want = r#"{"model":"x","thinking":{"type":"disabled"}}"#;
    let (got, ok) = disableThinkingInBody(src.as_bytes());
    assert!(ok, "ok={} want true", ok);
    let got_str = String::from_utf8_lossy(&got);
    assert_eq!(got_str, want, "got  {:?}\nwant {:?}", got_str, want);
    assert!(
        serde_json::from_slice::<Value>(&got).is_ok(),
        "输出不是合法 JSON"
    );
}

#[test]
fn test_disable_thinking_in_body_multiline_delete_middle_key() {
    let src = "{\n  \"model\": \"x\",\n  \"output_config\": {\"effort\": \"low\"},\n  \"thinking\": {\"type\": \"adaptive\"}\n}\n";
    let want = "{\n  \"model\": \"x\",\n  \"thinking\": {\"type\":\"disabled\"}\n}\n";
    let (got, ok) = disableThinkingInBody(src.as_bytes());
    assert!(ok, "ok={} want true", ok);
    let got_str = String::from_utf8_lossy(&got);
    assert_eq!(got_str, want, "got  {:?}\nwant {:?}", got_str, want);
    assert!(
        serde_json::from_slice::<Value>(&got).is_ok(),
        "输出不是合法 JSON"
    );
}

#[test]
fn test_disable_thinking_in_body_no_output_config() {
    let src = r#"{"thinking":{"type":"enabled","budget_tokens":2048}}"#;
    let want = r#"{"thinking":{"type":"disabled"}}"#;
    let (got, ok) = disableThinkingInBody(src.as_bytes());
    assert!(ok, "ok={} want true", ok);
    let got_str = String::from_utf8_lossy(&got);
    assert_eq!(got_str, want, "got  {:?}\nwant {:?}", got_str, want);
    assert!(
        serde_json::from_slice::<Value>(&got).is_ok(),
        "输出不是合法 JSON"
    );
}

#[test]
fn test_disable_thinking_in_body_non_object() {
    let (got, ok) = disableThinkingInBody(b"[]");
    assert!(!ok, "ok={} want false", ok);
    let _ = got;
}

#[tokio::test]
async fn test_none2low_fallback_retry() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let sse_all = test_sse_all_blocks();
    let (mock, bodies, calls) = spawn_recording_mock(move |n, _m| {
        if n == 0 {
            MockResp::sse("event: error\ndata: {\"type\":\"error\",\"error\":{\"message\":\"thinking is not allowed without signed history\"}}\n\n")
        } else {
            MockResp::sse(&sse_all)
        }
    })
    .await;
    rig.app.config.store(translate_route_cfg(&mock.base_url));
    let srv = serve_responses_lane(&rig.app).await;

    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(&srv.endpoint("/v1/responses"), EFFORT_NONE_BODY),
    )
    .await
    .expect("request failed: timeout");

    let captured = bodies.lock().clone();
    let first = &captured[0];
    assert!(
        thinking_type(first) == "enabled" && thinking_budget(first) == 131071,
        "首请求 thinking={:?}, want enabled/131071",
        first.get("thinking")
    );

    let calls_now = calls.load(Ordering::SeqCst);
    assert_eq!(
        calls_now, 2,
        "上游请求数={}, want 2（兜底重试一次）",
        calls_now
    );
    let second = &captured[1];
    assert_eq!(
        thinking_type(second),
        "disabled",
        "兜底重发 thinking={:?}, want disabled",
        second.get("thinking")
    );
    assert!(
        second.get("output_config").map_or(true, |v| v.is_null()),
        "兜底重发不应带 output_config: {:?}",
        second.get("output_config")
    );
    assert_eq!(
        resp.status,
        200,
        "客户端状态={}, want 200: {}",
        resp.status,
        resp.text()
    );
    let out = parse_response_json(&resp);
    let output_len = out
        .get("output")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    assert_eq!(
        output_len,
        6,
        "output 数={}, want 6（兜底真关思考后按未剥离透传：上游未遵从 thinking:disabled 的思考块转为 reasoning 项保留，不重剥）: {:?}",
        output_len,
        out.get("output")
    );
    assert_eq!(
        out.get("reasoning"),
        Some(&serde_json::json!({"effort": "none"})),
        "兜底后下游 reasoning 回显必须仍是客户端原值 none: {out:?}"
    );
    let want_details = serde_json::json!({"reasoning_tokens": 0});
    assert_eq!(
        out.get("usage")
            .and_then(|u| u.get("output_tokens_details")),
        Some(&want_details),
        "兜底后未剥离回复必须恢复非剥离 usage 结构（含 output_tokens_details）: {out:?}"
    );
}

#[tokio::test]
// Positive HTTP 400 trigger case; 400-only restriction is NOT the spec. HTTP 200 SSE `event: error`
// also triggers fallback (sibling `test_none2low_fallback_retry` and redline tests), with or without
// `"thinking"` in the upstream error message, at most once per request.
async fn test_none2low_fallback_on_400() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let sse_all = test_sse_all_blocks();
    let (mock, bodies, calls) = spawn_recording_mock(move |n, _m| {
        if n == 0 {
            MockResp::json(
                400,
                r#"{"type":"error","error":{"type":"invalid_request_error","message":"thinking is not allowed without signed history"}}"#,
            )
        } else {
            MockResp::sse(&sse_all)
        }
    })
    .await;
    rig.app.config.store(translate_route_cfg(&mock.base_url));
    let srv = serve_responses_lane(&rig.app).await;

    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(&srv.endpoint("/v1/responses"), EFFORT_NONE_BODY),
    )
    .await
    .expect("request failed: timeout");

    let captured = bodies.lock().clone();
    let calls_now = calls.load(Ordering::SeqCst);
    assert_eq!(
        calls_now, 2,
        "上游请求数={}, want 2（400 也必须先走一次兜底，不能被快停吞掉）",
        calls_now
    );
    let second = &captured[1];
    assert_eq!(
        thinking_type(second),
        "disabled",
        "兜底重发 thinking={:?}, want disabled",
        second.get("thinking")
    );
    assert_eq!(
        resp.status,
        200,
        "客户端状态={}, want 200: {}",
        resp.status,
        resp.text()
    );
}

#[tokio::test]
async fn test_none2low_try_on_no_strip() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let sse_all = test_sse_all_blocks();
    let (mock, bodies, _calls) = spawn_recording_mock(move |_n, _m| MockResp::sse(&sse_all)).await;
    rig.app.config.store(translate_route_cfg(&mock.base_url));
    let srv = serve_responses_lane(&rig.app).await;

    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(&srv.endpoint("/v1/responses"), TOOL_CONTINUATION_EFFORT_MAX),
    )
    .await
    .expect("request failed: timeout");

    assert_eq!(
        resp.status,
        200,
        "客户端状态={}, want 200: {}",
        resp.status,
        resp.text()
    );
    let captured = bodies.lock().clone();
    let got_body = &captured[0];
    assert!(
        thinking_type(got_body) == "enabled" && thinking_budget(got_body) == 131071,
        "上游 thinking={:?}, want enabled/131071（uncapped 理论预算 max_tokens-1，不再被档位表或 32000/2 压顶）",
        got_body.get("thinking")
    );
    let out = parse_response_json(&resp);
    assert!(
        output_has_reasoning(&out),
        "兜底开思考不得剥思考块: output={:?}",
        out.get("output")
    );
}

#[tokio::test]
async fn test_none2low_off_by_default() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let sse_all = test_sse_all_blocks();
    let (mock, bodies, _calls) = spawn_recording_mock(move |_n, _m| MockResp::sse(&sse_all)).await;
    rig.app.config.store(default_route_cfg(&mock.base_url));
    let srv = serve_responses_lane(&rig.app).await;

    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(&srv.endpoint("/v1/responses"), EFFORT_NONE_BODY),
    )
    .await
    .expect("request failed: timeout");
    let _ = resp.text();
    let captured = bodies.lock().clone();
    let got_body = &captured[0];
    assert_eq!(
        thinking_type(got_body),
        "disabled",
        "未设 convertOff2Low 时上游 thinking={:?}, want disabled（不升级）",
        got_body.get("thinking")
    );
}

#[tokio::test]
async fn test_none2low_all_also_translates() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let sse_all = test_sse_all_blocks();
    let (mock, bodies, _calls) = spawn_recording_mock(move |_n, _m| MockResp::sse(&sse_all)).await;
    rig.app.config.store(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "gpt-5*".to_string(),
            url: mock.base_url.clone(),
            model: "deepseek-v4-flash".to_string(),
            convert_off2low: "all".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv = serve_responses_lane(&rig.app).await;

    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(&srv.endpoint("/v1/responses"), EFFORT_NONE_BODY),
    )
    .await
    .expect("request failed: timeout");
    let _ = resp.text();
    let captured = bodies.lock().clone();
    let got_body = &captured[0];
    assert!(
        thinking_type(got_body) == "enabled" && thinking_budget(got_body) == 131071,
        "convertOff2Low:\"all\" 在翻译口也应升级: thinking={:?}, want enabled/131071",
        got_body.get("thinking")
    );
}

#[tokio::test]
async fn test_none2low_fast_route_flag() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let sse_all = test_sse_all_blocks();
    let (mock, bodies, _calls) = spawn_recording_mock(move |_n, _m| MockResp::sse(&sse_all)).await;
    rig.app.config.store(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "*".to_string(),
            url: mock.base_url.clone(),
            model: "deepseek-v4-flash".to_string(),
            ..Default::default()
        }],
        fast_route: Some(FastRoute {
            url: mock.base_url.clone(),
            model: "deepseek-v4-flash".to_string(),
            convert_off2low: "translate".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    });
    let srv = serve_responses_lane(&rig.app).await;

    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(
            &srv.endpoint("/v1/responses"),
            r#"{"model":"fast_route","input":"hi","reasoning":{"effort":"none"}}"#,
        ),
    )
    .await
    .expect("request failed: timeout");
    let _ = resp.text();
    let captured = bodies.lock().clone();
    let got_body = &captured[0];
    assert!(
        thinking_type(got_body) == "enabled" && thinking_budget(got_body) == 131071,
        "fast_route 自带 convertOff2Low 应升级: thinking={:?}, want enabled/131071",
        got_body.get("thinking")
    );
}

#[tokio::test]
async fn test_allow_no_think_block_default_end_to_end() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let sse_all = test_sse_all_blocks();
    let (mock, bodies, _calls) = spawn_recording_mock(move |_n, _m| MockResp::sse(&sse_all)).await;
    rig.app.config.store(default_route_cfg(&mock.base_url));
    let srv = serve_responses_lane(&rig.app).await;

    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(&srv.endpoint("/v1/responses"), TOOL_CONTINUATION_EFFORT_MAX),
    )
    .await
    .expect("request failed: timeout");

    assert_eq!(
        resp.status,
        200,
        "客户端状态={}, want 200: {}",
        resp.status,
        resp.text()
    );
    let captured = bodies.lock().clone();
    let got_body = &captured[0];
    assert!(
        thinking_type(got_body) == "enabled" && thinking_budget(got_body) == 131071,
        "默认 true: 上游 thinking={:?}, want enabled/131071（uncapped 理论预算 max_tokens-1，不再被档位表或 32000/2 压顶）",
        got_body.get("thinking")
    );
    let out = parse_response_json(&resp);
    assert!(
        output_has_reasoning(&out),
        "默认 true: output 应有 reasoning 项（兜底开思考不剥离）: {:?}",
        out.get("output")
    );
}

#[tokio::test]
async fn test_allow_no_think_block_false_end_to_end() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let sse_all = test_sse_all_blocks();
    let (mock, bodies, _calls) = spawn_recording_mock(move |_n, _m| MockResp::sse(&sse_all)).await;
    let mut cfg = default_route_cfg(&mock.base_url);
    cfg.allow_no_think_block4_anthropic = Some(false);
    rig.app.config.store(cfg);
    let srv = serve_responses_lane(&rig.app).await;

    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(&srv.endpoint("/v1/responses"), TOOL_CONTINUATION_EFFORT_MAX),
    )
    .await
    .expect("request failed: timeout");
    let _ = resp.text();
    assert_eq!(resp.status, 200, "客户端状态={}, want 200", resp.status);
    let captured = bodies.lock().clone();
    let got_body = &captured[0];
    assert!(
        got_body.get("thinking").map_or(true, |v| v.is_null()),
        "false: 上游不应带 thinking 字段: {:?}",
        got_body.get("thinking")
    );
}
