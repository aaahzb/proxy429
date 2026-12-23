//! Shared harness, mock `NextHandler` builders, SSE/JSON parsers, fixtures, and state rigs
//! for `p429-translate` integration tests (`mod support;`).
//!
//! All items are `pub` and parallel-safe: no global mutable state, no env mutation, no fixed ports.

#![allow(dead_code, unused_imports)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method};
use parking_lot::Mutex;
use serde_json::{json, Map, Value};

use p429_config::{parse_config, Config, ConfigState};
use p429_pipeline::{NextHandler, ProxyError, ProxyRequest, ProxyResponse};
use p429_platform::PlatformState;
use p429_translate::{build_tool_registry, ToolRegistry, TranslateState};

pub use p429_testkit::{
    b64_decode, b64_encode, parse_sse_events, sse_event,
    test_sse_all_blocks as testkit_sse_all_blocks,
};
pub use p429_translate::t_reg_json;

pub type CapturedRequests = Arc<Mutex<Vec<ProxyRequest>>>;

/// Go-style JSON equality: object key sets and recursive values, arrays in order, exact strings/bools/null,
/// and numbers equal when exact `i64` or `f64` values match (`123` vs `123.0` both count equal).
pub fn json_eq_go(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Number(_), Value::Number(_)) => {
            if a == b {
                return true;
            }
            if let (Some(x), Some(y)) = (a.as_i64(), b.as_i64()) {
                return x == y;
            }
            match (a.as_f64(), b.as_f64()) {
                (Some(x), Some(y)) => x == y,
                _ => false,
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(u, v)| json_eq_go(u, v))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| json_eq_go(v, w)))
        }
        _ => false,
    }
}

/// Scripted reply for mock `NextHandler`s.
#[derive(Clone, Debug)]
pub enum MockNextReply {
    Static {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    Chunks {
        status: u16,
        headers: Vec<(String, String)>,
        chunks: Vec<(Bytes, Duration)>,
        fail_after: bool,
    },
    Error(String),
}

impl MockNextReply {
    pub fn json(body: impl Into<String>) -> Self {
        Self::bytes(200, "application/json", body.into().into_bytes())
    }

    pub fn json_status(status: u16, body: impl Into<String>) -> Self {
        Self::bytes(status, "application/json", body.into().into_bytes())
    }

    pub fn sse(body: impl Into<String>) -> Self {
        Self::bytes(200, "text/event-stream", body.into().into_bytes())
    }

    pub fn sse_status(status: u16, body: impl Into<String>) -> Self {
        Self::bytes(status, "text/event-stream", body.into().into_bytes())
    }

    pub fn bytes(status: u16, content_type: &str, body: Vec<u8>) -> Self {
        let mut headers = Vec::new();
        if !content_type.is_empty() {
            headers.push(("Content-Type".to_string(), content_type.to_string()));
        }
        Self::Static {
            status,
            headers,
            body,
        }
    }

    pub fn with_headers(
        status: u16,
        headers: Vec<(String, String)>,
        body: impl Into<Vec<u8>>,
    ) -> Self {
        Self::Static {
            status,
            headers,
            body: body.into(),
        }
    }

    pub fn sse_chunks(chunks: Vec<String>, delay: Duration) -> Self {
        Self::sse_chunks_with_headers(
            200,
            vec![("Content-Type".to_string(), "text/event-stream".to_string())],
            chunks,
            delay,
        )
    }

    pub fn sse_chunks_with_headers(
        status: u16,
        headers: Vec<(String, String)>,
        chunks: Vec<String>,
        delay: Duration,
    ) -> Self {
        Self::Chunks {
            status,
            headers,
            chunks: chunks
                .into_iter()
                .map(|s| (Bytes::from(s), delay))
                .collect(),
            fail_after: false,
        }
    }

