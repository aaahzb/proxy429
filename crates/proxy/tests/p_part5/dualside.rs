use crate::support::*;

/// Go `serveFlightSide` (`dualside_test.go:29`): `/__flight?id=N[&full=1][&side=S]` with a localhost RemoteAddr.
async fn serve_flight_side(
    rig: &ProxyRig,
    id: u64,
    side: &str,
    full: bool,
) -> (u16, String, Vec<u8>) {
    let mut url = format!("/__flight?id={id}");
    if full {
        url.push_str("&full=1");
    }
    if !side.is_empty() {
        url.push_str(&format!("&side={side}"));
    }
    let req = make_req_remote("GET", &url, &[], Bytes::new(), "127.0.0.1:43210");
    let resp = p429_logview::flight_handler(&rig.app.logview, req).await;
    let (code, headers, body) = collect_proxy_response(resp).await;
    let served = headers
        .get("X-Proxy429-Side")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    (code, served, body)
}

/// Go `serveFlightReqSide` (`dualside_test.go:53`): `/__flightreq?id=N[&side=S]`.
async fn serve_flight_req_side(rig: &ProxyRig, id: u64, side: &str) -> (u16, String, Vec<u8>) {
    let mut url = format!("/__flightreq?id={id}");
    if !side.is_empty() {
        url.push_str(&format!("&side={side}"));
    }
    let req = make_req_remote("GET", &url, &[], Bytes::new(), "127.0.0.1:43210");
    let resp = p429_logview::flight_req_handler(&rig.app.logview, req).await;
    let (code, headers, body) = collect_proxy_response(resp).await;
    let served = headers
        .get("X-Proxy429-Side")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    (code, served, body)
}

