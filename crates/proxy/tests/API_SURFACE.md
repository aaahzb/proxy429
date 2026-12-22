# `p429-proxy` API surface (Stage A frozen contract)

Goal: give the six Stage B test workers a complete, exact map of the frozen `crates/proxy/src/` production API, `p429_proxy::test_internals`, `tests/support/`, the Go-to-Rust symbol mapping, server-mount patterns, golden suite summary, partition, and cross-crate issues. Every runnable Rust example below is compiled and executed verbatim in `crates/proxy/tests/support_smoke.rs`.

Ground rules for Stage B:

- Write only `crates/proxy/tests/p_part1.rs` ... `p_part6.rs` and `tools/coverage/maps/proxy_p_part{1..6}.json`.

- Import shared helpers with `mod support; use support::*;` (one `tests/support/mod.rs` module, submodules `support::{server,upstream,fixtures}`).

- Never use `std::env::set_var`, `remove_var`, `set_current_dir`, or fixed ports. Every test builds its own `ProxyRig` (temp config dir, isolated heat file, isolated recorder/platform/translate/logview).

- All TCP servers bind `127.0.0.1:0` and use `into_make_service_with_connect_info::<SocketAddr>()` so `remote_addr` is a real local peer.

- `p429-proxy` has NO `cargo` test for Stage B here beyond `support_smoke`; the six targets are `p_part1`, ..., `p_part6`.


## Crate root and test_internals API surface

`crates/proxy/src/lib.rs` re-exports every module item at the crate root (`p429_proxy::*`) and glob re-exports all six modules inside `#[doc(hidden)] pub mod test_internals`, plus the Go-name adapters and the `p429_pipeline` types. Approx. exported names: module items 105 (`pub fn/const/struct/enum/impl`), `test_internals` explicit 64, root direct 1 => union ~160 names; counting `impl` methods ~233 callable functions.

Exact signatures (from source; `crates/proxy/src/*.rs` is frozen):


### `crates/proxy/src/main_state.rs`

- `pub const MAX_BODY: usize = 64 * 1024 * 1024`
- `pub enum UpstreamError`
  - `Timeout`
  - `Cancelled`
  - `Http(#[from] reqwest::Error)`
- `impl UpstreamError`: `pub fn is_timeout(&self) -> bool`
- `impl UpstreamError`: `pub fn is_cancelled(&self) -> bool`
- `pub struct UpstreamResponse`
  - `pub status: u16`
  - `pub headers: HeaderMap`
  - `pub body: p429_pipeline::ByteStream`
- `impl UpstreamResponse`: `pub fn status(&self) -> u16`
- `impl UpstreamResponse`: `pub fn headers(&self) -> &HeaderMap`
- `impl UpstreamResponse`: `pub fn into_body(self) -> p429_pipeline::ByteStream`
- `impl UpstreamResponse`: `pub async fn collect(self, cap: usize) -> Result<(u16, HeaderMap, Vec<u8>), ProxyError>`
- `pub fn wrap_counting_byte_stream( stream: p429_pipeline::ByteStream, on_down: Arc<dyn Fn(i64) + Send + Sync>, ) -> p429_pipeline::ByteStream {`
- `pub fn count_traffic_chunks<I, O, II, OI, F1, F2>( req_chunks: I, resp_chunks: O, on_up: F1, on_down: F2, ) -> (i64, i64) where I: IntoIterator<Item = II>, II: AsRef<[u8]>, O: IntoIterator<Item = OI>, OI: AsRef<[u8]>, F1: Fn(i64), F2: Fn(i64), {`
- `pub struct UpstreamClient`
  - `pub header_timeout: Duration`
- `impl UpstreamClient`: `pub fn new(header_timeout: Duration) -> Result<Self, ProxyError>`
- `impl UpstreamClient`: `pub fn from_client(client: reqwest::Client, header_timeout: Duration) -> Self`
- `impl UpstreamClient`: `pub fn inner(&self) -> &reqwest::Client`
- `impl UpstreamClient`: `pub async fn execute( &self, req: reqwest::Request, rec: &Arc<RecorderState>, ) -> Result<UpstreamResponse, UpstreamError>`
- `impl UpstreamClient`: `pub async fn execute_with_cancel( &self, req: reqwest::Request, rec: &Arc<RecorderState>, cancel: &CancellationToken, ) -> Result<UpstreamResponse, UpstreamError>`
- `impl UpstreamClient`: `pub async fn execute_with_counters( &self, req: reqwest::Request, on_up: Arc<dyn Fn(i64) + Send + Sync>, on_down: Arc<dyn Fn(i64) + Send + Sync>, ) -> Result<UpstreamResponse, UpstreamError>`
- `impl UpstreamClient`: `pub async fn execute_raw( &self, req: reqwest::Request, ) -> Result<UpstreamResponse, UpstreamError>`
- `pub struct AppState`
  - `pub config: Arc<ConfigState>`
  - `pub recorder: Arc<RecorderState>`
  - `pub platform: Arc<p429_platform::PlatformState>`
  - `pub translate: Arc<p429_translate::TranslateState>`
  - `pub logview: Arc<p429_logview::LogviewState>`
  - `pub upstream_client: UpstreamClient`
  - `pub console_addr: RwLock<String>`
  - `pub version: String`
  - `pub no_tray: bool`
  - `pub tray: TrayState`
  - `pub log_rng: Mutex<StdRng>`
  - `pub cancel: CancellationToken`
- `pub struct AppStateOptions`
  - `pub rng_seed: Option<u64>`
  - `pub platform: Option<Arc<p429_platform::PlatformState>>`
  - `pub config: Option<Arc<ConfigState>>`
  - `pub recorder: Option<Arc<RecorderState>>`
  - `pub upstream_client: Option<UpstreamClient>`
  - `pub version: Option<String>`
  - `pub degraded_reason: Option<String>`
- `impl AppState`: `pub fn new( startup_cfg: Config, cfg_path: PathBuf, no_tray: bool, header_timeout_override: Option<Duration>, ) -> Arc<Self>`
- `impl AppState`: `pub fn new_with_options( startup_cfg: Config, cfg_path: PathBuf, no_tray: bool, header_timeout_override: Option<Duration>, options: AppStateOptions, ) -> Arc<Self>`
- `impl AppState`: `pub fn wire_console_deps(self: &Arc<Self>)`
- `impl AppState`: `pub fn set_rng_seed(&self, seed: u64)`
- `impl AppState`: `pub fn rand01(&self) -> f64`
- `pub fn reload_config(app: &Arc<AppState>) -> Result<(), String> {`
- `pub fn switch_config(app: &Arc<AppState>, new_path: impl AsRef<Path>) -> Result<(), String> {`
- `pub fn notify_tray_cfg_changed(app: &AppState) {`
- `pub fn clear_stats(app: &AppState) {`
- `pub fn clear_stats_with_cfg(app: &AppState, cfg: &Config) {`
- `pub fn clear_stats_window(app: &AppState, recent_sample_window: i64) {`
- `pub fn resolve_program_ui_lang(app: &AppState) {`
- `pub fn load_startup_config(path: impl AsRef<Path>) -> (Config, Vec<String>, String) {`
- `pub fn console_addr(app: &AppState) -> String {`
- `pub fn fatal_startup_error( recorder: Option<&RecorderState>, message: &str, no_tray: bool, ) -> ProxyError {`
- `pub struct ServerHandle`
  - `pub bound_addr: std::net::SocketAddr`
  - `pub shutdown: tokio::sync::oneshot::Sender<()>`
  - `pub join: tokio::task::JoinHandle<()>`
  - `pub cancel: CancellationToken`
- `impl ServerHandle`: `pub fn base_url(&self) -> String`
- `impl ServerHandle`: `pub fn abort(&self)`
- `impl ServerHandle`: `pub async fn shutdown(mut self)`
- `pub struct ServerGuard`
  - `pub handle: ServerHandle`
- `pub async fn start_server( app: Arc<AppState>, listen_override: Option<&str>, ) -> io::Result<ServerHandle> {`
- `pub struct CliFlags`
  - `pub config: String`
  - `pub no_tray: bool`
  - `pub version: bool`
  - `pub help: bool`
- `pub fn parse_cli_args(args: &[String]) -> Result<CliFlags, String> {`
- `pub async fn run_from_args(args: Vec<String>) -> Result<(), ProxyError> {`


### `crates/proxy/src/handler.rs`

- `pub use crate::forward::COUNT_TOKENS_PATH`
- `pub struct FlightFinalizer`
  - `pub f: Arc<Flight>`
- `impl FlightFinalizer`: `pub fn finish_now(&self)`
- `pub struct ClientWatchStream`
- `pub fn main_router(app: Arc<AppState>) -> axum::Router<()> {`
- `pub async fn proxy_entry( axum::extract::State(app): axum::extract::State<Arc<AppState>>, req: axum::extract::Request, ) -> axum::response::Response {`
- `pub fn main_next_handler(app: &Arc<AppState>) -> NextHandler {`
- `pub async fn main_pipeline( app: Arc<AppState>, req: ProxyRequest, ) -> Result<ProxyResponse, ProxyError> {`


### `crates/proxy/src/forward.rs`

- `pub const COUNT_TOKENS_PATH: &str = "/v1/messages/count_tokens"`
- `pub fn unix_secs_now() -> i64 {`
- `pub fn unix_nanos_now() -> i64 {`
- `pub fn should_retry(cfg: &Config, code: u16) -> bool {`
- `pub fn should_retry_with(cfg: &Config, code: u16) -> bool {`
- `pub fn should_retry_i64(cfg: &Config, code: i64) -> bool {`
- `pub fn deterministic_4xx_with(cfg: &Config, code: u16) -> bool {`
- `pub fn deterministic_4xx(cfg: &Config, code: u16) -> bool {`
- `pub fn deterministic_4xx_codes(code: u16) -> bool {`
- `pub fn deterministic4xx(cfg: &Config, code: u16) -> bool {`
- `pub fn compute_backoff_ra( cfg: &Config, retry_after: Option<&str>, attempt: i64, rand01: f64, ) -> i64 {`
- `pub fn duration_from_signed_ns(ns: i64) -> Duration {`
- `pub fn compute_backoff_ns( cfg: &Config, headers: Option<&HeaderMap>, attempt: i64, rand01: f64, ) -> i64 {`
- `pub fn compute_backoff_with( cfg: &Config, headers: Option<&HeaderMap>, attempt: i64, rand01: f64, ) -> Duration {`
- `pub fn compute_backoff(cfg: &Config, headers: Option<&HeaderMap>, attempt: i64) -> Duration {`
- `pub fn copy_headers(dst: &mut HeaderMap, src: &HeaderMap) {`
- `pub fn canonical_mime_header_key(k: &str) -> String {`
- `pub fn go_lossy_utf8(b: &[u8]) -> String {`
- `pub fn head_has_error(head: &[u8]) -> bool {`
- `pub fn first_line(b: &[u8]) -> String {`
- `pub fn truncate(s: &str, n: usize) -> String {`
- `pub fn truncate_str(s: &str, n: usize) -> String {`
- `pub fn sse_ping_bytes(responses_raw: bool) -> &'static [u8] {`
- `pub fn sse_error_body(msg: &str, responses_raw: bool) -> Vec<u8> {`
- `pub fn keepalive_headers() -> HeaderMap {`
- `pub fn start_sse_keepalive_to(sink: &mut dyn ByteSink, f: Option<&Flight>) {`
- `pub fn write_sse_ping_to(sink: &mut dyn ByteSink, f: Option<&Flight>) {`
- `pub fn write_sse_error_body_to(sink: &mut dyn ByteSink, msg: &str, f: Option<&Flight>) {`
- `pub fn write_sse_error_to(sink: &mut dyn ByteSink, msg: &str, f: Option<&Flight>) {`
- `pub fn write_sse_upstream_error_to(sink: &mut dyn ByteSink, msg: &str, f: Option<&Flight>, status: u16) {`
- `pub async fn sleep_with_ping( wait: Duration, interval: Duration, ping_out: Option<mpsc::Sender<Bytes>>, ping_bytes: Bytes, client_cancel: &CancellationToken, ) -> bool {`
- `pub struct StreamLineReader`
  - `pub pending: BytesMut`
  - `pub stream: ByteStream`
  - `pub eof: bool`
- `impl StreamLineReader`: `pub fn new(stream: ByteStream) -> Self`
- `impl StreamLineReader`: `pub fn from_bytes(b: impl Into<Bytes>) -> Self`
- `impl StreamLineReader`: `pub async fn read_line(&mut self) -> io::Result<Option<Vec<u8>>>`
- `impl StreamLineReader`: `pub async fn peek_head(&mut self, max_bytes: usize) -> Vec<u8>`
- `pub async fn peek_head(reader: &mut StreamLineReader, max_bytes: usize) -> Vec<u8> {`
- `pub fn peek_head_from_bytes(input: &[u8], max_bytes: usize) -> (Vec<u8>, Vec<u8>) {`
- `pub async fn read_line_cancellable( reader: &mut StreamLineReader, up_cancel: &CancellationToken, ) -> (Option<Vec<u8>>, bool, bool) {`
- `pub async fn peek_head_cancellable( reader: &mut StreamLineReader, max_bytes: usize, up_cancel: &CancellationToken, ) -> Vec<u8> {`
- `pub fn peek_head_from_slice(input: &[u8], max_bytes: usize) -> (Vec<u8>, Vec<u8>) {`
- `pub struct ForwardOpts`
  - `pub headers_sent: bool`
  - `pub downstream_tapped: bool`
  - `pub request_cancelled: bool`
- `pub struct ForwardProcessor`
  - `pub status: u16`
  - `pub client_headers: HeaderMap`
  - `pub sse_stream: bool`
  - `pub tee_down: bool`
  - `pub stripper: Option<ThinkingStripper>`
  - `pub guard: Option<SearchGuardWriter>`
  - `pub acc: UsageAccumulator`
  - `pub saw_stop: bool`
  - `pub open_tools: BTreeMap<i64, OpenToolCall>`
  - `pub resp_tools: HashMap<String, String>`
  - `pub finished: bool`