    /// Streams the given chunks (with optional per-chunk delay), then fails the body stream once.
    pub fn sse_chunks_fail_after(chunks: Vec<String>, delay: Duration) -> Self {
        Self::Chunks {
            status: 200,
            headers: vec![("Content-Type".to_string(), "text/event-stream".to_string())],
            chunks: chunks
                .into_iter()
                .map(|s| (Bytes::from(s), delay))
                .collect(),
            fail_after: true,
        }
    }

    pub fn error(msg: impl Into<String>) -> Self {
        Self::Error(msg.into())
    }

    pub fn to_response(&self) -> Result<ProxyResponse, ProxyError> {
        match self {
            Self::Static {
                status,
                headers,
                body,
            } => {
                let mut hm = HeaderMap::new();
                for (k, v) in headers {
                    if let (Ok(n), Ok(val)) = (
                        HeaderName::from_bytes(k.as_bytes()),
                        HeaderValue::from_str(v),
                    ) {
                        hm.append(n, val);
                    }
                }
                Ok(ProxyResponse::from_parts(*status, hm, body.clone()))
            }
            Self::Chunks {
                status,
                headers,
                chunks,
                fail_after,
            } => {
                let mut hm = HeaderMap::new();
                for (k, v) in headers {
                    if let (Ok(n), Ok(val)) = (
                        HeaderName::from_bytes(k.as_bytes()),
                        HeaderValue::from_str(v),
                    ) {
                        hm.append(n, val);
                    }
                }
                let items = chunks.clone();
                let total = items.len();
                let fail = *fail_after;
                // State: (next index, total, fail_after, error_emitted, items)
                let s = futures::stream::unfold(
                    (0usize, total, fail, false, items),
                    |(idx, total, fail, err_done, items)| async move {
                        if idx < total {
                            let (bytes, delay) = items[idx].clone();
                            if delay > Duration::ZERO {
                                tokio::time::sleep(delay).await;
                            }
                            return Some((Ok(bytes), (idx + 1, total, fail, err_done, items)));
                        }
                        if fail && !err_done {
                            return Some((
                                Err(std::io::Error::new(
                                    std::io::ErrorKind::UnexpectedEof,
                                    "mock upstream body interrupted",
                                )),
                                (idx + 1, total, fail, true, items),
                            ));
                        }
                        None
                    },
                );
                Ok(ProxyResponse::stream(*status, hm, s))
            }
            Self::Error(msg) => Err(ProxyError::Message(msg.clone())),
        }
    }
}

pub fn mock_next(reply: MockNextReply) -> NextHandler {
    Arc::new(move |_req| {
        let reply = reply.clone();
        Box::pin(async move { reply.to_response() })
    })
}

pub fn mock_next_recording(reply: MockNextReply, captured: CapturedRequests) -> NextHandler {
    Arc::new(move |req: ProxyRequest| {
        let reply = reply.clone();
        let captured = captured.clone();
        Box::pin(async move {
            captured.lock().push(req);
            reply.to_response()
        })
    })
}

/// Wraps an existing `NextHandler` so every incoming request is recorded into `captured`.
pub fn recording_next(inner: NextHandler, captured: CapturedRequests) -> NextHandler {
    Arc::new(move |req: ProxyRequest| {
        let inner = inner.clone();
        let captured = captured.clone();
        Box::pin(async move {
            captured.lock().push(req.clone());
            inner(req).await
        })
    })
}

pub fn mock_next_fn<F>(f: F) -> NextHandler
where
    F: Fn(&ProxyRequest) -> MockNextReply + Send + Sync + 'static,
{
    Arc::new(move |req: ProxyRequest| {
        let reply = f(&req);
        Box::pin(async move { reply.to_response() })
    })
}

pub fn mock_next_async<F, Fut>(f: F) -> NextHandler
where
    F: Fn(ProxyRequest) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<ProxyResponse, ProxyError>> + Send + 'static,
{
    Arc::new(move |req: ProxyRequest| Box::pin(f(req)))
}

/// Returns replies in order and repeats the last reply once exhausted (empty list -> 200 `{}`).
pub fn mock_next_scripted(replies: Vec<MockNextReply>) -> (NextHandler, CapturedRequests) {
    let captured: CapturedRequests = Arc::new(Mutex::new(Vec::new()));
    let replies = Arc::new(replies);
    let idx = Arc::new(Mutex::new(0usize));
    let next: NextHandler = {
        let captured = captured.clone();
        let replies = replies.clone();
        let idx = idx.clone();
        Arc::new(move |req: ProxyRequest| {
            captured.lock().push(req);
            let reply = if replies.is_empty() {
                MockNextReply::json("{}")
            } else {
                let mut i = idx.lock();
                let pick = replies[(*i).min(replies.len() - 1)].clone();
                if *i < usize::MAX {
                    *i += 1;
                }
                pick
            };
            Box::pin(async move { reply.to_response() })
        })
    };
    (next, captured)
}

pub fn proxy_req(method: &str, path: &str, body: impl Into<Bytes>) -> ProxyRequest {
    ProxyRequest::new(
        Method::from_bytes(method.as_bytes()).expect("valid HTTP method"),
        path,
        body.into(),
    )
}

pub fn proxy_req_with_remote(
    method: &str,
    path: &str,
    remote_addr: &str,
    body: impl Into<Bytes>,
) -> ProxyRequest {
    let mut r = proxy_req(method, path, body);
    r.remote_addr = remote_addr.to_string();
    r
}

pub async fn call_next(
    next: &NextHandler,
    req: ProxyRequest,
    cap: usize,
) -> Result<(u16, HeaderMap, Vec<u8>), ProxyError> {
    p429_testkit::call_next_bytes(next, req, cap).await
}

/// Runs an in-process `NextHandler` and collects `(status, headers, body)` (64 MiB cap). Panics on `ProxyError`.
pub async fn call_next_body(next: &NextHandler, req: ProxyRequest) -> (u16, HeaderMap, Vec<u8>) {
    call_next(next, req, 64 << 20)
        .await
        .expect("NextHandler returned an error")
}

pub async fn call_next_string(next: &NextHandler, req: ProxyRequest) -> (u16, HeaderMap, String) {
    let (st, h, b) = call_next_body(next, req).await;
    (st, h, String::from_utf8_lossy(&b).into_owned())
}

pub async fn router_call(
    router: axum::Router<()>,
    req: axum::extract::Request,
) -> (u16, HeaderMap, Vec<u8>) {
    p429_testkit::oneshot_body(router, req).await
}

pub fn axum_req(
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> axum::extract::Request {
    let mut b = axum::http::Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    b.body(axum::body::Body::from(body.to_string()))
        .expect("valid axum request")
}

pub fn parse_sse(body: &str) -> Vec<(String, String)> {
    p429_testkit::parse_sse_events(body)
}

/// Returns `(event_names, decoded_data_maps)` (matches `test_internals::resp_stream_events`).
pub fn resp_stream_events(body: &str) -> (Vec<String>, Vec<Map<String, Value>>) {
    p429_translate::test_internals::resp_stream_events(body)
}

/// Returns `(decoded_chunks, saw_done)` for OpenAI chat SSE (`data: [DONE]`).
pub fn parse_chat_chunks(body: &str) -> (Vec<Map<String, Value>>, bool) {
    p429_translate::test_internals::parse_chat_chunks(body)
}

/// Returns top-level JSON object keys in source order.
pub fn top_level_keys(b: &[u8]) -> Vec<String> {
    p429_translate::test_internals::top_level_keys(b)
}

/// Asserts `sequence_number` fields are present and equal `0, 1, ..., n-1` and slice is non-empty (Go `assertSeqNumbers`).
pub fn assert_seq_numbers(datas: &[Map<String, Value>]) {
    assert!(!datas.is_empty(), "no SSE events parsed (assertSeqNumbers)");
    for (i, d) in datas.iter().enumerate() {
        assert_eq!(
            p429_jsonutil::to_int64(d.get("sequence_number").unwrap_or(&Value::Null)),
            i as i64,
            "sequence_number mismatch at index {i}: {d:?}"
        );
        assert!(
            d.get("sequence_number").is_some(),
            "missing sequence_number at {i}: {d:?}"
        );
    }
}

/// Variant matching Go `assertSeqNumbers(t, names, datas)` signature (uses `names` for panic context).
pub fn assert_seq_numbers_named(names: &[String], datas: &[Map<String, Value>]) {
    assert!(!datas.is_empty(), "no SSE events parsed (assertSeqNumbers)");
    for (i, d) in datas.iter().enumerate() {
        let name = names.get(i).map(|s| s.as_str()).unwrap_or("<no-name>");
        assert_eq!(
            d.get("sequence_number").map(p429_jsonutil::to_int64),
            Some(i as i64),
            "event #{i} ({name}) missing/mismatched sequence_number: {d:?}"
        );
    }
}

pub use p429_translate::test_internals::feed_sse_to_conv;

/// Builds a `FlightTap` recording all downstream-teed bytes and `refresh_archived_down` call count.
#[derive(Default, Debug)]
pub struct RecordingFlightTap {
    pub down: Mutex<Vec<u8>>,
    pub refreshes: std::sync::atomic::AtomicUsize,
}

impl RecordingFlightTap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn down_bytes(&self) -> Vec<u8> {
        self.down.lock().clone()
    }

    pub fn down_string(&self) -> String {
        String::from_utf8_lossy(&self.down.lock()).into_owned()
    }

    pub fn refresh_count(&self) -> usize {
        self.refreshes.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn clear(&self) {
        self.down.lock().clear();
        self.refreshes.store(0, std::sync::atomic::Ordering::SeqCst);
    }
}

impl p429_pipeline::FlightTap for RecordingFlightTap {
    fn append_content_down(&self, data: &[u8]) {
        self.down.lock().extend_from_slice(data);
    }

    fn refresh_archived_down(&self) {
        self.refreshes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Decoded JSON bodies of every captured inner request (`None`/non-JSON skipped into `Value::Null`).
pub fn inner_bodies_json(captured: &CapturedRequests) -> Vec<Value> {
    captured
        .lock()
        .iter()
        .map(|r| p429_jsonutil::parse_go_value(&r.body).unwrap_or(Value::Null))
        .collect()
}

pub fn try_parse_obj(b: &[u8]) -> Option<Map<String, Value>> {
    p429_jsonutil::parse_go_value(b).and_then(|v| v.as_object().cloned())
}

pub fn parse_obj(b: &[u8]) -> Map<String, Value> {
    try_parse_obj(b).unwrap_or_else(|| {
        panic!(
            "expected JSON object, got: {}",
            String::from_utf8_lossy(&b[..b.len().min(400)])
        )
    })
}

pub fn obj<'a>(v: &'a Value, key: &str) -> Option<&'a Map<String, Value>> {
    v.get(key).and_then(|x| x.as_object())
}

pub fn arr<'a>(v: &'a Value, key: &str) -> Option<&'a Vec<Value>> {
    v.get(key).and_then(|x| x.as_array())
}