/// The two shared flight fixtures of `TestFlightSideEndpoints`: one stream with both sides recorded
/// (translation-stream shape) and one with only the upstream side (native-stream shape).
fn register_dual_and_up_only(rig: &ProxyRig) -> (Arc<Flight>, Arc<Flight>) {
    let dual = rig.app.recorder.new_flight();
    dual.set_req_body(br#"{"up":1}"#);
    dual.set_req_down(br#"{"down":1}"#);
    dual.append_content(b"UP-SSE");
    dual.append_content_down(b"DOWN-JSON");
    rig.app.recorder.register(dual.clone());

    let up_only = rig.app.recorder.new_flight();
    up_only.set_req_body(br#"{"up":2}"#);
    up_only.append_content(b"UP-ONLY");
    rig.app.recorder.register(up_only.clone());

    (dual, up_only)
}

async fn check_flight_side_case(
    rig: &ProxyRig,
    id: u64,
    side: &str,
    want_side: &str,
    want_body: &str,
) {
    let (code, served, body) = serve_flight_side(rig, id, side, false).await;
    assert_eq!(
        code,
        200,
        "code={code}, want 200（body={:?}）",
        String::from_utf8_lossy(&body)
    );
    assert_eq!(
        served, want_side,
        "X-Proxy429-Side={served:?}, want {want_side:?}"
    );
    assert_eq!(
        String::from_utf8_lossy(&body),
        want_body,
        "body={:?}, want {want_body:?}",
        String::from_utf8_lossy(&body)
    );
}

#[tokio::test]
async fn test_flight_side_endpoints_dual_default_up() {
    let rig = ProxyRig::new();
    let (dual, _up_only) = register_dual_and_up_only(&rig);
    check_flight_side_case(&rig, dual.id, "", "up", "UP-SSE").await;
}

#[tokio::test]
async fn test_flight_side_endpoints_dual_up() {
    let rig = ProxyRig::new();
    let (dual, _up_only) = register_dual_and_up_only(&rig);
    check_flight_side_case(&rig, dual.id, "up", "up", "UP-SSE").await;
}

#[tokio::test]
async fn test_flight_side_endpoints_dual_down() {
    let rig = ProxyRig::new();
    let (dual, _up_only) = register_dual_and_up_only(&rig);
    check_flight_side_case(&rig, dual.id, "down", "down", "DOWN-JSON").await;
}

#[tokio::test]
async fn test_flight_side_endpoints_up_only_default_up() {
    let rig = ProxyRig::new();
    let (_dual, up_only) = register_dual_and_up_only(&rig);
    check_flight_side_case(&rig, up_only.id, "", "up", "UP-ONLY").await;
}

#[tokio::test]
async fn test_flight_side_endpoints_up_only_down_fallback_up() {
    let rig = ProxyRig::new();
    let (_dual, up_only) = register_dual_and_up_only(&rig);
    check_flight_side_case(&rig, up_only.id, "down", "up", "UP-ONLY").await;
}

#[tokio::test]
async fn test_flight_side_endpoints_request_body_and_archived() {
    let rig = ProxyRig::new();
    let (dual, up_only) = register_dual_and_up_only(&rig);

    // The request-body endpoint follows the same rules: each side returns its own; a down-only miss falls back to up.
    let (code, served, body) = serve_flight_req_side(&rig, dual.id, "down").await;
    assert!(
        code == 200 && served == "down" && body == br#"{"down":1}"#.to_vec(),
        "请求体 down 侧: code={code} side={served:?} body={:?}, want 200/down/{{\"down\":1}}",
        String::from_utf8_lossy(&body)
    );
    let (code, served, body) = serve_flight_req_side(&rig, up_only.id, "down").await;
    assert!(
        code == 200 && served == "up" && body == br#"{"up":2}"#.to_vec(),
        "请求体 down 回退: code={code} side={served:?} body={:?}, want 200/up/{{\"up\":2}}",
        String::from_utf8_lossy(&body)
    );

    // After archiving to finished (removed from the in-flight table), both sides and the fallback remain queryable.
    rig.app.recorder.add_finished(&dual);
    rig.app.recorder.add_finished(&up_only);
    rig.app.recorder.flights.unregister(dual.id);
    rig.app.recorder.flights.unregister(up_only.id);

    let (code, served, body) = serve_flight_side(&rig, dual.id, "down", false).await;
    assert!(
        code == 200 && served == "down" && body == b"DOWN-JSON".to_vec(),
        "归档 down 侧: code={code} side={served:?} body={:?}, want 200/down/DOWN-JSON",
        String::from_utf8_lossy(&body)
    );
    let (code, served, body) = serve_flight_side(&rig, up_only.id, "down", false).await;
    assert!(
        code == 200 && served == "up" && body == b"UP-ONLY".to_vec(),
        "归档 down 回退: code={code} side={served:?} body={:?}, want 200/up/UP-ONLY",
        String::from_utf8_lossy(&body)
    );
}

#[tokio::test]
async fn test_flight_side_full_download() {
    let rig = ProxyRig::new();
    rig.app.recorder.full_store.store(true, Ordering::SeqCst);

    let f = rig.app.recorder.new_flight();
    f.set_full_store(true);
    f.append_content(b"FULL-UP");
    f.append_content_down(b"FULL-DOWN");
    rig.app.recorder.register(f.clone());

    let (code, served, body) = serve_flight_side(&rig, f.id, "down", true).await;
    assert!(
        code == 200 && served == "down" && body == b"FULL-DOWN".to_vec(),
        "full down: code={code} side={served:?} body={:?}, want 200/down/FULL-DOWN",
        String::from_utf8_lossy(&body)
    );
    let (code, served, body) = serve_flight_side(&rig, f.id, "up", true).await;
    assert!(
        code == 200 && served == "up" && body == b"FULL-UP".to_vec(),
        "full up: code={code} side={served:?} body={:?}, want 200/up/FULL-UP",
        String::from_utf8_lossy(&body)
    );

    // No downstream-side full copy: side=down falls back to the upstream side.
    let g = rig.app.recorder.new_flight();
    g.set_full_store(true);
    g.append_content(b"ONLY-UP");
    rig.app.recorder.register(g.clone());
    let (code, served, body) = serve_flight_side(&rig, g.id, "down", true).await;
    assert!(
        code == 200 && served == "up" && body == b"ONLY-UP".to_vec(),
        "full down 回退: code={code} side={served:?} body={:?}, want 200/up/ONLY-UP",
        String::from_utf8_lossy(&body)
    );
}

#[tokio::test]
async fn test_dual_side_translated_flow() {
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

    let raw = r#"{"model":"gpt-5-codex","input":"hi"}"#;
    let resp = http_post_json(&proxy.endpoint("/v1/responses"), raw).await;
    assert_eq!(
        resp.status,
        200,
        "状态={}, want 200: {}",
        resp.status,
        resp.text()
    );

    let ok = wait_until(Duration::from_secs(5), || async {
        !rig.app.recorder.finished.snapshot().is_empty()
    })
    .await;
    let rows = rig.app.recorder.finished.snapshot();
    assert!(ok && !rows.is_empty(), "归档流数={}, want 1", rows.len());
    assert_eq!(rows.len(), 1, "归档流数={}, want 1", rows.len());
    let ff = &rows[0];

    // Downstream-side request body = the client's Responses original (verbatim); upstream side = the translated Anthropic body.
    let req_down = ff
        .req_down
        .as_deref()
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    assert_eq!(
        req_down, raw,
        "reqDown={req_down:?}, want 客户端原文 {raw:?}"
    );
    let req_body = ff
        .req_body
        .as_deref()
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    assert!(
        req_body.contains("\"messages\"") && req_body.contains("\"deepseek-v4-flash\""),
        "reqBody 应为翻译并路由改写后的 Anthropic 体: {req_body}"
    );

    // Downstream-side response = the Responses JSON the client actually received; upstream side = the upstream Anthropic SSE raw stream.
    let content_down = String::from_utf8_lossy(&ff.content_down).into_owned();
    assert!(
        content_down.contains(r#""object":"response""#),
        "contentDown 应为 Responses JSON: {:.200}",
        content_down
    );
    let content = String::from_utf8_lossy(&ff.content).into_owned();
    assert!(
        content.contains("message_start"),
        "content 应为上游 Anthropic SSE: {:.200}",
        content
    );
    assert!(
        content.contains(r#""model":"deepseek-v4-flash""#),
        "content 应保留上游原始模型名（未经写回）: {:.200}",
        content
    );
}

async fn post_messages_stream(srv: &RunningServer, model: &str) -> RespOut {
    let body = format!(
        r#"{{"model":"{model}","max_tokens":100,"messages":[{{"role":"user","content":"hi"}}],"stream":true}}"#
    );
    let resp = http_post_json(&srv.endpoint("/v1/messages"), &body).await;
    assert_eq!(
        resp.status, 200,
        "model={model} 状态={}, want 200",
        resp.status
    );
    resp
}

fn finished_req_body_contains(ff: &FinishedFlight, sub: &str) -> bool {
    let body = ff
        .req_body
        .as_deref()
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    body.contains(sub)
}

async fn wait_finished_with_req_body_sub(rig: &ProxyRig, sub: &str) -> Vec<FinishedFlight> {
    let _ = wait_until(Duration::from_secs(5), || async {
        rig.app
            .recorder
            .finished
            .snapshot()
            .iter()
            .any(|ff| finished_req_body_contains(ff, sub))
    })
    .await;
    rig.app.recorder.finished.snapshot()
}

#[tokio::test]
async fn test_dual_side_direct_flow() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let mock = spawn_sync_upstream(|_req| MockResp::sse(&test_sse_all_blocks())).await;

    let proxy = serve_handler(&rig.app).await;

    rig.app.config.store(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });

    // No route rewrite: the body passes through verbatim; identical on both sides, not stored twice.
    let _ = post_messages_stream(&proxy, "claude-x1").await;
    let rows = wait_finished_with_req_body_sub(&rig, "claude-x1").await;
    let ff = rows
        .iter()
        .find(|ff| finished_req_body_contains(ff, "claude-x1"));
    assert!(ff.is_some(), "透传流未归档（finished={} 条）", rows.len());
    let ff = ff.unwrap();
    // Unconditional upstream max_tokens removal makes client (100) and upstream (131072) bodies differ,
    // so both sides are faithfully stored; reqDown holds the client's original max_tokens=100.
    let req_down_plain = ff
        .req_down
        .as_deref()
        .map(|b| String::from_utf8_lossy(b).into_owned());
    assert!(
        req_down_plain
            .as_deref()
            .map_or(false, |s| s.contains(r#""max_tokens":100"#)),
        "reqDown must keep the client's original max_tokens=100: {:?}",
        req_down_plain
    );
    assert!(
        String::from_utf8_lossy(ff.req_body.as_deref().unwrap_or(b""))
            .contains(r#""max_tokens":131072"#),
        "req_body (upstream) carries the lifted max_tokens: {:?}",
        ff.req_body
    );
    assert!(
        ff.content_down.is_empty(),
        "同文流不应双存 contentDown（{} 字节）",
        ff.content_down.len()
    );
    assert!(
        ff.content_down.is_empty(),
        "同文流 contentDown 应为 nil（空非 nil 切片会让 respDown 旗标说谎）: {:?}",
        ff.content_down
    );

    // Route-rewritten model: the body changed; the downstream side stores the client's original, the upstream side the rewritten body.
    rig.app.config.store(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "claude-y*".to_string(),
            url: mock.base_url.clone(),
            model: "k3-256k".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let _ = post_messages_stream(&proxy, "claude-y1").await;
    let rows = wait_finished_with_req_body_sub(&rig, "k3-256k").await;
    let ff = rows
        .iter()
        .find(|ff| finished_req_body_contains(ff, "k3-256k"));
    assert!(ff.is_some(), "改写流未归档（finished={} 条）", rows.len());
    let req_down = ff
        .unwrap()
        .req_down
        .as_deref()
        .map(|b| String::from_utf8_lossy(b).into_owned());
    assert!(
        req_down
            .as_deref()
            .map_or(false, |s| s.contains(r#""claude-y1""#)),
        "改写流 reqDown 应存客户端原文: {:?}",
        req_down
    );
}

#[tokio::test]
async fn test_dual_side_model_write_back() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    // The upstream's SSE carries its own model name in message_start (testSSEAllBlocks: deepseek-v4-flash),
    // which the proxy must write back to the client's original model because the route rewrote the request model.
    let mock = spawn_sync_upstream(|_req| MockResp::sse(&test_sse_all_blocks())).await;

    rig.app.config.store(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "claude-y*".to_string(),
            url: mock.base_url.clone(),
            model: "k3-256k".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });

    let proxy = serve_handler(&rig.app).await;

    let body = r#"{"model":"claude-y1","max_tokens":100,"messages":[{"role":"user","content":"hi"}],"stream":true}"#;
    let resp = http_post_json(&proxy.endpoint("/v1/messages"), body).await;
    let got = resp.body.clone();
    assert_eq!(
        resp.status,
        200,
        "状态={}, want 200: {}",
        resp.status,
        String::from_utf8_lossy(&got)
    );
    let got_s = String::from_utf8_lossy(&got).into_owned();
    // The client must see its own model name written back, never the upstream's.
    assert!(
        got_s.contains(r#""model":"claude-y1""#) && !got_s.contains("deepseek-v4-flash"),
        "客户端实收应写回 claude-y1 且不含上游模型名: {:.200}",
        got_s
    );

    let ok = wait_until(Duration::from_secs(5), || async {
        !rig.app.recorder.finished.snapshot().is_empty()
    })
    .await;
    let rows = rig.app.recorder.finished.snapshot();
    assert!(ok && rows.len() == 1, "归档流数={}, want 1", rows.len());
    let ff = &rows[0];

    // Upstream side: the exact bytes the upstream sent — its own model name intact, no written-back name anywhere.
    let content = String::from_utf8_lossy(&ff.content).into_owned();
    assert!(
        content.contains(r#""model":"deepseek-v4-flash""#),
        "上游侧应保留上游原始模型名 deepseek-v4-flash: {:.200}",
        content
    );
    assert!(
        !content.contains("claude-y1"),
        "上游侧不应含写回后的客户端模型名: {:.200}",
        content
    );
    // Downstream side: the bytes the client actually received — model written back, upstream name gone.
    assert!(
        !ff.content_down.is_empty(),
        "模型写回流的下游侧应单独记录响应（contentDown 为空）"
    );
    let content_down = String::from_utf8_lossy(&ff.content_down).into_owned();
    assert!(
        content_down.contains(r#""model":"claude-y1""#)
            && !content_down.contains("deepseek-v4-flash"),
        "下游侧应为写回后的客户端实收: {:.200}",
        content_down
    );

    // The side endpoint must serve the downstream side truthfully (no silent fallback to up).
    let (code, served, sbody) = serve_flight_side(&rig, ff.id, "down", false).await;
    let sbody_s = String::from_utf8_lossy(&sbody);
    assert!(
        code == 200 && served == "down" && sbody_s.contains(r#""model":"claude-y1""#),
        "side=down: code={code} side={served:?}, want 200/down（含写回模型名）body={:.120}",
        sbody_s
    );
}
