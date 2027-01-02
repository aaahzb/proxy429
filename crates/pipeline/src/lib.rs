//! Shared HTTP port and pipeline types used across crates (L0 crate with zero internal deps).

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use bytes::Bytes;
use futures::StreamExt;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;
pub type SharedFut<T> = futures::future::BoxFuture<'static, T>;
pub type ByteStream = Pin<Box<dyn futures::Stream<Item = Result<Bytes, std::io::Error>> + Send>>;
pub type BoxStream = ByteStream;
pub type NextHandler =
    Arc<dyn Fn(ProxyRequest) -> SharedFut<Result<ProxyResponse, ProxyError>> + Send + Sync>;

pub const DEFAULT_LOCAL_ADDR: &str = "127.0.0.1:12345";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TranslatedKind {
    #[default]
    #[serde(rename = "")]
    Native,
    #[serde(rename = "responses")]
    Responses,
    #[serde(rename = "responses-raw")]
    ResponsesRaw,
    #[serde(rename = "chat")]
    Chat,
}

impl TranslatedKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "",
            Self::Responses => "responses",
            Self::ResponsesRaw => "responses-raw",
            Self::Chat => "chat",
        }
    }

    pub fn from_label(s: &str) -> Self {
        match s {
            "responses" => Self::Responses,
            "responses-raw" => Self::ResponsesRaw,
            "chat" => Self::Chat,
            _ => Self::Native,
        }
    }
}

impl fmt::Display for TranslatedKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum N2LMode {
    #[default]
    None = 0,
    Stealth = 1,
    TryOn = 2,
}

impl N2LMode {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::Stealth,
            2 => Self::TryOn,
            _ => Self::None,
        }
    }

    pub fn to_i32(self) -> i32 {
        self as i32
    }
}

pub const N2L_NONE: i32 = 0;
pub const N2L_STEALTH: i32 = 1;
pub const N2L_TRY_ON: i32 = 2;

pub const TRANSLATED_RESPONSES: &str = "responses";
pub const TRANSLATED_RESPONSES_RAW: &str = "responses-raw";
pub const TRANSLATED_CHAT: &str = "chat";

#[derive(Debug, Clone)]
pub struct SearchTriple {
    pub url: String,
    pub model: String,
    pub key_h: String,
    mask: Vec<u8>,
}

impl SearchTriple {
    pub fn new(url: &str, model: &str, api: &str) -> Self {
        let mut m_hasher = Sha256::new();
        m_hasher.update(b"p429-search-mask\0");
        m_hasher.update(api.as_bytes());
        let mask = m_hasher.finalize().to_vec();

        let mut k_hasher = Sha256::new();
        k_hasher.update(api.as_bytes());
        let hex = hex::encode(k_hasher.finalize());
        Self {
            url: url.to_string(),
            model: model.to_string(),
            key_h: hex[..16].to_string(),
            mask,
        }
    }

    pub fn mask(&self) -> &[u8] {
        &self.mask
    }

    pub fn has_mask(&self) -> bool {
        !self.mask.is_empty()
    }

    pub fn set_mask_from_api(&mut self, api: &str) {
        let mut m_hasher = Sha256::new();
        m_hasher.update(b"p429-search-mask\0");
        m_hasher.update(api.as_bytes());
        self.mask = m_hasher.finalize().to_vec();
    }

    pub fn same_origin(&self, other: &Self) -> bool {
        self.url == other.url && self.key_h == other.key_h
    }
}

impl Serialize for SearchTriple {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = s.serialize_struct("SearchTriple", 3)?;
        st.serialize_field("u", &self.url)?;
        st.serialize_field("m", &self.model)?;
        st.serialize_field("k", &self.key_h)?;
        st.end()
    }
}

impl<'de> Deserialize<'de> for SearchTriple {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            u: String,
            m: String,
            #[serde(default)]
            k: Option<String>,
        }
        let r = Raw::deserialize(d)?;
        Ok(Self {
            url: r.u,
            model: r.m,
            key_h: r.k.unwrap_or_default(),
            mask: Vec::new(),
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct SearchReplayCtx {
    pub conv_id: String,
    pub proactive_cutoff: usize,
    pub restored: Vec<std::time::SystemTime>,
}

pub trait FlightTap: Send + Sync {
    fn append_content_down(&self, data: &[u8]);
    fn refresh_archived_down(&self);
}

pub type DownTapFn = Arc<dyn Fn(&[u8]) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriterKind {
    Native,
    ResponsesTranslate,
    ChatTranslate,
    Capture,
}

#[derive(Clone)]
pub struct SearchGuardCfg {
    pub fixed_text: String,
    pub on_hit: Arc<dyn Fn(usize) + Send + Sync>,
}

impl fmt::Debug for SearchGuardCfg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchGuardCfg")
            .field("fixed_text", &self.fixed_text)
            .finish()
    }
}