- `impl ForwardProcessor`: `pub fn new( status: u16, upstream_headers: &HeaderMap, f: &Flight, stats: &LiveStats, opts: &ForwardOpts, ) -> Self`
- `impl ForwardProcessor`: `pub fn push(&mut self, data: &[u8], f: &Flight, stats: &LiveStats) -> Vec<u8>`
- `impl ForwardProcessor`: `pub fn finish( &mut self, clean_eof: bool, up_cancelled: bool, f: &Flight, stats: &LiveStats, ) -> Vec<u8>`
- `pub struct ForwardCollectResult`
  - `pub status: u16`
  - `pub upstream_status: u16`
  - `pub headers: HeaderMap`
  - `pub body: Vec<u8>`
  - `pub last_output: i64`
- `impl ForwardCollectResult`: `pub fn text(&self) -> String`
- `pub async fn forward_collect( reader: &mut StreamLineReader, head: &[u8], status: u16, upstream_headers: &HeaderMap, f: &Flight, stats: &LiveStats, opts: ForwardOpts, ) -> ForwardCollectResult {`
- `pub async fn collect_stream_to_json( reader: &mut StreamLineReader, head: &[u8], f: &Flight, stats: &LiveStats, ) -> (bool, i64, Vec<u8>) {`
- `pub async fn collect_stream_to_json_with_status( reader: &mut StreamLineReader, head: &[u8], f: &Flight, stats: &LiveStats, status: u16, ) -> (bool, i64, Vec<u8>) {`
- `pub async fn collect_stream_to_json_with_cancel( reader: &mut StreamLineReader, head: &[u8], f: &Flight, stats: &LiveStats, status: u16, up_cancel: &CancellationToken, ) -> (bool, i64, Vec<u8>) {`
- `pub async fn collect_stream_to_json_to_sink( reader: &mut StreamLineReader, head: &[u8], status: u16, f: &Flight, stats: &LiveStats, sink: &mut dyn ByteSink, ) -> (bool, i64) {`
- `pub async fn forward_to_sink( reader: &mut StreamLineReader, head: &[u8], status: u16, upstream_headers: &HeaderMap, f: &Flight, stats: &LiveStats, opts: ForwardOpts, sink: &mut dyn ByteSink, ) -> i64 {`


### `crates/proxy/src/request.rs`

- `pub const CLASSIFIER_SYSTEM_PREFIX: &str = "You are a security monitor"`
- `pub const CODEX_GUARDIAN_SYSTEM_PREFIX: &str = "You are judging one planned coding-agent action."`
- `pub const CODEX_ASYNC_REVIEW_SYSTEM_PREFIX: &str = "You are acting as a first-step asynchronous security reviewer."`
- `pub const GROK_AUTO_MODE_SYSTEM_PREFIX: &str = "You review a command that a coding agent wants to run on its user's machine."`
- `pub const SEARCH_SUBAGENT_MARKER: &str = "Perform a web search for the query"`
- `pub const COMPACTION_SIDE_CALL_SYSTEM: &str = "You are an intelligent assistant, tasked with summarizing the following conversation"`
- `pub const COMPACTION_SIDE_CALL_CLOSE: &str = "</summarization_request>"`
- `pub const TITLE_REFRESH_MARKER: &str = "<system-reminder>Generate a session title for the conversation above"`
- `pub const TITLE_FIRST_PROMPT_SYSTEM: &str = "You are tasked with generating the session title."`
- `pub const TITLE_CONVERSATION_SYSTEM: &str = "Generate a session title for the conversation in <conversation>"`
- `pub const COMPACTION_MARKERS: [&str; 5] = [ "CRITICAL: Respond with TEXT ONLY", "Your task is to create a detailed summary of the conversation so far", "You are performing a CONTEXT CHECKPOINT COMPACTION", "Your task is to produce a faithful, concise summary of the conversation so far", "<summary_request>", ]`
- `pub fn classifier_system_matches(body: &[u8], spans: &[FieldSpan], prefix: &str) -> bool {`
- `pub fn apply_classifier_edits(body: &[u8], spans: &[FieldSpan]) -> Vec<u8> {`
- `pub fn is_fast_request(body: &[u8]) -> bool {`
- `pub fn is_fast_request_req(body: &[u8], _req: &p429_pipeline::ProxyRequest) -> bool {`
- `pub fn remove_speed_field(body: &[u8]) -> Vec<u8> {`
- `pub fn delete_field_span(body: &[u8], spans: &[FieldSpan], idx: usize) -> Vec<u8> {`
- `pub fn get_string_field(body: &[u8], key: &str) -> String {`
- `pub fn get_bool_field(body: &[u8], key: &str) -> Option<bool> {`
- `pub fn force_stream_true(body: &[u8]) -> Vec<u8> {`
- `pub fn disable_thinking_in_body(body: &[u8]) -> Option<Vec<u8>> {`
- `pub fn detect_classifier(body: &[u8]) -> ClassifierSource {`
- `pub fn classifier_tag(kind: ClassifierSource) -> String {`
- `pub fn classifier_tag_i32(kind: i32) -> String {`
- `pub fn classifierTag(kind: i32) -> String {`
- `pub fn classifier_thinking_shape(body: &[u8], spans: &[FieldSpan]) -> String {`
- `pub fn wire_effort(effort: &str) -> String {`
- `pub fn force_adaptive_effort(body: &[u8], effort: &str) -> (Vec<u8>, String, bool) {`
- `pub fn count_classifier_rewrite_counters(stats: &LiveStats, kind: ClassifierSource) {`
- `pub fn maybe_rewrite_classifier( cfg: Option<&Config>, stats: &LiveStats, body: &[u8], ) -> (Vec<u8>, bool) {`
- `pub fn log_request_detail(rec: &RecorderState, method: &str, path: &str, body: &[u8]) {`
- `pub fn locate_model(body: &[u8]) -> (String, usize, usize, bool) {`
- `pub fn model_in_span(body: &[u8], s: &FieldSpan) -> (String, usize, usize, bool) {`
- `pub fn extract_model(body: &[u8]) -> String {`
- `pub fn is_deepseek_harness_ua(ua: &str) -> bool {`
- `pub fn extract_conv_id(body: &[u8]) -> String {`
- `pub fn extract_think_mode(body: &[u8]) -> String {`
- `pub fn has_image(body: &[u8]) -> bool {`
- `pub fn has_web_search(body: &[u8]) -> bool {`
- `pub fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {`
- `pub fn last_index_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {`
- `pub fn top_array_element_ranges(raw: &[u8]) -> Option<Vec<(usize, usize)>> {`
- `pub fn first_system_item_text(body: &[u8]) -> String {`
- `pub fn final_user_message_content(body: &[u8]) -> Option<Vec<u8>> {`
- `pub fn message_text(raw: Option<&[u8]>) -> String {`
- `pub fn last_user_message_text(body: &[u8]) -> String {`
- `pub fn non_null_json(raw: Option<&Value>) -> bool {`
- `pub fn is_standalone_search_request(body: &[u8]) -> bool {`
- `pub fn summary_level_config(level: &str, query: &str) -> String {`
- `pub fn summary_level_config_at( level: &str, query: &str, now_utc: chrono::DateTime<chrono::Utc>, ) -> String {`
- `pub fn has_search_subagent_marker(body: &[u8]) -> bool {`
- `pub fn is_compaction_request(body: &[u8]) -> bool {`
- `pub fn is_title_refresh_request(body: &[u8]) -> bool {`
- `pub fn is_legacy_title_refresh_request(body: &[u8]) -> bool {`
- `pub fn req_shape(translated: &str) -> &'static str {`
- `pub fn restore_title_tools( flights: &FlightRegistry, finished: &FinishedStore, body: &[u8], parent_id: u64, refresh_translated: &str, ) -> (Vec<u8>, usize, bool, String) {`
- `pub fn restore_title_tools_rec( rec: &RecorderState, body: &[u8], parent_id: u64, refresh_translated: &str, ) -> (Vec<u8>, usize, bool, String) {`
- `pub fn search_marker_span(body: &[u8]) -> Option<(usize, usize)> {`
- `pub fn search_marker_query(body: &[u8]) -> String {`
- `pub fn inject_after_marker(body: &[u8], instruction: &str) -> (Vec<u8>, bool) {`
- `pub fn rewrite_search_thinking(body: &[u8], level: &str) -> (Vec<u8>, String, bool) {`
- `pub fn locate_response_model(payload: &[u8]) -> (String, usize, usize, bool) {`
- `pub fn rewrite_response_model(line: &[u8], orig_model: &str) -> (Vec<u8>, String, bool) {`
- `pub fn responses_api_path(base: &str) -> &'static str {`


### `crates/proxy/src/search_guard.rs`

- `pub const SEARCH_GUARD_FIXED_TEXT: &str = "No results were found for this search query. Retry with different or broader keywords; do not fabricate an answer from prior knowledge."`
- `pub struct SearchGuardUsage`
  - `pub input: i64`
  - `pub cache_read: i64`
  - `pub cache_creation: i64`
  - `pub output: i64`
- `pub fn only_empty_search_results(raw: &[u8]) -> bool {`
- `pub fn synthesize_search_guard_sse(id: u64, model: &str, usage: SearchGuardUsage) -> Vec<u8> {`
- `pub struct SearchGuardWriter`
  - `pub headers: HeaderMap`
  - `pub status: u16`
  - `pub wrote_header: bool`
  - `pub headers_sent_initially: bool`
  - `pub upstream: Vec<u8>`
  - `pub downstream: Vec<u8>`
- `impl SearchGuardWriter`: `pub fn new(headers_sent: bool) -> Self`
- `impl SearchGuardWriter`: `pub fn write_head(&mut self, status: u16)`
- `impl SearchGuardWriter`: `pub fn write(&mut self, p: &[u8]) -> usize`
- `impl SearchGuardWriter`: `pub fn observe_upstream(&mut self, p: &[u8])`
- `impl SearchGuardWriter`: `pub fn finish( &self, id: u64, orig_model: &str, usage: SearchGuardUsage, ) -> (u16, bool, Vec<u8>, bool)`
- `impl SearchGuardWriter`: `pub fn output_headers(&self, replace: bool) -> HeaderMap`
- `impl SearchGuardWriter`: `pub fn buffered_upstream_len(&self) -> usize`
- `impl SearchGuardWriter`: `pub fn buffered_downstream_len(&self) -> usize`
- `impl SearchGuardWriter`: `pub fn set_header(&mut self, key: &str, value: &str)`
- `impl SearchGuardWriter`: `pub fn del_header(&mut self, key: &str)`


### `crates/proxy/src/tray.rs`

- `pub enum TrayColor`
  - `Grey = 0`
  - `Yellow = 1`
  - `Green = 2`
  - `Red = 3`
- `pub fn tray_info(stats: &LiveStats) -> (i32, i64, i64) {`
- `pub fn tray_state(stats: &LiveStats) -> i32 {`
- `pub fn tray_text(platform: &PlatformState, zh: &str, en: &str) -> String {`
- `pub fn tray_tip(platform: &PlatformState, active: i64, waiting: i64, cfg_state: &str) -> String {`
- `pub fn status_circle_pixels(s: i32, r: u8, g: u8, b: u8) -> Vec<u8> {`
- `pub fn rgba_to_png(w: i32, h: i32, pix: &[u8]) -> Vec<u8> {`
- `pub fn rgba_to_ico(w: i32, h: i32, pix: &[u8]) -> Vec<u8> {`
- `pub fn status_rgb_for_state(state: i32) -> (u8, u8, u8) {`
- `pub fn make_status_icon_format(state: i32, ico: bool) -> Vec<u8> {`
- `pub fn make_status_icon(state: i32) -> Vec<u8> {`
- `pub fn open_url(target: &str) {`
- `pub fn open_log_viewer(app: &crate::main_state::AppState) {`
- `pub const MENU_ID_LOGS: &str = "logs"`
- `pub const MENU_ID_SWITCH_CFG: &str = "switch_cfg"`
- `pub const MENU_ID_REFRESH: &str = "refresh_list"`
- `pub const MENU_ID_QUIT: &str = "quit"`
- `pub const MENU_ID_CONFIG_PREFIX: &str = "cfg:"`
- `pub fn config_menu_item_id(name: &str) -> String {`
- `pub fn parse_config_menu_item_id(id: &str) -> Option<String> {`
- `pub struct TrayMenuItemSpec`
  - `pub id: String`
  - `pub label: String`
  - `pub enabled: bool`
  - `pub checked: bool`
  - `pub is_separator: bool`
  - `pub children: Vec<TrayMenuItemSpec>`
- `impl TrayMenuItemSpec`: `pub fn leaf(id: &str, label: &str, enabled: bool, checked: bool) -> Self`
- `impl TrayMenuItemSpec`: `pub fn separator() -> Self`
- `pub struct TrayMenuSpec`
  - `pub items: Vec<TrayMenuItemSpec>`
- `pub fn logs_label(platform: &PlatformState) -> String {`
- `pub fn switch_cfg_label(platform: &PlatformState) -> String {`
- `pub fn refresh_list_label(platform: &PlatformState) -> String {`
- `pub fn quit_label(platform: &PlatformState) -> String {`
- `pub fn current_config_file_name(app: &crate::main_state::AppState) -> String {`
- `pub fn config_dir_of_current(app: &crate::main_state::AppState) -> std::path::PathBuf {`
- `pub fn build_tray_menu_spec( platform: &PlatformState, config_files: &[String], current_file_name: &str, ) -> TrayMenuSpec {`
- `pub struct TrayPollSnapshot`
  - `pub state: i32`
  - `pub active: i64`
  - `pub waiting: i64`
  - `pub cfg_key: String`
- `pub fn cfg_state_key(cfg_warn: bool, cfg_err: bool) -> &'static str {`
- `pub fn compute_tray_poll_snapshot(stats: &LiveStats, cfg_warn: bool, cfg_err: bool) -> TrayPollSnapshot {`
- `pub fn poll_tray_decision( prev: Option<&TrayPollSnapshot>, next: &TrayPollSnapshot, ) -> Option<(i32, String)> {`
- `pub fn should_update_tray(prev: &TrayPollSnapshot, next: &TrayPollSnapshot) -> bool {`
- `pub struct TrayState`
  - `pub kick_tx: tokio::sync::mpsc::Sender<()>`
  - `pub kick_rx: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<()>>`
  - `pub cfg_tx: tokio::sync::mpsc::Sender<()>`
  - `pub cfg_rx: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<()>>`
  - `pub disabled: bool`
