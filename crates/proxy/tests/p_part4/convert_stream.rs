use crate::common::*;
use crate::support::*;

/// Go `testSSEStream` (`convert_stream_test.go:43-56`): Anthropic SSE stream
/// (message_start -> text -> message_delta -> message_stop).
fn test_sse_stream() -> String {
    let mut s = String::new();
    s.push_str("event: message_start\n");
    s.push_str("data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_123\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"deepseek-v4-flash\",\"content\":[],\"usage\":{\"input_tokens\":100,\"cache_read_input_tokens\":50,\"output_tokens\":1}}}\n\n");
    s.push_str("event: content_block_start\n");
    s.push_str("data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n");
    s.push_str("event: content_block_delta\n");
    s.push_str("data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"你好，\"}}\n\n");
    s.push_str("event: content_block_delta\n");
    s.push_str("data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"世界\"}}\n\n");
    s.push_str("event: message_delta\n");
    s.push_str("data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":42}}\n\n");
    s.push_str("event: message_stop\n");
    s.push_str("data: {\"type\":\"message_stop\"}\n\n");
    s
}

/// Go `TestForceStreamTrue` (`convert_stream_test.go:21-40`).
#[test]
fn test_force_stream_true() {
    let cases: [(&str, &str, &str); 6] = [
        (
            "false改true",
            r#"{"stream":false,"model":"x"}"#,
            r#"{"stream":true,"model":"x"}"#,
        ),
        (
            "已是true不变",
            r#"{"stream":true,"model":"x"}"#,
            r#"{"stream":true,"model":"x"}"#,
        ),
        (
            "缺失则追加",
            r#"{"model":"x"}"#,
            r#"{"model":"x","stream":true}"#,
        ),
        ("空对象追加", r#"{}"#, r#"{"stream":true}"#),
        (
            "中间字段缺失",
            r#"{"a":1,"model":"x"}"#,
            r#"{"a":1,"model":"x","stream":true}"#,
        ),
        ("非JSON原样", "not json", "not json"),
    ];
    for (name, input, want) in cases {
        let got = test_internals::force_stream_true(input.as_bytes());
        assert_eq!(
            String::from_utf8_lossy(&got),
            want,
            "{name}: forceStreamTrue({input:?}) = {:?}, want {want:?}",
            String::from_utf8_lossy(&got)
        );
    }
}

/// Go `TestCollectStreamToJSON` (`convert_stream_test.go:60-118`).
#[tokio::test]
async fn test_collect_stream_to_json() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let sse = test_sse_stream();
    let mut reader = StreamLineReader::from_bytes(sse.as_bytes().to_vec());
    let head = test_internals::peek_head(&mut reader, 8192).await;
    let f = Flight::new(1, SystemTime::now());
    f.set_models("claude-opus-4-1", "deepseek-v4-flash");
    let mut sink = BufferSink::new();
    let (ok, out) = collect_stream_to_json_to_sink(
        &mut reader,
        &head,
        200,
        &f,
        &rig.app.recorder.stats,
        &mut sink,
    )
    .await;
    assert!(ok, "ok=false, want true");
    assert_eq!(out, 42, "out={out}, want 42");
    let ct = sink.header("Content-Type").unwrap_or_default();
    assert_eq!(
        ct, "application/json",
        "Content-Type={ct:?}, want application/json"
    );

    let m: Value =
        serde_json::from_slice(&sink.body).unwrap_or_else(|e| panic!("响应不是合法 JSON: {e}"));
    assert!(
        m.get("type") == Some(&json!("message")) && m.get("role") == Some(&json!("assistant")),
        "type/role 错误: {:?} / {:?}",
        m.get("type"),
        m.get("role")
    );
    assert_eq!(
        m.get("id"),
        Some(&json!("msg_123")),
        "id={:?}, want msg_123",
        m.get("id")
    );
    // Route-rewrite scenario: model is written back to the client's original model.
    assert_eq!(
        m.get("model"),
        Some(&json!("claude-opus-4-1")),
        "model={:?}, want 回写 claude-opus-4-1",
        m.get("model")
    );
    let content = m
        .get("content")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();
    assert_eq!(content.len(), 1, "content 块数={}, want 1", content.len());
    assert_eq!(
        content[0].get("text"),
        Some(&json!("你好，世界")),
        "text={:?}, want 你好，世界",
        content[0].get("text")
    );
    let usage = m.get("usage");
    assert_eq!(
        json_to_int64(usage.and_then(|u| u.get("input_tokens"))),
        100,
        "usage 错误: {usage:?}"
    );
    assert_eq!(
        json_to_int64(usage.and_then(|u| u.get("cache_read_input_tokens"))),
        50,
        "usage 错误: {usage:?}"
    );
    assert_eq!(
        json_to_int64(usage.and_then(|u| u.get("output_tokens"))),
        42,
        "usage 错误: {usage:?}"
    );
    assert_eq!(
        m.get("stop_reason"),
        Some(&json!("end_turn")),
        "stop_reason={:?}, want end_turn",
        m.get("stop_reason")
    );

    let (in_tok, cr, _cc, out_tok) = f.usage_totals();
    assert!(
        out_tok == 42 && in_tok == 100 && cr == 50,
        "flight 统计错误: out={out_tok} in={in_tok} cr={cr}"
    );
    let global_out = rig.app.recorder.stats.with_inner(|s| s.output_tokens);
    assert_eq!(global_out, 42, "全局 outputTokens={global_out}, want 42");
}

