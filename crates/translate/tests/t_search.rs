//! Integration ports of `dsml_test.go`, `responses_grok_compat_test.go`,
//! `search_endpoint_test.go`, and `search_envelope_test.go`, plus the
//! `POST /alpha/search` and `POST /v1/alpha/search` endpoint contracts.

mod support;

#[path = "t_search/contracts.rs"]
mod contracts;
#[path = "t_search/dsml.rs"]
mod dsml;
#[path = "t_search/endpoint.rs"]
mod endpoint;
#[path = "t_search/envelope.rs"]
mod envelope;
#[path = "t_search/grok_compat.rs"]
mod grok_compat;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use http::header::{HeaderMap, CONTENT_TYPE};
use http_body_util::BodyExt;
use p429_translate::{alpha_search_handler, responses_router};
use serde_json::{json, Value};
use tower::ServiceExt;

pub(crate) const LOCAL_ONLY_403: &str = "forbidden (local only)\n";
pub(crate) const ONLY_POST_405: &str = "only POST is supported\n";
pub(crate) const NOT_FOUND_404: &str = "404 page not found\n";
pub(crate) const PLAIN_CT: &str = "text/plain; charset=utf-8";

pub(crate) fn header_str<'a>(h: &'a HeaderMap, key: &str) -> &'a str {
    h.get(key).and_then(|v| v.to_str().ok()).unwrap_or("")
}

pub(crate) fn assert_plain_error(
    expected_st: u16,
    got_st: u16,
    h: &HeaderMap,
    body: &[u8],
    want_body: &str,
) {
    assert_eq!(
        got_st,
        expected_st,
        "status mismatch, body={}",
        String::from_utf8_lossy(body)
    );
    assert_eq!(
        header_str(h, "content-type"),
        PLAIN_CT,
        "Content-Type mismatch"
    );
    assert_eq!(
        header_str(h, "x-content-type-options"),
        "nosniff",
        "nosniff mismatch"
    );
    assert_eq!(
        String::from_utf8_lossy(body),
        want_body,
        "plain error body mismatch"
    );
}

async fn oneshot_req(
    router: axum::Router,
    req: axum::extract::Request,
) -> (u16, HeaderMap, Vec<u8>) {
    let fut = async {
        let resp = router
            .oneshot(req)
            .await
            .expect("router oneshot infallible");
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let body = resp
            .into_body()
            .collect()
            .await
            .expect("collect body")
            .to_bytes()
            .to_vec();
        (status, headers, body)
    };
    tokio::time::timeout(Duration::from_secs(60), fut)
        .await
        .expect("oneshot timed out")
}