pub fn str_field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("")
}

pub fn i64_field(v: &Value, key: &str) -> i64 {
    p429_jsonutil::to_int64(v.get(key).unwrap_or(&Value::Null))
}

pub fn bool_field(v: &Value, key: &str) -> bool {
    v.get(key).and_then(|x| x.as_bool()).unwrap_or(false)
}

pub fn parse_test_config(json_bytes: &[u8]) -> Config {
    parse_config(json_bytes)
        .expect("parse_test_config: valid config JSON")
        .0
}

pub fn test_config_state() -> Arc<ConfigState> {
    let cs = Arc::new(ConfigState::new());
    cs.store(Config::default());
    cs.set_current_path("config.json");
    cs
}

pub fn test_translate_state() -> Arc<TranslateState> {
    Arc::new(TranslateState::new(
        test_config_state(),
        Arc::new(PlatformState::new()),
    ))
}

/// Full per-test rig owning a fresh `TranslateState`, `ConfigState`, `PlatformState`, `TempConfigDir`,
/// scripted `next`, and shared `captured` inner-request log.
pub struct TranslateTestRig {
    pub state: Arc<TranslateState>,
    pub config_state: Arc<ConfigState>,
    pub platform: Arc<PlatformState>,
    pub temp_dir: p429_testkit::TempConfigDir,
    pub next: NextHandler,
    pub captured: CapturedRequests,
}

