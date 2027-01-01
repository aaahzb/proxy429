#![allow(dead_code, unused_imports)]

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};
use support::*;

fn sse_ok_fixture() -> String {
    concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_smoke\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-model\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":12,\"cache_read_input_tokens\":3,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello smoke\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    )
    .to_string()
}

async fn wait_finished(rig: &ProxyRig, count: usize) -> Vec<FinishedFlight> {
    let ok = support::wait_until(Duration::from_secs(5), || async {
        rig.app.recorder.finished.snapshot().len() >= count
    })
    .await;
    let rows = rig.app.recorder.finished.snapshot();
    assert!(ok, "expected >= {count} finished flights, got {rows:?}");
    rows
}

#[tokio::test]
async fn smoke_rig_lifecycle_isolation_and_heat() {
    assert!(!Path::new("heatmap.dat").exists());
    assert!(!Path::new("heat.json").exists());

    let a = ProxyRig::new();
    let b = ProxyRig::new_with_config(
        r#"{"listen":"127.0.0.1:0","upstream":"http://b.example","max_retries":4,"compactEffort":"high"}"#,
    );
    assert_eq!(b.current_config().max_retries, 4);
    assert_eq!(b.current_config().compact_effort, "high");
    assert_eq!(a.current_config().max_retries, 0);

    let heat_a = a.app.recorder.heat.path().expect("heat path A");
    let heat_b = b.app.recorder.heat.path().expect("heat path B");
    assert!(heat_a.starts_with(a.temp.path()));
    assert!(heat_b.starts_with(b.temp.path()));
    assert_ne!(heat_a, heat_b);

    a.app
        .recorder
        .stats
        .bytes_up
        .fetch_add(123, Ordering::SeqCst);
    assert_eq!(a.app.recorder.stats.bytes_up.load(Ordering::SeqCst), 123);
    assert_eq!(b.app.recorder.stats.bytes_up.load(Ordering::SeqCst), 0);

    let f = a.app.recorder.new_flight();
    a.app.recorder.register(f.clone());
    f.set_req_body(b"{\"x\":1}");
    assert_eq!(a.active_flights().len(), 1);
    assert_eq!(b.active_flights().len(), 0);
    a.app.recorder.log_line("only-a-marker-line");
    assert!(a.logs().iter().any(|l| l.contains("only-a-marker-line")));
    assert!(!b.logs().iter().any(|l| l.contains("only-a-marker-line")));

    a.reset_stats();
    assert_eq!(a.app.recorder.stats.bytes_up.load(Ordering::SeqCst), 0);
    assert!(a.active_flights().is_empty());
    assert!(a.finished().is_empty());
    assert!(a.logs().is_empty());

    a.app.recorder.heat.add(1_700_000_000, 2, 3, 4, 100, 200);
    a.app.recorder.stats.add_active(2);
    a.app
        .recorder
        .stats
        .bytes_up
        .fetch_add(999, Ordering::SeqCst);
    clear_stats(&a.app);
    assert_eq!(a.app.recorder.stats.bytes_up.load(Ordering::SeqCst), 0);
    assert_eq!(a.app.recorder.stats.with_inner(|s| s.active), 2);
    assert!(a
        .app
        .recorder
        .heat
        .at(1_700_000_000)
        .iter()
        .all(|&v| v == 0));
    assert!(heat_a.exists());
    assert!(!Path::new("heatmap.dat").exists());

    a.set_config_json(r#"{"upstream":"http://changed.example","max_retries":7}"#);
    assert_eq!(a.current_config().upstream, "http://changed.example");
    assert_eq!(a.current_config().max_retries, 7);

    a.temp
        .write_config(r#"{"upstream":"http://reloaded.example","max_retries":2}"#);
    a.reload().unwrap();
    assert_eq!(a.current_config().upstream, "http://reloaded.example");
    assert_eq!(a.current_config().max_retries, 2);
    assert_eq!(b.current_config().upstream, "http://b.example");
}

#[tokio::test]
async fn smoke_server_mounts_guards_and_port_freeing() {
    let up = spawn_sync_upstream(|req| {
        if req.path == "/__logs" {
            MockResp::text(200, "UPSTREAM_LOGS_MARKER")
        } else {
            MockResp::text(200, "UPSTREAM_FALLBACK_OK")
        }
    })
    .await;

    let rig = ProxyRig::builder()
        .upstream(&up.base_url)
        .modify_config(|c| {
            c.max_retries = 0;
            c.total_budget_s = 5.0;
        })
        .build();

    let main_srv = serve_main_router(&rig.app).await;
    let r_logs = http_client_call("GET", &main_srv.endpoint("/__logs"), &[], &[]).await;
    assert_eq!(r_logs.status, 200, "body: {}", r_logs.text());
    assert!(r_logs.text().len() > 200);
    assert!(!r_logs.text().contains("UPSTREAM_LOGS_MARKER"));

    let r_recent = http_client_call("GET", &main_srv.endpoint("/__recentflights"), &[], &[]).await;
    assert_eq!(r_recent.status, 200);
    assert!(r_recent.try_json().is_some());

    let r_head = http_client_call("HEAD", &main_srv.endpoint("/v1/messages"), &[], &[]).await;
    assert_eq!(r_head.status, 200);
    assert!(r_head.body.is_empty());

    let r_fav = http_client_call("GET", &main_srv.endpoint("/favicon.ico"), &[], &[]).await;
    assert_eq!(r_fav.status, 204);

    let r_custom = http_client_call(
        "POST",
        &main_srv.endpoint("/custom/route?x=1"),
        &[("Content-Type", "application/json")],
        b"{\"model\":\"m\",\"messages\":[]}",
    )
    .await;
    assert_eq!(r_custom.status, 200);
    assert_eq!(r_custom.text(), "UPSTREAM_FALLBACK_OK");
    let last = up.requests_snapshot().pop().unwrap();
    assert_eq!(last.path, "/custom/route");
    assert_eq!(last.query.as_deref(), Some("x=1"));

    main_srv.graceful_shutdown().await;

    let handler_srv = serve_handler(&rig.app).await;
    let r_hlogs = http_client_call("GET", &handler_srv.endpoint("/__logs"), &[], &[]).await;
    assert_eq!(r_hlogs.status, 200);
    assert_eq!(r_hlogs.text(), "UPSTREAM_LOGS_MARKER");

    let logview_only = serve_logview_only(&rig.app).await;
    let r_lv = http_client_call("GET", &logview_only.endpoint("/__recentflights"), &[], &[]).await;
    assert_eq!(r_lv.status, 200);
    let r_nf = http_client_call("POST", &logview_only.endpoint("/v1/messages"), &[], b"{}").await;
    assert_eq!(r_nf.status, 404);

    // In-process guards (non-local remote addr).
    let r_remote =
        call_handler_in_process(&rig.app, "POST", "/v1/messages", &[], "{}", "10.9.8.7:1234").await;
    assert_eq!(r_remote.status, 403);
    assert!(r_remote.text().contains("forbidden (local only)"));
    assert!(rig.active_flights().is_empty());

    let r_lv_remote = call_logview_router(
        &rig.app,
        "GET",
        "/__recentflights",
        &[],
        "",
        "10.9.8.7:1234",
    )
    .await;
    assert_eq!(r_lv_remote.status, 403);

    drop(logview_only);
    drop(handler_srv);

    // Prove RunningServer Drop frees its TCP port deterministically.
    let tmp_srv = serve_handler(&rig.app).await;
    let bound_addr = tmp_srv.addr;
    drop(tmp_srv);
    let mut rebound = None;
    for _ in 0..100 {
        if let Ok(l) = std::net::TcpListener::bind(bound_addr) {
            rebound = Some(l);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        rebound.is_some(),
        "port {bound_addr} was not freed after RunningServer drop"
    );

    let full = start_full_server(&rig.app).await;
    assert_eq!(console_addr(&rig.app), full.addr.to_string());
    let r_full = http_client_call("GET", &full.endpoint("/__logs"), &[], &[]).await;
    assert_eq!(r_full.status, 200);
}

#[tokio::test]
async fn smoke_forwarding_headers_bytes_heat_and_count_tokens() {
    let sse = sse_ok_fixture();
    let up = spawn_sync_upstream(move |_req| MockResp::sse(&sse)).await;

    let cfg = Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "m".to_string(),
            url: up.base_url.clone(),
            api: "sk-route-key".to_string(),
            model: String::new(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_main_router(&rig.app).await;
    let body = r#"{"model":"m","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#;
    let resp = http_client_call(
        "POST",
        &srv.endpoint("/v1/messages"),
        &[
            ("Content-Type", "application/json"),
            ("Authorization", "Bearer client-token"),
            ("x-api-key", "client-key"),
            ("anthropic-beta", "claude-code-20250219"),
        ],
        body.as_bytes(),
    )
    .await;

    assert_eq!(resp.status, 200);
    assert!(resp.header("content-type").contains("text/event-stream"));
    assert!(resp.text().contains("hello smoke"));
    assert!(resp.text().contains("message_stop"));

    let reqs = up.requests_snapshot();
    assert_eq!(reqs.len(), 1);
    let ureq = &reqs[0];
    assert_eq!(ureq.header("accept-encoding"), "identity");
    assert_eq!(ureq.header("authorization"), "Bearer sk-route-key");
    assert_eq!(ureq.header("x-api-key"), "");
    assert_eq!(ureq.path, "/v1/messages");

    // count_tokens does not add request count to heat; check bytes_up/down first.
    let bytes_up = rig.app.recorder.stats.bytes_up.load(Ordering::SeqCst);
    let bytes_down = rig.app.recorder.stats.bytes_down.load(Ordering::SeqCst);
    assert_eq!(
        bytes_up as usize,
        ureq.body.len(),
        "bytes_up must equal request body bytes sent upstream"
    );
    assert_eq!(
        bytes_down as usize,
        resp.body.len(),
        "bytes_down must equal response body bytes read from upstream"
    );

    let rows = wait_finished(&rig, 1).await;
    let f0 = &rows[0];
    assert_eq!(f0.status, 200);
    assert!(!f0.gave_up);
    assert!(!f0.no_stop);
    assert_eq!(f0.in_tokens, 12);
    assert_eq!(f0.out_tokens, 5);
    assert_eq!(f0.cache_read, 3);

    let now_s = unix_secs_now();
    let slot = rig.app.recorder.heat.at(now_s);
    // [req, out, in, up, down]
    assert_eq!(slot[0], 1);
    assert_eq!(slot[3] as usize >= ureq.body.len(), true);
    assert_eq!(slot[4] as usize >= resp.body.len(), true);

    // Endpoint ID basics: POST /v1/messages/count_tokens tags flight count_tokens and skips heat req.
    rig.app.recorder.heat.reset_for_test();
    let r_ct = http_client_call(
        "POST",
        &srv.endpoint("/v1/messages/count_tokens"),
        &[("Content-Type", "application/json")],
        b"{\"model\":\"m\",\"messages\":[{\"role\":\"user\",\"content\":\"hi\"}]}",
    )
    .await;
    assert_eq!(r_ct.status, 200);
    let rows = wait_finished(&rig, 2).await;
    assert!(rows.iter().any(|r| r.count_tokens));
    assert_eq!(
        rig.app
            .recorder
            .heat
            .at(unix_secs_now())
            .get(0)
            .copied()
            .unwrap_or(0),
        0
    );

    // Direct UpstreamClient byte-count contract on fresh rig stats.
    let rig2 = ProxyRig::builder().upstream(&up.base_url).build();
    let plain_up = spawn_sync_upstream(|_r| MockResp::text(200, "0123456789")).await;
    let body_len = br#"{"hello":"upstream"}"#.len();
    let reqwest_req = rig2
        .app
        .upstream_client
        .inner()
        .post(&plain_up.base_url)
        .header("content-type", "application/json")
        .body(br#"{"hello":"upstream"}"#.to_vec())
        .build()
        .unwrap();
    let ur = rig2
        .app
        .upstream_client
        .execute(reqwest_req, &rig2.app.recorder)
        .await
        .unwrap();
    assert_eq!(ur.status(), 200);
    let (_s, _h, b) = ur.collect(1024).await.unwrap();
    assert_eq!(b, b"0123456789");
    assert_eq!(
        rig2.app.recorder.stats.bytes_up.load(Ordering::SeqCst),
        body_len as i64
    );
    assert_eq!(
        rig2.app.recorder.stats.bytes_down.load(Ordering::SeqCst),
        10
    );
}

#[tokio::test]
async fn smoke_redirect_policy_follows_up_to_10() {
    let up = spawn_sync_upstream(|req| {
        if req.path == "/redir" {
            MockResp::status(302).with_header("Location", "/target")
        } else {
            MockResp::text(200, "redirect-target")
        }
    })
    .await;
    let rig = ProxyRig::new();
    let req = rig
        .app
        .upstream_client
        .inner()
        .get(format!("{}/redir", up.base_url))
        .build()
        .unwrap();
    let ur = rig
        .app
        .upstream_client
        .execute(req, &rig.app.recorder)
        .await
        .unwrap();
    assert_eq!(ur.status(), 200);
    assert_eq!(up.hit_count(), 2);
}

#[tokio::test]
async fn smoke_retry_status_keepalive_and_exhaustion() {
    let attempt = Arc::new(AtomicUsize::new(0));
    let a2 = attempt.clone();
    let up = spawn_sync_upstream(move |_req| {
        let n = a2.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            MockResp::json(
                429,
                r#"{"type":"error","error":{"type":"rate_limit_error","message":"busy"}}"#,
            )
            .with_header("Retry-After", "0")
        } else {
            MockResp::sse(&sse_ok_fixture())
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: up.base_url.clone(),
        max_retries: 2,
        base_delay_s: 0.01,
        max_delay_s: 0.05,
        total_budget_s: 5.0,
        retry_status_codes: vec![429, 500, 502, 503, 504],
        respect_retry_after: false,
        ping_interval_s: 0.05,
        ..Default::default()
    });
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let resp = http_client_call(
        "POST",
        &srv.endpoint("/v1/messages"),
        &[("Content-Type", "application/json")],
        br#"{"model":"m","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;

    assert_eq!(resp.status, 200);
    assert!(
        resp.text().contains("event: ping"),
        "keepalive ping expected in body"
    );
    assert!(resp.text().contains("message_stop"));
    assert_eq!(up.hit_count(), 2);
    assert_eq!(
        rig.app.recorder.stats.status_retries.load(Ordering::SeqCst),
        1
    );
    let rows = wait_finished(&rig, 1).await;
    assert_eq!(rows[0].status, 200);
    assert!(!rows[0].gave_up);
    assert_eq!(rows[0].attempts, 2);

    // Exhaustion after keepalive -> stream client gets SSE error preserving real upstream type/message.
    let up_fail = spawn_sync_upstream(|_req| {
        MockResp::json(
            429,
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"still busy"}}"#,
        )
    })
    .await;
    let rig2 = ProxyRig::new_with_cfg(Config {
        upstream: up_fail.base_url.clone(),
        max_retries: 1,
        base_delay_s: 0.01,
        max_delay_s: 0.02,
        total_budget_s: 5.0,
        retry_status_codes: vec![429],
        respect_retry_after: false,
        ping_interval_s: 0.05,
        ..Default::default()
    });
    let out2 = call_handler_json(
        &rig2.app,
        "POST",
        "/v1/messages",
        r#"{"model":"m","max_tokens":64,"stream":true,"messages":[]}"#,
    )
    .await;
    assert_eq!(out2.status, 200);
    assert!(
        out2.text().contains("event: ping"),
        "stream keepalive should still emit ping before exhaustion: {}",
        out2.text()
    );
    assert!(
        out2.text().contains("rate_limit_error")
            && out2.text().contains("still busy")
            && !out2.text().contains("overloaded_error"),
        "in-band SSE error must preserve real upstream error type and message: {}",
        out2.text()
    );
    assert_eq!(up_fail.hit_count(), 2);
    let rows2 = wait_finished(&rig2, 1).await;
    assert!(rows2[0].gave_up);

    // Zero total budget -> no retries -> raw upstream 429 passes through with status 429.
    let rig3 = ProxyRig::new_with_cfg(Config {
        upstream: up_fail.base_url.clone(),
        max_retries: 3,
        total_budget_s: 0.0,
        retry_status_codes: vec![429],
        ..Default::default()
    });
    let out3 = call_handler_json(
        &rig3.app,
        "POST",
        "/v1/messages",
        r#"{"model":"m","max_tokens":64,"stream":true,"messages":[]}"#,
    )
    .await;
    assert_eq!(out3.status, 429);
    assert!(out3.text().contains("still busy"));
    let rows3 = wait_finished(&rig3, 1).await;
    assert_eq!(rows3[0].status, 429);
}

#[tokio::test]
async fn smoke_free_search_strip_and_n2l_thinking_retreat() {
    // 1. Search block strip retry works even when max_retries == 0.
    let bodies = Arc::new(Mutex::new(Vec::<String>::new()));
    let b_clone = bodies.clone();
    let up = spawn_custom_upstream(move |req| {
        let b = req.body_str();
        b_clone.lock().push(b.clone());
        async move {
            if b.contains("web_search_tool_result") {
                MockResp::json(400, r#"{"type":"error","error":{"type":"invalid_request_error","message":"Invalid tool_call_id for replay"}}"#)
            } else {
                MockResp::sse(&sse_ok_fixture())
            }
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        retry_status_codes: vec![429, 500, 502, 503, 504],
        ..Default::default()
    });
    let req_body = r#"{"model":"deepseek-flash","stream":true,"max_tokens":4096,"messages":[{"role":"user","content":[{"type":"text","text":"搜下X"}]},{"role":"assistant","content":[{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search","input":{"query":"X"}},{"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[{"type":"web_search_result","title":"t","url":"https://a.cn","encrypted_content":"ENC"}]}]},{"role":"user","content":[{"type":"text","text":"追问"}]}]}"#;
    let out = call_handler_json(&rig.app, "POST", "/v1/messages", req_body).await;
    assert_eq!(out.status, 200, "body: {}", out.text());
    assert!(out.text().contains("message_stop"));
    assert_eq!(up.hit_count(), 2);
    let sent = bodies.lock();
    assert!(sent[0].contains("web_search_tool_result"));
    assert!(!sent[1].contains("web_search_tool_result"));
    assert_eq!(sent[1].as_str().contains("追问"), true);
    drop(sent);
    let rows = wait_finished(&rig, 1).await;
    assert_eq!(rows[0].search_stripped, 2);

    // 2. N2L thinking rejection -> disable thinking + reasoning_effort "none", max_retries=0 still succeeds.
    let n2l_bodies = Arc::new(Mutex::new(Vec::<String>::new()));
    let nb_clone = n2l_bodies.clone();
    let up2 = spawn_custom_upstream(move |req| {
        let b = req.body_str();
        nb_clone.lock().push(b.clone());
        async move {
            if b.contains(r#""type":"enabled""#) {
                MockResp::json(400, r#"{"type":"error","error":{"type":"invalid_request_error","message":"thinking is not supported by this model"}}"#)
            } else {
                MockResp::sse(&sse_ok_fixture())
            }
        }
    })
    .await;
    let rig2 = ProxyRig::new_with_cfg(Config {
        upstream: up2.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    let mut req = make_req(
        "POST",
        "/v1/messages",
        &[("Content-Type", "application/json")],
        br#"{"model":"deepseek-flash","stream":true,"max_tokens":4096,"thinking":{"type":"enabled","budget_tokens":2048},"messages":[{"role":"user","content":"hi"}]}"#.to_vec(),
    );
    req.meta.n2l = N2LMode::Stealth;
    let out2 = call_main_handler(&rig2.app, req).await;
    assert_eq!(out2.status, 200, "body: {}", out2.text());
    assert_eq!(up2.hit_count(), 2);
    let s2 = n2l_bodies.lock();
    assert!(s2[0].contains("\"thinking\""));
    assert_eq!(s2[1].contains(r#""type":"disabled""#), true);
    assert_eq!(
        parse_body(s2[1].as_bytes()).get("reasoning_effort"),
        Some(&json!("none"))
    );
}

#[tokio::test]
async fn smoke_deterministic_4xx_passthrough_no_retry() {
    let up = spawn_sync_upstream(|_req| {
        MockResp::json(400, r#"{"type":"error","error":{"type":"invalid_request_error","message":"bad model parameter"}}"#)
    })
    .await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: up.base_url.clone(),
        max_retries: 3,
        total_budget_s: 10.0,
        retry_status_codes: vec![429],
        ..Default::default()
    });
    let out = call_handler_json(
        &rig.app,
        "POST",
        "/v1/messages",
        r#"{"model":"m","stream":true,"messages":[]}"#,
    )
    .await;
    assert_eq!(out.status, 400);
    assert!(out.text().contains("bad model parameter"));
    assert_eq!(up.hit_count(), 1);
    let rows = wait_finished(&rig, 1).await;
    assert_eq!(rows[0].status, 400);
}

#[tokio::test]
async fn smoke_convert_all_to_stream_json_rebuild_and_retry() {
    let all_sse = p429_testkit::test_sse_all_blocks();
    let stop_idx = all_sse.find("event: message_stop").unwrap();
    let partial_sse = all_sse[..stop_idx].to_string();

    let attempts = Arc::new(AtomicUsize::new(0));
    let a2 = attempts.clone();
    let up = spawn_custom_upstream(move |_req| {
        let n = a2.fetch_add(1, Ordering::SeqCst);
        let partial = partial_sse.clone();
        let full = all_sse.clone();
        async move {
            if n == 0 {
                MockResp::sse(&partial)
            } else {
                MockResp::sse(&full)
            }
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: up.base_url.clone(),
        max_retries: 2,
        base_delay_s: 0.01,
        max_delay_s: 0.05,
        total_budget_s: 5.0,
        convert_all_to_stream: true,
        ..Default::default()
    });

    let out = call_handler_json(
        &rig.app,
        "POST",
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","max_tokens":1024,"stream":false,"messages":[{"role":"user","content":"weather"}]}"#,
    )
    .await;
    assert_eq!(out.status, 200, "body: {}", out.text());
    assert!(
        out.header("content-type").contains("application/json"),
        "ct: {}",
        out.header("content-type")
    );
    assert!(!out.text().contains("event:"));
    let v = out.json();
    assert_eq!(v["type"], "message");
    assert_eq!(v["usage"]["input_tokens"], 77);
    assert_eq!(v["usage"]["output_tokens"], 9);
    let content = v["content"].as_array().unwrap();
    let text_block = content.iter().find(|b| b["type"] == "text").unwrap();
    assert_eq!(text_block["text"], "答案在这");
    let tool_block = content.iter().find(|b| b["type"] == "tool_use").unwrap();
    assert_eq!(tool_block["input"]["city"], "北京");

    assert_eq!(up.hit_count(), 2);
    for b in up.bodies() {
        let jb = parse_body(&b);
        assert_eq!(jb.get("stream"), Some(&Value::Bool(true)));
    }
    assert!(rig.app.recorder.stats.status_retries.load(Ordering::SeqCst) >= 1);
    let rows = wait_finished(&rig, 1).await;
    assert_eq!(rows[0].status, 200);
}

#[tokio::test]
async fn smoke_model_rewrite_dualside_and_strip_thinking() {
    let sse = p429_testkit::test_sse_all_blocks(); // upstream model deepseek-v4-flash + thinking block
    let up = spawn_sync_upstream(move |_req| MockResp::sse(&sse)).await;

    let cfg = Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: up.base_url.clone(),
            model: "deepseek-v4-flash".to_string(),
            convert_off2low: String::new(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let body = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"disabled"},"messages":[{"role":"user","content":"hi"}]}"#;
    let out = call_handler_json(&rig.app, "POST", "/v1/messages", body).await;
    assert_eq!(out.status, 200);
    assert!(out.text().contains("答案在这"));

    let up_req = parse_body(&up.bodies()[0]);
    assert_eq!(
        up_req.get("model").and_then(|v| v.as_str()),
        Some("deepseek-v4-flash")
    );

    let rows = wait_finished(&rig, 1).await;
    assert_eq!(rows[0].upstream_model, "deepseek-v4-flash");
    assert_eq!(rows[0].real_model, "deepseek-v4-flash");
    assert!(rows[0].model.starts_with("claude-opus-4-8"));
}

#[tokio::test]
async fn smoke_native_search_guard_replace_and_skip_paths() {
    let guard_on = true;
    let cfg_base = |up_url: &str| Config {
        upstream: up_url.to_string(),
        max_retries: 0,
        total_budget_s: 5.0,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: up_url.to_string(),
            no_bullshit_on_empty_standalone_search: Some(guard_on),
            ..Default::default()
        }],
        ..Default::default()
    };

    let fabricated = SEARCH_GUARD_FABRICATED_ANSWER;
    let empty_sse = search_guard_upstream_sse("[]", fabricated);
    let up_sse = empty_sse.clone();
    let up = spawn_sync_upstream(move |_req| MockResp::sse(&up_sse)).await;
    let rig = ProxyRig::new_with_cfg(cfg_base(&up.base_url));

    let out = call_handler_json(&rig.app, "POST", "/v1/messages", SEARCH_SUBAGENT_REQ).await;
    assert_eq!(out.status, 200);
    assert!(
        out.text().contains(SEARCH_GUARD_FIXED_TEXT),
        "client body: {}",
        out.text()
    );
    assert!(
        !out.text().contains(fabricated),
        "fabricated answer leaked: {}",
        out.text()
    );
    assert!(out.text().contains("message_stop"));
    let rows = wait_finished(&rig, 1).await;
    assert!(rows[0].search_guard);
    assert_eq!(rows[0].bytes as usize, out.body.len());
    assert_eq!(rows[0].content_down, out.body);

    // Non-200 upstream bypasses native search guard (even with search_guard_armed=true on Flight).
    let f = rig.app.recorder.new_flight();
    f.set_search_guard_armed(true);
    f.set_models("claude-opus-4-8", "m");
    let mut hdrs = HeaderMap::new();
    hdrs.insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );
    let mut sink = BufferSink::new();
    let mut reader = StreamLineReader::from_bytes(empty_sse.clone());
    let raw = f.responses_raw();
    assert!(!raw);
    let _last = forward_to_sink(
        &mut reader,
        &[],
        429,
        &hdrs,
        &f,
        &rig.app.recorder.stats,
        ForwardOpts {
            headers_sent: false,
            downstream_tapped: false,
            request_cancelled: false,
        },
        &mut sink,
    )
    .await;
    assert!(!f.with_inner(|i| i.search_guard));

    // Responses-translation Anthropic upstream is guarded before protocol translation.
    let f2 = rig.app.recorder.new_flight();
    f2.set_search_guard_armed(true);
    f2.set_translated("responses");
    f2.set_models("claude-opus-4-8", "m");
    let mut sink2 = BufferSink::new();
    let mut reader2 = StreamLineReader::from_bytes(empty_sse.clone());
    let _ = forward_to_sink(
        &mut reader2,
        &[],
        200,
        &hdrs,
        &f2,
        &rig.app.recorder.stats,
        ForwardOpts::default(),
        &mut sink2,
    )
    .await;
    assert!(f2.with_inner(|i| i.search_guard));
    assert!(sink2.body_str().contains(SEARCH_GUARD_FIXED_TEXT));

    // Raw Responses passthrough (responses-raw) is not Anthropic SSE and stays outside this guard.
    let f2raw = rig.app.recorder.new_flight();
    f2raw.set_search_guard_armed(true);
    f2raw.set_translated("responses-raw");
    f2raw.set_models("claude-opus-4-8", "m");
    let mut sink2raw = BufferSink::new();
    let mut reader2raw = StreamLineReader::from_bytes(empty_sse.clone());
    let _ = forward_to_sink(
        &mut reader2raw,
        &[],
        200,
        &hdrs,
        &f2raw,
        &rig.app.recorder.stats,
        ForwardOpts::default(),
        &mut sink2raw,
    )
    .await;
    assert!(!f2raw.with_inner(|i| i.search_guard));

    // Direct forward non-stream-style unit paths: no_stop badge logic & delivered on message_stop.
    let f3 = rig.app.recorder.new_flight();
    f3.set_models("m", "m");
    let partial = "data: {\"type\":\"message_start\"}\n\n".as_bytes().to_vec();
    let mut r3 = StreamLineReader::from_bytes(partial);
    let mut s3 = BufferSink::new();
    forward_to_sink(
        &mut r3,
        &[],
        200,
        &hdrs,
        &f3,
        &rig.app.recorder.stats,
        ForwardOpts::default(),
        &mut s3,
    )
    .await;
    assert!(f3.with_inner(|i| i.no_stop));

    let f4 = rig.app.recorder.new_flight();
    f4.set_models("m", "m");
    let mut r4 = StreamLineReader::from_bytes(b"data: {\"type\":\"message_start\"}\n\n".to_vec());
    let mut s4 = BufferSink::new();
    forward_to_sink(
        &mut r4,
        &[],
        200,
        &hdrs,
        &f4,
        &rig.app.recorder.stats,
        ForwardOpts {
            headers_sent: false,
            downstream_tapped: false,
            request_cancelled: true,
        },
        &mut s4,
    )
    .await;
    assert!(
        !f4.with_inner(|i| i.no_stop),
        "request_cancelled suppresses no_stop badge"
    );
}

#[tokio::test]
async fn smoke_close_early_stream_error_not_delivered_without_stop() {
    let partial_sse = sse_ok_fixture()
        .split("event: message_stop")
        .next()
        .unwrap()
        .to_string();
    let up = spawn_sync_upstream(move |_req| MockResp::sse(&partial_sse).with_close_early()).await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 5.0,
        ..Default::default()
    });
    let out = call_handler_json(
        &rig.app,
        "POST",
        "/v1/messages",
        r#"{"model":"m","stream":true,"messages":[]}"#,
    )
    .await;
    assert_eq!(out.status, 200);
    assert!(out.text().contains("message_start"));
    let rows = wait_finished(&rig, 1).await;
    assert!(!rows[0].gave_up);
    assert_eq!(
        rows[0].status, 499,
        "incomplete stream without delivered must mark 499 via MarkClientGone"
    );
}

#[tokio::test]
async fn smoke_deliver_drain_end_to_end_both_directions() {
    // Case A: full stream ending in message_stop; client closes after message_stop -> drains to EOF, status 200, upstream sees no cancel.
    let saw_a = Arc::new(AtomicBool::new(false));
    let sa = saw_a.clone();
    let up_full = spawn_custom_upstream(move |req| {
        let cancel = req.cancel.clone();
        let sa = sa.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = cancel.cancelled() => { sa.store(true, Ordering::SeqCst); }
                _ = tokio::time::sleep(Duration::from_millis(900)) => {}
            }
        });
        async move {
            MockResp {
                status: 200,
                headers: vec![("Content-Type".into(), "text/event-stream".into())],
                body: Vec::new(),
                chunks: vec![
                    (b"data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\ndata: {\"type\":\"message_stop\"}\n\n".to_vec(), Duration::ZERO),
                    (b": end\n\n".to_vec(), Duration::from_millis(400)),
                ],
                close_early: false,
            }
        }
    })
    .await;

    let rig_a = ProxyRig::new_with_cfg(Config {
        upstream: up_full.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        ..Default::default()
    });
    rig_a.app.recorder.stats.reset_sample_cap(5);
    let srv_a = serve_handler(&rig_a.app).await;
    let mut resp = http_send(
        "POST",
        &srv_a.endpoint("/v1/messages"),
        &[
            ("Content-Type", "application/json"),
            ("Connection", "close"),
        ],
        b"{\"model\":\"m\",\"max_tokens\":100,\"stream\":true,\"messages\":[]}",
    )
    .await;
    let mut seen = Vec::new();
    while !String::from_utf8_lossy(&seen).contains("message_stop") {
        let c = tokio::time::timeout(Duration::from_secs(3), resp.chunk())
            .await
            .expect("timeout waiting message_stop")
            .expect("chunk error");
        match c {
            Some(b) => seen.extend_from_slice(&b),
            None => panic!("stream ended before message_stop"),
        }
    }
    tokio::time::sleep(Duration::from_millis(80)).await;
    drop(resp);

    let ok = support::wait_until(Duration::from_secs(3), || async {
        !rig_a.finished().is_empty()
    })
    .await;
    assert!(ok, "flight A never archived");
    assert_eq!(rig_a.finished()[0].status, 200);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !saw_a.load(Ordering::SeqCst),
        "upstream observed cancel after delivered message_stop"
    );

    // Case B: partial stream without message_stop; client closes mid-stream -> 499 and upstream sees cancel.
    let saw_b = Arc::new(AtomicBool::new(false));
    let sb = saw_b.clone();
    let sb_watch = saw_b.clone();
    let up_part = spawn_custom_upstream(move |req| {
        let cancel = req.cancel.clone();
        let sb = sb.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = cancel.cancelled() => { sb.store(true, Ordering::SeqCst); }
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
        });
        async move {
            MockResp {
                status: 200,
                headers: vec![("Content-Type".into(), "text/event-stream".into())],
                body: Vec::new(),
                chunks: vec![
                    (b"data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n".to_vec(), Duration::ZERO),
                    (b": keepalive\n\n".to_vec(), Duration::from_millis(1500)),
                ],
                close_early: false,
            }
        }
    })
    .await;

    let rig_b = ProxyRig::new_with_cfg(Config {
        upstream: up_part.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        ..Default::default()
    });
    let srv_b = serve_handler(&rig_b.app).await;
    let mut resp_b = http_send(
        "POST",
        &srv_b.endpoint("/v1/messages"),
        &[
            ("Content-Type", "application/json"),
            ("Connection", "close"),
        ],
        b"{\"model\":\"m\",\"max_tokens\":100,\"stream\":true,\"messages\":[]}",
    )
    .await;
    let mut seen_b = Vec::new();
    while !String::from_utf8_lossy(&seen_b).contains("text_delta") {
        let c = tokio::time::timeout(Duration::from_secs(3), resp_b.chunk())
            .await
            .expect("timeout waiting text_delta")
            .expect("chunk error");
        match c {
            Some(b) => seen_b.extend_from_slice(&b),
            None => panic!("stream ended before text_delta"),
        }
    }
    drop(resp_b);

    let ok_b = support::wait_until(Duration::from_secs(3), || async {
        !rig_b.finished().is_empty()
    })
    .await;
    assert!(ok_b, "flight B never archived");
    assert_eq!(rig_b.finished()[0].status, 499);
    let cancel_ok = support::wait_until(Duration::from_secs(2), || {
        let c = sb_watch.clone();
        async move { c.load(Ordering::SeqCst) }
    })
    .await;
    assert!(
        cancel_ok,
        "upstream did not observe cancel on mid-stream disconnect"
    );
}

