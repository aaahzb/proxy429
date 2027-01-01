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

## 10. `p429-mock429` (`crates/mock429/src/main.rs`) and `p429-testkit` (`crates/testkit/src/lib.rs`)

`mock429` bin-only crate (`Cargo.toml` `[[bin]] name = "mock429" path = "src/main.rs"` + `[package] autolib = false`): axum `any` handler on `127.0.0.1:9099` (optional env `MOCK429_LISTEN` to override for parallel smoke runs — smoke passes env `MOCK429_LISTEN=127.0.0.1:<port>`; default 9099 matches Go `test/mock_429.go`). Mode from `?mode=` else path prefix `/ok/` `/think/` `/bodyerr/` `/search/` `/slow/` default `429`; logs `thinking`, `reasoning_effort`, `max_tokens`, top-level key order; echoes request `model` into `message_start.model`; exact SSE bodies per Go `mock_429.go` (`bodyerr` -> 200 SSE `event: error` rate_limit_error; `ok`/`slow` -> normal SSE with 1.5s hold after `message_start` on `slow`; `think` -> leading thinking block; `search` -> `server_tool_use` + `web_search_tool_result` + summary text; default `429` -> HTTP 429 JSON error).

`p429-testkit` deps: `axum`, `tokio`, `reqwest`, `serde_json`, `tempfile`, `bytes`, `http`, `futures`, `p429-pipeline` ONLY (NO `proxy`/`translate`/`recorder`/`logview` -> never creates a dev-dependency cycle; every crate can put `p429-testkit = { path = "../testkit" }` in `[dev-dependencies]` safely).
```rust
pub struct MockUpstream { pub base_url: String, pub requests: Arc<Mutex<Vec<RecordedRequest>>>, pub hits: Arc<AtomicUsize>, addr: SocketAddr, handle: tokio::task::JoinHandle<()> }
pub struct RecordedRequest { pub method: String, pub path: String, pub query: Option<String>, pub headers: HeaderMap, pub body: Vec<u8> }
pub enum MockReply { Static { status: u16, headers: Vec<(String, String)>, chunks: Vec<(Bytes, std::time::Duration)> }, CloseEarly { status: u16, headers: Vec<(String, String)>, chunks: Vec<(Bytes, std::time::Duration)> }, HangHeaders { until: std::time::Duration } }
// chunks = (bytes_to_write, delay_AFTER_this_chunk_before_next); CloseEarly drops connection WITHOUT completing terminal chunk (raw TCP write or stream error mid-body: use axum Body::from_stream yielding Err(io::Error) to trigger hyper connection reset / incomplete body!).
pub struct MockBuilder { /* Vec or closure */ }
impl MockUpstream {
    pub async fn start(reply_fn: impl Fn(&RecordedRequest) -> MockReply + Send + Sync + 'static) -> Self; // binds 127.0.0.1:0 synchronously before returning; router any("/{*path}") + root so all paths hit reply_fn
    pub async fn scripted(steps: Vec<MockReply>) -> Self; // cycles last step when exhausted (or repeat_last=false configurable via start_scripted(steps, repeat_last: bool))
    pub fn base_url(&self) -> &str; pub fn bodies(&self) -> Vec<Vec<u8>>; pub fn hit_count(&self) -> usize;
}
impl Drop for MockUpstream { fn drop(&mut self) { self.handle.abort(); } } // JoinHandle::abort is sync & safe in Drop (stops listener accept loop & server)

pub struct TempConfigDir { pub dir: tempfile::TempDir, pub config_path: std::path::PathBuf, pub active_config: std::path::PathBuf, pub program_settings: std::path::PathBuf, pub heat_file: std::path::PathBuf }
impl TempConfigDir { pub fn new(initial_json: &str) -> Self; pub fn write_config(&self, json: &str); pub fn write_named(&self, name: &str, json: &str) -> std::path::PathBuf; }

pub fn local_req(method: &str, path_and_query: &str, body: impl Into<Bytes>) -> axum::extract::Request; // sets ConnectInfo("127.0.0.1:12345") into request extensions (and uri path+query)
pub fn remote_req(method: &str, path_and_query: &str, remote: &str, body: impl Into<Bytes>) -> axum::extract::Request; // ConnectInfo(remote.parse().unwrap())
pub async fn oneshot_body(router: axum::Router<()>, req: axum::extract::Request) -> (u16, HeaderMap, Vec<u8>); // tower::ServiceExt::oneshot (tower dev-dep feature "util"), axum::body::to_bytes(b, 64<<20)

pub fn test_sse_all_blocks() -> String; // verbatim port of translate/testhelpers_test.go SSE fixture (all block types)
pub fn sse_event(event: &str, data: &str) -> String; // `event: {event}\ndata: {data}\n\n`
pub fn parse_sse_events(raw: &str) -> Vec<(String, String)>; // ignores comments `: ...`, merges multi-line data with `\n`
pub async fn read_chunk_timeout(s: &mut ByteStream, dur: std::time::Duration) -> Result<Option<Bytes>, elapsed>; // timing assertions with generous CI margins

// Child process env & shell discovery (never mutate parent std::env):
pub fn child_env_base(overrides: &[( &str, &str )]) -> Vec<(std::ffi::OsString, std::ffi::OsString)>; // env_with_overrides case-insensitive (uppercase) dedupe like Go
pub fn powershell_exe() -> Option<std::path::PathBuf>; // Windows `where powershell.exe` / known System32 path, else None
pub fn find_msys_sh() -> Option<std::path::PathBuf>; // returns first MSYS shell on PATH / git exec dirs passing `-c "[ -d /c/Windows ]"` (never System32 WSL bash; may be GNU bash or POSIX sh — do not assume BASH_VERSION is set)
pub fn find_msys_bash() -> Option<std::path::PathBuf>; // alias to find_msys_sh(). Never copy sh.exe/bash.exe to another directory (MSYS derives its root/fstab from the executable path under usr/bin).
// .sh invocation and child env rules: docs/porting/PORTING_GUIDE.md §5 (invoke `<sh> <msys_path(script)>` with script_child_env).
pub fn script_child_env(home: Option<&std::path::Path>, stub_dirs: &[&std::path::Path], overrides: &[(&str, &str)]) -> Vec<(std::ffi::OsString, std::ffi::OsString)>; // PATH=<stubs>:/usr/local/bin:/usr/bin:/bin in MSYS form, HOME=msys_path(home), preserves SystemRoot/TEMP/TMP via child_env_base
pub fn run_command_timeout(program: &std::ffi::OsStr, args: &[std::ffi::OsString], env: &[(std::ffi::OsString, std::ffi::OsString)], cwd: Option<&std::path::Path>, stdin_bytes: &[u8], dur: std::time::Duration) -> std::io::Result<std::process::Output>; // async (tokio::process) with kill_on_drop, concurrent stdin write + stdout/stderr drain, timeout kills child and returns ErrorKind::TimedOut
pub fn toml_python_argv() -> Option<Vec<std::ffi::OsString>>; // [python3|python, -I, -c, "import sys, tomllib; tomllib.load(open(sys.argv[1], 'rb'))"]
pub fn node_exe() -> Option<std::path::PathBuf>; // node on PATH (present on host; tests still keep Go's string backstop when None)
```
Also in `testkit` (feature `"e2e"`, default ON, used ONLY by `p429-proxy` dev-deps? If `testkit` feature depends on `p429-proxy` and `p429-proxy` dev-depends on `testkit` with `features=["e2e"]`, that creates a Cargo dev-cycle — avoid completely: put `ProxyRig` in `crates/proxy/src/test_rig.rs` under `#[cfg(feature = "test-rig")]`? Even simpler: put `ProxyRig` in `crates/proxy/tests/support/mod.rs` (shared by all `crates/proxy/tests/*.rs` integration test files via `mod support;`) and unit-test rig helper inside `crates/proxy/src/tests/support.rs` (`#[cfg(test)] mod tests;` in `lib.rs`). `testkit` stays dependency-free of internal crates beyond `p429-pipeline` -> ZERO dev-cycles anywhere.)
`ProxyRig` (in `crates/proxy/tests/support/mod.rs` and mirrored for `src/tests/` via `include!` or shared `src/test_support.rs` compiled `#[cfg(any(test, feature = "test-support"))]`): constructs isolated `TempConfigDir`, `AppState::new(cfg, temp_config_path, true, ...)` with `UpstreamClient` built for test `header_timeout`, `wire_console_deps`, `start_server(app, Some("127.0.0.1:0"))` (real TCP) OR direct `main_router(app)` `oneshot` (in-process), plus `responses_router(app.translate.clone(), main_next_handler(&app))` on ephemeral port or `responses_handler(app.translate.clone(), main_next_handler(&app))` direct `NextHandler` call (`serve_in_process(next, method, path, headers, body)` helper: constructs `ProxyRequest` with `remote_addr = "127.0.0.1:1234"`, calls `next(req).await`, collects `resp.collect(64<<20).await`). Teardown (`Drop`): shuts down `TranslateState` responses listener (`shutdown_responses_server()`), cancels `AppState` tasks (`AppState` holds a root `CancellationToken` cancelled on drop via a `Drop` guard struct inside `AppState` so spawned retry/watch/saver tasks all stop), closes `ServerHandle`.


## Note on Wave 0

`p429-pipeline`, `p429-testkit`, `p429-mock429`, and `p429-docgen` are implemented by the parent integrator in Wave 0 before fan-out (or `docgen` by the docgen worker — check your brief). Workers must NOT edit `crates/pipeline`, `crates/testkit`, `crates/mock429` (except `p429-docgen` worker's `doc_generated.rs` generation and docgen worker scope).