impl Drop for TranslateTestRig {
    fn drop(&mut self) {
        self.state.shutdown_responses_server();
    }
}

impl TranslateTestRig {
    pub fn new(reply: MockNextReply) -> Self {
        Self::with_config_json("{}", reply)
    }

    pub fn with_config(config: Config, reply: MockNextReply) -> Self {
        Self::with_config_and_next(config, mock_next(reply))
    }

    pub fn with_config_json(json_str: &str, reply: MockNextReply) -> Self {
        let cfg = parse_test_config(json_str.as_bytes());
        Self::with_config_and_next_raw(json_str, cfg, mock_next(reply))
    }

    pub fn with_next(config: Config, next: NextHandler) -> Self {
        Self::with_config_and_next(config, next)
    }

    pub fn with_config_and_next(config: Config, next: NextHandler) -> Self {
        let raw = serde_json::to_string(&config).unwrap_or_else(|_| "{}".to_string());
        Self::with_config_and_next_raw(&raw, config, next)
    }

    fn with_config_and_next_raw(json_str: &str, config: Config, next: NextHandler) -> Self {
        let temp_dir = p429_testkit::TempConfigDir::new(json_str);
        let config_state = Arc::new(ConfigState::new());
        config_state.store(config);
        config_state.set_current_path(temp_dir.config_path.clone());
        let platform = Arc::new(PlatformState::new());
        let state = Arc::new(TranslateState::new(config_state.clone(), platform.clone()));
        let captured: CapturedRequests = Arc::new(Mutex::new(Vec::new()));
        let next = recording_next(next, captured.clone());
        Self {
            state,
            config_state,
            platform,
            temp_dir,
            next,
            captured,
        }
    }