- `impl TrayState`: `pub fn new(disabled: bool) -> Self`
- `impl TrayState`: `pub fn kick(&self)`
- `impl TrayState`: `pub fn notify_cfg_changed(&self)`
- `impl TrayState`: `pub fn stats_observer(&self) -> Arc<dyn Fn() + Send + Sync>`
- `impl TrayState`: `pub async fn try_recv_kick(&self) -> Option<()>`
- `impl TrayState`: `pub async fn recv_kick(&self) -> Option<()>`
- `impl TrayState`: `pub async fn try_recv_cfg(&self) -> Option<()>`
- `impl TrayState`: `pub async fn recv_cfg(&self) -> Option<()>`
- `pub fn kick_tray(tray: &TrayState) {`
- `pub fn tray_stats_observer_for(tray: &TrayState) -> Arc<dyn Fn() + Send + Sync> {`
- `pub mod gui`


### `crates/proxy/src/lib.rs`

- `pub mod forward`
- `pub mod handler`
- `pub mod main_state`
- `pub mod request`
- `pub mod search_guard`
- `pub mod tray`
- `pub const VERSION: &str = env!("PROXY429_VERSION")`
- `pub use forward::{`
- `pub use handler::{`
- `pub use main_state::{`
- `pub use request::{`
- `pub use search_guard::{`
- `pub use tray::{`
- `pub mod test_internals`


## Go-to-Rust symbol mapping and field access cheat sheet

### Go unexported `internal/proxy` functions -> Rust

| Go symbol | Rust path and signature | Notes |
|---|---|---|
| `setConsoleAddr` | `AppState.console_addr` (`parking_lot::RwLock<String>`); no setter needed: `*app.console_addr.write() = addr` | `start_server` sets it to the bound listener address. |
| `ConsoleAddr` | `p429_proxy::console_addr(app: &AppState) -> String` | Bound console address, else config `listen`. |
| `resolveProgramUILang` | `p429_proxy::resolve_program_ui_lang(app: &AppState)`; alias `test_internals::resolveProgramUILang` | Migrates legacy `ui_lang` to `program-settings.txt`, else `platform.apply_ui_lang("")`. |
| `clearStats` | `p429_proxy::clear_stats(app: &AppState)`, `clear_stats_with_cfg(app, &Config)`, `clear_stats_window(app, i64)` | Go `recorder` globals are per-instance on `app.recorder`. |
| `reloadConfig` | `p429_proxy::reload_config(app: &Arc<AppState>) -> Result<(), String>` | Returns Err on load failure and keeps active config; reconcile bind errors ignored. |
| `switchConfig` | `p429_proxy::switch_config(app: &Arc<AppState>, new_path: impl AsRef<Path>) -> Result<(), String>` | Success posts a tray cfg notification. |
| `configureConsole` | `AppState::wire_console_deps(&Arc<AppState>)` (auto-wired in `AppState::new`), `AppState::configure_console` | No global `TestMain`; every rig is wired per-instance. |
| `fatalStartupError` | `p429_proxy::fatal_startup_error(recorder: Option<&RecorderState>, message: &str, no_tray: bool) -> ProxyError` | Logs, reports failure when `!no_tray`; caller exits non-zero. |
| `loadStartupConfig` | `p429_proxy::load_startup_config(path: impl AsRef<Path>) -> (Config, Vec<String>, String)` | Third value is degraded reason (`""` when OK). |
| `Main` | `p429_proxy::run_from_args(args: Vec<String>) -> Future<Output = Result<(), ProxyError>>` | Binary entry in `src/main.rs`: `#[tokio::main(flavor="multi_thread")]`. |
| `runServer` | `p429_proxy::start_server(app: Arc<AppState>, listen_override: Option<&str>) -> io::Result<ServerHandle>` | Serves `main_router(app)` with `ConnectInfo<SocketAddr>`; degraded fallback `127.0.0.1:8080` then `127.0.0.1:0`. |
| `handler` | `p429_proxy::main_next_handler(app: &Arc<AppState>) -> NextHandler` (outer guards + pipeline); `p429_proxy::main_pipeline(app: Arc<AppState>, req: ProxyRequest)` (core only) | Guards: non-local 403, HEAD 200 empty, `/favicon.ico` 204; each without creating a Flight. |
| `shouldRetry` | `p429_proxy::should_retry_with(cfg: &Config, code: u16) -> bool`, `should_retry(cfg, code)` | Reads `cfg.retry_status_codes`. |
| `deterministic4xx` | `p429_proxy::deterministic_4xx_with(cfg: &Config, code: u16) -> bool`, `deterministic_4xx`, `deterministic4xx` | Errors that must pass through without retry. |
| `computeBackoff` | `p429_proxy::compute_backoff(cfg, headers: Option<&HeaderMap>, attempt: i64) -> Duration`; deterministic `compute_backoff_with(cfg, headers, attempt, rand01)`, `compute_backoff_ns(...) -> i64`, `compute_backoff_ra(cfg, retry_after: Option<&str>, attempt, rand01) -> i64` | Signed ns; negative Retry-After yields negative value (clamped by `duration_from_signed_ns`). |
| `copyHeaders` | `p429_proxy::copy_headers(dst: &mut HeaderMap, src: &HeaderMap)` | Skips hop-by-hop + content-length + host; appends multi-values in order. |
| `peekHead` | `p429_proxy::peek_head(reader: &mut StreamLineReader, max_bytes: usize) -> Vec<u8>` (async); `peek_head_from_bytes(input: &[u8], max_bytes) -> (Vec<u8>, Vec<u8>)`; aliases `test_internals::peekHead`, `peekHeadBytes` | Consumes lines through the first blank line or `max_bytes` and RETURNS them; pass `head` explicitly to `forward_to_sink`/`collect_stream_to_json`. |
| `headHasError` | `p429_proxy::head_has_error(head: &[u8]) -> bool` | Lower-cased substring check for `event: error`, `"type":"error"`, `response.failed`, `rate_limit`, `overloaded`, `too many requests`. |
| `firstLine` | `p429_proxy::first_line(b: &[u8]) -> String` | First line, at most 200 bytes, trimmed, lossy UTF-8. |
| `truncate` | `p429_proxy::truncate(s: &str, n: usize) -> String`, `truncate_str(s, n)` | Newlines become spaces, byte clip at `n` plus `...`. |
| `writeSSEPing` | `p429_proxy::write_sse_ping_to(sink, f: Option<&Flight>)`, `test_internals::writeSSEPing(out: &mut Vec<u8>, f: Option<&Flight>)` | `responses_raw` => `: ping\n\n`. |
| `writeSSEError` | `p429_proxy::write_sse_error_to(sink, msg, f: Option<&Flight>)`, `test_internals::writeSSEError(out, msg, f)` | Appends error body to flight content and sets `gave_up`. |
| `writeSSEUpstreamError` | `p429_proxy::write_sse_upstream_error_to(sink, msg, f, status: u16)`, `test_internals::writeSSEUpstreamError(out, msg, f, status)` | Appends error body and sets flight status (does not set `gave_up`). |
| `writeSSEErrorBody` | `p429_proxy::sse_error_body(msg: &str, responses_raw: bool) -> Vec<u8>` | Anthropic `event: error` overloaded_error or Responses `event: response.failed`. |
| `startSSEKeepalive` | `p429_proxy::start_sse_keepalive_to(sink: &mut dyn ByteSink, f: Option<&Flight>)`, `sse_ping_bytes(responses_raw: bool) -> &'static [u8]` |  |
| `sleepWithPing` | `p429_proxy::sleep_with_ping(wait: Duration, interval: Duration, ping_out: Option<mpsc::Sender<Bytes>>, ping_bytes: Bytes, client_cancel: &CancellationToken) -> bool` | Returns false if client cancelled during sleep. |
| `forward` | `p429_proxy::forward_to_sink(reader, head, status, upstream_headers, f, stats, opts: ForwardOpts, sink: &mut dyn ByteSink) -> i64`; buffered `forward_collect(...) -> ForwardCollectResult` | `ForwardOpts { headers_sent, downstream_tapped, request_cancelled }`. |
| `collectStreamToJSON` | `p429_proxy::collect_stream_to_json(reader, head, f, stats) -> (ok: bool, last_output: i64, rebuilt_json: Vec<u8>)`; `collect_stream_to_json_to_sink(reader, head, status, f, stats, sink) -> (bool, i64)` |  |
| `classifierSystemMatches` | `p429_proxy::classifier_system_matches(body: &[u8], spans: &[FieldSpan], prefix: &str) -> bool` |  |
| `fieldDeleteRange` | internal (used inside `delete_field_span`) |  |
| `lastCloseBrace` | internal |  |
| `applyClassifierEdits` | `p429_proxy::apply_classifier_edits(body: &[u8], spans: &[FieldSpan]) -> Vec<u8>` |  |
| `isFastRequest` | `p429_proxy::is_fast_request(body: &[u8]) -> bool`; `is_fast_request_req(body, req)` |  |
| `removeSpeedField` | `p429_proxy::remove_speed_field(body: &[u8]) -> Vec<u8>` |  |
| `getStringField` | `p429_proxy::get_string_field(body: &[u8], key: &str) -> String`; `test_internals::getStringField` |  |
| `getBoolField` | `p429_proxy::get_bool_field(body: &[u8], key: &str) -> Option<bool>`; Go tuple `test_internals::getBoolField(body, key) -> (bool, bool)` |  |
| `forceStreamTrue` | `p429_proxy::force_stream_true(body: &[u8]) -> Vec<u8>` | `Some(true)` is a no-op here; `true` also asserts `"stream":true` when unparsable. |
| `deleteFieldSpan` | `p429_proxy::delete_field_span(body: &[u8], spans: &[FieldSpan], idx: usize) -> Vec<u8>` |  |
| `disableThinkingInBody` | `p429_proxy::disable_thinking_in_body(body: &[u8]) -> Option<Vec<u8>>`; Go tuple `test_internals::disableThinkingInBody(body) -> (Vec<u8>, bool)` | Returns `None` / `(vec![], false)` when there is no `thinking` object to disable. |
| `detectClassifier` | `p429_proxy::detect_classifier(body: &[u8]) -> ClassifierSource` | Variants `ClassifierSource::{None, Cc, Codex, Grok}`. |
| `classifierTag` | `p429_proxy::classifier_tag(ClassifierSource) -> String`, `classifier_tag_i32(i32) -> String`, `test_internals::classifierTag(i32)` | `"(codex)"` for 2, `"(grok)"` for 3, `""` for 0 and 1. |
| `effortWordOf` | `p429_proxy::wire_effort(effort: &str) -> String` |  |
| `classifierThinkingShape` | `p429_proxy::classifier_thinking_shape(body: &[u8], spans: &[FieldSpan]) -> String` |  |
| `wireEffort` | `p429_proxy::wire_effort(effort: &str) -> String` | Maps `max`->`max`, `high`->`high`, `mid`->`medium`, `low`->`low`, else `""`. |
| `forceAdaptiveEffort` | `p429_proxy::force_adaptive_effort(body: &[u8], effort: &str) -> (Vec<u8>, String, bool)` | Returns `(new_body, level, changed)`. |
| `maybeRewriteClassifier` | `p429_proxy::maybe_rewrite_classifier(cfg: Option<&Config>, stats: &LiveStats, body: &[u8]) -> (Vec<u8>, bool)`; `test_internals::maybeRewriteClassifier` |  |
| `logRequestDetail` | `p429_proxy::log_request_detail(rec: &RecorderState, method: &str, path: &str, body: &[u8])` |  |
| `locateModel` | `p429_proxy::locate_model(body: &[u8]) -> (String, usize, usize, bool)` | `(value, start, end, ok)`. |
| `modelInSpan` | `p429_proxy::model_in_span(body: &[u8], s: &FieldSpan) -> (String, usize, usize, bool)` |  |
| `extractModel` | `p429_proxy::extract_model(body: &[u8]) -> String` |  |
| `isDeepSeekHarnessUA` | `p429_proxy::is_deepseek_harness_ua(ua: &str) -> bool` | Lower-cased contains `deepseek-harness/`. |
| `extractConvID` | `p429_proxy::extract_conv_id(body: &[u8]) -> String` |  |
| `extractThinkMode` | `p429_proxy::extract_think_mode(body: &[u8]) -> String` |  |
| `replaceModelValue` | `p429_proxy::replace_model_value(body: &[u8], new_model: &str) -> Vec<u8>` |  |
| `hasImage` | `p429_proxy::has_image(body: &[u8]) -> bool` |  |
| `hasWebSearch` | `p429_proxy::has_web_search(body: &[u8]) -> bool` |  |
| `nonNullJSON` | `p429_proxy::non_null_json(raw: Option<&Value>) -> bool` |  |
| `isStandaloneSearchRequest` | `p429_proxy::is_standalone_search_request(body: &[u8]) -> bool` |  |
| `summaryLevelConfig` | `p429_proxy::summary_level_config(level: &str, query: &str) -> String`; `summary_level_config_at(level, query, now: chrono::DateTime<Utc>)` | First line carries current Beijing wall-clock date/time. |
| `hasSearchSubagentMarker` | `p429_proxy::has_search_subagent_marker(body: &[u8]) -> bool` |  |
| `isCompactionRequest` | `p429_proxy::is_compaction_request(body: &[u8]) -> bool` |  |
| `isTitleRefreshRequest` | `p429_proxy::is_title_refresh_request(body: &[u8]) -> bool` |  |
| `isLegacyTitleRefreshRequest` | `p429_proxy::is_legacy_title_refresh_request(body: &[u8]) -> bool` |  |
| `firstSystemItemText` | `p429_proxy::first_system_item_text(body: &[u8]) -> String` |  |
| `reqShape` | `p429_proxy::req_shape(translated: &str) -> &'static str` |  |
| `restoreTitleTools` | `p429_proxy::restore_title_tools(flights: &FlightRegistry, finished: &FinishedStore, body: &[u8], parent_id: u64, refresh_translated: &str) -> (Vec<u8>, usize, bool, String)`; `restore_title_tools_rec` |  |
| `lastUserMessageText` | `p429_proxy::last_user_message_text(body: &[u8]) -> String` |  |
| `finalUserMessageContent` | `p429_proxy::final_user_message_content(body: &[u8]) -> Option<Vec<u8>>` |  |
| `messageText` | `p429_proxy::message_text(raw: Option<&[u8]>) -> String` |  |
| `searchMarkerSpan` | internal |  |
| `markerInContent` | internal |  |
| `markerInString` | internal |  |
| `searchMarkerQuery` | `p429_proxy::search_marker_query(body: &[u8]) -> String` |  |
| `injectAfterMarker` | `p429_proxy::inject_after_marker(body: &[u8], instruction: &str) -> (Vec<u8>, bool)` |  |
| `rewriteSearchThinking` | `p429_proxy::rewrite_search_thinking(body: &[u8], level: &str) -> (Vec<u8>, String, bool)` |  |
| `locateResponseModel` | `p429_proxy::locate_response_model(line: &[u8]) -> (String, usize, usize, bool)` |  |
| `rewriteResponseModel` | `p429_proxy::rewrite_response_model(line: &[u8], orig_model: &str) -> (Vec<u8>, String, bool)` |  |
| `responsesAPIPath` | `p429_proxy::responses_api_path(base: &str) -> &'static str` | `"responses"` suffix aware; returns `COUNTS`/`responses` path literal. |
| `onlyEmptySearchResults` | `p429_proxy::only_empty_search_results(raw: &[u8]) -> bool` |  |
| `synthesizeSearchGuardSSE` | `p429_proxy::synthesize_search_guard_sse(id: u64, model: &str, usage: SearchGuardUsage) -> Vec<u8>` |  |
| `newSearchGuardWriter` | `p429_proxy::SearchGuardWriter::new(headers_sent: bool) -> Self` | Fields `headers, status, wrote_header, headers_sent_initially, upstream, downstream` are `pub`. |
| `observeUpstream` | `SearchGuardWriter::observe_upstream(&mut self, p: &[u8])` |  |
| `finish` | `SearchGuardWriter::finish(&self, id: u64, orig_model: &str, usage: SearchGuardUsage) -> (u16, bool, Vec<u8>, bool)` | `(status, copy_content_type_headers, client_bytes, replaced)`. |
| `kickTray` | `p429_proxy::kick_tray(tray: &TrayState)`; `TrayState::kick` |  |
| `notifyTrayCfgChanged` | `p429_proxy::notify_tray_cfg_changed(app: &AppState)`; `TrayState::notify_cfg_changed` |  |
| `pollTrayColor` | `p429_proxy::compute_tray_poll_snapshot(stats, cfg_warn, cfg_err) -> TrayPollSnapshot`, `poll_tray_decision(prev: Option<&TrayPollSnapshot>, next: &TrayPollSnapshot) -> Option<(i32, String)>`, `should_update_tray(prev, next) -> bool` |  |
| `openLogViewer` | `p429_proxy::open_log_viewer(app: &AppState)` |  |
| `openURL` | `p429_proxy::open_url(target: &str)` |  |
| `trayInfo` | `p429_proxy::tray_info(stats: &LiveStats) -> (i32, i64, i64)` | `(state, active, waiting)`; state 2 active, 1 waiting, 0 idle. |
| `trayState` | `p429_proxy::tray_state(stats: &LiveStats) -> i32` |  |
| `trayTip` | `p429_proxy::tray_tip(platform: &PlatformState, active: i64, waiting: i64, cfg_state: &str) -> String` | Only `"error"` and `"warn"` prepend a config line. |
| `trayText` | `p429_proxy::tray_text(platform: &PlatformState, zh: &str, en: &str) -> String` | `current_ui_lang() == "en"` picks `en`, else `zh`. |
| `makeStatusIcon` | `p429_proxy::make_status_icon(state: i32) -> Vec<u8>`; `make_status_icon_format(state, ico: bool)` | ICO on Windows, PNG elsewhere; ICO is 4286 bytes for 32x32. |
| `statusCirclePixels` | `p429_proxy::status_circle_pixels(s: i32, r: u8, g: u8, b: u8) -> Vec<u8>` | RGBA `s*s*4`. |
| `rgbaToPNG` | `p429_proxy::rgba_to_png(w: i32, h: i32, pix: &[u8]) -> Vec<u8>` |  |
| `rgbaToICO` | `p429_proxy::rgba_to_ico(w: i32, h: i32, pix: &[u8]) -> Vec<u8>` |  |

