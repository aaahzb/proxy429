use crate::support::*;

#[tokio::test]
async fn test_responses_handler_end_to_end() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let mock = spawn_sync_upstream(|_req| MockResp::sse(&test_sse_all_blocks())).await;

    rig.app.config.store(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "gpt-5*".to_string(),
            url: mock.base_url.clone(),
            model: "deepseek-v4-flash".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let proxy = serve_responses_lane(&rig.app).await;

    let req_body = r#"{"model":"gpt-5-codex","input":"hello","instructions":"Be helpful."}"#;
    let resp = http_post_json(&proxy.endpoint("/v1/responses"), req_body).await;
    let body = resp.body.clone();

    // What the upstream receives should be the translated Anthropic request: system from instructions, stream forced true,
    // model rewritten by routing.
    let bodies = mock.bodies();
    let got_body: JsonMap<String, Value> = match bodies.first() {
        Some(b) => parse_body(b),
        None => JsonMap::new(),
    };
    let got_system = got_body.get("system").and_then(|v| v.as_str()).unwrap_or("");
    assert_eq!(
        got_system, "Be helpful.",
        "上游 system={:?}",
        got_body.get("system")
    );
    let got_stream = got_body.get("stream").and_then(|v| v.as_bool());
    assert_eq!(
        got_stream,
        Some(true),
        "上游 stream={:?}, want true（内部强制流式）",
        got_body.get("stream")
    );
    let got_model = got_body.get("model").and_then(|v| v.as_str()).unwrap_or("");
    assert_eq!(
        got_model, "deepseek-v4-flash",
        "上游 model={:?}, want 路由改写 deepseek-v4-flash",
        got_body.get("model")
    );
    let msgs_len = got_body
        .get("messages")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    assert_eq!(
        msgs_len, 1,
        "上游 messages={:?}",
        got_body.get("messages")
    );

    // The client gets a Responses JSON.
    let m: Value = serde_json::from_slice(&body).unwrap_or_else(|e| {
        panic!(
            "响应不是 JSON: {e} ({})",
            String::from_utf8_lossy(&body)
        )
    });
    assert_eq!(
        m["object"],
        json!("response"),
        "object={}, body={}",
        m["object"],
        String::from_utf8_lossy(&body)
    );
    // model written back to the client's original name (the pipeline's model write-back logic).
    assert_eq!(m["model"], json!("gpt-5-codex"), "model={}, want gpt-5-codex", m["model"]);
    // Search envelope riding along (triple injected after routing settled): original 5 items + envelope reasoning item = 6.
    let out_len = m
        .get("output")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    assert_eq!(
        out_len, 6,
        "output 数={out_len}, want 6（含搜索信封项）"
    );
}

#[tokio::test]
async fn test_responses_fast_route_entry() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let fast_mock = spawn_sync_upstream(|_req| MockResp::sse(&test_sse_all_blocks())).await;

    rig.app.config.store(Config {
        max_retries: 0,
        total_budget_s: 10.0,
        fast_route: Some(FastRoute {
            url: fast_mock.base_url.clone(),
            model: "k3-256k".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    });

    let proxy = serve_responses_lane(&rig.app).await;

    let _resp = http_post_json(
        &proxy.endpoint("/v1/responses"),
        r#"{"model":"fast_route","input":"hi"}"#,
    )
    .await;

    let bodies = fast_mock.bodies();
    let got_body: JsonMap<String, Value> = match bodies.first() {
        Some(b) => parse_body(b),
        None => JsonMap::new(),
    };
    let got_model = got_body.get("model").and_then(|v| v.as_str()).unwrap_or("");
    assert_eq!(
        got_model, "k3-256k",
        "fast 通道上游 model={:?}, want k3-256k（fast_route.model 改写）",
        got_body.get("model")
    );
    assert!(
        !got_body.contains_key("speed"),
        "speed 字段应被 fast 分支移除，上游却收到: {:?}",
        got_body.get("speed")
    );
}
