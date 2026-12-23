## 6. `p429-translate` (`crates/translate/src/...`) — deps `pipeline`, `config`, `jsonutil`, `platform` (+ axum/tokio/reqwest/sha2/base64/regex/html-escape); NEVER `recorder` or `proxy`

Re-exports for callers: `pub use p429_pipeline::{SearchTriple, SearchReplayCtx, N2LMode, NextHandler, ProxyRequest, ProxyResponse, ProxyError};`
`pub const TRANSLATED_RESPONSES: &str = "responses"; pub const TRANSLATED_RESPONSES_RAW: &str = "responses-raw"; pub const TRANSLATED_CHAT: &str = "chat";`
`pub const N2L_NONE: i32 = 0; pub const N2L_STEALTH: i32 = 1; pub const N2L_TRY_ON: i32 = 2;`

```rust
#[derive(Debug, thiserror::Error)]
pub enum TranslateError { #[error("{0}")] InvalidRequest(String), #[error(transparent)] Pipeline(#[from] ProxyError), #[error("{0}")] Other(String) }

pub struct TranslateState {
    pub config: Arc<p429_config::ConfigState>,
    pub platform: Arc<p429_platform::PlatformState>,
    search_cutoff: Mutex<std::collections::BTreeMap<String, std::time::SystemTime>>,
    responses_srv: Mutex<ResponsesServerSlot>,
}
struct ResponsesServerSlot { pub target_listen: String, pub bound_addr: Option<std::net::SocketAddr>, pub stop: Option<tokio::sync::oneshot::Sender<()>>, pub task: Option<tokio::task::JoinHandle<()>> }
impl Default for TranslateState { fn default() -> Self { unimplemented!() } }
impl TranslateState {
    pub fn new(config: Arc<p429_config::ConfigState>, platform: Arc<p429_platform::PlatformState>) -> Self { unimplemented!() }
    pub fn search_cutoff_for(&self, conv_id: &str) -> Option<std::time::SystemTime> { unimplemented!() }
    pub fn learn_search_cutoff(&self, conv_id: &str, ts: std::time::SystemTime) { unimplemented!() } // monotonic max only; skip empty conv_id
    // Synchronous std::net::TcpListener bind BEFORE spawning axum::serve so port is accepting when reconcile returns.
    // Same `listen` string as last target -> no-op. Changed: drop old TcpListener + send stop + task.abort() first, then bind new.
    // Bind failure: logs `[Responses] listen ... failed`, leaves target_listen="" bound_addr=None, returns Err(io::Error) for tests to assert (never fatal).
    pub fn reconcile_responses_server(&self, listen: &str, next: NextHandler) -> std::io::Result<Option<std::net::SocketAddr>> { unimplemented!() }
    pub fn responses_bound_addr(&self) -> Option<std::net::SocketAddr> { unimplemented!() }
    pub fn shutdown_responses_server(&self) { unimplemented!() } // Drop on TranslateState calls this too
}

pub fn responses_handler(state: Arc<TranslateState>, next: NextHandler) -> NextHandler { unimplemented!() } // serves all paths of serveResponses logic
pub fn chat_completions_handler(state: Arc<TranslateState>, next: NextHandler) -> NextHandler { unimplemented!() }
pub fn alpha_search_handler(state: Arc<TranslateState>, next: NextHandler) -> NextHandler { unimplemented!() }
// Responses router mounted ONLY on responses listener (matches Go NewServeMux exact patterns + Go 404 "404 page not found\n"):
pub fn responses_router(state: Arc<TranslateState>, next: NextHandler) -> axum::Router<()> { unimplemented!() }
// routes: /v1/responses, /responses (any -> responses_handler), /v1/alpha/search, /alpha/search (any -> alpha_search_handler),
// /v1/chat/completions, /chat/completions (any -> chat_completions_handler), fallback 404 text/plain "404 page not found\n".
// Each axum closure converts axum Request via ProxyRequest::from_axum(req, remote, meta, MAX) with RequestMeta::default()
// (outer entry starts Native meta; handler itself builds internal meta for next!). Handler entry checks is_local_remote -> 403, HEAD -> 200, non-POST -> 405.

// Request translation & thinking (pure functions — `ToolRegistry` public for tests/handlers):
#[derive(Clone, Debug, Default)]
pub struct ToolRegistry { /* map chat_name -> ToolSpec { kind: ToolKind, name, namespace, anth_tool: Map }, order */ }
impl ToolRegistry { pub fn lookup(&self, chat_name: &str) -> Option<&ToolSpec> { unimplemented!() } pub fn is_custom_tool(&self, chat_name: &str) -> bool { unimplemented!() } pub fn chat_name_for_function(&self, name: &str, namespace: &str) -> String { unimplemented!() } }
#[derive(Clone, Debug)] pub struct ToolSpec { pub kind: ToolKind, pub name: String, pub namespace: String, pub chat_name: String, pub anth_tool: Map }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[repr(i32)] pub enum ToolKind { /* exact discriminants from Go toolKind iota in responses_tools.go:114-119 — VERIFIED: tkFunction=0, tkNamespace=1, tkCustom=2, tkToolSearch=3 */ Function = 0, Namespace = 1, Custom = 2, ToolSearch = 3, WebSearch = 4 }

pub fn responses_to_anthropic(body: &Map) -> Result<(Map, ToolRegistry), TranslateError> { unimplemented!() } // calls triple with defaults (thinkStyle="", none2Low=false, allowNoThink=true, keepMidDev=false)
#[allow(clippy::too_many_arguments)]
pub fn responses_to_anthropic_triple(body: &Map, req_triple: Option<&SearchTriple>, replay: Option<&mut SearchReplayCtx>, think_style: &str, none2low: bool, allow_no_think: bool, keep_mid_dev: bool) -> Result<(Map, ToolRegistry, N2LMode), TranslateError> { unimplemented!() }
pub fn chat_to_responses(body: &Map) -> Map { unimplemented!() }
pub fn match_passthrough_responses_route<'a>(c: &'a p429_config::Config, model: &str) -> Option<&'a p429_config::RouteRule> { unimplemented!() }
pub fn responses_has_web_search(body: &Map) -> bool { unimplemented!() }
pub fn effective_key(route_api: &str, authorization_header: &str) -> String { unimplemented!() } // route_api non-empty else client Authorization verbatim (Go passes `r.Header.Get("Authorization")` — includes "Bearer " prefix if present!)
pub fn uses_adaptive_thinking(model: &str) -> bool { unimplemented!() }
pub fn adaptive_thinking_is_default(model: &str) -> bool { unimplemented!() }
pub fn thinking_cannot_be_disabled(model: &str) -> bool { unimplemented!() }
pub fn codex_effort_to_anthropic(effort: &str) -> String { unimplemented!() }
pub fn effort_to_thinking_budget(effort: &str) -> i64 { unimplemented!() }
pub fn reasoning_explicitly_disabled(effort: &str) -> bool { unimplemented!() }
pub fn encode_thinking_envelope(block: &Map) -> String { unimplemented!() } // "p429-ant-thinking-v1:" + base64 URL_SAFE_NO_PAD(to_go_vec(block, true) or serde_json compact sorted-key bytes — verify against Go encodeThinkingEnvelope in responses.go (it uses json.Marshal(map) which sorts keys and HTML-escapes))
pub fn decode_thinking_envelope(s: &str) -> Option<Map> { unimplemented!() }
pub fn new_search_triple(url: &str, model: &str, api: &str) -> SearchTriple { SearchTriple::new(url, model, api) }
pub fn encode_search_envelope_at(t: &SearchTriple, use_blk: &Map, res_blk: &Map, ts: i64) -> String { unimplemented!() } // "p429-ant-search-v2:" + b64url_nopad(xor(mask, json{"b":[use,res],"t":t,"ts":ts})); "" if query=="" or nil inputs; rewrites use.id to res.tool_use_id when different
pub fn decode_search_envelope(s: &str, mask: &[u8]) -> Option<(SearchTriple, Vec<Map>, std::time::SystemTime)> { unimplemented!() }
pub fn strip_search_blocks_in_body(body: &[u8]) -> (Vec<u8>, usize, bool) { unimplemented!() } // (new_body, stripped_count, ok)
pub fn match_search_triple_for_request(c: &p429_config::Config, model: &str, authorization: &str, fast_model: &str) -> Option<SearchTriple> { unimplemented!() } // predictSearchTriple equivalent

// off2low.go (pure):
pub fn maybe_upgrade_off_to_low(body: &[u8], eff_model: &str, think_style: &str) -> (Vec<u8>, bool, bool) { unimplemented!() } // (body, upgraded, abandoned); unchanged copy when upgraded=false
pub struct ThinkingStripper {
    pub sse: bool, pub stripped: usize,
    pending: Vec<u8>, dropped: std::collections::BTreeSet<i64>, renum: std::collections::BTreeMap<i64, i64>, next_new: i64, buf: Vec<u8>,
}
impl ThinkingStripper {
    pub fn new(content_type: &str) -> Self { unimplemented!() } // sse = content_type.contains("text/event-stream")
    pub fn feed(&mut self, data: &[u8]) -> Vec<u8> { unimplemented!() } // line-complete only in SSE; buffers in JSON mode
    pub fn flush(&mut self) -> Vec<u8> { unimplemented!() }
}

// DSML recovery (pure):
#[derive(Clone, Debug, Default, PartialEq)] pub struct DsmlCall { pub name: String, pub args: Map }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum DsmlEventKind { Text, Call }
#[derive(Clone, Debug, PartialEq)] pub struct DsmlEvent { pub kind: DsmlEventKind, pub text: String, pub call: DsmlCall }
#[derive(Default)] pub struct DsmlScanner { /* pending holdback buffer */ }
impl DsmlScanner { pub fn new() -> Self { unimplemented!() } pub fn feed(&mut self, s: &str) -> Vec<DsmlEvent> { unimplemented!() } pub fn flush(&mut self) -> Vec<DsmlEvent> { unimplemented!() } }
pub fn split_dsml_text(text: &str) -> Vec<DsmlEvent> { unimplemented!() }

// Streaming/buffered response converters (synchronous; own a BufferSink like Go `tw.dst`):
pub struct TranslatingWriter { /* conv: AnthToRespStream, sink: BufferSink, client_stream: bool, model: String, reg: ToolRegistry, status: u16,
    mode: Mode, buf: Vec<u8>, strip_thinking: bool, triple: Option<SearchTriple>, reasoning_echo: Option<Map>, guard: Option<SearchGuardCfg>, down_tap: Option<Arc<dyn FlightTap>>, ctrl: Option<Arc<ResponseControl>> */ }
pub struct ChatTranslatingWriter { /* conv: AnthToChatStream, sink: BufferSink, client_stream: bool, include_usage: bool, model: String, status: u16, mode: Mode, buf: Vec<u8>, strip_thinking: bool, down_tap: Option<Arc<dyn FlightTap>> */ }
impl TranslatingWriter {
    pub fn new(client_stream: bool, model: &str, reg: Option<ToolRegistry>) -> Self { unimplemented!() }
    pub fn set_ctrl(&mut self, ctrl: Arc<ResponseControl>) { unimplemented!() } // if ctrl.down_tap set later via SetDownTap called by proxy, sink wraps tap before every write; pump also syncs peek_* before events
    pub fn set_down_tap(&mut self, tap: Arc<dyn FlightTap>) { unimplemented!() } // tees EVERY client-bound byte (including finish tail) via tap.append_content_down before pushing to sink
    pub fn set_conv_strip_thinking(&mut self, v: bool) { unimplemented!() } // sets inner conv.strip_thinking only (Go tw.conv.stripThinking = v in golden generator)
    pub fn sync_from_ctrl(&mut self) { unimplemented!() } // idempotent ctrl sync per handoff section D
    pub fn set_strip_thinking(&mut self, v: bool) { unimplemented!() }
    pub fn set_search_triple(&mut self, url: &str, api: &str, model: &str) { unimplemented!() }
    pub fn set_reasoning_echo(&mut self, reasoning: Option<Map>) { unimplemented!() }
    pub fn set_reasoning_effort(&mut self, level: &str) { unimplemented!() }
    pub fn clear_reasoning_effort(&mut self) { unimplemented!() }
    pub fn arm_search_guard(&mut self, fixed_text: &str, on_hit: impl Fn(usize) + Send + Sync + 'static) { unimplemented!() }
    pub fn set_status(&mut self, status: u16) { unimplemented!() } // Go WriteHeader
    pub fn headers_mut(&mut self) -> &mut HeaderMap { unimplemented!() } // Go Header() — upstream forward copies headers here before write
    pub fn write(&mut self, p: &[u8]) { unimplemented!() } // modeUndecided -> status!=200 || !header("content-type").contains("text/event-stream") ? modeBuffered : modeSSE
    pub fn finish(&mut self) { unimplemented!() } // exact Go finish/finishBuffered: 502 write_responses_error on interrupted pre-completion; modeBuffered non-200 -> write_responses_error(tw.status, typ, msg); guard replacement for !client_stream
    pub fn sink(&self) -> &BufferSink { unimplemented!() }
    pub fn take_pending_bytes(&mut self) -> Vec<u8> { unimplemented!() } // async bridge drains sink.body incrementally
    pub fn down_tap_handle(&self) -> Option<Arc<dyn FlightTap>> { unimplemented!() } // async bridge calls refresh_archived_down() AFTER finish bytes emitted
}
impl ChatTranslatingWriter {
    pub fn new(client_stream: bool, include_usage: bool, model: &str) -> Self { unimplemented!() }
    pub fn set_strip_thinking(&mut self, v: bool) { unimplemented!() }
    pub fn set_conv_strip_thinking(&mut self, v: bool) { unimplemented!() } // sets conv.strip_thinking only
    pub fn set_ctrl(&mut self, ctrl: Arc<ResponseControl>) { unimplemented!() } // pump syncs ctrl.down_tap() into down_tap
    pub fn set_down_tap(&mut self, tap: Arc<dyn FlightTap>) { unimplemented!() }
    pub fn set_status(&mut self, status: u16) { unimplemented!() }
    pub fn headers_mut(&mut self) -> &mut HeaderMap { unimplemented!() }
    pub fn write(&mut self, p: &[u8]) { unimplemented!() }
    pub fn finish(&mut self) { unimplemented!() } // stream mode ends with `data: [DONE]\n\n` per Go chat stream; non-200 -> write_chat_error
    pub fn sink(&self) -> &BufferSink { unimplemented!() }
    pub fn take_pending_bytes(&mut self) -> Vec<u8> { unimplemented!() }
    pub fn down_tap_handle(&self) -> Option<Arc<dyn FlightTap>> { unimplemented!() }
}

// Alpha search pure helpers (public for tests):
pub fn alpha_html_title(page: &str) -> String { unimplemented!() }
pub fn alpha_html_to_text(page: &str) -> String { unimplemented!() }
pub fn alpha_find_snippets(text: &str, pattern: &str) -> String { unimplemented!() }
pub fn alpha_utc_offset_seconds(offset: &str) -> Option<i64> { unimplemented!() }
pub fn alpha_time_at(now_unix: i64, offset: &str) -> String { unimplemented!() } // pure given now_unix; handler passes current unix secs
pub fn alpha_literal_url(reference: &str) -> Result<String, TranslateError> { unimplemented!() }
```

