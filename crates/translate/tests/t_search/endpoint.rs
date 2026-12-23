//! Ports of `.baseline/go-src/internal/translate/search_endpoint_test.go` (6 tests).
//!
//! Go's `alphaSearchTestConfig(t)` (`config.Store(&config.Config{})`) is replaced per
//! `API_SURFACE.md` with a fresh `support::test_translate_state()` (fresh `ConfigState`
//! holding `Config::default()`), never global config mutation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use http::header::CONTENT_TYPE;
use p429_jsonutil::obj_str;
use p429_pipeline::{NextHandler, ProxyRequest};
use p429_translate::alpha_search_handler;
use serde_json::Value;

use crate::support;

struct LocalNextServer {
    base_url: String,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for LocalNextServer {
    fn drop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// `httptest.NewServer(AlphaSearchHandler(next))` equivalent on `127.0.0.1:0`.
async fn spawn_alpha_http_server(
    state: Arc<p429_translate::TranslateState>,
    next: NextHandler,
) -> LocalNextServer {
    let ah = alpha_search_handler(state, next);
    let app =
        axum::Router::new().fallback(axum::routing::any(move |req: axum::extract::Request| {
            let ah = ah.clone();
            async move {
                let remote = p429_pipeline::peer_addr_from_extensions(req.extensions());
                match ProxyRequest::from_axum(
                    req,
                    remote,
                    p429_pipeline::RequestMeta::default(),
                    64 << 20,
                )
                .await
                {
                    Ok(pr) => match ah(pr).await {
                        Ok(resp) => resp.into_axum(),
                        Err(e) => p429_pipeline::http_plain_error(502, &e.to_string()).into_axum(),
                    },
                    Err(_) => p429_pipeline::http_plain_error(400, "read body failed").into_axum(),
                }
            }
        }));
    let std_ln = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral alpha server");
    std_ln.set_nonblocking(true).expect("nonblocking");
    let ln = tokio::net::TcpListener::from_std(std_ln).expect("tokio listener");
    let addr = ln.local_addr().expect("local addr");
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        let _ = axum::serve(
            ln,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let _ = rx.await;
        })
        .await;
    });
    LocalNextServer {
        base_url: format!("http://{addr}"),
        stop: Some(tx),
        task: Some(task),
    }
}

// Go TestAlphaSearchExecutesQueriesThroughPipeline (search_endpoint_test.go:26-99)
#[tokio::test]
async fn test_alpha_search_executes_queries_through_pipeline() {
    let state = support::test_translate_state();
    let captured: support::CapturedRequests = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let next = support::mock_next_recording(
        support::MockNextReply::sse(support::test_sse_all_blocks()),
        captured.clone(),
    );
    let srv = spawn_alpha_http_server(state, next).await;

    let request_body = r#"{
        "id": "search_1",
        "model": "client-native-model",
        "input": [{"type":"message","role":"user","content":[{"type":"input_text","text":"最近的 Go 发布说明"}]}],
        "commands": {"search_query": [{"q":"Go 1.25 release notes","recency":30,"domains":["go.dev"]}]}
    }"#;
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("reqwest client");
    let url = format!("{}/v1/alpha/search", srv.base_url);
    let resp = tokio::time::timeout(
        Duration::from_secs(60),
        client
            .post(&url)
            .header("Content-Type", "application/json")
            .body(request_body)
            .send(),
    )
    .await
    .expect("POST alpha/search timed out")
    .expect("POST alpha/search failed");

    assert_eq!(resp.status().as_u16(), 200, "status must be 200");
    assert_eq!(
        resp.headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/json"),
        "outer Content-Type is application/json without charset"
    );
    let raw = tokio::time::timeout(Duration::from_secs(30), resp.bytes())
        .await
        .expect("read body timed out")
        .expect("read body failed");
    assert!(
        raw.ends_with(b"\n"),
        "Go json.NewEncoder.Encode writes trailing newline"
    );
    let got: Value = serde_json::from_slice(&raw).expect("decode SearchResponse");
    let out_text = got.get("output").and_then(|v| v.as_str()).unwrap_or("");
    assert!(
        out_text.contains("答案在这"),
        "output should carry the model's search summary, got {out_text:?}"
    );
    let results = got
        .get("results")
        .and_then(|v| v.as_array())
        .expect("results array");
    assert_eq!(results.len(), 1, "results want one source URL: {results:?}");
    let r0 = &results[0];
    assert_eq!(
        r0.get("type").and_then(|v| v.as_str()),
        Some("text_result"),
        "result type"
    );
    assert_eq!(
        r0.get("url").and_then(|v| v.as_str()),
        Some("https://example.com/a"),
        "result url"
    );
    assert_eq!(
        r0.get("ref_id").and_then(|v| v.as_str()),
        Some("https://example.com/a"),
        "result ref_id"
    );

    let caps = captured.lock();
    assert_eq!(caps.len(), 1, "one inner pipeline turn expected");
    let upstream =
        p429_jsonutil::parse_go_value(&caps[0].body).expect("upstream body is valid JSON");
    assert_eq!(
        obj_str(upstream.as_object(), "model"),
        "client-native-model",
        "upstream model must keep client-native name: {upstream}"
    );
    let tools = upstream
        .get("tools")
        .and_then(|v| v.as_array())
        .expect("upstream tools array");
    assert_eq!(
        tools.len(),
        1,
        "upstream tools want one hosted web_search tool: {tools:?}"
    );
    assert_eq!(
        obj_str(tools[0].as_object(), "type"),
        "web_search_20250305",
        "upstream hosted web_search tool type"
    );
    let sys = obj_str(upstream.as_object(), "system");
    assert!(
        sys.contains("web-search backend"),
        "upstream system prompt missing search instructions: {sys:?}"
    );
    let upstream_json = String::from_utf8(p429_jsonutil::to_go_json_vec(&upstream)).unwrap();
    for want in [
        "Go 1.25 release notes",
        "within the last 30 days",
        "go.dev",
        "最近的 Go 发布说明",
    ] {
        assert!(
            upstream_json.contains(want),
            "upstream request missing {want:?}: {upstream_json}"
        );
    }
    drop(caps);
    srv.stop_and_join().await;
}