    pub fn set_config(&self, config: Config) {
        self.config_state.store(config);
    }

    pub fn set_config_json(&self, json_str: &str) -> Config {
        let cfg = parse_test_config(json_str.as_bytes());
        std::fs::write(&self.temp_dir.config_path, json_str.as_bytes()).expect("write config.json");
        self.config_state.store(cfg.clone());
        cfg
    }

    pub fn responses_handler(&self) -> NextHandler {
        p429_translate::responses_handler(self.state.clone(), self.next.clone())
    }

    pub fn handler(&self) -> NextHandler {
        self.responses_handler()
    }

    pub fn chat_handler(&self) -> NextHandler {
        p429_translate::chat_completions_handler(self.state.clone(), self.next.clone())
    }

    pub fn alpha_handler(&self) -> NextHandler {
        p429_translate::alpha_search_handler(self.state.clone(), self.next.clone())
    }

    pub fn router(&self) -> axum::Router<()> {
        p429_translate::responses_router(self.state.clone(), self.next.clone())
    }

    pub fn clear_captured(&self) {
        self.captured.lock().clear();
    }
}

// ---- Shared SSE fixtures ----

pub fn test_sse_all_blocks() -> String {
    p429_testkit::test_sse_all_blocks()
}

pub fn chat_test_sse() -> String {
    p429_testkit::chat_test_sse()
}

pub fn test_sse_empty_search_triplet() -> String {
    p429_testkit::test_sse_empty_search_triplet()
}

pub fn test_sse_streamed_query_search() -> String {
    p429_testkit::test_sse_streamed_query_search()
}