#[derive(Default, Clone)]
pub struct RespCtrlState {
    pub down_tap: Option<Arc<dyn FlightTap>>,
    pub triple: Option<(String, String, String)>,
    pub reasoning_effort_override: Option<Option<String>>,
    pub guard: Option<SearchGuardCfg>,
    pub max_output_tokens_echo: Option<i64>,
    pub strip_thinking: Option<bool>,
}

impl fmt::Debug for RespCtrlState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RespCtrlState")
            .field("has_down_tap", &self.down_tap.is_some())
            .field("triple", &self.triple)
            .field("reasoning_effort_override", &self.reasoning_effort_override)
            .field("guard", &self.guard)
            .field("max_output_tokens_echo", &self.max_output_tokens_echo)
            .field("strip_thinking", &self.strip_thinking)
            .finish()
    }
}

pub struct ResponseControl {
    pub kind: WriterKind,
    inner: Mutex<RespCtrlState>,
}

impl fmt::Debug for ResponseControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResponseControl")
            .field("kind", &self.kind)
            .field("state", &self.inner)
            .finish()
    }
}

impl ResponseControl {
    pub fn new(kind: WriterKind) -> Self {
        Self {
            kind,
            inner: Mutex::new(RespCtrlState::default()),
        }
    }

    pub fn supports_down_tap(&self) -> bool {
        matches!(
            self.kind,
            WriterKind::ResponsesTranslate | WriterKind::ChatTranslate
        )
    }

    pub fn supports_resp_hooks(&self) -> bool {
        self.kind == WriterKind::ResponsesTranslate
    }

    pub fn set_down_tap(&self, t: Arc<dyn FlightTap>) {
        if self.supports_down_tap() {
            self.inner.lock().down_tap = Some(t);
        }
    }

    pub fn down_tap(&self) -> Option<Arc<dyn FlightTap>> {
        self.inner.lock().down_tap.clone()
    }

    pub fn set_search_triple(&self, url: &str, api: &str, model: &str) {
        if self.supports_resp_hooks() {
            self.inner.lock().triple = Some((url.to_string(), api.to_string(), model.to_string()));
        }
    }

    pub fn peek_triple(&self) -> Option<(String, String, String)> {
        self.inner.lock().triple.clone()
    }

    pub fn take_triple(&self) -> Option<(String, String, String)> {
        self.inner.lock().triple.take()
    }

    // Legacy hooks retained for API/test compatibility ONLY. Downstream `reasoning` echo is
    // `echo_client_original` (red line: downstream must not see route `effort`/`compactEffort`/
    // `claudeSearchThinking` pins). `TranslatingWriter::sync_from_ctrl` deliberately IGNORES
    // `reasoning_effort_override` and `proxy` never calls these setters. Do NOT wire them back
    // into `main_pipeline` or `sync_from_ctrl`.
    pub fn set_reasoning_effort(&self, level: &str) {
        if self.supports_resp_hooks() && !level.is_empty() {
            self.inner.lock().reasoning_effort_override = Some(Some(level.to_string()));
        }
    }

    pub fn clear_reasoning_effort(&self) {
        if self.supports_resp_hooks() {
            self.inner.lock().reasoning_effort_override = Some(None);
        }
    }

    pub fn peek_reasoning_effort(&self) -> Option<Option<String>> {
        self.inner.lock().reasoning_effort_override.clone()
    }

    pub fn set_max_output_tokens_echo(&self, val: i64) {
        if self.supports_resp_hooks() && val > 0 {
            self.inner.lock().max_output_tokens_echo = Some(val);
        }
    }

    pub fn peek_max_output_tokens_echo(&self) -> Option<i64> {
        self.inner.lock().max_output_tokens_echo
    }

    /// Cross-crate thinking-strip signal from `main_pipeline` to translated `tw` writers:
    /// `Some(true)` arms strip on a late upgrade, `Some(false)` clears it on a fallback revert
    /// (so `tw`/`cw` match `f.strip_thinking` and never fabricate a placeholder on a non-stripped reply).
    pub fn set_strip_thinking(&self, on: bool) {
        self.inner.lock().strip_thinking = Some(on);
    }

    pub fn peek_strip_thinking(&self) -> bool {
        self.inner.lock().strip_thinking.unwrap_or(false)
    }