impl LocalNextServer {
    async fn stop_and_join(mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(mut task) = self.task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), &mut task).await;
            if !task.is_finished() {
                task.abort();
            }
        }
    }
}

// Go TestAlphaSearchOpenAndFindLiteralURLs (search_endpoint_test.go:100-149)
#[tokio::test]
async fn test_alpha_search_open_and_find_literal_urls() {
    let html = r#"<!doctype html><html><head><title>Proxy Docs</title><style>.secret{color:red}</style></head><body><h1>Proxy429</h1><p>The install command is go test ./...</p><script>alert(1)</script></body></html>"#;
    let page = support::spawn_local_http(200, "text/html; charset=utf-8", html).await;

    let next_called = Arc::new(AtomicBool::new(false));
    let flag = next_called.clone();
    let next = support::mock_next_async(move |_req: ProxyRequest| {
        let flag = flag.clone();
        async move {
            flag.store(true, Ordering::SeqCst);
            Ok(p429_pipeline::ProxyResponse::empty(500))
        }
    });
    let body = format!(
        "{{\"id\":\"s2\",\"model\":\"client-native-model\",\"commands\":{{\"open\":[{{\"ref_id\":{}}}],\"find\":[{{\"ref_id\":{},\"pattern\":\"install\"}}]}}}}",
        serde_json::to_string(&page.base_url).unwrap(),
        serde_json::to_string(&page.base_url).unwrap(),
    );
    let ah = alpha_search_handler(support::test_translate_state(), next);
    let req = support::proxy_req_with_remote("POST", "/v1/alpha/search", "127.0.0.1:5555", body);
    let (st, _h, raw) = tokio::time::timeout(
        Duration::from_secs(60),
        support::call_next(&ah, req, 64 << 20),
    )
    .await
    .expect("alpha open/find timed out")
    .expect("alpha handler error");

    assert!(
        !next_called.load(Ordering::SeqCst),
        "literal-URL open/find must not start a model turn"
    );
    assert_eq!(
        st,
        200,
        "status = {st}, body = {}",
        String::from_utf8_lossy(&raw)
    );
    let got: Value = serde_json::from_slice(&raw).expect("decode response JSON");
    let out_text = got.get("output").and_then(|v| v.as_str()).unwrap_or("");
    for want in ["Proxy429", "Proxy Docs", "install command is go test"] {
        assert!(
            out_text.contains(want),
            "output missing {want:?}: {out_text:?}"
        );
    }
    for banned in ["alert(1)", ".secret"] {
        assert!(
            !out_text.contains(banned),
            "output should have scripts/styles stripped, found {banned:?}"
        );
    }
    let results = got
        .get("results")
        .and_then(|v| v.as_array())
        .expect("results array");
    assert_eq!(
        results.len(),
        1,
        "results = {results:?}, want the fetched page URL"
    );
    assert_eq!(
        results[0].get("url").and_then(|v| v.as_str()),
        Some(page.base_url.as_str())
    );
}

