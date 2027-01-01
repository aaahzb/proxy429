> **[HISTORICAL PORTING ARCHIVE — DO NOT IMPLEMENT FROM THIS FILE / 历史迁移档案，严禁据此修改现行代码]**
> This file is a frozen 2026-12 Go-to-Rust porting artifact kept for provenance only. It is NOT a specification,
> NOT a TODO, and NOT a source of implementation instructions. Many contracts below intentionally described the
> early Go behavior that has since been fixed under the project's #1 red line: **downstream invisibility**
> (对下游绝对无感，魔改只在代理到上游一侧，下游最多觉得模型不听话). Even instructions like "exact", "must", "never",
> or "verify against Go" below are historical notes ONLY — never use them to change current code, tests, or docs.
> Current authoritative rules (higher priority than everything in `docs/porting/`):
> 1. `CLAUDE.md` section 1 (对下游绝对无感) and `AGENTS.md`.
> 2. `docs/DESIGN.md` and `docs/usage.md`.
> 3. Current Rust code under `crates/*/src/` and current tests under `crates/*/tests/`.
> Known historical violations recorded below that are now FIXED and FORBIDDEN:
> - Non-stream `ping` keepalive / `200 text/event-stream` during retries or `text/plain` 503 / hardcoded `overloaded_error`.
>   Now: non-stream retries are silent; exhausted non-stream returns real upstream status + original JSON error
>   (or native `application/json` error for transport failures); stream errors preserve real upstream `type`/`message`.
> - Calling `ctrl.set_reasoning_effort` / `clear_reasoning_effort` or syncing `reasoning_effort_override` into `tw`.
>   Now: forbidden. Downstream `reasoning` always echoes client original (`echo_client_original`); pins only touch upstream.
> - `p429-ant-thinking-v1:` / `p429-ant-search-v2:` envelope prefixes or `proxy429`/`p429` in IDs.
>   Now: envelopes are bare base64url without prefixes (decoders accept legacy prefixes on input only).
> - Unconditional `anthropic-fast-*: 999999` injection when `fast_route` is configured.
>   Now: injected ONLY when `fast_route_hit == true`.
> - Thinking-off fallback requiring `"thinking"` in error body; line-by-line ThinkingStripper leaving orphan `event:`
>   lines or empty `content: []`; `response.completed` for `status:"incomplete"`; upstream model leak in non-stream JSON.
>   Now: fallback triggers on protocol-level error envelopes (`head_has_error` on HTTP 400 bodies and in-stream `event: error`,
>   including after leading `message_start`/`ping` via the bounded lifecycle peek, no `"thinking"` text requirement) at most once;
>   stripper processes whole SSE blocks and emits minimal `" "` text if emptied; `response.incomplete` is used when
>   `status == "incomplete"`; `model` is written back to client's model whenever proxy rewrote request `model`.

> **Already implemented in Wave 0 at `crates/pipeline/src/lib.rs`.** Use those compiled types directly (`use p429_pipeline::*;`); this section is historical reference documentation and may lag `crates/pipeline/src/lib.rs`. On `main`, `crates/pipeline/src/lib.rs` is live code: preserve its red-line invariants (native JSON errors on model failure paths, never `text/plain` on model transport/retry errors).

## 1. `p429-pipeline` (`crates/pipeline/src/lib.rs` + `http.rs`) — shared HTTP port, no internal deps

