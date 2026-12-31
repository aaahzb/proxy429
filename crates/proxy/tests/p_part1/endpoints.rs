//! Endpoint contract tests for the main native Anthropic lane:
//! `endpoint::POST /v1/messages` and `endpoint::POST /v1/messages/count_tokens`.

use crate::support::*;
use crate::wait_finished_count;

fn parse_obj(t: &[u8]) -> Value {
    Value::Object(parse_body(t))
}

#[tokio::test]
async fn endpoint_post_v1_messages_contract() {
    // -----------------------------------------------------------------------
    // A. 200 SSE passthrough + configured model/thinking-effort rewrites + upstream headers + flight/stats.
    // -----------------------------------------------------------------------
    const SSE_UPSTREAM: &str = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_contract\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"deepseek-v4-flash\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":12,\"cache_read_input_tokens\":4,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"contract-ok\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let up_stream = spawn_sync_upstream(|_req| MockResp::sse(SSE_UPSTREAM)).await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: "http://no-default.example.com".into(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".into(),
            url: up_stream.base_url.clone(),
            api: "sk-route-key".into(),
            model: "deepseek-v4-flash".into(),
            effort: "max".into(),
            ..Default::default()
        }],
        ..Default::default()
    });
    rig.app.recorder.stats.reset_sample_cap(5);
    rig.app.recorder.heat.reset_for_test();

    let srv = serve_main_router(&rig.app).await;
    let sse_req_body = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[{"role":"user","content":"hi"}]}"#;
    let resp = http_client_call(
        "POST",
        &srv.endpoint("/v1/messages"),
        &[
            ("Content-Type", "application/json"),
            ("Authorization", "Bearer client-token"),
            ("x-api-key", "client-key"),
        ],
        sse_req_body.as_bytes(),
    )
    .await;
    assert_eq!(resp.status, 200, "body: {}", resp.text());
    assert!(
        resp.header("content-type").contains("text/event-stream"),
        "content-type: {}",
        resp.header("content-type")
    );
    let expected_sse = SSE_UPSTREAM.replace(
        "\"model\":\"deepseek-v4-flash\"",
        "\"model\":\"claude-opus-4-8\"",
    );
    assert_ne!(
        expected_sse, SSE_UPSTREAM,
        "fixture must carry the upstream model"
    );
    assert_eq!(
        resp.text(),
        expected_sse,
        "SSE passthrough must preserve every event byte-for-byte (route model write-back only)"
    );

    let reqs = up_stream.requests_snapshot();
    assert_eq!(reqs.len(), 1, "upstream must be hit once");
    let ureq = &reqs[0];
    assert_eq!(ureq.method, "POST");
    assert_eq!(ureq.path, "/v1/messages");
    assert_eq!(
        ureq.header("accept-encoding"),
        "identity",
        "upstream Accept-Encoding must be identity"
    );
    assert_eq!(
        ureq.header("authorization"),
        "Bearer sk-route-key",
        "route api auth forwarded as Bearer"
    );
    assert_eq!(
        ureq.header("x-api-key"),
        "",
        "client x-api-key must be stripped once the route api is configured"
    );
    let sent = parse_obj(&ureq.body);
    assert_eq!(sent["model"], "deepseek-v4-flash", "route model rewrite");
    assert_eq!(
        sent["thinking"]["type"], "adaptive",
        "thinking object preserved"
    );
    assert_eq!(
        sent["output_config"]["effort"], "max",
        "route effort pin rewrites output_config.effort"
    );
    assert_eq!(sent["stream"], json!(true));

    let rows = wait_finished_count(&rig, 1).await;
    let f0 = &rows[0];
    assert_eq!(f0.status, 200);
    assert!(!f0.gave_up);
    assert_eq!(f0.real_model, "deepseek-v4-flash");
    assert_eq!(f0.model, "claude-opus-4-8 -> [max] deepseek-v4-flash");
    assert_eq!(
        rig.app.recorder.stats.bytes_up.load(Ordering::SeqCst) as usize,
        ureq.body.len(),
        "bytes_up must equal request body bytes sent upstream"
    );
    assert_eq!(
        rig.app.recorder.stats.bytes_down.load(Ordering::SeqCst) as usize,
        SSE_UPSTREAM.len(),
        "bytes_down must equal response body bytes read from upstream"
    );
    let (in_tok, out_tok, cache_read) = rig
        .app
        .recorder
        .stats
        .with_inner(|s| (s.input_tokens, s.output_tokens, s.cache_read));
    assert_eq!((in_tok, out_tok, cache_read), (12, 5, 4));
    let heat_req_total: i64 = rig
        .app
        .recorder
        .heat
        .slots_array()
        .iter()
        .map(|s| s.req)
        .sum();
    assert_eq!(
        heat_req_total, 1,
        "finished request must add one heatmap request"
    );

    // -----------------------------------------------------------------------
    // A2. Plain SSE passthrough with no rewrite configured: every byte identical, client auth forwarded as-is.
    // -----------------------------------------------------------------------
    const SSE_PLAIN: &str = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_plain\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-sonnet-5\",\"content\":[],\"usage\":{\"input_tokens\":2,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"plain-ok\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let up_plain = spawn_sync_upstream(|_req| MockResp::sse(SSE_PLAIN)).await;
    let rig_plain = ProxyRig::new_with_cfg(Config {
        upstream: up_plain.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    let srv_plain = serve_handler(&rig_plain.app).await;
    let req_plain = r#"{"model":"claude-sonnet-5","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#;
    let resp_plain = http_client_call(
        "POST",
        &srv_plain.endpoint("/v1/messages"),
        &[
            ("Content-Type", "application/json"),
            ("Authorization", "Bearer client-pass"),
        ],
        req_plain.as_bytes(),
    )
    .await;
    assert_eq!(resp_plain.status, 200, "body: {}", resp_plain.text());
    assert_eq!(
        resp_plain.text(),
        SSE_PLAIN,
        "SSE passthrough must be byte-exact when no rewrite is configured"
    );
    let plain_reqs = up_plain.requests_snapshot();
    assert_eq!(plain_reqs.len(), 1);
    assert_eq!(plain_reqs[0].path, "/v1/messages");
    assert_eq!(plain_reqs[0].header("accept-encoding"), "identity");
    assert_eq!(
        plain_reqs[0].header("authorization"),
        "Bearer client-pass",
        "client Authorization header must be forwarded when no route api overrides it"
    );
    assert_eq!(
        plain_reqs[0].body.as_slice(),
        req_plain.replace(r#""max_tokens":64"#, r#""max_tokens":131072"#).as_bytes(),
        "no rewrite configured: only max_tokens is lifted on upstream, all other bytes forwarded exact"
    );
    let rows_plain = wait_finished_count(&rig_plain, 1).await;
    assert_eq!(rows_plain[0].status, 200);

    // -----------------------------------------------------------------------
    // B. Non-stream JSON passthrough (no convertAlltoStream).
    // -----------------------------------------------------------------------
    const JSON_BODY: &str = r#"{"id":"msg_json","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"json-ok"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":2}}"#;
    let up_json = spawn_sync_upstream(|_req| {
        MockResp::new(200, JSON_BODY.as_bytes().to_vec())
            .with_header("Content-Type", "application/json")
    })
    .await;
    let rig_json = ProxyRig::new_with_cfg(Config {
        upstream: up_json.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    let srv_json = serve_handler(&rig_json.app).await;
    let json_req = r#"{"model":"m","max_tokens":64,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#;
    let resp_json = post_json_to_server(&srv_json, "/v1/messages", json_req).await;
    assert_eq!(resp_json.status, 200, "body: {}", resp_json.text());
    assert!(
        resp_json
            .header("content-type")
            .contains("application/json"),
        "content-type: {}",
        resp_json.header("content-type")
    );
    assert_eq!(
        resp_json.text(),
        JSON_BODY,
        "non-stream JSON must pass through byte-exact"
    );
    let reqs = up_json.requests_snapshot();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].path, "/v1/messages");
    let sent_json = parse_obj(&reqs[0].body);
    assert_eq!(sent_json["model"], "m");
    assert_eq!(sent_json["stream"], json!(false));
    let rows_json = wait_finished_count(&rig_json, 1).await;
    assert_eq!(rows_json[0].status, 200);
    assert_eq!((rows_json[0].in_tokens, rows_json[0].out_tokens), (3, 2));
    let (si, so) = rig_json
        .app
        .recorder
        .stats
        .with_inner(|s| (s.input_tokens, s.output_tokens));
    assert_eq!((si, so), (3, 2));

    // -----------------------------------------------------------------------
    // C. Stream rewrite as configured: convertAlltoStream forces stream:true upstream and rebuilds JSON.
    // -----------------------------------------------------------------------
    const SSE_CONV: &str = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_conv\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":7,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"stream-rewritten\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let up_conv = spawn_sync_upstream(|_req| MockResp::sse(SSE_CONV)).await;
    let rig_conv = ProxyRig::new_with_cfg(Config {
        upstream: up_conv.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        convert_all_to_stream: true,
        ..Default::default()
    });
    let srv_conv = serve_main_router(&rig_conv.app).await;
    let resp_conv = post_json_to_server(&srv_conv, "/v1/messages", json_req).await;
    assert_eq!(resp_conv.status, 200, "body: {}", resp_conv.text());
    assert!(
        resp_conv
            .header("content-type")
            .contains("application/json"),
        "content-type: {}",
        resp_conv.header("content-type")
    );
    assert!(
        !resp_conv.text().contains("event:"),
        "rebuilt non-stream JSON must not carry SSE events"
    );
    let cv = parse_obj(&resp_conv.body);
    assert_eq!(cv["type"], "message");
    assert_eq!(cv["content"][0]["text"], "stream-rewritten");
    assert_eq!(cv["usage"]["input_tokens"], json!(7));
    assert_eq!(cv["usage"]["output_tokens"], json!(5));
    let conv_bodies = up_conv.bodies();
    assert_eq!(conv_bodies.len(), 1);
    let sent_conv = parse_obj(&conv_bodies[0]);
    assert_eq!(
        sent_conv["stream"],
        json!(true),
        "convertAlltoStream must force stream:true on the upstream body"
    );

    // -----------------------------------------------------------------------
    // D. Outer guards: non-local 403, HEAD 200 empty, /favicon.ico 204 empty; none creates a flight.
    // -----------------------------------------------------------------------
    let up_guard = spawn_sync_upstream(|_req| MockResp::json(200, r#"{"ok":true}"#)).await;
    let rig_guard = ProxyRig::new_with_cfg(Config {
        upstream: up_guard.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    let srv_guard = serve_main_router(&rig_guard.app).await;

    let r_remote = call_handler_in_process(
        &rig_guard.app,
        "POST",
        "/v1/messages",
        &[("Content-Type", "application/json")],
        r#"{"model":"m","messages":[]}"#,
        "10.0.0.1:1234",
    )
    .await;
    assert_eq!(r_remote.status, 403, "non-local peer must be rejected");
    assert!(
        r_remote.text().contains("forbidden (local only)"),
        "403 body: {}",
        r_remote.text()
    );

    let r_head = http_client_call("HEAD", &srv_guard.endpoint("/v1/messages"), &[], &[]).await;
    assert_eq!(r_head.status, 200, "HEAD /v1/messages must answer 200");
    assert!(r_head.body.is_empty(), "HEAD 200 must have an empty body");

    let r_fav = http_client_call("GET", &srv_guard.endpoint("/favicon.ico"), &[], &[]).await;
    assert_eq!(r_fav.status, 204, "GET /favicon.ico must answer 204");
    assert!(
        r_fav.body.is_empty(),
        "/favicon.ico 204 must have an empty body"
    );

    assert!(
        rig_guard.active_flights().is_empty(),
        "guards must not create a flight"
    );
    assert!(
        rig_guard.finished().is_empty(),
        "guards must not archive a flight"
    );
    assert_eq!(up_guard.hit_count(), 0, "guards must not hit the upstream");
    assert_eq!(
        rig_guard.app.recorder.stats.bytes_up.load(Ordering::SeqCst),
        0
    );
    assert_eq!(
        rig_guard
            .app
            .recorder
            .stats
            .bytes_down
            .load(Ordering::SeqCst),
        0
    );

    // Positive control: a real local POST on the same rig forwards and archives a flight.
    let r_ok =
        post_json_to_server(&srv_guard, "/v1/messages", r#"{"model":"m","messages":[]}"#).await;
    assert_eq!(
        r_ok.status,
        200,
        "local POST /v1/messages body: {}",
        r_ok.text()
    );
    assert_eq!(r_ok.text(), r#"{"ok":true}"#);
    assert_eq!(
        up_guard.hit_count(),
        1,
        "local POST must reach the upstream"
    );
    let rows_guard = wait_finished_count(&rig_guard, 1).await;
    assert_eq!(rows_guard[0].status, 200);
}

#[tokio::test]
async fn endpoint_post_v1_messages_count_tokens_contract() {
    let up = spawn_sync_upstream(|_req| {
        MockResp::new(200, br#"{"input_tokens":42}"#.to_vec())
            .with_header("Content-Type", "application/json")
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        // Go handler.go:609-619 scopes convertAlltoStream to the exact "/v1/messages" path, so a count_tokens
        // probe is never streamified even with the option on.
        convert_all_to_stream: true,
        ..Default::default()
    });
    rig.app.recorder.stats.reset_sample_cap(5);
    rig.app.recorder.heat.reset_for_test();

    let srv = serve_main_router(&rig.app).await;
    let body = r#"{"model":"x","messages":[{"role":"user","content":"hi"}]}"#;
    let resp = http_client_call(
        "POST",
        &srv.endpoint("/v1/messages/count_tokens"),
        &[("Content-Type", "application/json")],
        body.as_bytes(),
    )
    .await;
    assert_eq!(resp.status, 200, "body: {}", resp.text());
    assert_eq!(resp.header("content-type"), "application/json");
    assert_eq!(
        resp.text(),
        r#"{"input_tokens":42}"#,
        "count_tokens response must pass through verbatim"
    );

    // Telemetry only (Go handler.go:114): the probe is forwarded once to the same path with the body intact.
    assert_eq!(up.hit_count(), 1, "upstream must be called once");
    let reqs = up.requests_snapshot();
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].path, "/v1/messages/count_tokens");
    assert_eq!(
        reqs[0].body.as_slice(),
        body.as_bytes(),
        "count_tokens request body must reach the upstream intact (convertAlltoStream must not touch it)"
    );
    let sent_ct = parse_obj(&reqs[0].body);
    assert_eq!(sent_ct["model"], "x");
    assert!(
        sent_ct.get("stream").is_none(),
        "count_tokens probe must not be force-streamified (Go handler.go:613 checks path == /v1/messages)"
    );

    let rows = wait_finished_count(&rig, 1).await;
    let ff = rows.last().unwrap();
    assert!(
        ff.count_tokens,
        "finished flight row must carry count_tokens == true"
    );
    let content = String::from_utf8_lossy(&ff.content).into_owned();
    assert!(
        content.contains(r#""input_tokens":42"#),
        "finished flight content must hold the upstream body, got {content:?}"
    );
    assert_eq!(ff.status, 200);

    // The web model column shows [count_tokens] from this archived flag.
    let recent = recent_flights_json(&rig.app).await;
    assert!(
        recent.contains(r#""countTokens":true"#),
        "recent flights JSON must expose countTokens:true: {recent}"
    );

    // count_tokens probes are excluded from the AddFinished heat contribution (Go recorder/flight.go:832-835):
    // the request / token columns stay zero. The shared traffic wrapper still records wire bytes with zero
    // req/out/in (Go recorder/stats.go:30,37), so only up/down bytes appear in the heat slots.
    let (_base, slots) = rig.app.recorder.heat.snapshot(unix_secs_now());
    let mut sum = [0i64; 5];
    for cell in &slots {
        for i in 0..5 {
            sum[i] += cell[i];
        }
    }
    assert_eq!(
        [sum[0], sum[1], sum[2]],
        [0, 0, 0],
        "count_tokens probe must not add a heat request or token counts (heat totals {sum:?})"
    );
    assert_eq!(
        (sum[3], sum[4]),
        (body.len() as i64, resp.body.len() as i64),
        "count_tokens wire bytes still feed heat up/down (heat totals {sum:?})"
    );

    // Probe stats stay clean: no usage key / data: lines in the response body.
    let (in_tok, out_tok) = rig
        .app
        .recorder
        .stats
        .with_inner(|s| (s.input_tokens, s.output_tokens));
    assert_eq!(
        (in_tok, out_tok),
        (0, 0),
        "count_tokens response must not pollute token stats"
    );
}
