use crate::support::*;

// Ported from Go internal/proxy/responses_effort_echo_e2e_test.go.

fn as_obj(v: Option<&Value>) -> Option<&serde_json::Map<String, Value>> {
    v.and_then(|v| v.as_object())
}

fn obj_str(obj: Option<&serde_json::Map<String, Value>>, key: &str) -> String {
    obj.and_then(|m| m.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// Go `runResponsesEffortEcho` helper (responses_effort_echo_e2e_test.go:20-56).
async fn run_responses_effort_echo(effort: &str, client_body: &str) -> (String, Value) {
    let upstream = spawn_sync_upstream(|_req| MockResp::sse(&test_sse_all_blocks())).await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "fable*".to_string(),
            url: upstream.base_url.clone(),
            model: "deepseek-flash".to_string(),
            thinking: "adaptive".to_string(),
            effort: effort.to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let srv = serve_responses_lane(&rig.app).await;
    let out = post_json_to_server(&srv, "/v1/responses", client_body).await;
    let resp: Value = serde_json::from_slice(&out.body)
        .unwrap_or_else(|e| panic!("响应不是 JSON: {e} ({})", out.text()));
    let upstream_body = upstream
        .bodies()
        .into_iter()
        .next()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    (upstream_body, resp)
}

/// `TestResponsesEffortEchoPinnedUpstream` (responses_effort_echo_e2e_test.go:60-78).
#[tokio::test]
async fn test_responses_effort_echo_pinned_upstream() {
    let (upstream, resp) = run_responses_effort_echo(
        "max",
        r#"{"model":"fable","input":"hi","reasoning":{"effort":"low","summary":"concise"}}"#,
    )
    .await;
    assert!(
        upstream.contains(r#""effort":"max""#) && !upstream.contains(r#""effort":"low""#),
        "上游应被 pin 到 max: {upstream}"
    );
    let r = as_obj(resp.get("reasoning"));
    assert_eq!(
        obj_str(r, "effort"),
        "low",
        "reasoning.effort={:?}, want 客户端原值 low（上游 pin 不影响下游回显）: {}",
        obj_str(r, "effort"),
        resp.get("reasoning")
            .map(|v| v.to_string())
            .unwrap_or_default()
    );
    assert_eq!(
        obj_str(r, "summary"),
        "concise",
        "reasoning.summary 应原样回传: {}",
        resp.get("reasoning")
            .map(|v| v.to_string())
            .unwrap_or_default()
    );
}

/// `TestResponsesEffortEchoPinnedAlreadyAtLevel` (responses_effort_echo_e2e_test.go:79-91).
#[tokio::test]
async fn test_responses_effort_echo_pinned_already_at_level() {
    let (upstream, resp) = run_responses_effort_echo(
        "max",
        r#"{"model":"fable","input":"hi","reasoning":{"effort":"xhigh"}}"#,
    )
    .await;
    assert!(
        upstream.contains(r#""effort":"max""#) && !upstream.contains(r#""effort":"xhigh""#),
        "上游应为 xhigh→max: {upstream}"
    );
    let r = as_obj(resp.get("reasoning"));
    assert_eq!(
        obj_str(r, "effort"),
        "xhigh",
        "reasoning.effort={:?}, want 客户端原值 xhigh（即使上游 pin 到 max）: {}",
        obj_str(r, "effort"),
        resp.get("reasoning")
            .map(|v| v.to_string())
            .unwrap_or_default()
    );
}

/// `TestResponsesEffortEchoNoPin` (responses_effort_echo_e2e_test.go:92-108).
#[tokio::test]
async fn test_responses_effort_echo_no_pin() {
    let (upstream, resp) = run_responses_effort_echo(
        "",
        r#"{"model":"fable","input":"hi","reasoning":{"effort":"xhigh"}}"#,
    )
    .await;
    assert!(
        upstream.contains(r#""effort":"max""#),
        "上游应收到 xhigh→max 的 adaptive effort: {upstream}"
    );
    let r = as_obj(resp.get("reasoning"));
    assert_eq!(
        obj_str(r, "effort"),
        "xhigh",
        "无 pin 时 reasoning.effort={:?}, want 客户端所发 xhigh: {}",
        obj_str(r, "effort"),
        resp.get("reasoning")
            .map(|v| v.to_string())
            .unwrap_or_default()
    );
    assert!(
        !r.map(|m| m.contains_key("summary")).unwrap_or(false),
        "客户端没发 summary，echo 不应凭空补: {}",
        resp.get("reasoning")
            .map(|v| v.to_string())
            .unwrap_or_default()
    );
}

/// `TestResponsesEffortEchoAbsent` (responses_effort_echo_e2e_test.go:109-121).
#[tokio::test]
async fn test_responses_effort_echo_absent() {
    let (_upstream, resp) =
        run_responses_effort_echo("", r#"{"model":"fable","input":"hi"}"#).await;
    assert!(
        resp.get("reasoning").is_none(),
        "未请求 reasoning 且无 pin 时不应出现 reasoning 字段: {}",
        resp.get("reasoning")
            .map(|v| v.to_string())
            .unwrap_or_default()
    );

    let (_upstream, pinned_resp) =
        run_responses_effort_echo("max", r#"{"model":"fable","input":"hi"}"#).await;
    assert!(
        pinned_resp.get("reasoning").is_none(),
        "客户端未发 reasoning 时即使上游 pin 了 effort 也不得凭空回显: {}",
        pinned_resp
    );
}

/// Maps historical Go ID `TestResponsesEffortEchoClearedByThinkingOffFallback`
/// (responses_effort_echo_e2e_test.go:122-192); Rust name states actual red-line behavior.
/// Upstream thinking-off fallback never touches downstream `reasoning` echo, so
/// `effort` stays client-original `"high"` and `summary` stays `"concise"`. Do not revert to Go clear.
#[tokio::test]
async fn test_responses_effort_echo_preserved_by_thinking_off_fallback() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_in = hits.clone();
    let upstream = spawn_custom_upstream(move |_req: MockReq| {
        let n = hits_in.fetch_add(1, Ordering::SeqCst) + 1;
        async move {
            if n == 1 {
                MockResp::json(
                    400,
                    r#"{"type":"error","error":{"type":"invalid_request_error","message":"thinking is not allowed without signed history"}}"#,
                )
            } else {
                MockResp::sse(&test_sse_all_blocks())
            }
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "fable*".to_string(),
            url: upstream.base_url.clone(),
            model: "deepseek-flash".to_string(),
            thinking: "adaptive".to_string(),
            effort: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let srv = serve_responses_lane(&rig.app).await;
    let client_body = r#"{"model":"fable","input":[
		{"type":"message","role":"user","content":"查天气"},
		{"type":"function_call","call_id":"c1","name":"get_weather","arguments":"{\"city\":\"北京\"}"},
		{"type":"function_call_output","call_id":"c1","output":"晴"}
	],"reasoning":{"effort":"high","summary":"concise"}}"#;
    let out = post_json_to_server(&srv, "/v1/responses", client_body).await;

    let calls = upstream.hit_count();
    assert_eq!(
        calls, 2,
        "上游请求数={}, want 2（400 后兜底重试一次）",
        calls
    );
    let bodies = upstream.bodies();
    assert!(bodies.len() >= 2, "上游请求体数={}, want 2", bodies.len());
    let first_body: Value = serde_json::from_slice(&bodies[0]).unwrap_or(Value::Null);
    let second_body: Value = serde_json::from_slice(&bodies[1]).unwrap_or(Value::Null);

    let first_effort = first_body
        .get("output_config")
        .and_then(|v| v.get("effort"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    assert_eq!(
        first_effort,
        "max",
        "首次发往上游请求体的 effort 应为 pin 后的 max（仅上游请求；下游 reasoning 回显见下断言，保持客户端 high）: {}",
        first_body
            .get("output_config")
            .map(|v| v.to_string())
            .unwrap_or_default()
    );

    let second_thinking_type = second_body
        .get("thinking")
        .and_then(|v| v.get("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let second_output_config_non_null = second_body
        .get("output_config")
        .map(|v| !v.is_null())
        .unwrap_or(false);
    assert!(
        second_thinking_type == "disabled" && !second_output_config_non_null,
        "兜底重发应为 thinking-off 且无 output_config: {second_body}"
    );

    assert_eq!(
        out.status,
        200,
        "客户端状态={}, want 200: {}",
        out.status,
        out.text()
    );
    let resp: Value = serde_json::from_slice(&out.body)
        .unwrap_or_else(|e| panic!("响应不是 JSON: {e} ({})", out.text()));
    let r = as_obj(resp.get("reasoning"));
    assert_eq!(
        obj_str(r, "effort"),
        "high",
        "上游兜底转 thinking-off 不影响下游回显，reasoning.effort 仍为客户端原值 high: {}",
        resp.get("reasoning")
            .map(|v| v.to_string())
            .unwrap_or_default()
    );
    assert_eq!(
        obj_str(r, "summary"),
        "concise",
        "reasoning.summary 应保留: {}",
        resp.get("reasoning")
            .map(|v| v.to_string())
            .unwrap_or_default()
    );
}