// === VERBATIM API_SURFACE EXAMPLES START ===

#[tokio::test]
async fn example_rig_and_in_process_handler() {
    use support::*;
    let upstream = spawn_sync_upstream(|req| {
        assert_eq!(req.header("content-type"), "application/json");
        MockResp::sse("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n")
    })
    .await;

    let rig = ProxyRig::builder()
        .upstream(&upstream.base_url)
        .rng_seed(42)
        .build();

    let out = call_handler_json(
        &rig.app,
        "POST",
        "/v1/messages",
        r#"{"model":"m","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(out.status, 200);
    assert!(out.text().contains("message_stop"));

    let ok = wait_until(Duration::from_secs(3), || async {
        !rig.app.recorder.finished.snapshot().is_empty()
    })
    .await;
    assert!(ok);
    let rows = rig.app.recorder.finished.snapshot();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, 200);
    assert_eq!(upstream.bodies().len(), 1);
}

#[tokio::test]
async fn example_custom_upstream_scripted_retry() {
    use support::*;
    let hits = Arc::new(AtomicUsize::new(0));
    let h2 = hits.clone();
    let upstream = spawn_custom_upstream(move |_req| {
        let n = h2.fetch_add(1, Ordering::SeqCst);
        async move {
            if n < 2 {
                MockResp::json(503, r#"{"type":"error","error":{"message":"overloaded"}}"#)
            } else {
                MockResp::sse("data: {\"type\":\"message_stop\"}\n\n")
            }
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 3,
        base_delay_s: 0.01,
        max_delay_s: 0.02,
        total_budget_s: 5.0,
        retry_status_codes: vec![429, 500, 502, 503, 504],
        respect_retry_after: false,
        ..Default::default()
    });

    let srv = serve_handler(&rig.app).await;
    let resp = http_post_json(
        &srv.endpoint("/v1/messages"),
        r#"{"model":"m","stream":true,"messages":[]}"#,
    )
    .await;
    assert_eq!(resp.status, 200);
    assert!(resp.text().contains("message_stop"));
    assert_eq!(upstream.hit_count(), 3);
}

#[tokio::test]
async fn example_custom_upstream_cancel_on_disconnect() {
    use support::*;
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let sc = saw_cancel.clone();
    let sc_watch = saw_cancel.clone();
    let upstream = spawn_custom_upstream(move |req: MockReq| {
        let sc = sc.clone();
        async move {
            tokio::select! {
                _ = req.cancel.cancelled() => {
                    sc.store(true, Ordering::SeqCst);
                    return MockResp::status(499);
                }
                _ = tokio::time::sleep(Duration::from_secs(10)) => {
                    return MockResp::text(200, "too slow");
                }
            }
        }
    })
    .await;

    // The mock handler itself awaits 10s; proxy forwards headers after peek (none yet).
    // Client drops its connection after 50ms -> upstream r.Context().Done() fires.
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    let srv = serve_handler(&rig.app).await;
    let client = http_client();
    let url = srv.endpoint("/v1/messages");
    let task = tokio::spawn(async move {
        let _ = client
            .post(url)
            .header("content-type", "application/json")
            .body(r#"{"model":"m","stream":true,"messages":[]}"#)
            .send()
            .await;
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    task.abort();

    let ok = support::wait_until(Duration::from_secs(3), || {
        let sc = sc_watch.clone();
        async move { sc.load(Ordering::SeqCst) }
    })
    .await;
    assert!(
        ok,
        "mock handler did not observe req.cancel on client abort"
    );
}

#[tokio::test]
async fn example_three_server_mounts() {
    use support::*;
    let upstream = spawn_sync_upstream(|_req| MockResp::text(200, "from-upstream")).await;
    let rig = ProxyRig::builder().upstream(&upstream.base_url).build();

    // 1. Go httptest.NewServer(http.HandlerFunc(handler)) — handler only, all paths forwarded.
    let h_only = serve_handler(&rig.app).await;
    let r1 = http_client_call("GET", &h_only.endpoint("/__logs"), &[], &[]).await;
    assert_eq!(r1.status, 200);
    assert_eq!(r1.text(), "from-upstream");

    // 2. Go runServer mux (logview + handler on DefaultServeMux).
    let mux = serve_main_router(&rig.app).await;
    let r2 = http_client_call("GET", &mux.endpoint("/__logs"), &[], &[]).await;
    assert_eq!(r2.status, 200);
    assert_ne!(r2.text(), "from-upstream");

    // 3. Go httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler))).
    let resp_lane = serve_responses_lane(&rig.app).await;
    let r3 = http_client_call("GET", &resp_lane.endpoint("/v1/responses"), &[], &[]).await;
    assert_eq!(r3.status, 405); // ResponsesHandler only allows POST (and HEAD 200).

    drop((h_only, mux, resp_lane));
}

#[tokio::test]
async fn example_responses_lane_translation() {
    use support::*;
    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-up\",\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi there\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let upstream = spawn_sync_upstream(move |_req| MockResp::sse(sse)).await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });

    let srv = serve_responses_lane(&rig.app).await;
    let out = http_post_json(
        &srv.endpoint("/v1/responses"),
        r#"{"model":"gpt-5-codex","input":"say hi","stream":true}"#,
    )
    .await;
    assert_eq!(out.status, 200, "body: {}", out.text());
    assert!(
        out.text().contains("response.completed"),
        "body: {}",
        out.text()
    );

    let rows = {
        for _ in 0..100 {
            let r = rig.app.recorder.finished.snapshot();
            if !r.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        rig.app.recorder.finished.snapshot()
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].translated, "responses");
}

#[tokio::test]
async fn example_chat_and_alpha_lanes() {
    use support::*;
    let sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"deepseek-v4-flash\",\"usage\":{\"input_tokens\":4,\"output_tokens\":1}}}\n\nevent: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\nevent: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    let upstream = spawn_sync_upstream(move |_req| MockResp::sse(sse)).await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });

    let chat_srv = serve_chat_lane(&rig.app).await;
    let chat = http_post_json(
        &chat_srv.endpoint("/v1/chat/completions"),
        r#"{"model":"deepseek-v4-flash","messages":[{"role":"user","content":"hi"}],"stream":true}"#,
    )
    .await;
    assert_eq!(chat.status, 200);
    assert!(
        chat.text().contains("chat.completion"),
        "chat body: {}",
        chat.text()
    );
    assert!(chat.text().contains("[DONE]"));

    let cfg = Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "gpt-5*".to_string(),
            model: "deepseek-flash".to_string(),
            claude_search_thinking: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let (up_body, alpha_out, recent) =
        run_alpha_search_lane(&rig, &cfg, ALPHA_SEARCH_REQ_WITH_HISTORY).await;
    assert!(
        up_body.contains(r#""type":"adaptive""#),
        "up_body: {up_body}"
    );
    assert!(up_body.contains(r#""effort":"max""#), "up_body: {up_body}");
    assert!(alpha_out.contains("output"), "alpha_out: {alpha_out}");
    assert!(
        recent.contains(r#""searchMarker":true"#),
        "recent: {recent}"
    );
}

#[tokio::test]
async fn example_direct_main_pipeline_with_response_control() {
    use support::*;
    let sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"m\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    let upstream = spawn_sync_upstream(move |_req| MockResp::sse(sse)).await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });

    let ctrl = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
    assert!(ctrl.supports_down_tap());
    assert!(ctrl.supports_resp_hooks());

    let mut req = make_req(
        "POST",
        "/v1/messages",
        &[("Content-Type", "application/json")],
        br#"{"model":"m","stream":true,"messages":[{"role":"user","content":"hi"}]}"#.to_vec(),
    );
    req.meta.ctrl = Some(ctrl.clone());
    req.meta.translated = TranslatedKind::Responses;

    let resp = call_main_pipeline(&rig.app, req).await.unwrap();
    assert_eq!(resp.status.as_u16(), 200);
    let _collected = collect_proxy_response(resp).await;

    // main_pipeline registered the flight's down_tap on ResponseControl and set search triple.
    assert!(ctrl.down_tap().is_some());
    let triple = ctrl
        .peek_triple()
        .expect("search triple set on ResponsesTranslate");
    assert_eq!(triple.0, upstream.base_url);

    // ChatTranslate supports down_tap but NOT Responses hooks.
    let chat_ctrl = ResponseControl::new(WriterKind::ChatTranslate);
    assert!(chat_ctrl.supports_down_tap());
    assert!(!chat_ctrl.supports_resp_hooks());
    chat_ctrl.set_search_triple("u", "a", "m");
    assert!(chat_ctrl.peek_triple().is_none());
}

#[test]
fn example_config_from_struct_and_json() {
    use support::*;

    // Struct literal pattern: every complex nested route struct implements Default.
    let cfg = Config {
        upstream: "http://default-upstream.example".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: "http://route.example".to_string(),
            api: "sk-route".to_string(),
            model: "target-model".to_string(),
            no_search: true,
            claude_search_thinking: "low".to_string(),
            ..Default::default()
        }],
        search_fallback: Some(SearchRoute {
            url: "http://fallback.example".to_string(),
            model: "search-model".to_string(),
            no_bullshit_on_empty_standalone_search: Some(true),
            ..Default::default()
        }),
        fast_route: Some(FastRoute {
            url: "http://fast.example".to_string(),
            model: "fast-model".to_string(),
            ..Default::default()
        }),
        multimodal_fallback: Some(MultimodalRoute {
            url: "http://vision.example".to_string(),
            model: "vision-model".to_string(),
            ..Default::default()
        }),
        classifier_route: Some(ClassifierRoute {
            url: "http://cls.example".to_string(),
            classifier_thinking: "low".to_string(),
            classifier_thinking_codex: "off".to_string(),
            convert_off2low: "all".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(effective_search_guard(Some(&cfg), Some(&cfg.routes[0]), None) == false);
    assert_eq!(
        cfg.search_fallback
            .as_ref()
            .unwrap()
            .no_bullshit_on_empty_standalone_search,
        Some(true)
    );

    // JSON pattern: exact Go JSON keys, parsed with p429_config::parse_config.
    let rig = ProxyRig::new_with_config(
        r#"{
  "listen": "127.0.0.1:0",
  "upstream": "http://u.example",
  "max_retries": 2,
  "retry_status_codes": [429, 503],
  "convertAlltoStream": true,
  "compactEffort": "high",
  "routes": [{"pattern": "m*", "url": "http://r.example", "convertOff2Low": "translate", "claudeSearchThinking": "low"}],
  "search_fallback": {"url": "http://sf.example", "model": "sf-model"}
}"#,
    );
    let c = rig.current_config();
    assert!(c.convert_all_to_stream);
    assert_eq!(c.compact_effort, "high");
    assert_eq!(c.retry_status_codes, vec![429, 503]);
    assert_eq!(c.routes[0].convert_off2low, "translate");
    assert_eq!(c.routes[0].claude_search_thinking, "low");
}

#[tokio::test]
async fn example_flight_and_stats_inspection() {
    use support::*;
    let rig = ProxyRig::new();
    let f = rig.app.recorder.new_flight();
    rig.app.recorder.register(f.clone());
    f.set_status(200);
    f.set_models("client-model", "up-model");
    f.bytes.fetch_add(42, Ordering::SeqCst);
    f.append_content(b"upstream-chunk");
    f.append_content_down(b"client-chunk");

    // Field access: atomics via .load(Ordering::SeqCst), inner struct via with_inner or getters.
    assert_eq!(f.bytes.load(Ordering::SeqCst), 42);
    assert_eq!(f.status(), 200);
    assert_eq!(f.with_inner(|i| i.orig_model.clone()), "client-model");
    assert_eq!(f.real_model(), "up-model");
    assert_eq!(f.model_display(), "client-model -> up-model");
    assert_eq!(f.snapshot_content(), b"upstream-chunk");
    assert_eq!(f.snapshot_content_down(), b"client-chunk");
    assert_eq!(f.with_inner(|i| i.gave_up), false);
    assert!(!f.delivered.load(Ordering::SeqCst));

    let snap = f.snapshot();
    assert_eq!(snap.status, 200);

    rig.app.recorder.add_finished(&f);
    let fin = rig.app.recorder.finished.snapshot();
    assert_eq!(fin.len(), 1);
    assert_eq!(fin[0].status, 200);
    assert_eq!(fin[0].model, "client-model -> up-model");

    clear_stats(&rig.app);
    assert!(rig.app.recorder.finished.snapshot().is_empty());
    assert_eq!(rig.app.recorder.stats.bytes_up.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn example_switch_reload_ui_lang_and_tray() {
    use support::*;
    let rig =
        ProxyRig::new_with_config(r#"{"listen":"127.0.0.1:0","upstream":"http://a.example"}"#);
    let b_path = rig.temp.write_named(
        "b.json",
        r#"{"listen":"127.0.0.1:0","upstream":"http://b.example"}"#,
    );

    rig.clear_tray_cfg_channel().await;
    switch_config(&rig.app, &b_path).unwrap();
    assert_eq!(rig.current_config().upstream, "http://b.example");
    assert_eq!(
        rig.app.config.current_config_path().file_name().unwrap(),
        "b.json"
    );
    assert!(rig.app.tray.try_recv_cfg().await.is_some());
    assert!(rig.app.tray.try_recv_cfg().await.is_none());

    // Failed switch posts no notification.
    let err = switch_config(&rig.app, rig.temp.path().join("missing.json"));
    assert!(err.is_err());
    assert!(rig.app.tray.try_recv_cfg().await.is_none());

    // Legacy ui_lang migration + program-settings override.
    rig.temp.write_config(
        "{\n  \"max_retries\": 3,\n  \"upstream\": \"http://x\",\n  \"ui_lang\": \"zh\"\n}\n",
    );
    rig.app.config.set_current_path(&rig.temp.config_path);
    resolve_program_ui_lang(&rig.app);
    assert_eq!(rig.app.platform.current_ui_lang(), "zh");
    assert_eq!(rig.app.config.read_program_setting("ui-lang"), "zh");
    assert_eq!(
        std::fs::read_to_string(&rig.temp.config_path).unwrap(),
        "{\n  \"max_retries\": 3,\n  \"upstream\": \"http://x\"\n}\n"
    );

    assert_eq!(
        tray_tip(&rig.app.platform, 0, 0, "degraded"),
        "Proxy429\nidle"
    );
    assert_eq!(
        tray_tip(&rig.app.platform, 2, 3, "error"),
        "Proxy429\n⚠ 配置加载失败，未转发任何请求；打开控制台修复\nactive 2\nwaiting 3"
    );
}

#[tokio::test]
async fn example_forward_to_sink_direct() {
    use support::*;
    let rig = ProxyRig::new();
    let f = rig.app.recorder.new_flight();
    f.set_models("claude-a", "claude-b");
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );

    let sse = concat!(
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Read\",\"input\":{}}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\\\"a\\\"}\"}}\n\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t2\",\"name\":\"web_search\",\"input\":{}}}\n\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    )
    .as_bytes()
    .to_vec();
    let mut reader = StreamLineReader::from_bytes(sse);
    let mut sink = BufferSink::new();
    forward_to_sink(
        &mut reader,
        &[],
        200,
        &headers,
        &f,
        &rig.app.recorder.stats,
        ForwardOpts::default(),
        &mut sink,
    )
    .await;

    assert_eq!(sink.status, 200);
    assert!(f.delivered.load(Ordering::SeqCst));
    assert_eq!(f.tool_calls_tag(), "[Read*1][web_search*0]");
}

#[test]
fn example_recorder_parse_adapters() {
    use support::*;
    let stats = LiveStats::default();
    let mut last_out = 0i64;
    let mut last_in = 0i64;
    let mut last_cr = 0i64;
    let mut last_cc = 0i64;
    let mut saw = false;
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":5,"cache_creation_input_tokens":3,"output_tokens":1}}}"#,
        &mut last_out,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    assert_eq!(
        (last_in, last_cr, last_cc, last_out, saw),
        (10, 5, 3, 1, false)
    );
    assert_eq!(stats.with_inner(|s| s.cache_read), 5);

    let (i, cr, cc, o, ok) = ParseNonStreamUsage(br#"{"usage":{"input_tokens":143,"cache_read_input_tokens":61568,"cache_creation_input_tokens":7,"output_tokens":5}}"#);
    assert!(ok && i == 143 && cr == 61568 && cc == 7 && o == 5);
    assert_eq!(ParseNonStreamUsage(b"not json").4, false);

    let (ts, ok) = parse_tool_call_start_go(br#"data: {"type":"content_block_start","index":3,"content_block":{"type":"server_tool_use","id":"s1","name":"web_search","input":{"query":"q"}}}"#);
    assert!(ok && ts.index == 3 && ts.name == "web_search");
    assert!(!is_empty_args_json_bytes(&ts.input));

    let (idx, part, ok) = parse_tool_args_delta_go(br#"data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"a\":"}}"#);
    assert!(ok && idx == 2 && part == r#"{"a":"#);

    let (_id, _empty, ok) = parse_responses_tool_done_go(b"not json");
    assert!(!ok);
    assert_eq!(cache_hit_rate(0, 0, 0), "-");
}

// === VERBATIM API_SURFACE EXAMPLES END ===

#[tokio::test]
async fn smoke_degraded_startup_reload_switch_console_tray_and_png() {
    use support::*;

    // 1. Degraded config: load_startup_config salvages listen, degraded reason non-empty.
    let broken_dir = TempConfigDir::new("{not valid json");
    let (degraded_cfg, degraded_warns, degraded_reason) =
        load_startup_config(&broken_dir.config_path);
    assert!(!degraded_reason.is_empty(), "degraded reason expected");
    assert!(degraded_warns.is_empty());
    assert_eq!(degraded_cfg.listen, p429_config::DEFAULT_DEGRADED_LISTEN);
    assert_eq!(degraded_cfg.upstream, "");

    // start_server: degraded + occupied configured port -> falls back to 127.0.0.1:8080 or :0.
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").expect("occupy port");
    let occ_port = occupied.local_addr().unwrap().port();
    let mut cfg_occ = degraded_cfg.clone();
    cfg_occ.listen = format!("127.0.0.1:{occ_port}");
    let rig_deg = ProxyRig::new_with_cfg(cfg_occ);
    rig_deg
        .app
        .config
        .set_config_load_error("config.json: broken");
    let h = start_server(rig_deg.app.clone(), None)
        .await
        .expect("degraded start_server falls back");
    assert_ne!(h.bound_addr.port(), occ_port);
    assert_eq!(console_addr(&rig_deg.app), h.bound_addr.to_string());
    h.shutdown().await;

    // Non-degraded occupied port -> bind error.
    let rig_nd = ProxyRig::new();
    let err = match start_server(rig_nd.app.clone(), Some(&format!("127.0.0.1:{occ_port}"))).await {
        Ok(h) => {
            h.abort();
            panic!("non-degraded bind to occupied port must fail");
        }
        Err(e) => e,
    };
    assert!(err.kind() == std::io::ErrorKind::AddrInUse || err.raw_os_error().is_some());

    // 2. Reload failure keeps active config; fix recovers; stats preserved; reconcile failure ignored.
    let rig = ProxyRig::new_with_config(
        r#"{"listen":"127.0.0.1:0","upstream":"http://initial.example","max_retries":0}"#,
    );
    rig.app
        .recorder
        .stats
        .bytes_up
        .fetch_add(55, Ordering::SeqCst);
    rig.temp.write_config("{broken");
    assert!(reload_config(&rig.app).is_err());
    assert!(!rig.app.config.config_load_error().is_empty());
    assert_eq!(rig.current_config().upstream, "http://initial.example");

    rig.temp.write_config(&format!(
        r#"{{"listen":"127.0.0.1:0","upstream":"http://fixed.example","max_retries":1,"responses_listen":"127.0.0.1:{occ_port}"}}"#
    ));
    reload_config(&rig.app).expect("reload succeeds despite occupied responses_listen");
    assert_eq!(rig.app.config.config_load_error(), "");
    assert_eq!(rig.current_config().upstream, "http://fixed.example");
    assert_eq!(rig.current_config().max_retries, 1);
    assert_eq!(rig.app.recorder.stats.bytes_up.load(Ordering::SeqCst), 55);

    // 3. Console handlers through p429_logview::router (wire_console_deps wired per-instance).
    rig.clear_tray_cfg_channel().await;
    rig.clear_tray_kick_channel().await;

    let r_reload =
        call_logview_router(&rig.app, "POST", "/__reload", &[], "", "127.0.0.1:12345").await;
    assert_eq!(r_reload.status, 200, "{}", r_reload.text());

    let r_reset = call_logview_router(
        &rig.app,
        "POST",
        "/__resetstats",
        &[],
        "",
        "127.0.0.1:12345",
    )
    .await;
    assert_eq!(r_reset.status, 200);
    assert_eq!(rig.app.recorder.stats.bytes_up.load(Ordering::SeqCst), 0);

    // Save to a non-existent current config path -> creates file + tray cfg notification.
    let mut cfg = rig.current_config();
    assert_eq!(cfg.responses_listen, format!("127.0.0.1:{occ_port}"));
    let _ = &mut cfg;
    let d_path = rig.temp.path().join("d.json");
    rig.app.config.set_current_path(&d_path);
    rig.clear_tray_cfg_channel().await;
    let save_body = r#"{"upstream":"http://d.example","listen":"127.0.0.1:0"}"#;
    let r_save = call_logview_router(
        &rig.app,
        "POST",
        "/__config",
        &[],
        save_body,
        "127.0.0.1:12345",
    )
    .await;
    assert_eq!(r_save.status, 200, "save body: {}", r_save.text());
    assert!(d_path.exists());
    assert!(
        rig.app.tray.try_recv_cfg().await.is_some(),
        "create save notifies tray"
    );
    let r_save2 = call_logview_router(
        &rig.app,
        "POST",
        "/__config",
        &[],
        save_body,
        "127.0.0.1:12345",
    )
    .await;
    assert_eq!(r_save2.status, 200);
    assert!(
        rig.app.tray.try_recv_cfg().await.is_none(),
        "ordinary save must not notify tray"
    );

    // Removed keys rejected with migration hint and never written.
    let bad_path = rig.temp.path().join("bad.json");
    rig.app.config.set_current_path(&bad_path);
    let r_bad = call_logview_router(
        &rig.app,
        "POST",
        "/__config",
        &[],
        r#"{"upstream":"http://x","translateNone2Low":true}"#,
        "127.0.0.1:12345",
    )
    .await;
    assert_eq!(r_bad.status, 400);
    let bad_body = r_bad.text();
    assert!(
        bad_body.contains(r#"config key "translateNone2Low" was removed"#),
        "body: {bad_body}"
    );
    assert!(bad_body.contains("convertOff2Low"), "body: {bad_body}");
    assert!(!bad_path.exists());

    // Switch via console.
    rig.temp.write_named(
        "b.json",
        r#"{"listen":"127.0.0.1:0","upstream":"http://b.example"}"#,
    );
    rig.temp.write_named(
        "c.json",
        r#"{"listen":"127.0.0.1:0","upstream":"http://c.example"}"#,
    );
    rig.clear_tray_cfg_channel().await;
    let r_sw = call_logview_router(
        &rig.app,
        "POST",
        "/__switch",
        &[],
        r#"{"name":"b.json"}"#,
        "127.0.0.1:12345",
    )
    .await;
    assert_eq!(r_sw.status, 200, "{}", r_sw.text());
    assert_eq!(rig.current_config().upstream, "http://b.example");
    assert!(rig.app.tray.try_recv_cfg().await.is_some());

    // Delete non-current succeeds + notifies; delete current refused + no notify.
    rig.clear_tray_cfg_channel().await;
    let r_del = call_logview_router(
        &rig.app,
        "POST",
        "/__delconfig",
        &[],
        r#"{"name":"c.json"}"#,
        "127.0.0.1:12345",
    )
    .await;
    assert_eq!(r_del.status, 200, "{}", r_del.text());
    assert!(rig.app.tray.try_recv_cfg().await.is_some());
    let r_del_cur = call_logview_router(
        &rig.app,
        "POST",
        "/__delconfig",
        &[],
        r#"{"name":"b.json"}"#,
        "127.0.0.1:12345",
    )
    .await;
    assert_eq!(r_del_cur.status, 400);
    assert!(rig.app.tray.try_recv_cfg().await.is_none());

    // Rename current config -> checkmark follows new name + notify.
    let r_ren = call_logview_router(
        &rig.app,
        "POST",
        "/__renameconfig",
        &[],
        r#"{"old":"b.json","new":"e.json"}"#,
        "127.0.0.1:12345",
    )
    .await;
    assert_eq!(r_ren.status, 200, "{}", r_ren.text());
    assert_eq!(
        rig.app.config.current_config_path().file_name().unwrap(),
        "e.json"
    );
    assert!(rig.app.tray.try_recv_cfg().await.is_some());

    // 4. Tray kick coalescing + menu + PNG roundtrip.
    rig.clear_tray_kick_channel().await;
    rig.app.recorder.stats.add_waiting(1);
    assert!(rig.app.tray.try_recv_kick().await.is_some());
    rig.app.recorder.stats.add_waiting(-1);
    rig.app.recorder.stats.add_active(1);
    rig.app.recorder.stats.add_active(-1);
    assert!(rig.app.tray.try_recv_kick().await.is_some());
    assert!(
        rig.app.tray.try_recv_kick().await.is_none(),
        "kick channel must coalesce burst"
    );
    rig.app.recorder.stats.add_active(-1); // balance back to 0

    assert_eq!(tray_state(&rig.app.recorder.stats), 0);
    let snap = compute_tray_poll_snapshot(&rig.app.recorder.stats, true, true);
    assert_eq!(snap.state, 3);
    assert_eq!(snap.cfg_key, "error");
    assert_eq!(
        tray_tip(&rig.app.platform, 0, 0, "warn"),
        "Proxy429\n⚠ Removed config keys - see console docs\nidle"
    );
    rig.app.platform.apply_ui_lang("zh");
    assert_eq!(logs_label(&rig.app.platform), "查看日志");
    assert_eq!(quit_label(&rig.app.platform), "退出代理");
    let spec = build_tray_menu_spec(
        &rig.app.platform,
        &["a.json".to_string(), "b.json".to_string()],
        "b.json",
    );
    assert_eq!(spec.items[0].id, MENU_ID_LOGS);
    assert_eq!(spec.items[1].id, MENU_ID_SWITCH_CFG);
    assert_eq!(spec.items[1].children.len(), 3);
    assert_eq!(
        parse_config_menu_item_id(&spec.items[1].children[0].id).as_deref(),
        Some("a.json")
    );
    assert!(!spec.items[1].children[0].checked);
    assert!(spec.items[1].children[1].checked);
    assert_eq!(spec.items[1].children[2].id, MENU_ID_REFRESH);
    assert!(spec.items[2].is_separator);
    assert_eq!(spec.items[3].id, MENU_ID_QUIT);

    let rgba = status_circle_pixels(8, 10, 200, 30);
    let png_bytes = rgba_to_png(8, 8, &rgba);
    let decoder = png::Decoder::new(std::io::Cursor::new(png_bytes.clone()));
    let mut reader = decoder.read_info().expect("png header");
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("png frame");
    assert_eq!((info.width, info.height), (8, 8));
    assert_eq!(&buf[..info.buffer_size()], &rgba[..]);
    assert_eq!(
        make_status_icon_format(0, false),
        rgba_to_png(32, 32, &status_circle_pixels(32, 150, 150, 150))
    );
    assert_eq!(status_rgb_for_state(2), (10, 200, 30));
    assert_eq!(status_rgb_for_state(3), (220, 30, 20));
    let ico = rgba_to_ico(32, 32, &status_circle_pixels(32, 150, 150, 150));
    assert_eq!(ico.len(), 4286);
}

#[tokio::test]
async fn smoke_reconcile_responses_server_real_listener_and_alpha_main_port() {
    use support::*;
    let sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_r\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":2,\"output_tokens\":1}}}\n\nevent: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"echo\"}}\n\nevent: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":3}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    let upstream = spawn_sync_upstream(move |_req| MockResp::sse(sse)).await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });

    let bound = rig
        .app
        .translate
        .reconcile_responses_server("127.0.0.1:0", main_next_handler(&rig.app))
        .expect("reconcile")
        .expect("bound addr");
    assert_eq!(rig.app.translate.responses_bound_addr(), Some(bound));

    let resp_url = format!("http://{bound}/v1/responses");
    let out = http_post_json(&resp_url, r#"{"model":"m","input":"hi","stream":true}"#).await;
    assert_eq!(out.status, 200, "body: {}", out.text());
    assert!(
        out.text().contains("response.completed"),
        "body: {}",
        out.text()
    );

    let alpha_url = format!("http://{bound}/alpha/search");
    let alpha = http_post_json(
        &alpha_url,
        r#"{"id":"s1","model":"gpt-5-codex","input":"hi","commands":{"time":[{"utc_offset":"+08:00"}]}}"#,
    )
    .await;
    assert_eq!(alpha.status, 200, "alpha body: {}", alpha.text());
    assert!(
        alpha.text().contains("Current time at UTC+08:00"),
        "alpha body: {}",
        alpha.text()
    );

    rig.app.translate.shutdown_responses_server();
    assert_eq!(rig.app.translate.responses_bound_addr(), None);

    // Main port /alpha/search is forwarded to upstream like any path (no special-casing on handler).
    let main_srv = serve_main_router(&rig.app).await;
    let up_before = upstream.hit_count();
    let r_main_alpha = http_post_json(
        &main_srv.endpoint("/alpha/search"),
        r#"{"id":"s2","model":"gpt-5-codex","input":"hello"}"#,
    )
    .await;
    assert_eq!(r_main_alpha.status, 200);
    assert!(upstream.hit_count() > up_before);
    assert_eq!(
        upstream.requests_snapshot().last().unwrap().path,
        "/alpha/search"
    );
}

#[tokio::test]
async fn smoke_cross_file_helpers_search_and_alpha_guards() {
    use support::*;

    // Effort E2E helper + Go-cased aliases.
    let rig = ProxyRig::new();
    let (route_bodies, fb_bodies, route_called, recent) = runEffortE2E(
        &rig,
        |route_url, _fb_url| Config {
            upstream: "http://no-default.example.com".to_string(),
            max_retries: 0,
            total_budget_s: 10.0,
            recent_sample_window: 5,
            routes: vec![RouteRule {
                pattern: "claude-opus*".to_string(),
                url: route_url.to_string(),
                api: "sk-route".to_string(),
                effort: "max".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        },
        EFFORT_ADAPTIVE_HIGH,
    )
    .await;
    assert!(route_called);
    assert!(fb_bodies.is_empty());
    assert_eq!(route_bodies.len(), 1);
    assert!(
        route_bodies[0]
            .windows(14)
            .any(|w| w == br#""effort":"max""#),
        "route body: {}",
        String::from_utf8_lossy(&route_bodies[0])
    );
    assert!(recent.contains(r#""thinkFrom":"high""#), "recent: {recent}");
    assert!(recent.contains(r#""thinkTo":"max""#), "recent: {recent}");
    let models = recentModels(&recent);
    assert!(
        hasModel(&models, "claude-opus-4-8 [max]"),
        "models: {models:?}"
    );
    assert!(
        recent.contains(r#""model":"claude-opus-4-8"#),
        "recent: {recent}"
    );
    assert_eq!(non_empty_think_to_values(&recent), vec!["max".to_string()]);
    assert_no_think_rewrite_badge(r#"{"thinkTo":"","thinkFrom":"high"}"#);
    assert_eq!(
        topLevelKeys(br#"{"a":1,"b":2}"#),
        vec!["a".to_string(), "b".to_string()]
    );
    assert_eq!(top_level_keys(br#"{"x":1}"#), vec!["x".to_string()]);

    // Search E2E (no_search route redirects standalone marker search to search_fallback).
    let rig2 = ProxyRig::new();
    let (out, sf_bodies, route_hit) = run_search_e2e(
        &rig2,
        SearchRoute {
            model: "deepseek-flash".to_string(),
            ..Default::default()
        },
        SEARCH_SUBAGENT_REQ,
    )
    .await;
    assert!(!route_hit, "no_search route must not be called");
    assert_eq!(sf_bodies.len(), 1);
    assert!(out.contains("广州天气预报"), "out: {out}");
    assert!(out.contains("message_stop"));
    let _ = missing_passthrough_parts(&out);

    let rig3 = ProxyRig::new();
    let (out_full, sf_bodies_full, route_hit_full, recent_full) = runSearchE2EFull(
        &rig3,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            model: "ark-opus".to_string(),
            no_search: true,
            ..Default::default()
        },
        Some(SearchRoute {
            model: "deepseek-flash".to_string(),
            ..Default::default()
        }),
        false,
        SEARCH_SUBAGENT_REQ,
        None,
    )
    .await;
    assert!(!route_hit_full);
    assert_eq!(sf_bodies_full.len(), 1);
    assert!(out_full.contains("message_stop"));
    assert!(recent_full.contains("model"), "recent_full: {recent_full}");
    let _ = check_passthrough(&out_full);

    // Search guard E2E (native route with marker search, empty results -> fixed text).
    let rig4 = ProxyRig::new();
    let res = runSearchGuardE2E(
        &rig4,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            model: "deepseek-flash".to_string(),
            no_bullshit_on_empty_standalone_search: Some(true),
            ..Default::default()
        },
        None,
        true,
        SEARCH_SUBAGENT_REQ,
        200,
        "text/event-stream",
        &search_guard_upstream_sse("[]", SEARCH_GUARD_FABRICATED_ANSWER),
        None,
    )
    .await;
    assert!(!res.route_called);
    assert_eq!(res.status, 200);
    assert!(
        res.client.contains(SEARCH_GUARD_FIXED_TEXT),
        "client: {}",
        res.client
    );
    assert!(!res.client.contains(SEARCH_GUARD_FABRICATED_ANSWER));
    assert!(res.flight.search_guard, "flight: {:?}", res.flight);
    assert!(res.upstream_body.contains("web_search"));

    // Alpha guard lane: empty result replaced + direct time command untouched (want_flight = false).
    let rig5 = ProxyRig::new();
    let (a_out, a_recent) = runAlphaGuardLane(
        &rig5,
        &searchGuardAlphaRoute(),
        ALPHA_SEARCH_REQ_WITH_HISTORY,
        &searchGuardUpstreamSSE("[]", SEARCH_GUARD_RESPONSES_FABRICATED),
        true,
    )
    .await;
    assert!(
        a_out.contains(SEARCH_GUARD_FIXED_TEXT),
        "alpha out: {a_out}"
    );
    assert!(!a_out.contains(SEARCH_GUARD_RESPONSES_FABRICATED));
    assert!(
        a_recent.contains(r#""searchGuard":true"#),
        "recent: {a_recent}"
    );

    let (direct_out, direct_recent) = runAlphaGuardLane(
        &rig5,
        &searchGuardAlphaRoute(),
        r#"{"id":"s2","model":"gpt-5-codex","commands":{"time":[{"utc_offset":"+08:00"}]}}"#,
        "",
        false,
    )
    .await;
    assert!(
        direct_out.contains("Current time at UTC+08:00"),
        "direct out: {direct_out}"
    );
    assert!(direct_recent.is_empty());

    // Responses lane helpers: normal structural search + empty-search guard replacement (Grok Build).
    let rig6 = ProxyRig::new();
    let cfg_think = Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "grok*".to_string(),
            model: "deepseek-flash".to_string(),
            claude_search_thinking: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let (lane_up, lane_out, lane_recent) =
        runResponsesLane(&rig6, &cfg_think, GROK_SEARCH_REQ).await;
    assert!(
        lane_up.contains(r#""type":"adaptive""#),
        "lane_up: {lane_up}"
    );
    assert!(lane_up.contains(r#""effort":"max""#), "lane_up: {lane_up}");
    assert!(lane_out.contains("output_text"), "lane_out: {lane_out}");
    assert!(
        lane_recent.contains(r#""searchMarker":true"#),
        "lane_recent: {lane_recent}"
    );

    let (g_out, g_recent) = runResponsesGuardLane(
        &rig6,
        &searchGuardResponsesRoute(),
        GROK_SEARCH_REQ,
        &searchGuardUpstreamSSE("[]", SEARCH_GUARD_RESPONSES_FABRICATED),
    )
    .await;
    let g_json: Value = serde_json::from_str(&g_out).expect("responses JSON");
    assert_eq!(g_json["status"], "completed");
    let g_text = g_json["output"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|it| it["content"].as_array())
        .flatten()
        .filter_map(|c| c["text"].as_str())
        .collect::<String>();
    assert_eq!(g_text, SEARCH_GUARD_FIXED_TEXT);
    assert!(!g_out.contains(SEARCH_GUARD_RESPONSES_FABRICATED));
    assert!(
        g_recent.contains(r#""searchGuard":true"#),
        "recent: {g_recent}"
    );

    // BodyCapture + setCfg + parseBody.
    let cap = BodyCapture::new();
    cap.set(b"{\"a\":1}");
    assert_eq!(cap.get(), "{\"a\":1}");
    assert_eq!(parseBody(br#"{"k":"v"}"#).get("k"), Some(&json!("v")));
    setCfg(&rig6.app, true);
    assert_eq!(
        rig6.current_config()
            .classifier_route
            .as_ref()
            .unwrap()
            .classifier_thinking,
        "off"
    );
    setCfg(&rig6.app, false);
    assert!(rig6.current_config().classifier_route.is_none());
}

#[tokio::test]
async fn smoke_bin_version_and_run_from_args() {
    use support::*;

    run_from_args(vec!["--version".to_string()])
        .await
        .expect("run_from_args --version");
    run_from_args(vec!["-version".to_string()])
        .await
        .expect("run_from_args -version");
    let f = parse_cli_args(&["-config=x.json".into(), "--no-tray".into()]).unwrap();
    assert_eq!(f.config, "x.json");
    assert!(f.no_tray);

    let bin = env!("CARGO_BIN_EXE_proxy429");
    for flag in ["--version", "-version"] {
        let out = tokio::time::timeout(
            Duration::from_secs(15),
            tokio::process::Command::new(bin).arg(flag).output(),
        )
        .await
        .expect("bin --version timed out")
        .expect("spawn proxy429");
        assert!(out.status.success(), "bin {flag} failed: {out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("proxy429 {}\n", p429_proxy::VERSION)
        );
    }

    let bad = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::process::Command::new(bin)
            .arg("--definitely-unknown-flag")
            .output(),
    )
    .await
    .expect("bin bad flag timed out")
    .expect("spawn proxy429 bad flag");
    assert_eq!(bad.status.code(), Some(2), "unknown flag exits 2: {bad:?}");
}

#[tokio::test]
async fn smoke_main_pipeline_meta_propagation() {
    use support::*;
    let upstream = spawn_sync_upstream(|_req| MockResp::sse(&sse_ok_fixture())).await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });

    let now = SystemTime::now();
    let mut req = make_req(
        "POST",
        "/v1/messages",
        &[("Content-Type", "application/json")],
        br#"{"model":"m","stream":true,"messages":[{"role":"user","content":"Perform a web search for the query: X"}]}"#.to_vec(),
    );
    req.meta.conv_id = "conv-meta-1".to_string();
    req.meta.think = "low".to_string();
    req.meta.alpha_search = true;
    req.meta.req_down = Some(Bytes::from_static(b"{\"orig_down\":true}"));
    req.meta.search_replay = Some(SearchReplayCtx {
        conv_id: "conv-meta-1".to_string(),
        proactive_cutoff: 3,
        restored: vec![now],
    });

    let ctrl = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
    req.meta.ctrl = Some(ctrl.clone());
    let resp = call_main_pipeline(&rig.app, req).await.unwrap();
    let _ = collect_proxy_response(resp).await;

    let rows = {
        for _ in 0..100 {
            let r = rig.finished();
            if !r.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        rig.finished()
    };
    assert_eq!(rows.len(), 1);
    let f = &rows[0];
    assert_eq!(f.conv_id, "conv-meta-1");
    assert_eq!(f.think, "low");
    assert_eq!(f.search_stripped, 3);
    assert!(f.search_marker, "alpha_search/marker sets search_marker");
    assert!(f.req_down.is_some(), "meta.req_down recorded on flight");
    assert_eq!(
        f.req_down.as_deref(),
        Some(br#"{"orig_down":true}"#.as_slice())
    );
    assert!(ctrl.down_tap().is_some());
}

#[test]
fn smoke_test_internals_go_adapters() {
    use support::*;
    let body = SEARCH_SUBAGENT_REQ.as_bytes();
    assert_eq!(test_internals::extractModel(body), "claude-opus-4-8");
    assert!(test_internals::hasSearchSubagentMarker(body));
    assert_eq!(
        test_internals::detectClassifier(body),
        ClassifierSource::None
    );
    let (nb, ok) = test_internals::disableThinkingInBody(br#"{"thinking":{"type":"enabled"}}"#);
    assert!(ok);
    assert!(String::from_utf8_lossy(&nb).contains("\"disabled\""));
    assert_eq!(
        test_internals::getStringField(br#"{"model":"m"}"#, "model"),
        "m"
    );
    assert_eq!(
        test_internals::getBoolField(br#"{"stream":true}"#, "stream"),
        (true, true)
    );
    assert_eq!(
        test_internals::getBoolField(br#"{"stream":1}"#, "stream"),
        (false, false)
    );
    assert!(test_internals::isDeepSeekHarnessUA("deepseek-harness/0.9"));
    assert!(!test_internals::responsesAPIPath("http://x").is_empty());
    assert_eq!(test_internals::classifierTag(2), "(codex)");
    assert_eq!(test_internals::classifierTag(3), "(grok)");
    assert_eq!(test_internals::classifierTag(1), "");
    let lvl = test_internals::summaryLevelConfig("low", "query");
    assert!(lvl.contains("query"));
}