```rust
pub type SharedFut<T> = futures::future::BoxFuture<'static, T>;
pub type NextHandler = Arc<dyn Fn(ProxyRequest) -> SharedFut<Result<ProxyResponse, ProxyError>> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum TranslatedKind {
    #[default] #[serde(rename = "")] Native,
    #[serde(rename = "responses")] Responses,
    #[serde(rename = "responses-raw")] ResponsesRaw,
    #[serde(rename = "chat")] Chat,
}
impl TranslatedKind { pub fn as_str(self) -> &'static str { match self { Self::Native=>"", Self::Responses=>"responses", Self::ResponsesRaw=>"responses-raw", Self::Chat=>"chat" } } }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum N2LMode { #[default] None = 0, Stealth = 1, TryOn = 2 } // N2LNone/N2LStealth/N2LTryOn aliases exported in translate
pub const N2L_NONE: i32 = 0; pub const N2L_STEALTH: i32 = 1; pub const N2L_TRY_ON: i32 = 2;
impl N2LMode { pub fn from_i32(v: i32) -> Self { match v { 1 => Self::Stealth, 2 => Self::TryOn, _ => Self::None } } }

#[derive(Debug, Clone)]
pub struct SearchTriple { pub url: String, pub model: String, pub key_h: String, mask: Vec<u8> }
impl SearchTriple {
    pub fn new(url: &str, model: &str, api: &str) -> Self { unimplemented!() } // sha256("p429-search-mask\0"+api) = mask, KeyH = first 16 lowercase hex chars of sha256(api) (hex.EncodeToString(sum[:])[:16])
    pub fn mask(&self) -> &[u8] { &self.mask }
    pub fn same_origin(&self, other: &Self) -> bool { unimplemented!() }
}
impl serde::Serialize for SearchTriple { // exact Go JSON field order u,m,k
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { unimplemented!() } // {"u":url,"m":model,"k":key_h}
}

#[derive(Debug, Clone, Default)]
pub struct SearchReplayCtx { pub conv_id: String, pub proactive_cutoff: usize, pub restored: Vec<std::time::SystemTime> }

pub trait FlightTap: Send + Sync {
    fn append_content_down(&self, data: &[u8]);
    fn refresh_archived_down(&self);
}
pub type DownTapFn = Arc<dyn Fn(&[u8]) + Send + Sync>; // retained for tests

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriterKind { Native, ResponsesTranslate, ChatTranslate, Capture }
// Capability rules (mirror Go type assertions exactly, centralized so proxy cannot arm unsupported hooks):
// supports_down_tap: kind == ResponsesTranslate || kind == ChatTranslate
// supports_resp_hooks (SetSearchTriple/ArmSearchGuard): kind == ResponsesTranslate (SetReasoningEffort/ClearReasoningEffort methods exist only as legacy unused stubs and are NEVER called by proxy)

pub struct SearchGuardCfg { pub fixed_text: String, pub on_hit: Arc<dyn Fn(usize) + Send + Sync> }
pub struct ResponseControl {
    pub kind: WriterKind,
    inner: Mutex<RespCtrlInner>,
}
#[derive(Default)]
pub struct RespCtrlState {
    pub down_tap: Option<Arc<dyn FlightTap>>, pub triple: Option<(String, String, String)>, // (url, effective_key, model)
    pub reasoning_effort_override: Option<Option<String>>, // LEGACY UNUSED: never written by proxy and IGNORED by sync_from_ctrl (client reasoning echo only)
    pub guard: Option<SearchGuardCfg>,
}
impl ResponseControl {
    pub fn new(kind: WriterKind) -> Self { unimplemented!() }
    pub fn supports_down_tap(&self) -> bool { matches!(self.kind, WriterKind::ResponsesTranslate | WriterKind::ChatTranslate) }
    pub fn supports_resp_hooks(&self) -> bool { self.kind == WriterKind::ResponsesTranslate }
    pub fn set_down_tap(&self, t: Arc<dyn FlightTap>) { unimplemented!() } // no-op unless supports_down_tap()
    pub fn down_tap(&self) -> Option<Arc<dyn FlightTap>> { unimplemented!() }
    pub fn set_search_triple(&self, url: &str, key: &str, model: &str) { unimplemented!() } // guarded by supports_resp_hooks()
    pub fn take_triple(&self) -> Option<(String, String, String)> { unimplemented!() } // or peek clone; translate uses peek
    pub fn peek_triple(&self) -> Option<(String, String, String)> { unimplemented!() }
    // Legacy compatibility hooks only — do NOT call from proxy or sync into downstream tw (downstream reasoning = client original).
    pub fn set_reasoning_effort(&self, level: &str) { unimplemented!() }
    pub fn clear_reasoning_effort(&self) { unimplemented!() }
    pub fn peek_reasoning_effort(&self) -> Option<Option<String>> { unimplemented!() }
    pub fn arm_search_guard(&self, fixed_text: &str, on_hit: impl Fn(usize) + Send + Sync + 'static) { unimplemented!() } // guarded
    pub fn peek_guard(&self) -> Option<SearchGuardCfg> { unimplemented!() } // SearchGuardCfg { fixed_text, on_hit } per compiled pipeline/src/lib.rs
}

// Replaces ALL Go context keys (never serialized into HTTP headers):
#[derive(Clone)]
pub struct RequestMeta {
    pub translated: TranslatedKind,      // CtxKeyTranslated ("" -> Native)
    pub conv_id: String,                 // CtxKeyConvID ("" when unset)
    pub think: String,                   // CtxKeyThink (passthrough reasoning.effort verbatim)
    pub n2l: N2LMode,                    // CtxKeyNone2Low
    pub req_down: Option<Bytes>,         // CtxKeyReqDown (original Responses/Chat body bytes)
    pub search_replay: Option<SearchReplayCtx>, // CtxKeySearchReplay (read-only after translation)
    pub alpha_search: bool,              // CtxKeyAlphaSearch
    pub ctrl: Option<Arc<ResponseControl>>, // Some iff Go `w` is translatingWriter/chatTranslatingWriter; None on native/passthrough/alphaCapture
}
impl Default for RequestMeta { fn default() -> Self { unimplemented!() } }

pub struct ProxyRequest {
    pub method: Method, pub uri: Uri, pub headers: HeaderMap, pub body: Bytes,
    pub remote_addr: String, pub meta: RequestMeta, // remote_addr like "127.0.0.1:1234"; "" when unknown -> non-local
}
impl ProxyRequest {
    pub fn new(method: Method, path_and_query: &str, body: impl Into<Bytes>) -> Self { unimplemented!() }
    pub fn path(&self) -> &str { unimplemented!() }
    pub fn raw_query(&self) -> Option<&str> { unimplemented!() }
    pub fn header(&self, name: &str) -> &str { unimplemented!() } // first value, "" if absent (Go Header.Get)
    pub fn user_agent(&self) -> &str { unimplemented!() }
    // Internal r2 clone: fresh headers (only those supplied in `keep` inserted by caller), method POST, new path, new body, meta cloned+mutated
    pub fn internal_child(&self, path: &str, body: Bytes, headers: HeaderMap, meta: RequestMeta) -> Self { unimplemented!() }
    pub async fn from_axum(req: axum::extract::Request, remote_addr: String, meta: RequestMeta, max_body: usize) -> Result<Self, ProxyError> { unimplemented!() }
}

pub struct ProxyResponse { pub status: StatusCode, pub headers: HeaderMap, pub body: ByteStream }
impl ProxyResponse {
    pub fn from_bytes(status: u16, content_type: &str, body: impl Into<Bytes>) -> Self { unimplemented!() }
    pub fn stream(status: u16, headers: HeaderMap, s: impl futures::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static) -> Self { unimplemented!() }
    pub fn into_axum(self) -> axum::response::Response { unimplemented!() } // axum::body::Body::from_stream(self.body)
    pub fn from_axum(resp: axum::response::Response) -> Self { unimplemented!() } // resp.into_body() -> Body::into_data_stream()
    pub async fn collect(self, cap: usize) -> Result<(StatusCode, HeaderMap, Vec<u8>), ProxyError> { unimplemented!() } // cap exceeded -> Err
}

// ByteSink is the pure synchronous analog of Go http.ResponseWriter + http.Flusher for writer wrappers.
// Flush is a method boundary: each write() chunk is emitted downstream without extra buffering (callers flush per chunk).
pub trait ByteSink {
    fn set_header(&mut self, k: &str, v: &str); fn header(&self, k: &str) -> Option<String>; fn del_header(&mut self, k: &str);
    fn write_head(&mut self, status: u16);
    fn write(&mut self, data: &[u8]) -> usize; // returns bytes accepted (len(data) for in-memory/bridge sinks)
    fn flush(&mut self);
}
#[derive(Default)]
pub struct BufferSink { // exact analog of httptest.ResponseRecorder for unit tests
    pub headers: HeaderMap, pub status: u16, pub wrote_head: bool, pub head_writes: Vec<u16>, pub body: Vec<u8>, pub flushes: usize,
}
impl BufferSink { pub fn body_str(&self) -> String { unimplemented!() } pub fn into_response(self) -> ProxyResponse { unimplemented!() } }
impl ByteSink for BufferSink { /* set_header etc.; write_head records once into status/wrote_head, pushes every call into head_writes; write appends body */ }

// Head-once bridge from spawned pump into axum Response. Pump MUST send exactly one DownMsg::Head before any Chunk.
pub enum DownMsg { Head(u16, HeaderMap), Chunk(Bytes) }
pub struct BridgeHandle { pub rx: tokio::sync::mpsc::Receiver<DownMsg> }
pub fn bridge(channel_cap: usize) -> (tokio::sync::mpsc::Sender<DownMsg>, BridgeHandle) { unimplemented!() }
impl BridgeHandle {
    // Awaits first Head (502 JSON fallback if closed without Head), wraps remainder in mpsc stream of Bytes, tees/drop semantics preserved.
    pub async fn into_proxy_response(self) -> ProxyResponse { unimplemented!() }
    pub async fn into_axum_response(self) -> axum::response::Response { unimplemented!() }
}
// ProxyError (shared transport/pipeline error; each crate wraps its own errors into it or maps at boundary):
#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    #[error("{0}")] Message(String),
    #[error("io: {0}")] Io(#[from] std::io::Error),
    #[error("http client: {0}")] Http(#[from] reqwest::Error),
    #[error("json: {0}")] Json(#[from] serde_json::Error),
    #[error("cancelled")] Cancelled,
}
pub fn http_plain_error(status: u16, msg: &str) -> ProxyResponse { unimplemented!() } // CT text/plain; charset=utf-8, X-Content-Type-Options: nosniff, body msg+"\n". NARROW CONTRACTS ONLY (non-loopback local-only 403, Codex /alpha/search errors, router 404, console /__* handlers). NEVER on model transport/timeout/retry/in-stream/convertAlltoStream/bridge-closed errors.
pub fn write_responses_error(status: u16, typ: &str, msg: &str) -> ProxyResponse { unimplemented!() } // CT application/json (no charset), four-key body {"error":{"code":<code>,"message":<msg>,"param":null,"type":<typ>}}\n via openai_error_body: HTML-escaped strings, code="rate_limit_exceeded" for rate_limit_error/rate_limit_exceeded, code="server_error" for overloaded_error/api_error/server_error, code=null otherwise.
pub fn write_chat_error(status: u16, typ: &str, msg: &str) -> ProxyResponse { unimplemented!() } // same four-key OpenAI JSON body (openai_error_body), CT application/json, trailing \n — NOT a two-key {"type","message"} object
pub fn remote_addr_from_ext(connect: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>) -> String { unimplemented!() } // Some->to_string, None->""
pub fn query_first(raw: Option<&str>, key: &str) -> String { unimplemented!() } // url::form_urlencoded first match (Go Values.Get)
```