`serve_responses` / `serve_chat` / `alpha_model_search` in-process bridge algorithm (exact, no response-writer races):
1. Outer handler builds initial `ProxyRequest` (`meta = RequestMeta::default()`, `ctrl = None` on entry). Passthrough branch (`match_passthrough_responses_route` hit) builds `r2 = req.internal_child("/v1/responses", raw.clone(), req.headers.clone(), meta_passthrough)` with `meta_passthrough.translated = TranslatedKind::ResponsesRaw`, `conv_id`, `think` set and `ctrl = None`; returns `next(r2).await.map(ProxyResponse::into_axum)` directly (untouched stream).
2. Translation branch builds `r2` to `/v1/messages` with headers `content-type: application/json`, `anthropic-version: 2023-06-01`, plus `authorization`/`x-api-key` copied from client if non-empty; `meta` has `translated = Responses` (or `Chat` for chat lane), `conv_id`, `n2l`, `req_down = Some(raw)`, `search_replay = Some(replay)`, `ctrl = Some(Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate)))` (`WriterKind::ChatTranslate` for chat; `ctrl` = `Some(Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate)))` for model search too — alpha calls `serve_responses_inner` which creates the same Responses translation `tw`/`ctrl` and captures the returned `ProxyResponse` body (see section E of handoff block below)).
3. Await `let upstream = next(r2).await` -> get `(status, headers, body_stream)`. For non-stream or `modeBuffered` (`status != 200` or `!ct.contains("text/event-stream")`), drain `body_stream` in the CURRENT task (`while let Some(c) = stream.next().await { tw.write(&c?); }`), call `tw.finish()`, take `tap = tw.down_tap_handle()` -> `if let Some(t) = tap { t.refresh_archived_down(); }` (tw already teed every byte into `append_content_down`), return `tw.sink()` converted to `ProxyResponse` with exact final `status` and `content-type` (note `BufferSink.status` must be updated to final `write_head` value and `writeDstHeader` sets CT on `sink` headers — when `finishBuffered` writes error via `writeResponsesError` into an inner `BufferSink` or sets status directly: implement `tw` writing error head via `self.write_error_head(status, ct)` so `sink` status/headers are authoritative!). For `modeSSE && client_stream`: spawn pump task, build axum response via `BridgeHandle` (head sent on first `write_dst_header` inside `tw` or synthesized `200 text/event-stream`; pump loop: drain `body_stream` chunks into `tw.write`, after each call send any `take_pending_bytes()` through `tx` and send pending `Head` once if `sink.wrote_head` newly true; on EOF call `tw.finish()`, flush remaining bytes, send `Head` if never sent — covers 502-before-first-event — then `tap.refresh_archived_down()` and drop `tx`). On client disconnect (`tx.send` returns Err) pump aborts, drops upstream body (`up_cancel` inside `next` fires on stream drop), `tap` refresh still runs. Downstream `ProxyResponse` body drop triggers client-disconnect token inside `proxy` (`main_handler`).



## Pure helper functions required public (for golden and integration tests)

