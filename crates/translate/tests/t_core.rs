//! Faithful Rust ports of `internal/translate/responses_test.go` and
//! `internal/translate/search_guard_evidence_test.go`, plus the four Responses-lane
//! endpoint contracts owned by `t_core`.

mod support;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use http::header::CONTENT_TYPE;
use http::{HeaderMap, HeaderValue};
use p429_jsonutil::{as_obj, obj_str, parse_go_value, to_go_json_vec, to_int64};
use p429_pipeline::{ProxyRequest, TranslatedKind};
use p429_testkit::{local_proxy_req, remote_req};
use p429_translate::test_internals as ti;
use p429_translate::{
    anthropic_to_responses_object_opt, build_tool_registry, chat_completions_handler,
    convert_input_to_messages, decode_thinking_envelope, effort_to_thinking_budget,
    encode_thinking_envelope, responses_handler, responses_router, responses_think_mode,
    responses_to_anthropic, responses_to_anthropic_triple, serve_chat_completions, serve_responses,
    strip_search_query_echo, ByteSink, TranslatingWriter,
};
use serde_json::{json, Map, Value};
use tower::ServiceExt;

use support::{
    axum_req, call_next_body, call_next_string, mock_next, proxy_req, proxy_req_with_remote,
    MockNextReply, TranslateTestRig, WriterTestAccess,
};

#[allow(dead_code)]
fn map_obj(v: &Value) -> &Map<String, Value> {
    as_obj(v).unwrap_or_else(|| panic!("expected JSON object, got {v}"))
}

#[allow(dead_code)]
fn val_arr<'a>(v: &'a Value, key: &str) -> &'a Vec<Value> {
    v.get(key)
        .and_then(|x| x.as_array())
        .unwrap_or_else(|| panic!("expected array at {key}, got {v}"))
}

#[allow(dead_code)]
fn obj_val<'a>(v: &'a Value, key: &str) -> &'a Map<String, Value> {
    v.get(key)
        .and_then(|x| x.as_object())
        .unwrap_or_else(|| panic!("expected object at {key}, got {v}"))
}

#[allow(dead_code)]
fn str_at<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("")
}

#[allow(dead_code)]
fn msgs_of(out: &Map<String, Value>) -> Vec<Map<String, Value>> {
    out.get("messages")
        .and_then(|v| v.as_array())
        .unwrap_or_else(|| panic!("out.messages missing or not array: {out:?}"))
        .iter()
        .map(|m| map_obj(m).clone())
        .collect()
}

#[allow(dead_code)]
fn msg_block0<'a>(m: &'a Map<String, Value>) -> &'a Map<String, Value> {
    m.get("content")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first())
        .and_then(|b| b.as_object())
        .unwrap_or_else(|| panic!("message content[0] missing or not object: {m:?}"))
}

#[allow(dead_code)]
fn map_from(v: Value) -> Map<String, Value> {
    v.as_object()
        .expect("fixture literal is a JSON object")
        .clone()
}

#[allow(dead_code)]
fn to_go_json_string<T: serde::Serialize>(v: &T) -> String {
    let val = serde_json::to_value(v).expect("serialize to JSON value");
    String::from_utf8(to_go_json_vec(&val)).expect("Go JSON is valid UTF-8")
}

#[allow(dead_code)]
fn header_str<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    h.get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_else(|| panic!("missing or non-ASCII header {name} in {h:?}"))
}

fn lane_is_chat(path: &str) -> bool {
    match path {
        "/responses" | "/v1/responses" => false,
        "/chat/completions" | "/v1/chat/completions" => true,
        _ => panic!("unexpected endpoint path {path}"),
    }
}