/// `interrupted` fixture from `translate_streams_golden_test.go:37-39`.
pub fn interrupted_sse() -> String {
    concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_p\",\"model\":\"m\",\"usage\":{\"input_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"半\"}}\n\n"
    )
    .to_string()
}

pub fn stripper_basic_sse() -> String {
    concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"model\":\"claude-opus-4-5\"}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"abc\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"s1\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    )
    .to_string()
}

pub fn stripper_no_thinking_sse() -> String {
    concat!(
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n"
    )
    .to_string()
}

/// Reproduces Go `strings.ReplaceAll(strings.ReplaceAll(sseStream, "\"index\":1", "\"index\":2"), "\"index\":0", "\"index\":1")`.
pub fn stripper_shifted_idx_sse() -> String {
    stripper_basic_sse()
        .replace("\"index\":1", "\"index\":2")
        .replace("\"index\":0", "\"index\":1")
}

/// The DSML tool_calls string used by `dsml_text` and `dsml_prose_mix` stream traces.
pub fn golden_dsml_text() -> String {
    "<｜DSML｜tool_calls><｜DSML｜invoke name=\"get_weather\"><｜DSML｜parameter name=\"city\" string=\"true\">北京</｜DSML｜parameter></｜DSML｜invoke></｜DSML｜tool_calls>".to_string()
}

/// Reproduces `mkTextStream` in `translate_streams_golden_test.go:18-35` (9-rune chunks, HTML-escaped JSON).
pub fn mk_dsml_text_stream(text: &str) -> String {
    let mut sb = String::new();
    sb.push_str("event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_dsml\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"deepseek-v3.2\",\"content\":[],\"usage\":{\"input_tokens\":12,\"output_tokens\":1}}}\n\n");
    sb.push_str("event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n");
    let runes: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < runes.len() {
        let end = (i + 9).min(runes.len());
        let chunk: String = runes[i..end].iter().collect();
        let m = json!({
            "type": "content_block_delta",
            "index": 0,
            "delta": {"type": "text_delta", "text": chunk},
        });
        let b = p429_jsonutil::to_go_json_vec(&m);
        sb.push_str("event: content_block_delta\ndata: ");
        sb.push_str(&String::from_utf8(b).expect("valid utf8"));
        sb.push_str("\n\n");
        i += 9;
    }
    sb.push_str(
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    );
    sb.push_str("event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":60}}\n\n");
    sb.push_str("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
    sb
}

pub fn stream_trace_names() -> [&'static str; 7] {
    [
        "all_blocks",
        "chat_test",
        "interrupted",
        "dsml_text",
        "dsml_prose_mix",
        "empty_search_tri",
        "streamed_search",
    ]
}

pub fn stream_traces_fixtures() -> BTreeMap<String, String> {
    let dsml = golden_dsml_text();
    let mut m = BTreeMap::new();
    m.insert("all_blocks".to_string(), test_sse_all_blocks());
    m.insert("chat_test".to_string(), chat_test_sse());
    m.insert("interrupted".to_string(), interrupted_sse());
    m.insert("dsml_text".to_string(), mk_dsml_text_stream(&dsml));
    m.insert(
        "dsml_prose_mix".to_string(),
        mk_dsml_text_stream(&format!("Let me check. {dsml} Done.")),
    );
    m.insert(
        "empty_search_tri".to_string(),
        test_sse_empty_search_triplet(),
    );
    m.insert(
        "streamed_search".to_string(),
        test_sse_streamed_query_search(),
    );
    m
}

pub fn stream_traces_tools() -> Vec<Value> {
    vec![
        json!({"type": "function", "name": "get_weather", "parameters": {"type": "object"}}),
        json!({"type": "namespace", "name": "ns", "tools": [{"type": "function", "name": "doit"}]}),
        json!({"type": "custom", "name": "apply_patch"}),
    ]
}