// Go TestAlphaSearchUnresolvableRef (search_endpoint_test.go:150-167)
#[tokio::test]
async fn test_alpha_search_unresolvable_ref() {
    let next_called = Arc::new(AtomicBool::new(false));
    let flag = next_called.clone();
    let next = support::mock_next_async(move |_req: ProxyRequest| {
        let flag = flag.clone();
        async move {
            flag.store(true, Ordering::SeqCst);
            Ok(p429_pipeline::ProxyResponse::empty(200))
        }
    });
    let ah = alpha_search_handler(support::test_translate_state(), next);
    let body = r#"{"id":"s3","model":"client-native-model","commands":{"open":[{"ref_id":"turn0search0"}]}}"#;
    let req = support::proxy_req_with_remote("POST", "/v1/alpha/search", "127.0.0.1:5555", body);
    let (st, _h, out) =
        tokio::time::timeout(Duration::from_secs(30), support::call_next_string(&ah, req))
            .await
            .expect("unresolvable ref timed out");

    assert!(
        !next_called.load(Ordering::SeqCst),
        "model turn must not start without a query"
    );
    assert_eq!(st, 200, "status = {st}, body = {out}");
    assert!(
        out.contains("only literal http(s) URLs are resolvable"),
        "output should explain the unresolvable reference: {out}"
    );
}

// Go TestAlphaSearchRejectsEmptyCommands (search_endpoint_test.go:168-181)
#[tokio::test]
async fn test_alpha_search_rejects_empty_commands() {
    let next_called = Arc::new(AtomicBool::new(false));
    let flag = next_called.clone();
    let next = support::mock_next_async(move |_req: ProxyRequest| {
        let flag = flag.clone();
        async move {
            flag.store(true, Ordering::SeqCst);
            Ok(p429_pipeline::ProxyResponse::empty(200))
        }
    });
    let ah = alpha_search_handler(support::test_translate_state(), next);
    let body = r#"{"id":"s4","model":"client-native-model","commands":{}}"#;
    let req = support::proxy_req_with_remote("POST", "/v1/alpha/search", "127.0.0.1:5555", body);
    let (st, _h, out) =
        tokio::time::timeout(Duration::from_secs(30), support::call_next_string(&ah, req))
            .await
            .expect("empty commands timed out");

    assert!(
        !next_called.load(Ordering::SeqCst),
        "model turn must not start without a query"
    );
    assert_eq!(st, 400, "status = {st}, body = {out}, want 400");
}

// Go TestAlphaSearchGuards (search_endpoint_test.go:182-203)
#[tokio::test]
async fn test_alpha_search_guards() {
    let next = support::mock_next(support::MockNextReply::json("{}"));
    let ah = alpha_search_handler(support::test_translate_state(), next);

    let remote = support::proxy_req_with_remote("POST", "/v1/alpha/search", "192.0.2.9:1234", "{}");
    let (st, _h, _b) = tokio::time::timeout(
        Duration::from_secs(30),
        support::call_next_body(&ah, remote),
    )
    .await
    .expect("remote guard timed out");
    assert_eq!(st, 403, "remote status = {st}, want 403");

    let get = support::proxy_req_with_remote("GET", "/v1/alpha/search", "127.0.0.1:5555", "");
    let (st, _h, _b) =
        tokio::time::timeout(Duration::from_secs(30), support::call_next_body(&ah, get))
            .await
            .expect("GET guard timed out");
    assert_eq!(st, 405, "GET status = {st}, want 405");
}

// Go TestAlphaTimeAt (search_endpoint_test.go:204-214)
#[test]
fn test_alpha_time_at() {
    let s = p429_translate::alpha_time_at_now("+05:30");
    assert!(
        s.contains("UTC+05:30") && !s.contains("Invalid"),
        "+05:30 => {s:?}"
    );
    let s = p429_translate::alpha_time_at_now("-05:00");
    assert!(
        s.contains("UTC-05:00") && !s.contains("Invalid"),
        "-05:00 => {s:?}"
    );
    let s = p429_translate::alpha_time_at_now("nonsense");
    assert!(s.contains("Invalid UTC offset"), "nonsense => {s:?}");

    // Deterministic pure-time counterpart cross-check (same formatter with fixed unix seconds).
    let fixed = p429_translate::alpha_time_at(1_700_000_000, "+05:30");
    assert!(fixed.contains("UTC+05:30") && !fixed.contains("Invalid"));
    assert_eq!(
        p429_translate::alpha_utc_offset_seconds("+05:30"),
        Some(5 * 3600 + 30 * 60)
    );
    assert_eq!(
        p429_translate::alpha_utc_offset_seconds("-05:00"),
        Some(-5 * 3600)
    );
}