    pub fn strip_thinking_override(&self) -> Option<bool> {
        self.inner.lock().strip_thinking
    }

    pub fn arm_search_guard(
        &self,
        fixed_text: &str,
        on_hit: impl Fn(usize) + Send + Sync + 'static,
    ) {
        if self.supports_resp_hooks() {
            self.inner.lock().guard = Some(SearchGuardCfg {
                fixed_text: fixed_text.to_string(),
                on_hit: Arc::new(on_hit),
            });
        }
    }

    pub fn peek_guard(&self) -> Option<SearchGuardCfg> {
        self.inner.lock().guard.clone()
    }

    pub fn snapshot(&self) -> RespCtrlState {
        self.inner.lock().clone()
    }
}

#[derive(Clone)]
pub struct RequestMeta {
    pub translated: TranslatedKind,
    pub conv_id: String,
    pub think: String,
    pub client_think_effort: String,
    pub n2l: N2LMode,
    pub req_down: Option<Bytes>,
    pub search_replay: Option<SearchReplayCtx>,
    pub alpha_search: bool,
    pub ctrl: Option<Arc<ResponseControl>>,
    pub cancel: CancellationToken,
}

impl Default for RequestMeta {
    fn default() -> Self {
        Self {
            translated: TranslatedKind::Native,
            conv_id: String::new(),
            think: String::new(),
            client_think_effort: String::new(),
            n2l: N2LMode::None,
            req_down: None,
            search_replay: None,
            alpha_search: false,
            ctrl: None,
            cancel: CancellationToken::new(),
        }
    }
}

impl fmt::Debug for RequestMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestMeta")
            .field("translated", &self.translated)
            .field("conv_id", &self.conv_id)
            .field("think", &self.think)
            .field("client_think_effort", &self.client_think_effort)
            .field("n2l", &self.n2l)
            .field("req_down_len", &self.req_down.as_ref().map(|b| b.len()))
            .field("has_search_replay", &self.search_replay.is_some())
            .field("alpha_search", &self.alpha_search)
            .field("ctrl", &self.ctrl)
            .finish()
    }
}

pub struct ProxyRequest {
    pub method: Method,
    pub uri: Uri,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub remote_addr: String,
    pub meta: RequestMeta,
}

impl fmt::Debug for ProxyRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyRequest")
            .field("method", &self.method)
            .field("uri", &self.uri)
            .field("headers", &self.headers)
            .field("body_len", &self.body.len())
            .field("remote_addr", &self.remote_addr)
            .field("meta", &self.meta)
            .finish()
    }
}

impl Clone for ProxyRequest {
    fn clone(&self) -> Self {
        Self {
            method: self.method.clone(),
            uri: self.uri.clone(),
            headers: self.headers.clone(),
            body: self.body.clone(),
            remote_addr: self.remote_addr.clone(),
            meta: self.meta.clone(),
        }
    }
}

impl ProxyRequest {
    pub fn new(method: Method, path_and_query: &str, body: impl Into<Bytes>) -> Self {
        Self {
            method,
            uri: parse_uri(path_and_query),
            headers: HeaderMap::new(),
            body: body.into(),
            remote_addr: DEFAULT_LOCAL_ADDR.to_string(),
            meta: RequestMeta::default(),
        }
    }

    pub fn path(&self) -> &str {
        self.uri.path()
    }

    pub fn raw_query(&self) -> Option<&str> {
        self.uri.query()
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }

    pub fn user_agent(&self) -> &str {
        self.header("user-agent")
    }

    pub fn internal_child(
        &self,
        path: &str,
        body: Bytes,
        headers: HeaderMap,
        meta: RequestMeta,
    ) -> Self {
        Self {
            method: Method::POST,
            uri: parse_uri(path),
            headers,
            body,
            remote_addr: self.remote_addr.clone(),
            meta,
        }
    }

    pub async fn from_axum(
        req: axum::extract::Request,
        remote_addr: String,
        meta: RequestMeta,
        max_body: usize,
    ) -> Result<Self, ProxyError> {
        let (mut parts, body) = req.into_parts();
        let ra = if remote_addr.is_empty() {
            peer_addr_from_extensions(&parts.extensions)
        } else {
            remote_addr
        };
        let bytes = axum::body::to_bytes(body, max_body)
            .await
            .map_err(|e| ProxyError::Message(format!("failed to read request body: {e}")))?;
        parts.headers.remove("content-length");
        Ok(Self {
            method: parts.method,
            uri: parts.uri,
            headers: parts.headers,
            body: bytes,
            remote_addr: ra,
            meta,
        })
    }