All functions exercised by `tools/golden/src/translate_golden_test.go` `translate__misc_pure` and `translate__model_thinking` and `anthropic_to_responses_object` MUST be exported at crate root (`pub` in `src/lib.rs`, matching exact names/signatures readable from `translate_golden_test.go`), not only private module functions:
- `anthropic_to_responses_object(msg: &Map, model: &str, reg: &ToolRegistry, triple: Option<&SearchTriple>, strip_thinking: bool) -> Map` (read Go `anthropicToResponsesObject` signature in `internal/translate/` to confirm exact parameter order/types; document exact signature in `tests/API_SURFACE.md`).
- `sanitize_tool_input`, `sanitize_tool_input_json`, `canonicalize_args`, `custom_tool_input`, `strip_kimi_preamble`, `strip_search_echo`, `hold_search_echo`, `canonical_json` (with `escape_html=false` Go `canonicalJSON` semantics, returning `String` or `Option<String>`/`Result` as documented in `API_SURFACE.md` — for golden tests pick `-> String` returning `""` on marshal error if Go returns `(string, bool)` — read `tools/golden/src/translate_golden_test.go` to match each record's exact `want` shape!).
- `normalize_thinking_model_name(s: &str) -> String` and the exact low-budget helper called by `low_budget` rows in `translate__model_thinking.jsonl` (read `tools/golden/src/translate_golden_test.go` to see which Go function `low_budget` calls and its return tuple `(budget, ok)` -> Rust `pub fn <snake_case>(...) -> (i64, bool)` or documented exact signature; document in `tests/API_SURFACE.md`).
Also re-export them and private helpers needed by Go's 137 package-internal tests in `#[doc(hidden)] pub mod test_internals` in `src/lib.rs`, and list every item with its exact Rust signature in `crates/translate/tests/API_SURFACE.md` (per `docs/PORTING_GUIDE.md` §8) so parallel test workers do not have to guess signatures.

## Translate-specific verification notes

- Golden suites at workspace root `golden/`: write ONE test function per suite in `crates/translate/tests/golden_translate.rs` (or `tests/golden_translate/` subdirectory module with ONE `tests/golden_translate.rs` entry target so it is a single integration target `golden_translate`) with EXACT names:
  `golden_translate_tool_registry`, `golden_translate_responses_to_anthropic`, `golden_translate_anthropic_to_responses_object`, `golden_translate_off_to_low`, `golden_translate_thinking_stripper`, `golden_translate_dsml`, `golden_translate_search_envelope`, `golden_translate_model_thinking`, `golden_translate_misc_pure`, `golden_translate_stream_traces`.
  All base64 fields use standard base64 with padding (`base64::engine::general_purpose::STANDARD` with `base64::Engine` in scope; `testkit::b64_decode` / `testkit::b64_encode` / `testkit::read_golden_jsonl(suite_stem)` are available in dev-deps). Decoded JSON inputs in Go generators used `json.Unmarshal` into `map[string]interface{}` (float64 numbers): parse with `p429_jsonutil::parse_go_value(&bytes)` (exact Go `float64` + string unquoting semantics, returns `None` on invalid JSON or `Value::Null` on `null` — treat `None` or non-object as empty map `Map::new()` where Go `var m map[string]interface{}` became nil map!) rather than plain `serde_json` when comparing map/string semantics. `tTry` recorded ZERO `__panic__` rows across all 10 suites (verified by parent), so assert `want.get("__panic__").is_none()` and never ignore `want`.
  JSON semantic comparison helper for `want` maps: write `fn json_eq_go(a: &Value, b: &Value) -> bool` comparing numbers by `as_f64()` equality (`100` == `100.0` since Go decodes/marshals float64), objects by key set + recursive value equality, arrays in order, strings exact, null exact. Compare EXACT strings byte-for-byte where fields are strings (`*_b64` decoded bytes, `err` strings, `out_b64` bytes, `body_b64` bytes, `env` strings).

  **Suite-by-suite verified input keys, Go calls, and `want` shapes** (verified directly against committed `.jsonl` files AND `tools/golden/src/translate_golden_test.go` + `translate_streams_golden_test.go` — follow these EXACTLY, the old arena prose had wrong key names):

  1. `translate__tool_registry.jsonl` — **92 rows**. Row keys: `in_b64`, `want`.
     - Input: `body` = `parse_go_value(in_b64)` object map (Go unmarshaled into `map[string]interface{}`).
     - Go call: `tools := responsesTools(body)` (port as `pub fn responses_tools(body: &Map) -> Vec<Value>` — top-level `tools` + `additional_tools` items' inner `tools`, deduped first-seen by tool name per Go `responsesTools` — read Go source to confirm exact dedupe rule) and `reg := buildToolRegistry(tools)` (`ToolRegistry`), `responsesHasWebSearch(body)`.
     - `want` keys:
       - `collected_tools`: **`null` (41 rows) when `tools` is nil/empty**, else JSON array of tool objects (never `[]` in golden!). Assert `if tools.is_empty() { assert!(w["collected_tools"].is_null()) } else { assert!(json_eq_go(&json!(tools), &w["collected_tools"])) }`.
       - `reg` (`tReg(reg)` shape — read `translate_golden_test.go:49-65`): object `{"specs": {...}, "ns_index": {...}, "tools": [...]}` where:
         - `specs` is map `chat_name -> {"kind": <i32>, "name": ..., "namespace": ...}` (only those 3 keys — `kind` from Go `toolKind` iota: read `responses_tools.go` `type toolKind int` constants and put `#[repr(i32)]` discriminants matching them on `ToolKind`!),
         - `ns_index` is map string->string (`{}` when empty, never `null`),
         - `tools` is array (`[]` when empty, never `null` — `tReg` converts nil to `[]`).
         Build this exact JSON shape in your test from `ToolRegistry` (expose fields/accessors so the test can read specs, namespace index, and original `tools` list — e.g. `pub fn golden_reg_json(reg: &ToolRegistry) -> Value` or fields on `ToolRegistry` in `test_internals`) and assert `json_eq_go(&built, &w["reg"])`.
       - `has_web_search`: bool (`responses_has_web_search(&body)`).

  2. `translate__responses_to_anthropic.jsonl` — **4,248 rows**. Row keys: `in_b64`, `combo` (int 0..7), `want`.
     - Combos (exact table at `tools/golden/src/translate_golden_test.go:137-146`, verify from file): index -> `(think_style, none2_low, allow_no_think, keep_mid_dev)`:
       `0: ("", false, true, false)`, `1: ("", false, true, true)`, `2: ("", true, true, false)`, `3: ("", true, false, false)`, `4: ("adaptive", false, true, false)`, `5: ("adaptive", true, true, true)`, `6: ("budget", false, true, false)`, `7: ("budget", true, false, true)`.
     - Call `responses_to_anthropic_triple(&body, None, None, think_style, none2low, allow_no_think, keep_mid_dev)`.
     - `want` keys: `out` (object on success, `null` on error — compare via `json_eq_go`), `reg` (`tReg` shape on success, `null` on error — compare via same `tReg` builder, or `null` when error), `n2l` (int 0/1/2 -> compare `n2l_mode as i32` / `to_i32()`), `err` (string: `""` on `Ok`, exact `err.to_string()` on `Err` — compare `want["err"].as_str()` with `""` on Ok or `e.to_string().as_str()` on Err; do NOT require exact `err` formatting from `thiserror` wrappers like `TranslateError` Display if it prefixes text — ensure `TranslateError::InvalidRequest(msg)` has `#[error("{0}")]` Display so `e.to_string()` is EXACT `msg` with no prefix!).
     - Also build a canonical `t_reg_json(&ToolRegistry)` shared helper (in `test_internals` or `tests/golden_translate.rs`) used by suites 1 and 2.

  3. `translate__anthropic_to_responses_object.jsonl` — **132 rows**. Row keys: `msg_b64`, `model`, `strip_thinking`, `want`.
     - `msg` = `parse_go_value(b64(msg_b64))` object; `reg = ToolRegistry::default()` (Go `buildToolRegistry(nil)`).
     - Call `anthropic_to_responses_object(&msg, row["model"].as_str().unwrap(), &reg, None, row["strip_thinking"].as_bool().unwrap())` (signature required public: `pub fn anthropic_to_responses_object(msg: &Map, model: &str, reg: &ToolRegistry, triple: Option<&SearchTriple>, strip_thinking: bool) -> Map` — verify against Go `anthropicToResponsesObject` parameter list in `responses_stream.go` and keep these 5 parameters).
     - `want` is the output JSON object itself (NOT wrapped in `want.out`) — compare `Value::Object(out)` with `want` via `json_eq_go`.

  4. `translate__off_to_low.jsonl` — **3,648 rows**. Row keys: `in_b64`, `eff_model`, `think_style`, `want`.
     - Call `maybe_upgrade_off_to_low(&input_bytes, eff_model, think_style)` -> `(new_body: Vec<u8>, upgraded: bool, abandoned: bool)`.
     - `want` keys: `out_b64` (compare `b64_encode(&new_body)` == `want.out_b64` string), `upgraded` (bool), `abandoned` (bool). Assert all 3 on all 3,648 rows.

  5. `translate__thinking_stripper.jsonl` — **303 rows** — TWO row shapes (discriminate by presence of `"body_b64"` vs `"corpus_sample"`!):
     - Shape A (`body_b64` key present, 30 rows): row keys `body_b64`, `ct`, `chunk_size` (1, 3, 17, 64, 100000), `want`. Create `let mut s = ThinkingStripper::new(row["ct"].as_str().unwrap())`; slice raw bytes `b = b64_decode(row["body_b64"])` into chunks of `chunk_size` bytes (byte slices `&b[i..end]`, never char boundaries), call `s.feed(chunk)` pushing each returned `Vec<u8>`'s base64 string into `emitted_b64` array AND accumulating into `all: Vec<u8>`; then `let fl = s.flush();` -> `want` has:
       - `emitted_b64`: array of base64 strings, one per `feed` call (including `""` for empty returns — length MUST equal number of chunks `ceil(b.len() / chunk_size)`!), compare each exact string,
       - `flush_b64`: base64 string of `fl`, exact,
       - `all_out_b64`: base64 of `all + fl` concatenated, exact.
     - Shape B (`corpus_sample` key present, 273 rows): row keys `corpus_sample` (plain string, NOT base64!), `ct` (`"text/event-stream"`), `chunk_size` (5), `want` = `{"all_out_b64": ...}` ONLY (no `emitted_b64`/`flush_b64` keys — do not index them!). Build `b = format!("{}

", row["corpus_sample"].as_str().unwrap()).into_bytes()` (append `"

"` per generator line 307!), feed in 5-byte chunks into `ThinkingStripper::new("text/event-stream")`, append `s.flush()`, assert `b64_encode(&all)` == `want["all_out_b64"]`.

  6. `translate__dsml.jsonl` — **149 rows**. Row keys: `in_b64` (UTF-8 text bytes), `want`.
     - `text = String::from_utf8(b64_decode(row["in_b64"])).unwrap()`.
     - Event JSON mapper `dsml_ev_json(e: &DsmlEvent) -> Value`: `{"kind": (0 for DsmlEventKind::Text, 1 for DsmlEventKind::Call), "text": e.text, "call_name": e.call.name ("" for Text), "call_args": Value::Null for Text (verified: all kind=0 have null) and Value::Object(e.call.args.clone()) for Call (verified: all kind=1 non-null)}`.
     - `want["split"]`: array from `split_dsml_text(&text)` mapped via `dsml_ev_json` — compare with `json_eq_go` against `want["split"]`.
     - `want["stream"]`: object with EXACT keys `"1"`, `"4"`, `"32"` (`tRun` uses `[]int{1,4,32}` — not `"1","4","32"` from anything else): for each step in `[1usize, 4, 32]`, collect `let chars: Vec<char> = text.chars().collect()`, feed chunks of `step` chars (Rust `.chars()` equals Go `[]rune(text)` — note Go `[]rune` vs UTF-16 surrogate pairs: Go runes == Rust `char` Unicode scalar values, except Go replaces invalid UTF-8 with U+FFFD and Rust input is valid UTF-8 — exact match) into `DsmlScanner::new()` (`sc.feed(&chunk_str)` for each chunk, concatenating returned `Vec<DsmlEvent>`), then append `sc.flush()`, map with `dsml_ev_json`, compare with `want["stream"][step_str]` via `json_eq_go`.

  7. `translate__search_envelope.jsonl` — **160 rows** — TWO row shapes by presence of `"triple_idx"` (verified by Stage A from generator `translate_golden_test.go:354-415` and `.jsonl`: **6 Shape A** (`2 triples x 3 pairs`) + **154 Shape B** = 160, NOT `12 + 148`):
     - Shape A (`triple_idx` present, 6 rows): row keys `triple_idx` (0 or 1), `pair` (`"basic"`/`"empty_query"`/`"same_id"` — 3 pairs so 2 x 3 = 6 Shape A rows), `use` (Map), `res_blk` (Map), `ts` (int64 1700000000), `want`, `strip_body_b64`, `strip_want`. On Shape A, 4 rows have `dec_ok == true` with `dec_ts == 1700000000` and 2 have `dec_ok == false` with `dec_ts == -62135596800` and `dec_t`/`dec_blocks` `null` (`want` values vary — read `want` keys per row as instructed below, never hardcode row indices!).
       - Triples exact (`translate_golden_test.go:336-339`):
         index 0: `SearchTriple::new("https://api.kimi.com/coding/v1", "kimi-k2", "sk-key-alpha")`,
         index 1: `SearchTriple::new("https://ark.cn-beijing.volces.com/api/v3", "glm-4.7", "ark-key-2")`.
       - `env = encode_search_envelope_at(&triple, &use_map, &res_blk, row["ts"].as_i64().unwrap())` -> assert `env == want["env"]` EXACT string (note on `empty_query` `env` is `""`).
       - `dec = decode_search_envelope(&env, triple.mask())` (`SearchTriple::mask()` is `pub` on `p429_pipeline::SearchTriple` — already compiled!):
         - On `Some((dt, blocks, ts_sys))`: assert `want["dec_ok"] == true`, `dt` serialized to `{"u": dt.url, "m": dt.model, "k": dt.key_h}` equals `want["dec_t"]` via `json_eq_go`, `Value::Array(blocks.iter().cloned().map(Value::Object).collect())` equals `want["dec_blocks"]` via `json_eq_go`, and unix seconds of `ts_sys` (`ts_sys.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64`) == `want["dec_ts"].as_i64()`.
         - On `None` (verify ALL `dec_ok == false` rows in golden return `None` — check `want["dec_ok"]` bool on every row!): assert `want["dec_ok"] == false`, `want["dec_t"].is_null()`, `want["dec_blocks"].is_null()` (verified null in golden!), and `want["dec_ts"].as_i64() == Some(-62135596800)` (Go zero `time.Time{}.Unix()` = -62135596800, verified in golden!). Do NOT convert `None` into `0` or empty Vec!
       - Wrong-mask check: `decode_search_envelope(&env, b"wrong-mask-wrong-mask-123456").is_some()` == `want["wrong_mask_ok"]` (`false` on all rows — even when `env == ""` or decode fails, assert `.is_some()` matches `want["wrong_mask_ok"]`).
       - Strip with envelope injected: `sb = b64_decode(row["strip_body_b64"])` -> `let (nb, n, ok) = strip_search_blocks_in_body(&sb);` compare `b64_encode(&nb)` == `strip_want["nb_b64"]`, `n as u64` == `strip_want["n"]`, `ok` == `strip_want["ok"]`.
     - Shape B (`strip_only_body_b64` present, 154 rows): row keys `strip_only_body_b64`, `strip_want` ONLY. `let (nb, n, ok) = strip_search_blocks_in_body(&b64_decode(&row["strip_only_body_b64"]))`; compare against `strip_want` (`nb_b64`, `n`, `ok`) with the exact same checks. (Total 6 + 154 = 160 — Stage A `golden_translate_search_envelope` passes with asserted shape counts 6 and 154.)

  8. `translate__model_thinking.jsonl` — **134 rows** — THREE row shapes by `row["kind"]` string:
     - `"model"`: keys `kind`, `model` (string), `norm`, `adaptive`, `adaptive_default`, `cannot_disable`.
       Call `normalize_thinking_model_name(&row["model"])` -> `row["norm"]`; `uses_adaptive_thinking(&model)` -> `adaptive`; `adaptive_thinking_is_default(&model)` -> `adaptive_default`; `thinking_cannot_be_disabled(&model)` -> `cannot_disable`. (Port private Go `normalizeThinkingModelName` and export as `pub fn normalize_thinking_model_name(s: &str) -> String` — verify exact Go function name & behavior in `responses.go` first!)
     - `"effort"`: keys `kind`, `effort` (string), `budget`, `codex_to_anth`, `explicitly_disabled`.
       `effort_to_thinking_budget(&effort)` -> `budget` (i64); `codex_effort_to_anthropic(&effort)` -> `codex_to_anth` (String); `reasoning_explicitly_disabled(&effort)` -> `explicitly_disabled` (bool).
     - `"low_budget"`: keys `kind`, `max_tokens` (i64: 0, 1, 64, 100, 512, 1023, 1024, 2048, 4096, 8192, 32000), `budget` (i64), `ok` (bool).
       Port private Go `lowThinkingBudget(maxTokens int64) (int64, bool)` (read its exact definition in `internal/translate/` via `git grep "func lowThinkingBudget" HEAD -- internal/translate`) and expose `pub fn low_thinking_budget(max_tokens: i64) -> (i64, bool)`; assert `(b, ok) == (want_budget, want_ok)` on all 11 rows. Total rows across 3 kinds must equal 134.

  9. `translate__misc_pure.jsonl` — **218 rows** — TWO row shapes:
     - Offset rows (`row.get("offset").is_some()`, **13 rows**): row keys `offset` (string), `sec` (i64), `ok` (bool). Call `alpha_utc_offset_seconds(row["offset"].as_str().unwrap())` -> `Option<i64>`: assert `got.is_some()` == `row["ok"]` and when `Some(v)` assert `v == row["sec"]` (when `None` verify `row["sec"] == 0`).
     - String/object rows (`row.get("in_b64").is_some()`, **205 rows**): row keys `in_b64` (base64 of raw string `s`), `want` (map with 12 keys listed below). Decode `let s = String::from_utf8(b64_decode(row["in_b64"].as_str().unwrap())).unwrap();` (`s` IS the raw string input — NOT a JSON-encoded string literal!). Build `m: Option<Map>` = `parse_go_value(s.as_bytes()).and_then(|v| v.as_object().cloned())` (Go `var m map[string]interface{}; json.Unmarshal([]byte(s), &m)` -> nil map on invalid JSON or non-object).
       Compare each of the 12 `want` keys against these EXACT Go function ports (exact function names & signatures below — read each function in `internal/translate` via `git grep` before implementing and document its Rust signature in `API_SURFACE.md`):
       - `want["sanitize_tool_input"]`: Go `sanitizeToolUseInput("fn", m)` — note first arg is the fixed literal tool name `"fn"` and second is map `m` (`Option<&Map>` / nil map -> match Go nil map handling)! Output in `want` can be `null` (e.g. nil map input) or object/string per Go — make Rust function return `Option<Value>` or `Value` matching Go's return type (`map[string]interface{}` -> `Option<Map>` -> serialize `None` as `Value::Null`) and compare via `json_eq_go`.
       - `want["sanitize_tool_input_json"]`: Go `sanitizeToolUseInputJSON("fn", s)` — returns string (compare exact string!).
       - `want["canonicalize_args"]`: Go `canonicalizeToolArguments(s)` — returns string (compare exact string!).
       - `want["custom_tool_input"]`: Go `customToolInputFromArguments(s)` — returns string (compare exact string!).
       - `want["strip_kimi_preamble"]`: Go `stripKimiSearchPreamble(s)` — returns string (compare exact string!).
       - `want["strip_search_echo"]`: Go `stripSearchQueryEcho(s)` — returns string (compare exact string!).
       - `want["hold_search_echo"]`: Go `holdSearchQueryEchoText(s)` — returns bool (compare bool!).
       - `want["alpha_html_title"]`: `alpha_html_title(&s)` -> `String` (compare exact string).
       - `want["alpha_html_text"]`: `alpha_html_to_text(&s)` -> `String` (compare exact string).
       - `want["alpha_snip"]`: `alpha_find_snippets(&s, "rust")` -> `String` (compare exact string; note default text `"No match for \"rust\"."` in sample!).
       - `want["alpha_snip_ci"]`: `alpha_find_snippets(&s, "(?i)rust")` -> `String` (compare exact string — implement regex support for `(?i)` via `regex` crate like Go `regexp`!).
       - `want["canonical_json"]`: `canonical_json(&m)` for `Option<&Map>` where `None` (nil Go map) -> `"null"` (`canonicalJSON(m)` does `json.Marshal(m)` on `m` then `string(b)` — for nil map Go `json.Marshal` produces `"null"`!). Rust `pub fn canonical_json(m: Option<&Map>) -> String` (or `&Map` taking `&Map` — then in test when `m` is `None` pass `""`/use `canonical_json_opt` — simplest: expose `pub fn canonical_json(m: Option<&Map>) -> String` returning `String` = `String::from_utf8(to_go_vec(&val_or_null, false)).unwrap_or_default()` where `val_or_null` is `Value::Object(m.clone())` if `Some` else `Value::Null` — check Go `canonicalJSON` actual code in `responses_tools.go` first! Go `canonicalJSON` might take `interface{}` or `map[string]interface{}` — read Go source and match!). Compare exact string with `want["canonical_json"]`.
       Verify row count breakdown 13 + 205 = 218 in test (`assert_eq!(offsets_seen, 13); assert_eq!(str_rows_seen, 205);`).

  10. `translate__stream_traces.jsonl` — **436 rows**. Row `want` ALWAYS has keys `status` (int), `headers` (object mapping header name -> array of strings, e.g. `{"Content-Type": ["text/event-stream"]}`), `body_b64` (string).
      - Stream rows (`row.get("stream").is_some()`): keys `writer` (`"responses"` or `"chat"`), `stream` (one of `"all_blocks"`, `"chat_test"`, `"interrupted"`, `"dsml_text"`, `"dsml_prose_mix"`, `"empty_search_tri"`, `"streamed_search"`), `model` (`"gpt-5-codex"` or `"grok-4.6"`), `chunk_size` (-1, 1, 37), `strip_thinking` (bool), `client_stream` (bool), and for `writer == "chat"` `include_usage` (bool — present on all chat stream rows, including strip=true client_stream=true rows per generator `if !stripThink || clientStream`).
      - Buffered rows (`row.get("buf_case").is_some()`): keys `writer` (`"responses"` or `"chat"`), `buf_case` (0..3), `ct`, `upstream_status` (200, 200, 400, 429), `client_stream` (bool), `body_in_b64`, `want`. Note generator uses `"gpt-5-codex"` model for responses `buf_case` and `"grok-4.6"` model with `include_usage = true` for chat `buf_case` (read `translate_streams_golden_test.go:181-195` — hardcoded in generator, NOT fields on the row!). Feed body bytes all at once (`tw.write(&body_bytes)` once), then `tw.finish()` — do NOT chunk `buf_case` rows (generator does a single `tw.Write([]byte(bc.body))`).
      - Exact setup order mirroring Go generator (`translate_streams_golden_test.go:73-98` and `181-195` — port this order faithfully):
        - Responses stream: `let mut tw = TranslatingWriter::new(client_stream, &model, Some(reg.clone()))` where `reg = build_tool_registry(tools_for_reg)` (`tools_for_reg` is the exact 3-tool array at `translate_streams_golden_test.go:52-56`: function `get_weather` with `parameters: {"type":"object"}`, namespace `ns` with `tools: [{"type":"function","name":"doit"}]`, custom `apply_patch` — read exact lines 52-56 and construct via `serde_json::json!` so `reg` is identical!). Then `tw.set_strip_thinking(strip_thinking)` (sets `tw.strip_thinking`); ALSO set `conv.strip_thinking = strip_thinking` via a public `set_conv_strip_thinking(&mut self, v: bool)` method you add to `TranslatingWriter` and `ChatTranslatingWriter` (`tw.conv.stripThinking = stripThink` is set separately in Go generator — expose `pub fn set_conv_strip_thinking(&mut self, v: bool)` on both writers and also export in `test_internals` if separate!). Set headers/status: `tw.headers_mut().insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("text/event-stream")); tw.set_status(200);` (Go `tw.Header().Set("Content-Type", "text/event-stream")` and `tw.WriteHeader(200)` — note `set_status` only sets `self.status` and must NOT clear `headers_mut()` headers!). Feed chunks: if `chunk_size <= 0` single `tw.write(&body_bytes)` else byte-slice chunks of `chunk_size` (`let end = (i + cs).min(body_bytes.len()); tw.write(&body_bytes[i..end]); i = end;`). Then `tw.finish()`.
        - Chat stream: `let mut tw = ChatTranslatingWriter::new(client_stream, include_usage, &model);` then ONLY `tw.set_conv_strip_thinking(strip_thinking)` (Go generator `chat` branch sets `tw.conv.stripThinking = stripThink` and does NOT set `tw.stripThinking` — `tw.set_strip_thinking` sets `tw.strip_thinking` per `06-translate.md` line 113 — read Go `chat_stream.go` to see which of `tw.stripThinking` vs `tw.conv.stripThinking` is used in chat and match generator exactly by calling `tw.set_conv_strip_thinking(strip_thinking)` and NOT `tw.set_strip_thinking`!). Then `headers_mut().insert("Content-Type", "text/event-stream")`, `set_status(200)`, feed chunks, `finish()`.
        - `buf_case` responses: `TranslatingWriter::new(client_stream, "gpt-5-codex", Some(reg.clone()))`, `headers_mut().insert("Content-Type", ct)`, `set_status(upstream_status)`, `tw.write(&b64_decode(&row["body_in_b64"]))`, `tw.finish()` (note `tw.headers_mut()` set `ct` — Go `tw.Header().Set("Content-Type", bc.ct)` then `tw.WriteHeader(bc.code)` sets header AND status; verify `write`/`finish` overwrites `sink` Content-Type via `writeDstHeader` identically to Go!). Also for `tw.write`: remember `BufferSink` on `tw.sink()` is separate from `tw.headers_mut()` — read Go `translatingWriter` `writeDstHeader` (`responses_stream.go`) and ensure `tw` writes final headers+status+body into `self.sink` (`headers_mut()` returns mutable ref to `tw`'s upstream-mirror header map OR `sink` header map? In Go `tw.Header()` returns `tw.header` (upstream headers map) and `writeDstHeader` writes to `tw.dst` (`w` = outer `rec` in Go!). In Rust `sink()` is `tw.dst` (`BufferSink`), and `tw` writes final `status` and `Content-Type` (and any headers Go `writeDstHeader` copies) into `self.sink` via `self.sink.write_head(status)` after setting `sink` headers — check `BufferSink` in `pipeline`: `ByteSink for BufferSink` `set_header` writes `self.headers` and `write_head` sets `status`/`wrote_head` (first write wins)! Read `pipeline::BufferSink` — use `self.sink.set_header(...)` and `ByteSink::write_head(&mut self.sink, status)` and `ByteSink::write(&mut self.sink, bytes)` inside `tw` so `tw.sink()` after `finish()` holds the EXACT final client-visible status, headers, and body! Verify `sink.status` and `sink.body` and `sink.header("content-type")` match `want`.)
        - Exact `writeDstHeader` in Go (`responses_stream.go:830-838` and `chat_stream.go:503-511` — identical in both!):
          ```rust
          self.sink.set_header("Content-Type", content_type);
          if content_type.starts_with("text/event-stream") {
              self.sink.set_header("Cache-Control", "no-cache");
              self.sink.set_header("Connection", "keep-alive");
          }
          ByteSink::write_head(&mut self.sink, status); // or self.sink.write_head(status) via ByteSink trait
          ```
          And `set_status(status)` sets ONLY `self.status = status` (Go `tw.WriteHeader(status)` sets `tw.status = status` — verify Go `translatingWriter.WriteHeader` and `chatTranslatingWriter.WriteHeader` `chat_stream.go:501` `func (tw *chatTranslatingWriter) WriteHeader(status int) { tw.status = status }` — it does NOT write to `dst` until `writeDstHeader`!). Never clear `tw.headers_mut()` headers in `set_status`.
        - Assertions per row (parent verified `want["headers"]` contains keys from `{"Cache-Control", "Connection", "Content-Type"}` — ONLY those 3):
          1. `tw.sink().status` (as u64) == `want["status"].as_u64()`;
          2. For every `(hk, hvals)` in `want["headers"]` object: `tw.sink().header(hk).as_deref()` == `Some(hvals[0].as_str().unwrap())` (case-insensitive header lookup works in `http::HeaderMap`);
          3. Negative header checks (pair with positives!): for each of `["Content-Type", "Cache-Control", "Connection"]` NOT present in `want["headers"]` (keyed case-insensitively), assert `tw.sink().header(k).is_none()`;
          4. `b64_encode(&tw.sink().body)` == `want["body_b64"]` EXACT byte string. Do NOT call `take_pending_bytes()` in golden test so `sink.body` accumulates the complete output (note `take_pending_bytes` drains/writes out of `sink` — if you implement `take_pending_bytes` to return `std::mem::take(&mut self.sink.body)` then not calling it keeps all bytes in `sink.body`; ensure `take_pending_bytes` does exactly that drain so async pump sends each produced byte once and never duplicates `sink.body`).

- Also port all 137 top-level Go tests in `internal/translate` (plus every `go_subtest` in `tools/coverage/manifest.json` `go_subtests` arrays into `subtest_map`) in `crates/translate/src/**` unit tests (`#[cfg(test)] mod tests` so private helpers are testable exactly like Go's package-internal tests) and/or `crates/translate/tests/*.rs`. Keep test function names matching Go test names converted to snake_case or keep `TestXxx` PascalCase? Use `snake_case` function names that preserve the exact Go test stem so mapping is obvious, e.g. `fn test_responses_to_anthropic_basic()` or `fn test_responses_to_anthropic_basic()` — Two-stage execution per `docs/PORTING_GUIDE.md` §8 and `docs/TEST_FANOUT_RECIPE.md`: the `src/` owner writes production code, `test_internals` re-exports in `src/lib.rs`, `tests/support/mod.rs` (+ any `tests/fixtures/mod.rs`), `tests/golden_translate.rs` (all 10 golden suites named `golden_translate_<stem>`: `golden_translate_tool_registry`, `golden_translate_responses_to_anthropic`, `golden_translate_anthropic_to_responses_object`, `golden_translate_off_to_low`, `golden_translate_thinking_stripper`, `golden_translate_dsml`, `golden_translate_search_envelope`, `golden_translate_model_thinking`, `golden_translate_misc_pure`, `golden_translate_stream_traces`), `tests/support_smoke.rs`, and `tests/API_SURFACE.md`. Parallel test workers then write `crates/translate/tests/{t_core,t_tools,t_adaptive,t_streams,t_search}.rs` and fragments `tools/coverage/maps/translate_<group>.json` per `tools/coverage/plan/translate_groups.json` and `tools/coverage/plan/ownership.json` (never write `maps/translate.json` — `merge_maps.py` rejects unregistered fragment filenames!). Endpoint IDs `POST /v1/responses`, `/responses`, `/v1/chat/completions`, `/chat/completions` belong to `translate_t_core.json`; `POST /v1/alpha/search`, `/alpha/search` belong to `translate_t_search.json`. Golden test names (`golden_translate_*`) are listed by the parent in `rust_tests` of the corresponding group fragment entries (or parent merges them after all groups verify).
- `internal/translate` tests NEVER depend on `recorder` or `proxy`. Tests in `internal/translate` that call `next` mocks implement `next: NextHandler` closures returning canned `ProxyResponse` objects. Check `internal/translate/testhelpers_test.go` for `run...` harness helpers Go tests use and port them into `crates/translate` test support (`#[cfg(test)] pub(crate) mod test_support` in `src/` or `tests/support/mod.rs`).


## Translate <-> Proxy handoff (binding — replaces Go `context.WithValue` keys and `http.ResponseWriter` type assertions; verified from full Go reads)

In Go `serveResponses` / `serveChatCompletions` wrap the client writer `w` in `tw` and call `next(tw, r2)`; main `handler` / `forward` then read `r.Context()` values AND call `w.(interface{...})` methods on `tw` during `next` execution. In Rust `NextHandler` is `Fn(ProxyRequest) -> SharedFut<Result<ProxyResponse, ProxyError>>`, so `ProxyRequest.meta` carries the Go `ctx` values and `meta.ctrl: Option<Arc<ResponseControl>>` (defined in `crates/pipeline/src/lib.rs`, already compiled) carries the Go `w` interface hooks. `main_pipeline` in `proxy` always forwards UPSTREAM response bytes in `ProxyResponse.body` (it never constructs `TranslatingWriter` itself); `translate`'s outer handlers own `tw` and convert `upstream` body bytes into client-protocol bytes.

### A. What `translate` builds for `r2` (inner `ProxyRequest` passed to `next`)

- `meta` starts from `RequestMeta { cancel: outer_req.meta.cancel.clone(), alpha_search: outer_req.meta.alpha_search, ..Default::default() }`, then per branch:
1. **Responses native passthrough (`match_passthrough_responses_route(cfg, orig_model).is_some()`)**:
   - `r2 = req.internal_child("/v1/responses", raw.clone(), req.headers.clone(), meta_pt)` where `meta_pt.translated = TranslatedKind::ResponsesRaw`, `meta_pt.conv_id = conv_id` (`body["prompt_cache_key"]` string if non-empty else `body["client_metadata"]["thread_id"]` string if non-empty else `""` — Go `responses.go:311-317`), `meta_pt.think = responses_think_mode(&body)` (Go `responsesThinkMode` — port it as pub helper in `test_internals`; reads `reasoning.effort` string), `meta_pt.ctrl = None`, `meta_pt.req_down = None`, `meta_pt.n2l = N2LMode::None`, `meta_pt.search_replay = None`.
   - `return next(r2).await.map(|r| r.map(ProxyResponse::into_axum))` (or return `ProxyResponse` directly from internal `serve_responses` helper) — NO `tw` created (`responses.go:329-340`).
2. **Responses translation branch**:
   - `think_style` / `off2_low` (`responses.go:345-368`): from `p429_config::match_route_rule(cfg, orig_model)` -> `think_style = effective_route_thinking(cfg, rr)`, `off2_low = effective_convert_off2_low(cfg, rr.convert_off2low, rr.presence.written("convertOff2Low", rr.convert_off2low != ""), rr.no_lazy_apply)`; if `cfg.search_fallback` has non-empty `url` AND `effective_route_no_search(cfg, rr)` AND `responses_has_web_search(&body)` AND `!responses_fast_route_takes(cfg, orig_model)` -> `think_style = effective_fallback_thinking(cfg, sf)`. If `orig_model == "fast_route" && cfg.fast_route.is_some()` -> override `off2_low` from `fast_route`. (Exact `p429_config` function names: check `config` crate's actual exported names in `03-config.md` and `crates/config/src/lib.rs` once Wave 1 config lands — if a config function is a method on `ConfigState` or takes `Config` differently, read `crates/config/src/lib.rs` when compiling and adapt at call sites, recording exact mapping in `API_SURFACE.md`.)
   - `anth, reg, n2l = responses_to_anthropic_triple(&body, req_triple, Some(&mut replay), &think_style, off2_low == "translate" || off2_low == "all", allow_no_think_block4_anthropic(cfg), cfg.keep_mid_conversation_developer)?` where `req_triple = match_search_triple_for_request(cfg, orig_model, req.header("authorization"), fast_model)` (`predictSearchTriple` — read Go `predictSearchTriple` signature in `responses.go` and port it under name `match_search_triple_for_request` per line 67 of this contract, verifying its exact inputs match `predictSearchTriple`); `replay = SearchReplayCtx { conv_id: conv_id.clone(), proactive_cutoff: 0, restored: Vec::new() }` (plus initial cutoff/watermark logic Go `serveResponses` puts into `SearchReplayCtx` — read `responses.go:343-380` for how `replay.ProactiveCutoff` is initialized from `SearchCutoffFor` / watermark stripping! Port it faithfully, do not leave `proactive_cutoff` 0 if Go sets it there).
   - On `Err(e)`: return `write_responses_error(400, "invalid_request_error", &e.to_string())` (exact Go `writeResponsesError` JSON body + `Content-Type: application/json` + status — NO `; charset=utf-8`, no `nosniff` — `pipeline::write_responses_error` already matches this exact format!).
   - `anth.insert("stream", true)` always; if `fast_route.url != "" && fast_route.model != "" && orig_model == "fast_route"` -> `anth.insert("speed", "fast")`.
   - `new_body = to_go_json_vec(&Value::Object(anth))` (Go `json.Marshal`).
   - Inner `meta` for `r2` to `/v1/messages`:
     `translated = TranslatedKind::Responses`, `conv_id = conv_id` (String, `""` allowed), `n2l = n2l` (`N2LMode`), `req_down = Some(Bytes::from(raw.clone()))`, `search_replay = Some(replay)`, `alpha_search = outer_req.meta.alpha_search` (CRITICAL: propagates Go `CtxKeyAlphaSearch` inherited via `r.Clone(r.Context())` from `alpha`), `cancel = outer_req.meta.cancel.clone()`, `ctrl = Some(Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate)))`, `think = String::new()` (Go translation branch does NOT set `CtxKeyThink`; main handler extracts `Think` from translated Anthropic body after rewrites).
   - Inner `r2` headers: BRAND NEW `HeaderMap` (never copy Codex OpenAI headers like `chatgpt-account-id` / `openai-*`!): `Content-Type: application/json`, `Anthropic-Version: 2023-06-01`, plus `Authorization` and `X-Api-Key` copied from `req.headers` ONLY when non-empty (`responses.go:407-418`).
3. **Chat Completions lane (`chat_completions_handler` / `serve_chat_completions`)** (`chat.go:28-120`):
   - Entry guards identical order: `!is_local_remote(&req.remote_addr)` -> `http_plain_error(403, "forbidden (local only)")`; `HEAD` -> `ProxyResponse::empty(200)`; non-POST -> `write_chat_error(405, "invalid_request_error", "only POST is supported")` (`chat.go:36` — OpenAI JSON error body, NOT plain text!).
   - Invalid JSON (`parse_go_value` fails or non-object non-null) -> `write_chat_error(400, "invalid_request_error", &format!("invalid JSON: {go_err}"))` (match Go error strings asserted by `chat_test.go`; `null` unmarshals to empty map like Go `json.Unmarshal` into map).
   - `client_stream = body["stream"] == true` bool; `include_usage` = `body["stream_options"]["include_usage"]` bool (default `false` in Go `chat.go:50-53` — note `06-translate.md` `ChatTranslatingWriter::new(client_stream, include_usage, model)` takes `include_usage` bool; golden stream rows default `true` per golden note, handler passes parsed `include_usage`!).
   - `think_style` / `off2_low` from `match_route_rule` + `fast_route` override ONLY (NO `search_fallback` thinking override on chat lane — `chat.go:63-74` lacks it); `chat_body = chat_to_responses(&body)`; `responses_to_anthropic_triple(&chat_body, None, None, ...)` (`req_triple` = None, `replay` = None — `chat.go:81`); `anth["stream"] = true` + `fast_route` `"speed": "fast"`.
   - Inner `r2` to `/v1/messages` headers: ONLY `Content-Type: application/json`, `Anthropic-Version: 2023-06-01`, plus non-empty `Authorization` and `X-Api-Key` (fresh HeaderMap).
   - Inner `meta`: `translated = TranslatedKind::Chat`, `n2l = n2l`, `req_down = Some(raw)`, `ctrl = Some(Arc::new(ResponseControl::new(WriterKind::ChatTranslate)))`, `conv_id = ""` (Go `chat.go:94-102` does NOT set `CtxKeyConvID`!), `search_replay = None`, `alpha_search = outer_req.meta.alpha_search` (`false` normally), `think = ""`.
   - `chat_tw = ChatTranslatingWriter::new(client_stream, include_usage, &orig_model)`, `chat_tw.set_strip_thinking(n2l == N2LMode::Stealth)`, `chat_tw.set_ctrl(ctrl.clone())` (add `pub fn set_ctrl(&mut self, ctrl: Arc<ResponseControl>)` to `ChatTranslatingWriter` or pump-sync `ctrl.down_tap()` into `chat_tw.set_down_tap(tap)` whenever `!Arc::ptr_eq` against last synced tap — implement `set_ctrl` on both writers so pump sync is uniform).
   - Return side of chat lane: `ChatTranslatingWriter` converts Anthropic SSE/JSON into OpenAI Chat chunks (`data: {...}

` + `data: [DONE]

` in stream mode; single `application/json` chat completion object in non-stream mode — port `chat_stream.go` `finish`/`finishBuffered` exactly).

### B. `responses_handler` non-POST and invalid-JSON shapes (exact Go strings — `responses.go:279-297`)

- `!is_local_remote(&req.remote_addr)` -> `http_plain_error(403, "forbidden (local only)")`.
- `HEAD` -> `ProxyResponse::empty(200)`.
- `r.method != POST` -> `write_responses_error(405, "invalid_request_error", "only POST is supported")` (`responses.go:283` — JSON body `{"error":{"message":"only POST is supported","type":"invalid_request_error"}}
`, `Content-Type: application/json`).
- Invalid JSON -> `write_responses_error(400, "invalid_request_error", &format!("invalid JSON: {err}"))` (`responses.go:297`) where for non-object non-null JSON Go emits e.g. `json: cannot unmarshal array into Go value of type map[string]interface {}` (write a small helper in `test_internals` / private `go_unmarshal_map_err` that returns Go's exact type error text for array/string/number/bool into `map[string]interface{}` — `"json: cannot unmarshal array into Go value of type map[string]interface {}"` etc. — and for syntax errors uses the Go scanner error message style from `jsonutil` scanner or matches exact strings asserted in `responses_test.go` — read `responses_test.go` invalid-JSON tests first to see exact asserted strings!). Treat JSON `null` as empty object `{}` (Go `var body map[string]interface{}; json.Unmarshal([]byte("null"), &body)` yields `nil` map without error, so downstream `body["model"]` lookups yield `""` and `responsesToAnthropicTriple` runs on empty map and returns its exact Go error — never reject `null` early as `"invalid JSON"` if Go proceeds to `empty messages` error! Verify with `responses_test.go` / a tiny Go probe in temp dir).

### C. How `proxy` `main_pipeline` uses `RequestMeta` and `ResponseControl` (`ctrl = req.meta.ctrl.clone()`)

Wherever Go `handler.go`/`forward.go` did `r.Context().Value(CtxKeyX)` or `w.(interface{ ... })`:
1. Flight setup (`handler.go:78-147`):
   - `f.inner.translated = req.meta.translated.as_str().to_string()` (when non-empty; `Native` -> leave `""`).
   - If `!req.meta.conv_id.is_empty()` -> `f.inner.conv_id = req.meta.conv_id.clone()`.
   - If `!req.meta.think.is_empty()` -> `f.inner.think = req.meta.think.clone()` (passthrough branch only; later native/lane body rewrite overwrites `f.inner.think` via `extract_think_mode` as Go does).
   - `n2l_mode = req.meta.n2l` (`N2LMode`, replaces `CtxKeyNone2Low` int; `handler.go:94,209,391,578,599,810,816,829` — `N2LMode::None`=0, `Stealth`=1, `TryOn`=2).
   - `downstream_tapped = req.meta.ctrl.as_ref().map_or(false, |c| c.supports_down_tap())` (`forward.go:346` — true for `ResponsesTranslate` and `ChatTranslate`, false otherwise). When true (`handler.go:99`): `ctrl.set_down_tap(arc_flight_as_flight_tap.clone())` where `Arc<Flight>` implements `FlightTap` (via `recorder`).
   - If `let Some(sr) = &req.meta.search_replay` (`handler.go:105`): store `sr.clone()` into `f.inner.search_replay` (or `Option<Arc<SearchReplayCtx>>` — `07-recorder.md` field is `Option<SearchReplayCtx>` so store `sr.clone()` and read from snapshot when needed); if `sr.proactive_cutoff > 0` -> `f.search_stripped.store(sr.proactive_cutoff as i32, Ordering::SeqCst)` and log `"[strip] #<id> conversation watermark stripped <n> replayed search blocks"`.
   - `req.meta.req_down` (`handler.go:141`): if `Some(b)` and `!b.is_empty()` -> `f.set_req_down(b)` and `client_body = b` (also sets `down_body = None` like Go else-branch difference); else `down_body = entry_body` and `client_body = entry_body`. `client_body` feeds `is_compaction_request(client_body)` and `is_title_refresh_request(client_body)` and `is_standalone_search_request(client_body)` exactly as Go `handler.go:149-150,438`.
2. `meta.alpha_search` replaces `CtxKeyAlphaSearch` (`handler.go:437`): `alpha_search = req.meta.alpha_search`. `structural_search = !marker_search && !alpha_search && is_standalone_search_request(&client_body)` — exact `handler.go:436-438`.
3. `ResponseControl` calls (replace every Go writer interface assertion — `ctrl` is `None` on native/passthrough so `if let Some(ctrl) = &req.meta.ctrl` naturally skips native/passthrough like Go's failed type assertion, and `ctrl.supports_resp_hooks()` additionally enforces `ResponsesTranslate`-only for triple/effort/guard so Chat lane never gets Responses hooks!):
   - `handler.go:413` (`compactEffort` pin applied): `ctrl.set_reasoning_effort(&level)` (internally no-op unless `ResponsesTranslate`).
   - `handler.go:448-456` (empty-search guard arm — fires ONCE before forwarding loop, never re-armed per retry): `if search_guard_enabled && ctrl.supports_resp_hooks() { let f_weak = Arc::downgrade(&f); ctrl.arm_search_guard(SEARCH_GUARD_FIXED_TEXT, move |discarded| { if let Some(f) = f_weak.upgrade() { f.with_inner(|i| i.search_guard = true); } /* log via recorder/log::info with human_bytes(discarded) */ }); }` (`SearchGuardCfg.on_hit` is `Fn(usize)` so use interior-mutability mutation on `f` via `with_inner` — never move non-clone lock guards in!).
   - `handler.go:474-478` (search thinking rewrite echo update): if `applied == "off"` -> `ctrl.clear_reasoning_effort()` else `ctrl.set_reasoning_effort(&applied)` (both internally gated by `supports_resp_hooks()`).
   - `handler.go:534-540` (search envelope triple after route settled — exact Go order): `ctrl.set_search_triple(&upstream, &eff_key, &m)` where `eff_key = if !auth_token.is_empty() { auth_token } else { req.header("authorization").to_string() }` and `m = if !target_model.is_empty() { target_model } else { orig_model }`. NOTE parameter order of `set_search_triple` is `(url, api, model)` (matches Go `SetSearchTriple(url, api, model)` at `responses_stream.go:785`), whereas `new_search_triple` / `SearchTriple::new` takes `(url, model, api)` — do not confuse them!
   - `handler.go:834-835` (400 fallback one-shot thinking-off): `ctrl.clear_reasoning_effort()`.
   - `forward.go:256` native empty-search guard (`searchGuardWriter`): ONLY when `f.SearchGuardArmed && f.translated.is_empty() && sse_stream && status == 200` (Go native Anthropic port buffered replacement `synthesizeSearchGuardSSE`) — keep native guard on `proxy` output bytes, never on Responses `tw` lane.
4. `SearchReplay` watermark learning (`handler.go:779-787,893-894`): `proxy` calls `app.translate.learn_search_cutoff(&conv_id, ts)` (reads `sr.restored` oldest `SystemTime` as Go does) and `app.translate.search_cutoff_for(&conv_id)` (`None` == Go zero `time.Time`; read `responses.go:1710-1735` for exact `LearnSearchCutoff` rules on zero `ts` and `""` `convID`).

### D. How `translate` applies `ResponseControl` onto `tw` / `chat_tw` (reliable timing, no races)

Because `next(r2).await` runs `main_pipeline` synchronously to produce `ProxyResponse` head (routing, `compactEffort`, `searchTriple`, initial `arm_search_guard` all run before `main_pipeline` starts forwarding upstream stream bytes), and mid-attempt retries on 400 `thinking` rejection happen inside `main_pipeline` before the winning attempt's `ProxyResponse.body` stream is returned:
- Implement `pub fn sync_from_ctrl(&mut self)` on `TranslatingWriter` (and internal/private or public method on `ChatTranslatingWriter` for tap-only sync) and call it:
  1. Immediately after `next(r2).await` resolves with `Ok(upstream)` (BEFORE creating stream pump or calling `tw.write` on the first upstream byte!). Even in buffered/non-stream mode (`client_stream == false` or non-SSE `upstream`), call `tw.sync_from_ctrl()` before draining `body_stream` into `tw.write` — so search triple and `arm_search_guard` are installed before `finish()` builds the final Responses JSON or guard replacement!
  2. Inside streaming pump loop before every `tw.write(&chunk)` AND once more after `body_stream` EOF immediately before `tw.finish()`.
  3. Also call `tw.set_strip_thinking(n2l == N2LMode::Stealth)` at construction (sets both `tw` flag and `conv` flag per Go `responses.go:425-426`) and `tw.set_reasoning_echo(reasoning_echo)` (`responsesReasoningEcho(body)` — port exact helper).
- `sync_from_ctrl` idempotency (track applied state in `TranslatingWriter` private fields so repeated calls never re-arm or overwrite newer `tw` state unnecessarily):
  - `down_tap`: if `ctrl.down_tap()` is `Some(t)` and last applied tap is not `Arc::ptr_eq(&t)` -> `tw.set_down_tap(t)` and record it. (`tw.set_down_tap` tees every client-bound byte via `tap.append_content_down` — never double-wrap sink; tee at the single `emit` point inside `tw`/`chat_tw` so every client-bound byte is tapped exactly once whether buffered or streaming.)
  - `triple` (Responses `tw` only): if `ctrl.peek_triple()` is `Some((url, api, model))` and differs from `last_applied_triple` -> `tw.set_search_triple(&url, &api, &model)` and store `last_applied_triple`.
  - `reasoning_effort_override` (Responses `tw` only): compare `ctrl.peek_reasoning_effort()` (`Option<Option<String>>`) with `last_applied_effort` (`Option<Option<String>>`, init `None`); when `Some(new)` and `new != last_applied_effort` -> if `Some(l)` call `tw.set_reasoning_effort(&l)` else `tw.clear_reasoning_effort()`; update `last_applied_effort`. Also on initial construction `reasoning_effort` starts unset (`None` override) so `reasoning_echo` from `serve_responses` shows through until `ctrl` overrides it — exact Go semantics!
  - `guard` (Responses `tw` only): if `ctrl.peek_guard()` is `Some(g)` and `!guard_applied_from_ctrl` -> `tw.arm_search_guard(&g.fixed_text, move |d| (g.on_hit)(d))` and set `guard_applied_from_ctrl = true` (armed once per request — Go `ArmSearchGuard` is only called once at `handler.go:451`).
  - For `ChatTranslatingWriter` (`WriterKind::ChatTranslate`): ONLY sync `down_tap` (never touch triple/effort/guard — `chat_stream.go` has none of those methods).
- `ResponseControl` `WriterKind` capability table (already implemented in `crates/pipeline/src/lib.rs`): `Native` and `Capture` support neither tap nor resp hooks; `ChatTranslate` supports `down_tap` only; `ResponsesTranslate` supports both `down_tap` and resp hooks. `proxy` creates `ctrl` with `WriterKind::ResponsesTranslate` when `meta.translated == Responses` and `WriterKind::ChatTranslate` when `meta.translated == Chat` — `translate` outer handlers create them per section A above so `proxy` never needs to construct `ResponseControl` itself.

### E. `alpha` internal capture (replaces Go `alphaCaptureWriter` + `runAlphaModelSearch`, `search_endpoint.go:155-200,573-637`)

- `AlphaSearchHandler` entry guards (`search_endpoint.go:155-180` — NOTE plain `http.Error` here, not JSON!):
  - non-local -> `http_plain_error(403, "forbidden (local only)")`.
  - `HEAD` -> `ProxyResponse::empty(200)`.
  - non-POST -> `http_plain_error(405, "only POST is supported")`.
  - body > `alpha_search_max_body` (exact constant from `search_endpoint.go` — read it) -> `http_plain_error(413, "request body too large")`; read failure -> `http_plain_error(400, "read body failed")`; JSON decode into `alphaSearchRequest` struct (`model`, `input`, `queries`?, `max_output_tokens`? — read exact `type alphaSearchRequest` fields and json tags from `search_endpoint.go`!) error -> `http_plain_error(400, &format!("invalid JSON: {err}"))`; `model.trim().is_empty()` -> `http_plain_error(400, "model is required")`.
- `run_alpha_model_search`: instead of Go's `alphaCaptureWriter` + `serveResponses(next, capture, r2)` recursion with writer pointer, call internal async helper `serve_responses_inner(state.clone(), next.clone(), r2).await -> ProxyResponse` directly:
  - Build `r2` with `method = POST`, `path = "/v1/responses"`, body = synthesized Responses JSON (`"stream": false`, `"instructions": alphaSearchInstructions` exact string from `search_endpoint.go`, `"tools": [{"type":"web_search"}]`, `"input": alpha_search_input(...)`, `model`, optional `max_output_tokens`), `r2.remote_addr = outer_req.remote_addr.clone()`, and `r2.meta` = fresh default meta with `alpha_search = true` and `cancel = outer_req.meta.cancel.clone()` (fresh `ctrl` is created inside `serve_responses_inner` for `/v1/messages` per section A2 — never pass a capture `ResponseControl` that would skip search triple!).
  - Collect `resp.collect(ALPHA_SEARCH_CAPTURE_MAX).await` — on cap overflow return `Err(format!("search response exceeded {ALPHA_SEARCH_CAPTURE_MAX} bytes"))` (verify exact Go `alphaSearchCaptureMax` constant value and exact `alphaCaptureWriter` `Write` behavior from `search_endpoint.go:545-572` — mirror exact limit semantics); on `status != 200` return `Err(format!("HTTP {}: {}", status, alpha_clip(body_str.trim(), 500)))` (exact `alpha_clip` from `search_endpoint.go` — check whether `alpha_clip` takes char count or byte count!); on `status == 200` parse JSON `output` array into `(text_parts.join("\n"), urls)` per `search_endpoint.go:615-636` (`message` -> `content` `output_text`/`text` non-blank items, `web_search_call` -> `action.sources[].url` deduped).
  - **`alpha` branch composition (`search_endpoint.go:67-150` structs + lines 186-231 `AlphaSearchHandler` body — read `search_endpoint.go` lines 67-150 and 234-565 in full before implementing)**:
  - Structs (exact serde tags, `Option`/`Vec` fields): `AlphaSearchRequest { id: String (json "id", default), model: String ("model"), reasoning: serde_json::Value ("reasoning", default Value::Null or raw), input: serde_json::Value ("input" — Go `json.RawMessage`, keep raw `Bytes`/`String` or `serde_json::value::RawValue` / `serde_json::Value` so `alpha_search_input` sees exact raw bytes for string vs array — read `alphaSearchInput` in `search_endpoint.go` to preserve string vs array semantics!), commands: Option<AlphaSearchCommands> ("commands"), max_output_tokens: i64 ("max_output_tokens") }`. Also read `alphaSearchQuery` and `alphaOpenOp`/`alphaClickOp`/`alphaFindOp`/`alphaScreenshotOp`/`alphaFinanceOp`/`alphaWeatherOp`/`alphaSportsOp`/`alphaTimeOp` structs in `search_endpoint.go:76-145` — port ALL their exact `json:` tags and defaults!
  - Flow: `direct, direct_urls = run_alpha_direct_commands(cancel_or_ctx, &req.commands).await` (handles `open`/`find`/`click` literal URL fetch + `time` commands directly; `fetch` uses `alpha_literal_url` check then HTTP GET — read exact HTTP client timeout, redirect policy, max response bytes cap, `User-Agent`, and SSRF/host checks in `search_endpoint.go:260-430` — note tests `search_endpoint_test.go:102` serve local `httptest` URLs and DO succeed on loopback! So `alpha_literal_url` must NOT block loopback — read `alpha_literal_url` in `search_endpoint.go` to port its exact scheme/literal rule!). If `direct != ""` push to `out_parts`; `add_results(direct_urls)`.
  - `queries = alpha_model_queries(&req.commands)` — port `alphaModelQueries` exact command selection/order/dedupe from `search_endpoint.go`. If `!queries.is_empty()`: call `run_alpha_model_search(state, next, outer_req_meta_and_remote, &req, &queries).await` — on `Err(e)` return `http_plain_error(502, &format!("search upstream failed: {e}"))` (`http.Error` body `"search upstream failed: ...\n"` with `text/plain; charset=utf-8` and `X-Content-Type-Options: nosniff`); if `model_out.trim() != ""` push to `out_parts`; `add_results(model_urls)`.
  - Final `output = out_parts.join("\n\n").trim()` — if `output` empty: if `results` non-empty -> `"The search completed; sources:"` + each `\n- <url>`; else -> `http_plain_error(400, "no supported search command in the request")`.
  - Success response: status 200, `Content-Type: application/json` (NO `charset=utf-8` — Go sets `"application/json"` explicitly at `search_endpoint.go:229`!), body = Go `json.NewEncoder(w).Encode` map (`to_go_line` on `{"output": output, "results": [{"type":"text_result","ref_id":u,"url":u}, ...]}` — sorted keys `output` then `results`, trailing `\n`, HTML-escaped!). Also note: `/v1/alpha/search` and `/alpha/search` are mounted ONLY on the Responses listener mux in Go (`responses.go:129-130`), NEVER on main `handler` (`/` main-port tests construct `translate.AlphaSearchHandler(handler)` on their own `httptest` server — in Rust tests call `alpha_search_handler(state, next)` directly via `testkit::call_next_bytes` or mount `responses_router(state, next)`). Also note `results` when empty is Go nil slice `[]alphaSearchResult(nil)` marshaled by `json.Encoder` as `null`? Check `search_endpoint.go:192` `var results []alphaSearchResult` — Go `var results []alphaSearchResult` is a NIL slice, so `json.NewEncoder` marshals `"results":null` when no URLs were added! CRITICAL detail: serialize `"results"` as `Value::Null` when `results.is_empty()` and `Value::Array(...)` otherwise to match Go nil-slice `null` byte-for-byte (`results_test`/`search_endpoint_test.go` will check this!). Verify by reading `search_endpoint_test.go` expected body strings.
  - Expose `alpha_search_handler` as `NextHandler` (and `alpha_model_search` inner helper) matching the `alpha` paths on `responses_router` (`/v1/alpha/search`, `/alpha/search`) and add an axum `alpha_search_router` or route mount helper if `proxy` mounts them on main port — check `proxy` routing of `/v1/alpha/search` (`handler.go` or `main.go` — grep `/alpha/search` in `internal/proxy` to see how main port routes alpha search! If Go main `handler` dispatches `/v1/alpha/search` inside `proxy`, document that in `API_SURFACE.md` for Wave 4!).
## Verified cross-crate Rust signatures (parent-checked against compiled crates after Wave 1 commits — use these exact names)

`p429-config` (`crates/config/src/lib.rs`, `state.rs`, `lazy_apply.rs`, `effective.rs`, `modelmatch.rs`):
- `ConfigState` methods: `current(&self) -> Option<Arc<Config>>`, `store(&self, c: Config)`, `store_arc(&self, c: Arc<Config>)`, `set_current_path(&self, p: impl Into<PathBuf>)` (initial path in `ConfigState::new()` is EMPTY `PathBuf` — set it explicitly or use `TempConfigDir`), `current_config_path(&self) -> PathBuf`, `rename_current_path(&self, old_full: &Path, new_full: &Path) -> bool`, `list_config_files(&self) -> Vec<String>`, `read_program_setting(&self, key: &str) -> String` (reads `<config_dir>/program-settings.txt`), `write_program_setting(&self, key: &str, value: &str) -> Result<(), std::io::Error>` (`value == ""` deletes the key), `config_load_error(&self) -> String`, `set_config_load_error(&self, msg: &str)`, `write_active_config_state(&self, path: &Path)`.
- Free functions (already re-exported at crate root `p429_config::`):
  - `match_route_rule<'a>(c: &'a Config, model: &str) -> Option<&'a RouteRule>` (already skips `is_reserved_route_pattern`), `match_model(pattern: &str, name: &str) -> bool`, `is_reserved_route_pattern(p: &str) -> bool`.
  - `effective_route_no_search(c: Option<&Config>, rr: Option<&RouteRule>) -> bool`
  - `effective_route_thinking(c: Option<&Config>, rr: Option<&RouteRule>) -> String`
  - `effective_convert_off2low(c: Option<&Config>, local: &str, local_written: bool, opt_out: bool) -> String` (name is `off2low`, NOT `off2_low`; `opt_out` is `rr.no_lazy_apply`; `local_written` is `rr.presence.written("convertOff2Low", rr.convert_off2low != "")` — check Go `ConvertOff2Low` tag case in `types.go` for `presence.written` key: `RouteRule` tag is `convertOff2Low` — read `crates/config/src/types.rs` `ConfigPresence` tag strings!)
  - `effective_fallback_thinking(c: Option<&Config>, sf: Option<&SearchRoute>) -> String` (for `cfg.search_fallback` pass `c.search_fallback.as_ref()` since field is `Option<SearchRoute>`; `cfg.fast_route` is `Option<FastRoute>`; `cfg.classifier_route` is `Option<ClassifierRoute>`)
  - `allow_no_think_block4_anthropic(c: Option<&Config>) -> bool`
  - `effective_text_only` does NOT exist at root — text-only helper is `p429_config::effective_route_text_only(c: Option<&Config>, rr: Option<&RouteRule>) -> bool` (in `lazy_apply`).
  - `config::CONFIG_EXAMPLE_BYTES: &[u8]` (constant `&'static [u8]` — read `state.rs` definition to confirm `&'static [u8]` vs `LazyLock<Vec<u8>>`; use `config_example_bytes() -> &'static [u8]` function which is definitely `pub fn`).

`p429-pipeline` (`crates/pipeline/src/lib.rs`):
- `ProxyRequest` fields: `method: Method`, `uri: Uri` (no `.path` String field — call `.path() -> &str` and `.raw_query() -> Option<&str>`), `headers: HeaderMap`, `body: Bytes` (type `bytes::Bytes` — pass `Bytes::from(vec_or_string)` to `internal_child`), `remote_addr: String`, `meta: RequestMeta`.
- `ProxyRequest::new(method: Method, path_and_query: &str, body: impl Into<Bytes>) -> Self` (defaults `remote_addr` to `127.0.0.1:...` local and `meta` default).
- `ProxyRequest::internal_child(&self, path: &str, body: Bytes, headers: HeaderMap, meta: RequestMeta) -> Self` (sets `method = POST` and keeps `self.remote_addr` — override `r2.remote_addr` explicitly if Go sets a different `RemoteAddr`).
- `ProxyRequest::from_axum(req: axum::extract::Request, remote_addr: String, meta: RequestMeta, max_body: usize) -> Result<ProxyRequest, ProxyError>` is **async** (`.await`). In axum handlers get peer from `req.extensions().get::<axum::extract::ConnectInfo<std::net::SocketAddr>>().map(|ci| ci.0.to_string()).unwrap_or_default()`.
- `BufferSink` implements trait `ByteSink` (`p429_pipeline::ByteSink` must be `use`d to call trait methods): `set_header(&mut self, k: &str, v: &str)`, `header(&self, k: &str) -> Option<String>`, `write_head(&mut self, status: u16)` (first-write-wins on `self.status`/`wrote_head` and pushes to `head_writes`), `write(&mut self, data: &[u8]) -> usize`. Fields `headers`, `status`, `wrote_head`, `head_writes`, `body` are `pub`. `BufferSink::into_response(self) -> ProxyResponse` and `to_proxy_response(&self) -> ProxyResponse` construct `ProxyResponse` with `status`, `headers`, `body`.
- `FlightTap` trait (`pipeline`): `fn append_content_down(&self, data: &[u8]); fn refresh_archived_down(&self);` — `p429_recorder::Flight` already implements `FlightTap` (`flight.rs:889`), and `Arc<Flight>` coerces to `Arc<dyn FlightTap>`.

`p429-testkit` (`crates/testkit/src/lib.rs`) exact signatures:
- `local_req(method: &str, path_and_query: &str, body: impl Into<Bytes>) -> axum::extract::Request`, `local_proxy_req(method: &str, path_and_query: &str, body: impl Into<Bytes>) -> ProxyRequest` (check `testkit/src/lib.rs` lines 349-392 for `remote_addr` default), `remote_req(...)` (read signature at `testkit/src/lib.rs:353`).
- `read_golden_jsonl(suite_stem: &str) -> Vec<serde_json::Value>` (takes full stem e.g. `"translate__tool_registry"` or suite name — read `testkit/src/lib.rs:950-975` to confirm exact stem formatting), `b64_decode(&str) -> Vec<u8>`, `b64_encode(&[u8]) -> String`.
