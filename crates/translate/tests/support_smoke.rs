//! Smoke tests for `tests/support/` builders and `p429-translate` server/state entry contracts.

mod support;

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use http::header::CONTENT_TYPE;
use p429_pipeline::ProxyRequest;
use p429_testkit::{local_proxy_req, remote_req};
use p429_translate::{
    alpha_search_handler, build_tool_registry, chat_completions_handler, responses_handler,
    responses_router, serve_alpha_search, serve_chat_completions, serve_responses, t_reg_json,
    TranslateError, TranslateState,
};
use serde_json::{json, Value};

use support::{
    axum_req, bool_field, call_next, call_next_body, call_next_string, i64_field, json_eq_go,
    mock_next, mock_next_fn, mock_next_recording, mock_next_scripted, proxy_req,
    proxy_req_with_remote, router_call, str_field, CapturedRequests, MockNextReply,
    RecordingFlightTap, TranslateTestRig,
};

fn free_addr() -> std::net::SocketAddr {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("local addr")
}

async fn tcp_reaches(addr: std::net::SocketAddr) -> bool {
    // Live loopback listeners accept in <1ms. Closed Windows listeners can delay the connect error by ~2s;
    // a bounded timeout treats non-completion as unreachable without misclassifying a live listener.
    match tokio::time::timeout(
        Duration::from_millis(150),
        tokio::net::TcpStream::connect(addr),
    )
    .await
    {
        Ok(Ok(stream)) => {
            drop(stream);
            true
        }
        _ => false,
    }
}

async fn wait_until_unreachable(addr: std::net::SocketAddr, budget: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + budget;
    while tokio::time::Instant::now() < deadline {
        if !tcp_reaches(addr).await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    !tcp_reaches(addr).await
}

fn simple_chat_sse() -> String {
    concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_s\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi there\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    )
    .to_string()
}

#[test]
fn support_json_eq_go_and_parsers() {
    assert!(json_eq_go(&json!(1), &json!(1.0)));
    assert!(json_eq_go(
        &json!(9007199254740993i64),
        &json!(9007199254740993i64)
    ));
    assert!(json_eq_go(
        &json!({"a": [1, true, null]}),
        &json!({"a": [1.0, true, null]})
    ));
    assert!(!json_eq_go(&json!({"a": 1}), &json!({"a": 2})));
    assert!(!json_eq_go(&json!([1, 2]), &json!([2, 1])));

    let raw = br#"{"z":1,"a":{"b":2},"m":3}"#;
    assert_eq!(support::top_level_keys(raw), vec!["z", "a", "m"]);
    let (chunks, done) = support::parse_chat_chunks("data: {\"x\":1}\n\ndata: [DONE]\n\n");
    assert!(done);
    assert_eq!(chunks.len(), 1);

    let (names, datas) = support::resp_stream_events("event: response.created\ndata: {\"sequence_number\":0}\n\nevent: response.completed\ndata: {\"sequence_number\":1}\n\n");
    support::assert_seq_numbers(&datas);
    support::assert_seq_numbers_named(&names, &datas);
    assert_eq!(names, vec!["response.created", "response.completed"]);
}

