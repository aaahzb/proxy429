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
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum ToolKind { Function, Custom, Namespace, ToolSearch, WebSearch }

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
2. Translation branch builds `r2` to `/v1/messages` with headers `content-type: application/json`, `anthropic-version: 2023-06-01`, plus `authorization`/`x-api-key` copied from client if non-empty; `meta` has `translated = Responses` (or `Chat` for chat lane), `conv_id`, `n2l`, `req_down = Some(raw)`, `search_replay = Some(replay)`, `ctrl = Some(Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate)))` (`WriterKind::ChatTranslate` for chat; `ctrl` `None` for `alphaCapture` model search where `Capture` collects bytes).
3. Await `let upstream = next(r2).await` -> get `(status, headers, body_stream)`. For non-stream or `modeBuffered` (`status != 200` or `!ct.contains("text/event-stream")`), drain `body_stream` in the CURRENT task (`while let Some(c) = stream.next().await { tw.write(&c?); }`), call `tw.finish()`, take `tap = tw.down_tap_handle()` -> `if let Some(t) = tap { t.refresh_archived_down(); }` (tw already teed every byte into `append_content_down`), return `tw.sink()` converted to `ProxyResponse` with exact final `status` and `content-type` (note `BufferSink.status` must be updated to final `write_head` value and `writeDstHeader` sets CT on `sink` headers — when `finishBuffered` writes error via `writeResponsesError` into an inner `BufferSink` or sets status directly: implement `tw` writing error head via `self.write_error_head(status, ct)` so `sink` status/headers are authoritative!). For `modeSSE && client_stream`: spawn pump task, build axum response via `BridgeHandle` (head sent on first `write_dst_header` inside `tw` or synthesized `200 text/event-stream`; pump loop: drain `body_stream` chunks into `tw.write`, after each call send any `take_pending_bytes()` through `tx` and send pending `Head` once if `sink.wrote_head` newly true; on EOF call `tw.finish()`, flush remaining bytes, send `Head` if never sent — covers 502-before-first-event — then `tap.refresh_archived_down()` and drop `tx`). On client disconnect (`tx.send` returns Err) pump aborts, drops upstream body (`up_cancel` inside `next` fires on stream drop), `tap` refresh still runs. Downstream `ProxyResponse` body drop triggers client-disconnect token inside `proxy` (`main_handler`).



## Pure helper functions required public (for golden and integration tests)