fn router_req_with_peer(
    method: &str,
    path: &str,
    peer: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> axum::extract::Request {
    let mut req = axum_req(method, path, headers, body);
    let addr: SocketAddr = peer.parse().expect("valid peer SocketAddr");
    req.extensions_mut()
        .insert(axum::extract::ConnectInfo(addr));
    req
}

async fn oneshot(
    router: &axum::Router<()>,
    req: axum::extract::Request,
) -> (u16, HeaderMap, Vec<u8>) {
    let resp = router
        .clone()
        .oneshot(req)
        .await
        .expect("router oneshot succeeds");
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let body = axum::body::to_bytes(resp.into_body(), 64 << 20)
        .await
        .expect("read oneshot response body");
    (status, headers, body.to_vec())
}

fn assert_inner_request(cap: &ProxyRequest, is_chat: bool, orig_body: &str) {
    assert_eq!(cap.method.as_str(), "POST", "inner method");
    assert_eq!(cap.path(), "/v1/messages", "inner path");
    let want_kind = if is_chat {
        TranslatedKind::Chat
    } else {
        TranslatedKind::Responses
    };
    assert_eq!(cap.meta.translated, want_kind, "meta.translated");
    assert_eq!(
        cap.meta.translated.as_str(),
        if is_chat { "chat" } else { "responses" }
    );
    assert_eq!(header_str(&cap.headers, "content-type"), "application/json");
    assert_eq!(header_str(&cap.headers, "anthropic-version"), "2023-06-01");
    assert_eq!(
        header_str(&cap.headers, "authorization"),
        "Bearer endpoint-auth"
    );
    assert_eq!(header_str(&cap.headers, "x-api-key"), "endpoint-x-key");
    for banned in [
        "openai-beta",
        "openai-organization",
        "openai-project",
        "x-stainless-lang",
        "x-stainless-os",
    ] {
        assert!(
            cap.headers.get(banned).is_none(),
            "OpenAI header {banned} leaked to inner /v1/messages: {:?}",
            cap.headers
        );
    }
    assert_eq!(
        cap.meta.req_down.as_ref().map(|b| b.as_ref()),
        Some(orig_body.as_bytes()),
        "dual-link req_down carries original downstream body"
    );
    assert!(cap.meta.ctrl.is_some(), "translation lane sets meta.ctrl");

    let anth = parse_go_value(&cap.body).expect("inner body is JSON");
    assert_eq!(anth["stream"], json!(true), "inner anth.stream forced true");
    let want_model = if is_chat { "grok-4.6" } else { "gpt-5-codex" };
    assert_eq!(str_at(&anth, "model"), want_model, "inner model");
    let inner_msgs = val_arr(&anth, "messages");
    assert!(!inner_msgs.is_empty(), "inner messages non-empty: {anth}");
    assert_eq!(str_at(&inner_msgs[0], "role"), "user");
}

fn responses_output_texts(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for item in val_arr(v, "output") {
        if str_at(item, "type") != "message" {
            continue;
        }
        for part in val_arr(item, "content") {
            if part.get("text").and_then(|t| t.as_str()).is_some() {
                out.push(str_at(part, "text").to_string());
            }
        }
    }
    out
}

fn assert_stream_response(st: u16, h: &HeaderMap, body: &[u8], is_chat: bool) {
    assert_eq!(st, 200, "SSE status: {}", String::from_utf8_lossy(body));
    assert_eq!(header_str(h, "content-type"), "text/event-stream");
    assert_eq!(header_str(h, "cache-control"), "no-cache");
    assert_eq!(header_str(h, "connection"), "keep-alive");
    let text = String::from_utf8_lossy(body);
    if is_chat {
        assert!(
            text.contains("chat.completion.chunk"),
            "chat SSE body: {text}"
        );
        assert!(text.contains("data: [DONE]"), "chat SSE [DONE]: {text}");
        assert!(text.contains("答案在这"), "chat SSE text: {text}");
    } else {
        for want in [
            "event: response.created",
            "event: response.output_text.delta",
            "event: response.completed",
            "答案在这",
        ] {
            assert!(text.contains(want), "Responses SSE missing {want}: {text}");
        }
    }
}

fn assert_nonstream_response(
    st: u16,
    h: &HeaderMap,
    body: &[u8],
    is_chat: bool,
    want_text: &str,
    expect_all_blocks: bool,
) {
    assert_eq!(
        st,
        200,
        "non-stream status: {}",
        String::from_utf8_lossy(body)
    );
    assert_eq!(header_str(h, "content-type"), "application/json");
    let v: Value = serde_json::from_slice(body).expect("non-stream body is valid JSON");
    if is_chat {
        assert_eq!(str_at(&v, "object"), "chat.completion");
        assert_eq!(str_at(&v, "model"), "grok-4.6");
        assert_eq!(v["choices"][0]["message"]["content"], json!(want_text));
        assert_eq!(v["choices"][0]["finish_reason"], json!("stop"));
    } else {
        assert_eq!(str_at(&v, "object"), "response");
        assert_eq!(str_at(&v, "status"), "completed");
        assert_eq!(v["model"], json!("gpt-5-codex"));
        assert_eq!(responses_output_texts(&v), vec![want_text.to_string()]);
        if expect_all_blocks {
            assert_eq!(val_arr(&v, "output").len(), 5, "all-blocks output count");
        } else {
            assert_eq!(val_arr(&v, "output").len(), 1, "single text output count");
        }
    }
}

const ERR_405_BODY: &[u8] =
    b"{\"error\":{\"code\":null,\"message\":\"only POST is supported\",\"param\":null,\"type\":\"invalid_request_error\"}}\n";
const FORBIDDEN_403_BODY: &[u8] = b"forbidden (local only)\n";

fn assert_405(st: u16, h: &HeaderMap, body: &[u8]) {
    assert_eq!(st, 405);
    assert_eq!(header_str(h, "content-type"), "application/json");
    assert_eq!(body, ERR_405_BODY);
}

fn assert_403(st: u16, h: &HeaderMap, body: &[u8]) {
    assert_eq!(st, 403);
    assert_eq!(header_str(h, "content-type"), "text/plain; charset=utf-8");
    assert_eq!(header_str(h, "x-content-type-options"), "nosniff");
    assert_eq!(body, FORBIDDEN_403_BODY);
}

fn assert_400_invalid_json(st: u16, h: &HeaderMap, body: &[u8]) {
    assert_eq!(
        st,
        400,
        "invalid JSON status: {}",
        String::from_utf8_lossy(body)
    );
    assert_eq!(header_str(h, "content-type"), "application/json");
    assert!(
        body.ends_with(b"\n"),
        "Go json.Encoder trailing newline: {body:?}"
    );
    let v: Value = serde_json::from_slice(body).expect("400 body is JSON");
    assert_eq!(v["error"]["type"], json!("invalid_request_error"));
    let msg = v["error"]["message"].as_str().unwrap_or("");
    assert!(
        msg.starts_with("invalid JSON:"),
        "invalid JSON message: {msg}"
    );
}

fn nonstream_anthropic_json() -> String {
    r#"{"id":"msg_json_1","type":"message","role":"assistant","model":"deepseek-v4-flash","content":[{"type":"text","text":"buffered reply"}],"stop_reason":"end_turn","usage":{"input_tokens":6,"output_tokens":3}}"#.to_string()
}

async fn verify_endpoint_contract(path: &str) {
    assert!(
        matches!(
            path,
            "/responses" | "/v1/responses" | "/chat/completions" | "/v1/chat/completions"
        ),
        "contract path must be one of the 4 owned routes"
    );
    let is_chat = lane_is_chat(path);
    let stream_req = if is_chat {
        r#"{"model":"grok-4.6","messages":[{"role":"user","content":"hi"}],"stream":true,"stream_options":{"include_usage":true}}"#
    } else {
        r#"{"model":"gpt-5-codex","input":"hi","stream":true,"prompt_cache_key":"conv-endpoint"}"#
    };
    let nonstream_req = if is_chat {
        r#"{"model":"grok-4.6","messages":[{"role":"user","content":"hi"}],"stream":false}"#
    } else {
        r#"{"model":"gpt-5-codex","input":"hi","stream":false,"prompt_cache_key":"conv-endpoint"}"#
    };
    let req_headers: &[(&str, &str)] = &[
        ("content-type", "application/json"),
        ("authorization", "Bearer endpoint-auth"),
        ("x-api-key", "endpoint-x-key"),
        ("openai-beta", "responses=v1"),
        ("openai-organization", "org-test"),
        ("openai-project", "proj-test"),
        ("x-stainless-lang", "go"),
        ("x-stainless-os", "windows"),
    ];

    // 1. Production router via tower::ServiceExt::oneshot: streaming client + SSE upstream.
    {
        let rig = TranslateTestRig::new(MockNextReply::sse(support::test_sse_all_blocks()));
        let router = responses_router(rig.state.clone(), rig.next.clone());
        let (st, h, b) = oneshot(&router, axum_req("POST", path, req_headers, stream_req)).await;
        assert_stream_response(st, &h, &b, is_chat);
        {
            let caps = rig.captured.lock();
            assert_eq!(caps.len(), 1, "inner next called once for stream");
            assert_inner_request(&caps[0], is_chat, stream_req);
        }

        // HEAD and non-POST on router must not reach inner next.
        let (st, _h, b) = oneshot(&router, axum_req("HEAD", path, &[], "")).await;
        assert_eq!(st, 200);
        assert!(b.is_empty());
        for m in ["GET", "PUT", "DELETE", "PATCH", "OPTIONS"] {
            let (st, h, b) = oneshot(&router, axum_req(m, path, &[], "")).await;
            assert_405(st, &h, &b);
        }

        // Invalid JSON -> 400 invalid_request_error on router.
        let (st, h, b) = oneshot(&router, axum_req("POST", path, req_headers, "{bad")).await;
        assert_400_invalid_json(st, &h, &b);

        // Non-local ConnectInfo -> 403 http_plain_error on router (explicit extension + remote_req helper).
        for r in [
            router_req_with_peer("POST", path, "192.0.2.9:1234", req_headers, stream_req),
            {
                let mut r = remote_req("POST", path, "10.1.2.3:4567", stream_req);
                r.headers_mut()
                    .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                r
            },
        ] {
            let (st, h, b) = oneshot(&router, r).await;
            assert_403(st, &h, &b);
        }

        assert_eq!(
            rig.captured.lock().len(),
            1,
            "HEAD, non-POST, invalid JSON, and remote 403 never call inner next"
        );
    }

    // 2. Non-stream client with streaming upstream (SSE collected into one-shot JSON).
    {
        let rig = TranslateTestRig::new(MockNextReply::sse(support::test_sse_all_blocks()));
        let router = responses_router(rig.state.clone(), rig.next.clone());
        let (st, h, b) = oneshot(&router, axum_req("POST", path, req_headers, nonstream_req)).await;
        assert_nonstream_response(st, &h, &b, is_chat, "答案在这", true);
        let caps = rig.captured.lock();
        assert_eq!(caps.len(), 1);
        assert_inner_request(&caps[0], is_chat, nonstream_req);
        assert_eq!(
            caps[0].meta.conv_id,
            if is_chat { "" } else { "conv-endpoint" }
        );
    }

    // 3. Non-stream client with non-stream upstream application/json body.
    {
        let rig = TranslateTestRig::new(MockNextReply::json(nonstream_anthropic_json()));
        let router = responses_router(rig.state.clone(), rig.next.clone());
        let (st, h, b) = oneshot(&router, axum_req("POST", path, req_headers, nonstream_req)).await;
        assert_nonstream_response(st, &h, &b, is_chat, "buffered reply", false);
        let caps = rig.captured.lock();
        assert_eq!(caps.len(), 1);
        assert_inner_request(&caps[0], is_chat, nonstream_req);
    }

    // 4. Direct NextHandler and serve_* entry contracts (remote_addr on ProxyRequest).
    {
        let state = support::test_translate_state();
        let inner_next = mock_next(MockNextReply::sse(support::test_sse_all_blocks()));
        let handler = if is_chat {
            chat_completions_handler(state.clone(), inner_next.clone())
        } else {
            responses_handler(state.clone(), inner_next.clone())
        };

        let (st, h, b) = call_next_body(
            &handler,
            proxy_req_with_remote("POST", path, "10.0.0.1:1234", stream_req),
        )
        .await;
        assert_403(st, &h, &b);

        let (st, _h, b) = call_next_body(&handler, proxy_req("HEAD", path, "")).await;
        assert_eq!(st, 200);
        assert!(b.is_empty());

        let (st, h, b) = call_next_string(&handler, proxy_req("GET", path, "")).await;
        assert_eq!(st, 405);
        assert_eq!(header_str(&h, "content-type"), "application/json");
        assert_eq!(b.as_bytes(), ERR_405_BODY);

        let (st, h, b) = call_next_body(&handler, proxy_req("POST", path, "{")).await;
        assert_400_invalid_json(st, &h, &b);

        let direct_resp = if is_chat {
            serve_chat_completions(
                state.clone(),
                inner_next.clone(),
                support::proxy_req_with_remote("POST", path, "203.0.113.7:99", stream_req),
            )
            .await
            .expect("serve_chat_completions returns Ok")
        } else {
            serve_responses(
                state.clone(),
                inner_next.clone(),
                support::proxy_req_with_remote("POST", path, "203.0.113.7:99", stream_req),
            )
            .await
            .expect("serve_responses returns Ok")
        };
        let (st, h, b) = direct_resp
            .collect(1 << 20)
            .await
            .expect("collect direct 403");
        assert_403(st.as_u16(), &h, &b);

        let ok_resp = if is_chat {
            let mut r = local_proxy_req("POST", path, stream_req);
            r.headers
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            r.headers.insert(
                http::header::AUTHORIZATION,
                HeaderValue::from_static("Bearer endpoint-auth"),
            );
            serve_chat_completions(state, inner_next, r).await.unwrap()
        } else {
            let mut r = local_proxy_req("POST", path, stream_req);
            r.headers
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            r.headers.insert(
                http::header::AUTHORIZATION,
                HeaderValue::from_static("Bearer endpoint-auth"),
            );
            serve_responses(state, inner_next, r).await.unwrap()
        };
        assert_eq!(ok_resp.status.as_u16(), 200);
        assert_eq!(
            ok_resp
                .headers
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/event-stream")
        );
        let (_s, _h, b) = ok_resp.collect(64 << 20).await.unwrap();
        assert!(!b.is_empty());
    }

    // 5. Real loopback HTTP listener on 127.0.0.1:0 (into_make_service_with_connect_info peer = 127.0.0.1).
    {
        let rig = TranslateTestRig::new(MockNextReply::sse(support::test_sse_all_blocks()));
        let bound = rig
            .state
            .reconcile_responses_server("127.0.0.1:0", rig.next.clone())
            .expect("bind 127.0.0.1:0")
            .expect("listener enabled");
        assert!(bound.ip().is_loopback());
        assert_ne!(bound.port(), 0);
        assert_eq!(rig.state.responses_bound_addr(), Some(bound));

        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("reqwest client");
        let url = format!("http://{bound}{path}");

        let resp = client
            .post(&url)
            .header("content-type", "application/json")
            .header("authorization", "Bearer endpoint-auth")
            .header("openai-beta", "responses=v1")
            .body(stream_req)
            .send()
            .await
            .expect("HTTP POST stream");
        assert_eq!(resp.status().as_u16(), 200);
        assert_eq!(
            resp.headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/event-stream")
        );
        assert_eq!(
            resp.headers()
                .get("cache-control")
                .and_then(|v| v.to_str().ok()),
            Some("no-cache")
        );
        let text = resp.text().await.expect("read SSE text");
        if is_chat {
            assert!(text.contains("chat.completion.chunk") && text.contains("data: [DONE]"));
        } else {
            assert!(text.contains("response.completed"), "wire SSE body: {text}");
        }

        let resp = client
            .post(&url)
            .header("content-type", "application/json")
            .header("authorization", "Bearer endpoint-auth")
            .body(nonstream_req)
            .send()
            .await
            .expect("HTTP POST non-stream");
        let st = resp.status().as_u16();
        let h = resp.headers().clone();
        assert_eq!(st, 200);
        assert_eq!(
            h.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
            Some("application/json")
        );
        let bytes = resp.bytes().await.unwrap();
        assert_nonstream_response(st, &h, &bytes, is_chat, "答案在这", true);

        let resp = client.get(&url).send().await.expect("HTTP GET 405");
        assert_eq!(resp.status().as_u16(), 405);
        assert_eq!(
            resp.headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/json")
        );
        assert_eq!(resp.bytes().await.unwrap().as_ref(), ERR_405_BODY);

        let resp = client.head(&url).send().await.expect("HTTP HEAD 200");
        assert_eq!(resp.status().as_u16(), 200);
        assert!(resp.bytes().await.unwrap().is_empty());

        let resp = client
            .post(&url)
            .header("content-type", "application/json")
            .body("{")
            .send()
            .await
            .expect("HTTP POST invalid JSON");
        assert_eq!(resp.status().as_u16(), 400);
        assert_eq!(
            resp.headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/json")
        );
        let body = resp.text().await.unwrap();
        assert!(
            body.contains("\"type\":\"invalid_request_error\""),
            "{body}"
        );
        assert!(body.contains("\"message\":\"invalid JSON:"), "{body}");

        {
            let caps = rig.captured.lock();
            assert_eq!(
                caps.len(),
                2,
                "only the two POST requests reach /v1/messages"
            );
            assert!(
                caps[0].remote_addr.starts_with("127.0.0.1:"),
                "ConnectInfo peer local: {}",
                caps[0].remote_addr
            );
            assert_eq!(caps[0].header("authorization"), "Bearer endpoint-auth");
            assert_eq!(caps[0].header("openai-beta"), "");
            assert_eq!(
                caps[0].meta.translated.as_str(),
                if is_chat { "chat" } else { "responses" }
            );
            let anth: Value = parse_go_value(&caps[0].body).unwrap();
            assert_eq!(anth["stream"], json!(true));
            assert_eq!(caps[1].meta.translated, caps[0].meta.translated);
        }

        rig.state.shutdown_responses_server();
        assert_eq!(rig.state.responses_bound_addr(), None);
    }
}

#[tokio::test]
async fn endpoint_post_v1_responses_contract() {
    verify_endpoint_contract("/v1/responses").await;
}

#[tokio::test]
async fn endpoint_post_responses_contract() {
    verify_endpoint_contract("/responses").await;
}

#[tokio::test]
async fn endpoint_post_v1_chat_completions_contract() {
    verify_endpoint_contract("/v1/chat/completions").await;
}

#[tokio::test]
async fn endpoint_post_chat_completions_contract() {
    verify_endpoint_contract("/chat/completions").await;
}

// ==== PORTED GO TESTS INSERTED BELOW ====

#[allow(dead_code)]
fn m_arr<'a>(m: &'a Map<String, Value>, key: &str) -> &'a Vec<Value> {
    m.get(key)
        .and_then(|v| v.as_array())
        .unwrap_or_else(|| panic!("expected array at {key} in {m:?}"))
}