#[tokio::test]
async fn support_mock_next_builders_work() {
    let captured: CapturedRequests = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let h = mock_next_recording(MockNextReply::json("{\"ok\":true}"), captured.clone());
    let (st, hmap, b) = call_next_body(&h, proxy_req("POST", "/v1/messages", "{}")).await;
    assert_eq!(st, 200);
    assert_eq!(
        hmap.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("application/json")
    );
    assert_eq!(b, br#"{"ok":true}"#.to_vec());
    assert_eq!(captured.lock().len(), 1);

    let dyn_h = mock_next_fn(|req: &ProxyRequest| {
        if req.path() == "/v1/messages" {
            MockNextReply::sse(simple_chat_sse())
        } else {
            MockNextReply::json_status(418, "{\"teapot\":true}")
        }
    });
    let (st2, _, body2) = call_next_string(&dyn_h, proxy_req("POST", "/other", "{}")).await;
    assert_eq!(st2, 418);
    assert!(body2.contains("teapot"));
    let (st3, _, body3) = call_next_string(&dyn_h, proxy_req("POST", "/v1/messages", "{}")).await;
    assert_eq!(st3, 200);
    assert!(body3.contains("hi there"));

    let (seq_h, seq_cap) = mock_next_scripted(vec![
        MockNextReply::json_status(500, "{\"n\":1}"),
        MockNextReply::json("{\"n\":2}"),
    ]);
    assert_eq!(
        call_next_string(&seq_h, proxy_req("POST", "/a", ""))
            .await
            .0,
        500
    );
    assert_eq!(
        call_next_string(&seq_h, proxy_req("POST", "/b", ""))
            .await
            .0,
        200
    );
    assert_eq!(
        call_next_string(&seq_h, proxy_req("POST", "/c", ""))
            .await
            .0,
        200
    );
    assert_eq!(seq_cap.lock().len(), 3);

    let sse_h = mock_next(MockNextReply::sse_chunks(
        vec!["data: 1\n\n".to_string(), "data: 2\n\n".to_string()],
        Duration::from_millis(2),
    ));
    let (_, _, sse_body) = call_next_string(&sse_h, proxy_req("POST", "/", "")).await;
    assert_eq!(sse_body, "data: 1\n\ndata: 2\n\n");

    let fail_h = mock_next(MockNextReply::sse_chunks_fail_after(
        vec!["data: first\n\n".to_string()],
        Duration::ZERO,
    ));
    let err = call_next(&fail_h, proxy_req("POST", "/", ""), 1 << 20)
        .await
        .expect_err("failing body stream must produce error on collect");
    assert!(err.to_string().contains("interrupted") || !err.to_string().is_empty());

    let e_h = mock_next(MockNextReply::error("boom"));
    let err2 = call_next(&e_h, proxy_req("POST", "/", ""), 1 << 20)
        .await
        .expect_err("scripted next error");
    assert_eq!(err2.to_string(), "boom");
}

#[test]
fn t_reg_json_and_tool_registry_helpers() {
    let reg = support::stream_traces_registry();
    let v = t_reg_json(&reg);
    assert_eq!(reg.tools.len(), 3);
    let specs = v["specs"].as_object().expect("specs object");
    assert!(specs.values().any(|s| s["kind"] == 0));
    assert!(specs.values().any(|s| s["kind"] == 1));
    assert!(specs.values().any(|s| s["kind"] == 2));
    assert_eq!(
        reg.lookup("ns__doit").map(|s| s.name.as_str()),
        Some("doit")
    );
    assert!(reg.is_custom_tool("apply_patch"));

    let empty_reg = build_tool_registry(&[]);
    assert_eq!(t_reg_json(&empty_reg)["tools"], json!([]));
    assert_eq!(t_reg_json(&empty_reg)["specs"], json!({}));

    let pair = support::test_search_block_pair();
    assert_eq!(pair.0["id"], "srvtoolu_1");
    assert_eq!(pair.0["input"]["query"], "测试查询");
    assert_eq!(pair.1["tool_use_id"], "srvtoolu_1");
}

#[test]
fn flight_tap_records_bytes_and_refreshes() {
    use p429_pipeline::FlightTap;
    let tap = RecordingFlightTap::new();
    tap.append_content_down(b"hello ");
    tap.append_content_down(b"world");
    tap.refresh_archived_down();
    assert_eq!(tap.down_string(), "hello world");
    assert_eq!(tap.refresh_count(), 1);
}

#[test]
fn watermark_monotonic_and_skips_empty_conv_id() {
    let st = TranslateState::default();
    let t1 = UNIX_EPOCH + Duration::from_secs(1_700_000_100);
    let t0 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let t2 = UNIX_EPOCH + Duration::from_secs(1_700_000_200);

    st.learn_search_cutoff("", t2);
    assert!(st.search_cutoff_for("").is_none());

    st.learn_search_cutoff("c1", t1);
    assert_eq!(st.search_cutoff_for("c1"), Some(t1));
    st.learn_search_cutoff("c1", t0);
    assert_eq!(st.search_cutoff_for("c1"), Some(t1), "watermark only rises");
    st.learn_search_cutoff("c1", t2);
    assert_eq!(st.search_cutoff_for("c1"), Some(t2));

    st.learn_search_cutoff("c2", p429_translate::test_internals::go_zero_system_time());
    assert!(
        st.search_cutoff_for("c2").is_none(),
        "Go zero time sentinel ignored"
    );
}

#[tokio::test]
async fn handlers_local_head_method_and_invalid_json_guards() {
    let state = support::test_translate_state();
    let next = mock_next(MockNextReply::sse(simple_chat_sse()));

    let rh = responses_handler(state.clone(), next.clone());
    // Remote -> 403 plain text.
    let (st, _, body) = call_next_string(
        &rh,
        proxy_req_with_remote("POST", "/v1/responses", "192.0.2.9:1234", "{}"),
    )
    .await;
    assert_eq!(st, 403);
    assert_eq!(body, "forbidden (local only)\n");
    // HEAD -> 200 empty.
    let (st, _, body) = call_next(&rh, proxy_req("HEAD", "/v1/responses", ""), 1024)
        .await
        .unwrap();
    assert_eq!(st, 200);
    assert!(body.is_empty());
    // Non-POST -> 405 Responses JSON error.
    let (st, h, body) = call_next(&rh, proxy_req("GET", "/v1/responses", ""), 1024)
        .await
        .unwrap();
    assert_eq!(st, 405);
    assert_eq!(
        h.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("application/json")
    );
    let m: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(m["error"]["type"], "invalid_request_error");
    assert_eq!(m["error"]["message"], "only POST is supported");
    // Invalid JSON -> 400 with Go syntax error text.
    let (st, _, body) = call_next_string(&rh, proxy_req("POST", "/v1/responses", "{bad")).await;
    assert_eq!(st, 400);
    assert!(body.contains("\"message\":\"invalid JSON:"), "body={body}");
    // Empty messages -> 400 verbatim Go error.
    let (st, _, body) = call_next_string(&rh, proxy_req("POST", "/v1/responses", "{}")).await;
    assert_eq!(st, 400);
    assert!(
        body.contains("cannot convert request: empty messages"),
        "body={body}"
    );

    let ch = chat_completions_handler(state.clone(), next.clone());
    let (st, _, body) = call_next_string(
        &ch,
        proxy_req_with_remote("POST", "/v1/chat/completions", "8.8.8.8:1", "{}"),
    )
    .await;
    assert_eq!(st, 403);
    assert_eq!(body, "forbidden (local only)\n");
    let (st, _, body) = call_next_string(&ch, proxy_req("GET", "/v1/chat/completions", "")).await;
    assert_eq!(st, 405);
    assert!(body.contains("only POST is supported"));

    let ah = alpha_search_handler(state.clone(), next.clone());
    let (st, h, body) = call_next(&ah, proxy_req("GET", "/v1/alpha/search", ""), 1024)
        .await
        .unwrap();
    assert_eq!(st, 405);
    assert_eq!(
        h.get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(String::from_utf8_lossy(&body), "only POST is supported\n");
    let (st, _, body) = call_next_string(&ah, proxy_req("POST", "/v1/alpha/search", "{}")).await;
    assert_eq!(st, 400);
    assert_eq!(body, "model is required\n");
    let (st, _, body) = call_next_string(&ah, proxy_req("POST", "/v1/alpha/search", "{")).await;
    assert_eq!(st, 400);
    assert!(body.starts_with("invalid JSON: "), "body={body}");
    let (st, _, body) = call_next_string(
        &ah,
        proxy_req("POST", "/v1/alpha/search", "{\"model\":\"m\"}"),
    )
    .await;
    assert_eq!(st, 400);
    assert_eq!(body, "no supported search command in the request\n");
    let (st, _, body) = call_next_string(
        &ah,
        proxy_req(
            "POST",
            "/v1/alpha/search",
            "{\"model\":\"m\",\"commands\":{\"open\":[{\"ref_id\":\"turn0search0\"}]}}",
        ),
    )
    .await;
    assert_eq!(st, 200);
    assert!(
        body.contains("only literal http(s) URLs are resolvable"),
        "body={body}"
    );

    // Direct async entry fns and TranslateError Display.
    let r = serve_responses(
        state.clone(),
        next.clone(),
        local_proxy_req(
            "POST",
            "/v1/responses",
            "{\"model\":\"m\",\"input\":\"hi\"}",
        ),
    )
    .await
    .unwrap();
    assert_eq!(r.status.as_u16(), 200);
    let r = serve_chat_completions(
        state.clone(),
        next.clone(),
        local_proxy_req(
            "POST",
            "/v1/chat/completions",
            "{\"model\":\"m\",\"messages\":[{\"role\":\"user\",\"content\":\"hi\"}]}",
        ),
    )
    .await
    .unwrap();
    assert_eq!(r.status.as_u16(), 200);
    let r = serve_alpha_search(
        state,
        next,
        local_proxy_req("POST", "/v1/alpha/search", "{\"model\":\"m\"}"),
    )
    .await
    .unwrap();
    assert_eq!(r.status.as_u16(), 400);
    let e = TranslateError::InvalidRequest("cannot convert request: empty messages".to_string());
    assert_eq!(e.to_string(), "cannot convert request: empty messages");
}

#[tokio::test]
async fn responses_router_paths_and_404_and_remote() {
    let state = support::test_translate_state();
    let next = mock_next(MockNextReply::sse(support::test_sse_all_blocks()));
    let router = responses_router(state, next);

    for p in ["/v1/responses", "/responses"] {
        let (st, _, b) = router_call(
            router.clone(),
            axum_req("POST", p, &[], "{\"model\":\"m\",\"input\":\"hi\"}"),
        )
        .await;
        assert_eq!(st, 200, "path {p}: {}", String::from_utf8_lossy(&b));
        assert!(
            String::from_utf8_lossy(&b).contains("response.completed")
                || String::from_utf8_lossy(&b).contains("\"object\":\"response\"")
        );
    }
    for p in ["/v1/chat/completions", "/chat/completions"] {
        let (st, _, b) = router_call(
            router.clone(),
            axum_req(
                "POST",
                p,
                &[],
                "{\"model\":\"m\",\"messages\":[{\"role\":\"user\",\"content\":\"hi\"}]}",
            ),
        )
        .await;
        assert_eq!(st, 200, "path {p}: {}", String::from_utf8_lossy(&b));
        assert!(
            String::from_utf8_lossy(&b).contains("chat.completion"),
            "body={}",
            String::from_utf8_lossy(&b)
        );
    }
    for p in ["/v1/alpha/search", "/alpha/search"] {
        let body = "{\"model\":\"m\",\"commands\":{\"time\":[{\"utc_offset\":\"+00:00\"}]}}";
        let (st, _, b) = router_call(router.clone(), axum_req("POST", p, &[], body)).await;
        assert_eq!(st, 200);
        assert!(String::from_utf8_lossy(&b).contains("Current time at UTC+00:00"));
    }

    for bad_path in ["/nope", "/v1/responses/extra", "/alpha/search/extra"] {
        let (st, h, b) = router_call(router.clone(), axum_req("POST", bad_path, &[], "{}")).await;
        assert_eq!(st, 404);
        assert_eq!(
            h.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
            Some("text/plain; charset=utf-8")
        );
        assert_eq!(
            h.get("x-content-type-options")
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
        assert_eq!(String::from_utf8_lossy(&b), "404 page not found\n");
    }

    // Explicit remote ConnectInfo extension via testkit::remote_req gets 403.
    let req = remote_req("POST", "/v1/responses", "192.0.2.9:1234", "{}");
    let (st, _, b) = router_call(router, req).await;
    assert_eq!(st, 403);
    assert_eq!(String::from_utf8_lossy(&b), "forbidden (local only)\n");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconcile_binds_serves_noop_rebind_and_drop() {
    let rig = TranslateTestRig::new(MockNextReply::sse(support::test_sse_all_blocks()));
    // Reconcile on 127.0.0.1:0 binds ephemeral port.
    let b0 = rig
        .state
        .reconcile_responses_server("127.0.0.1:0", rig.next.clone())
        .unwrap()
        .unwrap();
    assert_eq!(rig.state.responses_bound_addr(), Some(b0));
    assert!(tcp_reaches(b0).await);

    // Same-target no-op (target string "127.0.0.1:0" unchanged) returns same bound addr and keeps serving.
    let b0_again = rig
        .state
        .reconcile_responses_server("127.0.0.1:0", rig.next.clone())
        .unwrap()
        .unwrap();
    assert_eq!(b0_again, b0);
    assert!(tcp_reaches(b0).await);

    // Real HTTP through bound listener to /v1/responses.
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("http://{b0}/v1/responses");
    let resp = client
        .post(&url)
        .body("{\"model\":\"m\",\"input\":\"hi\",\"stream\":true}")
        .send()
        .await
        .expect("post /v1/responses");
    assert_eq!(resp.status().as_u16(), 200);
    let text = resp.text().await.unwrap();
    assert!(text.contains("response.completed"), "http body={text}");
    assert_eq!(rig.captured.lock().len(), 1, "inner next called once");

    // Explicit-address rebind to addr2 closes addr1 and opens addr2; same-address idempotent keeps addr2.
    let addr1_str = free_addr().to_string();
    let b1 = rig
        .state
        .reconcile_responses_server(&addr1_str, rig.next.clone())
        .unwrap()
        .unwrap();
    assert_eq!(b1.to_string(), addr1_str);
    assert!(tcp_reaches(b1).await);
    let b2_str = free_addr().to_string();
    let b2 = rig
        .state
        .reconcile_responses_server(&b2_str, rig.next.clone())
        .unwrap()
        .unwrap();
    assert_eq!(b2.to_string(), b2_str);
    assert!(
        wait_until_unreachable(b1, Duration::from_secs(2)).await,
        "old listener must close after rebind"
    );
    assert!(tcp_reaches(b2).await);
    let b2_again = rig
        .state
        .reconcile_responses_server(&b2_str, rig.next.clone())
        .unwrap()
        .unwrap();
    assert_eq!(b2_again, b2);

    // Disable closes listener.
    let none_addr = rig
        .state
        .reconcile_responses_server("", rig.next.clone())
        .unwrap();
    assert!(none_addr.is_none());
    assert_eq!(rig.state.responses_bound_addr(), None);
    assert!(
        wait_until_unreachable(b2, Duration::from_secs(2)).await,
        "disabled listener must close"
    );

    // Explicit port clean shutdown frees port for rebind.
    let port_target = free_addr();
    let bound = rig
        .state
        .reconcile_responses_server(&port_target.to_string(), rig.next.clone())
        .unwrap()
        .unwrap();
    assert_eq!(bound, port_target);
    rig.state.shutdown_responses_server();
    assert_eq!(rig.state.responses_bound_addr(), None);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let rebound = loop {
        match std::net::TcpListener::bind(port_target) {
            Ok(l) => break Ok(l),
            Err(e) => {
                if tokio::time::Instant::now() >= deadline {
                    break Err(e);
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        }
    };
    let rebound = rebound.expect("port rebindable within 2s after shutdown");
    drop(rebound);
    assert!(wait_until_unreachable(port_target, Duration::from_secs(2)).await);

    // Drop of TranslateState stops listener.
    let drop_addr = free_addr().to_string();
    {
        let tmp_state = Arc::new(TranslateState::default());
        tmp_state
            .reconcile_responses_server(&drop_addr, rig.next.clone())
            .unwrap()
            .unwrap();
        assert!(tcp_reaches(drop_addr.parse().unwrap()).await);
    }
    let da: std::net::SocketAddr = drop_addr.parse().unwrap();
    assert!(
        wait_until_unreachable(da, Duration::from_secs(2)).await,
        "Drop must close listener"
    );
}

#[tokio::test]
async fn translate_test_rig_config_updates_and_recorded_inner_bodies() {
    let rig = TranslateTestRig::new(MockNextReply::json(
        r#"{"id":"msg_rig1","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#,
    ));
    assert!(rig.config_state.current().is_some());
    assert!(!rig
        .config_state
        .current_config_path()
        .as_os_str()
        .is_empty());
    assert!(rig.temp_dir.config_path.exists());

    let cfg = rig.set_config_json("{\"upstream\":\"https://example.test/v1\"}");
    assert_eq!(cfg.upstream, "https://example.test/v1");
    assert_eq!(
        rig.config_state.current().unwrap().upstream,
        "https://example.test/v1"
    );

    // Empty messages returns 400 and does not call inner next.
    let (st, _, _) = call_next(
        &rig.handler(),
        proxy_req("POST", "/v1/responses", "{\"model\":\"m\"}"),
        4096,
    )
    .await
    .unwrap();
    assert_eq!(st, 400);
    assert!(rig.captured.lock().is_empty());

    // Valid responses request reaches inner next on /v1/messages.
    let (st, _, _) = call_next(
        &rig.handler(),
        proxy_req(
            "POST",
            "/v1/responses",
            "{\"model\":\"m\",\"input\":\"hi\",\"prompt_cache_key\":\"conv-1\"}",
        ),
        4096,
    )
    .await
    .unwrap();
    assert_eq!(st, 200);
    let caps = rig.captured.lock();
    assert_eq!(caps.len(), 1);
    assert_eq!(caps[0].path(), "/v1/messages");
    assert_eq!(caps[0].method.as_str(), "POST");
    assert_eq!(
        caps[0].meta.translated,
        p429_pipeline::TranslatedKind::Responses
    );
    assert_eq!(caps[0].meta.conv_id, "conv-1");
    let inner: Value = serde_json::from_slice(&caps[0].body).unwrap();
    assert_eq!(inner["model"], "m");
    assert_eq!(inner["stream"], true);

    // Support field helpers work.
    assert_eq!(str_field(&inner, "model"), "m");
    assert_eq!(i64_field(&json!({"n": 3}), "n"), 3);
    assert!(bool_field(&inner, "stream"));
    let _ = simple_chat_sse();
}

#[tokio::test]
async fn alpha_literal_open_find_matches_go_test() {
    let html = "<!doctype html><html><head><title>Proxy Docs</title><style>.secret{color:red}</style></head><body><h1>Proxy429</h1><p>The install command is go test ./...</p><script>alert(1)</script></body></html>";
    let page = support::spawn_local_http(200, "text/html; charset=utf-8", html).await;

    let next = mock_next(MockNextReply::json_status(500, "{}"));
    let state = support::test_translate_state();
    let body = format!(
        "{{\"id\":\"s2\",\"model\":\"client-native-model\",\"commands\":{{\"open\":[{{\"ref_id\":{}}}],\"find\":[{{\"ref_id\":{},\"pattern\":\"install\"}}]}}}}",
        serde_json::to_string(&page.base_url).unwrap(),
        serde_json::to_string(&page.base_url).unwrap(),
    );
    let (st, _, out) = call_next_string(
        &alpha_search_handler(state, next),
        support::proxy_req("POST", "/v1/alpha/search", body),
    )
    .await;
    assert_eq!(st, 200, "alpha open/find status: {out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    let o = v["output"].as_str().unwrap();
    for want in ["Proxy429", "Proxy Docs", "install command is go test"] {
        assert!(o.contains(want), "output missing {want:?}: {o}");
    }
    for banned in ["alert(1)", ".secret"] {
        assert!(!o.contains(banned), "output contains banned {banned}: {o}");
    }
    assert_eq!(
        v["results"].as_array().map(|a| a.len()),
        Some(1),
        "results deduped: {v}"
    );
    assert_eq!(v["results"][0]["url"].as_str().unwrap(), page.base_url);
    assert_eq!(
        page.hit_count(),
        2,
        "open and find each fetched the page once"
    );
}

#[tokio::test]
async fn alpha_search_query_pipeline_matches_go_test() {
    let state = support::test_translate_state();
    let (next, captured) =
        support::mock_next_scripted(vec![MockNextReply::sse(support::test_sse_all_blocks())]);
    let body = r#"{
        "id": "search_1",
        "model": "client-native-model",
        "input": [{"type":"message","role":"user","content":[{"type":"input_text","text":"最近的 Go 发布说明"}]}],
        "commands": {"search_query": [{"q":"Go 1.25 release notes","recency":30,"domains":["go.dev"]}]}
    }"#;
    let (st, _, out) = call_next_string(
        &alpha_search_handler(state, next),
        support::proxy_req("POST", "/v1/alpha/search", body),
    )
    .await;
    assert_eq!(st, 200, "alpha search_query status: {out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert!(
        v["output"].as_str().unwrap().contains("答案在这"),
        "output: {}",
        v["output"]
    );
    assert_eq!(v["results"].as_array().map(|a| a.len()), Some(1));
    assert_eq!(v["results"][0]["type"], "text_result");
    assert_eq!(v["results"][0]["url"], "https://example.com/a");
    assert_eq!(v["results"][0]["ref_id"], "https://example.com/a");

    let caps = captured.lock();
    assert_eq!(caps.len(), 1);
    let upstream: Value = p429_jsonutil::parse_go_value(&caps[0].body).unwrap();
    assert_eq!(upstream["model"], "client-native-model");
    assert_eq!(upstream["tools"].as_array().map(|a| a.len()), Some(1));
    assert_eq!(upstream["tools"][0]["type"], "web_search_20250305");
    assert!(upstream["system"]
        .as_str()
        .unwrap_or("")
        .contains("web-search backend"));
    let up_s = String::from_utf8(to_go_vec_test(&upstream)).unwrap();
    for want in [
        "Go 1.25 release notes",
        "within the last 30 days",
        "go.dev",
        "最近的 Go 发布说明",
    ] {
        assert!(
            up_s.contains(want),
            "upstream JSON missing {want:?}: {up_s}"
        );
    }
}

fn to_go_vec_test(v: &Value) -> Vec<u8> {
    p429_jsonutil::to_go_json_vec(v)
}

#[test]
fn writer_down_tap_matches_go_dualside_test() {
    // Streaming client
    let mut tw = p429_translate::TranslatingWriter::new(true, "gpt-5-codex", None);
    let tap = Arc::new(RecordingFlightTap::new());
    tw.set_down_tap(tap.clone());
    tw.headers_mut().insert(
        CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    tw.set_status(200);
    tw.write(support::test_sse_all_blocks().as_bytes());
    tw.finish();
    assert_eq!(
        tap.down_bytes(),
        tw.sink().body,
        "tap bytes equal recorder bytes (stream)"
    );
    assert!(tap.down_string().contains("response.completed"));

    // Non-streaming client
    let mut tw2 = p429_translate::TranslatingWriter::new(false, "gpt-5-codex", None);
    let tap2 = Arc::new(RecordingFlightTap::new());
    tw2.set_down_tap(tap2.clone());
    tw2.headers_mut().insert(
        CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    tw2.set_status(200);
    tw2.write(support::test_sse_all_blocks().as_bytes());
    tw2.finish();
    assert_eq!(
        tap2.down_bytes(),
        tw2.sink().body,
        "tap bytes equal recorder bytes (non-stream)"
    );
    assert!(tap2.down_string().contains("\"object\":\"response\""));
    assert_eq!(
        tap2.refresh_count(),
        0,
        "writer does not self-refresh; bridge/handler calls refresh_archived_down"
    );
}

#[test]
fn watermark_cutoff_map_matches_go_waterlevel_test() {
    use p429_pipeline::SearchReplayCtx;
    use p429_translate::encode_search_envelope_with_ts;
    use p429_translate::test_internals::convert_input_to_messages_with_cutoff_map;

    let cutoffs = p429_translate::SearchCutoffMap::new();
    let (use_b, res_b) = support::test_search_block_pair();
    let tri = p429_translate::SearchTriple::new("https://u1/", "m1", "key1");
    let reg = build_tool_registry(&[]);

    let count_search_blocks = |msgs: &[p429_translate::Map]| -> usize {
        let mut n = 0;
        for m in msgs {
            if let Some(arr) = m.get("content").and_then(|v| v.as_array()) {
                for c in arr {
                    let tp = c.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    if tp == "server_tool_use" || tp == "web_search_tool_result" {
                        n += 1;
                    }
                }
            }
        }
        n
    };
    let items_with = |enc: &str| -> Vec<Value> {
        vec![
            json!({"type": "message", "role": "user", "content": "搜下X"}),
            json!({"type": "reasoning", "encrypted_content": enc}),
            json!({"type": "message", "role": "user", "content": "追问"}),
        ]
    };

    let now = (p429_translate::test_internals::unix_secs_now() / 1) as u64;
    let _ = now;
    let now_s = p429_translate::test_internals::unix_secs_now();
    // Old envelope without watermark restores.
    let mut replay = SearchReplayCtx {
        conv_id: "c-age".into(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let enc_old =
        encode_search_envelope_with_ts(Some(&tri), Some(&use_b), Some(&res_b), now_s - 2 * 3600);
    let msgs = convert_input_to_messages_with_cutoff_map(
        &items_with(&enc_old),
        Some(&reg),
        Some(&tri),
        Some(&mut replay),
        Some(&cutoffs),
    )
    .unwrap();
    assert_eq!(count_search_blocks(&msgs), 2);
    assert_eq!(replay.restored.len(), 1);

    // ts-less envelope (ts=0 omits ts field) without watermark restores.
    let mut replay = SearchReplayCtx {
        conv_id: "c-age".into(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let enc_nots = encode_search_envelope_with_ts(Some(&tri), Some(&use_b), Some(&res_b), 0);
    let msgs = convert_input_to_messages_with_cutoff_map(
        &items_with(&enc_nots),
        Some(&reg),
        Some(&tri),
        Some(&mut replay),
        Some(&cutoffs),
    )
    .unwrap();
    assert_eq!(count_search_blocks(&msgs), 2);
    assert_eq!(replay.restored.len(), 0);

    // Set watermark 10 min ago.
    let cut_s = now_s - 600;
    cutoffs.learn("c-water", UNIX_EPOCH + Duration::from_secs(cut_s as u64));

    // 20 min ago -> stripped.
    let mut replay = SearchReplayCtx {
        conv_id: "c-water".into(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let enc_20m =
        encode_search_envelope_with_ts(Some(&tri), Some(&use_b), Some(&res_b), now_s - 1200);
    let msgs = convert_input_to_messages_with_cutoff_map(
        &items_with(&enc_20m),
        Some(&reg),
        Some(&tri),
        Some(&mut replay),
        Some(&cutoffs),
    )
    .unwrap();
    assert_eq!(count_search_blocks(&msgs), 0);
    assert_eq!(replay.proactive_cutoff, 2);

    // Exactly equal -> stripped.
    let mut replay = SearchReplayCtx {
        conv_id: "c-water".into(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let enc_eq = encode_search_envelope_with_ts(Some(&tri), Some(&use_b), Some(&res_b), cut_s);
    let msgs = convert_input_to_messages_with_cutoff_map(
        &items_with(&enc_eq),
        Some(&reg),
        Some(&tri),
        Some(&mut replay),
        Some(&cutoffs),
    )
    .unwrap();
    assert_eq!(count_search_blocks(&msgs), 0);
    assert_eq!(replay.proactive_cutoff, 2);

    // ts-less with watermark -> stripped.
    let mut replay = SearchReplayCtx {
        conv_id: "c-water".into(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let msgs = convert_input_to_messages_with_cutoff_map(
        &items_with(&enc_nots),
        Some(&reg),
        Some(&tri),
        Some(&mut replay),
        Some(&cutoffs),
    )
    .unwrap();
    assert_eq!(count_search_blocks(&msgs), 0);
    assert_eq!(replay.proactive_cutoff, 2);

    // 5 min ago -> restores.
    let mut replay = SearchReplayCtx {
        conv_id: "c-water".into(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let enc_5m =
        encode_search_envelope_with_ts(Some(&tri), Some(&use_b), Some(&res_b), now_s - 300);
    let msgs = convert_input_to_messages_with_cutoff_map(
        &items_with(&enc_5m),
        Some(&reg),
        Some(&tri),
        Some(&mut replay),
        Some(&cutoffs),
    )
    .unwrap();
    assert_eq!(count_search_blocks(&msgs), 2);
    assert_eq!(replay.restored.len(), 1);
}

// ===== BEGIN GENERATED DOC EXAMPLE TESTS (from tests/API_SURFACE.md runnable blocks) =====

#[tokio::test]
#[allow(unused_variables, unused_mut)]
async fn doc_example_recipe1_writers() {
    use p429_translate::{ByteSink, ChatTranslatingWriter, TranslatingWriter};
    use support::WriterTestAccess; // enables tw.rec_body_string(), tw.rec_header(k), tw.write_chunks(...)

    // Go:
    // tw := newTranslatingWriter(rec, clientStream, model, reg)
    // tw.stripThinking = stripThink; tw.conv.stripThinking = stripThink
    // tw.Header().Set("Content-Type", "text/event-stream"); tw.WriteHeader(200)
    // tw.Write(...); tw.finish()
    let mut tw = TranslatingWriter::new(true, "gpt-5-codex", None); // None = Go nil reg (DSML recovery ON)
    tw.set_strip_thinking(true);
    tw.set_conv_strip_thinking(true);
    tw.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    tw.set_status(200);
    tw.write_chunks(support::test_sse_all_blocks().as_bytes(), 37);
    tw.finish();
    assert_eq!(tw.sink().status, 200);
    assert_eq!(
        tw.sink().header("Content-Type").as_deref(),
        Some("text/event-stream")
    ); // ByteSink in scope
    let body: String = tw.sink().body_str();
    let (names, datas) = support::resp_stream_events(&body);
    support::assert_seq_numbers_named(&names, &datas);

    // Chat writer: Go sets ONLY tw.conv.stripThinking in chat_test.go and golden generator.
    let mut ctw = ChatTranslatingWriter::new(true, true, "grok-4.6"); // (client_stream, include_usage, model)
    ctw.set_conv_strip_thinking(false);
    ctw.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    ctw.set_status(200);
    ctw.write(support::chat_test_sse().as_bytes());
    ctw.finish();
    let (chunks, done) = support::parse_chat_chunks(&ctw.rec_body_string());
    assert!(done); // data: [DONE] present
}

#[tokio::test]
#[allow(unused_variables, unused_mut)]
async fn doc_example_recipe2_conv_cb() {
    use p429_translate::test_internals as ti;
    use parking_lot::Mutex;
    use std::sync::Arc;

    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let cb = ti::vec_emit_cb(events.clone());
    // Go: conv := newAnthToRespStream(func(ev string) { events = append(events, ev) }, "k3-256k", nil)
    let mut conv = ti::new_anth_to_resp_stream(Some(cb), "k3-256k", None);
    conv.triple = Some(p429_translate::SearchTriple::new(
        "https://u/",
        "k3-256k",
        "key1",
    ));
    conv.strip_thinking = false; // pub field on AnthToRespStream
    ti::feed_sse_to_conv(&mut conv, &support::test_sse_streamed_query_search());
    assert!(conv.completed); // pub field
    let final_obj = conv.build_final_response(); // Map (serde_json::Map<String, Value>)
    let output = final_obj
        .get("output")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let ev_strings = events.lock().clone();
    // Single event feeding (Go conv.handleEvent("content_block_start", map)):
    let data = serde_json::json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}});
    conv.handle_event("content_block_start", data.as_object().unwrap());

    // Go `&anthToRespStream{searchUsed: used, searchSources: sources}` literal:
    let s = ti::anth_to_resp_stream_with_fields(true, 0);
    assert!(s.empty_search());
}

#[tokio::test]
#[allow(unused_variables, unused_mut)]
async fn doc_example_recipe3_down_tap_ctrl() {
    use p429_pipeline::{ResponseControl, WriterKind};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use support::RecordingFlightTap;

    let mut tw = p429_translate::TranslatingWriter::new(true, "gpt-5-codex", None);
    let tap = Arc::new(RecordingFlightTap::new());
    tw.set_down_tap(tap.clone()); // Arc<RecordingFlightTap> coerces to Arc<dyn FlightTap>
    tw.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    tw.set_status(200);
    tw.write(support::test_sse_all_blocks().as_bytes());
    tw.finish();
    assert_eq!(tap.down_bytes(), tw.sink().body); // byte-for-byte equal to client-received bytes
                                                  // Bridge path also refreshes once after finish; direct writer-only calls leave refresh_count == 0.

    // ResponseControl wiring (what proxy main handler does via ctrl setters instead of Go w.(interface{...})):
    let ctrl = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
    ctrl.set_down_tap(tap.clone());
    ctrl.set_search_triple("https://u/", "api-key", "k3-256k"); // (url, api, model) order
    ctrl.set_reasoning_effort("high");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits2 = hits.clone();
    ctrl.arm_search_guard("no results text", move |_discarded| {
        hits2.fetch_add(1, Ordering::SeqCst);
    });
    tw.set_ctrl(ctrl);
    tw.sync_from_ctrl();
    assert!(tw.conv.triple.is_some()); // applied triple hook
}

#[tokio::test]
#[allow(unused_variables, unused_mut)]
async fn doc_example_recipe4_watermark() {
    use p429_pipeline::SearchReplayCtx;
    use p429_translate::test_internals as ti;
    use std::time::{Duration, UNIX_EPOCH};

    let cutoffs = ti::SearchCutoffMap::new();
    let (use_b, res_b) = support::test_search_block_pair();
    let tri = p429_translate::SearchTriple::new("https://u1/", "m1", "key1");
    let reg = p429_translate::build_tool_registry(&[]); // Go buildToolRegistry(nil)

    let now_s = ti::unix_secs_now();
    let cut_s = now_s - 600;
    cutoffs.learn("c-water", UNIX_EPOCH + Duration::from_secs(cut_s as u64)); // Go LearnSearchCutoff

    let items = vec![
        serde_json::json!({"type": "message", "role": "user", "content": "搜下X"}),
        serde_json::json!({"type": "reasoning", "encrypted_content": ti::encode_search_envelope_with_ts(Some(&tri), Some(&use_b), Some(&res_b), now_s - 1200)}),
    ];
    let mut replay = SearchReplayCtx {
        conv_id: "c-water".to_string(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let msgs = ti::convert_input_to_messages_with_cutoff_map(
        &items,
        Some(&reg),
        Some(&tri),
        Some(&mut replay),
        Some(&cutoffs),
    )
    .unwrap(); // msgs: Vec<Map>, replay.proactive_cutoff == 2, replay.restored.len() == 0
    assert_eq!(replay.proactive_cutoff, 2);

    // Ordinary convertInputToMessages with non-nil reg and tri:
    let msgs2 =
        p429_translate::convert_input_to_messages(&items, &reg, Some(&tri), Some(&mut replay))
            .unwrap();
    // With Go nil reg:
    let msgs3 = p429_translate::convert_input_to_messages_opt(&items, None, None, None).unwrap();
}

#[test]
#[allow(unused_variables, unused_mut)]
fn doc_example_envelope_codec() {
    use p429_translate::test_internals as ti;
    use p429_translate::{
        decode_search_envelope, encode_search_envelope, encode_search_envelope_at, SearchTriple,
    };

    let tri = SearchTriple::new("https://api.kimi.com/coding/v1", "kimi-k2", "sk-test-key");
    let (use_b, res_b) = support::test_search_block_pair();
    let enc = encode_search_envelope_at(&tri, &use_b, &res_b, 1_700_000_000);
    assert!(!enc.contains("p429") && !enc.contains(':'));
    let (t2, blocks, ts) = decode_search_envelope(&enc, tri.mask()).expect("valid envelope");
    assert_eq!(t2.key_h, tri.key_h);
    assert_eq!(blocks.len(), 2);
    assert_eq!(ti::system_time_unix_secs(ts), 1_700_000_000);

    // ts <= 0 omitted from payload (ts-less envelope -> IsZero()):
    let no_ts_env = ti::encode_search_envelope_with_ts(Some(&tri), Some(&use_b), Some(&res_b), 0);
    let (_, _, ts2) = decode_search_envelope(&no_ts_env, tri.mask()).unwrap();
    assert!(ti::is_go_zero_time(ts2));
    let (_, _, ts2_opt) = ti::decode_search_envelope_opt_ts(&no_ts_env, tri.mask()).unwrap();
    assert_eq!(ts2_opt, None);

    // Malformed envelopes fail cleanly (ok == false -> None):
    assert!(decode_search_envelope("p429-ant-search-v2:!!!badb64", tri.mask()).is_none());
    assert!(encode_search_envelope(None, Some(&use_b), Some(&res_b)).is_empty());
}

#[test]
#[allow(unused_variables, unused_mut)]
fn doc_example_config_json() {
    // JSON config with search_fallback and convertOff2Low (note exact JSON keys above):
    let json_cfg = r#"{
  "upstream": "https://default.example/v1",
  "allowNoThinkBlock4Anthropic": true,
  "routes": [{"pattern": "claude-*", "url": "https://route.example", "model": "kimi-k2", "thinking": "adaptive", "convertOff2Low": "translate"}],
  "search_fallback": {"url": "https://search.example", "model": "glm-4.7", "thinking": "budget"}
}"#;
    let cfg = support::parse_test_config(json_cfg.as_bytes());
    let rig = support::TranslateTestRig::with_config_json(
        json_cfg,
        support::MockNextReply::sse(support::test_sse_all_blocks()),
    );
    assert!(rig.config_state.current().is_some());
    assert!(cfg.search_fallback.is_some());
    // Or mutate Rust fields directly and store on fresh ConfigState:
    let mut c = cfg.clone();
    c.allow_no_think_block4_anthropic = Some(false); // Option<bool>
    rig.set_config(c);
}

#[allow(dead_code, unused_imports)]
mod doc_example_full_0 {
    use crate::support;
    use serde_json::Value;

    #[tokio::test]
    async fn doc_ex_test_serve_chat_completions_translates_body() {
        let rig =
            support::TranslateTestRig::new(support::MockNextReply::sse(support::chat_test_sse()));
        let body = r#"{"model":"grok-4.6","stream":true,"stream_options":{"include_usage":true},"messages":[{"role":"user","content":"hi"}]}"#;
        let (st, _headers, out) = support::call_next_string(
            &rig.chat_handler(),
            support::proxy_req("POST", "/v1/chat/completions", body),
        )
        .await;
        assert_eq!(st, 200);
        let caps = rig.captured.lock();
        assert_eq!(caps.len(), 1);
        assert_eq!(caps[0].path(), "/v1/messages");
        let inner: Value = p429_jsonutil::parse_go_value(&caps[0].body).unwrap();
        assert_eq!(inner["stream"], true);
        drop(caps);
        assert!(
            out.contains("\"chat.completion.chunk\"") && out.contains("data: [DONE]"),
            "{out}"
        );
    }
}

#[allow(dead_code, unused_imports)]
mod doc_example_full_1 {
    use crate::support;
    use std::time::Duration;
    use support::{call_next_body, mock_next, mock_next_fn, proxy_req, MockNextReply};

    #[tokio::test]
    async fn demo_mocks() {
        let next = mock_next(MockNextReply::sse(support::test_sse_all_blocks()));
        let (st, _h, _b) = call_next_body(&next, proxy_req("POST", "/v1/messages", "{}")).await;
        assert_eq!(st, 200);

        let chunked = mock_next(MockNextReply::sse_chunks(
            vec![
                "event: a\ndata: 1\n\n".into(),
                "event: b\ndata: 2\n\n".into(),
            ],
            Duration::from_millis(5),
        ));
        let (_, _, body) = call_next_body(&chunked, proxy_req("POST", "/v1/messages", "{}")).await;
        assert_eq!(
            String::from_utf8_lossy(&body),
            "event: a\ndata: 1\n\nevent: b\ndata: 2\n\n"
        );

        let err_next = mock_next(MockNextReply::error("upstream connect failed"));
        let r = err_next(proxy_req("POST", "/x", "")).await;
        assert!(r.is_err()); // NextHandler itself returns Err(ProxyError::Message)
    }
}

#[allow(dead_code, unused_imports)]
mod doc_example_full_2 {
    use crate::support;

    #[tokio::test]
    async fn demo_local_page_server() {
        let page = support::spawn_local_http(
            200,
            "text/html; charset=utf-8",
            "<html><title>T</title><body>hello</body></html>",
        )
        .await;
        assert!(page.base_url.starts_with("http://127.0.0.1:"));
        assert_eq!(page.url("/a?x=1"), format!("{}/a?x=1", page.base_url));
        // Pass `page.base_url` inside ref_id JSON strings; page auto-stops on Drop.
    }
}

// ===== END GENERATED DOC EXAMPLE TESTS =====