async fn assert_alpha_contract_suite(router_path_scope: &str) {
    let search_model_body = json!({
        "id": "search_contract",
        "model": "client-native-model",
        "commands": {"search_query": [{"q": "Go release notes"}]}
    })
    .to_string();

    let captured: support::CapturedRequests = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let next = support::mock_next_recording(
        support::MockNextReply::sse(support::test_sse_all_blocks()),
        captured.clone(),
    );
    let state = support::test_translate_state();
    let router = responses_router(state.clone(), next.clone());

    for path in ["/alpha/search", "/v1/alpha/search"] {
        // Deterministic direct `time` command happy path: no model turn, results slice nil -> JSON null.
        let time_body = r#"{"model":"m","commands":{"time":[{"utc_offset":"+00:00"}]}}"#;
        let (st, h, b) = oneshot_req(
            router.clone(),
            p429_testkit::local_req("POST", path, time_body),
        )
        .await;
        assert_eq!(
            st,
            200,
            "{router_path_scope} POST {path} time: {}",
            String::from_utf8_lossy(&b)
        );
        assert_eq!(
            header_str(&h, "content-type"),
            "application/json",
            "no charset allowed"
        );
        assert_eq!(support::top_level_keys(&b), vec!["output", "results"]);
        assert!(
            b.ends_with(b"\n"),
            "Go Encoder.Encode adds trailing newline: {b:?}"
        );
        let v: Value = serde_json::from_slice(&b).expect("valid JSON response");
        assert!(
            v["output"]
                .as_str()
                .unwrap_or("")
                .contains("Current time at UTC+00:00"),
            "{v}"
        );
        assert_eq!(
            v["results"],
            Value::Null,
            "nil results slice serializes as JSON null: {b:?}"
        );
        assert!(String::from_utf8_lossy(&b).contains("\"results\":null"));

        // Missing model -> 400 plain text.
        let (st, h, b) = oneshot_req(
            router.clone(),
            p429_testkit::local_req(
                "POST",
                path,
                r#"{"commands":{"time":[{"utc_offset":"+00:00"}]}}"#,
            ),
        )
        .await;
        assert_plain_error(400, st, &h, &b, "model is required\n");

        // Whitespace-only model -> 400 plain text.
        let (st, h, b) = oneshot_req(
            router.clone(),
            p429_testkit::local_req("POST", path, r#"{"model":"   "}"#),
        )
        .await;
        assert_plain_error(400, st, &h, &b, "model is required\n");

        // Non-POST -> 405 plain text.
        for method in ["GET", "PUT", "DELETE"] {
            let (st, h, b) =
                oneshot_req(router.clone(), p429_testkit::local_req(method, path, "")).await;
            assert_plain_error(405, st, &h, &b, ONLY_POST_405);
        }

        // HEAD -> 200 empty body.
        let (st, _h, b) =
            oneshot_req(router.clone(), p429_testkit::local_req("HEAD", path, "")).await;
        assert_eq!(st, 200, "HEAD {path}");
        assert!(b.is_empty(), "HEAD body must be empty");

        // Non-local ConnectInfo -> 403 plain text.
        let (st, h, b) = oneshot_req(
            router.clone(),
            p429_testkit::remote_req("POST", path, "10.0.0.1:1234", time_body),
        )
        .await;
        assert_plain_error(403, st, &h, &b, LOCAL_ONLY_403);

        // Non-local via alpha_search_handler req.remote_addr directly.
        let ah = alpha_search_handler(state.clone(), next.clone());
        let (st, h, b) = support::call_next_body(
            &ah,
            support::proxy_req_with_remote("POST", path, "10.0.0.1:1234", time_body),
        )
        .await;
        assert_plain_error(403, st, &h, &b, LOCAL_ONLY_403);

        // Model search path happy path through mocked inner `next` (Anthropic SSE -> Responses JSON).
        let before = captured.lock().len();
        let (st, h, b) = oneshot_req(
            router.clone(),
            p429_testkit::local_req("POST", path, search_model_body.clone()),
        )
        .await;
        assert_eq!(
            st,
            200,
            "model path POST {path}: {}",
            String::from_utf8_lossy(&b)
        );
        assert_eq!(header_str(&h, "content-type"), "application/json");
        assert_eq!(support::top_level_keys(&b), vec!["output", "results"]);
        assert!(b.ends_with(b"\n"));
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert!(
            v["output"].as_str().unwrap_or("").contains("答案在这"),
            "{v}"
        );
        assert_eq!(
            v["results"],
            json!([{"type": "text_result", "ref_id": "https://example.com/a", "url": "https://example.com/a"}]),
            "model search results shape: {v}"
        );
        assert_eq!(
            captured.lock().len(),
            before + 1,
            "model turn invoked inner next once"
        );
    }

    // Literal `open` happy path against an ephemeral local HTML fixture server (no external network).
    let page = support::spawn_local_http(
        200,
        "text/html; charset=utf-8",
        "<!doctype html><html><head><title>Contract Page</title></head><body>contract body text</body></html>",
    )
    .await;
    let open_body = json!({
        "model": "client-native-model",
        "commands": {"open": [{"ref_id": page.base_url}]}
    })
    .to_string();
    let next_never: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
    let flag = next_never.clone();
    let next_counting = support::mock_next_async(move |_req| {
        let flag = flag.clone();
        async move {
            flag.store(true, Ordering::SeqCst);
            Ok(p429_pipeline::ProxyResponse::empty(500))
        }
    });
    let router2 = responses_router(support::test_translate_state(), next_counting);
    for path in ["/alpha/search", "/v1/alpha/search"] {
        let (st, h, b) = oneshot_req(
            router2.clone(),
            p429_testkit::local_req("POST", path, open_body.clone()),
        )
        .await;
        assert_eq!(
            st,
            200,
            "literal open {path}: {}",
            String::from_utf8_lossy(&b)
        );
        assert_eq!(header_str(&h, "content-type"), "application/json");
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert!(v["output"]
            .as_str()
            .unwrap_or("")
            .contains("contract body text"));
        assert_eq!(
            v["results"],
            json!([{"type": "text_result", "ref_id": page.base_url, "url": page.base_url}])
        );
    }
    assert!(
        !next_never.load(Ordering::SeqCst),
        "literal open must not start a model turn"
    );

    // Unknown paths on responses_router -> 404 Go plain text.
    for bad in [
        "/unknown-alpha",
        "/alpha/search/extra",
        "/v1/alpha/search/extra",
    ] {
        let (st, h, b) =
            oneshot_req(router.clone(), p429_testkit::local_req("POST", bad, "{}")).await;
        assert_plain_error(404, st, &h, &b, NOT_FOUND_404);
    }

    // Real HTTP to a production listener bound on 127.0.0.1:0 (`reconcile_responses_server`).
    let bound: SocketAddr = state
        .reconcile_responses_server("127.0.0.1:0", next)
        .expect("reconcile responses server")
        .expect("bound socket addr");
    assert_eq!(state.responses_bound_addr(), Some(bound));
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("reqwest client");
    let http_checks = async {
        for path in ["/alpha/search", "/v1/alpha/search"] {
            let url = format!("http://{bound}{path}");
            let time_body = r#"{"model":"m","commands":{"time":[{"utc_offset":"+00:00"}]}}"#;

            let resp = client
                .post(&url)
                .body(time_body)
                .send()
                .await
                .expect("HTTP POST");
            assert_eq!(resp.status().as_u16(), 200);
            assert_eq!(
                resp.headers()
                    .get(CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok()),
                Some("application/json")
            );
            let text = resp.text().await.unwrap();
            let v: Value = serde_json::from_str(&text).unwrap();
            assert!(v["output"]
                .as_str()
                .unwrap_or("")
                .contains("Current time at UTC+00:00"));
            assert_eq!(v["results"], Value::Null);

            let resp = client.get(&url).send().await.expect("HTTP GET");
            assert_eq!(resp.status().as_u16(), 405);
            assert_eq!(
                resp.headers()
                    .get("x-content-type-options")
                    .and_then(|v| v.to_str().ok()),
                Some("nosniff")
            );
            assert_eq!(resp.text().await.unwrap(), ONLY_POST_405);

            let resp = client.head(&url).send().await.expect("HTTP HEAD");
            assert_eq!(resp.status().as_u16(), 200);
            assert!(resp.bytes().await.unwrap().is_empty());

            let resp = client
                .post(&url)
                .body("{}")
                .send()
                .await
                .expect("HTTP missing model");
            assert_eq!(resp.status().as_u16(), 400);
            assert_eq!(resp.text().await.unwrap(), "model is required\n");
        }
        let not_found = client
            .post(format!("http://{bound}/no-such-route"))
            .body("{}")
            .send()
            .await
            .expect("HTTP 404");
        assert_eq!(not_found.status().as_u16(), 404);
        assert_eq!(not_found.text().await.unwrap(), NOT_FOUND_404);
    };
    tokio::time::timeout(Duration::from_secs(60), http_checks)
        .await
        .expect("real HTTP contract checks timed out");
    state.shutdown_responses_server();
}

#[tokio::test]
async fn endpoint_post_alpha_search_contract() {
    assert_alpha_contract_suite("endpoint_post_alpha_search_contract").await;
}

#[tokio::test]
async fn endpoint_post_v1_alpha_search_contract() {
    assert_alpha_contract_suite("endpoint_post_v1_alpha_search_contract").await;
}