#[allow(dead_code)]
fn m_obj<'a>(m: &'a Map<String, Value>, key: &str) -> &'a Map<String, Value> {
    m.get(key)
        .and_then(|v| v.as_object())
        .unwrap_or_else(|| panic!("expected object at {key} in {m:?}"))
}

#[allow(dead_code)]
fn i64_of(m: &Map<String, Value>, key: &str) -> i64 {
    to_int64(m.get(key).unwrap_or(&Value::Null))
}

// Go TestResponsesToAnthropicSimple (responses_test.go:23-52).
#[test]
fn test_responses_to_anthropic_simple() {
    let body = map_from(json!({
        "model": "gpt-5-codex",
        "instructions": "You are a coding agent.",
        "input": "hello",
        "stream": true
    }));
    let (out, _reg) = responses_to_anthropic(&body).unwrap_or_else(|e| panic!("err: {e}"));
    assert_eq!(obj_str(Some(&out), "model"), "gpt-5-codex");
    assert_eq!(obj_str(Some(&out), "system"), "You are a coding agent.");
    assert_eq!(
        i64_of(&out, "max_tokens"),
        ti::DEFAULT_RESPONSES_MAX_TOKENS,
        "default max_tokens"
    );
    let msgs = msgs_of(&out);
    assert_eq!(msgs.len(), 1, "messages={msgs:?}");
    assert_eq!(obj_str(Some(&msgs[0]), "role"), "user");
    let blk = msg_block0(&msgs[0]);
    assert_eq!(obj_str(Some(blk), "type"), "text");
    assert_eq!(obj_str(Some(blk), "text"), "hello");
}