All functions exercised by `tools/golden/src/translate_golden_test.go` `translate__misc_pure` and `translate__model_thinking` and `anthropic_to_responses_object` MUST be exported at crate root (`pub` in `src/lib.rs`, matching exact names/signatures readable from `translate_golden_test.go`), not only private module functions:
- `anthropic_to_responses_object(msg: &Map, model: &str, reg: &ToolRegistry, triple: Option<&SearchTriple>, strip_thinking: bool) -> Map` (read Go `anthropicToResponsesObject` signature in `internal/translate/` to confirm exact parameter order/types; document exact signature in `tests/API_SURFACE.md`).
- `sanitize_tool_input`, `sanitize_tool_input_json`, `canonicalize_args`, `custom_tool_input`, `strip_kimi_preamble`, `strip_search_echo`, `hold_search_echo`, `canonical_json` (with `escape_html=false` Go `canonicalJSON` semantics, returning `String` or `Option<String>`/`Result` as documented in `API_SURFACE.md` — for golden tests pick `-> String` returning `""` on marshal error if Go returns `(string, bool)` — read `tools/golden/src/translate_golden_test.go` to match each record's exact `want` shape!).
- `normalize_thinking_model_name(s: &str) -> String` and the exact low-budget helper called by `low_budget` rows in `translate__model_thinking.jsonl` (read `tools/golden/src/translate_golden_test.go` to see which Go function `low_budget` calls and its return tuple `(budget, ok)` -> Rust `pub fn <snake_case>(...) -> (i64, bool)` or documented exact signature; document in `tests/API_SURFACE.md`).
Also re-export them and private helpers needed by Go's 137 package-internal tests in `#[doc(hidden)] pub mod test_internals` in `src/lib.rs`, and list every item with its exact Rust signature in `crates/translate/tests/API_SURFACE.md` (per `docs/PORTING_GUIDE.md` §8) so parallel test workers do not have to guess signatures.

## Translate-specific verification notes

- Golden suites at workspace root `golden/` (base64 fields decode with standard base64 alphabet + padding, `base64::engine::general_purpose::STANDARD`):
  1. `translate__tool_registry.jsonl` (92 rows: `in_b64`, `want.{collected_tools, reg, has_web_search}`; `reg` shape `{specs: {chat_name: {kind:int, name, namespace}}, ns_index: {...}, tools: [...]}` — `kind` int mapping from Go `toolKind` iota: read `responses_tools.go` for `toolKind` constant values and map your `ToolKind` enum discriminants to the exact same integers with `#[repr(i32)]`). Compare `collected_tools` (`responsesTools` = top-level `tools` + `additional_tools` items' `tools`, deduped by tool name first-seen) and `reg` `tools`/`specs` and `has_web_search` against `want`.
  2. `translate__responses_to_anthropic.jsonl` (4,248 rows: `in_b64`, `combo` index 0..7 mapping to combos in `tools/golden/src/translate_golden_test.go` lines 137-147 — read that table for exact `(think_style, none2low, allow_no_think, keep_mid_dev)` values! `want.{out, reg, n2l, err}`; `n2l` integer `0` (`N2LMode::None`), `1` (`Stealth`), `2` (`TryOn`) -> pass/convert via `N2LMode::from_i32` or `n2l as i32`; compare `out` JSON structurally via `serde_json::Value` (numbers compare by `as_f64` tolerance or canonical f64 since Go `map[string]interface{}` marshals float64 — write a small JSON comparison helper treating numbers equal when `a.as_f64() == b.as_f64()` so `100` vs `100.0` both equal 100.0), `err` string when non-empty (`err != ""` -> assert Rust `Err` and compare `err.to_string()` with `want.err` exact!).
  3. `translate__anthropic_to_responses_object.jsonl` (132 rows: `msg_b64`, `model`, `strip_thinking`, `want` JSON object -> compare via `anthropic_to_responses_object(&msg, model, reg, None, strip_thinking)`; add a `pub fn anthropic_to_responses_object(msg: &Map, model: &str, reg: &ToolRegistry, triple: Option<&SearchTriple>, strip_thinking: bool) -> Map` function to `translate` lib public exports — it is listed implicitly in section 6 and needed by `TranslatingWriter` anyway).
  4. `translate__off_to_low.jsonl` (3,648 rows: `in_b64`, `eff_model`, `think_style`, `want.{out_b64, upgraded, abandoned}` -> compare exact bytes of `out_b64` and both booleans).
  5. `translate__thinking_stripper.jsonl` (303 rows: feed in chunks of `chunk_size` bytes (`chunk_size` > body len = single chunk), collect `emitted_b64` list of each `feed` return bytes, `flush_b64`, `all_out_b64`; for rows with `corpus_sample` field feed `corpus_sample + "\n\n"` in 5-byte chunks and assert `all_out_b64` matches `want.all_out_b64`).
  6. `translate__dsml.jsonl` (149 rows: `in_b64` UTF-8 text; `want.split` = `split_dsml_text(text)` event list; `want.stream["1"]`, `["4"]`, `["32"]` = feed `text.chars()` slices of step chars then `flush()`; each event `{kind: int (0=Text, 1=Call — verify dsmlTextEvent iota in dsml.go = 0), text, call_name, call_args}`).
  7. `translate__search_envelope.jsonl` (rows with `env`/`dec_ok`/`dec_t`/`dec_blocks`/`dec_ts`/`wrong_mask_ok` and `strip_want` — use `triples` recreated via `SearchTriple::new` with exact URL/model/api from `tools/golden/src/translate_golden_test.go` lines 336-339, `ts` provided; assert exact `env` string byte-identical, `dec_ok`, `dec_t.{u,m,k}`, `dec_blocks`, `dec_ts`, `wrong_mask_ok == false`, and `strip_want.{nb_b64, n, ok}` exact; `strip_only_body_b64` rows only have `strip_want` -> assert `StripSearchBlocksInBody` result matches `strip_want`).
  8. `translate__model_thinking.jsonl` (`kind` = `model`/`effort`/`low_budget` -> compare `norm` (`normalizeThinkingModelName`: lowercase trim, replace `.`->`-` and `_`->`-`), `adaptive`, `adaptive_default`, `cannot_disable`, `budget` (`effort_to_thinking_budget`), `codex_to_anth` (`codex_effort_to_anthropic`), `explicitly_disabled` (`reasoning_explicitly_disabled`), and `low_budget` `budget`/`ok`).
  9. `translate__misc_pure.jsonl` (218 rows: compare each field in `want` — `sanitize_tool_input`, `sanitize_tool_input_json`, `canonicalize_args`, `custom_tool_input`, `strip_kimi_preamble`, `strip_search_echo`, `hold_search_echo`, `alpha_html_title`, `alpha_html_text`, `alpha_snip` (`alpha_find_snippets(s, "rust")`), `alpha_snip_ci` (`alpha_find_snippets(s, "(?i)rust")`), `canonical_json` (`canonicalJSON`: sorted keys + `SetEscapeHTML(false)` = `String::from_utf8(to_go_vec(v, false))`, empty string on marshal error), and `offset` rows (`alpha_utc_offset_seconds`: `sec` int, `ok` bool — map `Option<i64>` None -> ok=false, sec=0)).
  10. `translate__stream_traces.jsonl` (436 rows: fields `writer` = `"responses"` or `"chat"`, `stream` name or `buf_case` with `body_in_b64` / `ct` / `upstream_status` — read `tools/golden/src/translate_streams_golden_test.go` for exact input fixtures per `stream` key (`all_blocks` = `testhelpers_test.go` `testSSEAllBlocks()`, `chat_test` = `chat_test.go` `chatTestSSE()`, `interrupted`, `dsml_text`, `dsml_prose_mix` — read lines 17-47 of `translate_streams_golden_test.go` for exact DSML text & chunking, `empty_search_tri` = `responses_test.go` `testSSEEmptySearchTriplet()`, `streamed_search` = `search_envelope_test.go` `testSSEStreamedQuerySearch()` — port all fixture functions (`testSSEAllBlocks`, `chatTestSSE`, `testSSEEmptySearchTriplet`, `testSSEStreamedQuerySearch`, plus DSML/interrupted fixtures from `translate_streams_golden_test.go`) into `crates/translate/tests/support/mod.rs` (or `tests/fixtures/mod.rs` subdirectory — NEVER a top-level `tests/fixtures.rs`, which Cargo compiles as a separate empty test target!) verbatim from the Go files so inputs match byte-for-byte! `tools_for_reg` in generator lines 52-56 gives exact `reg` tools; for `buf_case` rows input is `body_in_b64`, `ct`, `upstream_status`, `writer` and `client_stream`, and for `chat` `include_usage` is given (default true for stream rows, explicit field on stream rows); feed chunks of `chunk_size` (`<=0` means whole body in one `write`) then `finish()`, collect all emitted client bytes and final status/headers. Assert final status == `want.status` and final `Content-Type` header == `want.headers["Content-Type"][0]` (case-insensitive header lookup) and complete client body bytes base64 == `want.body_b64`!).
- Also port all 137 top-level Go tests in `internal/translate` (plus every `go_subtest` in `tools/coverage/manifest.json` `go_subtests` arrays into `subtest_map`) in `crates/translate/src/**` unit tests (`#[cfg(test)] mod tests` so private helpers are testable exactly like Go's package-internal tests) and/or `crates/translate/tests/*.rs`. Keep test function names matching Go test names converted to snake_case or keep `TestXxx` PascalCase? Use `snake_case` function names that preserve the exact Go test stem so mapping is obvious, e.g. `fn test_responses_to_anthropic_basic()` or `fn test_responses_to_anthropic_basic()` — Two-stage execution per `docs/PORTING_GUIDE.md` §8 and `docs/TEST_FANOUT_RECIPE.md`: the `src/` owner writes production code, `test_internals` re-exports in `src/lib.rs`, `tests/support/mod.rs` (+ any `tests/fixtures/mod.rs`), `tests/golden_translate.rs` (all 10 golden suites named `golden_translate_<stem>`: `golden_translate_tool_registry`, `golden_translate_responses_to_anthropic`, `golden_translate_anthropic_to_responses_object`, `golden_translate_off_to_low`, `golden_translate_thinking_stripper`, `golden_translate_dsml`, `golden_translate_search_envelope`, `golden_translate_model_thinking`, `golden_translate_misc_pure`, `golden_translate_stream_traces`), `tests/support_smoke.rs`, and `tests/API_SURFACE.md`. Parallel test workers then write `crates/translate/tests/{t_core,t_tools,t_adaptive,t_streams,t_search}.rs` and fragments `tools/coverage/maps/translate_<group>.json` per `tools/coverage/plan/translate_groups.json` and `tools/coverage/plan/ownership.json` (never write `maps/translate.json` — `merge_maps.py` rejects unregistered fragment filenames!). Endpoint IDs `POST /v1/responses`, `/responses`, `/v1/chat/completions`, `/chat/completions` belong to `translate_t_core.json`; `POST /v1/alpha/search`, `/alpha/search` belong to `translate_t_search.json`. Golden test names (`golden_translate_*`) are listed by the parent in `rust_tests` of the corresponding group fragment entries (or parent merges them after all groups verify).
- `internal/translate` tests NEVER depend on `recorder` or `proxy`. Tests in `internal/translate` that call `next` mocks implement `next: NextHandler` closures returning canned `ProxyResponse` objects. Check `internal/translate/testhelpers_test.go` for `run...` harness helpers Go tests use and port them into `crates/translate` test support (`#[cfg(test)] pub(crate) mod test_support` in `src/` or `tests/support/mod.rs`).