### `recorder.Flight` field accesses -> Rust (`Arc<p429_recorder::Flight>`)

Direct `pub` atomics on `Flight`: `id: u64`, `start: SystemTime`, `phase: AtomicI32`, `bytes: AtomicI64`, `model_logged: AtomicBool`, `stage: AtomicI32`, `stage_start: AtomicI64`, `attempt: AtomicI32`, `attempt_start: AtomicI64`, `route_reason: AtomicI32`, `delivered: AtomicBool`, `tok_in/tok_out/tok_cache_read/tok_cache_creation: AtomicI64`, `compaction: AtomicBool`, `title_refresh: AtomicBool`, `search_stripped: AtomicI32`, `strip_thinking: AtomicBool`. Read them with `.load(Ordering::SeqCst)`. Everything else lives in `FlightInner` behind `f.with_inner(|i| ...)` (or a getter/setter), and `f.snapshot()` returns a plain `FlightSnapshot` copy.

| Go field/method | Rust accessor |
|---|---|
| `f.ID` | `f.id` (pub `u64`) |
| `f.Start` | `f.start` (pub `SystemTime`) |
| `f.Status` | `f.status()` / `f.set_status(u16)` / `f.with_inner(|i| i.status)` |
| `f.Bytes` | `f.bytes.load(Ordering::SeqCst)` (pub `AtomicI64`); `.fetch_add(n, SeqCst)` |
| `f.Phase` | `f.phase.load(SeqCst)` (pub `AtomicI32`) |
| `f.Stage` | `f.stage.load(SeqCst)` (pub `AtomicI32`); `f.set_stage(i32)` |
| `f.StageStart` | `f.stage_start.load(SeqCst)` (pub `AtomicI64`) |
| `f.Attempt` | `f.attempt.load(SeqCst)` (pub `AtomicI32`) |
| `f.AttemptStart` | `f.attempt_start.load(SeqCst)` (pub `AtomicI64`) |
| `f.RouteReason` | `f.route_reason.load(SeqCst)` (pub `AtomicI32`) |
| `f.Delivered` | `f.delivered.load(SeqCst)` (pub `AtomicBool`) |
| `f.ModelLogged` | `f.model_logged.load(SeqCst)` (pub `AtomicBool`) |
| `f.Compaction` | `f.compaction.load(SeqCst)` (pub `AtomicBool`) |
| `f.TitleRefresh` | `f.title_refresh.load(SeqCst)` (pub `AtomicBool`) |
| `f.SearchStripped` | `f.search_stripped.load(SeqCst)` (pub `AtomicI32`); `f.add_search_stripped(d)` |
| `f.StripThinking` | `f.strip_thinking.load(SeqCst)` (pub `AtomicBool`) |
| `f.TokIn / TokOut / TokCacheRead / TokCacheCreation` | `f.tok_in` / `f.tok_out` / `f.tok_cache_read` / `f.tok_cache_creation` (pub `AtomicI64`) |
| `f.OrigModel` | `f.with_inner(|i| i.orig_model.clone())` / `f.orig_model()` |
| `f.TargetModel` | `f.with_inner(|i| i.target_model.clone())` / `f.target_model()` |
| `f.UpstreamModel` | `f.with_inner(|i| i.upstream_model.clone())` / `f.upstream_model()` |
| `f.ModelDisplay()` | `f.model_display()` (returns `"orig -> [effort] target"` / `"orig [effort]"` / `"orig -> upstream"`) |
| `f.RealModel()` | `f.real_model()` (upstream model, else target, else orig) |
| `f.ResponsesRaw()` | `f.responses_raw()` (`translated == "responses-raw"`) |
| `f.InTokens / CacheRead / CacheCreation / OutTokens` | `f.with_inner(|i| i.in_tokens)` etc.; `f.usage_totals()` returns `(in, cr, cc, out)`; `f.set_usage_totals(...)` |
| `f.FirstByteMs / TPS` | `f.with_inner(|i| i.first_byte_ms)` / `f.with_inner(|i| i.tps)`; `f.note_first_byte(ms)`, `f.set_tps(v)` |
| `f.GaveUp` | `f.with_inner(|i| i.gave_up)` / `f.set_gave_up(bool)` |
| `f.NoStop` | `f.with_inner(|i| i.no_stop)` / `f.set_no_stop(bool)` |
| `f.CountTokens` | `f.with_inner(|i| i.count_tokens)` / `f.set_count_tokens(bool)` |
| `f.SearchMarker / SearchPrompt / SearchLevel` | `f.with_inner(|i| i.search_marker / i.search_prompt.clone() / i.search_level.clone())`; setters `set_search_marker`, `set_search_prompt`, `set_search_level` |
| `f.SearchGuardArmed / SearchGuard` | `f.with_inner(|i| i.search_guard_armed / i.search_guard)`; `set_search_guard_armed(bool)`, `set_search_guard(bool)` |
| `f.Think / ThinkFrom / ThinkTo` | `f.with_inner(|i| i.think / i.think_from / i.think_to)` / `f.think()`; `set_think`, `set_think_rewrite(from, to)` |
| `f.Effort / CompactEffort` | `f.with_inner(|i| i.effort)`; `f.compact_effort_value()`; `f.set_effort(&str)` |
| `f.Translated` | `f.translated()` / `f.set_translated(&str)`; `f.with_inner(|i| i.translated.clone())` |
| `f.ConvID / ConvAnchor / UpstreamKey` | `f.conv_id()` / `f.with_inner(|i| i.conv_anchor.clone() / i.upstream_key.clone())`; `f.set_conv_id`, `f.set_conv_anchor`, `f.set_upstream_key` |
| `f.LastFlight` | `f.last_flight()` / `f.set_last_flight(u64)` |
| `f.MsgHashes / MsgTail` | `f.with_inner(|i| i.msg_hashes.clone() / i.msg_tail.clone())` |
| `f.SearchReplay` | `f.search_replay_snapshot() -> Option<SearchReplayCtx>` / `f.set_search_replay(Option<SearchReplayCtx>)` |
| `f.Content` | `f.snapshot_content() -> Vec<u8>` (empty when unset); `f.snapshot_full_content()` / `_opt()`; `f.append_content(&[u8])` |
| `f.ContentDown / FullContentDown` | `f.snapshot_content_down() -> Vec<u8>`; `f.snapshot_content_down_opt() -> Option<Vec<u8>>` (None when empty); `f.snapshot_full_content_down()`; `f.append_content_down(&[u8])` |
| `f.ReqBody / ReqDown` | `f.snapshot_req_body() -> Vec<u8>` / `f.snapshot_req_body_opt() -> Option<Vec<u8>>`; `f.snapshot_req_down()` / `_opt()`; `f.set_req_body(&[u8])`, `f.set_req_down(&[u8])` |
| `f.ToolCallsTag()` | `f.tool_calls_tag() -> String` (`"[Read*1][web_search*0]"`) |
| `f.NoteToolCall / f.NoteToolCallEmpty` | `f.note_tool_call(name: &str)` / `f.note_tool_call_empty(name: &str)` |
| `f.SetStage` | `f.set_stage(i32)` |
| `f.MarkClientGone` | `p429_recorder::mark_client_gone(&f, client_cancelled: bool)`; `f.mark_client_gone(client_cancelled)` |
| `f.Snapshot()` | `f.snapshot() -> FlightSnapshot` (all fields `pub`, atomics flattened) |

### `recorder.FinishedFlight` (`app.recorder.finished.snapshot()` returns `Vec<FinishedFlight>`)

All fields are `pub`: `id: u64`, `model: String` (display column `orig [eff] -> target` or `orig -> upstream`), `upstream_model: String`, `real_model: String`, `route_reason: i32`, `status: u16`, `gave_up: bool`, `no_stop: bool`, `search_guard: bool`, `attempts: i32`, `bytes: i64`, `stage: i32`, `ended: SystemTime`, `total_ms: i64`, `content: Vec<u8>`, `req_body: Option<Vec<u8>>`, `full_content: Option<Vec<u8>>`, `req_truncated: bool`, `req_down: Option<Vec<u8>>`, `req_down_truncated: bool`, `content_down: Vec<u8>`, `full_content_down: Option<Vec<u8>>`, `in_tokens`, `cache_read`, `cache_creation`, `out_tokens`, `tok_in`, `tok_in_seen`, `tok_out`, `tok_out_seen`, `first_byte_ms`, `tps`, `search_prompt`, `search_marker`, `compaction`, `title_refresh`, `search_level`, `think_from`, `think_to`, `translated`, `count_tokens`, `tools`, `search_stripped`, `conv_key`, `obs_key`, `upstream_key`, `think`, `conv_id`, `msg_hashes: Vec<u64>`, `reply_sigs: Vec<String>`, `msg_tail: Vec<u8>`, `last_flight: u64`, `start: SystemTime`.


### `recorder.Stats` -> `app.recorder.stats: LiveStats`

| Go | Rust |
|---|---|
| `Stats.Active`, `Waiting`, `CacheRead`, `CacheCreation`, `InputTokens`, `OutputTokens`, `ModelStats` | `stats.with_inner(|s| s.active / s.waiting / s.cache_read / s.cache_creation / s.input_tokens / s.output_tokens / s.model_stats.clone())`; mutate `Active`/`Waiting` only via `add_active(d)` / `add_waiting(d)` (notifies tray kick) |
| `Stats.BytesUp`, `BytesDown`, `StatusRetries`, `Classifier*` atomics | `stats.bytes_up.load(SeqCst)` etc. same field names |
| `Stats.ResetSampleCap(n)` | `stats.reset_sample_cap(n as usize)` |
| `Stats.RecentLatency()` | `stats.recent_latency()` |
| `StatsChanged` | `stats.set_on_change(Some(app.tray.stats_observer()))` (already wired by `AppState::new`) |
| `Stats.Snapshot()` | `stats.snapshot() -> LiveStatsSnapshot` |

### `config.Config` fields (Go JSON key -> Rust struct field)