// Go TestResponsesToAnthropicFunctionCallMerging (responses_test.go:53-94).
#[test]
fn test_responses_to_anthropic_function_call_merging() {
    let body = map_from(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": [
                {"type": "input_text", "text": "天气?"}
            ]},
            {"type": "function_call", "call_id": "c1", "name": "t", "arguments": "{\"a\":1}"},
            {"type": "function_call", "call_id": "c2", "name": "t", "arguments": "{\"b\":2}"},
            {"type": "function_call_output", "call_id": "c1", "output": "A"},
            {"type": "function_call_output", "call_id": "c2", "output": "B"}
        ]
    }));
    let (out, _reg) = responses_to_anthropic(&body).unwrap_or_else(|e| panic!("err: {e}"));
    let msgs = msgs_of(&out);
    assert_eq!(
        msgs.len(),
        3,
        "messages len={} want 3: {msgs:?}",
        msgs.len()
    );
    let asst = &msgs[1];
    assert_eq!(obj_str(Some(asst), "role"), "assistant");
    let blocks = m_arr(asst, "content");
    assert_eq!(blocks.len(), 2, "assistant block count: {blocks:?}");
    let b0 = map_obj(&blocks[0]);
    assert_eq!(obj_str(Some(b0), "type"), "tool_use");
    assert_eq!(obj_str(Some(b0), "id"), "c1");
    let user = &msgs[2];
    let results = ti::message_block_ids(user, "tool_result", "tool_use_id");
    assert_eq!(
        results,
        vec!["c1".to_string(), "c2".to_string()],
        "merged tool_result ids"
    );
}

// Go TestResponsesToAnthropicOrphanOutputDropped (responses_test.go:95-116).
#[test]
fn test_responses_to_anthropic_orphan_output_dropped() {
    let body = map_from(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": [
                {"type": "input_text", "text": "hi"}
            ]},
            {"type": "function_call_output", "call_id": "ghost", "output": "X"}
        ]
    }));
    let (out, _reg) = responses_to_anthropic(&body).unwrap_or_else(|e| panic!("err: {e}"));
    let msgs = msgs_of(&out);
    assert_eq!(msgs.len(), 1, "orphan output dropped, messages={msgs:?}");
}

// Go TestResponsesToAnthropicLeadingUserInserted (responses_test.go:117-142).
#[test]
fn test_responses_to_anthropic_leading_user_inserted() {
    let body = map_from(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "assistant", "content": [
                {"type": "output_text", "text": "上一轮回答"}
            ]},
            {"type": "message", "role": "user", "content": [
                {"type": "input_text", "text": "继续"}
            ]}
        ]
    }));
    let (out, _reg) = responses_to_anthropic(&body).unwrap_or_else(|e| panic!("err: {e}"));
    let msgs = msgs_of(&out);
    assert_eq!(obj_str(Some(&msgs[0]), "role"), "user");
    assert_eq!(msgs.len(), 3, "leading user inserted: {msgs:?}");
}

// Go TestResponsesToAnthropicIncompleteToolTurnDropped (responses_test.go:143-177).
#[test]
fn test_responses_to_anthropic_incomplete_tool_turn_dropped() {
    let body = map_from(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": [
                {"type": "input_text", "text": "问题"}
            ]},
            {"type": "function_call", "call_id": "c1", "name": "t", "arguments": "{}"},
            {"type": "message", "role": "user", "content": [
                {"type": "input_text", "text": "换个问题"}
            ]}
        ]
    }));
    let (out, _reg) = responses_to_anthropic(&body).unwrap_or_else(|e| panic!("err: {e}"));
    let msgs = msgs_of(&out);
    for m in &msgs {
        assert!(
            ti::message_block_ids(m, "tool_use", "id").is_empty(),
            "unpaired tool_use still present: {m:?}"
        );
    }
    assert_eq!(msgs.len(), 2, "two user messages kept: {msgs:?}");
    for m in &msgs {
        assert_eq!(obj_str(Some(m), "role"), "user");
    }
}

// Go TestResponsesToAnthropicThinkingBudget (responses_test.go:178-209).
#[test]
fn test_responses_to_anthropic_thinking_budget() {
    let cases: [(&str, i64); 5] = [
        ("low", 2048),
        ("medium", 8192),
        ("high", 16384),
        ("xhigh", 24576),
        ("ultra", 24576),
    ];
    for (effort, want) in cases {
        assert_eq!(
            effort_to_thinking_budget(effort),
            want,
            "effort={effort} budget mismatch"
        );
    }
    assert_eq!(effort_to_thinking_budget("none"), 0);
    assert_eq!(effort_to_thinking_budget(""), 0);

    let body = map_from(json!({
        "model": "gpt-5-codex",
        "input": "hi",
        "reasoning": {"effort": "high"}
    }));
    let (out, _reg) = responses_to_anthropic(&body).unwrap_or_else(|e| panic!("err: {e}"));
    let th = m_obj(&out, "thinking");
    assert_eq!(obj_str(Some(th), "type"), "enabled");
    assert_eq!(
        i64_of(th, "budget_tokens"),
        16000,
        "budget clamped to max_tokens/2"
    );
}

// Go TestResponsesToAnthropicThinkStyleOverride (responses_test.go:210-273).
#[test]
fn test_responses_to_anthropic_think_style_override() {
    fn mk(model: &str, effort: &str) -> Map<String, Value> {
        map_from(json!({
            "model": model,
            "input": "hi",
            "reasoning": {"effort": effort}
        }))
    }

    // auto: claude-fable-5 in adaptive table -> adaptive + effort high.
    let (out, _, _) = responses_to_anthropic_triple(
        &mk("claude-fable-5", "high"),
        None,
        None,
        "",
        false,
        true,
        false,
    )
    .unwrap_or_else(|e| panic!("auto err: {e}"));
    let th = m_obj(&out, "thinking");
    assert_eq!(obj_str(Some(th), "type"), "adaptive");
    assert_eq!(
        obj_str(Some(m_obj(&out, "output_config")), "effort"),
        "high"
    );

    // budget forced on adaptive-table alias -> enabled + 16000 capped, no output_config.
    let (out, _, _) = responses_to_anthropic_triple(
        &mk("claude-fable-5", "high"),
        None,
        None,
        "budget",
        false,
        true,
        false,
    )
    .unwrap_or_else(|e| panic!("budget err: {e}"));
    let th = m_obj(&out, "thinking");
    assert_eq!(obj_str(Some(th), "type"), "enabled");
    assert_eq!(i64_of(th, "budget_tokens"), 16000);
    assert!(
        out.get("output_config").map_or(true, |v| v.is_null()),
        "budget path must not set output_config: {:?}",
        out.get("output_config")
    );

    // adaptive forced on non-table model -> adaptive + high.
    let (out, _, _) = responses_to_anthropic_triple(
        &mk("gpt-5-codex", "high"),
        None,
        None,
        "adaptive",
        false,
        true,
        false,
    )
    .unwrap_or_else(|e| panic!("adaptive err: {e}"));
    let th = m_obj(&out, "thinking");
    assert_eq!(obj_str(Some(th), "type"), "adaptive");
    assert_eq!(
        obj_str(Some(m_obj(&out, "output_config")), "effort"),
        "high"
    );

    // forced adaptive + explicit off -> disabled.
    let (out, _, _) = responses_to_anthropic_triple(
        &mk("gpt-5-codex", "none"),
        None,
        None,
        "adaptive",
        false,
        true,
        false,
    )
    .unwrap_or_else(|e| panic!("adaptive none err: {e}"));
    assert_eq!(obj_str(Some(m_obj(&out, "thinking")), "type"), "disabled");

    // forced budget + explicit off -> disabled.
    let (out, _, _) = responses_to_anthropic_triple(
        &mk("claude-fable-5", "none"),
        None,
        None,
        "budget",
        false,
        true,
        false,
    )
    .unwrap_or_else(|e| panic!("budget none err: {e}"));
    assert_eq!(obj_str(Some(m_obj(&out, "thinking")), "type"), "disabled");
}

// Go TestResponsesThinkMode subtests (responses_test.go:274-296).
// Subtest: TestResponsesThinkMode/无_reasoning_字段 (Go name "无 reasoning 字段").
#[test]
fn test_responses_think_mode_no_reasoning_field() {
    let body = map_from(json!({"model": "m"}));
    assert_eq!(responses_think_mode(&body), "");
}

// Subtest: TestResponsesThinkMode/reasoning_非对象 (Go name "reasoning 非对象").
#[test]
fn test_responses_think_mode_reasoning_not_object() {
    let body = map_from(json!({"reasoning": "high"}));
    assert_eq!(responses_think_mode(&body), "");
}

// Subtest: TestResponsesThinkMode/无_effort (Go name "无 effort").
#[test]
fn test_responses_think_mode_no_effort() {
    let body = map_from(json!({"reasoning": {"summary": "auto"}}));
    assert_eq!(responses_think_mode(&body), "");
}

