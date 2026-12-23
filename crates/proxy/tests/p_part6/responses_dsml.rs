use crate::support::*;

const PROXY_DSML_LEAK: &str = concat!(
    "我先查询广州的实时天气和今天的预报。\n\n",
    "<｜｜DSML｜｜ calls>\n",
    "<｜｜DSML｜｜ invoke name=\"exec_command\">\n",
    "<｜｜DSML｜｜ parameter name=\"cmd\" string=\"true\">echo hi</｜｜DSML｜｜ parameter>\n",
    "<｜｜DSML｜｜ parameter name=\"yield_time_ms\" string=\"false\">30000</｜｜DSML｜｜ parameter>\n",
    "</｜｜DSML｜｜ invoke>\n",
    "</｜｜DSML｜｜ calls>"
);

fn dsml_mock_sse(text: &str) -> String {
    let message_start = json!({
        "type": "message_start",
        "message": {
            "id": "msg_dsml",
            "type": "message",
            "role": "assistant",
            "model": "deepseek-v4-flash",
            "content": [],
            "stop_reason": Value::Null,
            "usage": {"input_tokens": 20, "output_tokens": 1}
        }
    });
    let mut sb = String::new();
    sb.push_str("event: message_start\ndata: ");
    sb.push_str(&message_start.to_string());
    sb.push_str("\n\n");
    sb.push_str("event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n");
    let runes: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < runes.len() {
        let end = (i + 9).min(runes.len());
        let d = json!({
            "type": "content_block_delta",
            "index": 0,
            "delta": {"type": "text_delta", "text": runes[i..end].iter().collect::<String>()}
        });
        sb.push_str("event: content_block_delta\ndata: ");
        sb.push_str(&d.to_string());
        sb.push_str("\n\n");
        i += 9;
    }
    sb.push_str(
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    );
    sb.push_str("event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":40}}\n\n");
    sb.push_str("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
    sb
}

#[tokio::test]
async fn test_responses_handler_recovers_dsml_tool_call() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let sse = dsml_mock_sse(PROXY_DSML_LEAK);
    let mock = spawn_sync_upstream(move |_req| MockResp::sse(&sse)).await;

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
    let srv = serve_responses_lane(&rig.app).await;

    let req_body = concat!(
        r#"{"model":"gpt-5-codex","stream":true,"input":"广州天气怎样","#,
        r#""tools":[{"type":"function","name":"exec_command","description":"run a command","#,
        r#""parameters":{"type":"object","properties":{"cmd":{"type":"string"},"yield_time_ms":{"type":"number"}},"required":["cmd"]}}]}"#,
    );
    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(&srv.endpoint("/v1/responses"), req_body),
    )
    .await
    .expect("request failed: timeout");
    let body = resp.text();

    let mut streamed = String::new();
    let mut call_item: Option<Value> = None;
    let mut final_output: Vec<Value> = Vec::new();
    for block in body.split("\n\n") {
        let mut event = String::new();
        let mut data_line = String::new();
        for line in block.split('\n') {
            if let Some(rest) = line.strip_prefix("event:") {
                event = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("data:") {
                data_line = rest.trim().to_string();
            }
        }
        if data_line.is_empty() {
            continue;
        }
        let Ok(data) = serde_json::from_str::<Value>(&data_line) else {
            continue;
        };
        match event.as_str() {
            "response.output_text.delta" => {
                if let Some(delta) = data.get("delta").and_then(|v| v.as_str()) {
                    streamed.push_str(delta);
                }
            }
            "response.output_item.done" => {
                if let Some(item) = data.get("item") {
                    if item.get("type").and_then(|v| v.as_str()) == Some("function_call") {
                        call_item = Some(item.clone());
                    }
                }
            }
            "response.completed" => {
                let output = data
                    .pointer("/response/output")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                final_output = output;
            }
            _ => {}
        }
    }

    let got = streamed;
    assert!(
        !(got.contains("DSML") || got != "我先查询广州的实时天气和今天的预报。\n\n"),
        "streamed text = {:?}",
        got
    );
    let call_item = match call_item {
        Some(item) => item,
        None => panic!("no function_call item reached the client"),
    };
    let name = call_item.get("name").and_then(|v| v.as_str());
    assert_eq!(
        name,
        Some("exec_command"),
        "call name = {:?}",
        call_item.get("name")
    );
    let args = call_item
        .get("arguments")
        .and_then(|v| v.as_str())
        .expect("call item arguments must be a string");
    assert!(
        args.contains(r#""cmd":"echo hi""#) && args.contains(r#""yield_time_ms":30000"#),
        "arguments = {:?}",
        args
    );
    assert_eq!(
        final_output.len(),
        2,
        "final output items = {}, want 2",
        final_output.len()
    );
    let t0 = final_output[0]
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let t1 = final_output[1]
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    assert!(
        t0 == "message" && t1 == "function_call",
        "final output types = {:?}, {:?}",
        t0,
        t1
    );
}