| Go JSON key | Rust field | Rust type |
|---|---|---|
| `listen` | `listen` | `String` |
| `upstream` | `upstream` | `String` |
| `vars` | `vars` | `BTreeMap<String,String>` |
| `max_retries` | `max_retries` | `i64` |
| `base_delay_s` | `base_delay_s` | `f64` |
| `max_delay_s` | `max_delay_s` | `f64` |
| `total_budget_s` | `total_budget_s` | `f64` |
| `retry_status_codes` | `retry_status_codes` | `Vec<i64>` |
| `respect_retry_after` | `respect_retry_after` | `bool` |
| `upstream_header_timeout_s` | `upstream_header_timeout_s` | `f64` |
| `ping_interval_s` | `ping_interval_s` | `f64` |
| `log_request_detail` | `log_request_detail` | `bool` |
| `log_file` | `log_file` | `String` |
| `recent_sample_window` | `recent_sample_window` | `i64` |
| `compactEffort` | `compact_effort` | `String` |
| `fixGrokTitleToolsMiss` | `fix_grok_title_tools_miss` | `bool` |
| `lazyApply` | `lazy_apply` | `Option<LazyApplyConfig>` |
| `routes` | `routes` | `Vec<RouteRule>` |
| `classifier_route` | `classifier_route` | `Option<ClassifierRoute>` |
| `fast_route` | `fast_route` | `Option<FastRoute>` |
| `multimodal_fallback` | `multimodal_fallback` | `Option<MultimodalRoute>` |
| `search_fallback` | `search_fallback` | `Option<SearchRoute>` |
| `convertAlltoStream` | `convert_all_to_stream` | `bool` |
| `responses_listen` | `responses_listen` | `String` |
| `allowNoThinkBlock4Anthropic` | `allow_no_think_block4_anthropic` | `Option<bool>` |
| `keepMidConversationDeveloper` | `keep_mid_conversation_developer` | `bool` |

`RouteRule` (all derive `Default`):

| Go JSON key | Rust field | Rust type |
|---|---|---|
| `pattern` | `pattern` | `String` |
| `url` | `url` | `String` |
| `api` | `api` | `String` |
| `model` | `model` | `String` |
| `text_only` | `text_only` | `bool` |
| `no_search` | `no_search` | `bool` |
| `enhance_search` | `enhance_search` | `Option<EnhanceSearchConfig> { summary_thinking: bool, summary_level: String }` |
| `url_response_api` | `url_response_api` | `String` |
| `thinking` | `thinking` | `String` |
| `effort` | `effort` | `String` |
| `convertOff2Low` | `convert_off2low` | `String` |
| `claudeSearchThinking` | `claude_search_thinking` | `String` |
| `claudeSearchSummary` | `claude_search_summary` | `String` |
| `noBullshitOnEmptyStandaloneSearch` | `no_bullshit_on_empty_standalone_search` | `Option<bool>` |
| `noLazyApply` | `no_lazy_apply` | `bool` |
| `presence (ConfigPresence)` | `presence` | `ConfigPresence (`#[serde(skip)]`, `Default::default()` = `Untracked`: `written(key, nonzero) == nonzero`)` |

Other config structs:

- `ClassifierRoute`: `url, api, model: String; classifier_thinking, classifier_thinking_cc, classifier_thinking_codex, classifier_thinking_grok, convert_off2low: String; no_lazy_apply: bool; presence: ConfigPresence`
- `FastRoute`: `url, api, model, convert_off2low: String; no_lazy_apply: bool; presence: ConfigPresence`
- `MultimodalRoute`: `url, api, model, convert_off2low: String; no_lazy_apply: bool; presence: ConfigPresence`
- `SearchRoute`: `url, api, model, convert_off2low, thinking: String; summary_mode, summary_thinking: bool; summary_level, claude_search_thinking, claude_search_summary: String; no_bullshit_on_empty_standalone_search: Option<bool>; no_lazy_apply: bool; presence: ConfigPresence`
- `LazyApplyConfig`: `url, api, model, thinking, convert_off2low, summary_level, claude_search_thinking, claude_search_summary, classifier_thinking, classifier_thinking_cc, classifier_thinking_codex, classifier_thinking_grok: String; text_only, no_search, summary_mode, summary_thinking: bool; enhance_search: Option<EnhanceSearchConfig>; no_bullshit_on_empty_standalone_search: Option<bool>; presence: ConfigPresence`

Helper fns: `p429_config::parse_config(bytes: &[u8]) -> Result<(Config, Vec<String>), ConfigError>`, `load_config(path)`, `salvage_config(&[u8]) -> Config`, `DEFAULT_DEGRADED_LISTEN = "127.0.0.1:8080"`, `effective_search_guard(c, route: Option<&RouteRule>, fallback: Option<&SearchRoute>) -> bool` (3 args), `classifier_thinking_mode_for(Option<&Config>, ClassifierSource) -> String`, `classifier_convert_off2low(Option<&Config>, Option<&RouteRule>) -> String`, `ClassifierSource::{None, Cc, Codex, Grok}` with i32 consts `CLASSIFIER_NONE/CC/CODEX/GROK` and typed `ClassifierNone/CC/Codex/Grok`.


## tests/support API surface

Import: `mod support; use support::*;` from any `crates/proxy/tests/p_partN.rs`.

`support/mod.rs`:

- `fn reset_stats(app: &AppState)`
- `struct RigOptions`
- `type ProxyRigOptions = RigOptions;`
- `struct ProxyRigBuilder`
- `fn new() -> Self`
- `fn options(mut self, options: RigOptions) -> Self`
- `fn config(mut self, cfg: Config) -> Self`
- `fn config_json(mut self, json: &str) -> Self`
- `fn upstream(mut self, upstream_base: &str) -> Self`
- `fn header_timeout(mut self, d: Duration) -> Self`
- `fn no_header_timeout(mut self) -> Self`
- `fn rng_seed(mut self, seed: u64) -> Self`
- `fn version(mut self, v: &str) -> Self`
- `fn no_tray(mut self, no_tray: bool) -> Self`
- `fn ui_lang(mut self, lang: &str) -> Self`
- `fn degraded_reason(mut self, reason: &str) -> Self`
- `fn modify_config<F>(mut self, f: F) -> Self where F: Fn(&mut Config) + Send + 'static,`
- `fn build(self) -> ProxyRig`
- `struct ProxyRig`
- `fn new() -> Self`
- `fn new_with_config(json: &str) -> Self`
- `fn new_with_json(json: &str) -> Self`
- `fn new_with_cfg(cfg: Config) -> Self`
- `fn builder() -> ProxyRigBuilder`
- `fn with_options(options: RigOptions) -> Self`
- `fn config_path(&self) -> &Path`
- `fn config_state(&self) -> &Arc<ConfigState>`
- `fn current_config(&self) -> Config`
- `fn store_config(&self, cfg: Config)`
- `fn set_config(&self, cfg: Config)`
- `fn store_config_json(&self, json: &str)`
- `fn write_config_json(&self, json: &str)`
- `fn set_config_json(&self, json: &str)`
- `fn reload(&self) -> Result<(), String>`
- `fn switch_to(&self, path: impl AsRef<Path>) -> Result<(), String>`
- `fn reset_stats(&self)`
- `fn recorder(&self) -> &Arc<RecorderState>`
- `fn platform(&self) -> &Arc<p429_platform::PlatformState>`
- `fn translate(&self) -> &Arc<p429_translate::TranslateState>`
- `fn finished(&self) -> Vec<FinishedFlight>`
- `fn active_flights(&self) -> Vec<Arc<Flight>>`
- `fn logs(&self) -> Vec<String>`
- `async fn recent_json(&self) -> String`
- `async fn clear_tray_cfg_channel(&self)`
- `async fn clear_tray_kick_channel(&self)`
- `struct RespOut`
- `fn text(&self) -> String`
- `fn body_str(&self) -> String`
- `fn json(&self) -> Value`
- `fn try_json(&self) -> Option<Value>`
- `fn header(&self, name: &str) -> &str`
- `fn method_from_str(method: &str) -> Method`
- `fn make_req( method: &str, path_and_query: &str, headers: &[(&str, &str)], body: impl Into<Bytes>, ) -> ProxyRequest`
- `fn make_req_remote( method: &str, path_and_query: &str, headers: &[(&str, &str)], body: impl Into<Bytes>, remote_addr: &str, ) -> ProxyRequest`
- `async fn collect_proxy_response(resp: ProxyResponse) -> (u16, HeaderMap, Vec<u8>)`
- `async fn collect_proxy_resp_out(resp: ProxyResponse) -> RespOut`
- `async fn call_next_in_process(next: &NextHandler, mut req: ProxyRequest) -> RespOut`
- `async fn call_main_handler(app: &Arc<AppState>, req: ProxyRequest) -> RespOut`
- `async fn call_handler_in_process( app: &Arc<AppState>, method: &str, path_and_query: &str, headers: &[(&str, &str)], body: impl Into<Bytes>, remote_addr: &str, ) -> RespOut`
- `async fn call_handler( app: &Arc<AppState>, method: &str, path_and_query: &str, body: impl Into<Bytes>, ) -> RespOut`
- `async fn call_handler_json( app: &Arc<AppState>, method: &str, path_and_query: &str, json_body: &str, ) -> RespOut`
- `async fn call_main_pipeline( app: &Arc<AppState>, req: ProxyRequest, ) -> Result<ProxyResponse, ProxyError>`
- `async fn call_main_pipeline_out(app: &Arc<AppState>, req: ProxyRequest) -> RespOut`
- `async fn call_responses_in_process( app: &Arc<AppState>, method: &str, path_and_query: &str, body: &str, ) -> RespOut`
- `async fn call_chat_in_process( app: &Arc<AppState>, method: &str, path_and_query: &str, body: &str, ) -> RespOut`
- `async fn call_alpha_in_process( app: &Arc<AppState>, method: &str, path_and_query: &str, body: &str, ) -> RespOut`
- `fn http_client() -> reqwest::Client`
- `async fn http_send( method: &str, url: &str, headers: &[(&str, &str)], body: &[u8], ) -> reqwest::Response`
- `async fn http_client_call( method: &str, url: &str, headers: &[(&str, &str)], body: &[u8], ) -> RespOut`
- `async fn http_post_json(url: &str, body: &str) -> RespOut`
- `async fn call_logview_router( app: &Arc<AppState>, method: &str, path_and_query: &str, headers: &[(&str, &str)], body: &str, remote_addr: &str, ) -> RespOut`
- `async fn recent_flights_json(app: &Arc<AppState>) -> String`
- `async fn poll_recent_flights_until<F>( app: &Arc<AppState>, pred: F, max_iters: usize, ) -> String where F: Fn(&str) -> bool,`
- `async fn wait_until<F, Fut>(max_wait: Duration, pred: F) -> bool where F: Fn() -> Fut, Fut: std::future::Future<Output = bool>,`
- `fn parse_sse_stats_go( stats: &LiveStats, line: &[u8], last_output: &mut i64, last_input: &mut i64, last_cr: &mut i64, last_cc: &mut i64, saw: &mut bool, )`
- `fn parse_responses_stream_stats_go( stats: &LiveStats, line: &[u8], last_output: &mut i64, last_input: &mut i64, last_cr: &mut i64, last_cc: &mut i64, saw: &mut bool, )`
- `fn parse_non_stream_usage_go(content: &[u8]) -> (i64, i64, i64, i64, bool)`
- `fn parse_tool_call_start_go(line: &[u8]) -> (ToolCallStart, bool)`
- `fn parse_tool_args_delta_go(line: &[u8]) -> (i64, String, bool)`
- `fn parse_tool_block_stop_go(line: &[u8]) -> (i64, bool)`
- `fn parse_responses_tool_start_go(line: &[u8]) -> (String, String, bool)`
- `fn parse_responses_tool_done_go(line: &[u8]) -> (String, bool, bool)`
- `fn ParseSSEStats( stats: &LiveStats, line: &[u8], last_output: &mut i64, last_input: &mut i64, last_cr: &mut i64, last_cc: &mut i64, saw: &mut bool, )`
- `fn ParseResponsesStreamStats( stats: &LiveStats, line: &[u8], last_output: &mut i64, last_input: &mut i64, last_cr: &mut i64, last_cc: &mut i64, saw: &mut bool, )`
- `fn ParseNonStreamUsage(content: &[u8]) -> (i64, i64, i64, i64, bool)`

`support/server.rs`:

- `struct RunningServer`
- `fn base_url(&self) -> &str`
- `fn url(&self) -> String`
- `fn endpoint(&self, path_and_query: &str) -> String`
- `fn app(&self) -> &Arc<p429_proxy::AppState>`
- `fn abort(&self)`
- `async fn graceful_shutdown(mut self)`
- `async fn serve_axum_router( app: &Arc<p429_proxy::AppState>, router: axum::Router<()>, ) -> RunningServer`
- `async fn serve_next_handler( app: &Arc<p429_proxy::AppState>, next: NextHandler, ) -> RunningServer`
- `async fn serve_custom_handler<F, Fut>(app: &Arc<p429_proxy::AppState>, f: F) -> RunningServer where F: Fn(ProxyRequest) -> Fut + Send + Sync + 'static, Fut: std::future::Future<Output = Result<p429_pipeline::ProxyResponse, p429_pipeline::ProxyError>> + Send + 'static,`
- `async fn serve_handler(app: &Arc<p429_proxy::AppState>) -> RunningServer`
- `async fn serve_handler_only(app: &Arc<p429_proxy::AppState>) -> RunningServer`
- `async fn serve_handler_router(app: &Arc<p429_proxy::AppState>) -> RunningServer`
- `async fn serve_main_router(app: &Arc<p429_proxy::AppState>) -> RunningServer`
- `async fn serve_main_mux(app: &Arc<p429_proxy::AppState>) -> RunningServer`
- `async fn serve_logview_only(app: &Arc<p429_proxy::AppState>) -> RunningServer`
- `async fn compaction_console_server(app: &Arc<p429_proxy::AppState>) -> RunningServer`
- `async fn start_full_server(app: &Arc<p429_proxy::AppState>) -> RunningServer`
- `async fn serve_responses_lane(app: &Arc<p429_proxy::AppState>) -> RunningServer`
- `async fn serve_responses_router(app: &Arc<p429_proxy::AppState>) -> RunningServer`
- `async fn serve_chat_lane(app: &Arc<p429_proxy::AppState>) -> RunningServer`
- `async fn serve_alpha_lane(app: &Arc<p429_proxy::AppState>) -> RunningServer`
- `async fn post_json_to_server(srv: &RunningServer, path: &str, body: &str) -> super::RespOut`

`support/upstream.rs`:

- `async fn start_mock_upstream<F>(reply_fn: F) -> MockUpstream where F: Fn(&RecordedRequest) -> MockReply + Send + Sync + 'static,`
- `async fn start_scripted_upstream(steps: Vec<MockReply>) -> MockUpstream`
- `async fn start_scripted_upstream_with(steps: Vec<MockReply>, repeat_last: bool) -> MockUpstream`
- `struct MockReq`
- `fn header(&self, name: &str) -> &str`
- `fn body_str(&self) -> String`
- `fn json(&self) -> Option<Value>`
- `fn query_param(&self, key: &str) -> Option<String>`
- `fn to_recorded(&self) -> RecordedRequest`
- `struct MockResp`
- `fn status(status: u16) -> Self`
- `fn new(status: u16, body: impl Into<Vec<u8>>) -> Self`
- `fn json(status: u16, body: &str) -> Self`
- `fn sse(body: &str) -> Self`
- `fn sse_with_status(status: u16, body: &str) -> Self`
- `fn sse_chunks<I, B>(chunks: I, delay_between: Duration) -> Self where I: IntoIterator<Item = B>, B: Into<Vec<u8>>,`
- `fn text(status: u16, body: &str) -> Self`
- `fn with_header(mut self, key: &str, value: &str) -> Self`
- `fn append_header(mut self, key: &str, value: &str) -> Self`
- `fn with_status(mut self, status: u16) -> Self`
- `fn with_close_early(mut self) -> Self`
- `fn mock_resp_to_axum(resp: MockResp) -> Response`
- `struct RunningMockServer`
- `fn base_url(&self) -> &str`
- `fn url(&self) -> String`
- `fn hit_count(&self) -> usize`
- `fn bodies(&self) -> Vec<Vec<u8>>`
- `fn bodies_str(&self) -> Vec<String>`
- `fn requests_snapshot(&self) -> Vec<RecordedRequest>`
- `fn last_body(&self) -> Option<Vec<u8>>`
- `fn clear(&self)`
- `async fn wait_for_hits(&self, n: usize, max_wait: Duration) -> bool`
- `fn abort(&self)`
- `async fn wait_until<F>(max_wait: Duration, mut pred: F) -> bool where F: FnMut() -> bool,`
- `async fn spawn_custom_upstream<F, Fut>(handler: F) -> RunningMockServer where F: Fn(MockReq) -> Fut + Send + Sync + 'static, Fut: Future<Output = MockResp> + Send + 'static,`
- `async fn spawn_sync_upstream<F>(handler: F) -> RunningMockServer where F: Fn(MockReq) -> MockResp + Send + Sync + 'static,`

`support/fixtures.rs`:

- `const SEARCH_SUBAGENT_REQ: &str = r#"{"model":"claude-opus-4-8","stream":true,"max_tokens":32000,"temperature":1,"thinking":{"type":"disabled"},"tools":[{"type":"web_search_20250305","name":"web_search","max_uses":8}],"messages":[{"role":"user","content":[{"type":"text","text":"Perform a web search for the query: 广州天气 今天 预报"}]}]}"#;`
- `const searchSubagentReq: &str = SEARCH_SUBAGENT_REQ;`
- `fn big_max_search_req() -> String`
- `fn bigMaxSearchReq() -> String`
- `const COMPACTION_REQUEST: &str = r#"{"model":"claude-opus-4-8","stream":true,"max_tokens":32000,"messages":[{"role":"user","content":"CRITICAL: Respond with TEXT ONLY"}]}"#;`
- `const compactionRequest: &str = COMPACTION_REQUEST;`
- `const COMPACTION_UPSTREAM_SSE: &str = concat!( "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_compact\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"compact-model\",\"content\":[],\"usage\":{\"input_tokens\":1000,\"cache_read_input_tokens\":169000,\"cache_creation_input_tokens\":0,\"output_tokens\":1}}}\n\n", "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":20000}}\n\n", "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n" );`
- `const compactionUpstreamSSE: &str = COMPACTION_UPSTREAM_SSE;`
- `const EFFORT_ADAPTIVE_HIGH: &str = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[{"role":"user","content":"x"}]}"#;`
- `const effortAdaptiveHigh: &str = EFFORT_ADAPTIVE_HIGH;`
- `const EFFORT_BUDGET_BODY: &str = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"enabled","budget_tokens":2048},"messages":[{"role":"user","content":"x"}]}"#;`
- `const effortBudgetBody: &str = EFFORT_BUDGET_BODY;`
- `const EFFORT_SEARCH_BODY: &str = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"x"}]}"#;`
- `const effortSearchBody: &str = EFFORT_SEARCH_BODY;`
- `const EFFORT_STEALTH_LOW: &str = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"low"},"messages":[{"role":"user","content":"x"}]}"#;`
- `const effortStealthLow: &str = EFFORT_STEALTH_LOW;`
- `const EFFORT_SEARCH_MARKER: &str = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"Perform a web search for the query: X"}]}"#;`
- `const effortSearchMarker: &str = EFFORT_SEARCH_MARKER;`
- `const SEARCH_GUARD_FABRICATED_ANSWER: &str = "FABRICATED_ANSWER_MUST_NOT_REACH_CLAUDE_CODE";`
- `const searchGuardFabricatedAnswer: &str = SEARCH_GUARD_FABRICATED_ANSWER;`
- `const SEARCH_GUARD_RESPONSES_FABRICATED: &str = "FABRICATED_ANSWER_MUST_NOT_REACH_THE_CLIENT";`
- `const searchGuardResponsesFabricated: &str = SEARCH_GUARD_RESPONSES_FABRICATED;`
- `const ALPHA_SEARCH_REQ_WITH_HISTORY: &str = r#"`
- `const alphaSearchReqWithHistory: &str = ALPHA_SEARCH_REQ_WITH_HISTORY;`
- `struct BodyCapture`
- `fn new() -> Self`
- `fn set(&self, b: &[u8])`
- `fn set_str(&self, s: &str)`
- `fn get(&self) -> String`
- `fn resetStats(app: &p429_proxy::AppState)`
- `fn parse_body(b: &[u8]) -> Map<String, Value>`
- `fn parseBody(b: &[u8]) -> Map<String, Value>`
- `fn top_level_keys(b: &[u8]) -> Vec<String>`
- `fn topLevelKeys(b: &[u8]) -> Vec<String>`
- `fn set_classifier_off(app: &p429_proxy::AppState, thinking_off: bool)`
- `fn setCfg(app: &p429_proxy::AppState, thinking_off: bool)`
- `fn test_sse_all_blocks() -> String`
- `fn testSSEAllBlocks() -> String`
- `async fn compactionConsoleServer(app: &Arc<p429_proxy::AppState>) -> RunningServer`
- `fn effort_base_config(route_url: &str) -> Config`
- `fn effortBaseConfig(route_url: &str) -> Config`
- `fn recent_models(recent: &str) -> Vec<String>`
- `fn recentModels(recent: &str) -> Vec<String>`
- `fn has_model(models: &[String], prefix: &str) -> bool`
- `fn hasModel(models: &[String], prefix: &str) -> bool`
- `fn non_empty_think_to_values(recent: &str) -> Vec<String>`
- `fn assert_no_think_rewrite_badge(recent: &str)`
- `fn assertNoThinkRewriteBadge(recent: &str)`
- `fn search_e2e_mock_sse() -> String`
- `async fn search_e2e_mock() -> RunningMockServer`
- `async fn searchE2EMock() -> RunningMockServer`
- `fn missing_passthrough_parts(out: &str) -> Vec<&'static str>`
- `fn check_passthrough(out: &str)`
- `fn checkPassthrough(out: &str)`
- `fn strconv_quote(s: &str) -> String`
- `fn strconvQuote(s: &str) -> String`
- `fn search_guard_result_sse(content: &str) -> String`
- `fn searchGuardResultSSE(content: &str) -> String`
- `fn search_guard_upstream_sse(result_content: &str, answer: &str) -> String`
- `fn searchGuardUpstreamSSE(result_content: &str, answer: &str) -> String`
- `struct SearchGuardE2EResult`
- `async fn run_search_guard_e2e( rig: &ProxyRig, rr: RouteRule, sf: Option<SearchRoute>, route_serves: bool, client_body: &str, status: u16, content_type: &str, response_body: &str, lazy: Option<LazyApplyConfig>, ) -> SearchGuardE2EResult`
- `async fn runSearchGuardE2E( rig: &ProxyRig, rr: RouteRule, sf: Option<SearchRoute>, route_serves: bool, client_body: &str, status: u16, content_type: &str, response_body: &str, lazy: Option<LazyApplyConfig>, ) -> SearchGuardE2EResult`
- `async fn run_search_e2e( rig: &ProxyRig, sf: SearchRoute, client_body: &str, ) -> (String, Vec<Vec<u8>>, bool)`
- `async fn run_search_e2e_full( rig: &ProxyRig, rr: RouteRule, sf: Option<SearchRoute>, route_serves_search: bool, client_body: &str, lazy: Option<LazyApplyConfig>, ) -> (String, Vec<Vec<u8>>, bool, String)`
- `async fn runSearchE2EFull( rig: &ProxyRig, rr: RouteRule, sf: Option<SearchRoute>, route_serves_search: bool, client_body: &str, lazy: Option<LazyApplyConfig>, ) -> (String, Vec<Vec<u8>>, bool, String)`
- `async fn run_effort_e2e<F>( rig: &ProxyRig, build: F, body: &str, ) -> (Vec<Vec<u8>>, Vec<Vec<u8>>, bool, String) where F: Fn(&str, &str) -> Config,`
- `async fn runEffortE2E<F>(rig: &ProxyRig, build: F, body: &str) -> (Vec<Vec<u8>>, Vec<Vec<u8>>, bool, String) where F: Fn(&str, &str) -> Config,`
- `async fn run_alpha_search_lane( rig: &ProxyRig, cfg: &Config, client_body: &str, ) -> (String, String, String)`
- `async fn runAlphaSearchLane( rig: &ProxyRig, cfg: &Config, client_body: &str, ) -> (String, String, String)`
- `async fn run_alpha_guard_lane( rig: &ProxyRig, cfg: &Config, client_body: &str, upstream_body: &str, want_flight: bool, ) -> (String, String)`
- `async fn runAlphaGuardLane( rig: &ProxyRig, cfg: &Config, client_body: &str, upstream_body: &str, want_flight: bool, ) -> (String, String)`
- `const GROK_SEARCH_REQ: &str = r#"{"input":"广州天气 今天 2026年12月3日 实时天气预报","max_output_tokens":8192,"model":"grok-search","store":false,"temperature":0.10000000149011612,"tools":[{"type":"web_search","filters":{}}],"top_p":0.949999988079071}"#;`
- `const grokSearchReq: &str = GROK_SEARCH_REQ;`
- `fn search_guard_responses_route() -> Config`
- `fn searchGuardResponsesRoute() -> Config`
- `fn search_guard_alpha_route() -> Config`
- `fn searchGuardAlphaRoute() -> Config`
- `async fn run_responses_lane( rig: &ProxyRig, cfg: &Config, client_body: &str, ) -> (String, String, String)`
- `async fn runResponsesLane( rig: &ProxyRig, cfg: &Config, client_body: &str, ) -> (String, String, String)`
- `async fn run_responses_guard_lane( rig: &ProxyRig, cfg: &Config, client_body: &str, upstream_body: &str, ) -> (String, String)`
- `async fn runResponsesGuardLane( rig: &ProxyRig, cfg: &Config, client_body: &str, upstream_body: &str, ) -> (String, String)`

Also re-exported by `support`: `p429_proxy::{...}` crate root items, `test_internals`, `p429_config::{...}`, `p429_recorder::{...}`, `p429_pipeline::{...}`, `serde_json::{json, Value, Map as JsonMap}`, `Bytes`, `HeaderMap`, `HeaderValue`, `Method`, `StatusCode`, `Arc`, `Mutex`, `Duration`, `Instant`, `SystemTime`, `CancellationToken`, `TempConfigDir`, `AtomicBool/AtomicI32/AtomicI64/AtomicUsize/Ordering`.

### Runnable examples (each is executed verbatim in `support_smoke.rs`)


#### `example_rig_and_in_process_handler`

```rust
#[tokio::test]
async fn example_rig_and_in_process_handler() {
    use support::*;
    let upstream = spawn_sync_upstream(|req| {
        assert_eq!(req.header("content-type"), "application/json");
        MockResp::sse("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n")
    })
    .await;

    let rig = ProxyRig::builder()
        .upstream(&upstream.base_url)
        .rng_seed(42)
        .build();

    let out = call_handler_json(
        &rig.app,
        "POST",
        "/v1/messages",
        r#"{"model":"m","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(out.status, 200);
    assert!(out.text().contains("message_stop"));

    let ok = wait_until(Duration::from_secs(3), || async {
        !rig.app.recorder.finished.snapshot().is_empty()
    })
    .await;
    assert!(ok);
    let rows = rig.app.recorder.finished.snapshot();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, 200);
    assert_eq!(upstream.bodies().len(), 1);
}
```


#### `example_custom_upstream_scripted_retry`

```rust
#[tokio::test]
async fn example_custom_upstream_scripted_retry() {
    use support::*;
    let hits = Arc::new(AtomicUsize::new(0));
    let h2 = hits.clone();
    let upstream = spawn_custom_upstream(move |_req| {
        let n = h2.fetch_add(1, Ordering::SeqCst);
        async move {
            if n < 2 {
                MockResp::json(503, r#"{"type":"error","error":{"message":"overloaded"}}"#)
            } else {
                MockResp::sse("data: {\"type\":\"message_stop\"}\n\n")
            }
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 3,
        base_delay_s: 0.01,
        max_delay_s: 0.02,
        total_budget_s: 5.0,
        retry_status_codes: vec![429, 500, 502, 503, 504],
        respect_retry_after: false,
        ..Default::default()
    });

    let srv = serve_handler(&rig.app).await;
    let resp = http_post_json(
        &srv.endpoint("/v1/messages"),
        r#"{"model":"m","stream":true,"messages":[]}"#,
    )
    .await;
    assert_eq!(resp.status, 200);
    assert!(resp.text().contains("message_stop"));
    assert_eq!(upstream.hit_count(), 3);
}
```


#### `example_custom_upstream_cancel_on_disconnect`