// Subtest: TestResponsesThinkMode/effort_high (Go name "effort high").
#[test]
fn test_responses_think_mode_effort_high() {
    let body = map_from(json!({"reasoning": {"effort": "high"}}));
    assert_eq!(responses_think_mode(&body), "high");
}

// Subtest: TestResponsesThinkMode/effort_minimal (Go name "effort minimal").
#[test]
fn test_responses_think_mode_effort_minimal() {
    let body = map_from(json!({"reasoning": {"effort": "minimal"}}));
    assert_eq!(responses_think_mode(&body), "minimal");
}

// Subtest: TestResponsesThinkMode/effort_none_归并为关 (Go name "effort none 归并为关").
#[test]
fn test_responses_think_mode_effort_none_merges_to_off() {
    let body = map_from(json!({"reasoning": {"effort": "none"}}));
    assert_eq!(responses_think_mode(&body), "关");
}

// Subtest: TestResponsesThinkMode/effort_OFF_大小写不敏感 (Go name "effort OFF 大小写不敏感").
#[test]
fn test_responses_think_mode_effort_off_case_insensitive() {
    let body = map_from(json!({"reasoning": {"effort": "OFF"}}));
    assert_eq!(responses_think_mode(&body), "关");
}

// Go TestResponsesToAnthropicToolChoiceAndTools (responses_test.go:297-337).
#[test]
fn test_responses_to_anthropic_tool_choice_and_tools() {
    let body = map_from(json!({
        "model": "gpt-5-codex",
        "input": "hi",
        "tools": [
            {
                "type": "function",
                "name": "get_weather",
                "description": "查天气",
                "parameters": {"type": "object", "properties": {}}
            },
            {"type": "web_search"}
        ],
        "tool_choice": "required",
        "parallel_tool_calls": false
    }));
    let (out, _reg) = responses_to_anthropic(&body).unwrap_or_else(|e| panic!("err: {e}"));
    let tools = m_arr(&out, "tools");
    assert_eq!(tools.len(), 2, "tools len={} want 2", tools.len());
    let t0 = map_obj(&tools[0]);
    assert_eq!(obj_str(Some(t0), "name"), "get_weather");
    assert!(t0.get("input_schema").and_then(|v| v.as_object()).is_some());
    let t1 = map_obj(&tools[1]);
    assert_eq!(obj_str(Some(t1), "type"), "web_search_20250305");
    assert_eq!(obj_str(Some(t1), "name"), "web_search");
    let tc = m_obj(&out, "tool_choice");
    assert_eq!(obj_str(Some(tc), "type"), "any");
    assert_eq!(
        tc.get("disable_parallel_tool_use")
            .and_then(|v| v.as_bool()),
        Some(true),
        "parallel_tool_calls=false sets disable_parallel_tool_use"
    );
}

// Go TestThinkingEnvelopeRoundTrip (responses_test.go:338-363).
#[test]
fn test_thinking_envelope_round_trip() {
    let blk = map_from(json!({
        "type": "thinking",
        "thinking": "先想一想",
        "signature": "sig_abc"
    }));
    let enc = encode_thinking_envelope(&blk);
    assert!(
        !enc.contains("p429") && !enc.contains("proxy429") && !enc.contains(':'),
        "enc={enc:?} must be opaque base64url without proxy fingerprint"
    );
    let legacy_enc = format!("{}{}", ti::THINKING_ENVELOPE_PREFIX, enc);
    assert_eq!(
        decode_thinking_envelope(&legacy_enc).expect("legacy prefix decode"),
        decode_thinking_envelope(&enc).expect("bare decode"),
        "legacy prefixed and bare envelopes must decode to the same block"
    );
    let dec = decode_thinking_envelope(&enc).expect("decode thinking envelope");
    assert_eq!(obj_str(Some(&dec), "thinking"), "先想一想");
    assert_eq!(obj_str(Some(&dec), "signature"), "sig_abc");

    let unsigned = map_from(json!({"type": "thinking", "thinking": "x"}));
    assert_eq!(encode_thinking_envelope(&unsigned), "");
    assert!(decode_thinking_envelope("ccswitch-openai-reasoning-v1:aaaa").is_none());
}

// Go TestAnthropicToResponsesObject (responses_test.go:364-412).
#[test]
fn test_anthropic_to_responses_object() {
    let msg = map_from(json!({
        "id": "msg_1",
        "model": "deepseek-v4-flash",
        "stop_reason": "end_turn",
        "content": [
            {"type": "thinking", "thinking": "想", "signature": "sig"},
            {"type": "text", "text": "答案"},
            {"type": "tool_use", "id": "toolu_1", "name": "get_weather",
             "input": {"city": "北京"}}
        ],
        "usage": {
            "input_tokens": 77, "output_tokens": 9, "cache_read_input_tokens": 11
        }
    }));
    let out = anthropic_to_responses_object_opt(&msg, "gpt-5-codex", None, None, false);
    assert_eq!(obj_str(Some(&out), "id"), "resp_ba7729de6f1631f6010b5cd0");
    assert_eq!(obj_str(Some(&out), "object"), "response");
    assert_eq!(obj_str(Some(&out), "status"), "completed");
    assert_eq!(obj_str(Some(&out), "model"), "gpt-5-codex");
    let output = m_arr(&out, "output");
    assert_eq!(
        output.len(),
        3,
        "output len={} want 3: {output:?}",
        output.len()
    );
    let rs = map_obj(&output[0]);
    assert_eq!(obj_str(Some(rs), "type"), "reasoning");
    let rs_id = obj_str(Some(rs), "id");
    assert!(
        rs_id.starts_with("rs_")
            && rs_id.len() == 27
            && rs_id[3..].bytes().all(|b| b.is_ascii_hexdigit()),
        "reasoning item id must be clean rs_<hex24>: {rs_id}"
    );
    assert!(!obj_str(Some(rs), "encrypted_content").is_empty());
    assert!(
        decode_thinking_envelope(obj_str(Some(rs), "encrypted_content")).is_some(),
        "reasoning.encrypted_content must decode to thinking block"
    );
    let fc = map_obj(&output[2]);
    assert_eq!(obj_str(Some(fc), "type"), "function_call");
    assert_eq!(
        obj_str(Some(fc), "call_id"),
        "call_36ecaf6f45555cc89a73f2c3"
    );
    let fc_id = obj_str(Some(fc), "id");
    assert!(
        fc_id.starts_with("fc_")
            && fc_id.len() == 27
            && fc_id[3..].bytes().all(|b| b.is_ascii_hexdigit()),
        "function_call item id must be clean fc_<hex24>: {fc_id}"
    );
    let args: Value = serde_json::from_str(obj_str(Some(fc), "arguments")).expect("arguments JSON");
    assert_eq!(args["city"], json!("北京"));
    let usage = m_obj(&out, "usage");
    assert_eq!(i64_of(usage, "input_tokens"), 88, "input 77+11 cache");
    assert_eq!(i64_of(usage, "output_tokens"), 9);
    assert_eq!(
        i64_of(m_obj(usage, "input_tokens_details"), "cached_tokens"),
        11
    );
}