/// Go `TestCollectStreamToJSONInterrupted` (`convert_stream_test.go:120-144`).
#[tokio::test]
async fn test_collect_stream_to_json_interrupted() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    // Missing message_stop: the stream is incomplete.
    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"x\",\"usage\":{\"input_tokens\":5}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"半截\"}}\n\n",
    );
    let mut reader = StreamLineReader::from_bytes(sse.as_bytes().to_vec());
    let head = test_internals::peek_head(&mut reader, 8192).await;
    let f = Flight::new(1, SystemTime::now());
    f.set_models("x", "");
    let mut sink = BufferSink::new();
    let (ok, _out) = collect_stream_to_json_to_sink(
        &mut reader,
        &head,
        200,
        &f,
        &rig.app.recorder.stats,
        &mut sink,
    )
    .await;
    assert!(!ok, "ok=true, want false（未收完不能返回）");
    assert!(
        sink.body.is_empty(),
        "不完整流不应写客户端, got {:?}",
        sink.body_str()
    );
}

/// Go `TestHandlerConvertAllToStream` (`convert_stream_test.go:146-201`).
#[tokio::test]
async fn test_handler_convert_all_to_stream() {
    let upstream = spawn_sync_upstream(|_req| MockResp::sse(&test_sse_stream())).await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        convert_all_to_stream: true,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: upstream.base_url.clone(),
            model: "deepseek-v4-flash".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    reset_stats(&rig.app);
    let proxy = serve_handler(&rig.app).await;

    let resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/messages"),
        &[("Content-Type", "application/json")],
        br#"{"model":"claude-opus-4-1","stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;

    // The request the upstream received should have been converted to streaming, with model rewritten by routing.
    let got_body = parse_body(&upstream.bodies()[0]);
    assert_eq!(
        got_body.get("stream"),
        Some(&json!(true)),
        "上游收到 stream={:?}, want true",
        got_body.get("stream")
    );
    assert_eq!(
        got_body.get("model"),
        Some(&json!("deepseek-v4-flash")),
        "上游收到 model={:?}, want deepseek-v4-flash（路由改写）",
        got_body.get("model")
    );

    // The client should receive non-streaming JSON (no SSE traces), with model written back to the original value.
    let ct = resp.header("Content-Type");
    assert_eq!(
        ct, "application/json",
        "Content-Type={ct:?}, want application/json"
    );
    let body_text = resp.text();
    assert!(
        !body_text.contains("event:") && !body_text.contains("data:"),
        "响应含 SSE 痕迹，应为非流式 JSON: {body_text:?}"
    );
    let m: Value =
        serde_json::from_str(&body_text).unwrap_or_else(|e| panic!("响应不是合法 JSON: {e}"));
    assert_eq!(
        m.get("model"),
        Some(&json!("claude-opus-4-1")),
        "model={:?}, want 回写 claude-opus-4-1",
        m.get("model")
    );
}

/// Go `TestHandlerConvertAllToStreamDisabled` (`convert_stream_test.go:203-234`).
#[tokio::test]
async fn test_handler_convert_all_to_stream_disabled() {
    let upstream = spawn_sync_upstream(|_req| {
        MockResp::new(
            200,
            br#"{"type":"message","id":"m1","model":"x","content":[{"type":"text","text":"hi"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#.to_vec(),
        )
        .with_header("Content-Type", "application/json")
    })
    .await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    reset_stats(&rig.app);
    let proxy = serve_handler(&rig.app).await;

    let resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/messages"),
        &[("Content-Type", "application/json")],
        br#"{"model":"x","stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;

    let got_body = parse_body(&upstream.bodies()[0]);
    assert_eq!(
        got_body.get("stream"),
        Some(&json!(false)),
        "上游收到 stream={:?}, want false（未开启时不改写）",
        got_body.get("stream")
    );
    let body_text = resp.text();
    assert!(
        body_text.starts_with(r#"{"type":"message""#),
        "响应应原样透传, got {body_text:?}"
    );
}

#[tokio::test]
async fn redline_cc2_collect_stream_to_json_to_sink_keeps_upstream_status() {
    let rig = ProxyRig::new();
    let sse = test_sse_stream();
    let mut reader = StreamLineReader::from_bytes(sse.as_bytes().to_vec());
    let head = test_internals::peek_head(&mut reader, 8192).await;
    let f = Flight::new(1, SystemTime::now());
    f.set_models("claude-opus-4-1", "deepseek-v4-flash");
    let mut sink = BufferSink::new();
    let (ok, _out) = collect_stream_to_json_to_sink(
        &mut reader,
        &head,
        429,
        &f,
        &rig.app.recorder.stats,
        &mut sink,
    )
    .await;
    assert!(ok, "complete SSE stream should be collected");
    assert_eq!(
        sink.status, 429,
        "collector Head must carry the real upstream status, never hardcoded 200"
    );
    assert_eq!(sink.head_writes, vec![429]);
}
