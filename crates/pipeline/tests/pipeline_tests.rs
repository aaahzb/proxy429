use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode};
use p429_pipeline::*;
use tokio::time::{sleep, timeout};

#[test]
fn translated_kind_and_n2l_values_match_go() {
    assert_eq!(TranslatedKind::Native.as_str(), "");
    assert_eq!(TranslatedKind::Responses.as_str(), "responses");
    assert_eq!(TranslatedKind::ResponsesRaw.as_str(), "responses-raw");
    assert_eq!(TranslatedKind::Chat.as_str(), "chat");
    assert_eq!(N2LMode::from_i32(0), N2LMode::None);
    assert_eq!(N2LMode::from_i32(1), N2LMode::Stealth);
    assert_eq!(N2LMode::from_i32(2), N2LMode::TryOn);
    assert_eq!(N2LMode::from_i32(99), N2LMode::None);
}

#[test]
fn search_triple_key_hash_and_mask_are_exact() {
    use sha2::Digest;
    // Verified against Go NewSearchTriple / hashSearchKey / searchEnvMask.
    let t = SearchTriple::new("https://api.example.com", "model-x", "sk-secret");
    let expected_hex = hex::encode(sha2::Sha256::digest(b"sk-secret"));
    assert_eq!(t.key_h, expected_hex[..16]);
    assert_eq!(t.mask().len(), 32);
    let mut h = sha2::Sha256::new();
    h.update(b"p429-search-mask\0sk-secret");
    assert_eq!(t.mask(), h.finalize().as_slice());

    let same_key_diff_model = SearchTriple::new("https://api.example.com", "model-y", "sk-secret");
    let diff_key = SearchTriple::new("https://api.example.com", "model-x", "sk-other");
    assert!(t.same_origin(&same_key_diff_model));
    assert!(!t.same_origin(&diff_key));

    let ser = serde_json::to_string(&t).unwrap();
    assert_eq!(
        ser,
        format!(
            "{{\"u\":\"https://api.example.com\",\"m\":\"model-x\",\"k\":\"{}\"}}",
            t.key_h
        )
    );
    let de: SearchTriple = serde_json::from_str(&ser).unwrap();
    assert_eq!(de.url, t.url);
    assert_eq!(de.model, t.model);
    assert_eq!(de.key_h, t.key_h);
}