// Go TestAnthToRespStreamAllBlocks (responses_test.go:440-518).
#[test]
fn test_anth_to_resp_stream_all_blocks() {
    let events: Arc<parking_lot::Mutex<Vec<String>>> =
        Arc::new(parking_lot::Mutex::new(Vec::new()));
    let cb = ti::vec_emit_cb(events.clone());
    let mut conv = ti::new_anth_to_resp_stream(Some(cb), "gpt-5-codex", None);
    support::feed_sse_to_conv(&mut conv, &support::test_sse_all_blocks());

    assert!(conv.completed, "流未完成");
    let joined = events.lock().join("");
    for want in [
        "event: response.created",
        "event: response.in_progress",
        "event: response.output_item.added",
        "event: response.reasoning_summary_text.delta",
        "event: response.function_call_arguments.delta",
        "event: response.output_text.delta",
        "event: response.completed",
    ] {
        assert!(joined.contains(want), "事件流缺 {want}");
    }
    assert!(
        joined.find("response.created").unwrap()
            <= joined.find("response.output_item.added").unwrap(),
        "response.created must not come after response.output_item.added"
    );

    let final_obj = conv.build_final_response();
    let output = m_arr(&final_obj, "output");
    assert_eq!(
        output.len(),
        5,
        "output 数={} want 5: {output:?}",
        output.len()
    );

    let rs = map_obj(&output[0]);
    let dec = decode_thinking_envelope(obj_str(Some(rs), "encrypted_content"));
    assert!(
        dec.as_ref()
            .is_some_and(|d| obj_str(Some(d), "signature") == "sig_abc"),
        "reasoning envelope must restore signature sig_abc: {dec:?}"
    );

    let mut ws_actions: Vec<&Map<String, Value>> = Vec::new();
    for it in output {
        if str_at(it, "type") == "web_search_call" {
            ws_actions.push(obj_val(it, "action"));
        }
    }
    assert_eq!(ws_actions.len(), 2, "web_search_call count: {ws_actions:?}");
    assert_eq!(obj_str(Some(ws_actions[0]), "query"), "测试查询");
    assert_eq!(
        ws_actions[1]
            .get("sources")
            .and_then(|v| v.as_array())
            .map_or(0, |a| a.len()),
        1,
        "search result action sources: {ws_actions:?}"
    );

    let mut fc_item: Option<&Map<String, Value>> = None;
    for it in output {
        if str_at(it, "type") == "function_call" {
            fc_item = Some(map_obj(it));
        }
    }
    let fc_item = fc_item.expect("缺 function_call 项");
    let args: Value = serde_json::from_str(obj_str(Some(fc_item), "arguments")).expect("arguments");
    assert_eq!(args["city"], json!("北京"));

    let usage = m_obj(&final_obj, "usage");
    assert_eq!(i64_of(usage, "input_tokens"), 88);
    assert_eq!(i64_of(usage, "output_tokens"), 9);
    assert_eq!(obj_str(Some(&final_obj), "status"), "completed");
}

// Go TestAnthToRespStreamDropsEmptySearchTriplet (responses_test.go:563-594).
#[test]
fn test_anth_to_resp_stream_drops_empty_search_triplet() {
    let events: Arc<parking_lot::Mutex<Vec<String>>> =
        Arc::new(parking_lot::Mutex::new(Vec::new()));
    let cb = ti::vec_emit_cb(events.clone());
    let mut conv = ti::new_anth_to_resp_stream(Some(cb), "k3-256k", None);
    support::feed_sse_to_conv(&mut conv, &support::test_sse_empty_search_triplet());
    assert!(conv.completed, "流未完成");

    let joined = events.lock().join("");
    assert!(
        !joined.contains("Search results for query"),
        "preamble leaked"
    );
    assert!(
        !joined.contains("web_search_call"),
        "empty search call leaked"
    );
    assert!(joined.contains("答案"), "body text preserved: {joined}");

    let final_obj = conv.build_final_response();
    let output = m_arr(&final_obj, "output");
    assert_eq!(output.len(), 2, "output count: {output:?}");
    assert_eq!(str_at(&output[0], "type"), "reasoning");
    let msg = map_obj(&output[1]);
    assert_eq!(obj_str(Some(msg), "type"), "message");
    assert_eq!(obj_str(Some(msg_block0(msg)), "text"), "答案");
}