/// The 3-tool `toolRegistry` from `translate_streams_golden_test.go:41-46`.
pub fn stream_traces_registry() -> ToolRegistry {
    build_tool_registry(&stream_traces_tools())
}

/// Returns `(content_type, status, body)` for the 4 `buf_case` fixtures in `translate_streams_golden_test.go:153-161`.
pub fn stream_trace_buf_cases() -> Vec<(String, u16, String)> {
    vec![
        (
            "application/json".to_string(),
            200,
            "{\"id\":\"msg_x\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"deepseek-v4\",\"content\":[{\"type\":\"text\",\"text\":\"hi\"},{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"get_weather\",\"input\":{\"a\":1}}],\"stop_reason\":\"tool_use\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}".to_string(),
        ),
        (
            "application/json".to_string(),
            200,
            "{\"id\":\"msg_t\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[{\"type\":\"thinking\",\"thinking\":\"th\",\"signature\":\"sg\"},{\"type\":\"text\",\"text\":\"out\"}],\"stop_reason\":\"end_turn\",\"usage\":{\"input_tokens\":3,\"output_tokens\":4}}".to_string(),
        ),
        (
            "application/json".to_string(),
            400,
            "{\"error\":{\"type\":\"invalid_request_error\",\"message\":\"nope\"}}".to_string(),
        ),
        (
            "text/event-stream".to_string(),
            429,
            format!(
                "event: error\ndata: {{\"type\":\"error\",\"error\":{{\"type\":\"rate_limit_error\",\"message\":\"slow down\"}}}}\n\n"
            ),
        ),
    ]
}

/// Common search block pair `(server_tool_use, web_search_tool_result)` matching Go `testSearchBlockPair()` verbatim.
pub fn test_search_block_pair() -> (Map<String, Value>, Map<String, Value>) {
    let use_b = json!({
        "type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search",
        "input": {"query": "测试查询"}
    })
    .as_object()
    .unwrap()
    .clone();
    let res_b = json!({
        "type": "web_search_tool_result", "tool_use_id": "srvtoolu_1",
        "content": [{
            "type": "web_search_result", "title": "测试结果",
            "url": "https://example.com/a", "encrypted_content": "ENC_BLOB_123"
        }]
    })
    .as_object()
    .unwrap()
    .clone();
    (use_b, res_b)
}

/// Uniform read/feed helpers across `TranslatingWriter` and `ChatTranslatingWriter` (`mod support; use support::WriterTestAccess;`).
pub trait WriterTestAccess {
    fn sink_ref(&self) -> &p429_pipeline::BufferSink;
    fn header_map_ref(&self) -> &http::HeaderMap;
    fn header_map_mut(&mut self) -> &mut http::HeaderMap;
    fn writer_status(&self) -> u16;
    fn set_writer_status(&mut self, status: u16);
    fn write_chunk(&mut self, b: &[u8]);
    fn finish_writer(&mut self);

    /// Bytes received by the downstream recorder (`rec.Body` in Go).
    fn rec_body(&self) -> &[u8] {
        &self.sink_ref().body
    }

    fn rec_body_string(&self) -> String {
        String::from_utf8_lossy(&self.sink_ref().body).into_owned()
    }

    /// Downstream response header value (`rec.Header().Get(k)` in Go; requires `ByteSink` on `sink()` or this method).
    fn rec_header(&self, k: &str) -> String {
        use p429_pipeline::ByteSink;
        self.sink_ref().header(k).unwrap_or_default()
    }

    /// Upstream mirror header value (`tw.Header().Get(k)` in Go).
    fn up_header(&self, k: &str) -> String {
        self.header_map_ref()
            .get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    }

    /// `tw.Header().Set(k, v)` on the upstream header mirror.
    fn set_upstream_header(&mut self, k: &str, v: &str) {
        if let (Ok(n), Ok(val)) = (
            http::HeaderName::from_bytes(k.as_bytes()),
            http::HeaderValue::from_str(v),
        ) {
            self.header_map_mut().insert(n, val);
        }
    }