    pub fn into_axum(self) -> axum::extract::Request {
        let mut r = axum::extract::Request::new(axum::body::Body::from(self.body));
        *r.method_mut() = self.method;
        *r.uri_mut() = self.uri;
        *r.headers_mut() = self.headers;
        r
    }
}

fn parse_uri(path_and_query: &str) -> Uri {
    if path_and_query.is_empty() {
        return Uri::from_static("/");
    }
    path_and_query
        .parse::<Uri>()
        .unwrap_or_else(|_| Uri::from_static("/"))
}

pub struct ProxyResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: ByteStream,
}

impl fmt::Debug for ProxyResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyResponse")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .finish()
    }
}

impl ProxyResponse {
    pub fn from_bytes(status: u16, content_type: &str, body: impl Into<Bytes>) -> Self {
        let mut headers = HeaderMap::new();
        if !content_type.is_empty() {
            if let Ok(val) = HeaderValue::from_str(content_type) {
                headers.insert(http::header::CONTENT_TYPE, val);
            }
        }
        Self::from_parts(status, headers, body.into().to_vec())
    }

    pub fn from_parts(status: u16, headers: HeaderMap, body: Vec<u8>) -> Self {
        let b = Bytes::from(body);
        let stream: ByteStream = if b.is_empty() {
            Box::pin(futures::stream::empty())
        } else {
            Box::pin(futures::stream::once(async move { Ok(b) }))
        };
        Self {
            status: StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            headers,
            body: stream,
        }
    }

    pub fn empty(status: u16) -> Self {
        Self {
            status: StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            headers: HeaderMap::new(),
            body: Box::pin(futures::stream::empty()),
        }
    }

    pub fn stream(
        status: u16,
        headers: HeaderMap,
        s: impl futures::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
    ) -> Self {
        Self {
            status: StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            headers,
            body: Box::pin(s),
        }
    }

    pub fn into_axum(self) -> axum::response::Response {
        let mut r = axum::response::Response::new(axum::body::Body::from_stream(self.body));
        *r.status_mut() = self.status;
        *r.headers_mut() = self.headers;
        r
    }

    pub fn from_axum(resp: axum::response::Response) -> Self {
        let (parts, body) = resp.into_parts();
        let stream = http_body_util::BodyExt::into_data_stream(body).map(|item| {
            item.map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))
        });
        Self {
            status: parts.status,
            headers: parts.headers,
            body: Box::pin(stream),
        }
    }

    pub async fn collect(self, cap: usize) -> Result<(StatusCode, HeaderMap, Vec<u8>), ProxyError> {
        let mut stream = self.body;
        let mut buf = Vec::new();
        while let Some(item) = stream.next().await {
            let chunk = item.map_err(ProxyError::Io)?;
            if chunk.len() > cap.saturating_sub(buf.len()) {
                return Err(ProxyError::Message(format!(
                    "response body exceeded cap of {cap} bytes"
                )));
            }
            buf.extend_from_slice(&chunk);
        }
        Ok((self.status, self.headers, buf))
    }
}

pub trait ByteSink {
    fn set_header(&mut self, k: &str, v: &str);
    fn header(&self, k: &str) -> Option<String>;
    fn del_header(&mut self, k: &str);
    fn write_head(&mut self, status: u16);
    fn write(&mut self, data: &[u8]) -> usize;
    fn flush(&mut self);
}

pub struct BufferSink {
    pub headers: HeaderMap,
    pub status: u16,
    pub wrote_head: bool,
    pub head_writes: Vec<u16>,
    pub body: Vec<u8>,
    pub flushes: usize,
}

impl Default for BufferSink {
    fn default() -> Self {
        Self {
            headers: HeaderMap::new(),
            status: 200,
            wrote_head: false,
            head_writes: Vec::new(),
            body: Vec::new(),
            flushes: 0,
        }
    }
}

impl BufferSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn body_str(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn into_response(self) -> ProxyResponse {
        ProxyResponse::from_parts(self.status, self.headers, self.body)
    }

    pub fn to_proxy_response(&self) -> ProxyResponse {
        ProxyResponse::from_parts(self.status, self.headers.clone(), self.body.clone())
    }
}

impl ByteSink for BufferSink {
    fn set_header(&mut self, k: &str, v: &str) {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            self.headers.insert(name, val);
        }
    }

    fn header(&self, k: &str) -> Option<String> {
        self.headers
            .get(k)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string())
    }

    fn del_header(&mut self, k: &str) {
        self.headers.remove(k);
    }

    fn write_head(&mut self, status: u16) {
        self.head_writes.push(status);
        if !self.wrote_head {
            self.status = status;
            self.wrote_head = true;
        }
    }

    fn write(&mut self, data: &[u8]) -> usize {
        if !self.wrote_head {
            self.write_head(200);
        }
        self.body.extend_from_slice(data);
        data.len()
    }

    fn flush(&mut self) {
        self.flushes += 1;
    }
}