```rust
#[tokio::test]
async fn example_custom_upstream_cancel_on_disconnect() {
    use support::*;
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let sc = saw_cancel.clone();
    let sc_watch = saw_cancel.clone();
    let upstream = spawn_custom_upstream(move |req: MockReq| {
        let sc = sc.clone();
        async move {
            tokio::select! {
                _ = req.cancel.cancelled() => {
                    sc.store(true, Ordering::SeqCst);
                    return MockResp::status(499);
                }
                _ = tokio::time::sleep(Duration::from_secs(10)) => {
                    return MockResp::text(200, "too slow");
                }
            }
        }
    })
    .await;

    // The mock handler itself awaits 10s; proxy forwards headers after peek (none yet).
    // Client drops its connection after 50ms -> upstream r.Context().Done() fires.
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    let srv = serve_handler(&rig.app).await;
    let client = http_client();
    let url = srv.endpoint("/v1/messages");
    let task = tokio::spawn(async move {
        let _ = client
            .post(url)
            .header("content-type", "application/json")
            .body(r#"{"model":"m","stream":true,"messages":[]}"#)
            .send()
            .await;
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    task.abort();

    let ok = support::wait_until(Duration::from_secs(3), || {
        let sc = sc_watch.clone();
        async move { sc.load(Ordering::SeqCst) }
    })
    .await;
    assert!(ok, "mock handler did not observe req.cancel on client abort");
}
```


#### `example_three_server_mounts`

```rust
#[tokio::test]
async fn example_three_server_mounts() {
    use support::*;
    let upstream = spawn_sync_upstream(|_req| MockResp::text(200, "from-upstream")).await;
    let rig = ProxyRig::builder().upstream(&upstream.base_url).build();

    // 1. Go httptest.NewServer(http.HandlerFunc(handler)) — handler only, all paths forwarded.
    let h_only = serve_handler(&rig.app).await;
    let r1 = http_client_call("GET", &h_only.endpoint("/__logs"), &[], &[]).await;
    assert_eq!(r1.status, 200);
    assert_eq!(r1.text(), "from-upstream");

    // 2. Go runServer mux (logview + handler on DefaultServeMux).
    let mux = serve_main_router(&rig.app).await;
    let r2 = http_client_call("GET", &mux.endpoint("/__logs"), &[], &[]).await;
    assert_eq!(r2.status, 200);
    assert_ne!(r2.text(), "from-upstream");

    // 3. Go httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler))).
    let resp_lane = serve_responses_lane(&rig.app).await;
    let r3 = http_client_call("GET", &resp_lane.endpoint("/v1/responses"), &[], &[]).await;
    assert_eq!(r3.status, 405); // ResponsesHandler only allows POST (and HEAD 200).

    drop((h_only, mux, resp_lane));
}
```


#### `example_responses_lane_translation`

```rust
#[tokio::test]
async fn example_responses_lane_translation() {
    use support::*;
    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-up\",\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi there\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let upstream = spawn_sync_upstream(move |_req| MockResp::sse(sse)).await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });

    let srv = serve_responses_lane(&rig.app).await;
    let out = http_post_json(
        &srv.endpoint("/v1/responses"),
        r#"{"model":"gpt-5-codex","input":"say hi","stream":true}"#,
    )
    .await;
    assert_eq!(out.status, 200, "body: {}", out.text());
    assert!(out.text().contains("response.completed"), "body: {}", out.text());

    let rows = {
        for _ in 0..100 {
            let r = rig.app.recorder.finished.snapshot();
            if !r.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        rig.app.recorder.finished.snapshot()
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].translated, "responses");
}
```


#### `example_chat_and_alpha_lanes`

```rust
#[tokio::test]
async fn example_chat_and_alpha_lanes() {
    use support::*;
    let sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"deepseek-v4-flash\",\"usage\":{\"input_tokens\":4,\"output_tokens\":1}}}\n\nevent: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\nevent: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    let upstream = spawn_sync_upstream(move |_req| MockResp::sse(sse)).await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });

    let chat_srv = serve_chat_lane(&rig.app).await;
    let chat = http_post_json(
        &chat_srv.endpoint("/v1/chat/completions"),
        r#"{"model":"deepseek-v4-flash","messages":[{"role":"user","content":"hi"}],"stream":true}"#,
    )
    .await;
    assert_eq!(chat.status, 200);
    assert!(chat.text().contains("chat.completion"), "chat body: {}", chat.text());
    assert!(chat.text().contains("[DONE]"));

    let cfg = Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "gpt-5*".to_string(),
            model: "deepseek-flash".to_string(),
            claude_search_thinking: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let (up_body, alpha_out, recent) = run_alpha_search_lane(&rig, &cfg, ALPHA_SEARCH_REQ_WITH_HISTORY).await;
    assert!(up_body.contains(r#""type":"adaptive""#), "up_body: {up_body}");
    assert!(up_body.contains(r#""effort":"max""#), "up_body: {up_body}");
    assert!(alpha_out.contains("output"), "alpha_out: {alpha_out}");
    assert!(recent.contains(r#""searchMarker":true"#), "recent: {recent}");
}
```


#### `example_direct_main_pipeline_with_response_control`

```rust
#[tokio::test]
async fn example_direct_main_pipeline_with_response_control() {
    use support::*;
    let sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"m\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    let upstream = spawn_sync_upstream(move |_req| MockResp::sse(sse)).await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });

    let ctrl = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
    assert!(ctrl.supports_down_tap());
    assert!(ctrl.supports_resp_hooks());

    let mut req = make_req(
        "POST",
        "/v1/messages",
        &[("Content-Type", "application/json")],
        br#"{"model":"m","stream":true,"messages":[{"role":"user","content":"hi"}]}"#.to_vec(),
    );
    req.meta.ctrl = Some(ctrl.clone());
    req.meta.translated = TranslatedKind::Responses;

    let resp = call_main_pipeline(&rig.app, req).await.unwrap();
    assert_eq!(resp.status.as_u16(), 200);
    let _collected = collect_proxy_response(resp).await;

    // main_pipeline registered the flight's down_tap on ResponseControl and set search triple.
    assert!(ctrl.down_tap().is_some());
    let triple = ctrl.peek_triple().expect("search triple set on ResponsesTranslate");
    assert_eq!(triple.0, upstream.base_url);

    // ChatTranslate supports down_tap but NOT Responses hooks.
    let chat_ctrl = ResponseControl::new(WriterKind::ChatTranslate);
    assert!(chat_ctrl.supports_down_tap());
    assert!(!chat_ctrl.supports_resp_hooks());
    chat_ctrl.set_search_triple("u", "a", "m");
    assert!(chat_ctrl.peek_triple().is_none());
}
```


#### `example_config_from_struct_and_json`

```rust
#[test]
fn example_config_from_struct_and_json() {
    use support::*;

    // Struct literal pattern: every complex nested route struct implements Default.
    let cfg = Config {
        upstream: "http://default-upstream.example".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: "http://route.example".to_string(),
            api: "sk-route".to_string(),
            model: "target-model".to_string(),
            no_search: true,
            claude_search_thinking: "low".to_string(),
            ..Default::default()
        }],
        search_fallback: Some(SearchRoute {
            url: "http://fallback.example".to_string(),
            model: "search-model".to_string(),
            no_bullshit_on_empty_standalone_search: Some(true),
            ..Default::default()
        }),
        fast_route: Some(FastRoute {
            url: "http://fast.example".to_string(),
            model: "fast-model".to_string(),
            ..Default::default()
        }),
        multimodal_fallback: Some(MultimodalRoute {
            url: "http://vision.example".to_string(),
            model: "vision-model".to_string(),
            ..Default::default()
        }),
        classifier_route: Some(ClassifierRoute {
            url: "http://cls.example".to_string(),
            classifier_thinking: "low".to_string(),
            classifier_thinking_codex: "off".to_string(),
            convert_off2low: "all".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(effective_search_guard(Some(&cfg), Some(&cfg.routes[0]), None) == false);
    assert_eq!(
        cfg.search_fallback.as_ref().unwrap().no_bullshit_on_empty_standalone_search,
        Some(true)
    );

    // JSON pattern: exact Go JSON keys, parsed with p429_config::parse_config.
    let rig = ProxyRig::new_with_config(
        r#"{
  "listen": "127.0.0.1:0",
  "upstream": "http://u.example",
  "max_retries": 2,
  "retry_status_codes": [429, 503],
  "convertAlltoStream": true,
  "compactEffort": "high",
  "routes": [{"pattern": "m*", "url": "http://r.example", "convertOff2Low": "translate", "claudeSearchThinking": "low"}],
  "search_fallback": {"url": "http://sf.example", "model": "sf-model"}
}"#,
    );
    let c = rig.current_config();
    assert!(c.convert_all_to_stream);
    assert_eq!(c.compact_effort, "high");
    assert_eq!(c.retry_status_codes, vec![429, 503]);
    assert_eq!(c.routes[0].convert_off2low, "translate");
    assert_eq!(c.routes[0].claude_search_thinking, "low");
}
```


#### `example_flight_and_stats_inspection`

```rust
#[tokio::test]
async fn example_flight_and_stats_inspection() {
    use support::*;
    let rig = ProxyRig::new();
    let f = rig.app.recorder.new_flight();
    rig.app.recorder.register(f.clone());
    f.set_status(200);
    f.set_models("client-model", "up-model");
    f.bytes.fetch_add(42, Ordering::SeqCst);
    f.append_content(b"upstream-chunk");
    f.append_content_down(b"client-chunk");

    // Field access: atomics via .load(Ordering::SeqCst), inner struct via with_inner or getters.
    assert_eq!(f.bytes.load(Ordering::SeqCst), 42);
    assert_eq!(f.status(), 200);
    assert_eq!(f.with_inner(|i| i.orig_model.clone()), "client-model");
    assert_eq!(f.real_model(), "up-model");
    assert_eq!(f.model_display(), "client-model -> up-model");
    assert_eq!(f.snapshot_content(), b"upstream-chunk");
    assert_eq!(f.snapshot_content_down(), b"client-chunk");
    assert_eq!(f.with_inner(|i| i.gave_up), false);
    assert!(!f.delivered.load(Ordering::SeqCst));

    let snap = f.snapshot();
    assert_eq!(snap.status, 200);

    rig.app.recorder.add_finished(&f);
    let fin = rig.app.recorder.finished.snapshot();
    assert_eq!(fin.len(), 1);
    assert_eq!(fin[0].status, 200);
    assert_eq!(fin[0].model, "client-model -> up-model");

    clear_stats(&rig.app);
    assert!(rig.app.recorder.finished.snapshot().is_empty());
    assert_eq!(rig.app.recorder.stats.bytes_up.load(Ordering::SeqCst), 0);
}
```


#### `example_switch_reload_ui_lang_and_tray`

```rust
#[tokio::test]
async fn example_switch_reload_ui_lang_and_tray() {
    use support::*;
    let rig = ProxyRig::new_with_config(r#"{"listen":"127.0.0.1:0","upstream":"http://a.example"}"#);
    let b_path = rig.temp.write_named("b.json", r#"{"listen":"127.0.0.1:0","upstream":"http://b.example"}"#);

    rig.clear_tray_cfg_channel().await;
    switch_config(&rig.app, &b_path).unwrap();
    assert_eq!(rig.current_config().upstream, "http://b.example");
    assert_eq!(
        rig.app.config.current_config_path().file_name().unwrap(),
        "b.json"
    );
    assert!(rig.app.tray.try_recv_cfg().await.is_some());
    assert!(rig.app.tray.try_recv_cfg().await.is_none());

    // Failed switch posts no notification.
    let err = switch_config(&rig.app, rig.temp.path().join("missing.json"));
    assert!(err.is_err());
    assert!(rig.app.tray.try_recv_cfg().await.is_none());

    // Legacy ui_lang migration + program-settings override.
    rig.temp.write_config("{\n  \"max_retries\": 3,\n  \"upstream\": \"http://x\",\n  \"ui_lang\": \"zh\"\n}\n");
    rig.app.config.set_current_path(&rig.temp.config_path);
    resolve_program_ui_lang(&rig.app);
    assert_eq!(rig.app.platform.current_ui_lang(), "zh");
    assert_eq!(rig.app.config.read_program_setting("ui-lang"), "zh");
    assert_eq!(
        std::fs::read_to_string(&rig.temp.config_path).unwrap(),
        "{\n  \"max_retries\": 3,\n  \"upstream\": \"http://x\"\n}\n"
    );

    assert_eq!(tray_tip(&rig.app.platform, 0, 0, "degraded"), "Proxy429\nidle");
    assert_eq!(tray_tip(&rig.app.platform, 2, 3, "error"), "Proxy429\n⚠ 配置加载失败，未转发任何请求；打开控制台修复\nactive 2\nwaiting 3");
}
```


#### `example_forward_to_sink_direct`

```rust
#[tokio::test]
async fn example_forward_to_sink_direct() {
    use support::*;
    let rig = ProxyRig::new();
    let f = rig.app.recorder.new_flight();
    f.set_models("claude-a", "claude-b");
    let mut headers = HeaderMap::new();
    headers.insert("content-type", HeaderValue::from_static("text/event-stream"));

    let sse = concat!(
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Read\",\"input\":{}}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\\\"a\\\"}\"}}\n\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t2\",\"name\":\"web_search\",\"input\":{}}}\n\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    )
    .as_bytes()
    .to_vec();
    let mut reader = StreamLineReader::from_bytes(sse);
    let mut sink = BufferSink::new();
    forward_to_sink(
        &mut reader,
        &[],
        200,
        &headers,
        &f,
        &rig.app.recorder.stats,
        ForwardOpts::default(),
        &mut sink,
    )
    .await;

    assert_eq!(sink.status, 200);
    assert!(f.delivered.load(Ordering::SeqCst));
    assert_eq!(f.tool_calls_tag(), "[Read*1][web_search*0]");
}
```


#### `example_recorder_parse_adapters`

```rust
#[test]
fn example_recorder_parse_adapters() {
    use support::*;
    let stats = LiveStats::default();
    let mut last_out = 0i64;
    let mut last_in = 0i64;
    let mut last_cr = 0i64;
    let mut last_cc = 0i64;
    let mut saw = false;
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":5,"cache_creation_input_tokens":3,"output_tokens":1}}}"#,
        &mut last_out,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    assert_eq!((last_in, last_cr, last_cc, last_out, saw), (10, 5, 3, 1, false));
    assert_eq!(stats.with_inner(|s| s.cache_read), 5);

    let (i, cr, cc, o, ok) = ParseNonStreamUsage(br#"{"usage":{"input_tokens":143,"cache_read_input_tokens":61568,"cache_creation_input_tokens":7,"output_tokens":5}}"#);
    assert!(ok && i == 143 && cr == 61568 && cc == 7 && o == 5);
    assert_eq!(ParseNonStreamUsage(b"not json").4, false);

    let (ts, ok) = parse_tool_call_start_go(br#"data: {"type":"content_block_start","index":3,"content_block":{"type":"server_tool_use","id":"s1","name":"web_search","input":{"query":"q"}}}"#);
    assert!(ok && ts.index == 3 && ts.name == "web_search");
    assert!(!is_empty_args_json_bytes(&ts.input));

    let (idx, part, ok) = parse_tool_args_delta_go(br#"data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"a\":"}}"#);
    assert!(ok && idx == 2 && part == r#"{"a":"#);

    let (_id, _empty, ok) = parse_responses_tool_done_go(b"not json");
    assert!(!ok);
    assert_eq!(cache_hit_rate(0, 0, 0), "-");
}
```


