# p429-translate API surface and Stage B reference

Package: `p429-translate` (`crates/translate/`), crate name `p429_translate`. Frozen Stage A deliverable. Stage B workers write `tests/{t_core,t_tools,t_adaptive,t_streams,t_search}.rs` against this document, `crates/translate/tests/support/mod.rs`, and `src/` without modifying `src/` or `support/`.

How to read this document:
- Section 1 lists every crate-root `pub` item and every `#[doc(hidden)] pub mod test_internals` item with exact signatures parsed directly from the compiled `src/*.rs` and re-exported `p429_pipeline/src/lib.rs` files, then maps Go unexported symbols, constants, types, and Go test helpers to their Rust paths.
- Section 2 lists every `pub` item in `crates/translate/tests/support/mod.rs` (`mod support;` in each `tests/t_*.rs` file) with usage examples.
- Sections 3 to 6 record golden suite verification and row counts, main-port `/alpha/search` routing evidence for Wave 4 proxy, exact `p429_config` mapping used, and cross-crate issue status.
- Types written in signatures as `Map<String, Value>` and `p429_translate::Map` are the same type (`serde_json::Map<String, serde_json::Value>`). `crate::TranslateError` in signatures is `p429_translate::TranslateError`. `SystemTime` is `std::time::SystemTime`, `Duration` is `std::time::Duration`, `Arc` is `std::sync::Arc`, `Mutex` on `BufferSink`/writer fields is `parking_lot::Mutex` where `parking_lot` is imported in `src/` (check `use` in struct's source module: `TranslateState` and writers use `parking_lot::Mutex` internally; `support` `CapturedRequests` and `RecordingFlightTap.down` are `parking_lot::Mutex`).

## Public and test_internals API surface

Every crate-root path below is `p429_translate::<name>`; every `test_internals` path below is `p429_translate::test_internals::<name>`. Signatures are copied verbatim from the compiled `crates/translate/src/*.rs` sources. Re-exported `p429_pipeline` and `p429_config` types are the actual compiled types from those crates.

Conventions used throughout:
- `Map` is `p429_translate::Map`, an alias for `serde_json::Map<String, serde_json::Value>`. Rust signatures that write `Map<String, Value>` or `crate::TranslateError` are the exact same types.
- `p429_translate` `src/` has no global mutable state (only immutable `LazyLock` regexes/constants). All watermark, config, and listener state lives per `TranslateState` / `SearchCutoffMap` / `ConfigState` instance.
- Errors implementing `std::error::Error` (`TranslateError`, `ProxyError`) render via `e.to_string()` with no added wrapper prefix for Go error strings (`TranslateError` uses `#[error("{0}")]` on its string variants and `#[error(transparent)]` for `ProxyError`).
- Byte slices: pass `&[u8]` (`req.body.as_ref()`, `b64_decode(...)`). `tw.write(&bytes)` returns `()` and `tw.write_bytes(&bytes)` returns `usize` (`p.len()`).

How signatures are presented:
- `pub fn ...` lists and `impl ...` blocks are reference signature declarations with bodies omitted (and generic `where` clauses on one line); they are not standalone modules to paste into a `.rs` file. Runnable copy-paste examples are in `### Concrete recipes for Go test idioms`, `### Envelope and SearchTriple field idioms`, and `### End-to-end usage examples with support` below, and all of them are compiled and executed in `tests/support_smoke.rs`.
- Paths written `crate::...` inside `src/` signatures are rendered below as `p429_translate::...` (the external crate-root path for the identical type).
- Unqualified types in signatures and their imports: `Config`, `ConfigState`, `RouteRule`, `SearchRoute`, `FastRoute`, `ConfigPresence` come from `p429_config`; `PlatformState` from `p429_platform`; `Value` from `serde_json` (`serde_json::Value`); `Map` or `Map<String, Value>` is `p429_translate::Map` = `serde_json::Map<String, Value>`; `Bytes` from `bytes::Bytes`; `HeaderMap`, `HeaderValue`, `Method`, `StatusCode`, `Uri` from `http` (or `axum::http`); `SystemTime`, `Duration` from `std::time`; `Arc` from `std::sync`; `BTreeMap`, `BTreeSet` from `std::collections`; `CancellationToken` from `tokio_util::sync`. All `p429_pipeline` types in signatures (`NextHandler`, `ProxyRequest`, `ProxyResponse`, `ProxyError`, `RequestMeta`, `ResponseControl`, `SearchTriple`, `SearchReplayCtx`, `SearchGuardCfg`, `N2LMode`, `TranslatedKind`, `WriterKind`, `BufferSink`, `FlightTap`, `ByteSink`) are re-exported at `p429_translate` root AND at `p429_pipeline` root. `EmitCallback` in `test_internals` signatures is `p429_translate::test_internals::EmitCallback` = `Arc<dyn Fn(String) + Send + Sync>`.

### Crate root functions and handlers (exact signatures)


All of the following are directly callable at `p429_translate::<fn_name>` without `test_internals`.

```rust
pub fn adaptive_thinking_is_default(model: &str) -> bool
pub fn alpha_find_snippets(text: &str, pattern: &str) -> String
pub fn alpha_html_title(page: &str) -> String
pub fn alpha_html_to_text(page: &str) -> String
pub fn alpha_literal_url(reference: &str) -> Result<String, p429_translate::TranslateError>
pub fn alpha_search_handler(state: Arc<p429_translate::TranslateState>, next: NextHandler) -> NextHandler
pub fn alpha_time_at(now_unix: i64, offset: &str) -> String
pub fn alpha_time_at_now(offset: &str) -> String
pub fn alpha_utc_offset_seconds(offset: &str) -> Option<i64>
pub fn anthropic_to_responses_object(msg: &Map<String, Value>, model: &str, reg: &ToolRegistry, triple: Option<&SearchTriple>, strip_thinking: bool) -> Map<String, Value>
pub fn anthropic_to_responses_object_opt(msg: &Map<String, Value>, model: &str, reg: Option<&ToolRegistry>, triple: Option<&SearchTriple>, strip_thinking: bool) -> Map<String, Value>
pub fn build_responses_usage(usage: Option<&Map<String, Value>>) -> Map<String, Value>
pub fn build_tool_registry(tools: &[Value]) -> ToolRegistry
pub fn canonical_json(m: Option<&Map<String, Value>>) -> String
pub fn canonical_json_value(v: &Value) -> String
pub fn canonicalize_args(raw: &str) -> String
pub fn canonicalize_tool_arguments(raw: &str) -> String
pub fn chat_completions_handler(state: Arc<p429_translate::TranslateState>, next: NextHandler) -> NextHandler
pub fn chat_to_responses(body: &Map<String, Value>) -> Map<String, Value>
pub fn codex_effort_to_anthropic(effort: &str) -> String
pub fn convert_input_to_messages(items: &[Value], reg: &ToolRegistry, req_triple: Option<&SearchTriple>, replay: Option<&mut SearchReplayCtx>) -> Result<Vec<Map<String, Value>>, p429_translate::TranslateError>
pub fn convert_input_to_messages_opt(items: &[Value], reg: Option<&ToolRegistry>, req_triple: Option<&SearchTriple>, replay: Option<&mut SearchReplayCtx>) -> Result<Vec<Map<String, Value>>, p429_translate::TranslateError>
pub fn custom_tool_input(arguments: &str) -> String
pub fn custom_tool_input_from_arguments(arguments: &str) -> String
pub fn decode_search_envelope(s: &str, mask: &[u8]) -> Option<(SearchTriple, Vec<Map<String, Value>>, SystemTime)>
pub fn decode_thinking_envelope(s: &str) -> Option<Map<String, Value>>
pub fn dsml_event_json(e: &DsmlEvent) -> Value
pub fn effective_key(route_api: &str, authorization_header: &str) -> String
pub fn effort_to_thinking_budget(effort: &str) -> i64
pub fn encode_search_envelope(t: Option<&SearchTriple>, use_blk: Option<&Map<String, Value>>, res_blk: Option<&Map<String, Value>>) -> String
pub fn encode_search_envelope_at(t: &SearchTriple, use_blk: &Map<String, Value>, res_blk: &Map<String, Value>, ts: i64) -> String
pub fn encode_search_envelope_with_ts(t: Option<&SearchTriple>, use_blk: Option<&Map<String, Value>>, res_blk: Option<&Map<String, Value>>, ts: i64) -> String
pub fn encode_thinking_envelope(block: &Map<String, Value>) -> String
pub fn golden_reg_json(reg: &ToolRegistry) -> Value
pub fn hold_search_echo(accum: &str) -> bool
pub fn hold_search_query_echo_text(accum: &str) -> bool
pub fn http_plain_error(status: u16, msg: &str) -> ProxyResponse
pub fn low_thinking_budget(max_tokens: i64) -> (i64, bool)
pub fn match_passthrough_responses_route<'a>(c: &'a Config, model: &str) -> Option<&'a RouteRule>
pub fn match_search_triple_for_request(c: &Config, model: &str, authorization: &str, fast_model: &str) -> Option<SearchTriple>
pub fn maybe_upgrade_off_to_low(body: &[u8], eff_model: &str, think_style: &str) -> (Vec<u8>, bool, bool)
pub fn new_search_triple(url: &str, model: &str, api: &str) -> SearchTriple
pub fn normalize_thinking_model_name(model: &str) -> String
pub fn predict_search_triple(c: &Config, authorization: &str, model: &str) -> Option<SearchTriple>
pub fn reasoning_explicitly_disabled(effort: &str) -> bool
pub fn responses_handler(state: Arc<p429_translate::TranslateState>, next: NextHandler) -> NextHandler
pub fn responses_has_web_search(body: &Map<String, Value>) -> bool
pub fn responses_router(state: Arc<p429_translate::TranslateState>, next: NextHandler) -> axum::Router<()>
pub fn responses_think_mode(body: &Map<String, Value>) -> String
pub fn responses_to_anthropic(body: &Map<String, Value>) -> Result<(Map<String, Value>, ToolRegistry), p429_translate::TranslateError>
pub fn responses_to_anthropic_triple(body: &Map<String, Value>, req_triple: Option<&SearchTriple>, replay: Option<&mut SearchReplayCtx>, think_style: &str, none2low: bool, allow_no_think: bool, keep_mid_dev: bool) -> Result<(Map<String, Value>, ToolRegistry, p429_pipeline::N2LMode), p429_translate::TranslateError>
pub fn responses_tools(body: &Map<String, Value>) -> Vec<Value>
pub fn sanitize_tool_input(name: &str, input: Option<&Map<String, Value>>) -> Option<Map<String, Value>>
pub fn sanitize_tool_input_json(name: &str, raw: &str) -> String
pub fn sanitize_tool_use_input(name: &str, input: Option<&Map<String, Value>>) -> Option<Map<String, Value>>
pub fn sanitize_tool_use_input_json(name: &str, raw: &str) -> String
pub async fn serve_alpha_search(state: Arc<p429_translate::TranslateState>, next: NextHandler, req: ProxyRequest) -> Result<ProxyResponse, ProxyError>
pub async fn serve_chat_completions(state: Arc<p429_translate::TranslateState>, next: NextHandler, req: ProxyRequest) -> Result<ProxyResponse, ProxyError>
pub async fn serve_responses(state: Arc<p429_translate::TranslateState>, next: NextHandler, req: ProxyRequest) -> Result<ProxyResponse, ProxyError>
pub fn split_dsml_text(text: &str) -> Vec<DsmlEvent>
pub fn strip_kimi_preamble(text: &str) -> String
pub fn strip_kimi_search_preamble(text: &str) -> String
pub fn strip_search_blocks_in_body(body: &[u8]) -> (Vec<u8>, usize, bool)
pub fn strip_search_echo(text: &str) -> String
pub fn strip_search_query_echo(text: &str) -> String
pub fn t_reg_json(reg: &ToolRegistry) -> Value
pub fn thinking_cannot_be_disabled(model: &str) -> bool
pub fn tool_call_item_from_registry(reg: Option<&ToolRegistry>, item_id: &str, status: &str, call_id: &str, chat_name: &str, arguments: &str) -> Map<String, Value>
pub fn tool_call_item_id(reg: Option<&ToolRegistry>, call_id: &str, chat_name: &str) -> String
pub fn uses_adaptive_thinking(model: &str) -> bool
pub fn write_chat_error(status: u16, typ: &str, msg: &str) -> ProxyResponse
pub fn write_responses_error(status: u16, typ: &str, msg: &str) -> ProxyResponse
```

Alias re-exports at crate root (callable under both the alias name and the original name, with identical types):
- `p429_translate::canonicalize_args` is an alias of `p429_translate::canonicalize_tool_arguments` (both `pub` at crate root): identical signature and behavior, callable as `canonicalize_args(...)` with the `pub fn canonicalize_args(raw: &str) -> String` signature shown above.
- `p429_translate::custom_tool_input` is an alias of `p429_translate::custom_tool_input_from_arguments` (both `pub` at crate root): identical signature and behavior, callable as `custom_tool_input(...)` with the `pub fn custom_tool_input(arguments: &str) -> String` signature shown above.
- `p429_translate::golden_reg_json` is an alias of `p429_translate::t_reg_json` (both `pub` at crate root): identical signature and behavior, callable as `golden_reg_json(...)` with the `pub fn golden_reg_json(reg: &ToolRegistry) -> Value` signature shown above.
- `p429_translate::hold_search_echo` is an alias of `p429_translate::hold_search_query_echo_text` (both `pub` at crate root): identical signature and behavior, callable as `hold_search_echo(...)` with the `pub fn hold_search_echo(accum: &str) -> bool` signature shown above.
- `p429_translate::sanitize_tool_input` is an alias of `p429_translate::sanitize_tool_use_input` (both `pub` at crate root): identical signature and behavior, callable as `sanitize_tool_input(...)` with the `pub fn sanitize_tool_input(name: &str, input: Option<&Map<String, Value>>) -> Option<Map<String, Value>>` signature shown above.
- `p429_translate::sanitize_tool_input_json` is an alias of `p429_translate::sanitize_tool_use_input_json` (both `pub` at crate root): identical signature and behavior, callable as `sanitize_tool_input_json(...)` with the `pub fn sanitize_tool_input_json(name: &str, raw: &str) -> String` signature shown above.
- `p429_translate::strip_kimi_preamble` is an alias of `p429_translate::strip_kimi_search_preamble` (both `pub` at crate root): identical signature and behavior, callable as `strip_kimi_preamble(...)` with the `pub fn strip_kimi_preamble(text: &str) -> String` signature shown above.
- `p429_translate::strip_search_echo` is an alias of `p429_translate::strip_search_query_echo` (both `pub` at crate root): identical signature and behavior, callable as `strip_search_echo(...)` with the `pub fn strip_search_echo(text: &str) -> String` signature shown above.

Handler and server entry notes:
- `responses_handler(state: Arc<TranslateState>, next: NextHandler) -> NextHandler`, `chat_completions_handler(...)`, and `alpha_search_handler(...)` return `NextHandler` closures running the corresponding Go handler body (`serveResponses`, `serveChatCompletions`, `AlphaSearchHandler`). Like Go's handlers, they do not inspect `req.path()` for dispatch (only `match_passthrough_responses_route` precheck inside `serveResponses` decides passthrough vs translation). Call them with any path or via `responses_router`.
- Direct async entries: `serve_responses(state, next, req).await`, `serve_chat_completions(state, next, req).await`, `serve_alpha_search(state, next, req).await` all return `Result<ProxyResponse, ProxyError>`. On mock `next` returning `Err(ProxyError)` (`next(r2).await` error), the translation branch returns HTTP 502 with protocol error JSON (Go `next` cannot return an error object, so upstream connection errors in Go arrive as 502 from `main handler`); the passthrough branch returns `http_plain_error(502, e.to_string())`.
- `responses_router(state: Arc<TranslateState>, next: NextHandler) -> axum::Router<()>` registers `/v1/responses`, `/responses`, `/v1/alpha/search`, `/alpha/search`, `/v1/chat/completions`, `/chat/completions` via `axum::routing::any` plus a fallback returning `http_plain_error(404, "404 page not found")` (body `"404 page not found\n"`, `text/plain; charset=utf-8`, `x-content-type-options: nosniff`). Axum handlers read peer address from `ConnectInfo<SocketAddr>`/`SocketAddr` extensions and default to `127.0.0.1:12345` when no extension is present (so `router.oneshot` without extensions is treated as local loopback, while `testkit::remote_req(..., "192.0.2.9:1234", ...)` and real `into_make_service_with_connect_info` peers get 403).
- `ByteSink` is a trait on `BufferSink`. Methods on writers are inherent (`tw.write`, `tw.finish`, `tw.set_status`, `tw.sink`). To call `tw.sink().header(k)` or `tw.sink().write_head(...)` bring `p429_pipeline::ByteSink` (or `p429_translate::ByteSink`) into scope.

### Crate root constants, type aliases, and re-exported aliases


```rust
pub const N2L_NONE: i32 = 0;
pub const N2L_STEALTH: i32 = 1;
pub const N2L_TRY_ON: i32 = 2;
pub const TRANSLATED_CHAT: &str = "chat";
pub const TRANSLATED_RESPONSES: &str = "responses";
pub const TRANSLATED_RESPONSES_RAW: &str = "responses-raw";
pub type Map = serde_json::Map<String, serde_json::Value>;
```

`EmitCallback` is at `p429_translate::test_internals::EmitCallback`: `pub type EmitCallback = Arc<dyn Fn(String) + Send + Sync>;`.

### Crate root structs, enums, and their methods


Method signatures are listed inside `impl Type { ... }` blocks without bodies. All listed methods are `pub` (including `pub async fn` where marked).

`p429_translate::TranslateState` (defined in `src/responses.rs`):

```rust
pub struct TranslateState {
    pub config: Arc<ConfigState>,
    pub platform: Arc<PlatformState>,
}
// Non-pub fields (construct via new/Default, do not use struct literal): cutoff, responses_srv
```

```rust
impl TranslateState {
    pub fn new(config: Arc<ConfigState>, platform: Arc<PlatformState>) -> Self
    pub fn search_cutoff_for(&self, conv_id: &str) -> Option<SystemTime>
    pub fn learn_search_cutoff(&self, conv_id: &str, ts: SystemTime)
    pub fn reconcile_responses_server(&self, listen: &str, next: NextHandler) -> std::io::Result<Option<std::net::SocketAddr>>
    pub fn responses_bound_addr(&self) -> Option<std::net::SocketAddr>
    pub fn shutdown_responses_server(&self)
}
```

`p429_translate::SearchCutoffMap` (defined in `src/responses.rs`):

```rust

#[derive(Debug, Default)]
pub struct SearchCutoffMap {
}
// Non-pub fields (construct via new/Default, do not use struct literal): inner
```

```rust
impl SearchCutoffMap {
    pub fn new() -> Self
    pub fn cutoff_for(&self, conv_id: &str) -> Option<SystemTime>
    pub fn learn(&self, conv_id: &str, ts: SystemTime)
    pub fn clear(&self)
}
```

`p429_translate::ToolSpec` (defined in `src/responses_tools.rs`):

```rust

#[derive(Clone, Debug, PartialEq)]
pub struct ToolSpec {
    pub kind: ToolKind,
    pub name: String,
    pub namespace: String,
    pub chat_name: String,
    pub anth_tool: Map<String, Value>,
}
```

`p429_translate::ToolRegistry` (defined in `src/responses_tools.rs`):

```rust

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolRegistry {
    pub specs: BTreeMap<String, ToolSpec>,
    pub ns_index: BTreeMap<String, String>,
    pub tools: Vec<Value>,
}
```

```rust
impl ToolRegistry {
    pub fn lookup(&self, chat_name: &str) -> Option<&ToolSpec>
    pub fn is_custom_tool(&self, chat_name: &str) -> bool
    pub fn chat_name_for_function(&self, name: &str, namespace: &str) -> String
    pub fn add_tool(&mut self, chat_name: &str, spec: ToolSpec, anth_tool: Map<String, Value>)
    pub fn add_function_tool(&mut self, tool: &Map<String, Value>, namespace: &str)
    pub fn add_custom_tool(&mut self, tool: &Map<String, Value>)
    pub fn add_namespace_custom_tool(&mut self, tool: &Map<String, Value>, namespace: &str)
    pub fn add_custom_named_tool(&mut self, tool: &Map<String, Value>, namespace: &str)
    pub fn add_tool_search_tool(&mut self)
    pub fn add_namespace_tool(&mut self, tool: &Map<String, Value>)
}
```

`p429_translate::TranslatingWriter` (defined in `src/responses_stream.rs`):

```rust
pub struct TranslatingWriter {
    pub sink: BufferSink,
    pub client_stream: bool,
    pub model: String,
    pub reg: Option<ToolRegistry>,
    pub triple: Option<SearchTriple>,
    pub strip_thinking: bool,
    pub header: HeaderMap,
    pub status: u16,
    pub mode: Mode,
    pub buf: Vec<u8>,
    pub conv: AnthToRespStream,
    pub head_written: bool,
    pub down_tap: Option<Arc<dyn FlightTap>>,
    pub guard_text: String,
    pub guard_on_hit: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    pub ctrl: Option<Arc<ResponseControl>>,
}
// Non-pub fields (construct via new/Default, do not use struct literal): last_applied_triple, last_applied_effort, guard_applied_from_ctrl
```

```rust
impl TranslatingWriter {
    pub fn new(client_stream: bool, model: &str, reg: Option<ToolRegistry>) -> Self
    pub fn set_ctrl(&mut self, ctrl: Arc<ResponseControl>)
    pub fn set_down_tap(&mut self, tap: Arc<dyn FlightTap>)
    pub fn set_conv_strip_thinking(&mut self, v: bool)
    pub fn set_strip_thinking(&mut self, v: bool)
    pub fn set_search_triple(&mut self, url: &str, api: &str, model: &str)
    pub fn set_reasoning_echo(&mut self, reasoning: Option<Map<String, Value>>)
    pub fn set_reasoning_effort(&mut self, level: &str)
    pub fn clear_reasoning_effort(&mut self)
    pub fn arm_search_guard(&mut self, fixed_text: &str, on_hit: impl Fn(usize) + Send + Sync + 'static)
    pub fn arm_search_guard_arc(&mut self, fixed_text: &str, on_hit: Arc<dyn Fn(usize) + Send + Sync>)
    pub fn sync_from_ctrl(&mut self)
    pub fn set_status(&mut self, status: u16)
    pub fn headers_mut(&mut self) -> &mut HeaderMap
    pub fn sink(&self) -> &BufferSink
    pub fn sink_mut(&mut self) -> &mut BufferSink
    pub fn take_pending_bytes(&mut self) -> Vec<u8>
    pub fn down_tap_handle(&self) -> Option<Arc<dyn FlightTap>>
    pub fn write(&mut self, p: &[u8])
    pub fn write_bytes(&mut self, p: &[u8]) -> usize
    pub fn handle_sse_block(&mut self, block: &[u8])
    pub fn write_dst_header(&mut self, status: u16, content_type: &str)
    pub fn finish(&mut self)
    pub fn finish_buffered(&mut self)
    pub fn guard_body(&mut self, mut resp: Map<String, Value>, orig: &[u8]) -> Vec<u8>
}
```

`p429_translate::ChatTranslatingWriter` (defined in `src/chat_stream.rs`):

```rust
pub struct ChatTranslatingWriter {
    pub sink: BufferSink,
    pub client_stream: bool,
    pub model: String,
    pub header: HeaderMap,
    pub status: u16,
    pub mode: crate::responses_stream::Mode,
    pub buf: Vec<u8>,
    pub conv: AnthToChatStream,
    pub head_written: bool,
    pub strip_thinking: bool,
    pub down_tap: Option<Arc<dyn FlightTap>>,
    pub ctrl: Option<Arc<ResponseControl>>,
}
```

```rust
impl ChatTranslatingWriter {
    pub fn new(client_stream: bool, include_usage: bool, model: &str) -> Self
    pub fn set_strip_thinking(&mut self, v: bool)
    pub fn set_conv_strip_thinking(&mut self, v: bool)
    pub fn set_ctrl(&mut self, ctrl: Arc<ResponseControl>)
    pub fn sync_from_ctrl(&mut self)
    pub fn set_down_tap(&mut self, tap: Arc<dyn FlightTap>)
    pub fn set_status(&mut self, status: u16)
    pub fn headers_mut(&mut self) -> &mut HeaderMap
    pub fn sink(&self) -> &BufferSink
    pub fn sink_mut(&mut self) -> &mut BufferSink
    pub fn take_pending_bytes(&mut self) -> Vec<u8>
    pub fn down_tap_handle(&self) -> Option<Arc<dyn FlightTap>>
    pub fn write(&mut self, p: &[u8])
    pub fn write_bytes(&mut self, p: &[u8]) -> usize
    pub fn handle_sse_block(&mut self, block: &[u8])
    pub fn write_dst_header(&mut self, status: u16, content_type: &str)
    pub fn finish(&mut self)
    pub fn finish_buffered(&mut self)
}
```

`p429_translate::AnthToRespStream` (defined in `src/responses_stream.rs`):

```rust
pub struct AnthToRespStream {
    pub model: String,
    pub reg: Option<ToolRegistry>,
    pub response_id: String,
    pub response_started: bool,
    pub completed: bool,
    pub next_output_index: i64,
    pub blocks: BTreeMap<i64, BlockState>,
    pub items: Vec<Map<String, Value>>,
    pub usage: Map<String, Value>,
    pub stop_reason: String,
    pub triple: Option<SearchTriple>,
    pub last_search_use: Option<Map<String, Value>>,
    pub pending_citations: Vec<WebCitation>,
    pub strip_thinking: bool,
    pub reasoning: Option<Map<String, Value>>,
    pub dsml_call_seq: i64,
    pub seq: i64,
    pub search_used: bool,
    pub search_sources: usize,
}
// Non-pub fields (construct via new/Default, do not use struct literal): emit_cb, outbox
```

```rust
impl AnthToRespStream {
    pub fn new(emit: Option<EmitCallback>, model: &str, reg: Option<ToolRegistry>) -> Self
    pub fn with_emitter<F>(emit: F, model: &str, reg: Option<ToolRegistry>) -> Self where F: Fn(String) + Send + Sync + 'static
    pub fn take_outbox(&mut self) -> Vec<String>
    pub fn send(&mut self, ev: String)
    pub fn event(&mut self, event: &str, data: &Map<String, Value>) -> String
    pub fn output_item_added(&mut self, output_index: i64, item: &Map<String, Value>) -> String
    pub fn output_item_done(&mut self, output_index: i64, item: &Map<String, Value>) -> String
    pub fn response_skeleton(&self, status: &str) -> Map<String, Value>
    pub fn handle_event(&mut self, event: &str, data: &Map<String, Value>)
    pub fn handle_message_start(&mut self, msg: Option<&Map<String, Value>>)
    pub fn alloc_output_index(&mut self) -> i64
    pub fn emit_text_start(&mut self, bs: &mut BlockState)
    pub fn emit_text_chunk(&mut self, bs: &mut BlockState, t: &str)
    pub fn emit_text_delta(&mut self, bs: &mut BlockState, t: &str)
    pub fn finish_text_item(&mut self, bs: &mut BlockState)
    pub fn consume_dsml(&mut self, bs: &mut BlockState, evs: Vec<DsmlEvent>)
    pub fn emit_dsml_call(&mut self, call: &DsmlCall, idx: i64)
    pub fn handle_block_start(&mut self, index: i64, cb: Option<&Map<String, Value>>)
    pub fn handle_block_delta(&mut self, index: i64, delta: Option<&Map<String, Value>>)
    pub fn handle_block_stop(&mut self, index: i64)
    pub fn handle_message_stop(&mut self)
    pub fn handle_error(&mut self, data: &Map<String, Value>)
    pub fn empty_search(&self) -> bool
    pub fn build_final_response(&self) -> Map<String, Value>
}
```

`p429_translate::AnthToChatStream` (defined in `src/chat_stream.rs`):

```rust
pub struct AnthToChatStream {
    pub model: String,
    pub id: String,
    pub include_usage: bool,
    pub started: bool,
    pub completed: bool,
    pub error_type: String,
    pub error_msg: String,
    pub blocks: BTreeMap<i64, ChatBlockState>,
    pub next_tool_index: i64,
    pub content: String,
    pub reasoning: String,
    pub tool_calls: Vec<Map<String, Value>>,
    pub usage: Map<String, Value>,
    pub stop_reason: String,
    pub strip_thinking: bool,
}
// Non-pub fields (construct via new/Default, do not use struct literal): emit_cb, outbox
```

```rust
impl AnthToChatStream {
    pub fn new(emit: Option<p429_translate::responses_stream::EmitCallback>, model: &str, include_usage: bool) -> Self
    pub fn with_emitter<F>(emit: F, model: &str, include_usage: bool) -> Self where F: Fn(String) + Send + Sync + 'static
    pub fn take_outbox(&mut self) -> Vec<String>
    pub fn chunk(&self, delta: Map<String, Value>, finish: Value) -> Map<String, Value>
    pub fn send(&mut self, m: Map<String, Value>)
    pub fn send_done(&mut self)
    pub fn handle_event(&mut self, event: &str, data: &Map<String, Value>)
    pub fn handle_message_start(&mut self, msg: Option<&Map<String, Value>>)
    pub fn handle_block_start(&mut self, index: i64, cb: Option<&Map<String, Value>>)
    pub fn emit_text(&mut self, t: &str)
    pub fn handle_block_delta(&mut self, index: i64, delta: Option<&Map<String, Value>>)
    pub fn handle_block_stop(&mut self, index: i64)
    pub fn handle_message_stop(&mut self)
    pub fn handle_error(&mut self, data: &Map<String, Value>)
    pub fn finish_reason(&self) -> &'static str
    pub fn build_chat_completion(&self) -> Map<String, Value>
}
```

`p429_translate::ThinkingStripper` (defined in `src/off2low.rs`):

```rust

#[derive(Clone, Debug)]
pub struct ThinkingStripper {
    pub sse: bool,
    pub pending: Vec<u8>,
    pub dropped: BTreeSet<i64>,
    pub renum: BTreeMap<i64, i64>,
    pub next_new: i64,
    pub buf: Vec<u8>,
    pub stripped: usize,
}
```

```rust
impl ThinkingStripper {
    pub fn new(content_type: &str) -> Self
    pub fn feed(&mut self, data: &[u8]) -> Vec<u8>
    pub fn feed_line(&mut self, line: &[u8]) -> Option<Vec<u8>>
    pub fn flush(&mut self) -> Vec<u8>
}
```

`p429_translate::DsmlScanner` (defined in `src/dsml.rs`):

```rust

#[derive(Clone, Debug, Default)]
pub struct DsmlScanner {
    pub buf: String,
    pub in_env: bool,
}
```

```rust
impl DsmlScanner {
    pub fn new() -> Self
    pub fn feed(&mut self, s: &str) -> Vec<DsmlEvent>
    pub fn flush(&mut self) -> Vec<DsmlEvent>
}
```

`p429_translate::DsmlCall` (defined in `src/dsml.rs`):

```rust

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DsmlCall {
    pub name: String,
    pub args: Map<String, Value>,
}
```

`p429_translate::DsmlEvent` (defined in `src/dsml.rs`):

```rust

#[derive(Clone, Debug, PartialEq)]
pub struct DsmlEvent {
    pub kind: DsmlEventKind,
    pub text: String,
    pub call: DsmlCall,
}
```

`p429_translate::ToolKind`:

```rust

#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[repr(i32)]
pub enum ToolKind {
    Function = 0,
    Namespace = 1,
    Custom = 2,
    ToolSearch = 3,
    WebSearch = 4,
}
```
Exact Go iota discriminants (`.baseline/go-src/internal/translate/responses_tools.go:115-118`): `Function = 0`, `Namespace = 1`, `Custom = 2`, `ToolSearch = 3`. `WebSearch = 4` is present on the Rust enum for completeness and is never stored in `ToolRegistry::specs` (Go has no `tkWebSearch`).

`p429_translate::Mode`:

```rust

#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[repr(i32)]
pub enum Mode {
    Undecided = 0,
    SSE = 1,
    Buffered = 2,
}
```
`Mode` is `#[repr(i32)]` and implements `PartialEq<i32>` and `i32: PartialEq<Mode>`, so both `x == Mode::SSE` (or `DsmlEventKind::Text`) and `x == MODE_SSE` / `x == DSML_TEXT_EVENT` / `x == 1` compile and compare discriminants.

`p429_translate::DsmlEventKind`:

```rust

#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[repr(i32)]
pub enum DsmlEventKind {
    Text = 0,
    Call = 1,
}
```
`DsmlEventKind` is `#[repr(i32)]` and implements `PartialEq<i32>` and `i32: PartialEq<DsmlEventKind>`, so both `x == Mode::SSE` (or `DsmlEventKind::Text`) and `x == MODE_SSE` / `x == DSML_TEXT_EVENT` / `x == 1` compile and compare discriminants.

`p429_translate::TranslateError`:

```rust

#[derive(Debug, thiserror::Error)]
pub enum TranslateError {
    InvalidRequest(String),
    Pipeline(#[from] ProxyError),
    Other(String),
}
```
Variants are constructed as `TranslateError::InvalidRequest(msg)`, `TranslateError::Pipeline(proxy_err)`, `TranslateError::Other(msg)`. `#[from] ProxyError` converts `ProxyError` into `TranslateError::Pipeline`.

### Re-exported `p429_pipeline` types, traits, and enums at crate root


These types, traits, and aliases are re-exported from `p429-pipeline` at `p429_translate::` (identical types also reachable as `p429_pipeline::...`; integration tests may import either path). Exact signatures below come from `crates/pipeline/src/lib.rs`.

Type aliases:

```rust
pub type NextHandler = Arc<dyn Fn(ProxyRequest) -> SharedFut<Result<ProxyResponse, ProxyError>> + Send + Sync>;
pub type SharedFut<T> = futures::future::BoxFuture<'static, T>;
pub type Map = serde_json::Map<String, serde_json::Value>;  // p429_translate::Map
```
Note `NextHandler` takes `ProxyRequest` by value and returns `SharedFut<Result<ProxyResponse, ProxyError>>` (`BoxFuture<'static, ...>`). Construct handlers with `Arc::new(move |req: ProxyRequest| Box::pin(async move { ... }))`.

`ByteSink` trait (import `ByteSink` with `use p429_translate::ByteSink;` or `use p429_pipeline::ByteSink;` to call its methods on `BufferSink` or `Arc<dyn FlightTap>`):

```rust
pub trait ByteSink {
    fn set_header(&mut self, k: &str, v: &str);
    fn header(&self, k: &str) -> Option<String>;
    fn del_header(&mut self, k: &str);
    fn write_head(&mut self, status: u16);
    fn write(&mut self, data: &[u8]) -> usize;
    fn flush(&mut self);
}
```

`FlightTap` trait (import `FlightTap` with `use p429_translate::FlightTap;` or `use p429_pipeline::FlightTap;` to call its methods on `BufferSink` or `Arc<dyn FlightTap>`):

```rust
pub trait FlightTap {
    fn append_content_down(&self, data: &[u8]);
    fn refresh_archived_down(&self);
}
```

`p429_translate::N2LMode` (also `p429_pipeline::N2LMode`):

```rust

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)] #[repr(i32)]
pub enum N2LMode {
    None = 0,
    Stealth = 1,
    TryOn = 2,
}
```

Methods on `N2LMode` (`None` = 0, `Stealth` = 1, `TryOn` = 2):

```rust
impl N2LMode {
    pub fn from_i32(v: i32) -> Self
    pub fn to_i32(self) -> i32
}
```

`p429_translate::TranslatedKind` (also `p429_pipeline::TranslatedKind`):

```rust

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TranslatedKind {
    Native,
    Responses,
    ResponsesRaw,
    Chat,
}
```

Methods on `TranslatedKind` (`as_str()` returns `""`, `"responses"`, `"responses-raw"`, `"chat"` matching Go `TranslatedKind` strings):

```rust
impl TranslatedKind {
    pub fn as_str(self) -> &'static str
    pub fn from_label(s: &str) -> Self
}
```

`p429_translate::WriterKind` (also `p429_pipeline::WriterKind`):

```rust

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriterKind {
    Native,
    ResponsesTranslate,
    ChatTranslate,
    Capture,
}
```

`p429_translate::ProxyError` (also `p429_pipeline::ProxyError`):

```rust

#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    Message(String),
    Io(#[from] std::io::Error),
    Http(#[from] reqwest::Error),
    Json(#[from] serde_json::Error),
    Cancelled,
}
```

`ProxyError` Display strings (`e.to_string()`): `Message(m)` -> `m` verbatim (`#[error("{0}")]`); `Io(e)` -> `"io: {e}"`; `Http(e)` -> `"http client: {e}"`; `Json(e)` -> `"json: {e}"`; `Cancelled` -> `"cancelled"`. Also implements `From<ProxyError> for std::io::Error` (kind `Other`, message `e.to_string()`).

`p429_translate::RequestMeta`:

```rust

#[derive(Clone)]
pub struct RequestMeta {
    pub translated: TranslatedKind,
    pub conv_id: String,
    pub think: String,
    pub n2l: N2LMode,
    pub req_down: Option<Bytes>,
    pub search_replay: Option<SearchReplayCtx>,
    pub alpha_search: bool,
    pub ctrl: Option<Arc<ResponseControl>>,
    pub cancel: CancellationToken,
}
```

`p429_translate::ProxyRequest`:

```rust
pub struct ProxyRequest {
    pub method: Method,
    pub uri: Uri,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub remote_addr: String,
    pub meta: RequestMeta,
}
```

```rust
impl ProxyRequest {
    pub fn new(method: Method, path_and_query: &str, body: impl Into<Bytes>) -> Self
    pub fn path(&self) -> &str
    pub fn raw_query(&self) -> Option<&str>
    pub fn header(&self, name: &str) -> &str
    pub fn user_agent(&self) -> &str
    pub fn internal_child(&self, path: &str, body: Bytes, headers: HeaderMap, meta: RequestMeta) -> Self
    pub async fn from_axum(req: axum::extract::Request, remote_addr: String, meta: RequestMeta, max_body: usize) -> Result<Self, ProxyError>
    pub fn into_axum(self) -> axum::extract::Request
}
```

`p429_translate::ProxyResponse`:

```rust
pub struct ProxyResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: ByteStream,
}
```

```rust
impl ProxyResponse {
    pub fn from_bytes(status: u16, content_type: &str, body: impl Into<Bytes>) -> Self
    pub fn from_parts(status: u16, headers: HeaderMap, body: Vec<u8>) -> Self
    pub fn empty(status: u16) -> Self
    pub fn stream(status: u16, headers: HeaderMap, s: impl futures::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static) -> Self
    pub fn into_axum(self) -> axum::response::Response
    pub fn from_axum(resp: axum::response::Response) -> Self
    pub async fn collect(self, cap: usize) -> Result<(StatusCode, HeaderMap, Vec<u8>), ProxyError>
}
```
`ProxyResponse::body` stream items are `Result<bytes::Bytes, std::io::Error>`. `status` is `http::StatusCode` (call `.as_u16()`). `collect(self, cap: usize).await` returns `Result<(StatusCode, HeaderMap, Vec<u8>), ProxyError>` and returns `Err` if a body chunk errors or total bytes exceed `cap`.

`p429_translate::ResponseControl`:

```rust
pub struct ResponseControl {
    pub kind: WriterKind,
}
// Non-pub fields (construct via new/Default, do not use struct literal): inner
```

```rust
impl ResponseControl {
    pub fn new(kind: WriterKind) -> Self
    pub fn supports_down_tap(&self) -> bool
    pub fn supports_resp_hooks(&self) -> bool
    pub fn set_down_tap(&self, t: Arc<dyn FlightTap>)
    pub fn down_tap(&self) -> Option<Arc<dyn FlightTap>>
    pub fn set_search_triple(&self, url: &str, api: &str, model: &str)
    pub fn peek_triple(&self) -> Option<(String, String, String)>
    pub fn take_triple(&self) -> Option<(String, String, String)>
    pub fn set_reasoning_effort(&self, level: &str)
    pub fn clear_reasoning_effort(&self)
    pub fn peek_reasoning_effort(&self) -> Option<Option<String>>
    pub fn arm_search_guard(&self, fixed_text: &str, on_hit: impl Fn(usize) + Send + Sync + 'static)
    pub fn peek_guard(&self) -> Option<SearchGuardCfg>
    pub fn snapshot(&self) -> RespCtrlState
}
```
Argument-order trap: `ResponseControl::set_search_triple(&self, url, api, model)` takes `(url, api, model)` and is gated by `supports_resp_hooks()` (`WriterKind::ResponsesTranslate` only). `supports_down_tap()` is true for `ResponsesTranslate` and `ChatTranslate`. `peek_reasoning_effort()` returns `Option<Option<String>>`: outer `None` = never touched, `Some(None)` = cleared (`clear_reasoning_effort()`), `Some(Some(l))` = level `l`.

`p429_translate::SearchTriple`:

```rust

#[derive(Debug, Clone)]
pub struct SearchTriple {
    pub url: String,
    pub model: String,
    pub key_h: String,
}
// Non-pub fields (construct via new/Default, do not use struct literal): mask
```

```rust
impl SearchTriple {
    pub fn new(url: &str, model: &str, api: &str) -> Self
    pub fn mask(&self) -> &[u8]
    pub fn has_mask(&self) -> bool
    pub fn set_mask_from_api(&mut self, api: &str)
    pub fn same_origin(&self, other: &Self) -> bool
}
```
`SearchTriple::new(url, model, api)` takes `(url, model, api)`. `mask()` is a method returning `&[u8]` (Go field `t.mask` maps to `t.mask()`). Struct literal construction is not available outside `pipeline` because `mask` is private: use `SearchTriple::new(...)` or `test_internals::search_triple_literal(url, model, key_h)` for Go `&SearchTriple{URL, Model, KeyH}` with empty `mask`.

`p429_translate::SearchReplayCtx`:

```rust

#[derive(Debug, Clone, Default)]
pub struct SearchReplayCtx {
    pub conv_id: String,
    pub proactive_cutoff: usize,
    pub restored: Vec<std::time::SystemTime>,
}
```

`p429_translate::SearchGuardCfg`:

```rust

#[derive(Clone)]
pub struct SearchGuardCfg {
    pub fixed_text: String,
    pub on_hit: Arc<dyn Fn(usize) + Send + Sync>,
}
```

`p429_translate::BufferSink`:

```rust
pub struct BufferSink {
    pub headers: HeaderMap,
    pub status: u16,
    pub wrote_head: bool,
    pub head_writes: Vec<u16>,
    pub body: Vec<u8>,
    pub flushes: usize,
}
```

```rust
impl BufferSink {
    pub fn new() -> Self
    pub fn body_str(&self) -> String
    pub fn into_response(self) -> ProxyResponse
    pub fn to_proxy_response(&self) -> ProxyResponse
}
```
`BufferSink` mirrors Go `httptest.ResponseRecorder`: `write` auto-calls `write_head(200)` when `wrote_head == false`. `write_head` pushes to `head_writes` and sets `status`/`wrote_head` only the first time (`wrote_head == false`). Call `tw.sink().body_str()` for UTF-8 lossy body text, or `tw.sink().header(k)` with `ByteSink` in scope for Go `rec.Header().Get(k)`.

### `#[doc(hidden)] pub mod test_internals`


Import pattern: `use p429_translate::test_internals as ti;` then `ti::<name>`, or `use p429_translate::test_internals::{...};`. Everything below is `pub` inside `p429_translate::test_internals`.

#### `test_internals` constants (exact declarations)


Note type difference: `N2L_NONE`/`N2L_STEALTH`/`N2L_TRY_ON` at crate root are `i32`, while `N2LNone`/`N2LStealth`/`N2LTryOn` in `test_internals` are `N2LMode` constants (`assert_eq!(n2l, N2LStealth)` or `assert_eq!(n2l.to_i32(), N2L_STEALTH)`). `DSML_TEXT_EVENT`/`DSML_CALL_EVENT` are `i32` and compare directly to `DsmlEventKind` thanks to `PartialEq<i32>`.

```rust
pub const ALPHA_SEARCH_CAPTURE_MAX: usize = 32 << 20;
pub const ALPHA_SEARCH_HTTP_TIMEOUT_SECS: u64 = 20;
pub const ALPHA_SEARCH_INSTRUCTIONS: &str = "You are the web-search backend of a coding agent. Execute the requested web searches now with the web_search tool, then reply with a concise, factual summary of what you found. Include the source URLs inline. Do not ask clarifying questions. Write the summary in the same language as the user's request.";
pub const ALPHA_SEARCH_MAX_BODY: usize = 8 << 20;
pub const ALPHA_SEARCH_PAGE_MAX: usize = 2 << 20;
pub const ALPHA_SEARCH_TEXT_MAX: usize = 20000;
pub const BASE64ISH_MIN_BYTES: usize = 16 * 1024;
pub const CBK_DROPPED: i32 = 3;
pub const CBK_TEXT: i32 = 0;
pub const CBK_THINKING: i32 = 1;
pub const CBK_TOOL_USE: i32 = 2;
pub const CHAT_COMPLETION_ID_PREFIX: &str = "chatcmpl-";
pub const CHAT_TOOL_NAME_MAX_LEN: usize = 64;
pub const CUSTOM_TOOL_INPUT_DESC: &str = "Raw string input for the original custom tool. Preserve formatting exactly and follow the original tool definition embedded in the description.";
pub const CUSTOM_TOOL_INPUT_FIELD: &str = "input";
pub const CUSTOM_TOOL_METADATA_HEAD: &str = "Original tool definition:";
pub const DEFAULT_RESPONSES_MAX_TOKENS: i64 = 32000;
pub const DSML_CALL_EVENT: i32 = 1;
pub const DSML_CALL_EVENT_I32: i32 = 1;
pub const DSML_SPACE: &str = r"[ \t\r\n\x{3000}]*";
pub const DSML_TEXT_EVENT: i32 = 0;
pub const DSML_TEXT_EVENT_I32: i32 = 0;
pub const KIMI_SEARCH_PREAMBLE: &str = "Search results for query: ";
pub const LOW_BUDGET_FLOOR: i64 = 1024;
pub const MAX_MEDIA_TRAVERSAL_DEPTH: i32 = 32;
pub const MID_CONVERSATION_SYSTEM_NOTE: &str = "Operator note (not from the user): the text below was originally a system-role reminder sent mid-conversation.";
pub const MODE_BUFFERED: i32 = 2;
pub const MODE_SSE: i32 = 1;
pub const MODE_UNDECIDED: i32 = 0;
pub const N2LNone: N2LMode = N2LMode::None;
pub const N2LStealth: N2LMode = N2LMode::Stealth;
pub const N2LTryOn: N2LMode = N2LMode::TryOn;
pub const SEARCH_ENVELOPE_PREFIX: &str = "p429-ant-search-v2:";
pub const THINKING_ENVELOPE_PREFIX: &str = "p429-ant-thinking-v1:";
pub const TK_CUSTOM: ToolKind = ToolKind::Custom;
pub const TK_FUNCTION: ToolKind = ToolKind::Function;
pub const TK_NAMESPACE: ToolKind = ToolKind::Namespace;
pub const TK_TOOL_SEARCH: ToolKind = ToolKind::ToolSearch;
pub const TOOL_RESULT_ERROR_MARKER: &str = "[cc-switch:tool-result-error]";
pub const TOOL_RESULT_MEDIA_MARKER: &str = "[cc-switch: tool result media attached as native media]";
pub const TOOL_SEARCH_PROXY_NAME: &str = "tool_search";
pub const WHOLE_DATA_URL_MIN_BYTES: usize = 8 * 1024;
```

#### `test_internals` functions (exact signatures)


Crate root re-exports (also callable at `p429_translate::<name>`), count `57`. Every `pub fn <name>` / `pub async fn <name>` below is callable at `p429_translate::test_internals::<name>`:

```rust
pub fn adaptive_thinking_is_default(model: &str) -> bool
pub fn alpha_find_snippets(text: &str, pattern: &str) -> String
pub fn alpha_html_title(page: &str) -> String
pub fn alpha_html_to_text(page: &str) -> String
pub fn alpha_literal_url(reference: &str) -> Result<String, p429_translate::TranslateError>
pub fn alpha_time_at(now_unix: i64, offset: &str) -> String
pub fn alpha_utc_offset_seconds(offset: &str) -> Option<i64>
pub fn anthropic_to_responses_object(msg: &Map<String, Value>, model: &str, reg: &ToolRegistry, triple: Option<&SearchTriple>, strip_thinking: bool) -> Map<String, Value>
pub fn anthropic_to_responses_object_opt(msg: &Map<String, Value>, model: &str, reg: Option<&ToolRegistry>, triple: Option<&SearchTriple>, strip_thinking: bool) -> Map<String, Value>
pub fn build_tool_registry(tools: &[Value]) -> ToolRegistry
pub fn canonical_json(m: Option<&Map<String, Value>>) -> String
pub fn canonical_json_value(v: &Value) -> String
pub fn canonicalize_args(raw: &str) -> String
pub fn canonicalize_tool_arguments(raw: &str) -> String
pub fn chat_completions_handler(state: Arc<p429_translate::TranslateState>, next: NextHandler) -> NextHandler
pub fn codex_effort_to_anthropic(effort: &str) -> String
pub fn convert_input_to_messages(items: &[Value], reg: &ToolRegistry, req_triple: Option<&SearchTriple>, replay: Option<&mut SearchReplayCtx>) -> Result<Vec<Map<String, Value>>, p429_translate::TranslateError>
pub fn convert_input_to_messages_opt(items: &[Value], reg: Option<&ToolRegistry>, req_triple: Option<&SearchTriple>, replay: Option<&mut SearchReplayCtx>) -> Result<Vec<Map<String, Value>>, p429_translate::TranslateError>
pub fn custom_tool_input_from_arguments(arguments: &str) -> String
pub fn custom_tool_input_from_arguments(arguments: &str) -> String
pub fn decode_search_envelope(s: &str, mask: &[u8]) -> Option<(SearchTriple, Vec<Map<String, Value>>, SystemTime)>
pub fn decode_thinking_envelope(s: &str) -> Option<Map<String, Value>>
pub fn effective_key(route_api: &str, authorization_header: &str) -> String
pub fn effort_to_thinking_budget(effort: &str) -> i64
pub fn encode_search_envelope(t: Option<&SearchTriple>, use_blk: Option<&Map<String, Value>>, res_blk: Option<&Map<String, Value>>) -> String
pub fn encode_search_envelope_at(t: &SearchTriple, use_blk: &Map<String, Value>, res_blk: &Map<String, Value>, ts: i64) -> String
pub fn encode_thinking_envelope(block: &Map<String, Value>) -> String
pub fn hold_search_echo(accum: &str) -> bool
pub fn hold_search_query_echo_text(accum: &str) -> bool
pub fn http_plain_error(status: u16, msg: &str) -> ProxyResponse
pub fn low_thinking_budget(max_tokens: i64) -> (i64, bool)
pub fn match_passthrough_responses_route<'a>(c: &'a Config, model: &str) -> Option<&'a RouteRule>
pub fn match_search_triple_for_request(c: &Config, model: &str, authorization: &str, fast_model: &str) -> Option<SearchTriple>
pub fn maybe_upgrade_off_to_low(body: &[u8], eff_model: &str, think_style: &str) -> (Vec<u8>, bool, bool)
pub fn new_search_triple(url: &str, model: &str, api: &str) -> SearchTriple
pub fn normalize_thinking_model_name(model: &str) -> String
pub fn reasoning_explicitly_disabled(effort: &str) -> bool
pub fn responses_has_web_search(body: &Map<String, Value>) -> bool
pub fn responses_think_mode(body: &Map<String, Value>) -> String
pub fn responses_to_anthropic(body: &Map<String, Value>) -> Result<(Map<String, Value>, ToolRegistry), p429_translate::TranslateError>
pub fn responses_to_anthropic_triple(body: &Map<String, Value>, req_triple: Option<&SearchTriple>, replay: Option<&mut SearchReplayCtx>, think_style: &str, none2low: bool, allow_no_think: bool, keep_mid_dev: bool) -> Result<(Map<String, Value>, ToolRegistry, p429_pipeline::N2LMode), p429_translate::TranslateError>
pub fn responses_tools(body: &Map<String, Value>) -> Vec<Value>
pub fn sanitize_tool_input(name: &str, input: Option<&Map<String, Value>>) -> Option<Map<String, Value>>
pub fn sanitize_tool_input_json(name: &str, raw: &str) -> String
pub fn sanitize_tool_use_input(name: &str, input: Option<&Map<String, Value>>) -> Option<Map<String, Value>>
pub fn sanitize_tool_use_input_json(name: &str, raw: &str) -> String
pub fn split_dsml_text(text: &str) -> Vec<DsmlEvent>
pub fn strip_kimi_preamble(text: &str) -> String
pub fn strip_kimi_search_preamble(text: &str) -> String
pub fn strip_search_blocks_in_body(body: &[u8]) -> (Vec<u8>, usize, bool)
pub fn strip_search_echo(text: &str) -> String
pub fn strip_search_query_echo(text: &str) -> String
pub fn t_reg_json(reg: &ToolRegistry) -> Value
pub fn thinking_cannot_be_disabled(model: &str) -> bool
pub fn uses_adaptive_thinking(model: &str) -> bool
pub fn write_chat_error(status: u16, typ: &str, msg: &str) -> ProxyResponse
pub fn write_responses_error(status: u16, typ: &str, msg: &str) -> ProxyResponse
```

Module `chat` functions (all callable as `p429_translate::test_internals::<fn_name>`), count `5`. Every `pub fn <name>` / `pub async fn <name>` below is callable at `p429_translate::test_internals::<name>`:

```rust
pub fn chat_content_parts(content: Option<&Value>) -> Vec<Value>
pub fn chat_text_content(content: Option<&Value>) -> String
pub fn chat_to_responses(body: &Map<String, Value>) -> Map<String, Value>
pub fn chat_tool_choice_to_responses(tc: &Value) -> Value
pub fn chat_tool_output(content: Option<&Value>) -> Value
```

Module `chat_stream` functions (all callable as `p429_translate::test_internals::<fn_name>`), count `2`. Every `pub fn <name>` / `pub async fn <name>` below is callable at `p429_translate::test_internals::<name>`:

```rust
pub fn build_chat_usage(usage: Option<&Map<String, Value>>) -> Map<String, Value>
pub fn feed_anthropic_message(conv: &mut AnthToChatStream, msg: &Map<String, Value>)
```

Module `dsml` functions (all callable as `p429_translate::test_internals::<fn_name>`), count `13`. Every `pub fn <name>` / `pub async fn <name>` below is callable at `p429_translate::test_internals::<name>`:

```rust
pub fn build_dsml_tool_call_item(reg: Option<&ToolRegistry>, response_id: &str, seq: i64, call: &DsmlCall) -> DsmlToolCallItem
pub fn collect_dsml_events(evs: &[DsmlEvent]) -> (String, Vec<DsmlCall>)
pub fn dsml_args(body: &str) -> Map<String, Value>
pub fn dsml_attr(re: &Regex, attrs: &str, group: usize) -> String
pub fn dsml_calls_from_envelope(inner: &str) -> Vec<DsmlEvent>
pub fn dsml_decode_value(value: &str, raw: bool) -> Value
pub fn dsml_event_json(e: &DsmlEvent) -> Value
pub fn dsml_looks_like_marker(s: &str) -> bool
pub fn dsml_partial_marker_index(s: &str) -> Option<usize>
pub fn dsml_recovery_enabled(reg: Option<&ToolRegistry>) -> bool
pub fn is_dsml_marker_prefix(s: &str) -> bool
pub fn is_dsml_pipe(r: char) -> bool
pub fn new_dsml_scanner() -> DsmlScanner
```

Module `off2low` functions (all callable as `p429_translate::test_internals::<fn_name>`), count `1`. Every `pub fn <name>` / `pub async fn <name>` below is callable at `p429_translate::test_internals::<name>`:

```rust
pub fn rewrite_block_index(line: &[u8], new_idx: i64) -> Vec<u8>
```

Module `responses` functions (all callable as `p429_translate::test_internals::<fn_name>`), count `42`. Every `pub fn <name>` / `pub async fn <name>` below is callable at `p429_translate::test_internals::<name>`:

```rust
pub fn anthropic_search_evidence(msg: &Map<String, Value>) -> (bool, usize)
pub fn build_responses_usage(usage: Option<&Map<String, Value>>) -> Map<String, Value>
pub fn citation_annotations(cits: &[WebCitation], text: &str) -> Vec<Value>
pub fn citations_from_search_result(blk: &Map<String, Value>) -> Vec<WebCitation>
pub fn convert_input_to_messages_with_cutoff(items: &[Value], reg: Option<&ToolRegistry>, req_triple: Option<&SearchTriple>, mut replay: Option<&mut SearchReplayCtx>, cutoff: Option<SystemTime>) -> Result<Vec<Map<String, Value>>, p429_translate::TranslateError>
pub fn count_preamble_run(text: &str) -> usize
pub fn count_search_source_urls(blk: &Map<String, Value>) -> usize
pub fn demote_mid_conversation_system(body: &Map<String, Value>) -> Map<String, Value>
pub fn drop_empty_messages(msgs: Vec<Map<String, Value>>) -> Vec<Map<String, Value>>
pub fn drop_incomplete_tool_turns(msgs: Vec<Map<String, Value>>) -> Vec<Map<String, Value>>
pub fn drop_tool_result_blocks(m: &Map<String, Value>) -> Map<String, Value>
pub fn encode_search_envelope_with_ts(t: Option<&SearchTriple>, use_blk: Option<&Map<String, Value>>, res_blk: Option<&Map<String, Value>>, ts: i64) -> String
pub fn ensure_leading_user_message(msgs: Vec<Map<String, Value>>) -> Vec<Map<String, Value>>
pub fn hash_search_key(s: &str) -> String
pub fn image_block_from_input_image(part: Option<&Map<String, Value>>) -> Option<Map<String, Value>>
pub fn is_meaningful_text(s: &str) -> bool
pub fn is_preamble_run(accum: &str) -> bool
pub fn map_stop_reason_to_status(stop: &str) -> (&'static str, &'static str)
pub fn map_tool_choice_to_anthropic(tc: &Value, reg: Option<&ToolRegistry>) -> Map<String, Value>
pub fn merge_citations(mut pending: Vec<WebCitation>, cits: Vec<WebCitation>) -> Vec<WebCitation>
pub fn merge_same_role_messages(msgs: Vec<Value>) -> Vec<Value>
pub fn message_block_ids(m: &Map<String, Value>, block_type: &str, id_field: &str) -> Vec<String>
pub fn message_has_content(m: &Map<String, Value>) -> bool
pub fn predict_search_triple(c: &Config, authorization: &str, model: &str) -> Option<SearchTriple>
pub fn push_assistant_thinking_block(msgs: &mut Vec<Map<String, Value>>, block: Map<String, Value>)
pub fn push_block(msgs: &mut Vec<Map<String, Value>>, role: &str, block: Map<String, Value>)
pub fn push_media_part(msgs: &mut Vec<Map<String, Value>>, role: &str, pm: &Map<String, Value>)
pub fn push_tool_result_block(msgs: &mut Vec<Map<String, Value>>, block: Map<String, Value>)
pub fn responses_fast_route_takes(c: &Config, model: &str) -> bool
pub fn responses_reasoning_echo(body: &Map<String, Value>) -> Option<Map<String, Value>>
pub fn responses_system_text(item: &Map<String, Value>) -> Vec<String>
pub fn responses_to_anthropic_triple_cutoff(body: &Map<String, Value>, req_triple: Option<&SearchTriple>, mut replay: Option<&mut SearchReplayCtx>, think_style: &str, none2low: bool, allow_no_think: bool, keep_mid_dev: bool, cutoff: Option<SystemTime>) -> Result<(Map<String, Value>, ToolRegistry, p429_pipeline::N2LMode), p429_translate::TranslateError>
pub fn search_blocks_from_responses_item(item: &Map<String, Value>) -> Vec<Map<String, Value>>
pub fn search_env_mask(api: &str) -> Vec<u8>
pub fn strip_repeated_preamble(text: &str) -> String
pub fn thinking_model_contains(model: &str, needles: &[&str]) -> bool
pub fn tool_result_content_from_responses_item(item: &Map<String, Value>) -> (Value, bool)
pub fn trailing_turn_supports_thinking(msgs: &[Map<String, Value>]) -> bool
pub fn trim_trailing_assistant_text(msgs: &mut [Map<String, Value>])
pub fn utf16_len(s: &str) -> i64
pub fn web_search_call_item(blk: &Map<String, Value>, response_id: &str, idx: i64, paired_query: &str) -> Option<Map<String, Value>>
pub fn xor_search_mask(mask: &[u8], p: &[u8]) -> Vec<u8>
```

Module `responses_tools` functions (all callable as `p429_translate::test_internals::<fn_name>`), count `18`. Every `pub fn <name>` / `pub async fn <name>` below is callable at `p429_translate::test_internals::<name>`:

```rust
pub fn alternate_image_tool_result_content(v: &Value) -> (Vec<Value>, bool, bool)
pub fn append_sanitized_tool_result_value(v: &Value, content: &mut Vec<Value>, is_error: &mut bool)
pub fn clamp_base64ish_strings(v: &mut Value)
pub fn clamped_string(s: &str) -> String
pub fn document_block_from_input_file(part: Option<&Map<String, Value>>) -> Option<Map<String, Value>>
pub fn flatten_namespace_tool_name(namespace: &str, name: &str) -> String
pub fn function_call_item(item_id: &str, status: &str, call_id: &str, name: &str, arguments: &str) -> Map<String, Value>
pub fn image_media_part_from_tool_part(part: &Map<String, Value>) -> Option<Map<String, Value>>
pub fn is_image_mime_type(v: &str) -> bool
pub fn looks_like_base64_payload(s: &str) -> bool
pub fn normalized_image_url(part: &Map<String, Value>) -> Option<Map<String, Value>>
pub fn parse_tool_arguments_object(arguments: &str) -> Value
pub fn repair_search_domain(s: &str) -> Option<String>
pub fn responses_tool_name(tool: &Map<String, Value>) -> String
pub fn sanitize_search_domains(v: &Value) -> Vec<Value>
pub fn strip_media_from_tool_value(v: &Value, media_parts: &mut Vec<Value>, depth: i32) -> (Value, usize)
pub fn tool_call_item_id(reg: Option<&ToolRegistry>, call_id: &str, chat_name: &str) -> String
pub fn whole_string_image_data_url(s: &str) -> String
```

Module `responses_stream` functions (all callable as `p429_translate::test_internals::<fn_name>`), count `4`. Every `pub fn <name>` / `pub async fn <name>` below is callable at `p429_translate::test_internals::<name>`:

```rust
pub fn feed_sse_to_conv(conv: &mut AnthToRespStream, sse: &str)
pub fn resp_message_item(item_id: &str, status: &str, text: &str, annotations: Option<Vec<Value>>) -> Map<String, Value>
pub fn resp_reasoning_item(item_id: &str, text: &str, encrypted: &str) -> Map<String, Value>
pub fn resp_sse_event(event: &str, data: &Map<String, Value>) -> String
```

Module `search_endpoint` functions (all callable as `p429_translate::test_internals::<fn_name>`), count `11`. Every `pub fn <name>` / `pub async fn <name>` below is callable at `p429_translate::test_internals::<name>`:

```rust
pub fn alpha_clip(s: &str, n: usize) -> String
pub async fn alpha_fetch_page(u: &str) -> Result<(String, String), String>
pub fn alpha_has_result(results: &[AlphaSearchResult], u: &str) -> bool
pub fn alpha_has_result_url(urls: &[String], u: &str) -> bool
pub fn alpha_model_queries(cmds: Option<&AlphaSearchCommands>) -> Vec<String>
pub fn alpha_search_input(req: &AlphaSearchRequest, prompt: &str) -> Result<Value, String>
pub fn alpha_time_at_now(offset: &str) -> String
pub fn alpha_utc_offset_seconds_pair(offset: &str) -> (i64, bool)
pub fn parse_alpha_search_request(raw: &[u8]) -> Result<AlphaSearchRequest, String>
pub async fn run_alpha_direct_commands(cmds: Option<&AlphaSearchCommands>) -> (String, Vec<String>)
pub async fn run_alpha_model_search(state: &p429_translate::TranslateState, next: &NextHandler, outer_req: &ProxyRequest, req: &AlphaSearchRequest, queries: &[String]) -> Result<(String, Vec<String>), String>
```

Functions defined directly in `test_internals` (`p429_translate::test_internals::<name>`), count `20`. Every `pub fn <name>` / `pub async fn <name>` below is callable at `p429_translate::test_internals::<name>`:

```rust
pub fn anth_to_resp_stream_with_fields(used: bool, sources: usize) -> AnthToRespStream
pub fn convert_input_to_messages_with_cutoff_map(items: &[Value], reg: Option<&ToolRegistry>, req_triple: Option<&SearchTriple>, replay: Option<&mut SearchReplayCtx>, cutoffs: Option<&SearchCutoffMap>) -> Result<Vec<Map>, p429_translate::TranslateError>
pub fn decode_search_envelope_opt_ts(s: &str, mask: &[u8]) -> Option<(SearchTriple, Vec<Map>, Option<SystemTime>)>
pub fn go_quote_str(s: &str) -> String
pub fn go_zero_system_time() -> SystemTime
pub fn is_go_zero_time(ts: SystemTime) -> bool
pub fn make_emit_cb<F>(f: F) -> EmitCallback where F: Fn(String) + Send + Sync + 'static
pub fn new_anth_to_chat_stream(emit: Option<EmitCallback>, model: &str, include_usage: bool) -> AnthToChatStream
pub fn new_anth_to_resp_stream(emit: Option<EmitCallback>, model: &str, reg: Option<ToolRegistry>) -> AnthToRespStream
pub fn new_chat_translating_writer(client_stream: bool, include_usage: bool, model: &str) -> p429_translate::ChatTranslatingWriter
pub fn new_thinking_stripper(content_type: &str) -> ThinkingStripper
pub fn new_translating_writer(client_stream: bool, model: &str, reg: Option<ToolRegistry>) -> p429_translate::TranslatingWriter
pub fn parse_chat_chunks(body: &str) -> (Vec<Map>, bool)
pub fn parse_go_map_bytes(b: &[u8]) -> Result<Option<Map>, String>
pub fn resp_stream_events(body: &str) -> (Vec<String>, Vec<Map>)
pub fn search_triple_literal(url: &str, model: &str, key_h: &str) -> SearchTriple
pub fn system_time_unix_secs(ts: SystemTime) -> i64
pub fn top_level_keys(b: &[u8]) -> Vec<String>
pub fn unix_secs_now() -> i64
pub fn vec_emit_cb(buf: Arc<parking_lot::Mutex<Vec<String>>>) -> EmitCallback
```

#### `test_internals` types, structs, enums, and methods


Types shared with crate root or `p429_pipeline` (same compiled type and methods):


| `test_internals` item | Equivalent |
|---|---|
| `test_internals::AnthToChatStream` | same type as `p429_translate::AnthToChatStream` (full fields and methods listed in crate root section above) |
| `test_internals::AnthToRespStream` | same type as `p429_translate::AnthToRespStream` (full fields and methods listed in crate root section above) |
| `test_internals::ChatTranslatingWriter` | same type as `p429_translate::ChatTranslatingWriter` (full fields and methods listed in crate root section above) |
| `test_internals::DsmlCall` | same type as `p429_translate::DsmlCall` (full fields and methods listed in crate root section above) |
| `test_internals::DsmlEvent` | same type as `p429_translate::DsmlEvent` (full fields and methods listed in crate root section above) |
| `test_internals::DsmlEventKind` | same enum as crate root `DsmlEventKind` (listed above) |
| `test_internals::DsmlScanner` | same type as `p429_translate::DsmlScanner` (full fields and methods listed in crate root section above) |
| `test_internals::EmitCallback` | type alias: `pub type EmitCallback = Arc<dyn Fn(String) + Send + Sync>;` (`Arc` = `std::sync::Arc`) |
| `test_internals::Map` | type alias: `pub type Map = serde_json::Map<String, serde_json::Value>;` |
| `test_internals::Mode` | same enum as crate root `Mode` (listed above) |
| `test_internals::N2LMode` | same enum as crate root `N2LMode` (listed above) |
| `test_internals::SearchCutoffMap` | same type as `p429_translate::SearchCutoffMap` (full fields and methods listed in crate root section above) |
| `test_internals::SearchReplayCtx` | `p429_pipeline::SearchReplayCtx` (full fields and methods listed above) |
| `test_internals::SearchTriple` | `p429_pipeline::SearchTriple` (full fields and methods listed above) |
| `test_internals::ThinkingStripper` | same type as `p429_translate::ThinkingStripper` (full fields and methods listed in crate root section above) |
| `test_internals::ToolKind` | same enum as crate root `ToolKind` (listed above) |
| `test_internals::ToolRegistry` | same type as `p429_translate::ToolRegistry` (full fields and methods listed in crate root section above) |
| `test_internals::ToolSpec` | same type as `p429_translate::ToolSpec` (full fields and methods listed in crate root section above) |
| `test_internals::TranslateError` | same enum as crate root `TranslateError` (listed above) |
| `test_internals::TranslateState` | same type as `p429_translate::TranslateState` (full fields and methods listed in crate root section above) |
| `test_internals::TranslatingWriter` | same type as `p429_translate::TranslatingWriter` (full fields and methods listed in crate root section above) |

`p429_translate::test_internals::AlphaClickOp` (original type `AlphaClickOp`):

```rust

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaClickOp {
    pub ref_id: String,
    pub id: i64,
}
```

`p429_translate::test_internals::AlphaFinanceOp` (original type `AlphaFinanceOp`):

```rust

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaFinanceOp {
    pub ticker: String,
    pub op_type: String,
    pub market: String,
}
```

`p429_translate::test_internals::AlphaFindOp` (original type `AlphaFindOp`):

```rust

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaFindOp {
    pub ref_id: String,
    pub pattern: String,
}
```

`p429_translate::test_internals::AlphaOpenOp` (original type `AlphaOpenOp`):

```rust

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaOpenOp {
    pub ref_id: String,
    pub lineno: i64,
}
```

`p429_translate::test_internals::AlphaScreenshotOp` (original type `AlphaScreenshotOp`):

```rust

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaScreenshotOp {
    pub ref_id: String,
    pub pageno: i64,
}
```

`p429_translate::test_internals::AlphaSearchCommands` (original type `AlphaSearchCommands`):

```rust

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaSearchCommands {
    pub search_query: Vec<AlphaSearchQuery>,
    pub literature_search_query: Vec<AlphaSearchQuery>,
    pub image_query: Vec<AlphaSearchQuery>,
    pub open: Vec<AlphaOpenOp>,
    pub click: Vec<AlphaClickOp>,
    pub find: Vec<AlphaFindOp>,
    pub screenshot: Vec<AlphaScreenshotOp>,
    pub finance: Vec<AlphaFinanceOp>,
    pub weather: Vec<AlphaWeatherOp>,
    pub sports: Vec<AlphaSportsOp>,
    pub time: Vec<AlphaTimeOp>,
    pub response_length: String,
}
```

`p429_translate::test_internals::AlphaSearchQuery` (original type `AlphaSearchQuery`):

```rust

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaSearchQuery {
    pub q: String,
    pub recency: i64,
    pub domains: Vec<String>,
}
```

`p429_translate::test_internals::AlphaSearchRequest` (original type `AlphaSearchRequest`):

```rust

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaSearchRequest {
    pub id: String,
    pub model: String,
    pub reasoning: Value,
    pub input: Value,
    pub commands: Option<AlphaSearchCommands>,
    pub max_output_tokens: i64,
}
```

`p429_translate::test_internals::AlphaSearchResult` (original type `AlphaSearchResult`):

```rust

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlphaSearchResult {
    pub result_type: String,
    pub ref_id: String,
    pub url: String,
}
```

`p429_translate::test_internals::AlphaSportsOp` (original type `AlphaSportsOp`):

```rust

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaSportsOp {
    pub tool: String,
    pub fn_name: String,
    pub league: String,
    pub team: String,
    pub opponent: String,
    pub date_from: String,
    pub date_to: String,
    pub num_games: i64,
    pub locale: String,
}
```

`p429_translate::test_internals::AlphaTimeOp` (original type `AlphaTimeOp`):

```rust

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaTimeOp {
    pub utc_offset: String,
}
```

`p429_translate::test_internals::AlphaWeatherOp` (original type `AlphaWeatherOp`):

```rust

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaWeatherOp {
    pub location: String,
    pub start: String,
    pub duration: i64,
}
```

`p429_translate::test_internals::BlockKind` enum:

```rust

#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[repr(i32)]
pub enum BlockKind {
    Text = 0,
    Thinking = 1,
    RedactedThinking = 2,
    ToolUse = 3,
    SearchUse = 4,
    InstantDone = 5,
    Dropped = 6,
}
```

`p429_translate::test_internals::BlockState` (original type `BlockState`):

```rust

#[derive(Clone, Debug)]
pub struct BlockState {
    pub kind: BlockKind,
    pub output_index: i64,
    pub item_id: String,
    pub call_id: String,
    pub name: String,
    pub accum: String,
    pub signature: String,
    pub start_input: String,
    pub search_blk: Option<Map<String, Value>>,
    pub held_text: bool,
    pub raw_text: String,
    pub dsml: Option<DsmlScanner>,
    pub text_started: bool,
}
```

`p429_translate::test_internals::ChatBlockKind` enum:

```rust

#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[repr(i32)]
pub enum ChatBlockKind {
    Text = 0,
    Thinking = 1,
    ToolUse = 2,
    Dropped = 3,
}
```

`p429_translate::test_internals::ChatBlockState` (original type `ChatBlockState`):

```rust

#[derive(Clone, Debug)]
pub struct ChatBlockState {
    pub kind: ChatBlockKind,
    pub tool_index: i64,
    pub call_id: String,
    pub name: String,
    pub accum: String,
    pub start_input: String,
    pub sent_args: bool,
    pub held_text: bool,
}
```

`p429_translate::test_internals::DsmlToolCallItem` (original type `DsmlToolCallItem`):

```rust

#[derive(Clone, Debug, PartialEq)]
pub struct DsmlToolCallItem {
    pub call_id: String,
    pub item_id: String,
    pub args: String,
    pub item: Map<String, Value>,
}
```

`p429_translate::test_internals::WebCitation` (original type `WebCitation`):

```rust

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebCitation {
    pub url: String,
    pub title: String,
}
```

### Go unexported symbol -> Rust path and signature mapping


Machine-checked against the source index: every one of the 130 Go unexported package-level functions and 58 Go methods on internal structs below resolves to an exported Rust function or method.

#### Go unexported package-level functions (all 130)


| Go symbol | Go file | Rust path | Exact Rust signature | Notes |
|---|---|---|---|---|
| `serveChatCompletions` | `chat.go` | `p429_translate::serve_chat_completions` | `pub async fn serve_chat_completions(state: Arc<crate::TranslateState>, next: NextHandler, req: ProxyRequest) -> Result<ProxyResponse, ProxyError>` | Direct async entry: `serve_chat_completions(state, next, req).await`. Go `(next, w, r)` becomes `(Arc<TranslateState>, NextHandler, ProxyRequest)`. |
| `writeChatError` | `chat.go` | `p429_translate::write_chat_error` | `pub fn write_chat_error(status: u16, typ: &str, msg: &str) -> ProxyResponse` | Returns `ProxyResponse` like `write_responses_error`. |
| `chatToResponses` | `chat.go` | `p429_translate::chat_to_responses` | `pub fn chat_to_responses(body: &Map<String, Value>) -> Map<String, Value>` |  |
| `chatTextContent` | `chat.go` | `p429_translate::test_internals::chat_text_content` | `pub fn chat_text_content(content: Option<&Value>) -> String` |  |
| `chatContentParts` | `chat.go` | `p429_translate::test_internals::chat_content_parts` | `pub fn chat_content_parts(content: Option<&Value>) -> Vec<Value>` |  |
| `chatToolOutput` | `chat.go` | `p429_translate::test_internals::chat_tool_output` | `pub fn chat_tool_output(content: Option<&Value>) -> Value` |  |
| `chatToolChoiceToResponses` | `chat.go` | `p429_translate::test_internals::chat_tool_choice_to_responses` | `pub fn chat_tool_choice_to_responses(tc: &Value) -> Value` |  |
| `newAnthToChatStream` | `chat_stream.go` | `p429_translate::test_internals::new_anth_to_chat_stream` | `pub fn new_anth_to_chat_stream(emit: Option<EmitCallback>, model: &str, include_usage: bool) -> AnthToChatStream` | Also `AnthToChatStream::new(emit, model, include_usage)`. `emit` is `Option<EmitCallback>` (`None` for no callback). |
| `buildChatUsage` | `chat_stream.go` | `p429_translate::test_internals::build_chat_usage` | `pub fn build_chat_usage(usage: Option<&Map<String, Value>>) -> Map<String, Value>` |  |
| `feedAnthropicMessage` | `chat_stream.go` | `p429_translate::test_internals::feed_anthropic_message` | `pub fn feed_anthropic_message(conv: &mut AnthToChatStream, msg: &Map<String, Value>)` |  |
| `newChatTranslatingWriter` | `chat_stream.go` | `p429_translate::test_internals::new_chat_translating_writer` | `pub fn new_chat_translating_writer(client_stream: bool, include_usage: bool, model: &str) -> crate::ChatTranslatingWriter` | Drops Go `dst` `ResponseWriter` (writer owns `BufferSink` `tw.sink()`); also `ChatTranslatingWriter::new(client_stream, include_usage, model)`. |
| `newDSMLScanner` | `dsml.go` | `p429_translate::test_internals::new_dsml_scanner` | `pub fn new_dsml_scanner() -> DsmlScanner` | Also `DsmlScanner::new()`. |
| `dsmlRecoveryEnabled` | `dsml.go` | `p429_translate::test_internals::dsml_recovery_enabled` | `pub fn dsml_recovery_enabled(reg: Option<&ToolRegistry>) -> bool` | Go `nil` reg is `None` (`dsml_recovery_enabled(None) == true`); Go `buildToolRegistry(nil)` (non-nil empty specs) is `Some(&build_tool_registry(&[]))` (returns `false`). |
| `splitDSMLText` | `dsml.go` | `p429_translate::split_dsml_text` | `pub fn split_dsml_text(text: &str) -> Vec<DsmlEvent>` | Events are `DsmlEvent { kind: DsmlEventKind, text: String, call: DsmlCall }`. Go `tDSMLEvents` JSON = `evs.iter().map(p429_translate::dsml_event_json).collect::<Vec<Value>>()` (`p429_translate::dsml_event_json` or `test_internals::dsml_event_json`). |
| `dsmlPartialMarkerIndex` | `dsml.go` | `p429_translate::test_internals::dsml_partial_marker_index` | `pub fn dsml_partial_marker_index(s: &str) -> Option<usize>` |  |
| `isDSMLMarkerPrefix` | `dsml.go` | `p429_translate::test_internals::is_dsml_marker_prefix` | `pub fn is_dsml_marker_prefix(s: &str) -> bool` |  |
| `isDSMLPipe` | `dsml.go` | `p429_translate::test_internals::is_dsml_pipe` | `pub fn is_dsml_pipe(r: char) -> bool` |  |
| `dsmlLooksLikeMarker` | `dsml.go` | `p429_translate::test_internals::dsml_looks_like_marker` | `pub fn dsml_looks_like_marker(s: &str) -> bool` |  |
| `dsmlCallsFromEnvelope` | `dsml.go` | `p429_translate::test_internals::dsml_calls_from_envelope` | `pub fn dsml_calls_from_envelope(inner: &str) -> Vec<DsmlEvent>` |  |
| `dsmlArgs` | `dsml.go` | `p429_translate::test_internals::dsml_args` | `pub fn dsml_args(body: &str) -> Map<String, Value>` |  |
| `dsmlAttr` | `dsml.go` | `p429_translate::test_internals::dsml_attr` | `pub fn dsml_attr(re: &Regex, attrs: &str, group: usize) -> String` |  |
| `dsmlDecodeValue` | `dsml.go` | `p429_translate::test_internals::dsml_decode_value` | `pub fn dsml_decode_value(value: &str, raw: bool) -> Value` |  |
| `buildDSMLToolCallItem` | `dsml.go` | `p429_translate::test_internals::build_dsml_tool_call_item` | `pub fn build_dsml_tool_call_item(reg: Option<&ToolRegistry>, response_id: &str, seq: i64, call: &DsmlCall) -> DsmlToolCallItem` |  |
| `lowThinkingBudget` | `off2low.go` | `p429_translate::low_thinking_budget` | `pub fn low_thinking_budget(max_tokens: i64) -> (i64, bool)` |  |
| `rewriteBlockIndex` | `off2low.go` | `p429_translate::test_internals::rewrite_block_index` | `pub fn rewrite_block_index(line: &[u8], new_idx: i64) -> Vec<u8>` |  |
| `predictSearchTriple` | `responses.go` | `p429_translate::predict_search_triple` | `pub fn predict_search_triple(c: &Config, authorization: &str, model: &str) -> Option<SearchTriple>` | Pass `req.header("authorization")` for Go `r` (`r.Header.Get("Authorization")`). Also `match_search_triple_for_request(c, model, authorization, fast_model)` at root. |
| `responsesTools` | `responses.go` | `p429_translate::responses_tools` | `pub fn responses_tools(body: &Map<String, Value>) -> Vec<Value>` |  |
| `responsesHasWebSearch` | `responses.go` | `p429_translate::responses_has_web_search` | `pub fn responses_has_web_search(body: &Map<String, Value>) -> bool` |  |
| `responsesFastRouteTakes` | `responses.go` | `p429_translate::test_internals::responses_fast_route_takes` | `pub fn responses_fast_route_takes(c: &Config, model: &str) -> bool` |  |
| `effectiveKey` | `responses.go` | `p429_translate::effective_key` | `pub fn effective_key(route_api: &str, authorization_header: &str) -> String` | Go 2nd arg `r *http.Request` -> pass `req.header("authorization")` (`&str`). |
| `serveResponses` | `responses.go` | `p429_translate::serve_responses` | `pub async fn serve_responses(state: Arc<crate::TranslateState>, next: NextHandler, req: ProxyRequest) -> Result<ProxyResponse, ProxyError>` | Direct async entry: `serve_responses(state, next, req).await`. Go `(next, w, r)` becomes `(Arc<TranslateState>, NextHandler, ProxyRequest)`. |
| `writeResponsesError` | `responses.go` | `p429_translate::write_responses_error` | `pub fn write_responses_error(status: u16, typ: &str, msg: &str) -> ProxyResponse` | Returns `ProxyResponse` (status, `application/json`, `{"error":{"message":..,"type":..}}\n`) instead of writing to a `ResponseWriter`. `tw` writes errors into its own `sink` automatically. |
| `isMeaningfulText` | `responses.go` | `p429_translate::test_internals::is_meaningful_text` | `pub fn is_meaningful_text(s: &str) -> bool` |  |
| `responsesToAnthropic` | `responses.go` | `p429_translate::responses_to_anthropic` | `pub fn responses_to_anthropic(body: &Map<String, Value>) -> Result<(Map<String, Value>, ToolRegistry), crate::TranslateError>` |  |
| `responsesToAnthropicTriple` | `responses.go` | `p429_translate::responses_to_anthropic_triple` | `pub fn responses_to_anthropic_triple(body: &Map<String, Value>, req_triple: Option<&SearchTriple>, replay: Option<&mut SearchReplayCtx>, think_style: &str, none2low: bool, allow_no_think: bool, keep_mid_dev: bool) -> Result<(Map<String, Value>, ToolRegistry, p429_pipeline::N2LMode), crate::TranslateError>` | Returns `N2LMode` in tuple (`n2l.to_i32()` -> `0/1/2`). Error string via `e.to_string()`. `test_internals::responses_to_anthropic_triple_cutoff` adds trailing `cutoff: Option<SystemTime>` for watermark tests. |
| `responsesSystemText` | `responses.go` | `p429_translate::test_internals::responses_system_text` | `pub fn responses_system_text(item: &Map<String, Value>) -> Vec<String>` |  |
| `demoteMidConversationSystem` | `responses.go` | `p429_translate::test_internals::demote_mid_conversation_system` | `pub fn demote_mid_conversation_system(body: &Map<String, Value>) -> Map<String, Value>` |  |
| `convertInputToMessages` | `responses.go` | `p429_translate::convert_input_to_messages_opt` | `pub fn convert_input_to_messages_opt(items: &[Value], reg: Option<&ToolRegistry>, req_triple: Option<&SearchTriple>, replay: Option<&mut SearchReplayCtx>) -> Result<Vec<Map<String, Value>>, crate::TranslateError>` | `reg: Option<&ToolRegistry>` handles both Go `nil` (`None`) and non-nil `Some(&reg)`. Items are `&[serde_json::Value]`. Also `convert_input_to_messages` takes `&ToolRegistry`, and `test_internals::convert_input_to_messages_with_cutoff_map` applies a per-test watermark map. |
| `toolResultContentFromResponsesItem` | `responses.go` | `p429_translate::test_internals::tool_result_content_from_responses_item` | `pub fn tool_result_content_from_responses_item(item: &Map<String, Value>) -> (Value, bool)` |  |
| `imageBlockFromInputImage` | `responses.go` | `p429_translate::test_internals::image_block_from_input_image` | `pub fn image_block_from_input_image(part: Option<&Map<String, Value>>) -> Option<Map<String, Value>>` |  |
| `pushBlock` | `responses.go` | `p429_translate::test_internals::push_block` | `pub fn push_block(msgs: &mut Vec<Map<String, Value>>, role: &str, block: Map<String, Value>)` |  |
| `pushMediaPart` | `responses.go` | `p429_translate::test_internals::push_media_part` | `pub fn push_media_part(msgs: &mut Vec<Map<String, Value>>, role: &str, pm: &Map<String, Value>)` |  |
| `pushToolResultBlock` | `responses.go` | `p429_translate::test_internals::push_tool_result_block` | `pub fn push_tool_result_block(msgs: &mut Vec<Map<String, Value>>, block: Map<String, Value>)` |  |
| `pushAssistantThinkingBlock` | `responses.go` | `p429_translate::test_internals::push_assistant_thinking_block` | `pub fn push_assistant_thinking_block(msgs: &mut Vec<Map<String, Value>>, block: Map<String, Value>)` |  |
| `ensureLeadingUserMessage` | `responses.go` | `p429_translate::test_internals::ensure_leading_user_message` | `pub fn ensure_leading_user_message(msgs: Vec<Map<String, Value>>) -> Vec<Map<String, Value>>` |  |
| `dropIncompleteToolTurns` | `responses.go` | `p429_translate::test_internals::drop_incomplete_tool_turns` | `pub fn drop_incomplete_tool_turns(msgs: Vec<Map<String, Value>>) -> Vec<Map<String, Value>>` |  |
| `messageBlockIDs` | `responses.go` | `p429_translate::test_internals::message_block_ids` | `pub fn message_block_ids(m: &Map<String, Value>, block_type: &str, id_field: &str) -> Vec<String>` |  |
| `dropToolResultBlocks` | `responses.go` | `p429_translate::test_internals::drop_tool_result_blocks` | `pub fn drop_tool_result_blocks(m: &Map<String, Value>) -> Map<String, Value>` |  |
| `messageHasContent` | `responses.go` | `p429_translate::test_internals::message_has_content` | `pub fn message_has_content(m: &Map<String, Value>) -> bool` |  |
| `dropEmptyMessages` | `responses.go` | `p429_translate::test_internals::drop_empty_messages` | `pub fn drop_empty_messages(msgs: Vec<Map<String, Value>>) -> Vec<Map<String, Value>>` |  |
| `trimTrailingAssistantText` | `responses.go` | `p429_translate::test_internals::trim_trailing_assistant_text` | `pub fn trim_trailing_assistant_text(msgs: &mut [Map<String, Value>])` |  |
| `normalizeThinkingModelName` | `responses.go` | `p429_translate::normalize_thinking_model_name` | `pub fn normalize_thinking_model_name(model: &str) -> String` |  |
| `thinkingModelContains` | `responses.go` | `p429_translate::test_internals::thinking_model_contains` | `pub fn thinking_model_contains(model: &str, needles: &[&str]) -> bool` |  |
| `usesAdaptiveThinking` | `responses.go` | `p429_translate::uses_adaptive_thinking` | `pub fn uses_adaptive_thinking(model: &str) -> bool` |  |
| `adaptiveThinkingIsDefault` | `responses.go` | `p429_translate::adaptive_thinking_is_default` | `pub fn adaptive_thinking_is_default(model: &str) -> bool` |  |
| `thinkingCannotBeDisabled` | `responses.go` | `p429_translate::thinking_cannot_be_disabled` | `pub fn thinking_cannot_be_disabled(model: &str) -> bool` |  |
| `reasoningExplicitlyDisabled` | `responses.go` | `p429_translate::reasoning_explicitly_disabled` | `pub fn reasoning_explicitly_disabled(effort: &str) -> bool` |  |
| `responsesReasoningEcho` | `responses.go` | `p429_translate::test_internals::responses_reasoning_echo` | `pub fn responses_reasoning_echo(body: &Map<String, Value>) -> Option<Map<String, Value>>` |  |
| `responsesThinkMode` | `responses.go` | `p429_translate::responses_think_mode` | `pub fn responses_think_mode(body: &Map<String, Value>) -> String` |  |
| `trailingTurnSupportsThinking` | `responses.go` | `p429_translate::test_internals::trailing_turn_supports_thinking` | `pub fn trailing_turn_supports_thinking(msgs: &[Map<String, Value>]) -> bool` |  |
| `mapToolChoiceToAnthropic` | `responses.go` | `p429_translate::test_internals::map_tool_choice_to_anthropic` | `pub fn map_tool_choice_to_anthropic(tc: &Value, reg: Option<&ToolRegistry>) -> Map<String, Value>` |  |
| `encodeThinkingEnvelope` | `responses.go` | `p429_translate::encode_thinking_envelope` | `pub fn encode_thinking_envelope(block: &Map<String, Value>) -> String` |  |
| `decodeThinkingEnvelope` | `responses.go` | `p429_translate::decode_thinking_envelope` | `pub fn decode_thinking_envelope(s: &str) -> Option<Map<String, Value>>` |  |
| `searchEnvMask` | `responses.go` | `p429_translate::test_internals::search_env_mask` | `pub fn search_env_mask(api: &str) -> Vec<u8>` |  |
| `xorSearchMask` | `responses.go` | `p429_translate::test_internals::xor_search_mask` | `pub fn xor_search_mask(mask: &[u8], p: &[u8]) -> Vec<u8>` |  |
| `hashSearchKey` | `responses.go` | `p429_translate::test_internals::hash_search_key` | `pub fn hash_search_key(s: &str) -> String` |  |
| `encodeSearchEnvelope` | `responses.go` | `p429_translate::encode_search_envelope` | `pub fn encode_search_envelope(t: Option<&SearchTriple>, use_blk: Option<&Map<String, Value>>, res_blk: Option<&Map<String, Value>>) -> String` | Seals at current time (`time.Now().Unix()` in Go). Explicit ts: `encode_search_envelope_at(&t, &use, &res, ts)` (always writes `ts`); Go test helper `encodeSearchEnvelopeWithTs`: `encode_search_envelope_with_ts(t_opt, use_opt, res_opt, ts)` (omits `ts` when `ts <= 0`). |
| `decodeSearchEnvelope` | `responses.go` | `p429_translate::decode_search_envelope` | `pub fn decode_search_envelope(s: &str, mask: &[u8]) -> Option<(SearchTriple, Vec<Map<String, Value>>, SystemTime)>` | Returns `Option<(SearchTriple, Vec<Map>, SystemTime)>` (Go `ok` bool is `is_some()`; 4-tuple `(t, blocks, ts, ok)` maps to matching `Some((t, blocks, ts))`). Go zero `time.Time` (ts==0 or ts<0) returns 1601-01-01 sentinel `test_internals::go_zero_system_time()` -> check with `test_internals::is_go_zero_time(ts)`. Also `test_internals::decode_search_envelope_opt_ts(s, mask) -> Option<(SearchTriple, Vec<Map>, Option<SystemTime>)>` gives `None` inner ts for zero time. |
| `mergeSameRoleMessages` | `responses.go` | `p429_translate::test_internals::merge_same_role_messages` | `pub fn merge_same_role_messages(msgs: Vec<Value>) -> Vec<Value>` |  |
| `mapStopReasonToStatus` | `responses.go` | `p429_translate::test_internals::map_stop_reason_to_status` | `pub fn map_stop_reason_to_status(stop: &str) -> (&'static str, &'static str)` |  |
| `buildResponsesUsage` | `responses.go` | `p429_translate::build_responses_usage` | `pub fn build_responses_usage(usage: Option<&Map<String, Value>>) -> Map<String, Value>` |  |
| `anthropicToResponsesObject` | `responses.go` | `p429_translate::anthropic_to_responses_object` | `pub fn anthropic_to_responses_object(msg: &Map<String, Value>, model: &str, reg: &ToolRegistry, triple: Option<&SearchTriple>, strip_thinking: bool) -> Map<String, Value>` | Takes `&ToolRegistry`. For Go `nil` reg (DSML recovery ON) use `p429_translate::anthropic_to_responses_object_opt(msg, model, None, triple, strip_thinking)` with exact signature at `test_internals` / root. |
| `functionCallItem` | `responses.go` | `p429_translate::test_internals::function_call_item` | `pub fn function_call_item(item_id: &str, status: &str, call_id: &str, name: &str, arguments: &str) -> Map<String, Value>` | At `p429_translate::test_internals::function_call_item`. |
| `stripKimiSearchPreamble` | `responses.go` | `p429_translate::strip_kimi_search_preamble` | `pub fn strip_kimi_search_preamble(text: &str) -> String` | Alias `p429_translate::strip_kimi_preamble` has identical signature. |
| `countPreambleRun` | `responses.go` | `p429_translate::test_internals::count_preamble_run` | `pub fn count_preamble_run(text: &str) -> usize` |  |
| `stripRepeatedPreamble` | `responses.go` | `p429_translate::test_internals::strip_repeated_preamble` | `pub fn strip_repeated_preamble(text: &str) -> String` |  |
| `isPreambleRun` | `responses.go` | `p429_translate::test_internals::is_preamble_run` | `pub fn is_preamble_run(accum: &str) -> bool` |  |
| `stripSearchQueryEcho` | `responses.go` | `p429_translate::strip_search_query_echo` | `pub fn strip_search_query_echo(text: &str) -> String` | Alias `p429_translate::strip_search_echo` has identical signature. |
| `holdSearchQueryEchoText` | `responses.go` | `p429_translate::hold_search_query_echo_text` | `pub fn hold_search_query_echo_text(accum: &str) -> bool` | Alias `p429_translate::hold_search_echo` has identical signature. |
| `webSearchCallItem` | `responses.go` | `p429_translate::test_internals::web_search_call_item` | `pub fn web_search_call_item(blk: &Map<String, Value>, response_id: &str, idx: i64, paired_query: &str) -> Option<Map<String, Value>>` |  |
| `countSearchSourceURLs` | `responses.go` | `p429_translate::test_internals::count_search_source_urls` | `pub fn count_search_source_urls(blk: &Map<String, Value>) -> usize` |  |
| `anthropicSearchEvidence` | `responses.go` | `p429_translate::test_internals::anthropic_search_evidence` | `pub fn anthropic_search_evidence(msg: &Map<String, Value>) -> (bool, usize)` |  |
| `citationsFromSearchResult` | `responses.go` | `p429_translate::test_internals::citations_from_search_result` | `pub fn citations_from_search_result(blk: &Map<String, Value>) -> Vec<WebCitation>` |  |
| `mergeCitations` | `responses.go` | `p429_translate::test_internals::merge_citations` | `pub fn merge_citations(mut pending: Vec<WebCitation>, cits: Vec<WebCitation>) -> Vec<WebCitation>` |  |
| `citationAnnotations` | `responses.go` | `p429_translate::test_internals::citation_annotations` | `pub fn citation_annotations(cits: &[WebCitation], text: &str) -> Vec<Value>` |  |
| `utf16Len` | `responses.go` | `p429_translate::test_internals::utf16_len` | `pub fn utf16_len(s: &str) -> i64` |  |
| `searchBlocksFromResponsesItem` | `responses.go` | `p429_translate::test_internals::search_blocks_from_responses_item` | `pub fn search_blocks_from_responses_item(item: &Map<String, Value>) -> Vec<Map<String, Value>>` |  |
| `respSSEEvent` | `responses_stream.go` | `p429_translate::test_internals::resp_sse_event` | `pub fn resp_sse_event(event: &str, data: &Map<String, Value>) -> String` |  |
| `respMessageItem` | `responses_stream.go` | `p429_translate::test_internals::resp_message_item` | `pub fn resp_message_item(item_id: &str, status: &str, text: &str, annotations: Option<Vec<Value>>) -> Map<String, Value>` |  |
| `respReasoningItem` | `responses_stream.go` | `p429_translate::test_internals::resp_reasoning_item` | `pub fn resp_reasoning_item(item_id: &str, text: &str, encrypted: &str) -> Map<String, Value>` |  |
| `newAnthToRespStream` | `responses_stream.go` | `p429_translate::test_internals::new_anth_to_resp_stream` | `pub fn new_anth_to_resp_stream(emit: Option<EmitCallback>, model: &str, reg: Option<ToolRegistry>) -> AnthToRespStream` | Also `AnthToRespStream::new(emit, model, reg)`. `emit` is `Option<EmitCallback>`; use `test_internals::vec_emit_cb` or `make_emit_cb` for closures. |
| `newTranslatingWriter` | `responses_stream.go` | `p429_translate::test_internals::new_translating_writer` | `pub fn new_translating_writer(client_stream: bool, model: &str, reg: Option<ToolRegistry>) -> crate::TranslatingWriter` | Drops Go `dst` `ResponseWriter` (writer owns `BufferSink` `tw.sink()`); also `TranslatingWriter::new(client_stream, model, reg)`. |
| `sanitizeSearchDomains` | `responses_tools.go` | `p429_translate::test_internals::sanitize_search_domains` | `pub fn sanitize_search_domains(v: &Value) -> Vec<Value>` |  |
| `repairSearchDomain` | `responses_tools.go` | `p429_translate::test_internals::repair_search_domain` | `pub fn repair_search_domain(s: &str) -> Option<String>` |  |
| `buildToolRegistry` | `responses_tools.go` | `p429_translate::build_tool_registry` | `pub fn build_tool_registry(tools: &[Value]) -> ToolRegistry` | Go `buildToolRegistry(tools []interface{})` -> pass `&tools` (`&[Value]`, `&[]` for Go `nil`). Returns `ToolRegistry` by value (`pub` fields `specs`, `ns_index`, `tools`). Golden `tReg(reg)` JSON = `p429_translate::t_reg_json(&reg)`. |
| `responsesToolName` | `responses_tools.go` | `p429_translate::test_internals::responses_tool_name` | `pub fn responses_tool_name(tool: &Map<String, Value>) -> String` |  |
| `flattenNamespaceToolName` | `responses_tools.go` | `p429_translate::test_internals::flatten_namespace_tool_name` | `pub fn flatten_namespace_tool_name(namespace: &str, name: &str) -> String` |  |
| `canonicalJSON` | `responses_tools.go` | `p429_translate::canonical_json` | `pub fn canonical_json(m: Option<&Map<String, Value>>) -> String` | `canonical_json(m: Option<&Map>) -> String` uses `SetEscapeHTML(false)` semantics. For arbitrary `Value` use `test_internals::canonical_json_value(&Value) -> String`. |
| `sanitizeToolUseInput` | `responses_tools.go` | `p429_translate::sanitize_tool_use_input` | `pub fn sanitize_tool_use_input(name: &str, input: Option<&Map<String, Value>>) -> Option<Map<String, Value>>` | Alias `p429_translate::sanitize_tool_input` has identical signature. `Option<Map>` `None` corresponds to Go `nil` map. |
| `sanitizeToolUseInputJSON` | `responses_tools.go` | `p429_translate::sanitize_tool_use_input_json` | `pub fn sanitize_tool_use_input_json(name: &str, raw: &str) -> String` | Alias `p429_translate::sanitize_tool_input_json` has identical signature. |
| `canonicalizeToolArguments` | `responses_tools.go` | `p429_translate::canonicalize_tool_arguments` | `pub fn canonicalize_tool_arguments(raw: &str) -> String` | Alias `p429_translate::canonicalize_args` has identical signature. |
| `customToolInputFromArguments` | `responses_tools.go` | `p429_translate::custom_tool_input_from_arguments` | `pub fn custom_tool_input_from_arguments(arguments: &str) -> String` | Alias `p429_translate::custom_tool_input` has identical signature. |
| `parseToolArgumentsObject` | `responses_tools.go` | `p429_translate::test_internals::parse_tool_arguments_object` | `pub fn parse_tool_arguments_object(arguments: &str) -> Value` |  |
| `toolCallItemID` | `responses_tools.go` | `p429_translate::tool_call_item_id` | `pub fn tool_call_item_id(reg: Option<&ToolRegistry>, call_id: &str, chat_name: &str) -> String` |  |
| `toolCallItemFromRegistry` | `responses_tools.go` | `p429_translate::tool_call_item_from_registry` | `pub fn tool_call_item_from_registry(reg: Option<&ToolRegistry>, item_id: &str, status: &str, call_id: &str, chat_name: &str, arguments: &str) -> Map<String, Value>` |  |
| `documentBlockFromInputFile` | `responses_tools.go` | `p429_translate::test_internals::document_block_from_input_file` | `pub fn document_block_from_input_file(part: Option<&Map<String, Value>>) -> Option<Map<String, Value>>` |  |
| `normalizedImageURL` | `responses_tools.go` | `p429_translate::test_internals::normalized_image_url` | `pub fn normalized_image_url(part: &Map<String, Value>) -> Option<Map<String, Value>>` |  |
| `isImageMimeType` | `responses_tools.go` | `p429_translate::test_internals::is_image_mime_type` | `pub fn is_image_mime_type(v: &str) -> bool` |  |
| `imageMediaPartFromToolPart` | `responses_tools.go` | `p429_translate::test_internals::image_media_part_from_tool_part` | `pub fn image_media_part_from_tool_part(part: &Map<String, Value>) -> Option<Map<String, Value>>` |  |
| `wholeStringImageDataURL` | `responses_tools.go` | `p429_translate::test_internals::whole_string_image_data_url` | `pub fn whole_string_image_data_url(s: &str) -> String` |  |
| `looksLikeBase64Payload` | `responses_tools.go` | `p429_translate::test_internals::looks_like_base64_payload` | `pub fn looks_like_base64_payload(s: &str) -> bool` |  |
| `clampBase64ishStrings` | `responses_tools.go` | `p429_translate::test_internals::clamp_base64ish_strings` | `pub fn clamp_base64ish_strings(v: &mut Value)` |  |
| `clampedString` | `responses_tools.go` | `p429_translate::test_internals::clamped_string` | `pub fn clamped_string(s: &str) -> String` |  |
| `stripMediaFromToolValue` | `responses_tools.go` | `p429_translate::test_internals::strip_media_from_tool_value` | `pub fn strip_media_from_tool_value(v: &Value, media_parts: &mut Vec<Value>, depth: i32) -> (Value, usize)` |  |
| `appendSanitizedToolResultValue` | `responses_tools.go` | `p429_translate::test_internals::append_sanitized_tool_result_value` | `pub fn append_sanitized_tool_result_value(v: &Value, content: &mut Vec<Value>, is_error: &mut bool)` |  |
| `alternateImageToolResultContent` | `responses_tools.go` | `p429_translate::test_internals::alternate_image_tool_result_content` | `pub fn alternate_image_tool_result_content(v: &Value) -> (Vec<Value>, bool, bool)` |  |
| `alphaHasResult` | `search_endpoint.go` | `p429_translate::test_internals::alpha_has_result` | `pub fn alpha_has_result(results: &[AlphaSearchResult], u: &str) -> bool` |  |
| `runAlphaDirectCommands` | `search_endpoint.go` | `p429_translate::test_internals::run_alpha_direct_commands` | `pub async fn run_alpha_direct_commands(cmds: Option<&AlphaSearchCommands>) -> (String, Vec<String>)` | `pub async fn`; `.await` it (Go took `ctx`; HTTP timeout is built-in 20s). |
| `alphaLiteralURL` | `search_endpoint.go` | `p429_translate::alpha_literal_url` | `pub fn alpha_literal_url(reference: &str) -> Result<String, crate::TranslateError>` |  |
| `alphaFetchPage` | `search_endpoint.go` | `p429_translate::test_internals::alpha_fetch_page` | `pub async fn alpha_fetch_page(u: &str) -> Result<(String, String), String>` | `pub async fn`; `.await` it. Returns `Result<(title, text), String>` (`Err(e)` string is Go `err.Error()`). |
| `alphaHTMLTitle` | `search_endpoint.go` | `p429_translate::alpha_html_title` | `pub fn alpha_html_title(page: &str) -> String` |  |
| `alphaHTMLToText` | `search_endpoint.go` | `p429_translate::alpha_html_to_text` | `pub fn alpha_html_to_text(page: &str) -> String` |  |
| `alphaFindSnippets` | `search_endpoint.go` | `p429_translate::alpha_find_snippets` | `pub fn alpha_find_snippets(text: &str, pattern: &str) -> String` |  |
| `alphaTimeAt` | `search_endpoint.go` | `p429_translate::alpha_time_at_now` | `pub fn alpha_time_at_now(offset: &str) -> String` | Go `alphaTimeAt(offset)` uses `time.Now()` -> `alpha_time_at_now(offset)`. Pure deterministic variant is `p429_translate::alpha_time_at(now_unix, offset)`. |
| `alphaUTCOffsetSeconds` | `search_endpoint.go` | `p429_translate::alpha_utc_offset_seconds` | `pub fn alpha_utc_offset_seconds(offset: &str) -> Option<i64>` | Returns `Option<i64>`. Tuple form `(i64, bool)` at `test_internals::alpha_utc_offset_seconds_pair(offset)`. |
| `alphaClip` | `search_endpoint.go` | `p429_translate::test_internals::alpha_clip` | `pub fn alpha_clip(s: &str, n: usize) -> String` |  |
| `alphaModelQueries` | `search_endpoint.go` | `p429_translate::test_internals::alpha_model_queries` | `pub fn alpha_model_queries(cmds: Option<&AlphaSearchCommands>) -> Vec<String>` |  |
| `runAlphaModelSearch` | `search_endpoint.go` | `p429_translate::test_internals::run_alpha_model_search` | `pub async fn run_alpha_model_search(state: &crate::TranslateState, next: &NextHandler, outer_req: &ProxyRequest, req: &AlphaSearchRequest, queries: &[String]) -> Result<(String, Vec<String>), String>` | `pub async fn`; `.await` it. Returns `Result<(String, Vec<String>), String>` (`(modelOut, urls, err)`). |
| `alphaSearchInput` | `search_endpoint.go` | `p429_translate::test_internals::alpha_search_input` | `pub fn alpha_search_input(req: &AlphaSearchRequest, prompt: &str) -> Result<Value, String>` |  |
| `alphaHasResultURL` | `search_endpoint.go` | `p429_translate::test_internals::alpha_has_result_url` | `pub fn alpha_has_result_url(urls: &[String], u: &str) -> bool` |  |

#### Go unexported methods on internal structs (57 rows covering all 58 methods)


The 58th method (`translatingWriter.applySearchGuard`) is inlined into `guard_body` as noted in its row below, so all 58 Go methods have documented Rust equivalents.

| Go receiver.method | Rust type | Method name | Exact Rust method signature | Notes |
|---|---|---|---|---|
| `anthToChatStream.chunk` | `AnthToChatStream` | `chunk` | `pub fn chunk(&self, delta: Map<String, Value>, finish: Value) -> Map<String, Value>` |  |
| `anthToChatStream.send` | `AnthToChatStream` | `send` | `pub fn send(&mut self, m: Map<String, Value>)` |  |
| `anthToChatStream.sendDone` | `AnthToChatStream` | `send_done` | `pub fn send_done(&mut self)` |  |
| `anthToChatStream.handleEvent` | `AnthToChatStream` | `handle_event` | `pub fn handle_event(&mut self, event: &str, data: &Map<String, Value>)` |  |
| `anthToChatStream.handleMessageStart` | `AnthToChatStream` | `handle_message_start` | `pub fn handle_message_start(&mut self, msg: Option<&Map<String, Value>>)` |  |
| `anthToChatStream.handleBlockStart` | `AnthToChatStream` | `handle_block_start` | `pub fn handle_block_start(&mut self, index: i64, cb: Option<&Map<String, Value>>)` |  |
| `anthToChatStream.emitText` | `AnthToChatStream` | `emit_text` | `pub fn emit_text(&mut self, t: &str)` |  |
| `anthToChatStream.handleBlockDelta` | `AnthToChatStream` | `handle_block_delta` | `pub fn handle_block_delta(&mut self, index: i64, delta: Option<&Map<String, Value>>)` |  |
| `anthToChatStream.handleBlockStop` | `AnthToChatStream` | `handle_block_stop` | `pub fn handle_block_stop(&mut self, index: i64)` |  |
| `anthToChatStream.handleMessageStop` | `AnthToChatStream` | `handle_message_stop` | `pub fn handle_message_stop(&mut self)` |  |
| `anthToChatStream.handleError` | `AnthToChatStream` | `handle_error` | `pub fn handle_error(&mut self, data: &Map<String, Value>)` |  |
| `anthToChatStream.finishReason` | `AnthToChatStream` | `finish_reason` | `pub fn finish_reason(&self) -> &'static str` |  |
| `anthToChatStream.buildChatCompletion` | `AnthToChatStream` | `build_chat_completion` | `pub fn build_chat_completion(&self) -> Map<String, Value>` |  |
| `chatTranslatingWriter.writeDstHeader` | `ChatTranslatingWriter` | `write_dst_header` | `pub fn write_dst_header(&mut self, status: u16, content_type: &str)` |  |
| `chatTranslatingWriter.handleSSEBlock` | `ChatTranslatingWriter` | `handle_sse_block` | `pub fn handle_sse_block(&mut self, block: &[u8])` |  |
| `chatTranslatingWriter.finish` | `ChatTranslatingWriter` | `finish` | `pub fn finish(&mut self)` |  |
| `chatTranslatingWriter.finishBuffered` | `ChatTranslatingWriter` | `finish_buffered` | `pub fn finish_buffered(&mut self)` |  |
| `dsmlScanner.feed` | `DsmlScanner` | `feed` | `pub fn feed(&mut self, s: &str) -> Vec<DsmlEvent>` |  |
| `dsmlScanner.flush` | `DsmlScanner` | `flush` | `pub fn flush(&mut self) -> Vec<DsmlEvent>` |  |
| `ThinkingStripper.feedLine` | `ThinkingStripper` | `feed_line` | `pub fn feed_line(&mut self, line: &[u8]) -> Option<Vec<u8>>` |  |
| `SearchTriple.sameOrigin` | `SearchTriple` (`p429_pipeline` / `p429_translate`) | `same_origin` | `pub fn same_origin(&self, other: &Self) -> bool` | Go `tri.sameOrigin(other)` -> Rust `tri.same_origin(&other)`. |
| `anthToRespStream.event` | `AnthToRespStream` | `event` | `pub fn event(&mut self, event: &str, data: &Map<String, Value>) -> String` |  |
| `anthToRespStream.outputItemAdded` | `AnthToRespStream` | `output_item_added` | `pub fn output_item_added(&mut self, output_index: i64, item: &Map<String, Value>) -> String` |  |
| `anthToRespStream.outputItemDone` | `AnthToRespStream` | `output_item_done` | `pub fn output_item_done(&mut self, output_index: i64, item: &Map<String, Value>) -> String` |  |
| `anthToRespStream.send` | `AnthToRespStream` | `send` | `pub fn send(&mut self, ev: String)` |  |
| `anthToRespStream.responseSkeleton` | `AnthToRespStream` | `response_skeleton` | `pub fn response_skeleton(&self, status: &str) -> Map<String, Value>` |  |
| `anthToRespStream.handleEvent` | `AnthToRespStream` | `handle_event` | `pub fn handle_event(&mut self, event: &str, data: &Map<String, Value>)` |  |
| `anthToRespStream.handleMessageStart` | `AnthToRespStream` | `handle_message_start` | `pub fn handle_message_start(&mut self, msg: Option<&Map<String, Value>>)` |  |
| `anthToRespStream.allocOutputIndex` | `AnthToRespStream` | `alloc_output_index` | `pub fn alloc_output_index(&mut self) -> i64` |  |
| `anthToRespStream.emitTextStart` | `AnthToRespStream` | `emit_text_start` | `pub fn emit_text_start(&mut self, bs: &mut BlockState)` |  |
| `anthToRespStream.emitTextChunk` | `AnthToRespStream` | `emit_text_chunk` | `pub fn emit_text_chunk(&mut self, bs: &mut BlockState, t: &str)` |  |
| `anthToRespStream.finishTextItem` | `AnthToRespStream` | `finish_text_item` | `pub fn finish_text_item(&mut self, bs: &mut BlockState)` |  |
| `anthToRespStream.consumeDSML` | `AnthToRespStream` | `consume_dsml` | `pub fn consume_dsml(&mut self, bs: &mut BlockState, evs: Vec<DsmlEvent>)` |  |
| `anthToRespStream.emitDSMLCall` | `AnthToRespStream` | `emit_dsml_call` | `pub fn emit_dsml_call(&mut self, call: &DsmlCall, idx: i64)` |  |
| `anthToRespStream.emitTextDelta` | `AnthToRespStream` | `emit_text_delta` | `pub fn emit_text_delta(&mut self, bs: &mut BlockState, t: &str)` |  |
| `anthToRespStream.handleBlockStart` | `AnthToRespStream` | `handle_block_start` | `pub fn handle_block_start(&mut self, index: i64, cb: Option<&Map<String, Value>>)` |  |
| `anthToRespStream.handleBlockDelta` | `AnthToRespStream` | `handle_block_delta` | `pub fn handle_block_delta(&mut self, index: i64, delta: Option<&Map<String, Value>>)` |  |
| `anthToRespStream.handleBlockStop` | `AnthToRespStream` | `handle_block_stop` | `pub fn handle_block_stop(&mut self, index: i64)` |  |
| `anthToRespStream.handleMessageStop` | `AnthToRespStream` | `handle_message_stop` | `pub fn handle_message_stop(&mut self)` |  |
| `anthToRespStream.handleError` | `AnthToRespStream` | `handle_error` | `pub fn handle_error(&mut self, data: &Map<String, Value>)` |  |
| `anthToRespStream.emptySearch` | `AnthToRespStream` | `empty_search` | `pub fn empty_search(&self) -> bool` |  |
| `anthToRespStream.buildFinalResponse` | `AnthToRespStream` | `build_final_response` | `pub fn build_final_response(&self) -> Map<String, Value>` |  |
| `translatingWriter.writeDstHeader` | `TranslatingWriter` | `write_dst_header` | `pub fn write_dst_header(&mut self, status: u16, content_type: &str)` |  |
| `translatingWriter.guardBody` | `TranslatingWriter` | `guard_body` | `pub fn guard_body(&mut self, mut resp: Map<String, Value>, orig: &[u8]) -> Vec<u8>` |  |
| `translatingWriter.handleSSEBlock` | `TranslatingWriter` | `handle_sse_block` | `pub fn handle_sse_block(&mut self, block: &[u8])` |  |
| `translatingWriter.finish` | `TranslatingWriter` | `finish` | `pub fn finish(&mut self)` |  |
| `translatingWriter.finishBuffered` | `TranslatingWriter` | `finish_buffered` | `pub fn finish_buffered(&mut self)` |  |
| `toolRegistry.addTool` | `ToolRegistry` | `add_tool` | `pub fn add_tool(&mut self, chat_name: &str, spec: ToolSpec, anth_tool: Map<String, Value>)` |  |
| `toolRegistry.addFunctionTool` | `ToolRegistry` | `add_function_tool` | `pub fn add_function_tool(&mut self, tool: &Map<String, Value>, namespace: &str)` |  |
| `toolRegistry.addCustomTool` | `ToolRegistry` | `add_custom_tool` | `pub fn add_custom_tool(&mut self, tool: &Map<String, Value>)` |  |
| `toolRegistry.addNamespaceCustomTool` | `ToolRegistry` | `add_namespace_custom_tool` | `pub fn add_namespace_custom_tool(&mut self, tool: &Map<String, Value>, namespace: &str)` |  |
| `toolRegistry.addCustomNamedTool` | `ToolRegistry` | `add_custom_named_tool` | `pub fn add_custom_named_tool(&mut self, tool: &Map<String, Value>, namespace: &str)` |  |
| `toolRegistry.addToolSearchTool` | `ToolRegistry` | `add_tool_search_tool` | `pub fn add_tool_search_tool(&mut self)` |  |
| `toolRegistry.addNamespaceTool` | `ToolRegistry` | `add_namespace_tool` | `pub fn add_namespace_tool(&mut self, tool: &Map<String, Value>)` |  |
| `toolRegistry.lookup` | `ToolRegistry` | `lookup` | `pub fn lookup(&self, chat_name: &str) -> Option<&ToolSpec>` |  |
| `toolRegistry.isCustomTool` | `ToolRegistry` | `is_custom_tool` | `pub fn is_custom_tool(&self, chat_name: &str) -> bool` |  |
| `toolRegistry.chatNameForFunction` | `ToolRegistry` | `chat_name_for_function` | `pub fn chat_name_for_function(&self, name: &str, namespace: &str) -> String` |  |
| `translatingWriter.applySearchGuard` | `TranslatingWriter` | `guard_body` (combined guard body) | `pub fn guard_body(&mut self, mut resp: Map<String, Value>, orig: &[u8]) -> Vec<u8>` | Go `applySearchGuard` logic is performed inside `guard_body` and invoked from `finish`/`finishBuffered` when `guard_text != ""`. Arm via `tw.arm_search_guard(fixed_text, on_hit)` or `ctrl.arm_search_guard(...)`. |

#### Go exported symbols referenced by `*_test.go` -> Rust


| Go exported symbol | Rust path / method | Exact Rust signature | Notes |
|---|---|---|---|
| `AlphaSearchHandler(next)` | `p429_translate::alpha_search_handler` | `pub fn alpha_search_handler(state: Arc<crate::TranslateState>, next: NextHandler) -> NextHandler` | Returns `NextHandler`. Also `serve_alpha_search(state, next, req).await`. |
| `ChatCompletionsHandler(next)` | `p429_translate::chat_completions_handler` | `pub fn chat_completions_handler(state: Arc<crate::TranslateState>, next: NextHandler) -> NextHandler` | Returns `NextHandler`. Also `serve_chat_completions(state, next, req).await`. |
| `ResponsesHandler(next)` | `p429_translate::responses_handler` | `pub fn responses_handler(state: Arc<crate::TranslateState>, next: NextHandler) -> NextHandler` | Returns `NextHandler`. Also `serve_responses(state, next, req).await`. |
| `CodexEffortToAnthropic(e)` | `p429_translate::codex_effort_to_anthropic` | `pub fn codex_effort_to_anthropic(effort: &str) -> String` |  |
| `EffortToThinkingBudget(e)` | `p429_translate::effort_to_thinking_budget` | `pub fn effort_to_thinking_budget(effort: &str) -> i64` |  |
| `MaybeUpgradeOffToLow(b, em, ts)` | `p429_translate::maybe_upgrade_off_to_low` | `pub fn maybe_upgrade_off_to_low(body: &[u8], eff_model: &str, think_style: &str) -> (Vec<u8>, bool, bool)` | Returns `(new_body, upgraded, abandoned)`. |
| `NewSearchTriple(url, model, api)` | `p429_translate::new_search_triple` | `pub fn new_search_triple(url: &str, model: &str, api: &str) -> SearchTriple` | Or `SearchTriple::new(url, model, api)`. Returns `SearchTriple` by value (`Some(t)` for Go pointer). |
| `NewThinkingStripper(ct)` | ``ThinkingStripper::new(ct)`` | `pub fn new(content_type: &str) -> Self` | Also `test_internals::new_thinking_stripper(ct)`. |
| `StripSearchBlocksInBody(b)` | `p429_translate::strip_search_blocks_in_body` | `pub fn strip_search_blocks_in_body(body: &[u8]) -> (Vec<u8>, usize, bool)` | Go `nb == nil` on `ok=false` corresponds to `nb == Vec::new()` (`b64_encode(&nb) == ""`). |
| `EncodeSearchEnvelopeAt(t, use, res, ts)` | `p429_translate::encode_search_envelope_at` | `pub fn encode_search_envelope_at(t: &SearchTriple, use_blk: &Map<String, Value>, res_blk: &Map<String, Value>, ts: i64) -> String` | Exact `env` string compared in golden suite. |
| `ReconcileResponsesServer(listen, next)` | ``TranslateState::reconcile_responses_server(&self, listen, next)`` | `pub fn reconcile_responses_server(&self, listen: &str, next: NextHandler) -> std::io::Result<Option<std::net::SocketAddr>>` | Method on `TranslateState` (per-instance, parallel-safe). Call inside `#[tokio::test]` (needs Tokio runtime for `TcpListener::from_std`). Returns `Ok(None)` for `listen == ""` (disable/no-op), `Ok(Some(bound_addr))` when bound (`127.0.0.1:0` picks an ephemeral port; read `state.responses_bound_addr()` too), `Err(io_err)` on bind failure after 300 ms `AddrInUse` retry. Go `defer ReconcileResponsesServer("", next)` -> `state.shutdown_responses_server()` (or `state.reconcile_responses_server("", next)`). |
| `LearnSearchCutoff(convID, ts)` | ``TranslateState::learn_search_cutoff` or `SearchCutoffMap::learn`` | `pub fn learn(&self, conv_id: &str, ts: std::time::SystemTime)` | Per-instance on `TranslateState` / `SearchCutoffMap` (`test_internals::SearchCutoffMap`). No process-global table. |
| `SearchCutoffFor(convID)` | ``TranslateState::search_cutoff_for` or `SearchCutoffMap::cutoff_for`` | `pub fn cutoff_for(&self, conv_id: &str) -> Option<SystemTime>` | `None` corresponds to Go zero `time.Time` (`ts.IsZero()`). |


Exported Go types used in tests: `SearchTriple` -> `p429_translate::SearchTriple` (`pipeline` struct), `SearchReplayCtx` -> `p429_translate::SearchReplayCtx` (`pub conv_id: String`, `pub proactive_cutoff: usize`, `pub restored: Vec<std::time::SystemTime>`), `ThinkingStripper` -> `p429_translate::ThinkingStripper`, `FlightTap` -> `p429_translate::FlightTap` (`pub trait FlightTap { fn append_content_down(&self, data: &[u8]); fn refresh_archived_down(&self); }`, implement on a struct using `Mutex<Vec<u8>>` interior mutability and pass `Arc<YourTap>`).

#### Go unexported constants and package-level variables -> Rust


| Go const/var | Rust equivalent |
|---|---|
| `alphaSearchCaptureMax` | `test_internals::ALPHA_SEARCH_CAPTURE_MAX` (`pub const ALPHA_SEARCH_CAPTURE_MAX` in the `test_internals` constants block above) |
| `alphaSearchHTTPTimeout` | `test_internals::ALPHA_SEARCH_HTTP_TIMEOUT_SECS` (`pub const ALPHA_SEARCH_HTTP_TIMEOUT_SECS: u64 = 20;`, seconds; Go duration is 20s) |
| `alphaSearchInstructions` | `test_internals::ALPHA_SEARCH_INSTRUCTIONS` (`pub const ALPHA_SEARCH_INSTRUCTIONS` in the `test_internals` constants block above) |
| `alphaSearchMaxBody` | `test_internals::ALPHA_SEARCH_MAX_BODY` (`pub const ALPHA_SEARCH_MAX_BODY` in the `test_internals` constants block above) |
| `alphaSearchPageMax` | `test_internals::ALPHA_SEARCH_PAGE_MAX` (`pub const ALPHA_SEARCH_PAGE_MAX` in the `test_internals` constants block above) |
| `alphaSearchTextMax` | `test_internals::ALPHA_SEARCH_TEXT_MAX` (`pub const ALPHA_SEARCH_TEXT_MAX` in the `test_internals` constants block above) |
| `base64ishMinBytes` | `test_internals::BASE64ISH_MIN_BYTES` (`pub const BASE64ISH_MIN_BYTES` in the `test_internals` constants block above) |
| `bkDropped` | `test_internals::BlockKind::Dropped` (`= 6`) |
| `bkInstantDone` | `test_internals::BlockKind::InstantDone` (`= 5`) |
| `bkRedactedThinking` | `test_internals::BlockKind::RedactedThinking` (`= 2`) |
| `bkSearchUse` | `test_internals::BlockKind::SearchUse` (`= 4`) |
| `bkText` | `test_internals::BlockKind::Text` (`= 0`, compares with `i32`) |
| `bkThinking` | `test_internals::BlockKind::Thinking` (`= 1`) |
| `bkToolUse` | `test_internals::BlockKind::ToolUse` (`= 3`) |
| `cbkDropped` | `ChatBlockKind::Dropped`; `CBK_DROPPED: i32 = 3` also available |
| `cbkText` | `test_internals::ChatBlockKind::Text`; `CBK_TEXT: i32 = 0` also in `test_internals` (compares via `PartialEq<i32>`) |
| `cbkThinking` | `ChatBlockKind::Thinking` (`test_internals::ChatBlockKind::Thinking`); `CBK_THINKING: i32 = 1` also available |
| `cbkToolUse` | `ChatBlockKind::ToolUse`; `CBK_TOOL_USE: i32 = 2` also available |
| `chatCompletionIDPrefix` | `test_internals::CHAT_COMPLETION_ID_PREFIX` (`pub const CHAT_COMPLETION_ID_PREFIX` in the `test_internals` constants block above) |
| `chatToolNameMaxLen` | `test_internals::CHAT_TOOL_NAME_MAX_LEN` (`pub const CHAT_TOOL_NAME_MAX_LEN` in the `test_internals` constants block above) |
| `customToolInputDesc` | `test_internals::CUSTOM_TOOL_INPUT_DESC` (`pub const CUSTOM_TOOL_INPUT_DESC` in the `test_internals` constants block above) |
| `customToolInputField` | `test_internals::CUSTOM_TOOL_INPUT_FIELD` (`pub const CUSTOM_TOOL_INPUT_FIELD` in the `test_internals` constants block above) |
| `customToolMetadataHead` | `test_internals::CUSTOM_TOOL_METADATA_HEAD` (`pub const CUSTOM_TOOL_METADATA_HEAD` in the `test_internals` constants block above) |
| `defaultResponsesMaxTokens` | `test_internals::DEFAULT_RESPONSES_MAX_TOKENS` (`pub const DEFAULT_RESPONSES_MAX_TOKENS` in the `test_internals` constants block above) |
| `dsmlCallEvent` | `DsmlEventKind::Call` or `DSML_CALL_EVENT: i32 = 1` (both in `test_internals`) |
| `dsmlMarker` | Go regex fragment string `` `[<＜]` + DSML_SPACE + `[\|｜]{1,4}` + DSML_SPACE + `DSML` + DSML_SPACE + `[\|｜]{1,4}` + DSML_SPACE `` (`DSML_SPACE` in `test_internals`; `dsmlMarker` itself is not used directly by tests) |
| `dsmlSpace` | `test_internals::DSML_SPACE` (`pub const DSML_SPACE` in the `test_internals` constants block above) |
| `dsmlTextEvent` | `DsmlEventKind::Text` (`test_internals::DsmlEventKind::Text`) or `DSML_TEXT_EVENT: i32 = 0` (both in `test_internals`) |
| `kimiSearchPreamble` | `test_internals::KIMI_SEARCH_PREAMBLE` (`pub const KIMI_SEARCH_PREAMBLE` in the `test_internals` constants block above) |
| `lowBudgetFloor` | `test_internals::LOW_BUDGET_FLOOR` (`pub const LOW_BUDGET_FLOOR` in the `test_internals` constants block above) |
| `maxMediaTraversalDepth` | `test_internals::MAX_MEDIA_TRAVERSAL_DEPTH` (`pub const MAX_MEDIA_TRAVERSAL_DEPTH` in the `test_internals` constants block above) |
| `midConversationSystemNote` | `test_internals::MID_CONVERSATION_SYSTEM_NOTE` (`pub const MID_CONVERSATION_SYSTEM_NOTE` in the `test_internals` constants block above) |
| `modeBuffered` | `test_internals::Mode::Buffered` or `MODE_BUFFERED: i32 = 2` (both in `test_internals`) |
| `modeSSE` | `test_internals::Mode::SSE` or `MODE_SSE: i32 = 1` (both in `test_internals`) |
| `modeUndecided` | `test_internals::Mode::Undecided` or `MODE_UNDECIDED: i32 = 0` (both in `test_internals`) |
| `searchEnvelopePrefix` | `test_internals::SEARCH_ENVELOPE_PREFIX` (`pub const SEARCH_ENVELOPE_PREFIX` in the `test_internals` constants block above) |
| `thinkingEnvelopePrefix` | `test_internals::THINKING_ENVELOPE_PREFIX` (`pub const THINKING_ENVELOPE_PREFIX` in the `test_internals` constants block above) |
| `tkCustom` | `p429_translate::ToolKind::Custom` (`= 2`) or `test_internals::TK_CUSTOM: ToolKind` |
| `tkFunction` | `p429_translate::ToolKind::Function` (`= 0`) or `test_internals::TK_FUNCTION: ToolKind` |
| `tkNamespace` | `p429_translate::ToolKind::Namespace` (`= 1`) or `test_internals::TK_NAMESPACE: ToolKind` |
| `tkToolSearch` | `p429_translate::ToolKind::ToolSearch` (`= 3`) or `test_internals::TK_TOOL_SEARCH: ToolKind` |
| `toolResultErrorMarker` | `test_internals::TOOL_RESULT_ERROR_MARKER` (`pub const TOOL_RESULT_ERROR_MARKER` in the `test_internals` constants block above) |
| `toolResultMediaMarker` | `test_internals::TOOL_RESULT_MEDIA_MARKER` (`pub const TOOL_RESULT_MEDIA_MARKER` in the `test_internals` constants block above) |
| `toolSearchProxyName` | `test_internals::TOOL_SEARCH_PROXY_NAME` (`pub const TOOL_SEARCH_PROXY_NAME` in the `test_internals` constants block above) |
| `wholeDataURLMinBytes` | `test_internals::WHOLE_DATA_URL_MIN_BYTES` (`pub const WHOLE_DATA_URL_MIN_BYTES` in the `test_internals` constants block above) |

#### Go context-key types/vars -> `RequestMeta` / `ProxyRequest` fields


| Go context key | Rust field on `ProxyRequest.meta` (`p429_pipeline::RequestMeta`) |
|---|---|
| `CtxKeyTranslated` (`ctxKeyTranslatedT`) | `meta.translated: TranslatedKind` (`Native`, `Responses`, `ResponsesRaw`, `Chat`; `.as_str()` -> `""`, `"responses"`, `"responses-raw"`, `"chat"`) |
| `CtxKeyConvID` (`ctxKeyConvIDT`) | `meta.conv_id: String` |
| `CtxKeyThink` (`ctxKeyThinkT`) | `meta.think: String` |
| `CtxKeyNone2Low` (`ctxKeyNone2LowT`) | `meta.n2l: N2LMode` (`.to_i32()` -> `0`/`1`/`2`) |
| `CtxKeySearchReplay` (`ctxKeySearchReplayT`) | `meta.search_replay: Option<SearchReplayCtx>` (`pub conv_id: String`, `pub proactive_cutoff: usize`, `pub restored: Vec<SystemTime>`) |
| `CtxKeyReqDown` (`ctxKeyReqDownT`) | `meta.req_down: Option<bytes::Bytes>` (`meta.req_down.as_ref().map(\|b\| b.as_ref())`) |
| `CtxKeyAlphaSearch` (`ctxKeyAlphaSearchT`) | `meta.alpha_search: bool` |
| (none in Go ctx; Rust-only bridge handle) | `meta.ctrl: Option<Arc<ResponseControl>>` (created by translation handlers before calling `next(r2)`) |
| (Go `r.Context()` cancellation) | `meta.cancel: tokio_util::sync::CancellationToken` |
| `ctxKey*` marker struct types | No Rust marker types needed (fields on `RequestMeta` replace context values). |

#### Go unexported types -> Rust types


| Go type | Rust type / fields |
|---|---|
| `toolKind` | `p429_translate::ToolKind` (`test_internals::ToolKind` too) |
| `toolSpec` | `p429_translate::ToolSpec` (fields `pub kind: ToolKind`, `pub name: String`, `pub namespace: String`, `pub chat_name: String`, `pub anth_tool: Map`) |
| `toolRegistry` | `p429_translate::ToolRegistry` (fields `pub specs: BTreeMap<String, ToolSpec>`, `pub ns_index: BTreeMap<String, String>`, `pub tools: Vec<Value>`) |
| `dsmlCall` | `p429_translate::DsmlCall` (`pub name: String`, `pub args: Map`; for Text events in JSON use `dsml_event_json` which emits `call_args: null` and `call_name: ""`) |
| `dsmlEvent` | `p429_translate::DsmlEvent` (`pub kind: DsmlEventKind`, `pub text: String`, `pub call: DsmlCall`) |
| `dsmlEventKind` | `p429_translate::DsmlEventKind` (`Text = 0`, `Call = 1`; `#[repr(i32)]` with `PartialEq<i32>`) |
| `dsmlScanner` | `p429_translate::DsmlScanner` (all fields `pub`: `pub buf: String`, `pub in_env: bool`; methods `pub fn new() -> Self` (`Default` also implemented), `pub fn feed(&mut self, s: &str) -> Vec<DsmlEvent>`, `pub fn flush(&mut self) -> Vec<DsmlEvent>`) |
| `dsmlToolCallItem` | `p429_translate::test_internals::DsmlToolCallItem` |
| `anthToRespStream` | `p429_translate::AnthToRespStream` (also `test_internals::AnthToRespStream`) |
| `anthToChatStream` | `p429_translate::AnthToChatStream` (also `test_internals::AnthToChatStream`) |
| `translatingWriter` | `p429_translate::TranslatingWriter` |
| `chatTranslatingWriter` | `p429_translate::ChatTranslatingWriter` |
| `blockKind` / `blockState` | `test_internals::BlockKind` / `test_internals::BlockState` (`pub` fields; `BlockState::default()` available) |
| `chatBlockKind` / `chatBlockState` | `test_internals::ChatBlockKind` / `test_internals::ChatBlockState` (`pub` fields; `Default` implemented) |
| `mode` (writer mode type) | `p429_translate::Mode` (`test_internals::Mode` too) |
| `webCitation` | `p429_translate::test_internals::WebCitation` |
| `alphaSearchRequest` and `alpha*Op` / `alphaSearchQuery` / `alphaSearchCommands` / `alphaSearchResult` | `p429_translate::test_internals::AlphaSearchRequest`, `AlphaOpenOp`, `AlphaClickOp`, `AlphaFindOp`, `AlphaScreenshotOp`, `AlphaFinanceOp`, `AlphaWeatherOp`, `AlphaSportsOp`, `AlphaTimeOp`, `AlphaSearchQuery`, `AlphaSearchCommands`, `AlphaSearchResult` (all `pub` fields; also `test_internals::parse_alpha_search_request(&[u8]) -> Result<AlphaSearchRequest, String>` parses raw JSON into them). Field rename notes: `AlphaFinanceOp.op_type` has `#[serde(rename = "type")]`, `AlphaSportsOp.fn_name` has `#[serde(rename = "fn")]`, `AlphaSearchResult.result_type` has `#[serde(rename = "type")]`. |
| `alphaCaptureWriter` | Go internal capture `ResponseWriter` for `runAlphaModelSearch`. Rust `run_alpha_model_search` calls `serve_responses_with_core` and collects `ProxyResponse` body directly (`ALPHA_SEARCH_CAPTURE_MAX` cap), so no writer type is needed. |
| `tapResponseWriter` | Go `ResponseWriter` wrapper for `down_tap`. Rust writer calls `tap.append_content_down(data)` inside its single `write_client_bytes` method before `sink.write`, so every client byte (`emit`, `finish`, error bodies, guard replacement) is teed exactly once. |

#### Go test-file helper functions/vars -> `support` / `test_internals` / local port

Go's `plan/translate_groups.json` assigns whole Go test files to each group (never splits a single file across groups). Every helper referenced by more than one Go test file is already provided in `support` (and `test_internals` where applicable) with the exact same semantics. Single-file helpers list their owning group below so you can port them locally inside your own `tests/t_*.rs` without cross-worker conflicts.

| Go helper | Owning group(s) / file | Rust replacement | Exact signature or usage |
|---|---|---|---|
| `additionalToolsBody` | t_tools (`additional_tools_test.go`) | `local in test file` | Builds Responses body with `additional_tools`. Only used in `additional_tools_test.go` (`t_tools`): port locally in `tests/t_tools.rs`. |
| `chatTestSSE` | t_streams (`chat_test.go`) | `support::chat_test_sse` | `pub fn chat_test_sse() -> String` Also `p429_testkit::chat_test_sse()`. |
| `parseChatChunks` | t_streams (`chat_test.go`) | `support::parse_chat_chunks` | `pub fn parse_chat_chunks(body: &str) -> (Vec<Map<String, Value>>, bool)` Go signature `(t, body) -> (chunks, done)` becomes `support::parse_chat_chunks(body: &str) -> (Vec<Map>, bool)` (identical parsing logic). Also `test_internals::parse_chat_chunks`. |
| `collectDSMLEvents` | t_search (`dsml_test.go`) | `test_internals::collect_dsml_events` | `pub fn collect_dsml_events(evs: &[DsmlEvent]) -> (String, Vec<DsmlCall>)` Exact Go helper from `dsml_test.go` promoted to `test_internals`. Also `p429_translate::dsml_event_json(&ev) -> Value` for per-event JSON. |
| `assertExecCommandCall` | t_search (`dsml_test.go`) | `local in test file` | Only used in `dsml_test.go` (`t_search`): port locally in `tests/t_search.rs` (asserts `call.name == "exec_command"` or shell command per Go source `dsml_test.go`). |
| `dsmlLeakedText` | t_search (`dsml_test.go`) | `local in test file` | String fixture constant in `dsml_test.go` only (`t_search`): copy literal into `const DSML_LEAKED_TEXT: &str = ...` in `tests/t_search.rs`. |
| `codexWorldStateBody` | t_adaptive (`mid_conversation_developer_test.go`) | `local in test file` | Only used in `mid_conversation_developer_test.go` (`t_adaptive`): port locally (Go variadic `snapshots ...string` -> `snapshots: &[&str]`). |
| `translateWorldState` | t_adaptive (`mid_conversation_developer_test.go`) | `local in test file` | Local test wrapper calling `responses_to_anthropic_triple(..., keep_mid_dev = keepMid)` (`t_adaptive`): port locally using crate root `responses_to_anthropic_triple`. |
| `systemOf` | t_adaptive (`mid_conversation_developer_test.go`) | `local in test file` | One-line helper `out.get("system").and_then(\|v\| v.as_str()).unwrap_or("")` -> `p429_jsonutil::obj_str(Some(&out), "system")`. Port locally in `t_adaptive`. |
| `messagesOf` | t_adaptive (`mid_conversation_developer_test.go`) | `local in test file` | Extracts `out["messages"]` array. In Rust `out.get("messages").and_then(\|v\| v.as_array()).cloned().unwrap_or_default()` yields `Vec<Value>` (or map to `Map` via `as_object().unwrap().clone()`). Port locally in `t_adaptive`. |
| `messageJSON` | t_adaptive (`mid_conversation_developer_test.go`) | `local in test file` | Local helper in `t_adaptive`: map messages through `p429_jsonutil::to_go_json_vec(&m)` converted to `String`. |
| `renderedPrompt` | t_adaptive (`mid_conversation_developer_test.go`) | `local in test file` | Local helper in `t_adaptive`: `system` + message texts per Go source. |
| `stripSSEInput` | t_adaptive (`off2low_test.go`) | `local in test file` | String fixture in `off2low_test.go` only (`t_adaptive`): copy literal into local `const` in `tests/t_adaptive.rs`. |
| `toolTurnBody` | t_streams (`responses_adaptive_test.go`) | `local in test file` | Only used in `responses_adaptive_test.go` (`t_streams`): port locally in `tests/t_streams.rs`. |
| `effortEchoSSE` | t_streams (`responses_effort_echo_test.go`) | `local in test file` | String fixture in `responses_effort_echo_test.go` only (`t_streams`): copy literal into local `const` in `tests/t_streams.rs`. |
| `grokOneShotSearchMsg` | t_search (`responses_grok_compat_test.go`) | `local in test file` | Only used in `responses_grok_compat_test.go` (`t_search`): port locally in `tests/t_search.rs`. |
| `findWSCallItems` | t_search (`responses_grok_compat_test.go`) | `local in test file` | Only used in `responses_grok_compat_test.go` (`t_search`): filter `output` array items with `type == "web_search_call"`. |
| `respStreamEvents` | `t_search`, `t_tools` (`responses_seq_test.go`) | `support::resp_stream_events` | `pub fn resp_stream_events(body: &str) -> (Vec<String>, Vec<Map<String, Value>>)` Cross-group (`t_search` + `t_tools`): provided in `support`. Also `test_internals::resp_stream_events`. |
| `assertSeqNumbers` | `t_search`, `t_tools` (`responses_seq_test.go`) | `support::assert_seq_numbers` | `pub fn assert_seq_numbers(datas: &[Map<String, Value>])` Cross-group (`t_search` + `t_tools`): `support::assert_seq_numbers(&datas)` (or `support::assert_seq_numbers_named(&names, &datas)`). Non-empty assert and `sequence_number == i` check match Go. |
| `feedSSEToConv` | `t_adaptive`, `t_core`, `t_search`, `t_tools` (`responses_test.go`) | `support::feed_sse_to_conv` | Cross-group (used by `t_adaptive`, `t_core`, `t_search`, `t_tools`): re-exported in `support` and also in `test_internals` (`ti::feed_sse_to_conv`). Signature: `pub fn feed_sse_to_conv(conv: &mut AnthToRespStream, sse: &str)`. |
| `testSSEEmptySearchTriplet` | t_core (`responses_test.go`) | `support::test_sse_empty_search_triplet` | `pub fn test_sse_empty_search_triplet() -> String` Also `p429_testkit::test_sse_empty_search_triplet()`. |
| `toolUseSSE` | t_tools (`responses_tools_test.go`) | `local in test file` | Only used in `responses_tools_test.go` (`t_tools`): port locally in `tests/t_tools.rs` (SSE format helper from `toolID, toolName, delta1, delta2`). |
| `alphaSearchTestConfig` | t_search (`search_endpoint_test.go`) | `support::test_config_state / support::test_translate_state / support::TranslateTestRig` | Do not port via global config mutation. Each Go test calling `alphaSearchTestConfig(t)` (used by all 6 tests in `search_endpoint_test.go`, group `t_search`) must instead create a fresh `Arc<TranslateState>` per test: `let state = support::test_translate_state();` (default empty `Config` stored on a fresh `ConfigState`, identical to `config.Store(&config.Config{})`) and pass `state` to `alpha_search_handler(state, next)`. |
| `testSearchBlockPair` | t_search (`search_envelope_test.go`) | `support::test_search_block_pair` | `pub fn test_search_block_pair() -> (Map<String, Value>, Map<String, Value>)` Exact `(use_blk, res_blk)` map pair matching Go `testSearchBlockPair()` byte-for-byte (`id: "srvtoolu_1"`, `query: "测试查询"`, `encrypted_content: "ENC_BLOB_123"`). |
| `testSSEStreamedQuerySearch` | t_search (`search_envelope_test.go`) | `support::test_sse_streamed_query_search` | `pub fn test_sse_streamed_query_search() -> String` Also `p429_testkit::test_sse_streamed_query_search()`. |
| `encodeSearchEnvelopeWithTs` | t_search (`search_envelope_test.go`) | `p429_translate::encode_search_envelope_with_ts` | `pub fn encode_search_envelope_with_ts(t: Option<&SearchTriple>, use_blk: Option<&Map<String, Value>>, res_blk: Option<&Map<String, Value>>, ts: i64) -> String` Also at `test_internals::encode_search_envelope_with_ts` and `p429_translate::encode_search_envelope_with_ts`. Signature: `pub fn encode_search_envelope_with_ts(t: Option<&SearchTriple>, use_blk: Option<&Map>, res_blk: Option<&Map>, ts: i64) -> String` (`ts <= 0` omits `"ts"` exactly like Go helper). Pass `(Some(&tri), Some(&use), Some(&res), ts)`. |
| `resetSearchCutoffForTest` | t_search (`search_envelope_test.go`) | `test_internals::SearchCutoffMap + test_internals::convert_input_to_messages_with_cutoff_map` | `pub fn convert_input_to_messages_with_cutoff_map(items: &[Value], reg: Option<&ToolRegistry>, req_triple: Option<&SearchTriple>, replay: Option<&mut SearchReplayCtx>, cutoffs: Option<&SearchCutoffMap>) -> Result<Vec<Map>, crate::TranslateError>` Parallel-safe per-test replacement: `let cutoffs = SearchCutoffMap::new();` replaces `defer resetSearchCutoffForTest()()` (drop at scope end). `LearnSearchCutoff("c-water", cut)` -> `cutoffs.learn("c-water", cut)` (`cut: SystemTime`, e.g. `UNIX_EPOCH + Duration::from_secs(...)`). For `convertInputToMessages(items, reg, tri, replay)` calls in that test use `ti::convert_input_to_messages_with_cutoff_map(&items, Some(&reg), Some(&tri), Some(&mut replay), Some(&cutoffs))?` (pass `None` for cutoffs or `Some(&cutoffs)` uniformly since empty map has no watermark). `replay.conv_id`, `replay.proactive_cutoff`, `replay.restored` are `pub` fields. Verified end-to-end in `tests/support_smoke.rs` `watermark_cutoff_map_matches_go_waterlevel_test`. |
| `topLevelKeys` | `t_adaptive` (and shared) (`testhelpers_test.go`) | `support::top_level_keys` | `pub fn top_level_keys(b: &[u8]) -> Vec<String>` Cross-file (`off2low_test.go` `t_adaptive` and shared): `support::top_level_keys(b: &[u8]) -> Vec<String>` (top-level JSON object keys in source order). Also `test_internals::top_level_keys`. |
| `testSSEAllBlocks` | `t_adaptive`, `t_core`, `t_search`, `t_tools` (`testhelpers_test.go`) | `support::test_sse_all_blocks` | `pub fn test_sse_all_blocks() -> String` Cross-group (`t_adaptive`, `t_core`, `t_search`, `t_tools`): `support::test_sse_all_blocks() -> String` (also `p429_testkit::test_sse_all_blocks()`). |
| `fakeTap (struct in dualside_test.go)` | t_tools (`dualside_test.go`) | `support::RecordingFlightTap` | `RecordingFlightTap::new() -> Self`, `down_bytes(&self) -> Vec<u8>`, `down_string(&self) -> String`, `refresh_count(&self) -> usize`, fields `pub down: Mutex<Vec<u8>>`, `pub refreshes: AtomicUsize` Go `fakeTap` records `down` bytes and ignores `RefreshArchivedDown`. Rust `RecordingFlightTap` (`impl FlightTap`) records `down` (`tap.down_bytes()`, `tap.down_string()`) and `refreshes` (`tap.refresh_count()`). Example in recipes below. |

### Stage B target assignments (from `tools/coverage/plan/translate_groups.json`)


Exact disjoint ownership of all 137 top-level Go tests (sum `27 + 28 + 28 + 24 + 30 = 137`) and 33 subtests (`14 + 13 + 6 = 33`), plus endpoint IDs. Stage A wrote no `tools/coverage/maps/**` fragments and Stage B workers own only their assigned `tests/t_*.rs` file (and their own map fragment if parent instructs so).
- Endpoint IDs to exercise in Rust: `t_core` owns `endpoint::POST /chat/completions`, `endpoint::POST /responses`, `endpoint::POST /v1/chat/completions`, `endpoint::POST /v1/responses`. `t_search` owns `endpoint::POST /alpha/search` and `endpoint::POST /v1/alpha/search`. Use `responses_router(state, next)` with `router_call`/`testkit::local_req` (or real HTTP via `reconcile_responses_server` on `127.0.0.1:0`) and verify status, headers, body, and that inner `next` receives the translated `/v1/messages` request (or direct alpha search result).

#### `tests/t_core.rs` (`t_core`): 27 top-level tests, 14 subtests


Go source files owned by this target: `internal/translate/responses_test.go`, `internal/translate/search_guard_evidence_test.go`.

Endpoint IDs assigned to this target: `endpoint::POST /chat/completions`, `endpoint::POST /responses`, `endpoint::POST /v1/chat/completions`, `endpoint::POST /v1/responses`.

| Go test function | Location (lines) | Go subtests (`go_subtests` / subtest names) |
|---|---|---|
| `TestResponsesToAnthropicSimple` | `internal/translate/responses_test.go:23-52` | (no `go_subtests` entries) |
| `TestResponsesToAnthropicFunctionCallMerging` | `internal/translate/responses_test.go:53-94` | (no `go_subtests` entries) |
| `TestResponsesToAnthropicOrphanOutputDropped` | `internal/translate/responses_test.go:95-116` | (no `go_subtests` entries) |
| `TestResponsesToAnthropicLeadingUserInserted` | `internal/translate/responses_test.go:117-142` | (no `go_subtests` entries) |
| `TestResponsesToAnthropicIncompleteToolTurnDropped` | `internal/translate/responses_test.go:143-177` | (no `go_subtests` entries) |
| `TestResponsesToAnthropicThinkingBudget` | `internal/translate/responses_test.go:178-209` | (no `go_subtests` entries) |
| `TestResponsesToAnthropicThinkStyleOverride` | `internal/translate/responses_test.go:210-273` | (no `go_subtests` entries) |
| `TestResponsesThinkMode` | `internal/translate/responses_test.go:274-296` | `TestResponsesThinkMode/effort_OFF_大小写不敏感`, `TestResponsesThinkMode/effort_high`, `TestResponsesThinkMode/effort_minimal`, `TestResponsesThinkMode/effort_none_归并为关`, `TestResponsesThinkMode/reasoning_非对象`, `TestResponsesThinkMode/无_effort`, `TestResponsesThinkMode/无_reasoning_字段` |
| `TestResponsesToAnthropicToolChoiceAndTools` | `internal/translate/responses_test.go:297-337` | (no `go_subtests` entries) |
| `TestThinkingEnvelopeRoundTrip` | `internal/translate/responses_test.go:338-363` | (no `go_subtests` entries) |
| `TestAnthropicToResponsesObject` | `internal/translate/responses_test.go:364-439` | (no `go_subtests` entries) |
| `TestAnthToRespStreamAllBlocks` | `internal/translate/responses_test.go:440-562` | (no `go_subtests` entries) |
| `TestAnthToRespStreamDropsEmptySearchTriplet` | `internal/translate/responses_test.go:563-601` | (no `go_subtests` entries) |
| `TestAnthToRespStreamStripsRepeatedPreamble` | `internal/translate/responses_test.go:602-655` | (no `go_subtests` entries) |
| `TestAnthToRespStreamDropsSearchQueryEcho` | `internal/translate/responses_test.go:656-692` | (no `go_subtests` entries) |
| `TestAnthropicToResponsesObjectDropsEmptySearch` | `internal/translate/responses_test.go:693-717` | (no `go_subtests` entries) |
| `TestAnthropicToResponsesObjectKeepsRealSearch` | `internal/translate/responses_test.go:718-755` | (no `go_subtests` entries) |
| `TestStripRepeatedPreamble` | `internal/translate/responses_test.go:756-775` | (no `go_subtests` entries) |
| `TestStripSearchQueryEcho` | `internal/translate/responses_test.go:776-799` | (no `go_subtests` entries) |
| `TestConvertInputDropsSearchQueryEcho` | `internal/translate/responses_test.go:800-838` | (no `go_subtests` entries) |
| `TestConvertInputKeepsNonEmptySearch` | `internal/translate/responses_test.go:839-895` | (no `go_subtests` entries) |
| `TestConvertInputMediaFallback` | `internal/translate/responses_test.go:896-934` | (no `go_subtests` entries) |
| `TestTranslatingWriterNonStream` | `internal/translate/responses_test.go:935-961` | (no `go_subtests` entries) |
| `TestTranslatingWriterStreamSplitWrite` | `internal/translate/responses_test.go:962-993` | (no `go_subtests` entries) |
| `TestReconcileResponsesServer` | `internal/translate/responses_test.go:994-1039` | (no `go_subtests` entries) |
| `TestAnthropicSearchEvidence` | `internal/translate/search_guard_evidence_test.go:11-41` | `TestAnthropicSearchEvidence/empty_result`, `TestAnthropicSearchEvidence/null_content`, `TestAnthropicSearchEvidence/one_source`, `TestAnthropicSearchEvidence/other_server_tool`, `TestAnthropicSearchEvidence/plain_text`, `TestAnthropicSearchEvidence/search_use_only`, `TestAnthropicSearchEvidence/two_sources_one_blank` |
| `TestEmptySearchRequiresBothHalves` | `internal/translate/search_guard_evidence_test.go:42-59` | (no `go_subtests` entries) |

#### `tests/t_tools.rs` (`t_tools`): 28 top-level tests, 0 subtests


Go source files owned by this target: `internal/translate/additional_tools_test.go`, `internal/translate/dualside_test.go`, `internal/translate/responses_seq_test.go`, `internal/translate/responses_tools_test.go`.

| Go test function | Location (lines) | Go subtests (`go_subtests` / subtest names) |
|---|---|---|
| `TestResponsesToolsMergesAdditionalTools` | `internal/translate/additional_tools_test.go:52-66` | (no `go_subtests` entries) |
| `TestResponsesToolsDedupesAdditionalAgainstTopLevel` | `internal/translate/additional_tools_test.go:67-74` | (no `go_subtests` entries) |
| `TestNamespaceCustomToolRegistryAndReplay` | `internal/translate/additional_tools_test.go:75-109` | (no `go_subtests` entries) |
| `TestResponsesTranslationSendsAdditionalTools` | `internal/translate/additional_tools_test.go:110-137` | (no `go_subtests` entries) |
| `TestResponsesHasWebSearchFromAdditionalTools` | `internal/translate/additional_tools_test.go:138-152` | (no `go_subtests` entries) |
| `TestTranslatingWriterDownTap` | `internal/translate/dualside_test.go:22-58` | (no `go_subtests` entries) |
| `TestResponsesStreamSequenceNumbers` | `internal/translate/responses_seq_test.go:68-86` | (no `go_subtests` entries) |
| `TestResponsesStreamSequenceNumbersInterrupted` | `internal/translate/responses_seq_test.go:87-107` | (no `go_subtests` entries) |
| `TestResponsesStreamFailedErrorObject` | `internal/translate/responses_seq_test.go:108-143` | (no `go_subtests` entries) |
| `TestResponsesStreamSequenceNumbersBackfill` | `internal/translate/responses_seq_test.go:144-168` | (no `go_subtests` entries) |
| `TestCustomToolWrappedAndChoicePreserved` | `internal/translate/responses_tools_test.go:18-68` | (no `go_subtests` entries) |
| `TestStringToolBecomesCustom` | `internal/translate/responses_tools_test.go:69-79` | (no `go_subtests` entries) |
| `TestCustomToolCallReplay` | `internal/translate/responses_tools_test.go:80-118` | (no `go_subtests` entries) |
| `TestIncompleteCustomToolCallDropped` | `internal/translate/responses_tools_test.go:119-140` | (no `go_subtests` entries) |
| `TestCustomToolInputUnwrap` | `internal/translate/responses_tools_test.go:141-159` | (no `go_subtests` entries) |
| `TestNamespaceToolRoundTrip` | `internal/translate/responses_tools_test.go:160-232` | (no `go_subtests` entries) |
| `TestFlattenNamespaceToolNameTruncation` | `internal/translate/responses_tools_test.go:233-256` | (no `go_subtests` entries) |
| `TestToolChoiceNamespaceAndUnknown` | `internal/translate/responses_tools_test.go:257-285` | (no `go_subtests` entries) |
| `TestToolSearchRoundTrip` | `internal/translate/responses_tools_test.go:286-349` | (no `go_subtests` entries) |
| `TestReadToolPagesSanitize` | `internal/translate/responses_tools_test.go:350-418` | (no `go_subtests` entries) |
| `TestStreamCustomToolCall` | `internal/translate/responses_tools_test.go:419-463` | (no `go_subtests` entries) |
| `TestStreamNamespaceToolCall` | `internal/translate/responses_tools_test.go:464-504` | (no `go_subtests` entries) |
| `TestStreamReadToolSanitize` | `internal/translate/responses_tools_test.go:505-543` | (no `go_subtests` entries) |
| `TestMCPToolImageNotStringified` | `internal/translate/responses_tools_test.go:544-583` | (no `go_subtests` entries) |
| `TestJSONStringNestedToolImage` | `internal/translate/responses_tools_test.go:584-632` | (no `go_subtests` entries) |
| `TestToolResultErrorMarker` | `internal/translate/responses_tools_test.go:633-656` | (no `go_subtests` entries) |
| `TestInputFileToDocument` | `internal/translate/responses_tools_test.go:657-704` | (no `go_subtests` entries) |
| `TestUsageCacheWriteTokens` | `internal/translate/responses_tools_test.go:705-722` | (no `go_subtests` entries) |

#### `tests/t_adaptive.rs` (`t_adaptive`): 28 top-level tests, 13 subtests


Go source files owned by this target: `internal/translate/mid_conversation_developer_test.go`, `internal/translate/none2low_test.go`, `internal/translate/off2low_test.go`.

| Go test function | Location (lines) | Go subtests (`go_subtests` / subtest names) |
|---|---|---|
| `TestMidConversationDeveloperHoistedByDefault` | `internal/translate/mid_conversation_developer_test.go:95-109` | (no `go_subtests` entries) |
| `TestKeepMidConversationDeveloperDemotesInPlace` | `internal/translate/mid_conversation_developer_test.go:110-156` | (no `go_subtests` entries) |
| `TestKeepMidConversationDeveloperKeepsPromptPrefixStable` | `internal/translate/mid_conversation_developer_test.go:157-197` | (no `go_subtests` entries) |
| `TestKeepMidConversationDeveloperLeavesLeadingOnlyRequestsAlone` | `internal/translate/mid_conversation_developer_test.go:198-231` | (no `go_subtests` entries) |
| `TestKeepMidConversationDeveloperDemotesStringContent` | `internal/translate/mid_conversation_developer_test.go:232-252` | (no `go_subtests` entries) |
| `TestNone2LowUpgradeShapes` | `internal/translate/none2low_test.go:20-110` | (no `go_subtests` entries) |
| `TestNone2LowUpgradeToolContinuation` | `internal/translate/none2low_test.go:111-152` | (no `go_subtests` entries) |
| `TestNone2LowTryOnInvalidHistory` | `internal/translate/none2low_test.go:153-226` | (no `go_subtests` entries) |
| `TestNone2LowToolChoiceConflict` | `internal/translate/none2low_test.go:227-265` | (no `go_subtests` entries) |
| `TestAnthToRespStreamStripThinking` | `internal/translate/none2low_test.go:266-308` | (no `go_subtests` entries) |
| `TestTranslatingWriterStripThinkingNonStream` | `internal/translate/none2low_test.go:309-339` | (no `go_subtests` entries) |
| `TestAnthropicToResponsesObjectStripThinking` | `internal/translate/none2low_test.go:340-372` | (no `go_subtests` entries) |
| `TestAllowNoThinkBlock4Anthropic` | `internal/translate/none2low_test.go:373-452` | (no `go_subtests` entries) |
| `TestAllowNoThinkBlock4AnthropicConfigDefault` | `internal/translate/none2low_test.go:453-465` | (no `go_subtests` entries) |
| `TestLowThinkingBudget` | `internal/translate/off2low_test.go:14-30` | (no `go_subtests` entries) |
| `TestUpgradeOffToLowShapes` | `internal/translate/off2low_test.go:31-79` | (no `go_subtests` entries) |
| `TestUpgradeOffToLowThinkStyleOverride` | `internal/translate/off2low_test.go:80-140` | (no `go_subtests` entries) |
| `TestUpgradeOffToLowDetection` | `internal/translate/off2low_test.go:141-174` | `TestUpgradeOffToLowDetection/adaptive_不动`, `TestUpgradeOffToLowDetection/effort_disabled_升级`, `TestUpgradeOffToLowDetection/effort_low_不动`, `TestUpgradeOffToLowDetection/effort_none_升级`, `TestUpgradeOffToLowDetection/effort_off_升级`, `TestUpgradeOffToLowDetection/thinking_disabled_升级`, `TestUpgradeOffToLowDetection/thinking_enabled_不动`, `TestUpgradeOffToLowDetection/thinking_在则不看_effort`, `TestUpgradeOffToLowDetection/无思考字段不动` |
| `TestUpgradeOffToLowGuard` | `internal/translate/off2low_test.go:175-206` | `TestUpgradeOffToLowGuard/adaptive_2047_放弃`, `TestUpgradeOffToLowGuard/adaptive_64_放弃`, `TestUpgradeOffToLowGuard/budget_1500_放弃`, `TestUpgradeOffToLowGuard/budget_64_放弃` |
| `TestUpgradeOffToLowNeverRaisesMaxTokens` | `internal/translate/off2low_test.go:207-255` | (no `go_subtests` entries) |
| `TestUpgradeOffToLowKeyOrder` | `internal/translate/off2low_test.go:256-274` | (no `go_subtests` entries) |
| `TestUpgradeOffToLowEffortOnlyOff` | `internal/translate/off2low_test.go:275-312` | (no `go_subtests` entries) |
| `TestStripperSSEDropAndRenumber` | `internal/translate/off2low_test.go:313-338` | (no `go_subtests` entries) |
| `TestStripperSSEChunkSplit` | `internal/translate/off2low_test.go:339-350` | (no `go_subtests` entries) |
| `TestStripperSSEByteExactNoThinking` | `internal/translate/off2low_test.go:351-367` | (no `go_subtests` entries) |
| `TestStripperSSERedacted` | `internal/translate/off2low_test.go:368-382` | (no `go_subtests` entries) |
| `TestStripperJSON` | `internal/translate/off2low_test.go:383-406` | (no `go_subtests` entries) |
| `TestStripperJSONPassthrough` | `internal/translate/off2low_test.go:407-419` | (no `go_subtests` entries) |

#### `tests/t_streams.rs` (`t_streams`): 24 top-level tests, 6 subtests


Go source files owned by this target: `internal/translate/chat_test.go`, `internal/translate/responses_adaptive_test.go`, `internal/translate/responses_effort_echo_test.go`.

| Go test function | Location (lines) | Go subtests (`go_subtests` / subtest names) |
|---|---|---|
| `TestChatToAnthropicToolLoop` | `internal/translate/chat_test.go:70-129` | (no `go_subtests` entries) |
| `TestChatToolChoiceKeywords` | `internal/translate/chat_test.go:130-151` | (no `go_subtests` entries) |
| `TestChatImageContent` | `internal/translate/chat_test.go:152-179` | (no `go_subtests` entries) |
| `TestChatTranslatingWriterStream` | `internal/translate/chat_test.go:180-272` | (no `go_subtests` entries) |
| `TestChatTranslatingWriterNonStreamClient` | `internal/translate/chat_test.go:273-318` | (no `go_subtests` entries) |
| `TestChatTranslatingWriterBufferedJSON` | `internal/translate/chat_test.go:319-354` | (no `go_subtests` entries) |
| `TestChatTranslatingWriterBufferedError` | `internal/translate/chat_test.go:355-377` | (no `go_subtests` entries) |
| `TestChatTranslatingWriterInterrupted` | `internal/translate/chat_test.go:378-410` | (no `go_subtests` entries) |
| `TestServeChatCompletionsTranslatesBody` | `internal/translate/chat_test.go:411-442` | (no `go_subtests` entries) |
| `TestThinkingModelClassification` | `internal/translate/responses_adaptive_test.go:11-43` | (no `go_subtests` entries) |
| `TestCodexEffortToAnthropic` | `internal/translate/responses_adaptive_test.go:44-68` | (no `go_subtests` entries) |
| `TestAdaptiveThinkingDefaultModel` | `internal/translate/responses_adaptive_test.go:69-87` | (no `go_subtests` entries) |
| `TestAdaptiveThinkingEffortMapping` | `internal/translate/responses_adaptive_test.go:88-113` | (no `go_subtests` entries) |
| `TestAdaptiveThinkingExplicitNone` | `internal/translate/responses_adaptive_test.go:114-164` | (no `go_subtests` entries) |
| `TestThinkingHistoryInvalid` | `internal/translate/responses_adaptive_test.go:165-195` | (no `go_subtests` entries) |
| `TestThinkingHistoryValidWithEnvelope` | `internal/translate/responses_adaptive_test.go:196-218` | (no `go_subtests` entries) |
| `TestForcedToolChoiceThinkingConflict` | `internal/translate/responses_adaptive_test.go:219-255` | (no `go_subtests` entries) |
| `TestTrailingTurnSupportsThinking` | `internal/translate/responses_adaptive_test.go:256-293` | (no `go_subtests` entries) |
| `TestReasoningEchoStreaming` | `internal/translate/responses_effort_echo_test.go:32-62` | (no `go_subtests` entries) |
| `TestReasoningEffortOverride` | `internal/translate/responses_effort_echo_test.go:63-83` | (no `go_subtests` entries) |
| `TestReasoningEffortOverrideCreatesEcho` | `internal/translate/responses_effort_echo_test.go:84-100` | (no `go_subtests` entries) |
| `TestReasoningEchoNonStream` | `internal/translate/responses_effort_echo_test.go:101-121` | (no `go_subtests` entries) |
| `TestReasoningEchoBufferedJSON` | `internal/translate/responses_effort_echo_test.go:122-141` | (no `go_subtests` entries) |
| `TestResponsesReasoningEchoFiltering` | `internal/translate/responses_effort_echo_test.go:142-178` | `TestResponsesReasoningEchoFiltering/absent`, `TestResponsesReasoningEchoFiltering/both_fields`, `TestResponsesReasoningEchoFiltering/effort_only`, `TestResponsesReasoningEchoFiltering/empty_object`, `TestResponsesReasoningEchoFiltering/non-string_effort`, `TestResponsesReasoningEchoFiltering/null` |

#### `tests/t_search.rs` (`t_search`): 30 top-level tests, 0 subtests


Go source files owned by this target: `internal/translate/dsml_test.go`, `internal/translate/responses_grok_compat_test.go`, `internal/translate/search_endpoint_test.go`, `internal/translate/search_envelope_test.go`.

Endpoint IDs assigned to this target: `endpoint::POST /alpha/search`, `endpoint::POST /v1/alpha/search`.

| Go test function | Location (lines) | Go subtests (`go_subtests` / subtest names) |
|---|---|---|
| `TestDSMLRecoversLeakedEnvelope` | `internal/translate/dsml_test.go:56-68` | (no `go_subtests` entries) |
| `TestDSMLScannerChunkBoundaries` | `internal/translate/dsml_test.go:69-101` | (no `go_subtests` entries) |
| `TestDSMLOfficialAndHalfwidthVariants` | `internal/translate/dsml_test.go:102-125` | (no `go_subtests` entries) |
| `TestDSMLParallelCallsAndTrailingText` | `internal/translate/dsml_test.go:126-146` | (no `go_subtests` entries) |
| `TestDSMLTruncatedEnvelopeRecoversCompleteCall` | `internal/translate/dsml_test.go:147-160` | (no `go_subtests` entries) |
| `TestDSMLTruncatedInvokeDropped` | `internal/translate/dsml_test.go:161-173` | (no `go_subtests` entries) |
| `TestDSMLPlainTextUnchanged` | `internal/translate/dsml_test.go:174-192` | (no `go_subtests` entries) |
| `TestDSMLBufferedConversion` | `internal/translate/dsml_test.go:193-228` | (no `go_subtests` entries) |
| `TestDSMLStreamingEvents` | `internal/translate/dsml_test.go:229-304` | (no `go_subtests` entries) |
| `TestGrokResultItemCarriesPairedQuery` | `internal/translate/responses_grok_compat_test.go:47-74` | (no `go_subtests` entries) |
| `TestGrokResultItemQueryFallback` | `internal/translate/responses_grok_compat_test.go:75-94` | (no `go_subtests` entries) |
| `TestGrokStreamResultItemCarriesPairedQuery` | `internal/translate/responses_grok_compat_test.go:95-117` | (no `go_subtests` entries) |
| `TestGrokWebSearchFiltersMapping` | `internal/translate/responses_grok_compat_test.go:118-210` | (no `go_subtests` entries) |
| `TestGrokUrlCitationAnnotations` | `internal/translate/responses_grok_compat_test.go:211-246` | (no `go_subtests` entries) |
| `TestGrokStreamUrlCitationAnnotations` | `internal/translate/responses_grok_compat_test.go:247-289` | (no `go_subtests` entries) |
| `TestGrokCitationDedupeAcrossResultBlocks` | `internal/translate/responses_grok_compat_test.go:290-330` | (no `go_subtests` entries) |
| `TestGrokUnknownHostedToolDropped` | `internal/translate/responses_grok_compat_test.go:331-345` | (no `go_subtests` entries) |
| `TestAlphaSearchExecutesQueriesThroughPipeline` | `internal/translate/search_endpoint_test.go:26-99` | (no `go_subtests` entries) |
| `TestAlphaSearchOpenAndFindLiteralURLs` | `internal/translate/search_endpoint_test.go:100-149` | (no `go_subtests` entries) |
| `TestAlphaSearchUnresolvableRef` | `internal/translate/search_endpoint_test.go:150-167` | (no `go_subtests` entries) |
| `TestAlphaSearchRejectsEmptyCommands` | `internal/translate/search_endpoint_test.go:168-181` | (no `go_subtests` entries) |
| `TestAlphaSearchGuards` | `internal/translate/search_endpoint_test.go:182-203` | (no `go_subtests` entries) |
| `TestAlphaTimeAt` | `internal/translate/search_endpoint_test.go:204-214` | (no `go_subtests` entries) |
| `TestSearchEnvelopeCodec` | `internal/translate/search_envelope_test.go:34-150` | (no `go_subtests` entries) |
| `TestConvertInputSearchEnvelopeRestore` | `internal/translate/search_envelope_test.go:151-254` | (no `go_subtests` entries) |
| `TestConvertInputSearchResultTrailsSiblings` | `internal/translate/search_envelope_test.go:255-427` | (no `go_subtests` entries) |
| `TestAnthToRespStreamSearchEnvelope` | `internal/translate/search_envelope_test.go:428-500` | (no `go_subtests` entries) |
| `TestAnthToRespStreamSearchStreamedQuery` | `internal/translate/search_envelope_test.go:501-553` | (no `go_subtests` entries) |
| `TestStripSearchBlocksInBody` | `internal/translate/search_envelope_test.go:554-647` | (no `go_subtests` entries) |
| `TestConvertInputSearchEnvelopeWaterLevel` | `internal/translate/search_envelope_test.go:648-712` | (no `go_subtests` entries) |

### Parallel-safety rules for Stage B integration tests


All `tests/*.rs` targets in one package run as separate processes, and tests inside one target run in parallel threads by default. Follow these rules strictly:
- Never call `std::env::set_var` / `remove_var`, `std::env::set_current_dir`, or fixed TCP ports (`127.0.0.1:8080` etc.). Bind `127.0.0.1:0` (ephemeral port) or use `TranslateState::reconcile_responses_server("127.0.0.1:0", next)`.
- Never use global mutable config like Go's `config.Store(...)`. `p429-translate` never reads global config: handlers read `state.config.current()` (the `ConfigState` passed into that `TranslateState::new(config_state, platform)`). Three Go test locations touch global `config.Store` and must use per-test state:
  1. `.baseline/go-src/internal/translate/chat_test.go:412-414` (`TestServeChatCompletionsTranslatesBody`, `t_streams`): use `support::TranslateTestRig` or `support::test_translate_state()` (both start with `Config::default()` stored on a fresh `ConfigState`).
  2. `.baseline/go-src/internal/translate/responses_test.go:995` (`TestReconcileResponsesServer`, `t_core`): use `let state = support::test_translate_state();` (fresh `TranslateState`) and call `state.reconcile_responses_server(&addr, next)`.
  3. `.baseline/go-src/internal/translate/search_endpoint_test.go:18-20` `alphaSearchTestConfig(t)` (6 tests in `t_search`): use `support::test_translate_state()` or `TranslateTestRig` per test and call `alpha_search_handler(state, next)`.
- Never use `std::thread::sleep` inside `#[tokio::test]` (it blocks the executor worker). Use `tokio::time::sleep(...).await` or `tokio::time::timeout(...)`. Bounded `std::sync` locks (`parking_lot::Mutex`) held only for short synchronous critical sections are fine.
- Avoid `#[ignore]`, `unimplemented!(`, and `todo!(` in tests. Never weaken assertions to make a test pass; report proven cross-crate or `src/` bugs to parent instead of editing `src/` (Stage B owns only `tests/t_*.rs` files and its map fragment if assigned).
- Cleanup listeners explicitly on scope exit: `TranslateTestRig` calls `state.shutdown_responses_server()` in its `Drop`, and `TranslateState::drop` also calls `shutdown_responses_server()`. When testing a bare `Arc<TranslateState>` created by hand, drop it at end of test or call `shutdown_responses_server()`.
- Windows TCP connect quirk: after closing a listener, `TcpStream::connect` on Windows can take ~2 seconds before returning `ConnectionRefused` even though the port is already closed. A live loopback listener completes `connect` in <1 ms. To assert an old port is closed quickly and deterministically, wrap `connect` in `tokio::time::timeout(Duration::from_millis(150), TcpStream::connect(addr))` and treat `Err(_)` (timeout) or `Ok(Err(_))` (refused) as closed (`false`), and `Ok(Ok(stream))` as open. `support_smoke.rs` uses this exact pattern.

### Concrete recipes for Go test idioms


Recipe 1: Translating Go `translatingWriter` / `chatTranslatingWriter` recorder tests.

In Go `rec := httptest.NewRecorder()` is `tw.dst`, while `tw.Header()` is an upstream mirror map. In Rust `tw.sink()` is the recorder (`BufferSink`: `status`, `headers`, `body`, `wrote_head`) and `tw.header` (`tw.headers_mut()`) is the upstream mirror map that decides SSE vs buffered mode. `set_status` mirrors Go `WriteHeader(status)` (sets `self.status` only); `write_dst_header` inside `finish`/first-emit sets final `sink` headers and calls `ByteSink::write_head`.
Also mind the `strip_thinking` difference: Go `tw.stripThinking = v` sets only the writer mirror (use `set_strip_thinking`), whereas Go `tw.conv.stripThinking = v` sets only inner conv (use `set_conv_strip_thinking`).

```rust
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
tw.headers_mut().insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("text/event-stream"));
tw.set_status(200);
tw.write_chunks(support::test_sse_all_blocks().as_bytes(), 37);
tw.finish();
assert_eq!(tw.sink().status, 200);
assert_eq!(tw.sink().header("Content-Type").as_deref(), Some("text/event-stream")); // ByteSink in scope
let body: String = tw.sink().body_str();
let (names, datas) = support::resp_stream_events(&body);
support::assert_seq_numbers_named(&names, &datas);

// Chat writer: Go sets ONLY tw.conv.stripThinking in chat_test.go and golden generator.
let mut ctw = ChatTranslatingWriter::new(true, true, "grok-4.6"); // (client_stream, include_usage, model)
ctw.set_conv_strip_thinking(false);
ctw.headers_mut().insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("text/event-stream"));
ctw.set_status(200);
ctw.write(support::chat_test_sse().as_bytes());
ctw.finish();
let (chunks, done) = support::parse_chat_chunks(&ctw.rec_body_string());
assert!(done); // data: [DONE] present
```

Recipe 2: `newAnthToRespStream` with a Go closure capturing `events []string`.

`EmitCallback` is `Arc<dyn Fn(String) + Send + Sync>` (`'static`), so closures cannot borrow a local `&mut Vec<String>`. Share an `Arc<parking_lot::Mutex<Vec<String>>>` (or `std::sync::Mutex`) and use `ti::vec_emit_cb` or `ti::make_emit_cb`. Pass `None` for a `nil` Go `reg` (DSML recovery ON) and `Some(reg)` for a non-nil registry.

```rust
use std::sync::Arc;
use parking_lot::Mutex;
use p429_translate::test_internals as ti;

let events = Arc::new(Mutex::new(Vec::<String>::new()));
let cb = ti::vec_emit_cb(events.clone());
// Go: conv := newAnthToRespStream(func(ev string) { events = append(events, ev) }, "k3-256k", nil)
let mut conv = ti::new_anth_to_resp_stream(Some(cb), "k3-256k", None);
conv.triple = Some(p429_translate::SearchTriple::new("https://u/", "k3-256k", "key1"));
conv.strip_thinking = false; // pub field on AnthToRespStream
ti::feed_sse_to_conv(&mut conv, &support::test_sse_streamed_query_search());
assert!(conv.completed); // pub field
let final_obj = conv.build_final_response(); // Map (serde_json::Map<String, Value>)
let output = final_obj.get("output").and_then(|v| v.as_array()).cloned().unwrap_or_default();
let ev_strings = events.lock().clone();
// Single event feeding (Go conv.handleEvent("content_block_start", map)):
let data = serde_json::json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}});
conv.handle_event("content_block_start", data.as_object().unwrap());

// Go `&anthToRespStream{searchUsed: used, searchSources: sources}` literal:
let s = ti::anth_to_resp_stream_with_fields(true, 0);
assert!(s.empty_search());
```

Recipe 3: Down-tap tests (`tw.SetDownTap(&tap)` / `downFlight`) and `ctrl` hooks (`ResponseControl`).

`TranslatingWriter` tees every non-empty client-bound byte via `down_tap.append_content_down` exactly once inside its single byte-emission helper before writing `sink`, covering streaming `emit`, buffered `finish`, guard replacement, and error JSON. `tw` itself never calls `refresh_archived_down`; the bridge (`bridge_next_response`) calls `refresh_archived_down()` on `down_tap_handle()` right after `finish` (and after pump end).
`tw.set_ctrl(ctrl)` and `sync_from_ctrl()` pull `ctrl.down_tap()` into `tw.down_tap` (idempotent via `Arc::ptr_eq` check). For `ResponsesTranslate` `ctrl` also syncs `peek_triple` (`set_search_triple(url, api, model)`), `peek_reasoning_effort` (`set_reasoning_effort` / `clear_reasoning_effort`), and `peek_guard` (`arm_search_guard`). Note `ChatTranslatingWriter::sync_from_ctrl` syncs `down_tap` only (chat lane has no `supports_resp_hooks`).

```rust
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use p429_pipeline::{ResponseControl, WriterKind};
use support::RecordingFlightTap;

let mut tw = p429_translate::TranslatingWriter::new(true, "gpt-5-codex", None);
let tap = Arc::new(RecordingFlightTap::new());
tw.set_down_tap(tap.clone()); // Arc<RecordingFlightTap> coerces to Arc<dyn FlightTap>
tw.headers_mut().insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("text/event-stream"));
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
ctrl.arm_search_guard("no results text", move |_discarded| { hits2.fetch_add(1, Ordering::SeqCst); });
tw.set_ctrl(ctrl);
tw.sync_from_ctrl();
assert!(tw.conv.triple.is_some()); // applied triple hook
```

Recipe 4: Search envelope and watermark tests (`t_search`).

Use `encode_search_envelope_with_ts` for Go's test-local `encodeSearchEnvelopeWithTs` (omits `"ts"` when `ts <= 0`). Use per-test `SearchCutoffMap` instead of Go's global `searchCutoff` map. `ts` fields inside envelopes decode to `SystemTime`: Go zero `time.Time` (when `ts` missing or `<= 0`) is returned by `decode_search_envelope` as the 1601-01-01 sentinel `ti::go_zero_system_time()` (check with `ti::is_go_zero_time(ts)`), while `ti::decode_search_envelope_opt_ts` returns `Option<SystemTime>` with `None` for zero time.

```rust
use std::time::{Duration, UNIX_EPOCH};
use p429_pipeline::SearchReplayCtx;
use p429_translate::test_internals as ti;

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
let mut replay = SearchReplayCtx { conv_id: "c-water".to_string(), proactive_cutoff: 0, restored: Vec::new() };
let msgs = ti::convert_input_to_messages_with_cutoff_map(
    &items, Some(&reg), Some(&tri), Some(&mut replay), Some(&cutoffs),
).unwrap(); // msgs: Vec<Map>, replay.proactive_cutoff == 2, replay.restored.len() == 0
assert_eq!(replay.proactive_cutoff, 2);

// Ordinary convertInputToMessages with non-nil reg and tri:
let msgs2 = p429_translate::convert_input_to_messages(&items, &reg, Some(&tri), Some(&mut replay)).unwrap();
// With Go nil reg:
let msgs3 = p429_translate::convert_input_to_messages_opt(&items, None, None, None).unwrap();
```

Recipe 5: In-process handler / mock `next` tests (no real HTTP server needed).

Translating `TestServeChatCompletionsTranslatesBody` (`.baseline/go-src/internal/translate/chat_test.go:411`) with `TranslateTestRig` avoids global `config.Store` and manual `io.Reader` boilerplate:

```rust
use serde_json::Value;

#[tokio::test]
async fn test_serve_chat_completions_translates_body() {
    let rig = support::TranslateTestRig::new(support::MockNextReply::sse(support::chat_test_sse()));
    let body = r#"{"model":"grok-4.6","stream":true,"stream_options":{"include_usage":true},"messages":[{"role":"user","content":"hi"}]}"#;
    let (st, _headers, out) = support::call_next_string(&rig.chat_handler(), support::proxy_req("POST", "/v1/chat/completions", body)).await;
    assert_eq!(st, 200);
    let caps = rig.captured.lock();
    assert_eq!(caps.len(), 1);
    assert_eq!(caps[0].path(), "/v1/messages");
    let inner: Value = p429_jsonutil::parse_go_value(&caps[0].body).unwrap();
    assert_eq!(inner["stream"], true);
    drop(caps);
    assert!(out.contains("\"chat.completion.chunk\"") && out.contains("data: [DONE]"), "{out}");
}
```

In-process `ProxyRequest` defaults (`support::proxy_req` -> `p429_testkit::proxy_call_bytes` conventions): `ProxyRequest::new` sets `remote_addr` to local loopback `127.0.0.1:12345`, `meta = RequestMeta::default()` (`translated: Native`), and `method`/`uri`/`body` from arguments. Override `req.remote_addr = "192.0.2.9:1234".to_string()` (or `support::proxy_req_with_remote`) to test 403 guards. `req.header("content-type")` returns `&str` (`""` when absent). `req.path()` returns path without query.

Recipe 6: JSON and map helpers (`p429_jsonutil`) and Go `interface{}` / `map` conversions.
- `p429_jsonutil::parse_go_value(bytes: &[u8]) -> Option<Value>`: decodes like Go `json.Unmarshal` into `interface{}` (numbers become `float64` -> serde `Number::from_f64`, so `.as_i64()` on such numbers returns `None`; use `.as_f64()` or `p429_jsonutil::to_int64(&v)` for Go `ToInt64`). Validates full JSON with the Go scanner (max depth 10,000, invalid UTF-8 -> U+FFFD like Go). Returns `Some(Value::Null)` for input `"null"`.
- Map helpers (exact signatures in `crates/jsonutil/src/maps.rs`): `as_obj(v: &Value) -> Option<&Map<String, Value>>`, `as_arr(v: &Value) -> Option<&Vec<Value>>`, `as_str(v: &Value) -> &str`, `obj_str(m: Option<&Map<String, Value>>, k: &str) -> &str` (nil map `None` or missing key -> `""`, matching Go `jsonutil.ObjStr`), `to_int64(v: &Value) -> i64`.
- `serde_json::Value::Object` in this workspace uses `BTreeMap` (keys sorted alphabetically on serialization, like Go `map[string]interface{}` `json.Marshal`). Use `p429_jsonutil::to_go_json_vec(&v)` / `to_go_vec(&v, true)` for Go `json.Marshal` (`escape_html=true` plus trailing `to_go_line` newline for `json.NewEncoder.Encode`), and `p429_jsonutil::to_go_vec(&v, false)` for `canonicalJSON` (`escape_html=false`).
- Go type assertion `out["messages"].([]map[string]interface{})` becomes `out.get("messages").and_then(|v| v.as_array())` with elements read via `.as_object()` (in Rust `messages` is stored as `Value::Array` of `Value::Object`). `t *testing.T` is omitted; `t.Fatalf`/`t.Errorf` map to `assert!`/`assert_eq!`/`panic!` with context strings, `t.Run(name, func(t *testing.T){...})` subtests map to loop iterations calling the body helper (or ordinary `#[test]` functions per subtest if clearer; keep names traceable for parent's map merge, e.g. `fn test_anthropic_search_evidence()` with inner loop asserting each case and optionally comment each subtest name). Note: parent or Stage B instructions may specify `subtest_map` mapping format; all 33 subtest IDs are listed verbatim in the group tables above.
- `canonical_json` and `Option<Map>`: Go `map[string]interface{}` nil vs empty map matters on functions taking `Option<&Map>`: pass `None` for Go `nil` map and `Some(&m)` for non-nil map (even if `m` is empty `{}`).


### Envelope and `SearchTriple` field idioms (`search_envelope_test.go`)


Go `SearchTriple` (`internal/translate/responses.go:1735-1740` in `.baseline/go-src`) has exported `URL`, `Model`, `KeyH` and unexported `mask`. Rust `p429_translate::SearchTriple` is `p429_pipeline::SearchTriple` with `pub url: String`, `pub model: String`, `pub key_h: String`, and private `mask` exposed as `pub fn mask(&self) -> &[u8]`.
- Field mapping: `tri.URL` -> `tri.url`, `tri.Model` -> `tri.model`, `tri.KeyH` -> `tri.key_h`, `tri.mask` -> `tri.mask()` (returns `&[u8]`).
- `NewSearchTriple(url, model, api)` -> `SearchTriple::new(url, model, api)` (or `p429_translate::new_search_triple(url, model, api) -> SearchTriple`). `SearchTriple::new` computes `key_h = hex(sha256(api))[..16]` and `mask = search_env_mask(api)` (32-byte SHA-256 over `"p429-search-mask\0" + api`), so `tri.mask()` is non-empty.
- Go `&SearchTriple{URL: u, Model: m, KeyH: h}` literal (nil `mask`) -> `ti::search_triple_literal(u, m, h)` or `serde_json::from_value::<SearchTriple>(json!({"u": u, "m": m, "k": h}))`. Both leave `mask()` empty, so `encode_search_envelope*` on them returns `""` exactly like Go (`len(t.mask) == 0` branch at `internal/translate/responses.go:1814`).
- Decoding a `SearchTriple` from JSON via `serde_json` also leaves `mask()` empty (`json:"-"` on Go `mask`). If a test needs that triple to encode envelopes afterwards, call `tri.set_mask_from_api(api)` (`pub` method on `pipeline::SearchTriple`) or build it with `SearchTriple::new`.
- `decodeSearchEnvelope(s, mask)` returns `(tri, blocks, ts, ok)` in Go. In Rust `p429_translate::decode_search_envelope(s: &str, mask: &[u8]) -> Option<(SearchTriple, Vec<Map>, SystemTime)>`: unpack with `let Some((t, blocks, ts)) = decode_search_envelope(&enc, tri.mask()) else { panic!("decode failed") };`. Check `ts.IsZero()` with `ti::is_go_zero_time(ts)` (Go zero `time.Time` has Unix `-62135596800` which is below Windows `SystemTime` minimum; `src/` uses a 1601-01-01 sentinel and `is_go_zero_time` tests it safely). `ti::decode_search_envelope_opt_ts` returns `Option<(SearchTriple, Vec<Map>, Option<SystemTime>)>` with `None` for missing/`<=0` `ts`.
- `xorSearchMask(tri.mask, raw)` -> `ti::xor_search_mask(tri.mask(), &raw)` (`pub fn xor_search_mask(mask: &[u8], p: &[u8]) -> Vec<u8>`: mask first, data second, returns `Vec<u8>`). `searchEnvelopePrefix` -> `ti::SEARCH_ENVELOPE_PREFIX` (`&str` `"p429-ant-search-v2:"`). Envelope base64 uses URL-safe no-pad (`base64::engine::general_purpose::URL_SAFE_NO_PAD`); `base64` is a normal `[dependencies]` crate of `p429-translate` (`Cargo.toml:25`), so integration tests can `use base64::Engine;` directly.

```rust
use p429_translate::test_internals as ti;
use p429_translate::{decode_search_envelope, encode_search_envelope_at, encode_search_envelope, SearchTriple};

let tri = SearchTriple::new("https://api.kimi.com/coding/v1", "kimi-k2", "sk-test-key");
let (use_b, res_b) = support::test_search_block_pair();
let enc = encode_search_envelope_at(&tri, &use_b, &res_b, 1_700_000_000);
assert!(enc.starts_with(ti::SEARCH_ENVELOPE_PREFIX));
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
```


### Crates importable from Stage B integration tests and `Default` implementations

From `crates/translate/Cargo.toml` (frozen, read-only), every crate in `[dependencies]` and `[dev-dependencies]` is directly usable with `use <crate_name>::...` inside `crates/translate/tests/*.rs` (Cargo exposes both normal and dev dependencies to integration test targets). Crate names (hyphens become underscores):
- Workspace Rust crates: `p429_pipeline` (`p429-pipeline`), `p429_config` (`p429-config`), `p429_jsonutil` (`p429-jsonutil`), `p429_platform` (`p429-platform`), `p429_testkit` (`p429-testkit`, dev-dependency).
- External crates: `axum`, `tokio` (features enabled at workspace root; `#[tokio::test]` works as proven by `tests/support_smoke.rs`), `tokio_util` (`tokio-util`, `CancellationToken`), `tokio_stream` (`tokio-stream`), `reqwest`, `http`, `http_body_util` (`http-body-util`), `bytes`, `futures` (`futures::StreamExt`, `futures::stream`), `serde`, `serde_json`, `parking_lot` (`parking_lot::Mutex`), `thiserror`, `sha2`, `base64` (`base64::Engine`, `base64::engine::general_purpose::URL_SAFE_NO_PAD`), `hex`, `regex`, `html_escape` (`html-escape`), `url`, `chrono`, `log`, `rand`, plus dev-dependencies `tempfile` and `tower` (`tower::ServiceExt::oneshot`).
- NOT importable from `tests/*.rs` because not in `p429-translate` `Cargo.toml`: `p429_recorder`, `p429_config`'s private modules (use `p429_config::` root re-exports), `p429_pipeline`'s private modules (use `p429_pipeline::` root re-exports). For `FlightTap` tests use `support::RecordingFlightTap` instead of `p429_recorder`.
- Exact `ProxyResponse` construction helpers for custom `mock_next_async` closures (also listed in Section 1 `impl ProxyResponse` method block): `ProxyResponse::from_bytes(status: u16, content_type: &str, body: impl Into<Bytes>) -> ProxyResponse` (`pipeline/src/lib.rs:501`), `ProxyResponse::from_parts(status: u16, headers: HeaderMap, body: Vec<u8>) -> ProxyResponse` (`lib.rs:511`), `ProxyResponse::empty(status: u16) -> ProxyResponse` (`lib.rs:525`). `ProxyResponse` fields `status: StatusCode`, `headers: HeaderMap`, `body: ByteStream` are all `pub`, where `pub type ByteStream = Pin<Box<dyn futures::Stream<Item = Result<Bytes, std::io::Error>> + Send>>` (`pipeline/src/lib.rs:19`) and `pub type BoxStream = ByteStream` (`lib.rs:20`, also exported at `p429_pipeline::ByteStream`; note `ByteStream` is not re-exported at `p429_translate::` root, use `p429_pipeline::ByteStream` if naming the type).
- `Default` trait implementations verified in `src/` for these types (in addition to `new` constructors): `AnthToChatStream::default()`, `AnthToRespStream::default()`, `BlockState::default()`, `ChatBlockState::default()`, `ResponsesServerSlot::default()`, `TranslateState::default()`.

## tests/support API surface

File path: `crates/translate/tests/support/mod.rs`. Include in every Stage B integration test target with `mod support;` at the top of `tests/t_*.rs`. Never create a top-level `tests/support.rs` or `tests/fixtures.rs` (Cargo compiles every top-level `tests/*.rs` as its own test target). The file starts with `#![allow(dead_code, unused_imports)]` so targets using only a subset of helpers compile without dead-code warnings. All items below are `pub`. `support` contains no mutable global state (only fresh per-call allocations), so all tests can run in parallel.

### Re-exports and type alias in `support`


| Item | Exact signature / meaning |
|---|---|
| `b64_decode(s: &str) -> Vec<u8>` | `support::b64_decode` (re-export of `p429_testkit::b64_decode`): standard base64 with padding. `pub fn b64_decode(s: &str) -> Vec<u8>` |
| `b64_encode(b: &[u8]) -> String` | `support::b64_encode` (re-export of `p429_testkit::b64_encode`): standard base64 with padding. `pub fn b64_encode(b: &[u8]) -> String` |
| `parse_sse_events(raw: &str) -> Vec<(String, String)>` | `support::parse_sse_events` (re-export of `p429_testkit::parse_sse_events`): returns `Vec<(event_name, data_payload)>`. |
| `sse_event(event: &str, data: &str) -> String` | `support::sse_event` (re-export of `p429_testkit::sse_event`): returns `format!("event: {event}\ndata: {data}\n\n")`. |
| `testkit_sse_all_blocks` | Alias for `p429_testkit::test_sse_all_blocks()`; prefer `support::test_sse_all_blocks()` below. |
| `t_reg_json(reg: &ToolRegistry) -> Value` | `support::t_reg_json` re-exports `p429_translate::t_reg_json`. Signature: `pub fn t_reg_json(reg: &ToolRegistry) -> serde_json::Value` returning exact golden `tReg` JSON `{specs, ns_index, tools}` (`tools: []` when empty, `specs` maps chat_name -> `{"kind": i32, "name": ..., "namespace": ...}`). |
| `CapturedRequests` | `pub type CapturedRequests = std::sync::Arc<parking_lot::Mutex<Vec<p429_pipeline::ProxyRequest>>>;` (alias for `Arc<Mutex<Vec<ProxyRequest>>>` with `parking_lot::Mutex`). Clone `ProxyRequest` fields freely (`ProxyRequest` implements `Clone`). |

### Free functions in `support` (exact verbatim signatures)


```rust
pub fn arr<'a>(v: &'a Value, key: &str) -> Option<&'a Vec<Value>>
pub fn assert_seq_numbers(datas: &[Map<String, Value>])
pub fn assert_seq_numbers_named(names: &[String], datas: &[Map<String, Value>])
pub fn axum_req(method: &str, uri: &str, headers: &[(&str, &str)], body: &str) -> axum::extract::Request
pub fn bool_field(v: &Value, key: &str) -> bool
pub async fn call_next(next: &NextHandler, req: ProxyRequest, cap: usize) -> Result<(u16, HeaderMap, Vec<u8>), ProxyError>
pub async fn call_next_body(next: &NextHandler, req: ProxyRequest) -> (u16, HeaderMap, Vec<u8>)
pub async fn call_next_string(next: &NextHandler, req: ProxyRequest) -> (u16, HeaderMap, String)
pub fn chat_test_sse() -> String
pub fn golden_dsml_text() -> String
pub fn i64_field(v: &Value, key: &str) -> i64
pub fn inner_bodies_json(captured: &CapturedRequests) -> Vec<Value>
pub fn interrupted_sse() -> String
pub fn json_eq_go(a: &Value, b: &Value) -> bool
pub fn mk_dsml_text_stream(text: &str) -> String
pub fn mock_next(reply: MockNextReply) -> NextHandler
pub fn mock_next_async<F, Fut>(f: F) -> NextHandler where F: Fn(ProxyRequest) -> Fut + Send + Sync + 'static, Fut: std::future::Future<Output = Result<ProxyResponse, ProxyError>> + Send + 'static,
pub fn mock_next_fn<F>(f: F) -> NextHandler where F: Fn(&ProxyRequest) -> MockNextReply + Send + Sync + 'static,
pub fn mock_next_recording(reply: MockNextReply, captured: CapturedRequests) -> NextHandler
pub fn mock_next_scripted(replies: Vec<MockNextReply>) -> (NextHandler, CapturedRequests)
pub fn obj<'a>(v: &'a Value, key: &str) -> Option<&'a Map<String, Value>>
pub fn parse_chat_chunks(body: &str) -> (Vec<Map<String, Value>>, bool)
pub fn parse_obj(b: &[u8]) -> Map<String, Value>
pub fn parse_sse(body: &str) -> Vec<(String, String)>
pub fn parse_test_config(json_bytes: &[u8]) -> Config
pub fn proxy_req(method: &str, path: &str, body: impl Into<Bytes>) -> ProxyRequest
pub fn proxy_req_with_remote(method: &str, path: &str, remote_addr: &str, body: impl Into<Bytes>) -> ProxyRequest
pub fn recording_next(inner: NextHandler, captured: CapturedRequests) -> NextHandler
pub fn resp_stream_events(body: &str) -> (Vec<String>, Vec<Map<String, Value>>)
pub async fn router_call(router: axum::Router<()>, req: axum::extract::Request) -> (u16, HeaderMap, Vec<u8>)
pub async fn spawn_local_http(status: u16, content_type: &str, body: impl Into<String>) -> LocalHttpServer
pub fn str_field<'a>(v: &'a Value, key: &str) -> &'a str
pub fn stream_trace_buf_cases() -> Vec<(String, u16, String)>
pub fn stream_trace_names() -> [&'static str
pub fn stream_traces_fixtures() -> BTreeMap<String, String>
pub fn stream_traces_registry() -> ToolRegistry
pub fn stream_traces_tools() -> Vec<Value>
pub fn stripper_basic_sse() -> String
pub fn stripper_no_thinking_sse() -> String
pub fn stripper_shifted_idx_sse() -> String
pub fn test_config_state() -> Arc<ConfigState>
pub fn test_search_block_pair() -> (Map<String, Value>, Map<String, Value>)
pub fn test_sse_all_blocks() -> String
pub fn test_sse_empty_search_triplet() -> String
pub fn test_sse_streamed_query_search() -> String
pub fn test_translate_state() -> Arc<TranslateState>
pub fn top_level_keys(b: &[u8]) -> Vec<String>
pub fn try_parse_obj(b: &[u8]) -> Option<Map<String, Value>>
```

Notes on specific helpers:
- `json_eq_go(a: &Value, b: &Value) -> bool`: numbers equal via exact `i64` or `f64` equality (`1` equals `1.0`); objects by key set + recursive values; arrays in order; strings/bools/null exact. Same semantics used in `tests/golden_translate.rs`.
- `call_next` returns `Result<(u16, HeaderMap, Vec<u8>), ProxyError>` (64-bit cap parameter `cap: usize`). `call_next_body` and `call_next_string` panic on transport `ProxyError` (`64 << 20` cap) and return `(status_u16, HeaderMap, Vec<u8>)` / `(status_u16, HeaderMap, String)`.
- `router_call(router: axum::Router<()>, req: axum::extract::Request) -> (u16, HeaderMap, Vec<u8>)` uses `tower::ServiceExt::oneshot` (via `testkit::oneshot_body`). `axum_req` builds an `axum::extract::Request` without extensions (`responses_router` then defaults peer to local loopback `127.0.0.1:12345`). To simulate a remote client on a router, use `p429_testkit::remote_req(method, path, "192.0.2.9:1234", body)` which inserts `ConnectInfo`.
- `mock_next_scripted(replies)` pops replies by index, repeating the last reply once exhausted (empty list yields `MockNextReply::json("{}")`). Returns `(NextHandler, CapturedRequests)`.
- `mock_next_async` takes `Fn(ProxyRequest) -> Fut` where `Fut: Future<Output = Result<ProxyResponse, ProxyError>> + Send + 'static`; use it for custom async behavior, inspecting requests inside the closure, or arbitrary `ProxyResponse` constructions.
- `MockNextReply::Chunks` with `delay > Duration::ZERO` awaits `tokio::time::sleep(delay)` before yielding each chunk (parallel-safe async delay, never `std::thread::sleep`). `sse_chunks_fail_after` yields all given chunks and then yields one `Err(std::io::ErrorKind::UnexpectedEof, "mock upstream body interrupted")` on the body stream.

### Structs, enums, and methods in `support`


`MockNextReply` exact definition (construct via associated functions or enum variants):

```rust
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
```

`support::MockNextReply` methods:

```rust
impl MockNextReply {
    pub fn json(body: impl Into<String>) -> Self
    pub fn json_status(status: u16, body: impl Into<String>) -> Self
    pub fn sse(body: impl Into<String>) -> Self
    pub fn sse_status(status: u16, body: impl Into<String>) -> Self
    pub fn bytes(status: u16, content_type: &str, body: Vec<u8>) -> Self
    pub fn with_headers(status: u16, headers: Vec<(String, String)>, body: impl Into<Vec<u8>>) -> Self
    pub fn sse_chunks(chunks: Vec<String>, delay: Duration) -> Self
    pub fn sse_chunks_with_headers(status: u16, headers: Vec<(String, String)>, chunks: Vec<String>, delay: Duration) -> Self
    pub fn sse_chunks_fail_after(chunks: Vec<String>, delay: Duration) -> Self
    pub fn error(msg: impl Into<String>) -> Self
    pub fn to_response(&self) -> Result<ProxyResponse, ProxyError>
}
```

`support::RecordingFlightTap` methods and fields:

```rust

#[derive(Default, Debug)]
pub struct RecordingFlightTap {
    pub down: Mutex<Vec<u8>>,
    pub refreshes: std::sync::atomic::AtomicUsize,
}
```

```rust
impl RecordingFlightTap {
    pub fn new() -> Self
    pub fn down_bytes(&self) -> Vec<u8>
    pub fn down_string(&self) -> String
    pub fn refresh_count(&self) -> usize
    pub fn clear(&self)
}
```

`support::TranslateTestRig` methods and fields:

```rust
pub struct TranslateTestRig {
    pub state: Arc<TranslateState>,
    pub config_state: Arc<ConfigState>,
    pub platform: Arc<PlatformState>,
    pub temp_dir: p429_testkit::TempConfigDir,
    pub next: NextHandler,
    pub captured: CapturedRequests,
}
```

```rust
impl TranslateTestRig {
    pub fn new(reply: MockNextReply) -> Self
    pub fn with_config(config: Config, reply: MockNextReply) -> Self
    pub fn with_config_json(json_str: &str, reply: MockNextReply) -> Self
    pub fn with_next(config: Config, next: NextHandler) -> Self
    pub fn with_config_and_next(config: Config, next: NextHandler) -> Self
    pub fn set_config(&self, config: Config)
    pub fn set_config_json(&self, json_str: &str) -> Config
    pub fn responses_handler(&self) -> NextHandler
    pub fn handler(&self) -> NextHandler
    pub fn chat_handler(&self) -> NextHandler
    pub fn alpha_handler(&self) -> NextHandler
    pub fn router(&self) -> axum::Router<()>
    pub fn clear_captured(&self)
}
```

`support::LocalHttpServer` methods and fields:

```rust
pub struct LocalHttpServer {
    pub base_url: String,
    pub addr: std::net::SocketAddr,
    pub hits: Arc<Mutex<Vec<String>>>,
}
// Non-pub fields (construct via new/Default, do not use struct literal): stop, task
```

```rust
impl LocalHttpServer {
    pub fn url(&self, path_and_query: &str) -> String
    pub fn hit_count(&self) -> usize
}
```

`WriterTestAccess` trait signatures (implemented for both `p429_translate::TranslatingWriter` and `p429_translate::ChatTranslatingWriter`; import with `use support::WriterTestAccess;`):

All trait methods below are callable as normal methods on `TranslatingWriter` and `ChatTranslatingWriter` after `use support::WriterTestAccess;` (Rust syntax omits `pub` on trait method declarations):

```rust
pub trait WriterTestAccess {
    fn sink_ref(&self) -> &p429_pipeline::BufferSink;
    fn header_map_ref(&self) -> &http::HeaderMap;
    fn header_map_mut(&mut self) -> &mut http::HeaderMap;
    fn writer_status(&self) -> u16;
    fn set_writer_status(&mut self, status: u16);
    fn write_chunk(&mut self, b: &[u8]);
    fn finish_writer(&mut self);
    fn rec_body(&self) -> &[u8];
    fn rec_body_string(&self) -> String;
    fn rec_header(&self, k: &str) -> String;
    fn up_header(&self, k: &str) -> String;
    fn set_upstream_header(&mut self, k: &str, v: &str);
    fn write_chunks(&mut self, body: &[u8], chunk_size: i64);
}
```

Trait impls and `Drop` behavior:
- `RecordingFlightTap` implements `p429_pipeline::FlightTap` (`append_content_down(&self, data: &[u8])` appends into `down` under lock; `refresh_archived_down(&self)` increments `refreshes` `AtomicUsize`). Also `#[derive(Default, Debug)]` and `RecordingFlightTap::new()`.
- `TranslateTestRig` implements `Drop`: calls `self.state.shutdown_responses_server()`. Fields are `pub` so you can pass `rig.state.clone()`, `rig.next.clone()`, `rig.config_state` directly into `responses_handler` / `responses_router` / `reconcile_responses_server`.
- `LocalHttpServer` implements `Drop`: sends stop signal and aborts server task so the ephemeral port is freed. `base_url` is `http://127.0.0.1:<port>` with no trailing slash (matches Go `httptest.NewServer` `URL`).

`TempConfigDir` (field type of `TranslateTestRig.temp_dir`, from `p429_testkit`, `crates/testkit/src/lib.rs:309`; `tempfile` crate is also a dev-dependency of `p429-translate`):

```rust
pub struct TempConfigDir {
    pub dir: tempfile::TempDir,
    pub config_path: PathBuf,
    pub active_config: PathBuf,
    pub program_settings: PathBuf,
    pub heat_file: PathBuf,
}

impl TempConfigDir {
    pub fn new(initial_json: &str) -> Self
    pub fn path(&self) -> &Path
    pub fn write_config(&self, json: &str)
    pub fn write_named(&self, name: &str, json: &str) -> PathBuf
}
```
`tempfile::TempDir` deletes the whole temp directory automatically on `Drop` (when the owning `TranslateTestRig` drops at test end). `temp_dir.path()` returns `&Path` to that directory; `temp_dir.config_path` is `dir.path().join("config.json")`. `TranslateTestRig` sets `config_state.set_current_path(temp_dir.config_path.clone())` on its own per-instance `ConfigState` (in-memory `PathBuf` write only; never changes process cwd). `test_config_state()` sets `"config.json"` as current path string without touching disk.


### Building custom `Config` values for tests (exact `p429_config` types and JSON keys)


`TranslateTestRig` stores configs into its own `ConfigState` (never global config). Two clean ways to build a `Config`:
1. Recommended for route/presence tests: JSON via `p429_config::parse_config` (`pub fn parse_config(data: &[u8]) -> Result<(Config, Vec<String>), ConfigError>` in `crates/config/src/load.rs:47`; `parse_test_config(json_bytes: &[u8]) -> Config` in `support` unwraps the `Ok` pair and returns `.0`). `parse_config` tracks `ConfigPresence` written keys from JSON, which matters for `presence.written(key, nonzero)` when an explicit `false` or `""` must win over `lazyApply`.
2. Struct literal with `..Config::default()` and `config_state.store(cfg)` or `rig.set_config(cfg)`. Note `ConfigPresence::default()` is `Untracked`, where `presence.written(key, nonzero)` returns `nonzero` (so for `RouteRule` `convert_off2low` set non-empty string or use `parse_config` for explicit empty-string overrides).
Field types come from compiled `crates/config/src/types.rs` (`Config` fields `search_fallback: Option<SearchRoute>`, `fast_route: Option<FastRoute>`, `classifier_route: Option<ClassifierRoute>`, `lazy_apply: Option<LazyApplyConfig>`, `allow_no_think_block4_anthropic: Option<bool>`, `keep_mid_conversation_developer: bool`, `routes: Vec<RouteRule>`, `upstream: String`, `responses_listen: String`).
Important: Rust struct field `convert_off2low` maps to JSON key `"convertOff2Low"`; `no_search` -> `"no_search"`; `no_lazy_apply` -> `"noLazyApply"`; `url_response_api` -> `"url_response_api"`; `url`/`api`/`model`/`thinking`/`pattern`/`effort` keep those lowercase names. Top-level JSON keys: `"routes"`, `"upstream"`, `"fast_route"` (snake_case!), `"search_fallback"` (snake_case!), `"classifier_route"`, `"lazyApply"` (camelCase), `"allowNoThinkBlock4Anthropic"` (camelCase!), `"keepMidConversationDeveloper"` (camelCase!), `"responses_listen"` (snake_case). `SearchRoute` JSON keys include `url`, `api`, `model`, `convertOff2Low`, `thinking`, `claudeSearchThinking`, `claudeSearchSummary`, `summary_mode`, `summary_thinking`, `summary_level`. `FastRoute` JSON keys: `url`, `api`, `model`, `convertOff2Low`, `noLazyApply`.

```rust
// JSON config with search_fallback and convertOff2Low (note exact JSON keys above):
let json_cfg = r#"{
  "upstream": "https://default.example/v1",
  "allowNoThinkBlock4Anthropic": true,
  "routes": [{"pattern": "claude-*", "url": "https://route.example", "model": "kimi-k2", "thinking": "adaptive", "convertOff2Low": "translate"}],
  "search_fallback": {"url": "https://search.example", "model": "glm-4.7", "thinking": "budget"}
}"#;
let cfg = support::parse_test_config(json_cfg.as_bytes());
let rig = support::TranslateTestRig::with_config_json(json_cfg, support::MockNextReply::sse(support::test_sse_all_blocks()));
assert!(rig.config_state.current().is_some());
assert!(cfg.search_fallback.is_some());
// Or mutate Rust fields directly and store on fresh ConfigState:
let mut c = cfg.clone();
c.allow_no_think_block4_anthropic = Some(false); // Option<bool>
rig.set_config(c);
```

### End-to-end usage examples with `support`


Mock `NextHandler` returning static SSE, chunked SSE with delays, non-200 headers, or transport error:

```rust
use std::time::Duration;
use support::{MockNextReply, mock_next, mock_next_fn, call_next_body, proxy_req};

#[tokio::test]
async fn demo_mocks() {
    let next = mock_next(MockNextReply::sse(support::test_sse_all_blocks()));
    let (st, _h, _b) = call_next_body(&next, proxy_req("POST", "/v1/messages", "{}")).await;
    assert_eq!(st, 200);

    let chunked = mock_next(MockNextReply::sse_chunks(vec!["event: a\ndata: 1\n\n".into(), "event: b\ndata: 2\n\n".into()], Duration::from_millis(5)));
    let (_, _, body) = call_next_body(&chunked, proxy_req("POST", "/v1/messages", "{}")).await;
    assert_eq!(String::from_utf8_lossy(&body), "event: a\ndata: 1\n\nevent: b\ndata: 2\n\n");

    let err_next = mock_next(MockNextReply::error("upstream connect failed"));
    let r = err_next(proxy_req("POST", "/x", "")).await;
    assert!(r.is_err()); // NextHandler itself returns Err(ProxyError::Message)
}
```

Literal-URL fetch server (`t_search` `TestAlphaSearchOpenAndFindLiteralURLs` pattern):

```rust

#[tokio::test]
async fn demo_local_page_server() {
    let page = support::spawn_local_http(200, "text/html; charset=utf-8", "<html><title>T</title><body>hello</body></html>").await;
    assert!(page.base_url.starts_with("http://127.0.0.1:"));
    assert_eq!(page.url("/a?x=1"), format!("{}/a?x=1", page.base_url));
    // Pass `page.base_url` inside ref_id JSON strings; page auto-stops on Drop.
}
```

Stream trace fixtures (shared with `tests/golden_translate.rs`, identical bytes to golden generator):
- `support::stream_traces_fixtures() -> BTreeMap<String, String>` with keys from `support::stream_trace_names() -> [&'static str; 7]`: `"all_blocks"`, `"chat_test"`, `"interrupted"`, `"dsml_text"`, `"dsml_prose_mix"`, `"empty_search_tri"`, `"streamed_search"`.
- `support::stream_traces_registry() -> ToolRegistry` (exact 3-tool registry from `tools/golden/src/translate_streams_golden_test.go:41-46`: `get_weather` function, `ns` namespace with `doit`, `apply_patch` custom) and `support::stream_traces_tools() -> Vec<Value>`.
- `support::stream_trace_buf_cases() -> Vec<(String, u16, String)>`: the 4 `(ct, upstream_status, body)` tuples from `tools/golden/src/translate_streams_golden_test.go:154-163` of `translate_streams_golden_test.go`.
- Also `support::stripper_basic_sse()`, `support::stripper_no_thinking_sse()`, `support::stripper_shifted_idx_sse()` (reproduce the `sseStream`, `sseNoThinking`, `sseToolIdx2` fixtures from `tools/golden/src/translate_golden_test.go:230` and `tools/golden/src/translate_golden_test.go:242` and `tools/golden/src/translate_golden_test.go:241`), and `support::golden_dsml_text()` / `support::mk_dsml_text_stream(text)`.

### Direct `p429_testkit` functions useful in Stage B tests (exact compiled signatures)


All signatures below are parsed verbatim from `crates/testkit/src/lib.rs`. `p429_testkit` is a `[dev-dependencies]` entry of `p429-translate` so `use p429_testkit;` works in every `tests/*.rs` target.

```rust
pub fn local_req(method: &str, path_and_query: &str, body: impl Into<Bytes>) -> axum::extract::Request
pub fn local_proxy_req(method: &str, path_and_query: &str, body: impl Into<Bytes>) -> ProxyRequest
pub fn remote_req(method: &str, path_and_query: &str, remote: &str, body: impl Into<Bytes>) -> axum::extract::Request
pub async fn oneshot_body(router: axum::Router<()>, req: axum::extract::Request) -> (u16, HeaderMap, Vec<u8>)
pub fn read_golden_jsonl(suite: &str) -> Vec<Value>
pub fn golden_file_path(suite: &str) -> PathBuf
pub fn b64_decode(s: &str) -> Vec<u8>
pub fn b64_encode(b: &[u8]) -> String
pub fn parse_sse_events(raw: &str) -> Vec<(String, String)>
pub fn sse_event(event: &str, data: &str) -> String
pub fn test_sse_all_blocks() -> String
pub fn chat_test_sse() -> String
pub fn test_sse_empty_search_triplet() -> String
pub fn test_sse_streamed_query_search() -> String
```

Behavior notes verified from `crates/testkit/src/lib.rs`:
- `local_req` (`testkit/src/lib.rs:349`) calls `remote_req(..., "127.0.0.1:12345", ...)`: returns an `axum::extract::Request` with `ConnectInfo(SocketAddr("127.0.0.1:12345"))` in extensions, so `support::router_call(router, p429_testkit::local_req("POST", "/alpha/search", body)).await` is treated as local loopback by `responses_router`.
- `remote_req` (`testkit/src/lib.rs:353`) inserts `ConnectInfo(addr)` parsed from `remote` (fallback `"127.0.0.1:12345"` if `remote` does not parse as `SocketAddr`, so always pass `host:port` like `"192.0.2.9:1234"`). Passing a remote `remote` string produces 403 on handlers via `responses_router` (verified in `support_smoke.rs::responses_router_paths_and_404_and_remote`).
- `local_proxy_req` (`testkit/src/lib.rs:370`) returns `ProxyRequest` via `ProxyRequest::new` (default `remote_addr` `127.0.0.1:12345`, `meta = RequestMeta::default()`); `support::proxy_req(method, path, body)` is equivalent and returns `ProxyRequest` with local loopback `remote_addr`. Use `support::proxy_req_with_remote` to set custom `remote_addr` directly on a `ProxyRequest` for `serve_*`/`responses_handler` calls (which do not read axum extensions).
- `read_golden_jsonl(suite: &str) -> Vec<Value>`: pass the full file stem INCLUDING `translate__` prefix (`"translate__tool_registry"`, `"translate__responses_to_anthropic"`, etc.), matching `tests/golden_translate.rs`. Files live at `golden/<stem>.jsonl` via `p429_testkit::golden_file_path`.

## Golden suite summary

Target file: `crates/translate/tests/golden_translate.rs` (one Cargo integration test target `golden_translate` with exactly the 10 required test function names). All 10 tests pass for real against production `src/`. Total golden records verified = **9,520** (`92 + 4248 + 132 + 3648 + 303 + 149 + 160 + 134 + 218 + 436 = 9520`).

| Test name | Golden stem | Row breakdown asserted in test | Total rows |
|---|---|---|---|
| `golden_translate_tool_registry` | `translate__tool_registry` | 92 docs (`collected_tools` `null` when empty, `reg` via `t_reg_json`, `has_web_search` bool) | 92 |
| `golden_translate_responses_to_anthropic` | `translate__responses_to_anthropic` | 4,248 JSONL rows (one JSONL row per corpus doc × combo case; 531 docs × 8 combos from `tools/golden/src/translate_golden_test.go:136-145`) | 4,248 |
| `golden_translate_anthropic_to_responses_object` | `translate__anthropic_to_responses_object` | 132 messages (2 models × 2 strip_thinking on 33 docs) | 132 |
| `golden_translate_off_to_low` | `translate__off_to_low` | 3,648 records (`out_b64`, `upgraded`, `abandoned`) | 3,648 |
| `golden_translate_thinking_stripper` | `translate__thinking_stripper` | **30 Shape A** (`body_b64` present; per-chunk `emitted_b64`, `flush_b64`, `all_out_b64`) + **273 Shape B** (`corpus_sample` + `"\n\n"` fed in 5-byte chunks, `all_out_b64`) = 303 | 303 |
| `golden_translate_dsml` | `translate__dsml` | 149 texts (`split` + `stream` at rune steps 1, 4, 32 via `dsml_event_json`) | 149 |
| `golden_translate_search_envelope` | `translate__search_envelope` | **6 Shape A** (`triple_idx` present: 2 triples × 3 block pairs; `env`, decode fields, `wrong_mask_ok`, `strip_want` with injected envelope) + **154 Shape B** (`strip_only_body_b64` present, `strip_want` only) = 160 | 160 |
| `golden_translate_model_thinking` | `translate__model_thinking` | **112 `model`** + **11 `effort`** + **11 `low_budget`** = 134 | 134 |
| `golden_translate_misc_pure` | `translate__misc_pure` | **13 offset rows** + **205 string rows** (all 12 `want` keys compared) = 218 | 218 |
| `golden_translate_stream_traces` | `translate__stream_traces` | **420 stream rows** (168 `responses` + 252 `chat`) + **16 `buf_case` rows** = 436 | 436 |

Assertion strength and shared helpers:
- Every row asserts `row.get("__panic__").is_none()` and `want.get("__panic__").is_none()`.
- Maps/objects use `json_eq_go` (numbers equal via exact `i64` first then `f64` so `1` == `1.0` and large `i64` values also match exactly; keys by set; arrays in order). Strings, base64 (`b64_encode` of produced bytes equals `*_b64` string, or exact decoded byte equality), and booleans compare exact.
- Inputs decode via `p429_jsonutil::parse_go_value` into `Map` where Go unmarshaled into `map[string]interface{}` (float64 number semantics). `dsml` chunking slices `text.chars()` rune vectors (never byte slices on `&str`).
- `stream_traces` compares `tw.sink().status` to `want["status"]`, exact header count and exact multi-value lists for every header key in `want["headers"]` (also verifies `ByteSink::header`), and exact `b64_encode(&tw.sink().body)`. It also checks `row["body_in_b64"]` and `ct`/`upstream_status` match the ported `stream_trace_buf_cases()` fixture table. `want["headers"]` in the JSONL is always one of the exact two shapes `{Cache-Control, Connection, Content-Type: text/event-stream}` (256 rows) or `{Content-Type: application/json}` (180 rows).
- The 7 stream fixtures, `mkTextStream` builder (9-rune chunks with HTML-escaped Go `json.Marshal` JSON via `to_go_json_vec`), 3-tool `ToolRegistry`, and 4 `buf_case` tuples are shared from `tests/support/mod.rs` so Stage B `t_streams` and golden tests use the exact same fixture strings.
- `tests/support_smoke.rs` runs **22** tests (all passing): the original 13 smoke tests (harness builders, parsers, `t_reg_json`, `RecordingFlightTap`, monotonic watermarks, local/HEAD/non-POST/invalid-JSON handler guards, `responses_router` 6 routes vs 404 and remote 403, `reconcile_responses_server` lifecycle/rebind/port-free/Drop with real `reqwest` HTTP, `TranslateTestRig` config updates and recorded inner bodies) including four non-golden Go test scenarios verified directly against `src/` (`dualside_test.go` tap byte equality, `TestConvertInputSearchEnvelopeWaterLevel`, `TestAlphaSearchExecutesQueriesThroughPipeline`, `TestAlphaSearchOpenAndFindLiteralURLs` with `<script>`/`<style>` stripping and `results` dedupe), plus **9 verbatim runnable-example tests** extracted directly from the runnable code blocks in this `API_SURFACE.md` (Recipes 1-5, the envelope codec example, the custom JSON config example, `demo_mocks`, and `demo_local_page_server`) and compiled and executed under Cargo so every runnable example in this document is verified against frozen `src/` and `support`.


### Schema corrections and clarifications vs `06-translate.md` and kickoff prose (verified against generators and `.jsonl` data)


All of the following were confirmed against `tools/golden/src/translate_golden_test.go`, `translate_streams_golden_test.go`, and actual `.jsonl` records. Golden tests follow generator + `.jsonl` truth (`docs/**` left unedited for parent to update):

1. **`search_envelope` Shape A / Shape B counts are 6 + 154, not 12 + 148.** Generator `tools/golden/src/translate_golden_test.go:354-411` iterates `triples` (2 items, lines `355-356` of `tools/golden/src/translate_golden_test.go`) × `pairs` (3 items, lines `364-366` of `tools/golden/src/translate_golden_test.go`) = **6** Shape A rows (`triple_idx` 0..=1). Shape B rows come from corpus docs containing `"messages"` (corpus loop line 413, filter at `tools/golden/src/translate_golden_test.go:414`): actual count is **154**, so 6 + 154 = 160. Verified by inspecting `translate__search_envelope.jsonl` and asserted explicitly as `assert_eq!(shape_a, 6)`, `assert_eq!(shape_b, 154)` in `golden_translate_search_envelope`. Also on Shape A `dec_ok=false` rows: `dec_t` and `dec_blocks` are `null` and `dec_ts` is `-62135596800` (Go zero `time.Time{}.Unix()`). `wrong_mask_ok` is `false` on all 6 Shape A rows.
2. **`ToolKind` discriminants.** Contract line 46 showed a placeholder guess `Function=0, Custom=1, Namespace=2`. Go `.baseline/go-src/internal/translate/responses_tools.go:115-118` iota order is `tkFunction=0, tkNamespace=1, tkCustom=2, tkToolSearch=3`, confirmed by golden `tool_registry` (`specs.*.kind` integer values `{0, 1, 2}` where kind 1 has non-empty `namespace` and kind 2 is `custom`). Rust enum is `#[repr(i32)]` with `Function = 0, Namespace = 1, Custom = 2, ToolSearch = 3` (plus `WebSearch = 4` reserved, never stored in `specs`).
3. **`alphaFindSnippets` is literal case-insensitive substring search, not regex.** Go `.baseline/go-src/internal/translate/search_endpoint.go:392-419` lowercases both strings and uses `strings.Index`; it returns a `String` (up to 10 `…trimmed…` snippets joined by `"\n---\n"`, or `No match for %q.`). `misc_pure` `alpha_snip` uses literal `"rust"` and `alpha_snip_ci` uses literal `"(?i)rust"` (`want["alpha_snip"] != want["alpha_snip_ci"]` on all 205 string rows). Both `alpha_snip` and `alpha_snip_ci` are JSON strings in `want`.
4. **`misc_pure` nil-map behavior.** Go unmarshals `s` into `var m map[string]interface{}`. On 200 of 205 string rows `m` is nil (invalid JSON or `"null"` etc.): `want["sanitize_tool_input"]` is `null` (from `sanitizeToolUseInput("fn", nil)`), `canonical_json` is `"null"`, `custom_tool_input` returns `""` when `s` is only whitespace/newlines (or `s` verbatim on invalid JSON like `"not json"`), `sanitize_tool_input_json` and `canonicalize_args` return `s` unchanged on invalid JSON, and `hold_search_echo` is a bool (`true` on whitespace-only strings). Offset rows with `ok == false` have `sec == 0` (Rust `alpha_utc_offset_seconds` returns `None`; contract signature `Option<i64>` matches).
5. **`responses_to_anthropic` error rows.** All 3,776 error rows in `translate__responses_to_anthropic.jsonl` have `err == "cannot convert request: empty messages"`, `out == null`, `reg == null`, `n2l == 0`. Overall `n2l` distribution is `{0: 4220, 2: 16, 1: 12}`. `responses_to_anthropic_triple` returns `Result<(Map, ToolRegistry, N2LMode), TranslateError>` where `N2LMode::to_i32()` yields Go integer `n2l` (`0`, `1`, `2`).
6. **`tool_registry` `collected_tools` nil slice.** Go `responsesTools` starts `var out []interface{}` (`.baseline/go-src/internal/translate/responses.go:202`), so empty result marshals to `null` (41 rows), never `[]`. `t_reg_json` always emits `"tools": []` when `reg.tools` is empty (`tReg` normalizes nil tools to `[]interface{}{}` at `tools/golden/src/translate_golden_test.go:65-68`).
7. **`anthropic_to_responses_object` registry nil vs non-nil empty distinction.** Golden generator passes `buildToolRegistry(nil)` (non-nil registry with empty `specs`), which turns DSML recovery OFF (`dsmlRecoveryEnabled` checks `reg == nil || len(reg.specs) > 0`). `anthropic_to_responses_object(&msg, model, &reg, None, strip)` takes `&ToolRegistry` (`&ToolRegistry::default()` / `&build_tool_registry(&[])` matches golden). For Go tests passing `nil` reg use `p429_translate::anthropic_to_responses_object_opt(msg, model, None, triple, strip)` (`Option<&ToolRegistry>`) and `Option<ToolRegistry>` (`None`) on `AnthToRespStream::new` / `TranslatingWriter::new`.
8. **`stream_traces` exact row counts and headers.** 7 streams × 2 models × 3 chunk sizes (`-1`, `1`, `37`): Responses writer runs all `strip_thinking` × `client_stream` combinations = 24 per stream = 168; Chat writer runs `if !stripThink || clientStream` (3 of 4 combinations) × `include_usage` 2 = 12 per (model, chunk_size) -> 36 per stream = 252; total stream rows = **420**. `buf_case` is 4 cases × 2 `client_stream` × 2 modes = **16**; total 436. `want["headers"]` contains only `{Cache-Control:[no-cache], Connection:[keep-alive], Content-Type:[text/event-stream]}` (256 rows) or `{Content-Type:[application/json]}` (180 rows) because Go `writeDstHeader` writes only those headers onto `dst` (`.baseline/go-src/internal/translate/responses_stream.go:830-837`) and never copies `tw.header` onto `dst`. `tw` writer in Rust mirrors this via `headers_mut()` (`tw.header` mirror) vs `sink()` (`dst` headers/body/status).
9. **`thinking_stripper` Shape B input construction.** Shape B feeds `sample + "\n\n"` (`tools/golden/src/translate_golden_test.go:288`) in 5-byte chunks with `ct = "text/event-stream"` and only records `all_out_b64` in `want` (no `emitted_b64`/`flush_b64` keys on Shape B `want`).
10. **`decodeSearchEnvelope` unmarshal fidelity (`src/` fixes during development, verified).** Go unmarshals `t` into `*SearchTriple` struct (missing/null `u`/`m`/`k` default to `""`, `mask` stays empty/nil after decode) and `ts` into `int64` (integer literals only; fractional or exponent literals rejected by Go `ParseInt`). Our `decode_search_envelope_inner` enforces integer-literal `ts` via `serde_json::from_slice` `as_i64()` and defaults missing/null `u`/`m`/`k` to `""` while keeping decoded `SearchTriple.mask` empty (`serde_json` deserialize in `pipeline` sets `mask: Vec::new()`), matching Go. Also envelope `t` struct serialization keeps declaration order `u`, `m`, `k` inside outer sorted map keys `b`, `t`, `ts` with HTML escaping (`search_envelope_payload_bytes`), verified byte-exact on golden `env` strings.

## Main-port alpha routing (for Wave 4 proxy)

All Go `file:line` citations below are workspace-relative paths starting with `.baseline/go-src/` (for example `.baseline/go-src/internal/proxy/main.go:300` means `D:\SVN_Cursor\Proxy429-Rust\.baseline\go-src\internal\proxy\main.go` line 300). Never read or walk `D:\SynologyDrive\...` directly (cloud reparse points stall). Every line number in this section was computed programmatically from those exact local files and asserted by matching line content. Rust citations use workspace-relative paths like `crates/translate/src/server.rs:...`.

### 1. Main listener and mux (`runServer`)

- `runServer` is defined at `.baseline/go-src/internal/proxy/main.go:297`. It registers logview handlers with `logview.RegisterHandlers()` (`.baseline/go-src/internal/proxy/main.go:299`) and then registers `http.HandleFunc("/", handler)` on the process-global `http.DefaultServeMux` at `.baseline/go-src/internal/proxy/main.go:300`.
- Main port binds `net.Listen("tcp", c.Listen)` at `.baseline/go-src/internal/proxy/main.go:305`. If config load failed (degraded mode) it retries `127.0.0.1:8080` then `127.0.0.1:0` inside the loop at `.baseline/go-src/internal/proxy/main.go:308-313`.
- Main port serves with `http.Serve(ln, nil)` at `.baseline/go-src/internal/proxy/main.go:326` (`nil` handler = `http.DefaultServeMux`). The only `http.HandleFunc` call anywhere in non-test `internal/proxy` is `.baseline/go-src/internal/proxy/main.go:300` (`"/"` -> `handler`), plus whatever paths `logview.RegisterHandlers()` registers (all `/__*` console paths).

### 2. Main `handler` path dispatch: `/alpha/search` is NOT handled on the main port

- Main `handler` is `func handler(w http.ResponseWriter, r *http.Request)` at `.baseline/go-src/internal/proxy/handler.go:21`. Its complete `r.URL.Path` / `HandleFunc` / dispatch behavior is:
  1. Loopback-only guard `.baseline/go-src/internal/proxy/handler.go:26-28`: returns HTTP 403 `http.Error(w, "forbidden (local only)", http.StatusForbidden)` (`.baseline/go-src/internal/proxy/handler.go:27`; Go `http.Error` body is `"forbidden (local only)\n"` with `Content-Type: text/plain; charset=utf-8` and `X-Content-Type-Options: nosniff`). Go `platform.IsLocalRequest` (`.baseline/go-src/internal/platform/netguard.go:10`) splits `r.RemoteAddr` via `net.SplitHostPort` and accepts host `127.0.0.1`, `::1`, `localhost`, or any `127.*` prefix.
  2. `HEAD` probe short-circuit `.baseline/go-src/internal/proxy/handler.go:34-36`: HTTP 200, empty body, no flight, no upstream.
  3. `/favicon.ico` short-circuit `.baseline/go-src/internal/proxy/handler.go:40-42`: HTTP 204, empty body (`.baseline/go-src/internal/proxy/handler.go:40`). This is the ONLY literal path equality check in `handler` besides `/v1/messages` and `countTokensPath` below.
  4. `countTokensPath` check `.baseline/go-src/internal/proxy/handler.go:114` only sets `f.CountTokens = true` for telemetry; it does NOT bypass forwarding. `countTokensPath` is the constant `"/v1/messages/count_tokens"` at `.baseline/go-src/internal/proxy/forward.go:739`. The remaining `r.URL.Path` references are `"/v1/messages"` comparisons (`.baseline/go-src/internal/proxy/handler.go:573` and `.baseline/go-src/internal/proxy/handler.go:613`) and `upPath := r.URL.Path` at `.baseline/go-src/internal/proxy/handler.go:637`. When `f.ResponsesRaw()` is true, `upPath` is replaced by `responsesAPIPath(upstream)` inside `.baseline/go-src/internal/proxy/handler.go:637-639` (`upPath = responsesAPIPath(upstream)` at `.baseline/go-src/internal/proxy/handler.go:639`; `responsesAPIPath` function defined at `.baseline/go-src/internal/proxy/request.go:1311`).
- Result: requests to `/alpha/search` or `/v1/alpha/search` (or `/v1/responses`, `/responses`, `/v1/chat/completions`) on the MAIN port fall straight through to ordinary Anthropic forwarding in `handler`. Their URL path (`upPath = r.URL.Path` at `.baseline/go-src/internal/proxy/handler.go:637`) is appended verbatim to the selected upstream URL (`upstream + upPath` in `http.NewRequestWithContext` at `.baseline/go-src/internal/proxy/handler.go:648`). They never reach `AlphaSearchHandler` on the main port.
- Verification: zero occurrences of `AlphaSearchHandler` or `alphaSearchHandler` exist anywhere under `.baseline/go-src/internal/proxy` (non-test or test), and zero `/alpha/search` string literals exist in non-test `internal/proxy` files. `/alpha/search` routing exists only in `internal/translate/responses.go` (`ReconcileResponsesServer`).

### 3. Separate Responses listener (`responses_listen`) is where `/alpha/search` lives

- Config field: `ResponsesListen string` with JSON key `"responses_listen"` at `.baseline/go-src/internal/config/types.go:30` (empty string = disabled; dynamic start/stop on config save/reload). Salvage path also reads `str("responses_listen")` at `.baseline/go-src/internal/config/salvage.go:59`. Rust `p429_config::Config` field is `pub responses_listen: String` (`#[serde]`/`parse_config` JSON key `"responses_listen"`).
- Reconcile entry point: `translate.ReconcileResponsesServer(listen string, next http.HandlerFunc)` at `.baseline/go-src/internal/translate/responses.go:107`. It is called from `internal/proxy/main.go` with main `handler` as `next` in exactly 3 places: startup `.baseline/go-src/internal/proxy/main.go:267` (main goroutine after `go runServer(c)` at `.baseline/go-src/internal/proxy/main.go:264`), `reloadConfig` `.baseline/go-src/internal/proxy/main.go:129`, `switchConfig` `.baseline/go-src/internal/proxy/main.go:148`.
- Dedicated mux: `ReconcileResponsesServer` builds a fresh `http.NewServeMux()` (`.baseline/go-src/internal/translate/responses.go:123`, not `DefaultServeMux` and not the logview mux, and registers exactly 6 routes: `.baseline/go-src/internal/translate/responses.go:124` -> `ResponsesHandler`, `.baseline/go-src/internal/translate/responses.go:125` -> `ResponsesHandler`, `.baseline/go-src/internal/translate/responses.go:129` -> `AlphaSearchHandler`, `.baseline/go-src/internal/translate/responses.go:130` -> `AlphaSearchHandler`, `.baseline/go-src/internal/translate/responses.go:134` -> `ChatCompletionsHandler`, `.baseline/go-src/internal/translate/responses.go:135` -> `ChatCompletionsHandler`.
- Bind and serve: `net.Listen("tcp", listen)` at `.baseline/go-src/internal/translate/responses.go:136` (bind failure logs and returns without touching main proxy at `.baseline/go-src/internal/translate/responses.go:138`), then `http.Server{Handler: mux}` (.baseline/go-src/internal/translate/responses.go:141) served via `go func() { ... srv.Serve(ln) }` (`.baseline/go-src/internal/translate/responses.go:146`). Port gating: there is no port-number gate on `/alpha/search`. It is served on whatever `responses_listen` address the operator configured (default config examples use `127.0.0.1:8081`), on any path matching the 6 mux patterns (Go ServeMux also cleans `//` and trailing-slash paths and redirects non-matching clean paths). Access control inside `AlphaSearchHandler` is loopback-only.
- `AlphaSearchHandler` guards (`.baseline/go-src/internal/translate/search_endpoint.go:155`): non-local -> 403 `"forbidden (local only)"` (`.baseline/go-src/internal/translate/search_endpoint.go:157`); `HEAD` -> 200 empty (`.baseline/go-src/internal/translate/search_endpoint.go:161`); non-POST -> 405 `"only POST is supported"` (`.baseline/go-src/internal/translate/search_endpoint.go:165-166`); body `> alphaSearchMaxBody` -> 413 `"request body too large"` (`.baseline/go-src/internal/translate/search_endpoint.go:174`).

### 4. How `AlphaSearchHandler` calls back into the main pipeline

- `runAlphaModelSearch` builds a synthetic Responses request body (`model: req.Model`, `stream: false`, `instructions: alphaSearchInstructions`, `tools: [{"type":"web_search"}]`, `input` via `alphaSearchInput`, optional `max_output_tokens` at `.baseline/go-src/internal/translate/search_endpoint.go:591`), sets `CtxKeyAlphaSearch` to `true` on `r2` context at `.baseline/go-src/internal/translate/search_endpoint.go:600`, sets `r2.URL.Path = "/v1/responses"` (`.baseline/go-src/internal/translate/search_endpoint.go:602`), and calls `serveResponses(next, capture, r2)` (`.baseline/go-src/internal/translate/search_endpoint.go:605`).
- Inside `serveResponses` translation branch, `r2 := r.Clone(r.Context())` at `.baseline/go-src/internal/translate/responses.go:394` (passthrough branch clone at `.baseline/go-src/internal/translate/responses.go:329`) preserves the parent context (so `CtxKeyAlphaSearch=true` is inherited by the inner request). `serveResponses` translates the Responses body to Anthropic with `stream: true` (`.baseline/go-src/internal/translate/responses.go:379`), builds `POST /v1/messages` (`.baseline/go-src/internal/translate/responses.go:407`), creates `tw := newTranslatingWriter(w, clientStream, origModel, reg)` (`.baseline/go-src/internal/translate/responses.go:420`), and calls `next(tw, r2)` (`.baseline/go-src/internal/translate/responses.go:428`) which is the main `handler`. `clientStream` is `false` for alpha search (`"stream": false`), so `tw` collects the Anthropic stream and emits ONE one-shot Responses JSON object into `capture` (`alphaCaptureWriter`). `runAlphaModelSearch` then reads `capture` (`HTTP` status check at `.baseline/go-src/internal/translate/search_endpoint.go:609`, JSON `output` parse at `.baseline/go-src/internal/translate/search_endpoint.go:615`).
- Main `handler` reads `CtxKeyAlphaSearch` at `.baseline/go-src/internal/proxy/handler.go:437`: computes `structuralSearch := !markerSearch && !alphaSearch && isStandaloneSearchRequest(clientBody)` at `.baseline/go-src/internal/proxy/handler.go:438` (alpha requests never count as structural search because they carry conversation input); enters the shared search-marker branch `if markerSearch || structuralSearch || alphaSearch` at `.baseline/go-src/internal/proxy/handler.go:439` (sets `f.SearchMarker = true` at `.baseline/go-src/internal/proxy/handler.go:440` and arms the `ArmSearchGuard` type-asserted hook when `searchGuardEnabled` at `.baseline/go-src/internal/proxy/handler.go:448`); skips marker instruction injection for structural/alpha paths (`injectApplied := searchInjectLevel` cleared at `.baseline/go-src/internal/proxy/handler.go:501`); sets log tag `kind = "codex-alpha"` at `.baseline/go-src/internal/proxy/handler.go:508`.
- Literal `open`/`find` commands in `AlphaSearchHandler` do NOT run `runAlphaModelSearch` and never call `next`: they fetch the literal URLs directly (`alpha_fetch_page` / `alpha_literal_url` in Rust). Verified in `tests/support_smoke.rs::alpha_literal_open_find_matches_go_test`.

### 5. Wave 4 Rust mounting recipe (main port vs Responses listener)

In Rust `p429-translate` replaces Go's global `ReconcileResponsesServer` + `http.DefaultServeMux` with per-instance `TranslateState` plus `NextHandler` callbacks:
- `next` is Wave 4's main-pipeline entry as `p429_pipeline::NextHandler` (`Arc<dyn Fn(ProxyRequest) -> SharedFut<Result<ProxyResponse, ProxyError>> + Send + Sync>`). Inside `next`, run the equivalent of Go `handler(w, r)` (local check via `p429_platform::is_local_remote(&req.remote_addr)` or main port equivalent, HEAD/favicon probes, flight creation, body rewrites, retries, upstream request to `upstream + upPath`), returning `Ok(ProxyResponse)` (or `Err(ProxyError)` on transport/setup failure; `p429-translate` maps `Err` from `next` to 502 protocol/plain errors as documented above).
- Responses listener on `cfg.responses_listen`: EITHER call `state.reconcile_responses_server(&cfg.responses_listen, main_next)` from a Tokio runtime context on startup and on every config reload/switch (this manages `axum::serve` on the exact 6 routes with `ConnectInfo<SocketAddr>` peer addresses and `127.0.0.1:0` support, shutting down the old listener on address change, `listen == ""`, `state.shutdown_responses_server()`, or `TranslateState` `Drop`), OR mount `p429_translate::responses_router(state.clone(), main_next)` yourself with `axum::serve(listener, router.into_make_service_with_connect_info::<std::net::SocketAddr>())`. Both serve `/v1/responses`, `/responses`, `/v1/alpha/search`, `/alpha/search`, `/v1/chat/completions`, `/chat/completions` and return `http_plain_error(404, "404 page not found")` (`"404 page not found\n"`) on any other path.
- Do NOT mount `responses_router` on the main port (`c.Listen`) and do NOT route main-port `/alpha/search` to `alpha_search_handler` or `responses_router`: Go's main port serves only logview `/__*` routes and `handler` at `"/"`. Mounting `responses_router` on a separate axum server bound to `cfg.responses_listen` is fine; mounting it on main port would change main-port behavior vs Go.
- `TranslateState` must be shared with the main-pipeline watermark learner (next subsection): create ONE `Arc<TranslateState>` (with `state.config` = main `ConfigState` and `state.platform` = main `PlatformState`) and pass clones of that same `Arc` to `reconcile_responses_server` / `responses_router` / `responses_handler`. Its `ConfigState` is the same `Arc<ConfigState>` main proxy stores hot-reloaded configs into, so `state` sees route/search_fallback/fast_route changes immediately (`state.core.config.current()` is read per request).
- Router peer fallback note: `responses_router` (`crates/translate/src/server.rs:580-587`) uses `p429_pipeline::peer_addr_from_extensions` (`crates/pipeline/src/lib.rs:798-805`, reads `axum::extract::ConnectInfo<SocketAddr>` or raw `SocketAddr`) and substitutes `"127.0.0.1:12345"` when no extension is present (bare `tower::ServiceExt::oneshot` in tests). Real TCP serving via `reconcile_responses_server` or `into_make_service_with_connect_info::<SocketAddr>()` always supplies `ConnectInfo<SocketAddr>`. Requests arriving on a non-loopback listener address still carry the remote client's IP in `ConnectInfo` and get 403 from `is_local_remote` (`p429_platform::is_local_remote`, `crates/platform/src/netguard.rs:6`), matching Go `platform.IsLocalRequest` (`.baseline/go-src/internal/platform/netguard.go:10-15`).

### 6. Complete Go `context` keys and `w.(interface{...})` hook -> Rust `RequestMeta` / `ResponseControl` mapping

In Go, `serveResponses`/`serveChatCompletions` passes `(tw, r2)` into `next(tw, r2)` where `next` is main `handler`: side data rides on `r2.Context()` and `handler` pushes hooks back into `tw` via `w.(interface{...})` type assertions. In Rust `next` has signature `Fn(ProxyRequest) -> SharedFut<Result<ProxyResponse, ProxyError>>`: side data arrives on `req.meta` (`p429_pipeline::RequestMeta`, fields `pub` and listed in Section 1), and `tw` is not passed to `next` at all. Hooks that `handler` applied to `tw` are applied to `req.meta.ctrl: Option<Arc<p429_pipeline::ResponseControl>>` (`ctrl` methods in Section 1; also re-exported at `p429_translate::{RequestMeta, ResponseControl, SearchTriple, FlightTap}`).

`req.meta.ctrl` is `Some(ctrl)` for the translated lanes (`WriterKind::ResponsesTranslate` from `serve_responses` and `WriterKind::ChatTranslate` from `serve_chat_completions`; `crates/translate/src/server.rs:529` and `crates/translate/src/chat.rs:150`) and `None` on Responses raw passthrough (`crates/translate/src/server.rs:451`, matching Go passthrough where `tw` is not used and `w` is the raw server writer).

Timing: `sync_from_ctrl()` runs inside `bridge_next_response` immediately after `next(r2).await` returns (`crates/translate/src/server.rs:295`), before every streamed chunk (`crates/translate/src/server.rs:309`), before `finish_conv` (`crates/translate/src/server.rs:317`), and at the top of writer `write`/`write_bytes`/`finish`/`finish_buffered` (`crates/translate/src/responses_stream.rs:1044`, `crates/translate/src/responses_stream.rs:1169`, `crates/translate/src/responses_stream.rs:1281`, `crates/translate/src/chat_stream.rs:645`, `crates/translate/src/chat_stream.rs:698`, `crates/translate/src/chat_stream.rs:806`). Therefore Wave 4's `next` closure can call `ctrl.set_down_tap(...)`, `ctrl.set_search_triple(...)`, `ctrl.set_reasoning_effort(...)`, `ctrl.clear_reasoning_effort()`, `ctrl.arm_search_guard(...)` synchronously inside `next` before returning `Ok(upstream_response)` (and even between yielding body chunks) and the writer picks them up. Capability gates inside `ResponseControl` silently ignore calls the lane does not support (`supports_resp_hooks()` true only for `ResponsesTranslate`; `supports_down_tap()` true for `ResponsesTranslate` and `ChatTranslate`), matching Go's type assertions which failed on writers lacking the method.

| Go mechanism in `handler.go` | Exact Go evidence | Rust equivalent for Wave 4 main handler | Capability / behavior notes |
|---|---|---|---|
| `w.(interface{ SetDownTap(translate.FlightTap) })` then `t.SetDownTap(f)` | `.baseline/go-src/internal/proxy/handler.go:99` | If `let Some(ctrl) = &req.meta.ctrl`, and `ctrl.supports_down_tap()`, call `ctrl.set_down_tap(tap_arc)` where `tap_arc: Arc<dyn p429_pipeline::FlightTap>` wraps the flight's downstream recorder | `p429_pipeline::FlightTap` trait: `fn append_content_down(&self, data: &[u8]);` and `fn refresh_archived_down(&self);` (implement on a struct wrapping `Arc<...>` flight handles). Writers tee every client-bound non-empty byte once inside `write_client_bytes` (`crates/translate/src/responses_stream.rs:1229`, `crates/translate/src/chat_stream.rs:758`) before `sink` write, and `bridge_next_response` calls `tap.refresh_archived_down()` after finish (`crates/translate/src/server.rs:324-325` stream pump tail, `crates/translate/src/server.rs:341-342` buffered). |
| `w.(interface{ SetReasoningEffort(string) })` then `t.SetReasoningEffort(level)` | `.baseline/go-src/internal/proxy/handler.go:414` (compactEffort pin) and `.baseline/go-src/internal/proxy/handler.go:478` (search thinking rewrite) | `if ctrl.supports_resp_hooks() { ctrl.set_reasoning_effort(&level); }` | `ResponseControl::set_reasoning_effort` itself checks `supports_resp_hooks() && !level.is_empty()`. `ResponsesTranslate` only (chat writer lacks `SetReasoningEffort` in Go too). Syncs into writer `set_reasoning_effort` (client-facing `reasoning.effort` echo override). |
| `w.(interface{ ClearReasoningEffort() })` then `t.ClearReasoningEffort()` | `.baseline/go-src/internal/proxy/handler.go:475` (search thinking rewrite to `off`) and at `.baseline/go-src/internal/proxy/handler.go:835` (n2l 400 fallback) | `ctrl.clear_reasoning_effort()` (guarded internally by `supports_resp_hooks()`) | Sets internal override to `Some(None)` so writer `sync_from_ctrl` calls `clear_reasoning_effort()` once per change. |
| `w.(interface{ SetSearchTriple(string,string,string) })` then `t.SetSearchTriple(upstream, effKey, m)` | `.baseline/go-src/internal/proxy/handler.go:534` (`.baseline/go-src/internal/proxy/handler.go:539`, block `534-539`) | `ctrl.set_search_triple(&upstream, &eff_key, &m)` | Argument order `(url, api, model)` matches Go `SetSearchTriple(upstream, effKey, m)` on BOTH `ResponseControl::set_search_triple` and `ResponseControl` (`SearchTriple::new` itself takes `(url, model, api)`; do not confuse them). `ctrl` internally builds `SearchTriple` with `mask` derived from `api` (`effKey`). Only `ResponsesTranslate` (`supports_resp_hooks()`). `eff_key` rule in Go: `authToken` if non-empty else `r.Header.Get("Authorization")` (lines `535-539` of `.baseline/go-src/internal/proxy/handler.go`). |
| `w.(interface{ ArmSearchGuard(string, func(int)) })` then `t.ArmSearchGuard(searchGuardFixedText, func(discarded int) {...})` | `.baseline/go-src/internal/proxy/handler.go:448` (lines `448-451` of `.baseline/go-src/internal/proxy/handler.go`) | `ctrl.arm_search_guard(fixed_text, move \|discarded: usize\| { /* mark flight search guard + log discarded bytes */ })` | Only `ResponsesTranslate` (`supports_resp_hooks()`). Neither Go `chat_stream.go` nor Rust `src/chat_stream.rs` has any search guard code on the chat writer, so the chat lane never arms or applies the guard (matching Go type-assertion miss). `ResponseControl` gates this automatically. |
| `CtxKeyTranslated` (`string`, values `"responses"`, `"responses-raw"`, `"chat"` from `.baseline/go-src/internal/translate/responses.go:82` block lines 81-85) | `.baseline/go-src/internal/proxy/handler.go:78` (lines `78-79` of `.baseline/go-src/internal/proxy/handler.go`) | `req.meta.translated: TranslatedKind` (`TranslatedKind::Responses` / `ResponsesRaw` / `Chat`; `req.meta.translated.as_str()` returns `"responses"`/`"responses-raw"`/`"chat"` and `Native` returns `""`) | Go `f.Translated` stays `""` on native port: `TranslatedKind::Native.as_str() == ""` matches. `f.ResponsesRaw()` -> `req.meta.translated == TranslatedKind::ResponsesRaw` (`.baseline/go-src/internal/proxy/handler.go:176`, `forward.go` etc.). |
| `CtxKeyConvID` (`string`) | `.baseline/go-src/internal/proxy/handler.go:82` (lines `82-83` of `.baseline/go-src/internal/proxy/handler.go`) | `req.meta.conv_id: String` (`f.ConvID = req.meta.conv_id.clone()` when non-empty) | Go only sets context key when `convID != ""` (`.baseline/go-src/internal/translate/responses.go:331` and `.baseline/go-src/internal/translate/responses.go:403`); default `req.meta.conv_id` is `""`. |
| `CtxKeyThink` (`string`) | `.baseline/go-src/internal/proxy/handler.go:87` (lines `87-88` of `.baseline/go-src/internal/proxy/handler.go`) | `req.meta.think: String` (`f.Think = req.meta.think.clone()` when non-empty) | Go sets this context key only in the passthrough branch (`.baseline/go-src/internal/translate/responses.go:334-335`); translation branch leaves it `""` (`crates/translate/src/server.rs:533` / `crates/translate/src/chat.rs:154`) so main handler extracts think mode from the rewritten Anthropic body. |
| `CtxKeyNone2Low` (`int`) | `.baseline/go-src/internal/proxy/handler.go:94` (`.baseline/go-src/internal/proxy/handler.go:94`, plus `n2lMode = translate.N2LStealth` at `.baseline/go-src/internal/proxy/handler.go:599` and `n2lMode = translate.N2LNone` at `.baseline/go-src/internal/proxy/handler.go:829`) | `let mut n2l_mode = req.meta.n2l;` (`N2LMode`, `.to_i32()` gives `0/1/2`; `n2l_mode == N2LMode::None` replaces `n2lMode != translate.N2LNone` inverted) | Use local mutable `N2LMode` in Wave 4 retry loop for `MaybeUpgradeOffToLow` (`crates/translate/src/off2low.rs:25` -> `p429_translate::maybe_upgrade_off_to_low(&body, &eff_model, &route_think_style) -> (Vec<u8>, bool, bool)`; on `upgraded` set `n2l_mode = N2LMode::Stealth`) and 400 fallback retreat (`disableThinkingInBody` is a `proxy` local helper at `.baseline/go-src/internal/proxy/request.go:314` -> port in Wave 4 proxy crate; `p429_jsonutil::set_top_level_json_value(body: &[u8], key: &str, raw_value: Option<&[u8]>) -> Option<Vec<u8>>` at `crates/jsonutil/src/json.rs:438` for `"reasoning_effort"` = `Some(b"\"none\"")`; then `ctrl.clear_reasoning_effort()` and `n2l_mode = N2LMode::None`). |
| `CtxKeySearchReplay` (`*translate.SearchReplayCtx`) | `.baseline/go-src/internal/proxy/handler.go:105` (lines `105-108` of `.baseline/go-src/internal/proxy/handler.go`); used in 400 fallback `.baseline/go-src/internal/proxy/handler.go:779` (lines `779-786` of `.baseline/go-src/internal/proxy/handler.go`) | `req.meta.search_replay: Option<SearchReplayCtx>` with `pub conv_id: String`, `pub proactive_cutoff: usize`, `pub restored: Vec<std::time::SystemTime>` | Already populated when `req` reaches `next` (filled by `responses_to_anthropic_triple_cutoff` before `internal_child` at `crates/translate/src/server.rs:507-539`). If `proactive_cutoff > 0`, `f.SearchStripped.Store(proactive_cutoff as i32)` (Go line 108). Keep `Option<SearchReplayCtx>` on the flight struct for later 400-fallback access. |
| `CtxKeyReqDown` (`[]byte`) | `.baseline/go-src/internal/proxy/handler.go:141` (lines `141-145` of `.baseline/go-src/internal/proxy/handler.go`) | `req.meta.req_down: Option<bytes::Bytes>`; mirror Go `ok && len(v) > 0` with `if let Some(v) = req.meta.req_down.as_ref().filter(\|b\| !b.is_empty()) { f.set_req_down(v.to_vec()); client_body = v.to_vec(); } else { down_body = body.clone(); }` | Also `clientBody` defaults to entry `body` (`req.body`) when `req_down` is absent (`.baseline/go-src/internal/proxy/handler.go:141-145`); used by `isStandaloneSearchRequest(clientBody)` at line 438. |
| `CtxKeyAlphaSearch` (`bool`) | `.baseline/go-src/internal/proxy/handler.go:437` | `let alpha_search = req.meta.alpha_search;` (`bool`) | Set by `run_alpha_model_search` (`meta.alpha_search = true` at `crates/translate/src/search_endpoint.rs:800`) and preserved by `serve_responses` into inner `/v1/messages` meta (`crates/translate/src/server.rs:455` and `crates/translate/src/server.rs:537`). |
| `r.Context()` cancellation / client disconnect | `context.WithCancel(r.Context())` (`.baseline/go-src/internal/proxy/handler.go:48`, line 47) and `upCancel` watcher (lines `61-73` of `.baseline/go-src/internal/proxy/handler.go`) | `req.meta.cancel: tokio_util::sync::CancellationToken` (also `req.meta.cancel.child_token()` for upstream attempt contexts) | Use `cancel.cancelled()` in `tokio::select!` around upstream connect/body waits to abort on client cancellation like Go `upCtx`. |


### 7. Search watermark learning (`LearnSearchCutoff`) and `StripSearchBlocksInBody` from main `handler`

Go main `handler` learns conversation watermarks into a package-global map inside `translate` (`translate.LearnSearchCutoff(f.SearchReplay.ConvID, oldest)` at `.baseline/go-src/internal/proxy/handler.go:787` and `.baseline/go-src/internal/proxy/handler.go:894`). `p429-translate` deliberately has NO global watermark map (parallel-safety): watermarks live in `SearchCutoffMap` per `TranslateState`, read by `serve_responses` via `core.cutoff.cutoff_for(&conv_id)` at `crates/translate/src/server.rs:464-465`.

Therefore Wave 4 MUST call `state.learn_search_cutoff(&conv_id, ts)` on the SAME `Arc<p429_translate::TranslateState>` instance whose handlers serve Responses requests (pass `Arc<TranslateState>` into Wave 4's main handler context when building it):
- Exact signatures on `TranslateState` (also `p429_translate::TranslateState`):

```rust
pub fn learn_search_cutoff(&self, conv_id: &str, ts: std::time::SystemTime)
pub fn search_cutoff_for(&self, conv_id: &str) -> Option<std::time::SystemTime>
```

- Exact fallback sequence to port from `.baseline/go-src/internal/proxy/handler.go:771` (lines `771-798` of `.baseline/go-src/internal/proxy/handler.go`): when `!search_stripped` and head contains `"tool_call_id"` (`kimi_no_id`) or `"content[].thinking"` (`thinking_mask`), call `let (nb, n, ok) = p429_translate::strip_search_blocks_in_body(&body);` (`pub fn strip_search_blocks_in_body(body: &[u8]) -> (Vec<u8>, usize, bool)` at `crates/translate/src/responses.rs:1698`). When `ok`: add `n` to `f.SearchStripped`, compute `oldest: Option<SystemTime>` = minimum of `replay.restored` (Go lines 779-786; Rust `replay.restored.iter().copied().min()`; Go `ts.Before(oldest)` picks earliest `SystemTime`; `SystemTime` implements `Ord` on non-sentinel real timestamps), and:
  - if `kimi_no_id`: learn immediately with `state.learn_search_cutoff(&replay.conv_id, oldest)` (`SearchCutoffMap::learn` itself already skips empty `conv_id` and Go-zero sentinel `ts` and non-rising timestamps internally (`crates/translate/src/responses.rs:96-97`), matching Go `LearnSearchCutoff`), set `body = nb`, `search_stripped = true`, `attempt` unburned, close upstream body, `continue`.
  - if `thinking_mask` only (not `kimi_no_id`): stash `pending_search_water = Some(oldest)` (do NOT learn yet), strip and retry. On the next clean-head / normal response path (`!pendingSearchWater.IsZero()` check at `.baseline/go-src/internal/proxy/handler.go:892-897`), call `state.learn_search_cutoff(&replay.conv_id, ts)` and clear `pending_search_water`. If the strip is followed by a thinking 400 retreat (`.baseline/go-src/internal/proxy/handler.go:815-816`), clear `pending_search_water = None` so an unrelated thinking rejection is not blamed on search envelopes.
- Note on timestamps: `replay.restored` elements are real wall-clock seal times (`ts > 0` envelopes), so `state.learn_search_cutoff` and `search_cutoff_for` compare real `SystemTime`s directly with no sentinel issues.

### 8. `refresh_archived_down` timing difference in Rust vs Go (Wave 4 `Flight` archiving)
In Go, `next` writes to `tw` synchronously and returns to `serveResponses` BEFORE `tw.finish()` runs (`.baseline/go-src/internal/translate/responses.go:429`, `.baseline/go-src/internal/translate/responses.go:433` and `.baseline/go-src/internal/translate/chat.go:121` at `.baseline/go-src/internal/translate/chat.go:121`). Main `handler`'s `defer` archives the flight (`recorder.AddFinished(f)` at `.baseline/go-src/internal/proxy/handler.go:122`) when `next` returns, which for non-streaming clients happens before `tw.finish()` produces the downstream bytes; `refreshArchivedDown` (`.baseline/go-src/internal/recorder/flight.go:706-713`) back-fills `Finished[i].ContentDown`, `FullContentDown`, and `SearchGuard` afterwards.

In Rust, `next` returns a `ProxyResponse` whose body is a byte stream (`p429_pipeline::ProxyResponse.body: ByteStream` of `Result<Bytes, std::io::Error>`). `p429-translate` runs `bridge_next_response` internally inside `serve_responses`/`serve_chat_completions` before returning `Ok(ProxyResponse)` to Wave 4's outer HTTP server:
- For non-streaming clients (or non-SSE 200 upstream), `bridge_next_response` consumes the whole upstream body, runs `finish_conv`, calls `tap.refresh_archived_down()`, and builds the final buffered `ProxyResponse` synchronously BEFORE returning `Ok(resp)` from `next` (`crates/translate/src/server.rs:301-344`). So by the time Wave 4 main `handler` receives `Ok(resp)` from `serve_responses`, all `append_content_down` and one `refresh_archived_down` callback have already fired.
- For streaming 200 SSE clients with `client_stream == true`, `bridge_next_response` spawns a Tokio task that pulls `upstream.body`, feeds `tw`, forwards `DownMsg::Head`/`DownMsg::Chunk` into `bridge(64)` channel (`bh.into_proxy_response()` returned immediately at `crates/translate/src/server.rs:328`), and on normal stream end runs `tw.finish_conv()`, flushes channel, and calls `tap.refresh_archived_down()` (`crates/translate/src/server.rs:315-327`). Wave 4's main handler should archive the flight when its upstream body is fully forwarded (or in a task watching upstream completion), and implement `FlightTap::refresh_archived_down` on its flight tap adapter to re-snapshot `ContentDown`, `FullContentDown`, and `SearchGuard` into the finished-archive entry by flight ID (idempotent: looking up by flight ID and replacing fields, exactly like Go `refreshArchivedDown` lines 708-715, and doing nothing if the archive no longer holds that ID). Make `refresh_archived_down` safe to call more than once and safe if `AddFinished` has not run yet (no-op when ID not in archive, same as Go).

## Config mapping used

Every `p429_config` and `p429_platform` item below was called from `crates/translate/src/` and compiled against the committed workspace crates. Signatures are copied verbatim from `crates/config/src/*.rs` and `crates/platform/src/netguard.rs` via source parser (not handwritten). Line numbers are workspace-relative and computed by matching line content.

| Rust path | Source location | Exact signature (verbatim) | Where and how `p429-translate` calls it |
|---|---|---|---|
| `p429_config::match_model` | `crates/config/src/modelmatch.rs:7` | `pub fn match_model(pattern: &str, name: &str) -> bool` | `crates/translate/src/responses.rs:129` (`match_model(&rr.pattern, model)` in `match_passthrough_responses_route`; also called by `p429_config::match_route_rule` internally). Wildcard `*` prefix/suffix matcher. |
| `p429_config::match_route_rule` | `crates/config/src/modelmatch.rs:26` | `pub fn match_route_rule<'a>(c: &'a Config, model: &str) -> Option<&'a RouteRule>` | `crates/translate/src/responses.rs:217` (`predict_search_triple` / `match_search_triple_for_request`) and `crates/translate/src/server.rs:476`, `crates/translate/src/chat.rs:90`. Skips `is_reserved_route_pattern` patterns (`Fallback`, `fast_route`) and returns first `match_model` hit (`None` if no route matches). Lifetime `'a` ties returned `&RouteRule` to `c: &Config`. |
| `p429_config::is_reserved_route_pattern` | `crates/config/src/routes.rs:5` | `pub fn is_reserved_route_pattern(p: &str) -> bool` | `crates/translate/src/responses.rs:126` via `p429_config::is_reserved_route_pattern(&rr.pattern)` (also used inside `match_route_rule`). True for `"Fallback"` or `"fast_route"`. |
| `p429_config::effective_route_thinking` | `crates/config/src/lazy_apply.rs:38` | `pub fn effective_route_thinking(c: Option<&Config>, rr: Option<&RouteRule>) -> String` | `crates/translate/src/server.rs:477` and `crates/translate/src/chat.rs:91`. Resolves explicit route `thinking` (`rr.presence.written("thinking", ...)`), else `lazyApply` rules unless `no_lazy_apply`, else `""`. |
| `p429_config::effective_route_no_search` | `crates/config/src/lazy_apply.rs:25` | `pub fn effective_route_no_search(c: Option<&Config>, rr: Option<&RouteRule>) -> bool` | `crates/translate/src/server.rs:486`. Resolves `no_search` with `lazyApply` and `no_lazy_apply` override; gates `search_fallback` diversion when `responses_has_web_search` and not `fast_route`. |
| `p429_config::effective_fallback_thinking` | `crates/config/src/lazy_apply.rs:308` | `pub fn effective_fallback_thinking(c: Option<&Config>, sf: Option<&SearchRoute>) -> String` | `crates/translate/src/server.rs:490`. Thinking style for `search_fallback` target model when fallback diversion is active (used so `convertOff2Low`/thinking translation matches main pipeline's later decision). |
| `p429_config::effective_convert_off2low` | `crates/config/src/lazy_apply.rs:51` | `pub fn effective_convert_off2low(c: Option<&Config>, local: &str, local_written: bool, opt_out: bool) -> String` | `crates/translate/src/server.rs:478` and `crates/translate/src/server.rs:496` and `crates/translate/src/chat.rs:92` and `crates/translate/src/chat.rs:101`. FOUR arguments `(c: Option<&Config>, local: &str, local_written: bool, opt_out: bool) -> String`. Returns `"translate"`/`"all"`/other string; callers check `off2_low == "translate" \|\| off2_low == "all"` (`none2low` bool) and `"all"` (`n2l == N2LStealth` strip decision). |
| `p429_config::allow_no_think_block4_anthropic` | `crates/config/src/effective.rs:7` | `pub fn allow_no_think_block4_anthropic(c: Option<&Config>) -> bool` | `crates/translate/src/server.rs:513` and `crates/translate/src/chat.rs:117`. `Option<&Config>` wrapper: `None` -> `true`, `Some(c)` -> `c.allow_no_think_block4_anthropic.unwrap_or(true)`. |

### `ConfigState`, `Config`, `RouteRule`, `SearchRoute`, `FastRoute` items used


- `ConfigState` methods called (compiled in `crates/config/src/state.rs`):
  - `pub fn current(&self) -> Option<Arc<Config>>` (`crates/config/src/state.rs:210`): read on every request in `serve_responses` (`crates/translate/src/server.rs:422`), `serve_chat_completions`, and alpha helpers; when `None` our handlers fall back to a local `Config::default()` reference (`crates/translate/src/server.rs:421` to `crates/translate/src/server.rs:428`).
  - `pub fn new() -> Self` (`crates/config/src/state.rs:201`), `pub fn store(&self, c: Config)` (`crates/config/src/state.rs:214`), and `pub fn set_current_path(&self, p: impl Into<PathBuf>)` (`crates/config/src/state.rs:222`): `store` swaps the in-memory current config for this `ConfigState` only; `set_current_path` only sets `*self.path.write() = p.into()` in memory (`crates/config/src/state.rs:223`, never calls `std::env::set_current_dir` and never reads/writes disk). Used by `TranslateState::default()` and by `tests/support` `test_config_state`/`TranslateTestRig`. Tests that need custom config create or reuse a `ConfigState`, call `.store(cfg)`, and pass `Arc<ConfigState>` into `TranslateState::new(config_state, platform)`. `p429-translate` never stores global config.
- `TranslateState` constructors (`crates/translate/src/responses.rs:40-70`):

```rust
pub fn new(config: std::sync::Arc<p429_config::ConfigState>, platform: std::sync::Arc<p429_platform::PlatformState>) -> Self
impl Default for TranslateState  // Self::new(Arc::new(ConfigState::new()), Arc::new(PlatformState::new()))
```
  `pub config: Arc<ConfigState>` and `pub platform: Arc<PlatformState>` are `pub` fields on `TranslateState`. `cutoff` and `responses_srv` are `pub(crate)`.
- `Config` struct fields read directly by `src/` (types from `crates/config/src/types.rs`):
  - `c.routes: Vec<RouteRule>` (read inside `match_route_rule` and `match_passthrough_responses_route` via `for rr in &c.routes`)
  - `c.upstream: String` (fallback upstream in `match_search_triple_for_request` / `predict_search_triple`)
  - `c.fast_route: Option<FastRoute>` (`None` = Go `nil` `c.FastRoute`; fields read `fr.url: String`, `fr.model: String`, `fr.api: String`, `fr.convert_off2low: String`, `fr.no_lazy_apply: bool`, `fr.presence: ConfigPresence`)
  - `c.search_fallback: Option<SearchRoute>` (`None` = Go `nil` `c.SearchFallback`; fields read `sf.url: String` in `search_fallback` diversion check at `crates/translate/src/server.rs:485`; `sf` (`Option<&SearchRoute>`) passed to `p429_config::effective_fallback_thinking(Some(cfg), Some(sf))` at `crates/translate/src/server.rs:490`. Note `predict_search_triple` and `match_search_triple_for_request` intentionally do NOT read `search_fallback` (matching Go `predictSearchTriple` at `.baseline/go-src/internal/translate/responses.go:157-178` which checks only `FastRoute`, `MatchRouteRule`, and `Upstream`))
  - `c.allow_no_think_block4_anthropic: Option<bool>` (passed via `allow_no_think_block4_anthropic(Some(c))`)
  - `c.keep_mid_conversation_developer: bool` (passed to `responses_to_anthropic_triple_cutoff`)
  - `c.responses_listen: String` (not read inside `src/` handlers; Wave 4 passes `cfg.responses_listen.as_str()` into `state.reconcile_responses_server` like Go `main.go` passing `c.ResponsesListen`).
- `RouteRule` fields read directly in `src/responses.rs` / `src/server.rs` / `src/chat.rs`: `rr.pattern: String`, `rr.url_response_api: String`, `rr.model: String`, `rr.url: String` (`predict_search_triple` / `match_search_triple_for_request` treats `rr.url.is_empty()` as "keep default `c.upstream`" per Go `.baseline/go-src/internal/translate/responses.go:166-168`), `rr.api: String`, `rr.convert_off2low: String`, `rr.no_lazy_apply: bool`, `rr.presence: ConfigPresence` (method `rr.presence.written("convertOff2Low", !rr.convert_off2low.is_empty()) -> bool`; note `presence.written` key string is the JSON key `"convertOff2Low"` and `"no_search"`, `"thinking"` inside `config` effective helpers).

### `p429_platform::is_local_remote` (loopback guard for all three handlers)

- Source: `crates/platform/src/netguard.rs:6`. Exact signature: `pub fn is_local_remote(remote_addr: &str) -> bool`.
- Behavior (`crates/platform/src/netguard.rs:7-12`): splits `remote_addr` via `split_host_port` (`None` -> `false`) and accepts host `127.0.0.1`, `::1`, `localhost`, or `starts_with("127.")`; identical to Go `platform.IsLocalRequest` (`.baseline/go-src/internal/platform/netguard.go:10-15`, `host == "127.0.0.1" || host == "::1" || host == "localhost" || strings.HasPrefix(host, "127.")`, `err != nil` -> `false`).
- Call sites in `src/`: `serve_responses_with_core` (`crates/translate/src/server.rs:397`), `serve_chat_with_core` (`crates/translate/src/chat.rs:47`), `serve_alpha_with_core` (`crates/translate/src/search_endpoint.rs:220`). All three return `Ok(http_plain_error(403, "forbidden (local only)"))` (body `"forbidden (local only)\n"`, `text/plain; charset=utf-8`, `x-content-type-options: nosniff`) on non-local `req.remote_addr`. `req.remote_addr` must be in `host:port` form such as `"127.0.0.1:5555"` or `"[::1]:5555"`. `split_host_port` (`crates/platform/src/netguard.rs:23-42`, exact port of Go `net.SplitHostPort`) requires a `:` port separator and well-formed brackets on IPv6: bare `"127.0.0.1"` without a port returns `None` and therefore `is_local_remote` returns `false`. Tests always use `host:port` (`support::proxy_req` defaults to `"127.0.0.1:12345"`).
- Contrast for Stage B tests: Go `httptest.NewRequest` sets `RemoteAddr = "192.0.2.1:1234"` by default (non-local!), which is why `.baseline/go-src/internal/translate/chat_test.go:429` and `.baseline/go-src/internal/translate/search_endpoint_test.go:115`, `.baseline/go-src/internal/translate/search_endpoint_test.go:155`, `.baseline/go-src/internal/translate/search_endpoint_test.go:173`, `.baseline/go-src/internal/translate/search_endpoint_test.go:195` explicitly assign `req.RemoteAddr = "127.0.0.1:..."` for local success cases and `.baseline/go-src/internal/translate/search_endpoint_test.go:187` assigns `"192.0.2.9:1234"` to test 403. In Rust `support::proxy_req(method, path, body)` and `support::proxy_req_with_remote(method, path, remote, body)` default `remote_addr` to `"127.0.0.1:12345"` (local); pass `"192.0.2.9:1234"` via `proxy_req_with_remote` (or set `req.remote_addr` directly) for Go `192.0.2.x` remote tests.

## Cross-Crate Issues

None (no proven bugs in committed `p429-pipeline`, `p429-config`, `p429-jsonutil`, `p429-platform`, or `p429-testkit` were found or needed to be worked around as bugs). No file outside `crates/translate/` was edited.

### Non-bug API-shape adaptations and local shims in `crates/translate/src/` (documented so nobody mistakes them for upstream bugs)
1. `SearchTriple.mask` private field (`crates/pipeline/src/lib.rs`): `pipeline::SearchTriple` keeps `mask` private and sets it in `SearchTriple::new(url, model, api)` and `set_mask_from_api`, while its custom `Deserialize` leaves `mask: Vec::new()`. To mirror Go `json.Unmarshal` into `SearchTriple` inside `decode_search_envelope_inner` (where missing/`null` `u`/`m`/`k` must default to `""` and `mask` must be empty), `src/responses.rs:1652-1664` normalizes `u`/`m`/`k` into a clean JSON map and deserializes through `pipeline`'s public `Deserialize`. `test_internals::search_triple_literal` does the same for Go `&SearchTriple{...}` struct literals. Both are local shims around a private field, not fixes for broken `pipeline` behavior; `SearchTriple::new` + `t.mask()` works normally and `t.set_mask_from_api(api)` is already public on `pipeline`.
2. `SearchTriple` constructor vs setter argument order inside `pipeline` and `translate` (intentional API design, documented to prevent caller mistakes): `SearchTriple::new(url, model, api)` (`pipeline/src/lib.rs:104`) vs `ResponseControl::set_search_triple(&self, url: &str, api: &str, model: &str)` (`pipeline/src/lib.rs:266`) vs `TranslatingWriter::set_search_triple(&mut self, url: &str, api: &str, model: &str)` (`crates/translate/src/responses_stream.rs:1059`, which internally calls `SearchTriple::new(url, model, api)` at line 1060). Always pass `(url, api, model)` to `set_search_triple` and `(url, model, api)` to `SearchTriple::new`.
3. Axum router peer fallback (`router_peer_addr`, `crates/translate/src/server.rs:580-586`): `p429_pipeline::peer_addr_from_extensions` (`crates/pipeline/src/lib.rs:798-806`) returns `""` when an `axum::extract::Request` has neither `ConnectInfo<SocketAddr>` nor `SocketAddr` in extensions (for example bare `router.oneshot(req)` with `axum::body::Body`). Passing `""` into `p429_platform::is_local_remote` returns `false` (`split_host_port` `None` branch), which would make all extension-less in-process router tests return 403. Our router closures substitute `"127.0.0.1:12345"` only when `peer_addr_from_extensions` returns an empty string, while preserving real peers from `ConnectInfo`/`SocketAddr` (`testkit::remote_req` and `into_make_service_with_connect_info` still drive 403 for remote IPs). `NextHandler`-level calls (`serve_responses(state, next, req)` / `support::proxy_req`) bypass axum extensions entirely and use `req.remote_addr` directly.
4. Windows `SystemTime` lower bound vs Go zero `time.Time` (`SystemTime` on Windows cannot represent year 1): `util::go_zero_system_time()` uses 1601-01-01 (`UNIX_EPOCH - 11_644_473_600` seconds, unix seconds `-11644473600`) as a sentinel and `is_go_zero_time(ts)` checks `ts <= sentinel`. `decode_search_envelope` returns that sentinel in place of Go `time.Time{}` when envelope `ts` is missing or `<= 0`, while `ti::decode_search_envelope_opt_ts` returns `None` for the inner `Option<SystemTime>`. Never subtract a `Duration` for year 1 from `UNIX_EPOCH` on Windows (`duration_since` underflows and panics). Use `ti::go_zero_system_time()` and `ti::is_go_zero_time(ts)`. In `tests/golden_translate.rs`, the 4 Shape A decode-success rows assert `!is_go_zero_time(dts)` and `dec_ts == 1700000000`, and the 2 decode-failure rows assert `dec.is_none()` plus `want["dec_ts"] == -62135596800` (verified distribution: 4 `dec_ok=true` rows, 2 `dec_ok=false` rows, `wrong_mask_ok=false` on all 6).
5. Cargo manifest `unused_dependencies` hints (not rustc warnings): `crates/translate/Cargo.toml` (frozen by write fence) declares `rand` and `tokio-stream`, which `src/` does not import directly. `cargo test` prints Cargo's manifest hint about them; `cargo check -p p429-translate --lib --locked --offline` exits 0 with zero rustc warnings and zero errors. `Cargo.toml` was left untouched as required.
