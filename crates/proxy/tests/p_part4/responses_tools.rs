use crate::common::*;
use crate::support::*;

/// Go `additionalToolsRequest` (`responses_additional_tools_test.go:19-29`): Codex's deferred-tool
/// container with namespace custom/function children.
const ADDITIONAL_TOOLS_REQUEST: &str = concat!(
    r#"{"model":"gpt-6.2-sol","stream":true,"input":["#,
    r#"{"type":"additional_tools","role":"developer","tools":["#,
    r#"{"type":"namespace","name":"functions","description":"","tools":["#,
    r#"{"type":"custom","name":"exec","description":"run js","format":{"type":"grammar"}}]},"#,
    r#"{"type":"namespace","name":"clock","description":"","tools":["#,
    r#"{"type":"function","name":"sleep","parameters":{"type":"object","properties":{"duration_ms":{"type":"number"}},"required":["duration_ms"]}}]}"#,
    r#"]},"#,
    r#"{"type":"message","role":"user","content":[{"type":"input_text","text":"睡 1 毫秒然后回复 OK"}]}"#,
    r#"]}"#,
);

/// Go `additionalToolsMockSSE` (`responses_additional_tools_test.go:32-48`): `mustJSON` of the Go map
/// (sorted keys) for `message_start` followed by a `clock__sleep` tool_use stream.
fn additional_tools_mock_sse() -> String {
    let start = concat!(
        r#"{"message":{"content":[],"id":"msg_addtools","model":"deepseek-v4-flash","#,
        r#""role":"assistant","stop_reason":null,"type":"message","#,
        r#""usage":{"input_tokens":20,"output_tokens":1}},"type":"message_start"}"#
    );
    let mut s = String::new();
    s.push_str("event: message_start\ndata: ");
    s.push_str(start);
    s.push_str("\n\n");
    s.push_str("event: content_block_start\n");
    s.push_str("data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_sleep\",\"name\":\"clock__sleep\",\"input\":{}}}\n\n");
    s.push_str("event: content_block_delta\n");
    s.push_str("data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"duration_ms\\\":1}\"}}\n\n");
    s.push_str("event: content_block_stop\n");
    s.push_str("data: {\"type\":\"content_block_stop\",\"index\":0}\n\n");
    s.push_str("event: message_delta\n");
    s.push_str("data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":12}}\n\n");
    s.push_str("event: message_stop\n");
    s.push_str("data: {\"type\":\"message_stop\"}\n\n");
    s
}

/// Go `TestResponsesHandlerTranslatesAdditionalTools` (`responses_additional_tools_test.go:55-130`).
#[tokio::test]
async fn test_responses_handler_translates_additional_tools() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let upstream_tools: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let ut = upstream_tools.clone();
    let mock = spawn_sync_upstream(move |req| {
        let mut tools: Vec<String> = Vec::new();
        if let Some(body) = req.json() {
            if let Some(arr) = body.get("tools").and_then(|t| t.as_array()) {
                for raw in arr {
                    if let Some(m) = raw.as_object() {
                        if let Some(name) = m.get("name").and_then(|n| n.as_str()) {
                            if !name.is_empty() {
                                tools.push(name.to_string());
                            }
                        }
                    }
                }
            }
        }
        *ut.lock() = tools;
        MockResp::sse(&additional_tools_mock_sse())
    })
    .await;

    rig.app.config.store(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "*".to_string(),
            url: mock.base_url.clone(),
            model: "deepseek-flash".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let proxy = serve_responses_lane(&rig.app).await;
    let resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/responses"),
        &[("Content-Type", "application/json")],
        ADDITIONAL_TOOLS_REQUEST.as_bytes(),
    )
    .await;
    let body_text = resp.text();

    let tools = upstream_tools.lock().clone();
    let joined = tools.join(",");
    for want in ["functions__exec", "clock__sleep"] {
        assert!(
            joined.contains(want),
            "upstream tools = {tools:?}, missing {want}"
        );
    }

    let mut call_item: Option<Value> = None;
    for block in body_text.split("\n\n") {
        let mut event = String::new();
        let mut data_line = String::new();
        for line in block.split('\n') {
            if let Some(rest) = line.strip_prefix("event:") {
                event = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("data:") {
                data_line = rest.trim().to_string();
            }
        }
        if event != "response.output_item.done" || data_line.is_empty() {
            continue;
        }
        let Ok(data) = serde_json::from_str::<Value>(&data_line) else {
            continue;
        };
        if let Some(item) = data.get("item").and_then(|i| i.as_object()) {
            if item.get("type").and_then(|t| t.as_str()) == Some("function_call") {
                call_item = Some(Value::Object(item.clone()));
            }
        }
    }
    let call_item = call_item.unwrap_or_else(|| panic!("no function_call item reached the client"));
    assert_eq!(
        json_obj_str(Some(&call_item), "name"),
        "sleep",
        "call item = {call_item}"
    );
    assert_eq!(
        json_obj_str(Some(&call_item), "namespace"),
        "clock",
        "call item = {call_item}"
    );
}