#[test]
fn response_control_capability_gating_matches_go_type_assertions() {
    let native = ResponseControl::new(WriterKind::Native);
    native.set_search_triple("https://u", "k", "m");
    native.set_reasoning_effort("high");
    native.clear_reasoning_effort();
    assert!(native.peek_triple().is_none());
    assert_eq!(native.peek_reasoning_effort(), None);

    let chat = ResponseControl::new(WriterKind::ChatTranslate);
    assert!(chat.supports_down_tap());
    assert!(!chat.supports_resp_hooks());
    chat.set_search_triple("https://u", "k", "m");
    chat.set_reasoning_effort("high");
    assert!(chat.peek_triple().is_none());
    assert_eq!(chat.peek_reasoning_effort(), None);

    struct Tap(AtomicUsize);
    impl FlightTap for Tap {
        fn append_content_down(&self, d: &[u8]) {
            self.0.fetch_add(d.len(), Ordering::SeqCst);
        }
        fn refresh_archived_down(&self) {}
    }
    let tap = Arc::new(Tap(AtomicUsize::new(0)));
    chat.set_down_tap(tap.clone());
    chat.down_tap().unwrap().append_content_down(b"abcd");
    assert_eq!(tap.0.load(Ordering::SeqCst), 4);

    let resp = ResponseControl::new(WriterKind::ResponsesTranslate);
    resp.set_search_triple("https://u", "k", "m");
    assert_eq!(
        resp.peek_triple(),
        Some(("https://u".into(), "k".into(), "m".into()))
    );
    resp.set_reasoning_effort("");
    assert_eq!(resp.peek_reasoning_effort(), None);
    resp.set_reasoning_effort("high");
    assert_eq!(resp.peek_reasoning_effort(), Some(Some("high".to_string())));
    resp.clear_reasoning_effort();
    assert_eq!(resp.peek_reasoning_effort(), Some(None));

    let hits = Arc::new(AtomicUsize::new(0));
    let hits2 = hits.clone();
    resp.arm_search_guard("no results", move |discarded| {
        assert_eq!(discarded, 12);
        hits2.fetch_add(1, Ordering::SeqCst);
    });
    let g = resp.peek_guard().unwrap();
    assert_eq!(g.fixed_text, "no results");
    (g.on_hit)(12);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[test]
fn buffer_sink_matches_go_recorder_first_write_wins_and_auto_200() {
    let mut s = BufferSink::new();
    assert_eq!(s.status, 200);
    assert!(!s.wrote_head);
    s.set_header("Content-Type", "text/plain");
    s.write(b"abc");
    s.write_head(500); // ignored after implicit 200 like Go
    s.flush();
    assert!(s.wrote_head);
    assert_eq!(s.status, 200);
    assert_eq!(s.head_writes, vec![200, 500]);
    assert_eq!(s.body_str(), "abc");
    assert_eq!(s.flushes, 1);
    assert_eq!(s.header("content-type").as_deref(), Some("text/plain"));
    s.del_header("Content-Type");
    assert!(s.header("Content-Type").is_none());

    let mut s2 = BufferSink::new();
    s2.write_head(429);
    s2.write_head(200);
    assert_eq!(s2.status, 429);
}

#[tokio::test]
async fn proxy_request_helpers_and_internal_child() {
    let mut r = ProxyRequest::new(
        Method::POST,
        "/v1/responses?a=1&b=2&a=3",
        Bytes::from_static(b"{}"),
    );
    r.headers
        .insert("Authorization", "Bearer tok".parse().unwrap());
    assert_eq!(r.path(), "/v1/responses");
    assert_eq!(r.raw_query(), Some("a=1&b=2&a=3"));
    assert_eq!(r.header("authorization"), "Bearer tok");
    assert_eq!(r.header("missing"), "");
    assert_eq!(query_first(r.raw_query(), "a"), "1");
    assert_eq!(query_first(r.raw_query(), "b"), "2");
    assert_eq!(query_first(r.raw_query(), "z"), "");
    assert_eq!(query_first(Some("x=hello+world%21"), "x"), "hello world!");

    let mut hdrs = HeaderMap::new();
    hdrs.insert("content-type", "application/json".parse().unwrap());
    let child = r.internal_child(
        "/v1/messages",
        Bytes::from_static(b"{\"model\":\"m\"}"),
        hdrs,
        RequestMeta::default(),
    );
    assert_eq!(child.method, Method::POST);
    assert_eq!(child.path(), "/v1/messages");
    assert_eq!(child.raw_query(), None);
    assert_eq!(child.remote_addr, r.remote_addr);

    let mut ax_req = axum::extract::Request::builder()
        .method("POST")
        .uri("/test?x=1");
    ax_req = ax_req.header("content-type", "application/json");
    let ax_req = ax_req.body(axum::body::Body::from("{\"hi\":1}")).unwrap();
    let mut ax_req = ax_req;
    ax_req.extensions_mut().insert(axum::extract::ConnectInfo(
        "127.0.0.1:5555".parse::<std::net::SocketAddr>().unwrap(),
    ));
    let pr = ProxyRequest::from_axum(ax_req, String::new(), RequestMeta::default(), 1024)
        .await
        .unwrap();
    assert_eq!(pr.remote_addr, "127.0.0.1:5555");
    assert_eq!(pr.path(), "/test");
    assert_eq!(pr.body.as_ref(), b"{\"hi\":1}");
}

#[tokio::test]
async fn proxy_response_stream_and_collect_cap() {
    let r = ProxyResponse::from_bytes(201, "application/json", b"{\"ok\":true}".to_vec());
    let ax = r.into_axum();
    assert_eq!(ax.status(), StatusCode::CREATED);
    assert_eq!(
        ax.headers().get("content-type").unwrap(),
        "application/json"
    );
    let back = ProxyResponse::from_axum(ax);
    let (st, _h, b) = back.collect(1024).await.unwrap();
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(b, b"{\"ok\":true}");

    let big = ProxyResponse::from_bytes(200, "application/json", vec![b'x'; 100]);
    assert!(big.collect(50).await.is_err());
}

#[tokio::test]
async fn bridge_delivers_head_and_chunks_in_order_and_handles_disconnect() {
    let (tx, bh) = bridge(4);
    let pump = tokio::spawn(async move {
        let mut h = HeaderMap::new();
        h.insert("content-type", "text/event-stream".parse().unwrap());
        tx.send(DownMsg::Head(200, h)).await.unwrap();
        tx.send(DownMsg::Chunk(Bytes::from_static(b"hello ")))
            .await
            .unwrap();
        sleep(Duration::from_millis(20)).await;
        tx.send(DownMsg::Chunk(Bytes::from_static(b"world")))
            .await
            .unwrap();
        // tx dropped here closes stream
    });
    let resp = timeout(Duration::from_secs(2), bh.into_proxy_response())
        .await
        .unwrap();
    assert_eq!(resp.status, StatusCode::OK);
    let (st, _h, body) = resp.collect(1024).await.unwrap();
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body, b"hello world");
    pump.await.unwrap();

    let (tx, bh) = bridge(4);
    drop(tx);
    let resp = bh.into_proxy_response().await;
    assert_eq!(resp.status, StatusCode::BAD_GATEWAY);
    assert_eq!(
        resp.headers
            .get("content-type")
            .map(|v| v.to_str().unwrap()),
        Some("application/json"),
        "bridge closed before head must return JSON 502, never text/plain"
    );
}

#[test]
fn http_error_shapes_match_go() {
    let r = http_plain_error(403, "forbidden (local only)");
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(
        r.headers.get("content-type").unwrap(),
        "text/plain; charset=utf-8"
    );
    assert_eq!(r.headers.get("x-content-type-options").unwrap(), "nosniff");

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (_s, _h, b) = rt.block_on(r.collect(1024)).unwrap();
    assert_eq!(b, b"forbidden (local only)\n");

    let r2 = write_responses_error(400, "invalid_request_error", "bad <tag> & \"quote\"");
    let (_s, h, b2) = rt.block_on(r2.collect(4096)).unwrap();
    assert_eq!(h.get("content-type").unwrap(), "application/json");
    assert_eq!(
        String::from_utf8(b2).unwrap(),
        "{\"error\":{\"code\":null,\"message\":\"bad \\u003ctag\\u003e \\u0026 \\\"quote\\\"\",\"param\":null,\"type\":\"invalid_request_error\"}}\n"
    );
}