## Server/mount patterns and Translate handoff cheatsheet

### Go `httptest.NewServer` patterns -> `support::server` helpers

| Go pattern (count in `internal/proxy/*_test.go`) | Rust helper | Notes |
|---|---|---|
| `httptest.NewServer(http.HandlerFunc(handler))` (51 sites) | `serve_handler(&rig.app).await` (aliases `serve_handler_only`, `serve_handler_router`) -> `RunningServer` | Real TCP `127.0.0.1:0`; EVERY path calls `main_next_handler` (outer guards run, `remote_addr = 127.0.0.1:<ephemeral>`); `/__logs` and `/alpha/search` are forwarded upstream. |
| `httptest.NewServer(http.DefaultServeMux)` after `runServer`/`configureConsole` (logview + `/` handler) | `serve_main_router(&rig.app).await` (alias `serve_main_mux`, `start_full_server(&rig.app).await` for production `start_server`) | `logview` 25 `__*` routes + handler fallback. |
| `compactionConsoleServer` (`compaction_test.go:28`): only logview registered on mux | `serve_logview_only(&rig.app).await` (alias `compaction_console_server`) | Only `/__*` routes; other paths 404. |
| `httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler)))` (30 sites) | `serve_responses_lane(&rig.app).await` (or in-process `call_responses_in_process(&rig.app, method, path, body).await`) | Wraps `p429_translate::responses_handler(app.translate.clone(), main_next_handler(&app))`; ResponsesHandler accepts any path if POST. |
| `httptest.NewServer(http.HandlerFunc(translate.ChatCompletionsHandler(handler)))` | `serve_chat_lane(&rig.app).await` (or `call_chat_in_process`) | Same pattern for chat. |
| `httptest.NewServer(http.HandlerFunc(translate.AlphaSearchHandler(handler)))` (`search_alpha_test.go:52`, `search_guard_responses_test.go:230`) | `serve_alpha_lane(&rig.app).await` (or `call_alpha_in_process`, or `run_alpha_search_lane`/`run_alpha_guard_lane`) | **Critical**: main `handler` has NO AlphaSearchHandler; on a handler/main server `/alpha/search` is an ordinary forwarded request. Tests for `/alpha/search` must mount the alpha lane. |
| Dedicated `responses_listen` mux (`translate.ResponsesRouter`) | `serve_responses_router(&rig.app).await` | Routes `/v1/responses`, `/responses`, `/v1/alpha/search`, `/alpha/search`, `/v1/chat/completions`, `/chat/completions`; 404 otherwise. |
| Custom wrapper e.g. `httptest.NewServer(http.HandlerFunc(func(w,r){ handler(w, r.WithContext(ctx)) }))` | `serve_custom_handler(&rig.app, |req: ProxyRequest| async move {...}).await` or in-process `call_main_pipeline` / `call_main_handler` | Use `req.meta = RequestMeta { n2l, translated, search_replay, req_down, alpha_search, ctrl, cancel, .. }`. |
| Custom upstream `httptest.NewServer(http.HandlerFunc(func(w,r){...}))` (~115 sites) | `spawn_custom_upstream(move |req: MockReq| async move { MockResp::... }).await` / `spawn_sync_upstream` | See `support/upstream.rs`. `req.cancel` models `r.Context().Done()`. |

### `remote_addr` and local-only guards

All server helpers attach `ConnectInfo<SocketAddr>` (`127.0.0.1:<ephemeral>`), so `is_local_remote` passes. In-process helpers (`make_req`, `call_handler`, `call_responses_in_process`, `call_logview_router`) default to `DEFAULT_LOCAL_ADDR = "127.0.0.1:12345"`; pass a non-local string via `make_req_remote(..., "10.9.8.7:1234")` or the `remote_addr` argument to test the 403 guards.

### `main_pipeline` direct tests: `RequestMeta` and `ResponseControl`

- `main_next_handler(&app)` runs the 3 outer guards (non-local 403, `HEAD` 200 empty, `/favicon.ico` 204, none creates a Flight) and then `main_pipeline(app, req)`.

- `main_pipeline` never repeats the outer guards. It creates/registers a Flight, sets `meta.translated`, `meta.conv_id`, `meta.think`, `meta.search_replay` (and initial `search_stripped` = `proactive_cutoff` when > 0), `meta.alpha_search`, `meta.req_down`; when `meta.ctrl` is `Some`:

  - `ctrl.set_down_tap(f.clone())` only when `ctrl.supports_down_tap()` (`WriterKind::ResponsesTranslate` or `WriterKind::ChatTranslate`, NOT `Native`/`Capture`).

  - `ctrl.set_search_triple(&upstream, &api, &model)`, `ctrl.set_reasoning_effort(&level)` / `ctrl.clear_reasoning_effort()`, and `ctrl.arm_search_guard(...)` only when `ctrl.supports_resp_hooks()` (`WriterKind::ResponsesTranslate` only).

- `meta.cancel` (`CancellationToken`) is the analog of `r.Context()`: cancelling it triggers the same client-gone path (parallel to dropping the response body).

- `meta.alpha_search = true` tells `main_pipeline` the request came from Codex `/alpha/search` (sets `search_marker`; skips structural standalone detection); `meta.translated = TranslatedKind::ResponsesRaw` selects `responses_api_path(upstream)` as the upstream path.

- `TranslatedKind` enum (`Native`, `Responses`, `ResponsesRaw`, `Chat`, other string via `as_str()`), consts `TRANSLATED_RESPONSES = "responses"`, `TRANSLATED_RESPONSES_RAW = "responses-raw"`, `TRANSLATED_CHAT = "chat"`; `N2LMode::{None, TryOn, Stealth}` with consts `N2L_NONE`, `N2L_TRY_ON`, `N2L_STEALTH`.

- `ResponseControl::new(WriterKind::Native | ResponsesTranslate | ChatTranslate | Capture)`.



## Stage B group partition and endpoint IDs

Source: `tools/coverage/plan/ownership.json`, `proxy_groups.json`, `manifest.json`.

| Fragment | Map file | `go_test` IDs | Endpoint IDs | `assigned_ids` total | `go_subtests` sum |
|---|---|---|---|---|---|
| `p_part1` | `tools/coverage/maps/proxy_p_part1.json` | 50 | `endpoint::POST /v1/messages`, `endpoint::POST /v1/messages/count_tokens` | 52 | 80 |
| `p_part2` | `tools/coverage/maps/proxy_p_part2.json` | 49 | none | 49 | 60 |
| `p_part3` | `tools/coverage/maps/proxy_p_part3.json` | 49 | none | 49 | 6 |
| `p_part4` | `tools/coverage/maps/proxy_p_part4.json` | 49 | none | 49 | 25 |
| `p_part5` | `tools/coverage/maps/proxy_p_part5.json` | 49 | none | 49 | 5 |
| `p_part6` | `tools/coverage/maps/proxy_p_part6.json` | 49 | none | 49 | 19 |
| **Total** | 6 fragments | **295** | **2** | **297** | **195** |

- Total IDs: 295 `go_test` + 2 endpoint = 297; zero proxy tests have `go_baseline_skipped: true` (all run natively on Windows).
- `ownership.json` `proxy_p_part1.json` has `subtest_map: {}`; the two endpoint entries (`endpoint::POST /v1/messages`, `endpoint::POST /v1/messages/count_tokens`) carry `subtest_map: {}` in `manifest.json`. All 6 ownership fragments have empty `subtest_map` (subtets are tracked in the `go_tests[].go_subtests` arrays).
- Tests with non-empty `go_subtests` per group:

  - `p_part1` (80 subtests): `TestClassifierAlreadyTargetPassThrough` (16), `TestClassifierLowOffThenUpgrade` (6), `TestClassifierThinkingPerSource` (3), `TestEffectiveSearchGuardBaseRule` (7), `TestExtractModel` (8), `TestExtractThinkMode` (10), `TestIsTitleRefreshRequest` (19), `TestOnlyEmptySearchResults` (11)
  - `p_part2` (60 subtests): `TestForceAdaptiveEffort` (15), `TestIsCompactionRequest` (24), `TestMaybeRewriteClassifierLow` (3), `TestParseConfigPatternArray` (8), `TestParseConfigVars` (8), `TestRouteEffortShownInModelColumnE2E` (2)
  - `p_part3` (6 subtests): `TestRewriteResponseModel` (6)
  - `p_part4` (25 subtests): `TestLazyApplyClassifierE2E` (4), `TestLazyApplyGuardE2E` (4), `TestLazyApplyResponsesConvertOff2LowE2E` (5), `TestLazyApplyResponsesFallbackThinkingE2E` (5), `TestLazyApplyResponsesThinkingE2E` (4), `TestLazyApplyTextOnlyMultimodalE2E` (3)
  - `p_part5` (5 subtests): `TestFlightSideEndpoints` (5)
  - `p_part6` (19 subtests): `TestClassifierLocalConvertOff2LowWins` (3), `TestDisableThinkingInBody` (4), `TestForwardSearchGuardSkipsNon200AndResponsesOrigin` (3), `TestSearchGuardFallbackResolutionEndToEnd` (3), `TestTrimFinishedLocked` (6)

- `main_test.go` is split across `p_part1` (30 tests, lines 258-3772), `p_part2` (30 tests, lines 205-3754) and `p_part3` (28 tests, lines 28-3452); the `files` `#partN` tags are only source-grouping labels. Each `go_tests[]` entry's `file`/`start_line`/`end_line` (and `tools/coverage/go_test_sources.json`) is exact.


## Golden suite summary

Integration target `crates/proxy/tests/golden_proxy.rs` (one file, five `#[test]` functions, all passing, total **2,207** rows):

| Test name | Golden file | Rows | Shape |
|---|---|---|---|
| `golden_proxy_retry_backoff` | `golden/proxy__retry_backoff.jsonl` | 1,500 | `cfg` 0/1/2 x codes 100..599 x 32 `backoff` entries `{ra, attempt, is_ra, ns, min_ns, max_ns}` via `compute_backoff_with` |
| `golden_proxy_body_analysis` | `golden/proxy__body_analysis.jsonl` | 539 | 32 `want` keys (listed below) |
| `golden_proxy_classifier_policies` | `golden/proxy__classifier_policies.jsonl` | 80 | `policy`, `in_b64` -> `{out_b64, rewritten, tag}` |
| `golden_proxy_misc_pure` | `golden/proxy__misc_pure.jsonl` | 59 | 11 responses_api_path, 6 wire_effort, 20 truncate, 5 first_line, 4 ds_ua, 5 icon, 3 pixels, 1 tray_text, 4 tray_tip |
| `golden_proxy_peek_and_headers` | `golden/proxy__peek_and_headers.jsonl` | 29 | 28 `in_b64`/`max_bytes` -> `{peek_b64, rest_b64}` + 1 `copy_headers` |

`proxy__body_analysis` `want` keys (32, verified against the JSONL): `apply_cls_edits_b64`, `cls_shape`, `cls_tags`, `detect_classifier`, `disable_thinking`, `extract_conv_id`, `extract_model`, `extract_think_mode`, `first_sys_text`, `force_adaptive_high`, `force_stream_b64`, `get_model`, `get_stream`, `has_image`, `has_search_marker`, `has_web_search`, `inject_after_marker`, `is_compaction`, `is_fast_request`, `is_legacy_title`, `is_standalone_search`, `is_title_refresh`, `last_user_text`, `locate_resp_model`, `maybe_rewrite_cls`, `only_empty_search`, `remove_speed_b64`, `replace_model_b64`, `rewrite_resp_model`, `rewrite_search_thinking`, `search_query`, `summary_level_config`.


Schema corrections vs `docs/contracts/09-proxy.md` prose (the JSONL data and compiled `src/` win):

- `proxy__body_analysis` has **32** `want` keys (not 34).
- `proxy__peek_and_headers` has **28** `in_b64` rows plus **1** `copy_headers` row (index 28).
- `trayTip` only prepends a config line for `"error"` and `"warn"`; `"ok"`/`"degraded"` produce plain `Proxy429\nidle`.


Run: `cargo test -p p429-proxy --locked --offline --test golden_proxy`.


## Cross-Crate Issues

None. No bugs found in `pipeline`, `config`, `jsonutil`, `platform`, `recorder`, `translate`, `logview`, `testkit`, or `p429-proxy` dependencies.

Documentation-only mismatches (contract prose vs compiled crates; compiled crates win):

- `p429_config::effective_search_guard(c: Option<&Config>, route: Option<&RouteRule>, fallback: Option<&SearchRoute>) -> bool` takes 3 args (one sentence in `09-proxy.md` addendum mentions 1 arg).

- `NextHandler` is `Arc<dyn Fn(ProxyRequest) -> SharedFut<Result<ProxyResponse, ProxyError>> + Send + Sync>` where `SharedFut<T> = futures::future::BoxFuture<'static, T>` (not `axum::response::Response`).

- `p429_config::Config::default()` is the Go `&config.Config{}` zero literal (not `parse_config` defaults); `salvage_config` supplies the degraded `listen = "127.0.0.1:8080"`.

Local workarounds (no other crate edited):

- `#[doc(hidden)] pub extern crate anyhow;` in `crates/proxy/src/lib.rs` anchors the unused direct dependency without editing `Cargo.toml`.

- `tests/support/fixtures.rs` `strconv_quote` reproduces Go's `strconvQuote` (only `\` and `"`), not `go_json_quote`, so `searchGuardUpstreamSSE` payloads are byte-exact.

- `tests/support/upstream.rs` `StreamCancelOnDrop` cancels `MockReq.cancel` when the response body stream is dropped before EOF (peer disconnect), and `spawn_custom_upstream` cancels it when the handler future is dropped; `close_early` inserts a 25 ms delay before `Fail` so the error frame is observed mid-stream rather than merged into HEADERS.