#[allow(dead_code)]
fn build_preamble_fragment_sse(msg_id: &str, fragments: &[&str]) -> String {
    let mut sse = format!(
        "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"{msg_id}\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"k3-256k\",\"content\":[],\"stop_reason\":null,\"usage\":{{\"input_tokens\":10,\"output_tokens\":0}}}}}}\n\n"
    );
    sse.push_str(
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    );
    for d in fragments {
        let b = to_go_json_vec(&json!({"type": "text_delta", "text": d}));
        let b_str = String::from_utf8(b).expect("utf8 json");
        sse.push_str("event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":");
        sse.push_str(&b_str);
        sse.push_str("}\n\n");
    }
    sse.push_str(concat!(
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    ));
    sse
}

// Go TestAnthToRespStreamStripsRepeatedPreamble (responses_test.go:602-655).
#[test]
fn test_anth_to_resp_stream_strips_repeated_preamble() {
    let sse = build_preamble_fragment_sse(
        "msg_k4",
        &[
            "Search",
            " results",
            " for",
            " query",
            ":",
            " Search",
            " results",
            " for",
            " query",
            ":",
            " ",
            "我",
            "确认一下",
        ],
    );
    let events: Arc<parking_lot::Mutex<Vec<String>>> =
        Arc::new(parking_lot::Mutex::new(Vec::new()));
    let cb = ti::vec_emit_cb(events.clone());
    let mut conv = ti::new_anth_to_resp_stream(Some(cb), "k3-256k", None);
    support::feed_sse_to_conv(&mut conv, &sse);
    assert!(conv.completed, "流未完成");

    let mut deltas = String::new();
    for ev in events.lock().iter() {
        for line in ev.split('\n') {
            if !line.starts_with("data: ") || !line.contains("output_text.delta") {
                continue;
            }
            let payload = line.strip_prefix("data: ").expect("data prefix");
            if let Some(m) = parse_go_value(payload.as_bytes()).and_then(|v| v.as_object().cloned())
            {
                deltas.push_str(obj_str(Some(&m), "delta"));
            }
        }
    }
    assert_eq!(
        deltas, "我确认一下",
        "delta concat must drop repeated preambles"
    );

    let final_obj = conv.build_final_response();
    let output = m_arr(&final_obj, "output");
    assert_eq!(output.len(), 1, "output count: {output:?}");
    let msg = map_obj(&output[0]);
    assert_eq!(obj_str(Some(msg_block0(msg)), "text"), "我确认一下");
}

// Go TestAnthToRespStreamDropsSearchQueryEcho (responses_test.go:656-690).
#[test]
fn test_anth_to_resp_stream_drops_search_query_echo() {
    let sse = build_preamble_fragment_sse(
        "msg_k5",
        &[
            "Search", " results", " for", " query", ": ", "广州", " 天气",
        ],
    );
    let events: Arc<parking_lot::Mutex<Vec<String>>> =
        Arc::new(parking_lot::Mutex::new(Vec::new()));
    let cb = ti::vec_emit_cb(events.clone());
    let mut conv = ti::new_anth_to_resp_stream(Some(cb), "k3-256k", None);
    support::feed_sse_to_conv(&mut conv, &sse);
    assert!(conv.completed, "流未完成");

    let joined = events.lock().join("");
    assert!(
        !joined.contains("Search results for query") && !joined.contains("广州"),
        "query echo line must be fully deleted: {joined}"
    );
    assert!(
        !joined.contains("output_text"),
        "pure echo block emits no output_text"
    );
    let final_obj = conv.build_final_response();
    assert_eq!(
        m_arr(&final_obj, "output").len(),
        0,
        "pure echo block yields 0 outputs"
    );
}

// Go TestAnthropicToResponsesObjectDropsEmptySearch (responses_test.go:693-715).
#[test]
fn test_anthropic_to_responses_object_drops_empty_search() {
    let msg = map_from(json!({
        "id": "msg_k2", "model": "k3-256k", "stop_reason": "end_turn",
        "content": [
            {"type": "text", "text": "Search results for query: "},
            {"type": "server_tool_use", "name": "web_search"},
            {"type": "web_search_tool_result", "content": []},
            {"type": "text", "text": "正文"}
        ],
        "usage": {"input_tokens": 1, "output_tokens": 1}
    }));
    let out = anthropic_to_responses_object_opt(&msg, "k3-256k", None, None, false);
    let output = m_arr(&out, "output");
    assert_eq!(output.len(), 1, "empty-search triple dropped: {output:?}");
    let m = map_obj(&output[0]);
    assert_eq!(obj_str(Some(m), "type"), "message");
    assert_eq!(obj_str(Some(msg_block0(m)), "text"), "正文");
}

// Go TestAnthropicToResponsesObjectKeepsRealSearch (responses_test.go:718-752).
#[test]
fn test_anthropic_to_responses_object_keeps_real_search() {
    let msg = map_from(json!({
        "id": "msg_k3", "model": "k3-256k", "stop_reason": "end_turn",
        "content": [
            {"type": "text", "text": "Search results for query: pandas 版本"},
            {"type": "server_tool_use", "id": "srvtoolu_r", "name": "web_search",
             "input": {"query": "pandas 版本"}},
            {"type": "web_search_tool_result", "tool_use_id": "srvtoolu_r",
             "content": [{"type": "web_search_result", "title": "pypi", "url": "https://pypi.org/p/pandas"}]},
            {"type": "text", "text": "答案"}
        ],
        "usage": {"input_tokens": 1, "output_tokens": 1}
    }));
    let out = anthropic_to_responses_object_opt(&msg, "k3-256k", None, None, false);
    let output = m_arr(&out, "output");
    assert_eq!(output.len(), 3, "real search output count: {output:?}");
    let b = to_go_json_string(output);
    assert!(
        !b.contains("Search results for query"),
        "query echo line must not appear in output: {b}"
    );
    let call = map_obj(&output[0]);
    assert_eq!(obj_str(Some(m_obj(call, "action")), "query"), "pandas 版本");
    let src = map_obj(&output[1]);
    assert_eq!(m_arr(m_obj(src, "action"), "sources").len(), 1);
    let m = map_obj(&output[2]);
    assert_eq!(obj_str(Some(msg_block0(m)), "text"), "答案");
}

// Go TestStripRepeatedPreamble (responses_test.go:756-775).
#[test]
fn test_strip_repeated_preamble() {
    let m = "Search results for query: ";
    let cases: Vec<(String, String)> = vec![
        ("".into(), "".into()),
        ("正文".into(), "正文".into()),
        (m.into(), m.into()),
        (format!("{m}广州 天气"), format!("{m}广州 天气")),
        (format!("{m}{m}"), "".into()),
        (format!("{m}{m}我确认一下"), "我确认一下".into()),
        (format!("{m}{m}{m}我确认一下"), "我确认一下".into()),
    ];
    for (input, want) in cases {
        assert_eq!(ti::strip_repeated_preamble(&input), want, "input={input:?}");
    }
}

// Go TestStripSearchQueryEcho (responses_test.go:776-799).
#[test]
fn test_strip_search_query_echo() {
    let m = "Search results for query: ";
    let cases: Vec<(String, String)> = vec![
        ("".into(), "".into()),
        ("正文".into(), "正文".into()),
        ("a\n\nb".into(), "a\n\nb".into()),
        (m.into(), "".into()),
        (m.trim().to_string(), "".into()),
        (format!("{m}广州 天气"), "".into()),
        (format!("{m}广州 天气\n正文"), "正文".into()),
        (format!("{m}广州 天气\n\n\n正文"), "正文".into()),
        (format!("前文\n{m}广州\n后文"), "前文\n后文".into()),
        (format!("{m}{m}我确认一下"), "我确认一下".into()),
        (format!("{m}{m}{m}我确认一下"), "我确认一下".into()),
    ];
    for (input, want) in cases {
        assert_eq!(strip_search_query_echo(&input), want, "input={input:?}");
    }
}

// Go TestConvertInputDropsSearchQueryEcho (responses_test.go:800-838).
#[test]
fn test_convert_input_drops_search_query_echo() {
    let m = "Search results for query: ";
    let echo_only = format!("{m}广州 天气");
    let echo_with_body = format!("{m}广州 天气\n今天广州晴，25°C");
    let items = vec![
        json!({"type": "message", "role": "user", "content": "广州天气如何"}),
        json!({"type": "message", "role": "assistant", "content": [
            {"type": "output_text", "text": echo_only}
        ]}),
        json!({"type": "web_search_call", "id": "ws_1", "status": "completed"}),
        json!({"type": "message", "role": "assistant", "content": [
            {"type": "output_text", "text": echo_with_body}
        ]}),
        json!({"type": "message", "role": "user", "content": "详细说说"}),
    ];
    let reg = build_tool_registry(&[]);
    let msgs = convert_input_to_messages(&items, &reg, None, None)
        .unwrap_or_else(|e| panic!("convertInputToMessages: {e}"));
    let b = to_go_json_string(&msgs);
    assert!(
        !b.contains("Search results for query"),
        "echo lines deleted: {b}"
    );
    assert!(
        !b.contains("web_search"),
        "empty web_search structure dropped: {b}"
    );
    assert_eq!(msgs.len(), 3, "messages count: {b}");
    assert_eq!(
        obj_str(Some(msg_block0(&msgs[1])), "text"),
        "今天广州晴，25°C"
    );
}

// Go TestConvertInputKeepsNonEmptySearch (responses_test.go:839-895).
#[test]
fn test_convert_input_keeps_non_empty_search() {
    let items = vec![
        json!({"type": "message", "role": "user", "content": "查下 pandas 版本"}),
        json!({"type": "web_search_call", "id": "ws_1", "status": "completed",
        "action": {"type": "search", "query": "pandas 最新版本",
                   "sources": [
                       {"type": "url", "url": "https://pandas.pydata.org"},
                       {"type": "url"}
                   ]}}),
        json!({"type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search",
               "input": {"query": "广州天气"}}),
        json!({"type": "server_tool_use", "id": "srvtoolu_2", "name": "web_search"}),
        json!({"type": "web_search_tool_result", "tool_use_id": "srvtoolu_1",
               "content": [{"type": "web_search_result", "url": "https://a.cn"}]}),
        json!({"type": "web_search_tool_result", "tool_use_id": "srvtoolu_2"}),
        json!({"type": "message", "role": "assistant", "content": "pandas 2.3"}),
    ];
    let reg = build_tool_registry(&[]);
    let msgs = convert_input_to_messages(&items, &reg, None, None)
        .unwrap_or_else(|e| panic!("convertInputToMessages: {e}"));
    let b = to_go_json_string(&msgs);
    assert!(
        !b.contains("srvtoolu_2"),
        "empty server search blocks deleted: {b}"
    );
    assert!(
        !b.contains("ws_1"),
        "web_search_call item not replayed: {b}"
    );
    assert_eq!(msgs.len(), 2, "messages count: {b}");

    let content = m_arr(&msgs[1], "content");
    let want_types = ["server_tool_use", "web_search_tool_result", "text"];
    assert_eq!(
        content.len(),
        want_types.len(),
        "assistant block count: {b}"
    );
    for (i, wt) in want_types.iter().enumerate() {
        assert_eq!(
            obj_str(Some(map_obj(&content[i])), "type"),
            *wt,
            "block[{i}].type"
        );
    }
    let stu = map_obj(&content[0]);
    assert_eq!(obj_str(Some(m_obj(stu, "input")), "query"), "广州天气");
    assert_eq!(obj_str(Some(stu), "id"), "srvtoolu_1");
    let wstr = map_obj(&content[1]);
    assert_eq!(obj_str(Some(wstr), "tool_use_id"), "srvtoolu_1");
}

// Go TestConvertInputMediaFallback (responses_test.go:896-934).
#[test]
fn test_convert_input_media_fallback() {
    let items = vec![
        json!({"type": "input_image", "image_url": "data:image/png;base64,iVBORw0KGgo="}),
        json!({"type": "input_file", "filename": "a.pdf", "file_data": "data:application/pdf;base64,JVBERi0="}),
        json!({"type": "message", "role": "user", "content": [
            {"type": "input_image", "image_url": "blob:https://app/x-y"},
            {"type": "input_file", "file_id": "file-abc123"}
        ]}),
    ];
    let reg = build_tool_registry(&[]);
    let msgs = convert_input_to_messages(&items, &reg, None, None)
        .unwrap_or_else(|e| panic!("convertInputToMessages: {e}"));
    let s = to_go_json_string(&msgs);
    for want in [
        "\"image\"",
        "iVBORw0KGgo=",
        "\"document\"",
        "JVBERi0=",
        "blob:https://app/x-y",
        "file-abc123",
    ] {
        assert!(s.contains(want), "missing {want} in converted JSON: {s}");
    }
    assert_eq!(
        msgs.len(),
        1,
        "all media parts merge into one user message: {s}"
    );
    assert_eq!(
        m_arr(&msgs[0], "content").len(),
        4,
        "image + document + 2 text fallbacks"
    );
}

// Go TestTranslatingWriterNonStream (responses_test.go:935-960).
#[test]
fn test_translating_writer_non_stream() {
    let mut tw = TranslatingWriter::new(false, "gpt-5-codex", None);
    tw.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    tw.set_status(200);
    tw.write(support::test_sse_all_blocks().as_bytes());
    tw.finish();

    assert_eq!(tw.sink().status, 200, "recorder HTTP status");
    assert_eq!(
        tw.sink().header("Content-Type").as_deref(),
        Some("application/json")
    );
    let m: Value = serde_json::from_slice(&tw.sink().body).expect("响应不是 JSON");
    assert_eq!(m["object"], json!("response"));
    assert_eq!(m["status"], json!("completed"));
    assert_eq!(val_arr(&m, "output").len(), 5, "output count");
}

// Go TestTranslatingWriterStreamSplitWrite (responses_test.go:962-990).
#[test]
fn test_translating_writer_stream_split_write() {
    let mut tw = TranslatingWriter::new(true, "gpt-5-codex", None);
    tw.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    tw.set_status(200);
    let full = support::test_sse_all_blocks();
    let bytes = full.as_bytes();
    let mid = bytes.len() / 2;
    // Byte-index halves match Go full[:mid] / full[mid:] without &str char-boundary slicing.
    tw.write(&bytes[..mid]);
    tw.write(&bytes[mid.min(bytes.len())..]);
    tw.finish();

    let body = tw.rec_body_string();
    assert!(
        body.contains("event: response.created") && body.contains("event: response.completed"),
        "流式输出缺 created/completed 事件: {body}"
    );
    assert!(
        body.contains("response.output_text.delta"),
        "流式输出缺 output_text.delta"
    );
    assert_eq!(tw.rec_header("Content-Type"), "text/event-stream");
}

async fn tcp_reaches(addr: SocketAddr) -> bool {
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

async fn wait_tcp_state(addr: SocketAddr, want_open: bool, budget: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        if tcp_reaches(addr).await == want_open {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn http_get_responses(client: &reqwest::Client, addr: SocketAddr) -> bool {
    let url = format!("http://{addr}/responses");
    match tokio::time::timeout(Duration::from_millis(700), client.get(url).send()).await {
        Ok(Ok(resp)) => {
            let _ = resp.bytes().await;
            true
        }
        _ => false,
    }
}

fn free_loopback_addr_string_except(other: &str) -> String {
    for _ in 0..32 {
        let s = std::net::TcpListener::bind("127.0.0.1:0")
            .expect("bind 127.0.0.1:0")
            .local_addr()
            .expect("local addr")
            .to_string();
        if s != other {
            return s;
        }
    }
    panic!("could not allocate distinct ephemeral loopback port");
}

// Go TestReconcileResponsesServer (responses_test.go:994-1038).
// Per-test TranslateState replaces Go global config.Store(&config.Config{}) (API_SURFACE.md parallel-safety rules).
#[tokio::test]
async fn test_reconcile_responses_server() {
    let state = support::test_translate_state();
    let next = mock_next(MockNextReply::bytes(200, "", Vec::new()));
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .expect("reqwest client");

    let addr = free_loopback_addr_string_except("");
    let b1 = state
        .reconcile_responses_server(&addr, next.clone())
        .expect("reconcile addr1")
        .expect("listener enabled");
    assert_eq!(b1.to_string(), addr);
    assert_eq!(state.responses_bound_addr(), Some(b1));
    assert!(
        wait_tcp_state(b1, true, Duration::from_secs(2)).await,
        "监听口未起来"
    );
    assert!(
        http_get_responses(&client, b1).await,
        "HTTP GET on initial listener"
    );

    // Same address reconcile is idempotent and keeps serving.
    let b1_again = state
        .reconcile_responses_server(&addr, next.clone())
        .expect("re-reconcile same addr")
        .expect("still enabled");
    assert_eq!(b1_again, b1, "same-address reconcile keeps bound addr");
    assert_eq!(state.responses_bound_addr(), Some(b1));
    assert!(
        tcp_reaches(b1).await,
        "same-address reconcile did not drop listener"
    );
    assert!(
        http_get_responses(&client, b1).await,
        "同地址 reconcile 后监听丢了"
    );

    // Changed address closes old listener and opens new one.
    let addr2 = free_loopback_addr_string_except(&addr);
    let b2 = state
        .reconcile_responses_server(&addr2, next.clone())
        .expect("reconcile addr2")
        .expect("listener enabled");
    assert_eq!(b2.to_string(), addr2);
    assert_eq!(state.responses_bound_addr(), Some(b2));
    assert!(
        wait_tcp_state(b1, false, Duration::from_secs(2)).await,
        "旧地址应已关闭"
    );
    assert!(
        !http_get_responses(&client, b1).await,
        "old address HTTP closed"
    );
    assert!(
        wait_tcp_state(b2, true, Duration::from_secs(2)).await,
        "新地址未起来"
    );
    assert!(
        http_get_responses(&client, b2).await,
        "new address HTTP serves"
    );

    // Disabled closes listener and clears bound address.
    let off = state
        .reconcile_responses_server("", next.clone())
        .expect("disable listener");
    assert_eq!(off, None);
    assert_eq!(state.responses_bound_addr(), None);
    assert!(
        wait_tcp_state(b2, false, Duration::from_secs(2)).await,
        "停用后地址应已关闭"
    );
    assert!(
        !http_get_responses(&client, b2).await,
        "disabled address HTTP closed"
    );

    // Deferred cleanup equivalent: disabling again is a no-op.
    assert_eq!(state.reconcile_responses_server("", next).unwrap(), None);
}

#[allow(dead_code)]
fn assert_anthropic_search_evidence_case(content: &str, want_used: bool, want_sources: usize) {
    let raw = format!("{{\"content\":{content}}}");
    let v: Value = serde_json::from_str(&raw).expect("fixture: valid JSON");
    let msg = map_obj(&v);
    let (used, sources) = ti::anthropic_search_evidence(msg);
    assert_eq!(used, want_used, "evidence used flag for content {content}");
    assert_eq!(
        sources, want_sources,
        "evidence source count for content {content}"
    );
}

// Go TestAnthropicSearchEvidence subtests (search_guard_evidence_test.go:11-38).
// Subtest: TestAnthropicSearchEvidence/empty_result (Go name "empty result").
#[test]
fn test_anthropic_search_evidence_empty_result() {
    assert_anthropic_search_evidence_case(
        r#"[{"type":"web_search_tool_result","content":[]}]"#,
        true,
        0,
    );
}

// Subtest: TestAnthropicSearchEvidence/one_source (Go name "one source").
#[test]
fn test_anthropic_search_evidence_one_source() {
    assert_anthropic_search_evidence_case(
        r#"[{"type":"web_search_tool_result","content":[{"url":"https://a.example"}]}]"#,
        true,
        1,
    );
}

// Subtest: TestAnthropicSearchEvidence/two_sources_one_blank (Go name "two sources one blank").
#[test]
fn test_anthropic_search_evidence_two_sources_one_blank() {
    assert_anthropic_search_evidence_case(
        r#"[{"type":"web_search_tool_result","content":[{"url":"https://a.example"},{"url":"https://b.example"},{"url":""}]}]"#,
        true,
        2,
    );
}

// Subtest: TestAnthropicSearchEvidence/search_use_only (Go name "search use only").
#[test]
fn test_anthropic_search_evidence_search_use_only() {
    assert_anthropic_search_evidence_case(
        r#"[{"type":"server_tool_use","name":"web_search","input":{"query":"q"}}]"#,
        true,
        0,
    );
}

// Subtest: TestAnthropicSearchEvidence/other_server_tool (Go name "other server tool").
#[test]
fn test_anthropic_search_evidence_other_server_tool() {
    assert_anthropic_search_evidence_case(
        r#"[{"type":"server_tool_use","name":"code_execution","input":{}}]"#,
        false,
        0,
    );
}

// Subtest: TestAnthropicSearchEvidence/plain_text (Go name "plain text").
#[test]
fn test_anthropic_search_evidence_plain_text() {
    assert_anthropic_search_evidence_case(r#"[{"type":"text","text":"no search here"}]"#, false, 0);
}

// Subtest: TestAnthropicSearchEvidence/null_content (Go name "null content").
#[test]
fn test_anthropic_search_evidence_null_content() {
    assert_anthropic_search_evidence_case("null", false, 0);
}

// Go TestEmptySearchRequiresBothHalves (search_guard_evidence_test.go:42-59).
#[test]
fn test_empty_search_requires_both_halves() {
    let cases: [(&str, bool, usize, bool); 3] = [
        ("search ran and found nothing", true, 0, true),
        ("search ran and found something", true, 1, false),
        ("no search at all", false, 0, false),
    ];
    for (name, used, sources, want) in cases {
        let s = ti::anth_to_resp_stream_with_fields(used, sources);
        assert_eq!(s.empty_search(), want, "{name}: emptySearch() mismatch");
    }
}