    /// Writes `body` in `chunk_size` byte slices (`chunk_size <= 0` writes the whole slice in one call).
    fn write_chunks(&mut self, body: &[u8], chunk_size: i64) {
        if chunk_size <= 0 {
            self.write_chunk(body);
        } else {
            for chunk in body.chunks(chunk_size as usize) {
                self.write_chunk(chunk);
            }
        }
    }
}

impl WriterTestAccess for p429_translate::TranslatingWriter {
    fn sink_ref(&self) -> &p429_pipeline::BufferSink {
        self.sink()
    }
    fn header_map_ref(&self) -> &http::HeaderMap {
        &self.header
    }
    fn header_map_mut(&mut self) -> &mut http::HeaderMap {
        &mut self.header
    }
    fn writer_status(&self) -> u16 {
        self.status
    }
    fn set_writer_status(&mut self, status: u16) {
        self.set_status(status);
    }
    fn write_chunk(&mut self, b: &[u8]) {
        self.write(b);
    }
    fn finish_writer(&mut self) {
        self.finish();
    }
}

impl WriterTestAccess for p429_translate::ChatTranslatingWriter {
    fn sink_ref(&self) -> &p429_pipeline::BufferSink {
        self.sink()
    }
    fn header_map_ref(&self) -> &http::HeaderMap {
        &self.header
    }
    fn header_map_mut(&mut self) -> &mut http::HeaderMap {
        &mut self.header
    }
    fn writer_status(&self) -> u16 {
        self.status
    }
    fn set_writer_status(&mut self, status: u16) {
        self.set_status(status);
    }
    fn write_chunk(&mut self, b: &[u8]) {
        self.write(b);
    }
    fn finish_writer(&mut self) {
        self.finish();
    }
}

/// Ephemeral loopback HTTP server (`httptest.NewServer` equivalent) with automatic shutdown on `Drop`.
pub struct LocalHttpServer {
    pub base_url: String,
    pub addr: std::net::SocketAddr,
    pub hits: Arc<Mutex<Vec<String>>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for LocalHttpServer {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

impl LocalHttpServer {
    pub fn url(&self, path_and_query: &str) -> String {
        format!("{}{}", self.base_url, path_and_query)
    }

    pub fn hit_count(&self) -> usize {
        self.hits.lock().len()
    }
}

/// Spawns an HTTP server on `127.0.0.1:0` returning `(status, content_type, body)` for every request.
pub async fn spawn_local_http(
    status: u16,
    content_type: &str,
    body: impl Into<String>,
) -> LocalHttpServer {
    let body = body.into();
    let ct = content_type.to_string();
    let hits: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let hits_state = hits.clone();

    let app =
        axum::Router::new().fallback(axum::routing::any(move |req: axum::extract::Request| {
            let hits = hits_state.clone();
            let body = body.clone();
            let ct = ct.clone();
            async move {
                hits.lock().push(req.uri().to_string());
                let mut hm = HeaderMap::new();
                if !ct.is_empty() {
                    if let Ok(v) = HeaderValue::from_str(&ct) {
                        hm.insert(http::header::CONTENT_TYPE, v);
                    }
                }
                let st = axum::http::StatusCode::from_u16(status)
                    .unwrap_or(axum::http::StatusCode::INTERNAL_SERVER_ERROR);
                (st, hm, body)
            }
        }));

    let std_ln = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local http server");
    std_ln.set_nonblocking(true).expect("set nonblocking");
    let ln = tokio::net::TcpListener::from_std(std_ln).expect("tokio listener");
    let addr = ln.local_addr().expect("local addr");
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        let srv = axum::serve(ln, app.into_make_service()).with_graceful_shutdown(async move {
            let _ = stop_rx.await;
        });
        let _ = srv.await;
    });

    LocalHttpServer {
        base_url: format!("http://{addr}"),
        addr,
        hits,
        stop: Some(stop_tx),
        task: Some(task),
    }
}