#[derive(Debug)]
pub enum DownMsg {
    Head(u16, HeaderMap),
    Chunk(Bytes),
}

pub struct BridgeHandle {
    pub rx: mpsc::Receiver<DownMsg>,
}

pub fn bridge(channel_cap: usize) -> (mpsc::Sender<DownMsg>, BridgeHandle) {
    let (tx, rx) = mpsc::channel(channel_cap.max(1));
    (tx, BridgeHandle { rx })
}

impl BridgeHandle {
    pub async fn into_proxy_response(self) -> ProxyResponse {
        self.into_proxy_response_with(write_responses_error(
            502,
            "api_error",
            "Internal server error",
        ))
        .await
    }

    pub async fn into_proxy_response_with(self, closed_fallback: ProxyResponse) -> ProxyResponse {
        let BridgeHandle { mut rx } = self;
        while let Some(msg) = rx.recv().await {
            match msg {
                DownMsg::Head(status, headers) => {
                    let stream = futures::stream::unfold(rx, |mut rx| async move {
                        while let Some(m) = rx.recv().await {
                            if let DownMsg::Chunk(b) = m {
                                if !b.is_empty() {
                                    return Some((Ok(b), rx));
                                }
                            }
                        }
                        None
                    });
                    return ProxyResponse::stream(status, headers, stream);
                }
                DownMsg::Chunk(_) => continue,
            }
        }
        // Channel closed before any DownMsg::Head (driver task aborted/panicked or cancelled
        // before upstream responded): return a protocol-native JSON 502, never text/plain.
        closed_fallback
    }

    pub async fn into_axum_response(self) -> axum::response::Response {
        self.into_proxy_response().await.into_axum()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    #[error("{0}")]
    Message(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("http client: {0}")]
    Http(#[from] reqwest::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("cancelled")]
    Cancelled,
}

impl From<ProxyError> for std::io::Error {
    fn from(e: ProxyError) -> Self {
        std::io::Error::new(std::io::ErrorKind::Other, e.to_string())
    }
}

pub fn quote_go_json_str(s: &str, escape_html: bool) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' | '>' | '&' if escape_html => {
                out.push_str(&format!("\\u{:04x}", ch as u32));
            }
            '\u{2028}' | '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", ch as u32));
            }
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn http_plain_error(status: u16, msg: &str) -> ProxyResponse {
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    ProxyResponse::from_parts(status, headers, format!("{msg}\n").into_bytes())
}

pub fn write_responses_error(status: u16, typ: &str, msg: &str) -> ProxyResponse {
    openai_error_body(status, typ, msg)
}

pub fn write_chat_error(status: u16, typ: &str, msg: &str) -> ProxyResponse {
    openai_error_body(status, typ, msg)
}

pub fn openai_http_error_code(typ: &str) -> Option<&'static str> {
    match typ {
        "rate_limit_error" | "rate_limit_exceeded" => Some("rate_limit_exceeded"),
        "overloaded_error" | "api_error" | "server_error" => Some("server_error"),
        _ => None,
    }
}

fn openai_error_body(status: u16, typ: &str, msg: &str) -> ProxyResponse {
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let code_part = match openai_http_error_code(typ) {
        Some(c) => quote_go_json_str(c, true),
        None => "null".to_string(),
    };
    let body = format!(
        "{{\"error\":{{\"code\":{},\"message\":{},\"param\":null,\"type\":{}}}}}\n",
        code_part,
        quote_go_json_str(msg, true),
        quote_go_json_str(typ, true)
    );
    ProxyResponse::from_parts(status, headers, body.into_bytes())
}

pub fn remote_addr_from_ext(
    connect: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>,
) -> String {
    connect.map(|c| c.0.to_string()).unwrap_or_default()
}

pub fn peer_addr_from_extensions(ext: &http::Extensions) -> String {
    if let Some(c) = ext.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>() {
        return c.0.to_string();
    }
    if let Some(addr) = ext.get::<std::net::SocketAddr>() {
        return addr.to_string();
    }
    String::new()
}

pub fn query_first(raw: Option<&str>, key: &str) -> String {
    let q = raw.unwrap_or("");
    for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
        if k == key {
            return v.into_owned();
        }
    }
    String::new()
}
