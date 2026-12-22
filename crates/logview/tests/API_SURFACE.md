# `p429-logview` Stage A API Surface (FROZEN for Stage B)

This document is the authoritative, verified interface contract between Stage A (`src/` production owner and shared `tests/support/` owner) and the three parallel Stage B test workers:

- `l_scripts` -> `crates/logview/tests/l_scripts.rs` and `tools/coverage/maps/logview_l_scripts.json`
- `l_api_lang` -> `crates/logview/tests/l_api_lang.rs` and `tools/coverage/maps/logview_l_api_lang.json`
- `l_page_grok_doc` -> `crates/logview/tests/l_page_grok_doc.rs` and `tools/coverage/maps/logview_l_page_grok_doc.json`

Every signature below was extracted programmatically from the compiling Rust source files in this crate (zero compile errors, zero warnings; all 10 `--lib` unit tests and all 9 `support_smoke` integration tests pass with 0 ignored). Where prose earlier in `docs/contracts/08-logview.md` conflicts with the bottom `## Verified cross-crate Rust signatures` section or with this file, **this file and compiled code win** (canonical handlers take `state: &LogviewState, req: p429_pipeline::ProxyRequest` and return `p429_pipeline::ProxyResponse` — not `Arc`/`axum::response::Response`).

Stage B rules (from `docs/TEST_FANOUT_RECIPE.md` and `docs/PORTING_GUIDE.md` §8):
- Read all Go test bodies from `.baseline/go-src/internal/logview/<file>.go` (NEVER touch `D:\SynologyDrive\...`).
- Do **not** edit `src/**`, `tests/support/**`, `Cargo.toml`, `Cargo.lock`, `tests/support_smoke.rs`, other groups' `tests/*.rs`, `tools/coverage/manifest.json`, or `tools/coverage/plan/*`. Only create/edit your own `tests/<group>.rs` (plus `tests/<group>_blocked.rs` if a proven `src/` bug exists) and your own `tools/coverage/maps/<your_fragment>.json`. Scratch Python scripts go in `.baseline/tmp-<group>/` and must be deleted when done.
- Run ONLY your target during fan-out (`cargo test -p p429-logview --locked --offline --test <group>`), never bare `cargo test -p p429-logview` while sibling `tests/*.rs` files are half-written. Run your target twice to green, get names with `-- --list`, and never pass `--test-threads=1`.
- Parallel safety: NEVER call `std::env::set_var`/`remove_var`/`set_current_dir`, never use fixed ports (bind `127.0.0.1:0`), never share mutable global state. Always create a fresh `new_rig()` per test (or `#[tokio::test]` + fresh tempdirs) and pass isolated env slices to child processes via `script_harness` helpers (which never mutate parent env).
- `.sh` tests MUST run for real on this machine via MSYS `sh.exe` (`script_harness::msys_sh()` = `C:\Users\aaahzb\AppData\Local\Programs\Git\usr\bin\sh.exe`), never skipped, `status: "verified"`, never `verified_skip`.

---

## Public and test_internals API surface

Crate name in Rust code: `p429_logview`. Common imports used below:
`use p429_logview as lv; use p429_pipeline::{ProxyRequest, ProxyResponse};`

### 1. Crate root (`src/lib.rs` and `src/doc_generated.rs` re-exports)

`pub mod doc_generated;` (file `src/doc_generated.rs` is frozen — never edit or regenerate it). Constants:
- `pub const LOG_VIEWER_DOC_ZH: &str` (`src/doc_generated.rs:2`)
- `pub const LOG_VIEWER_DOC_EN: &str` (`src/doc_generated.rs:528`)
- Re-exported at crate root: `p429_logview::LOG_VIEWER_DOC_ZH`, `p429_logview::LOG_VIEWER_DOC_EN`.

`pub use` re-exports at `p429_logview::` root (so `p429_logview::Deps`, `p429_logview::handle_config_post`, `p429_logview::FlightInfo`, etc. all work directly):
```rust
pub use doc_generated::{LOG_VIEWER_DOC_EN, LOG_VIEWER_DOC_ZH};
pub use logview::{ Deps, LogviewState, ReloadFn, SwitchFn, ALL_ROUTE_PATHS, CLEAR_LOGS_PATH, CLAUDE_SETUP_PS1_PATH, CLAUDE_SETUP_SH_PATH, CODEX_SETUP_PS1_PATH, CODEX_SETUP_SH_PATH, CONFIGS_PATH, CONFIG_PATH, DEL_CONFIG_PATH, FINISHED_CAP_PATH, FLIGHT_PATH, FLIGHT_REQ_PATH, GROK_SETUP_PS1_PATH, GROK_SETUP_SH_PATH, HIJACK_DISMISS_PATH, LAZY_PREVIEW_PATH, LINEAGE_PATH, LOG_DATA_PATH, NEW_CONFIG_PATH, RECENT_FLIGHTS_PATH, RELOAD_PATH, RENAME_CONFIG_PATH, RESET_STATS_PATH, SWITCH_PATH, UI_LANG_PATH, VIEWER_PATH, };
pub use claude::{ claude_script_response, claude_setup_ps1_handler, claude_setup_sh_handler, handle_claude_script, handle_claude_setup_ps1, handle_claude_setup_sh, CLAUDE_PS1_ANCHORS, CLAUDE_PS1_TEMPLATE, CLAUDE_SH_ANCHORS, CLAUDE_SH_TEMPLATE, CLAUDE_SETUP_PS1, CLAUDE_SETUP_SH, };
pub use codex::{ codex_script_response, codex_setup_ps1_handler, codex_setup_sh_handler, handle_codex_script, handle_codex_setup_ps1, handle_codex_setup_sh, CODEX_PS1_ANCHORS, CODEX_PS1_TEMPLATE, CODEX_SH_ANCHORS, CODEX_SH_TEMPLATE, CODEX_SETUP_PS1, CODEX_SETUP_SH, };
pub use config::{ handle_config, handle_config_get, handle_config_post, handle_configs, handle_del_config, handle_new_config, handle_reload, handle_rename_config, handle_switch, valid_config_name, valid_config_name_bool, config_get_handler, config_handler, config_post, config_post_handler, configs_handler, del_config_handler, new_config_handler, reload_handler, rename_config_handler, switch_handler, };
pub use gojson::{go_json_encode, go_json_marshal, go_query_get};
pub use grok::{ grok_script_response, grok_setup_ps1_handler, grok_setup_sh_handler, handle_grok_script, handle_grok_setup_ps1, handle_grok_setup_sh, GROK_PS1_ANCHORS, GROK_PS1_TEMPLATE, GROK_SH_ANCHORS, GROK_SH_TEMPLATE, GROK_SETUP_PS1, GROK_SETUP_SH, };
pub use logview::{ handle_log_viewer, handle_ui_lang, log_viewer_handler, ui_lang_handler, };
pub use page::{ en_html_repl, en_think_repl, render_log_viewer_en, render_log_viewer_zh, EN_THINK_REPL, LOG_VIEWER_HTML, };
pub use preview::{handle_lazy_apply_preview, lazy_apply_preview_handler};
pub use scripts::{ bake_script_anchors, legacy_setup_action, serve_script_template, setup_window_query, ScriptKind, };
pub use status::{ is_cache_side_flight, is_cache_side_row, pick_flight_side, pick_flight_side_opt, system_time_diff_ns, CacheAgeChild, FlightInfo, LineageModelTotal, LineageResponse, LineageUsageRow, LogData, clear_logs_handler, finished_cap_handler, flight_handler, flight_req_handler, handle_clear_logs, handle_finished_cap, handle_flight, handle_flight_req, handle_hijack_dismiss, handle_lineage, handle_log_data, handle_recent_flights, handle_reset_stats, hijack_dismiss_handler, lineage_handler, log_data_handler, recent_flights_handler, reset_stats_handler, };
pub use crate::config::{read_config_template, valid_config_name_bool};
pub use crate::extract_js_func;
pub use crate::go_test_source_text;
pub use crate::gojson::{ decode_go_flat_struct, decode_lang_body, decode_name_body, decode_n_body, decode_old_new_body, parse_u64_base10, read_first_value_span, DecodedField, FieldKind, };
pub use crate::gojson::{go_json_encode, go_json_marshal, go_query_get};
pub use crate::logview::{go_filepath_base, go_filepath_dir, json_response, ALL_ROUTE_PATHS};
pub use crate::page::{ en_html_repl, en_replacer_ordered_pairs, en_think_repl, render_log_viewer_en, render_log_viewer_zh, EN_THINK_REPL, LOG_VIEWER_HTML, };
pub use crate::doc_generated::{LOG_VIEWER_DOC_EN, LOG_VIEWER_DOC_ZH};
pub use crate::scripts::{ bake_script_anchors, legacy_setup_action, serve_script_template, setup_window_query, ScriptKind, BASE_URL_ERR, CACHE_PARAM_ERR, SETUP_ACTION_ERR, SETUP_WINDOW_COMPACT_ERR, SETUP_WINDOW_CTX_ERR, };
pub use crate::status::{ is_cache_side_flight, is_cache_side_row, pick_flight_side, pick_flight_side_opt, system_time_diff_ns, CacheAgeChild, FlightInfo, LineageModelTotal, LineageResponse, LineageUsageRow, LogData, };
```

Direct items defined in `src/lib.rs`:
```rust
pub const AXUM_MAX_BODY: usize = 64 * 1024 * 1024;

pub async fn handle_proxy(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    match req.path() {
        VIEWER_PATH => handle_log_viewer(state, req).await,
        LOG_DATA_PATH => handle_log_data(state, req).await,
        CONFIG_PATH => handle_config(state, req).await,
        RELOAD_PATH => handle_reload(state, req).await,
        LAZY_PREVIEW_PATH => handle_lazy_apply_preview(state, req).await,
        CONFIGS_PATH => handle_configs(state, req).await,
        SWITCH_PATH => handle_switch(state, req).await,
        NEW_CONFIG_PATH => handle_new_config(state, req).await,
        CODEX_SETUP_PS1_PATH => handle_codex_setup_ps1(state, req).await,
        CODEX_SETUP_SH_PATH => handle_codex_setup_sh(state, req).await,
        GROK_SETUP_PS1_PATH => handle_grok_setup_ps1(state, req).await,
        GROK_SETUP_SH_PATH => handle_grok_setup_sh(state, req).await,
        CLAUDE_SETUP_PS1_PATH => handle_claude_setup_ps1(state, req).await,
        CLAUDE_SETUP_SH_PATH => handle_claude_setup_sh(state, req).await,
        RENAME_CONFIG_PATH => handle_rename_config(state, req).await,
        DEL_CONFIG_PATH => handle_del_config(state, req).await,
        RESET_STATS_PATH => handle_reset_stats(state, req).await,
        CLEAR_LOGS_PATH => handle_clear_logs(state, req).await,
        FLIGHT_PATH => handle_flight(state, req).await,
        FLIGHT_REQ_PATH => handle_flight_req(state, req).await,
        RECENT_FLIGHTS_PATH => handle_recent_flights(state, req).await,
        LINEAGE_PATH => handle_lineage(state, req).await,
        FINISHED_CAP_PATH => handle_finished_cap(state, req).await,
        UI_LANG_PATH => handle_ui_lang(state, req).await,
        HIJACK_DISMISS_PATH => handle_hijack_dismiss(state, req).await,
        _ => http_plain_error(404, "404 page not found"),
    }
}

pub async fn handle_http(
    state: &LogviewState,
    method: Method,
    path_and_query: &str,
    headers: HeaderMap,
    body: Bytes,
    remote_addr: &str,
) -> ProxyResponse {
    let mut req = ProxyRequest::new(method, path_and_query, body);
    req.headers = headers;
    req.remote_addr = remote_addr.to_string();
    handle_proxy(state, req).await
}

pub fn router(state: Arc<LogviewState>) -> axum::Router<()> {
    let mut r = axum::Router::new();
    for path in ALL_ROUTE_PATHS {
        r = r.route(path, axum::routing::any(axum_entry));
    }
    r.with_state(state)
}

pub fn extract_js_func(src: &str, name: &str) -> Option<String> {
    let pat = format!("function {name}(");
    let b = src.as_bytes();
    let start = b
        .windows(pat.len())
        .position(|w| w == pat.as_bytes())?;
    let mut depth: i64 = 0;
    let mut i = start;
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' => {
                let q = b[i];
                i += 1;
                while i < b.len() {
                    if b[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b[i] == q {
                        break;
                    }
                    i += 1;
                }
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(String::from_utf8_lossy(&b[start..i + 1]).into_owned());
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

pub fn go_test_source_text(go_name: &str) -> Option<String> {
    let base = go_name.rsplit(['/', '\\']).next().unwrap_or(go_name);
    const CODEX_RS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/codex.rs"));
    const GROK_RS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/grok.rs"));
    const CLAUDE_RS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/claude.rs"));
    const LOGVIEW_RS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/logview.rs"));
    const LIB_RS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs"));
    const CONFIG_RS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/config.rs"));
    const STATUS_RS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/status.rs"));
    const PREVIEW_RS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/preview.rs"));
    const SCRIPTS_RS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/scripts.rs"));
    const PAGE_RS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/page.rs"));
    const DOC_RS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/doc_generated.rs"));
    match base {
        "codex.go" => Some(CODEX_RS.to_string()),
        "grok.go" => Some(GROK_RS.to_string()),
        "claude.go" => Some(CLAUDE_RS.to_string()),
        "logview.go" => Some(format!("{LOGVIEW_RS}\n{LIB_RS}")),
        "config.go" => Some(CONFIG_RS.to_string()),
        "status.go" => Some(STATUS_RS.to_string()),
        "preview.go" => Some(PREVIEW_RS.to_string()),
        "scripts.go" => Some(SCRIPTS_RS.to_string()),
        "page.go" => Some(format!("{PAGE_RS}\n{LOG_VIEWER_HTML}")),
        "doc.go" => Some(DOC_RS.to_string()),
        _ => None,
    }
}
```

Notes on crate-root entry points:
- `handle_proxy(state: &LogviewState, req: ProxyRequest) -> ProxyResponse`: exact `req.path()` match over all 25 route paths; unknown path -> `http_plain_error(404, "404 page not found")` (`status 404`, `Content-Type: text/plain; charset=utf-8`, `X-Content-Type-Options: nosniff`, body `"404 page not found\n"`).
- `handle_http(state, method: http::Method, path_and_query: &str, headers: http::HeaderMap, body: bytes::Bytes, remote_addr: &str) -> ProxyResponse`: builds `ProxyRequest` with exact `.remote_addr = remote_addr.to_string()` and calls `handle_proxy`.
- `router(state: std::sync::Arc<LogviewState>) -> axum::Router<()>`: mounts all 25 `ALL_ROUTE_PATHS` with `axum::routing::any` and NO fallback. Reads `ConnectInfo<SocketAddr>` from request extensions (`to_string()`) or `""` if absent -> non-local/missing `ConnectInfo` gets `403`. `/__config/` trailing slash does NOT match (axum default 404 with empty body — matches Go ServeMux non-slash pattern falling through to proxy `/` handler when merged, or `404 page not found` body under `handle_proxy`).
- `extract_js_func(src: &str, name: &str) -> Option<String>`: **exact Go `extractJSFunc` (`parse_test.go:11-43`)** — searches `function <name>(`, tracks brace depth skipping `'...'`/`"..."` strings with `\` escapes, returns `src[start..=close_brace]` (UTF-8 lossy on byte slice). Identical result to `p429_testkit::extract_js_func` on `parseSSEHTML` (verified in smoke test); for `parse_test.go` ports use `lv::extract_js_func` or `support::js_extract`.
- `go_test_source_text(go_name: &str) -> Option<String>`: see `## Source file mapping for Go os.ReadFile tests`.

### 2. Path constants, `Deps`, `LogviewState` (`src/logview.rs`, all re-exported at root)

All 25 `pub const ...: &str` constants plus `ALL_ROUTE_PATHS: [&str; 25]` and types/handlers in `src/logview.rs`:
```rust
pub const VIEWER_PATH: &str = "/__logs";

pub const LOG_DATA_PATH: &str = "/__logs/data";

pub const CONFIG_PATH: &str = "/__config";

pub const RELOAD_PATH: &str = "/__reload";

pub const LAZY_PREVIEW_PATH: &str = "/__lazyapply";

pub const CONFIGS_PATH: &str = "/__configs";

pub const SWITCH_PATH: &str = "/__switch";

pub const NEW_CONFIG_PATH: &str = "/__newconfig";

pub const CODEX_SETUP_PS1_PATH: &str = "/__codexsetup.ps1";

pub const CODEX_SETUP_SH_PATH: &str = "/__codexsetup.sh";

pub const GROK_SETUP_PS1_PATH: &str = "/__groksetup.ps1";

pub const GROK_SETUP_SH_PATH: &str = "/__groksetup.sh";

pub const CLAUDE_SETUP_PS1_PATH: &str = "/__claudesetup.ps1";

pub const CLAUDE_SETUP_SH_PATH: &str = "/__claudesetup.sh";

pub const RENAME_CONFIG_PATH: &str = "/__renameconfig";

pub const DEL_CONFIG_PATH: &str = "/__delconfig";

pub const RESET_STATS_PATH: &str = "/__resetstats";

pub const CLEAR_LOGS_PATH: &str = "/__clearlogs";

pub const FLIGHT_PATH: &str = "/__flight";

pub const FLIGHT_REQ_PATH: &str = "/__flightreq";

pub const RECENT_FLIGHTS_PATH: &str = "/__recentflights";

pub const LINEAGE_PATH: &str = "/__lineage";

pub const FINISHED_CAP_PATH: &str = "/__finishedcap";

pub const UI_LANG_PATH: &str = "/__uilang";

pub const HIJACK_DISMISS_PATH: &str = "/__hijackdismiss";

pub const ALL_ROUTE_PATHS: [&str; 25] = [
    VIEWER_PATH,
    LOG_DATA_PATH,
    CONFIG_PATH,
    RELOAD_PATH,
    LAZY_PREVIEW_PATH,
    CONFIGS_PATH,
    SWITCH_PATH,
    NEW_CONFIG_PATH,
    CODEX_SETUP_PS1_PATH,
    CODEX_SETUP_SH_PATH,
    GROK_SETUP_PS1_PATH,
    GROK_SETUP_SH_PATH,
    CLAUDE_SETUP_PS1_PATH,
    CLAUDE_SETUP_SH_PATH,
    RENAME_CONFIG_PATH,
    DEL_CONFIG_PATH,
    RESET_STATS_PATH,
    CLEAR_LOGS_PATH,
    FLIGHT_PATH,
    FLIGHT_REQ_PATH,
    RECENT_FLIGHTS_PATH,
    LINEAGE_PATH,
    FINISHED_CAP_PATH,
    UI_LANG_PATH,
    HIJACK_DISMISS_PATH,
];

pub type ReloadFn = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

pub type SwitchFn = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

pub struct Deps {
    pub version: String,
    pub reload_config: ReloadFn,
    pub switch_config: SwitchFn,
    pub clear_stats: Arc<dyn Fn() + Send + Sync>,
    pub tray_cfg_changed: Arc<dyn Fn() + Send + Sync>,
}

pub struct LogviewState {
    pub config: Arc<ConfigState>,
    pub recorder: Arc<RecorderState>,
    pub platform: Arc<PlatformState>,
    deps: RwLock<Deps>,
}

pub fn json_response(bytes: Vec<u8>, no_store: bool) -> ProxyResponse {
    let mut r = ProxyResponse::from_parts(200, http::HeaderMap::new(), bytes);
    r.headers.insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    if no_store {
        r.headers.insert(
            http::header::CACHE_CONTROL,
            http::HeaderValue::from_static("no-store"),
        );
    }
    r
}

pub fn go_filepath_base(p: &Path) -> String {
    let s = p.to_string_lossy();
    if s.is_empty() {
        return ".".to_string();
    }
    let trimmed = s.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return if cfg!(windows) { "\\".to_string() } else { "/".to_string() };
    }
    match trimmed.rfind(['/', '\\']) {
        Some(idx) if idx + 1 < trimmed.len() => trimmed[idx + 1..].to_string(),
        _ => trimmed.to_string(),
    }
}

pub fn go_filepath_dir(p: &Path) -> String {
    match p.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_string_lossy().into_owned(),
        _ => ".".to_string(),
    }
}

pub async fn handle_log_viewer(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let page = if state.platform.current_ui_lang() == "en" {
        render_log_viewer_en(LOG_VIEWER_HTML)
    } else {
        render_log_viewer_zh(LOG_VIEWER_HTML)
    };
    let version = state.deps().version;
    let page = page.replacen("__VERSION__", &version, 1);
    let mut r = ProxyResponse::from_parts(200, http::HeaderMap::new(), page.into_bytes());
    r.headers.insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/html; charset=utf-8"),
    );
    r.headers.insert(
        http::header::CACHE_CONTROL,
        http::HeaderValue::from_static("no-store"),
    );
    r
}

pub async fn handle_ui_lang(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method == http::Method::GET {
        let setting = state.config.read_program_setting("ui-lang");
        let source = if setting == "zh" || setting == "en" {
            "program"
        } else {
            "system"
        };
        return json_response(
            go_json_encode(&serde_json::json!({
                "ok": true,
                "lang": state.platform.current_ui_lang(),
                "source": source,
            })),
            false,
        );
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    let lang = match decode_lang_body(&req.body) {
        Ok(l) => l,
        Err(e) => return http_plain_error(400, &format!("failed to parse JSON: {e}")),
    };
    if !lang.is_empty() && lang != "zh" && lang != "en" {
        return http_plain_error(400, "lang must be zh / en / empty (follow system)");
    }
    if let Err(e) = state.config.write_program_setting("ui-lang", &lang) {
        return http_plain_error(500, &format!("failed to write program settings: {e}"));
    }
    state.platform.apply_ui_lang(&lang);
    state.recorder.log_line(&format!(
        "[lang] UI language switched to {} ({})",
        state.platform.current_ui_lang(),
        p429_config::PROGRAM_SETTINGS_FILE
    ));
    json_response(
        go_json_encode(&serde_json::json!({
            "ok": true,
            "lang": state.platform.current_ui_lang(),
        })),
        false,
    )
}

pub async fn log_viewer_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_log_viewer(state, req).await
}

pub async fn ui_lang_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_ui_lang(state, req).await
}
```

Inherent methods on `Deps` and `LogviewState`:
```rust
// impl Deps
    pub fn noop() -> Self

// impl LogviewState
    pub fn new( config: Arc<ConfigState>, recorder: Arc<RecorderState>, platform: Arc<PlatformState>, ) -> Self
    pub fn configure(&self, d: Deps)
    pub fn deps(&self) -> Deps
```
(Also `impl Default for Deps`: `version = String::new()`, `reload_config`/`switch_config` return `Ok(())`, `clear_stats`/`tray_cfg_changed` are no-ops — matches Go initial `deps` at `logview.go:61-72`.)

`Deps` field types:
- `version: String`
- `reload_config: ReloadFn` = `Arc<dyn Fn() -> Result<(), String> + Send + Sync>`
- `switch_config: SwitchFn` = `Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>`
- `clear_stats: Arc<dyn Fn() + Send + Sync>`
- `tray_cfg_changed: Arc<dyn Fn() + Send + Sync>`

All 25 route constants (name -> value -> Go const at `logview.go:20-44`):
| Rust const | Value | Go const (`logview.go`) |
|---|---|---|
| `VIEWER_PATH` | `/__logs` | `ViewerPath (logview.go:20)` |
| `LOG_DATA_PATH` | `/__logs/data` | `logDataPath (21)` |
| `CONFIG_PATH` | `/__config` | `configPath (22)` |
| `RELOAD_PATH` | `/__reload` | `reloadPath (23)` |
| `LAZY_PREVIEW_PATH` | `/__lazyapply` | `lazyPreviewPath (24)` |
| `CONFIGS_PATH` | `/__configs` | `configsPath (25)` |
| `SWITCH_PATH` | `/__switch` | `switchPath (26)` |
| `NEW_CONFIG_PATH` | `/__newconfig` | `newConfigPath (27)` |
| `CODEX_SETUP_PS1_PATH` | `/__codexsetup.ps1` | `codexSetupPS1Path (28)` |
| `CODEX_SETUP_SH_PATH` | `/__codexsetup.sh` | `codexSetupSHPath (29)` |
| `GROK_SETUP_PS1_PATH` | `/__groksetup.ps1` | `grokSetupPS1Path (30)` |
| `GROK_SETUP_SH_PATH` | `/__groksetup.sh` | `grokSetupSHPath (31)` |
| `CLAUDE_SETUP_PS1_PATH` | `/__claudesetup.ps1` | `claudeSetupPS1Path (32)` |
| `CLAUDE_SETUP_SH_PATH` | `/__claudesetup.sh` | `claudeSetupSHPath (33)` |
| `RENAME_CONFIG_PATH` | `/__renameconfig` | `renameConfigPath (34)` |
| `DEL_CONFIG_PATH` | `/__delconfig` | `delConfigPath (35)` |
| `RESET_STATS_PATH` | `/__resetstats` | `resetStatsPath (36)` |
| `CLEAR_LOGS_PATH` | `/__clearlogs` | `clearLogsPath (37)` |
| `FLIGHT_PATH` | `/__flight` | `flightPath (38)` |
| `FLIGHT_REQ_PATH` | `/__flightreq` | `flightReqPath (39)` |
| `RECENT_FLIGHTS_PATH` | `/__recentflights` | `RecentFlightsPath (40)` |
| `LINEAGE_PATH` | `/__lineage` | `lineagePath (41)` |
| `FINISHED_CAP_PATH` | `/__finishedcap` | `finishedCapPath (42)` |
| `UI_LANG_PATH` | `/__uilang` | `uiLangPath (43)` |
| `HIJACK_DISMISS_PATH` | `/__hijackdismiss` | `hijackDismissPath (44)` |

### 3. Config handlers and helpers (`src/config.rs`)

```rust
pub fn valid_config_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.contains(['/', '\\']) || trimmed.contains("..") {
        return None;
    }
    if trimmed.ends_with(".json") {
        Some(trimmed.to_string())
    } else {
        Some(format!("{trimmed}.json"))
    }
}

pub fn valid_config_name_bool(name: &str) -> (String, bool) {
    match valid_config_name(name) {
        Some(n) => (n, true),
        None => (String::new(), false),
    }
}

pub fn read_config_template() -> &'static [u8] {
    p429_config::config_example_bytes()
}

pub async fn handle_config_get(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let cur = state.config.current_config_path();
    let read = std::fs::read(&cur);
    let exists = read.is_ok();
    let content = match read {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(_) => String::new(),
    };
    json_response(
        go_json_encode(&serde_json::json!({
            "path": cur.to_string_lossy(),
            "content": content,
            "exists": exists,
        })),
        true,
    )
}

pub async fn handle_config_post(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let cur = state.config.current_config_path();
    let body = &req.body;
    match parse_config(body) {
        Err(e) => return http_plain_error(400, &format!("invalid config; not saved: {e}")),
        Ok((_, warns)) if !warns.is_empty() => {
            let msgs: Vec<String> = warns.iter().map(|k| config_key_notice_en(k)).collect();
            return http_plain_error(400, &format!("invalid config; not saved: {}", msgs.join("; ")));
        }
        Ok(_) => {}
    }
    let not_existed_before = match std::fs::metadata(&cur) {
        Ok(_) => false,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    };
    if let Err(e) = std::fs::write(&cur, body) {
        return http_plain_error(500, &format!("failed to write file: {e}"));
    }
    if let Err(e) = (state.deps().reload_config)() {
        return http_plain_error(500, &format!("saved but reload failed: {e}"));
    }
    if not_existed_before {
        (state.deps().tray_cfg_changed)();
    }
    json_response(go_json_encode(&serde_json::json!({"ok": true})), false)
}

pub async fn handle_config(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if req.method == http::Method::POST {
        handle_config_post(state, req).await
    } else {
        handle_config_get(state, req).await
    }
}

pub async fn handle_reload(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if let Err(e) = (state.deps().reload_config)() {
        return http_plain_error(500, &format!("reload failed: {e}"));
    }
    json_response(go_json_encode(&serde_json::json!({"ok": true})), false)
}

pub async fn handle_configs(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let cur = state.config.current_config_path();
    let files = state.config.list_config_files();
    // Go `ListConfigFilesIn` returns nil slice (`null` in JSON) when no .json files match.
    let files_val = if files.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::to_value(&files).unwrap_or(serde_json::Value::Null)
    };
    json_response(
        go_json_encode(&serde_json::json!({
            "current": go_filepath_base(&cur),
            "dir": go_filepath_dir(&cur),
            "files": files_val,
        })),
        true,
    )
}

pub async fn handle_switch(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    let name = match decode_name_body(&req.body) {
        Ok(n) => n,
        Err(e) => return http_plain_error(400, &format!("parse failed: {e}")),
    };
    if invalid_name_post(&name) {
        return http_plain_error(400, "invalid config file name");
    }
    let cur = state.config.current_config_path();
    let dir = config_dir_path(&cur);
    let full = join_dir_name(&dir, &name);
    if let Err(e) = (state.deps().switch_config)(&full.to_string_lossy()) {
        return http_plain_error(500, &format!("switch failed: {e}"));
    }
    json_response(
        go_json_encode(&serde_json::json!({"ok": true, "current": name})),
        false,
    )
}

pub async fn handle_new_config(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    let raw_name = match decode_name_body(&req.body) {
        Ok(n) => n,
        Err(e) => return http_plain_error(400, &format!("parse failed: {e}")),
    };
    let Some(name) = valid_config_name(&raw_name) else {
        return http_plain_error(400, "invalid config file name (plain file name only, no path)");
    };
    let cur = state.config.current_config_path();
    let dir = config_dir_path(&cur);
    let full = join_dir_name(&dir, &name);
    if std::fs::metadata(&full).is_ok() {
        return http_plain_error(409, &format!("file already exists: {name}"));
    }
    if let Err(e) = std::fs::write(&full, read_config_template()) {
        return http_plain_error(500, &format!("write failed: {e}"));
    }
    if let Err(e) = (state.deps().switch_config)(&full.to_string_lossy()) {
        return http_plain_error(500, &format!("created but switch failed: {e}"));
    }
    state.recorder.log_line(&format!("[config] created {}", full.display()));
    json_response(
        go_json_encode(&serde_json::json!({"ok": true, "current": name})),
        false,
    )
}

pub async fn handle_rename_config(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    let (old_raw, new_raw) = match decode_old_new_body(&req.body) {
        Ok(v) => v,
        Err(e) => return http_plain_error(400, &format!("parse failed: {e}")),
    };
    let Some(old_name) = valid_config_name(&old_raw) else {
        return http_plain_error(400, "invalid source file name");
    };
    let Some(new_name) = valid_config_name(&new_raw) else {
        return http_plain_error(400, "invalid target file name");
    };
    let cur = state.config.current_config_path();
    let dir = config_dir_path(&cur);
    let old_full = join_dir_name(&dir, &old_name);
    let new_full = join_dir_name(&dir, &new_name);
    if std::fs::metadata(&old_full).is_err() {
        return http_plain_error(400, &format!("source file does not exist: {old_name}"));
    }
    if std::fs::metadata(&new_full).is_ok() {
        return http_plain_error(409, &format!("target already exists: {new_name}"));
    }
    if let Err(e) = std::fs::rename(&old_full, &new_full) {
        return http_plain_error(500, &format!("rename failed: {e}"));
    }
    if state.config.rename_current_path(&old_full, &new_full) {
        state.config.write_active_config_state(&new_full);
    }
    state.recorder.log_line(&format!("[config] renamed {old_name} -> {new_name}"));
    (state.deps().tray_cfg_changed)();
    let current_base = go_filepath_base(&state.config.current_config_path());
    json_response(
        go_json_encode(&serde_json::json!({"ok": true, "current": current_base})),
        false,
    )
}

pub async fn handle_del_config(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    let raw_name = match decode_name_body(&req.body) {
        Ok(n) => n,
        Err(e) => return http_plain_error(400, &format!("parse failed: {e}")),
    };
    let Some(name) = valid_config_name(&raw_name) else {
        return http_plain_error(400, "invalid config file name");
    };
    let cur = state.config.current_config_path();
    let dir = config_dir_path(&cur);
    let full = join_dir_name(&dir, &name);
    if full == cur {
        return http_plain_error(400, "cannot delete the active config; switch to another config first");
    }
    if std::fs::metadata(&full).is_err() {
        return http_plain_error(400, &format!("file does not exist: {name}"));
    }
    if let Err(e) = std::fs::remove_file(&full) {
        return http_plain_error(500, &format!("delete failed: {e}"));
    }
    state.recorder.log_line(&format!("[config] deleted {}", full.display()));
    (state.deps().tray_cfg_changed)();
    json_response(go_json_encode(&serde_json::json!({"ok": true})), false)
}

pub async fn config_post(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_config_post(state, req).await
}

pub async fn config_post_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_config_post(state, req).await
}

pub async fn config_get_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_config_get(state, req).await
}

pub async fn config_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_config(state, req).await
}

pub async fn reload_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_reload(state, req).await
}

pub async fn configs_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_configs(state, req).await
}

pub async fn switch_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_switch(state, req).await
}

pub async fn new_config_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_new_config(state, req).await
}

pub async fn rename_config_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_rename_config(state, req).await
}

pub async fn del_config_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_del_config(state, req).await
}
```
Behavior notes:
- `handle_config` (`/__config` route): `req.method == POST` -> `handle_config_post`, **any other method** -> `handle_config_get` (`logview.go:96-101`).
- Every handler checks `!p429_platform::is_local_remote(&req.remote_addr)` first -> `403` `"forbidden (local only)\n"`.
- `handle_config_post`: `parse_config` `Err` -> `400` `"invalid config; not saved: <err>\n"`; `warns` non-empty (e.g. removed key `translateNone2Low`) -> `400` `"invalid config; not saved: <notices joined by '; '>\n"`; writes raw `req.body` bytes to `current_config_path`; calls `deps.reload_config()` (`Err(e)` -> `500` `"saved but reload failed: {e}\n"`); calls `deps.tray_cfg_changed()` ONLY if file did not exist before write. Success `{"ok":true}\n` (NO `Cache-Control: no-store` — Go `config.go:78` sets only `Content-Type`).
- `handle_reload` (`/__reload`): no method check in Go (`config.go:83`); `reload_config` Err -> `500` `"reload failed: {e}\n"`.
- `handle_configs`: `Cache-Control: no-store`; `files` is `null` when `list_config_files()` is empty (Go `ListConfigFilesIn` returns `var files []string` -> nil slice), `[]` never emitted for empty.
- `switch`: non-POST -> `405` `"method not allowed\n"`; body `{"name":"..."}` decoded with Go `json.NewDecoder` semantics (`Err(e)` -> `400` `"parse failed: {e}\n"`, e.g. `"parse failed: EOF\n"`, `"parse failed: unexpected EOF\n"`); invalid bare name -> `400` `"invalid config file name\n"`; calls `switch_config(full_path_string)` with full path (`dir.join(name)`); returns `{"current":"...","ok":true}\n` (sorted map keys, no `Cache-Control`).

### 4. Status, flight, lineage and stats handlers & structs (`src/status.rs`)

```rust
pub struct FlightInfo {
    #[serde(rename = "id", default)]
    pub id: u64,
    #[serde(rename = "model", default)]
    pub model: String,
    #[serde(rename = "phase", default)]
    pub phase: i64,
    #[serde(rename = "bytes", default)]
    pub bytes: i64,
    #[serde(rename = "status", default)]
    pub status: i64,
    #[serde(rename = "stage", default)]
    pub stage: i32,
    #[serde(rename = "attempt", default)]
    pub attempt: i32,
    #[serde(rename = "attemptMs", default)]
    pub attempt_ms: i64,
    #[serde(rename = "routeReason", default)]
    pub route_reason: i32,
    #[serde(rename = "translated", default)]
    pub translated: String,
    #[serde(rename = "countTokens", default, skip_serializing_if = "is_false")]
    pub count_tokens: bool,
    #[serde(rename = "searchPrompt", default, skip_serializing_if = "String::is_empty")]
    pub search_prompt: String,
    #[serde(rename = "searchMarker", default, skip_serializing_if = "is_false")]
    pub search_marker: bool,
    #[serde(rename = "compaction", default, skip_serializing_if = "is_false")]
    pub compaction: bool,
    #[serde(rename = "titleRefresh", default, skip_serializing_if = "is_false")]
    pub title_refresh: bool,
    #[serde(rename = "searchLevel", default, skip_serializing_if = "String::is_empty")]
    pub search_level: String,
    #[serde(rename = "thinkFrom", default, skip_serializing_if = "String::is_empty")]
    pub think_from: String,
    #[serde(rename = "thinkTo", default, skip_serializing_if = "String::is_empty")]
    pub think_to: String,
    #[serde(rename = "reqTrunc", default, skip_serializing_if = "is_false")]
    pub req_trunc: bool,
    #[serde(rename = "hasFull", default, skip_serializing_if = "is_false")]
    pub has_full: bool,
    #[serde(rename = "stageMs", default)]
    pub stage_ms: i64,
    #[serde(rename = "tools", default, skip_serializing_if = "String::is_empty")]
    pub tools: String,
    #[serde(rename = "stripped", default, skip_serializing_if = "is_zero_i64")]
    pub stripped: i64,
    #[serde(rename = "think", default, skip_serializing_if = "String::is_empty")]
    pub think: String,
    #[serde(rename = "reqDown", default, skip_serializing_if = "is_false")]
    pub req_down: bool,
    #[serde(rename = "respDown", default, skip_serializing_if = "is_false")]
    pub resp_down: bool,
    #[serde(rename = "reqDownTrunc", default, skip_serializing_if = "is_false")]
    pub req_down_trunc: bool,
    #[serde(rename = "hasFullDown", default, skip_serializing_if = "is_false")]
    pub has_full_down: bool,
    #[serde(rename = "last", default, skip_serializing_if = "is_zero_u64")]
    pub last: u64,
    #[serde(rename = "tokens", default)]
    pub tokens: String,
    #[serde(rename = "total", default)]
    pub total: String,
    #[serde(rename = "cacheAge", default, skip_serializing_if = "String::is_empty")]
    pub cache_age: String,
    #[serde(rename = "realModel", default, skip_serializing_if = "String::is_empty")]
    pub real_model: String,
    #[serde(rename = "cacheRead", default)]
    pub cache_read: i64,
    #[serde(rename = "cacheCreation", default)]
    pub cache_creation: i64,
    #[serde(rename = "inTokens", default)]
    pub in_tokens: i64,
    #[serde(rename = "outTokens", default)]
    pub out_tokens: i64,
}

pub struct LogData {
    #[serde(rename = "lines", default)]
    pub lines: Option<Vec<String>>,
    #[serde(rename = "active", default)]
    pub active: i64,
    #[serde(rename = "waiting", default)]
    pub waiting: i64,
    #[serde(rename = "version", default)]
    pub version: String,
    #[serde(rename = "cacheRead", default)]
    pub cache_read: i64,
    #[serde(rename = "cacheCreation", default)]
    pub cache_creation: i64,
    #[serde(rename = "inputTokens", default)]
    pub input_tokens: i64,
    #[serde(rename = "outputTokens", default)]
    pub output_tokens: i64,
    #[serde(rename = "modelStats", default)]
    pub model_stats: Option<Vec<p429_recorder::ModelUsageEntry>>,
    #[serde(rename = "cacheObs", default)]
    pub cache_obs: Option<Vec<p429_recorder::CacheObsRow>>,
    #[serde(rename = "bytesUp", default)]
    pub bytes_up: i64,
    #[serde(rename = "bytesDown", default)]
    pub bytes_down: i64,
    #[serde(rename = "heatBase", default)]
    pub heat_base: i64,
    #[serde(rename = "heat", default)]
    pub heat: Vec<[i64; 5]>,
    #[serde(rename = "retries", default)]
    pub retries: i64,
    #[serde(rename = "classifiers", default)]
    pub classifiers: i64,
    #[serde(rename = "avgFirstByte", default)]
    pub avg_first_byte: f64,
    #[serde(rename = "tps", default)]
    pub tps: f64,
    #[serde(rename = "flights", default)]
    pub flights: Vec<FlightInfo>,
    #[serde(rename = "currentCfg", default)]
    pub current_cfg: String,
    #[serde(rename = "finishedCap", default)]
    pub finished_cap: i32,
    #[serde(rename = "fullStore", default)]
    pub full_store: bool,
    #[serde(rename = "hijackRisk", default, skip_serializing_if = "is_false")]
    pub hijack_risk: bool,
    #[serde(rename = "hijackDetail", default, skip_serializing_if = "String::is_empty")]
    pub hijack_detail: String,
    #[serde(rename = "configError", default, skip_serializing_if = "String::is_empty")]
    pub config_error: String,
    #[serde(rename = "classifierNoThink", default)]
    pub classifier_no_think: i64,
    #[serde(rename = "classifiersCC", default)]
    pub classifiers_cc: i64,
    #[serde(rename = "classifiersCodex", default)]
    pub classifiers_codex: i64,
    #[serde(rename = "classifiersGrok", default)]
    pub classifiers_grok: i64,
    #[serde(rename = "classifierRewritesCC", default)]
    pub classifier_rewrites_cc: i64,
    #[serde(rename = "classifierRewritesCodex", default)]
    pub classifier_rewrites_codex: i64,
    #[serde(rename = "classifierRewritesGrok", default)]
    pub classifier_rewrites_grok: i64,
}

pub struct LineageUsageRow {
    pub id: u64,
    pub last: u64,
    pub model: String,
    pub cache_read: i64,
    pub cache_creation: i64,
    pub in_tokens: i64,
    pub out_tokens: i64,
}

pub struct CacheAgeChild {
    pub start: SystemTime,
    pub finalized: bool,
}

pub struct LineageModelTotal {
    #[serde(rename = "model")]
    pub model: String,
    #[serde(rename = "cacheRead")]
    pub cache_read: i64,
    #[serde(rename = "cacheCreation")]
    pub cache_creation: i64,
    #[serde(rename = "input")]
    pub input: i64,
    #[serde(rename = "output")]
    pub output: i64,
}

pub struct LineageResponse {
    pub id: u64,
    pub ids: Vec<u64>,
    pub count: usize,
    pub partial: bool,
    pub missing: u64,
    pub models: Vec<LineageModelTotal>,
}

pub fn system_time_diff_ns(later: SystemTime, earlier: SystemTime) -> i64 {
    match later.duration_since(earlier) {
        Ok(d) => d.as_nanos().min(i64::MAX as u128) as i64,
        Err(e) => -((e.duration().as_nanos().min(i64::MAX as u128)) as i64),
    }
}

pub fn now_unix_secs() -> i64 {
    system_time_diff_ns(SystemTime::now(), UNIX_EPOCH) / 1_000_000_000
}

pub fn pick_flight_side(side: &str, up: &[u8], down: &[u8]) -> (Vec<u8>, String) {
    if side == "down" {
        if !down.is_empty() {
            return (down.to_vec(), "down".to_string());
        }
        return (up.to_vec(), "up".to_string());
    }
    if !up.is_empty() {
        return (up.to_vec(), "up".to_string());
    }
    (down.to_vec(), "down".to_string())
}

pub fn pick_flight_side_opt(
    side: &str,
    up: Option<Vec<u8>>,
    down: Option<Vec<u8>>,
) -> (Option<Vec<u8>>, String) {
    if side == "down" {
        if down.as_ref().map(|d| !d.is_empty()).unwrap_or(false) {
            return (down, "down".to_string());
        }
        return (up, "up".to_string());
    }
    if up.as_ref().map(|u| !u.is_empty()).unwrap_or(false) {
        return (up, "up".to_string());
    }
    (down, "down".to_string())
}

pub fn is_cache_side_flight(f: &Flight) -> bool {
    let (ct, sm) = f.with_inner(|i: &mut FlightInner| (i.count_tokens, i.search_marker));
    f.title_refresh.load(Ordering::SeqCst) || f.compaction.load(Ordering::SeqCst) || ct || sm
}

pub fn is_cache_side_row(ff: &FinishedFlight) -> bool {
    ff.title_refresh || ff.compaction || ff.count_tokens || ff.search_marker
}

pub async fn handle_log_data(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let deps = state.deps();
    let cur_cfg_path = state.config.current_config_path();
    let mut d = LogData {
        lines: None,
        version: deps.version,
        current_cfg: go_filepath_base(&cur_cfg_path),
        finished_cap: state.recorder.finished.cap_value(),
        full_store: state.recorder.full_store.load(Ordering::SeqCst),
        heat_base: 0,
        ..LogData::default()
    };
    let lines = state.recorder.logs.window(0, p429_recorder::MAX_LOG_BUF);
    if !lines.is_empty() {
        d.lines = Some(lines);
    }
    if state.platform.proxy_hijack_risk() && !state.platform.proxy_hijack_dismissed() {
        d.hijack_risk = true;
        d.hijack_detail = state.platform.proxy_hijack_detail();
    }
    d.config_error = state.config.config_load_error();
    let s = state.recorder.stats.snapshot();
    d.active = s.active;
    d.waiting = s.waiting;
    d.cache_read = s.cache_read;
    d.cache_creation = s.cache_creation;
    d.input_tokens = s.input_tokens;
    d.output_tokens = s.output_tokens;
    let ms = state.recorder.stats.snapshot_model_stats();
    if !ms.is_empty() {
        d.model_stats = Some(ms);
    }
    let co = state.recorder.snapshot_cache_obs();
    if !co.is_empty() {
        d.cache_obs = Some(co);
    }
    let (heat_base, heat) = state.recorder.heat.snapshot(now_unix_secs());
    d.heat_base = heat_base;
    d.heat = heat;
    d.bytes_up = s.bytes_up;
    d.bytes_down = s.bytes_down;
    d.retries = s.status_retries;
    d.classifiers = s.classifier_hits;
    d.classifier_no_think = s.classifier_rewrites;
    d.classifiers_cc = s.classifier_hits_cc;
    d.classifiers_codex = s.classifier_hits_codex;
    d.classifiers_grok = s.classifier_hits_grok;
    d.classifier_rewrites_cc = s.classifier_rewrites_cc;
    d.classifier_rewrites_codex = s.classifier_rewrites_codex;
    d.classifier_rewrites_grok = s.classifier_rewrites_grok;
    let (avg_fb, tps) = state.recorder.stats.recent_latency();
    d.avg_first_byte = avg_fb;
    d.tps = tps;

    let flights = state.recorder.flights.snapshot();
    let mut active_by_id: HashMap<u64, &Flight> = HashMap::with_capacity(flights.len());
    for f in &flights {
        active_by_id.insert(f.id, f.as_ref());
    }
    let mut finished_by_id: HashMap<u64, FinishedFlight> = HashMap::new();
    for ff in state.recorder.finished.snapshot() {
        finished_by_id.insert(ff.id, ff);
    }
    let now = SystemTime::now();
    for f in &flights {
        let snap = f.snapshot();
        let model = f.model_display();
        let total_ms = if !time_is_zero(f.start) {
            system_time_diff_ns(now, f.start) / 1_000_000
        } else {
            0
        };
        let stage = snap.stage;
        let (live_in, live_in_seen, live_out, live_out_seen) = f.live_tokens();
        let (live_cr, live_cc) = f.live_cache_split();
        let mut live_miss_in = 0i64;
        if live_in_seen && live_in >= live_cr + live_cc {
            live_miss_in = live_in - live_cr - live_cc;
        }
        let live_out_tokens = if live_out_seen { live_out } else { 0 };
        let mut live_real_model = snap.target_model.clone();
        if live_real_model.is_empty() {
            live_real_model = snap.orig_model.clone();
        }
        let mut cache_age = String::new();
        if stage == STAGE_FORWARD
            && !time_is_zero(f.start)
            && snap.last_flight != 0
            && !is_cache_side_flight(f)
        {
            let k = f.conv_key();
            if !k.is_empty() {
                let mut p_start: Option<SystemTime> = None;
                if let Some(p) = active_by_id.get(&snap.last_flight) {
                    let pk = p.conv_key();
                    if !pk.is_empty()
                        && pk == k
                        && !time_is_zero(p.start)
                        && p.start < f.start
                    {
                        p_start = Some(p.start);
                    }
                } else if let Some(p) = finished_by_id.get(&snap.last_flight) {
                    if !p.conv_key.is_empty()
                        && p.conv_key == k
                        && !time_is_zero(p.start)
                        && p.start < f.start
                    {
                        p_start = Some(p.start);
                    }
                }
                if let Some(ps) = p_start {
                    cache_age = format!("[{}]", fmt_cache_age(system_time_diff_ns(f.start, ps)));
                }
            }
        }
        d.flights.push(FlightInfo {
            id: f.id,
            model,
            phase: snap.phase as i64,
            bytes: snap.bytes,
            status: snap.status as i64,
            stage,
            attempt: snap.attempt,
            attempt_ms: f.attempt_ms(),
            route_reason: snap.route_reason,
            translated: snap.translated.clone(),
            count_tokens: snap.count_tokens,
            search_prompt: snap.search_prompt.clone(),
            search_marker: snap.search_marker,
            compaction: snap.compaction,
            title_refresh: snap.title_refresh,
            search_level: snap.search_level.clone(),
            think_from: snap.think_from.clone(),
            think_to: snap.think_to.clone(),
            req_trunc: f.req_trunc(),
            has_full: f.has_full_content(),
            stage_ms: f.stage_ms(),
            tools: f.tool_calls_tag(),
            stripped: snap.search_stripped as i64,
            think: snap.think.clone(),
            req_down: f.has_req_down(),
            resp_down: f.has_content_down(),
            req_down_trunc: f.req_down_trunc(),
            has_full_down: f.has_full_content_down(),
            last: snap.last_flight,
            tokens: fmt_tokens(live_in, live_in_seen, live_out, live_out_seen),
            total: fmt_ms(total_ms),
            cache_age,
            real_model: live_real_model,
            cache_read: live_cr,
            cache_creation: live_cc,
            in_tokens: live_miss_in,
            out_tokens: live_out_tokens,
        });
    }
    // d.flights stays Vec (empty serializes as `[]`, matching status.go:231-233).
    json_response(go_json_encode(&d), true)
}

pub async fn handle_reset_stats(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    (state.deps().clear_stats)();
    state.recorder.log_line("[stats] cleared");
    json_response(go_json_encode(&serde_json::json!({"ok": true})), false)
}

pub async fn handle_clear_logs(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    state.recorder.logs.clear();
    json_response(go_json_encode(&serde_json::json!({"ok": true})), false)
}

pub async fn handle_flight(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let q = req.raw_query();
    let Some(id) = parse_u64_base10(&go_query_get(q, "id")) else {
        return http_plain_error(400, "invalid id");
    };
    let side = go_query_get(q, "side");
    if go_query_get(q, "full") == "1" {
        if !state.recorder.full_store.load(Ordering::SeqCst) {
            return http_plain_error(403, "full store is off");
        }
        let (up, down) = if let Some(f) = state.recorder.flights.get(id) {
            (f.snapshot_full_content_opt(), f.snapshot_full_content_down_opt())
        } else {
            let mut found: (Option<Vec<u8>>, Option<Vec<u8>>) = (None, None);
            for ff in state.recorder.finished.snapshot() {
                if ff.id == id {
                    found = (ff.full_content.clone(), ff.full_content_down.clone());
                    break;
                }
            }
            found
        };
        let (full, served) = pick_flight_side_opt(&side, up, down);
        let Some(bytes) = full else {
            return http_plain_error(404, "no full output recorded for this stream");
        };
        if bytes.is_empty() {
            return http_plain_error(404, "no full output recorded for this stream");
        }
        return text_side_response(bytes, &served);
    }

    if let Some(f) = state.recorder.flights.get(id) {
        let up = Some(f.snapshot_content());
        let down = f.snapshot_content_down_opt();
        let (content, served) = pick_flight_side_opt(&side, up, down);
        return text_side_response(content.unwrap_or_default(), &served);
    }
    let mut found_row: Option<(Option<Vec<u8>>, Option<Vec<u8>>)> = None;
    for ff in state.recorder.finished.snapshot() {
        if ff.id == id {
            let up = if ff.content.is_empty() {
                None
            } else {
                Some(ff.content.clone())
            };
            let down = if ff.content_down.is_empty() {
                None
            } else {
                Some(ff.content_down.clone())
            };
            found_row = Some((up, down));
            break;
        }
    }
    match found_row {
        Some((up, down)) if !(up.is_none() && down.is_none()) => {
            let (content, served) = pick_flight_side_opt(&side, up, down);
            text_side_response(content.unwrap_or_default(), &served)
        }
        _ => http_plain_error(404, "stream already finished or does not exist"),
    }
}

pub async fn handle_flight_req(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let q = req.raw_query();
    let Some(id) = parse_u64_base10(&go_query_get(q, "id")) else {
        return http_plain_error(400, "invalid id");
    };
    let (up, down) = if let Some(f) = state.recorder.flights.get(id) {
        (f.snapshot_req_body_opt(), f.snapshot_req_down_opt())
    } else {
        let mut found: (Option<Vec<u8>>, Option<Vec<u8>>) = (None, None);
        for ff in state.recorder.finished.snapshot() {
            if ff.id == id {
                found = (ff.req_body.clone(), ff.req_down.clone());
                break;
            }
        }
        found
    };
    let side = go_query_get(q, "side");
    let (body, served) = pick_flight_side_opt(&side, up, down);
    match body {
        Some(bytes) => text_side_response(bytes, &served),
        None => http_plain_error(404, "stream does not exist or no request body recorded"),
    }
}

pub async fn handle_recent_flights(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let active = state.recorder.flights.snapshot();
    let finished = state.recorder.finished.snapshot();
    let now = SystemTime::now();

    let mut by_id: HashMap<u64, usize> = HashMap::with_capacity(finished.len());
    for (i, ff) in finished.iter().enumerate() {
        if !ff.conv_key.is_empty() && !is_cache_side_row(ff) {
            by_id.insert(ff.id, i);
        }
    }
    let mut successor: HashMap<u64, CacheAgeChild> = HashMap::new();
    let consider = |successor: &mut HashMap<u64, CacheAgeChild>,
                    parent_idx: usize,
                    child_start: SystemTime,
                    finalized: bool| {
        let p = &finished[parent_idx];
        if p.conv_key.is_empty() || time_is_zero(child_start) || child_start <= p.start {
            return;
        }
        match successor.get(&p.id) {
            Some(cur) if child_start >= cur.start => {}
            _ => {
                successor.insert(p.id, CacheAgeChild { start: child_start, finalized });
            }
        }
    };

    for c in &finished {
        if c.last_flight == 0 || c.conv_key.is_empty() || is_cache_side_row(c) {
            continue;
        }
        if let Some(&p_idx) = by_id.get(&c.last_flight) {
            if finished[p_idx].conv_key == c.conv_key {
                consider(&mut successor, p_idx, c.start, true);
            }
        }
    }
    for f in &active {
        let last_flight = f.last_flight();
        if f.stage.load(Ordering::SeqCst) != STAGE_FORWARD
            || last_flight == 0
            || is_cache_side_flight(f)
        {
            continue;
        }
        let ck = f.conv_key();
        if let Some(&p_idx) = by_id.get(&last_flight) {
            if !ck.is_empty() && finished[p_idx].conv_key == ck {
                consider(&mut successor, p_idx, f.start, false);
            }
        }
    }

    let mut out: Vec<serde_json::Value> = Vec::with_capacity(finished.len());
    for i in (0..finished.len()).rev() {
        let ff = &finished[i];
        let mut cache_age = "-".to_string();
        let mut cache_age_final = false;
        if !ff.conv_key.is_empty() && !is_cache_side_row(ff) {
            if let Some(succ) = successor.get(&ff.id) {
                cache_age = format!("[{}]", fmt_cache_age(system_time_diff_ns(succ.start, ff.start)));
                cache_age_final = succ.finalized;
            } else {
                cache_age = fmt_cache_age(system_time_diff_ns(now, ff.start));
            }
        }
        let (mut compact_pct, mut compact_save) = (String::new(), String::new());
        if ff.compaction {
            let (pct, save) = compact_result(
                ff.in_tokens,
                ff.cache_read,
                ff.cache_creation,
                ff.out_tokens,
            );
            compact_pct = pct;
            compact_save = save;
        }
        let mut m = serde_json::Map::with_capacity(44);
        m.insert("id".into(), serde_json::to_value(ff.id).unwrap());
        m.insert("model".into(), serde_json::to_value(&ff.model).unwrap());
        m.insert("routeReason".into(), serde_json::to_value(ff.route_reason).unwrap());
        m.insert("translated".into(), serde_json::to_value(&ff.translated).unwrap());
        m.insert("countTokens".into(), serde_json::to_value(ff.count_tokens).unwrap());
        m.insert("think".into(), serde_json::to_value(&ff.think).unwrap());
        m.insert("last".into(), serde_json::to_value(ff.last_flight).unwrap());
        m.insert("status".into(), serde_json::to_value(ff.status).unwrap());
        m.insert("gaveUp".into(), serde_json::to_value(ff.gave_up).unwrap());
        m.insert("noStop".into(), serde_json::to_value(ff.no_stop).unwrap());
        m.insert("searchGuard".into(), serde_json::to_value(ff.search_guard).unwrap());
        m.insert("attempts".into(), serde_json::to_value(ff.attempts).unwrap());
        m.insert("bytes".into(), serde_json::to_value(ff.bytes).unwrap());
        m.insert(
            "tokens".into(),
            serde_json::to_value(fmt_tokens(ff.tok_in, ff.tok_in_seen, ff.tok_out, ff.tok_out_seen)).unwrap(),
        );
        m.insert("total".into(), serde_json::to_value(fmt_ms(ff.total_ms)).unwrap());
        m.insert("stage".into(), serde_json::to_value(ff.stage).unwrap());
        m.insert("ended".into(), serde_json::to_value(format_hms_local(ff.ended)).unwrap());
        m.insert(
            "hitRate".into(),
            serde_json::to_value(cache_hit_rate(ff.cache_read, ff.in_tokens, ff.cache_creation)).unwrap(),
        );
        m.insert("cacheAge".into(), serde_json::to_value(&cache_age).unwrap());
        m.insert("cacheAgeFinal".into(), serde_json::to_value(cache_age_final).unwrap());
        m.insert("cacheRead".into(), serde_json::to_value(ff.cache_read).unwrap());
        m.insert("cacheCreation".into(), serde_json::to_value(ff.cache_creation).unwrap());
        m.insert("inTokens".into(), serde_json::to_value(ff.in_tokens).unwrap());
        m.insert("outTokens".into(), serde_json::to_value(ff.out_tokens).unwrap());
        m.insert("realModel".into(), serde_json::to_value(&ff.real_model).unwrap());
        m.insert("firstByte".into(), serde_json::to_value(fmt_first_byte(ff.first_byte_ms)).unwrap());
        m.insert("tps".into(), serde_json::to_value(fmt_tps(ff.tps)).unwrap());
        m.insert("searchPrompt".into(), serde_json::to_value(&ff.search_prompt).unwrap());
        m.insert("searchMarker".into(), serde_json::to_value(ff.search_marker).unwrap());
        m.insert("compaction".into(), serde_json::to_value(ff.compaction).unwrap());
        m.insert("titleRefresh".into(), serde_json::to_value(ff.title_refresh).unwrap());
        m.insert("compactSave".into(), serde_json::to_value(&compact_save).unwrap());
        m.insert("compactSavePct".into(), serde_json::to_value(&compact_pct).unwrap());
        m.insert("searchLevel".into(), serde_json::to_value(&ff.search_level).unwrap());
        m.insert("thinkFrom".into(), serde_json::to_value(&ff.think_from).unwrap());
        m.insert("thinkTo".into(), serde_json::to_value(&ff.think_to).unwrap());
        m.insert("tools".into(), serde_json::to_value(&ff.tools).unwrap());
        m.insert("stripped".into(), serde_json::to_value(ff.search_stripped).unwrap());
        m.insert("reqTrunc".into(), serde_json::to_value(ff.req_truncated).unwrap());
        m.insert("hasFull".into(), serde_json::to_value(ff.full_content.is_some()).unwrap());
        m.insert("reqDown".into(), serde_json::to_value(ff.req_down.is_some()).unwrap());
        m.insert("respDown".into(), serde_json::to_value(!ff.content_down.is_empty()).unwrap());
        m.insert("reqDownTrunc".into(), serde_json::to_value(ff.req_down_truncated).unwrap());
        m.insert("hasFullDown".into(), serde_json::to_value(ff.full_content_down.is_some()).unwrap());
        out.push(serde_json::Value::Object(m));
    }
    let mut root = serde_json::Map::new();
    root.insert("list".to_string(), serde_json::Value::Array(out));
    json_response(
        go_json_encode(&serde_json::Value::Object(root)),
        true,
    )
}

pub async fn handle_lineage(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let id = match parse_u64_base10(&go_query_get(req.raw_query(), "id")) {
        Some(v) if v != 0 => v,
        _ => return http_plain_error(400, "bad id"),
    };
    let mut rows: HashMap<u64, LineageUsageRow> = HashMap::new();
    for f in state.recorder.flights.snapshot() {
        let snap = f.snapshot();
        let (total_in, in_seen, mut out, out_seen) = f.live_tokens();
        let (cr, cc) = f.live_cache_split();
        let mut miss = 0i64;
        if in_seen && total_in >= cr + cc {
            miss = total_in - cr - cc;
        }
        if !out_seen {
            out = 0;
        }
        let mut model = snap.target_model;
        if model.is_empty() {
            model = snap.orig_model;
        }
        rows.insert(
            f.id,
            LineageUsageRow {
                id: f.id,
                last: snap.last_flight,
                model,
                cache_read: cr,
                cache_creation: cc,
                in_tokens: miss,
                out_tokens: out,
            },
        );
    }
    for ff in state.recorder.finished.snapshot() {
        if rows.contains_key(&ff.id) {
            continue;
        }
        rows.insert(
            ff.id,
            LineageUsageRow {
                id: ff.id,
                last: ff.last_flight,
                model: ff.real_model.clone(),
                cache_read: ff.cache_read,
                cache_creation: ff.cache_creation,
                in_tokens: ff.in_tokens,
                out_tokens: ff.out_tokens,
            },
        );
    }
    for a in state.recorder.finished.archive_snapshot() {
        if rows.contains_key(&a.id) {
            continue;
        }
        rows.insert(
            a.id,
            LineageUsageRow {
                id: a.id,
                last: a.last_flight,
                model: a.real_model.clone(),
                cache_read: a.cache_read,
                cache_creation: a.cache_creation,
                in_tokens: a.in_tokens,
                out_tokens: a.out_tokens,
            },
        );
    }

    let mut chain: Vec<u64> = Vec::new();
    let mut missing: u64 = 0;
    let mut seen: HashSet<u64> = HashSet::new();
    let mut cur = id;
    while cur != 0 {
        if seen.contains(&cur) {
            break;
        }
        let Some(row) = rows.get(&cur) else {
            missing = cur;
            break;
        };
        seen.insert(cur);
        chain.push(cur);
        cur = row.last;
    }
    chain.reverse();

    let mut by_model: HashMap<String, usize> = HashMap::new();
    let mut models: Vec<LineageModelTotal> = Vec::new();
    for cid in &chain {
        let row = &rows[cid];
        let model = if row.model.is_empty() { "-" } else { &row.model };
        let idx = match by_model.get(model) {
            Some(&idx) => idx,
            None => {
                let idx = models.len();
                models.push(LineageModelTotal {
                    model: model.to_string(),
                    ..LineageModelTotal::default()
                });
                by_model.insert(model.to_string(), idx);
                idx
            }
        };
        let m = &mut models[idx];
        m.cache_read = m.cache_read.wrapping_add(row.cache_read);
        m.cache_creation = m.cache_creation.wrapping_add(row.cache_creation);
        m.input = m.input.wrapping_add(row.in_tokens);
        m.output = m.output.wrapping_add(row.out_tokens);
    }

    let resp = LineageResponse {
        id,
        ids: chain.clone(),
        count: chain.len(),
        partial: missing != 0,
        missing,
        models,
    };
    json_response(go_json_encode(&resp), true)
}

pub async fn handle_finished_cap(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    let raw_n = match decode_n_body(&req.body) {
        Ok(n) => n,
        Err(e) => return http_plain_error(400, &format!("invalid JSON: {e}")),
    };
    let n = raw_n.clamp(0, 200) as i32;
    state.recorder.finished.set_cap(n);
    state.recorder.log_line(&format!("[flight] keep-finished set to {n}"));
    json_response(go_json_encode(&serde_json::json!({"ok": true, "n": n})), false)
}

pub async fn handle_hijack_dismiss(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    if !state.platform.proxy_hijack_risk() {
        return http_plain_error(409, "no system-proxy note to dismiss");
    }
    state.platform.dismiss_proxy_hijack();
    state.recorder.log_line("[proxycheck] status-page system-proxy note dismissed for this run");
    json_response(go_json_encode(&serde_json::json!({"ok": true})), false)
}

pub async fn log_data_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_log_data(state, req).await
}

pub async fn reset_stats_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_reset_stats(state, req).await
}

pub async fn clear_logs_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_clear_logs(state, req).await
}

pub async fn flight_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_flight(state, req).await
}

pub async fn flight_req_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_flight_req(state, req).await
}

pub async fn recent_flights_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_recent_flights(state, req).await
}

pub async fn lineage_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_lineage(state, req).await
}

pub async fn finished_cap_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_finished_cap(state, req).await
}

pub async fn hijack_dismiss_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_hijack_dismiss(state, req).await
}
```

Serde / nil-vs-empty / ordering rules (verified against `status.go` and Go `recorder`):
- `FlightInfo` derives `Serialize`/`Deserialize`/`Default`/`Clone`/`Debug`/`PartialEq` with all `pub` fields and Go `json:` tags + exact `,omitempty` `skip_serializing_if` (`bool` false omitted, `String` `""` omitted, `stripped` 0 omitted, `last` 0 omitted; non-omitempty fields like `id`, `phase`, `tokens`, `total`, `cacheRead` always emitted). Construct with `FlightInfo { id: 80, last: 73, ..Default::default() }` and serialize with `lv::go_json_marshal(&f)` (`json.Marshal` -> no trailing `\n`) or `lv::go_json_encode(&f)` (`json.NewEncoder` -> trailing `\n`).
- `LogData` (`logData`): struct field order in serialization is **identical** to Go `status.go:58-95` declaration order (`lines`, `active`, `waiting`, `version`, `cacheRead`, `cacheCreation`, `inputTokens`, `outputTokens`, `modelStats`, `cacheObs`, `bytesUp`, `bytesDown`, `heatBase`, `heat`, `retries`, `classifiers`, `avgFirstByte`, `tps`, `flights`, `currentCfg`, `finishedCap`, `fullStore`, `hijackRisk` (omitted if false), `hijackDetail` (omitted if ""), `configError` (omitted if ""), `classifierNoThink`, `classifiersCC`, `classifiersCodex`, `classifiersGrok`, `classifierRewritesCC`, `classifierRewritesCodex`, `classifierRewritesGrok`).
  - `lines: Option<Vec<String>>` -> `None` serializes `null` (Go `LogBuf.Window` returns `nil` when ring empty — `logring.go:48`), `Some(lines)` when non-empty. If you construct `LogData` manually for encoding, pass `Some(vec![...])` for `[]`.
  - `model_stats: Option<Vec<p429_recorder::ModelUsageEntry>>` (`modelStats`) -> `None` -> `null` (Go `SnapshotModelStats` returns `nil` on empty).
  - `cache_obs: Option<Vec<p429_recorder::CacheObsRow>>` (`cacheObs`) -> `None` -> `null` (Go `SnapshotCacheObs` returns `nil` on empty).
  - `flights: Vec<FlightInfo>` -> `Vec::new()` serializes `[]` (Go `status.go:231` explicitly normalizes nil to `[]flightInfo{}`).
  - `heat: Vec<[i64; 5]>` -> 192 slots from `heat.snapshot(now_unix_secs)`.
  - `avg_first_byte: f64` (`avgFirstByte`) and `tps: f64` formatted with Go `strconv` float rules (`0.0` -> `"0"`, `100.0` -> `"100"` — via `GoFormatter` in `go_json_marshal`).
- `RecentFlights` (`handle_recent_flights`) rows are Go `map[string]any` -> `json.NewEncoder` sorts keys alphabetically (ASCII/byte order). Top level `{"list":[...]}\n`, `list` is `[]` (never `null`) when empty. `X-Proxy429-Side` not applicable; `Content-Type: application/json; charset=utf-8`, `Cache-Control: no-store`.
- `LineageResponse` implements custom `Serialize` matching Go `map[string]any` outer map (`count`, `id`, `ids`, `missing`, `models`, `partial` sorted keys) with `models: Vec<LineageModelTotal>` items serialized in Go struct field order (`model`, `cacheRead`, `cacheCreation`, `input`, `output`). `ids` and `models` are `[]` (never `null`) when empty (Go `status.go:664` normalizes `chain == nil` to `[]uint64{}` and `models` is `make(..., 0)`). `LineageUsageRow` and `CacheAgeChild` are pure data structs (not serialized) — construct them directly with `pub` fields.
- `is_cache_side_flight(f: &Flight) -> bool` and `is_cache_side_row(ff: &FinishedFlight) -> bool` take references (Rust equivalent of Go `isCacheSideFlight(*Flight)` / `isCacheSideRow(FinishedFlight)`).
- `finishedCap`: non-POST -> `405`; `{"n": int}` Go decode error -> `400` `"invalid JSON: <Go error>\n"`; clamps `n` to `0..=200`, calls `state.recorder.finished.set_cap(n)` (= `FinishedCap.Store` + `TrimFinishedLocked`), logs `[flight] keep-finished set to N`, returns `{"n":N,"ok":true}\n` (NO `Cache-Control`).

### 5. Preview handler (`src/preview.rs`)

```rust
pub async fn handle_lazy_apply_preview(
    _state: &LogviewState,
    req: ProxyRequest,
) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        let mut r = http_plain_error(405, "POST only");
        r.headers.insert(
            http::header::ALLOW,
            http::HeaderValue::from_static("POST"),
        );
        return r;
    }
    match materialize_lazy_apply(&req.body) {
        Ok(out) => json_response(out, true),
        Err(e) => http_plain_error(400, &format!("invalid config: {e}")),
    }
}

pub async fn lazy_apply_preview_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_lazy_apply_preview(state, req).await
}
```
`handle_lazy_apply_preview` checks local (403) then `POST` (`405` with `Allow: POST` and body `"POST only\n"`), calls `p429_config::materialize_lazy_apply(&req.body)` (`Err(e)` -> `400` `"invalid config: {e}\n"`). On success returns the exact `materialize_lazy_apply` bytes (NOT re-encoded, so no trailing newline added unless present in input — matches `preview.go:36` `w.Write(out)`) with `Content-Type: application/json; charset=utf-8` and `Cache-Control: no-store`. Never writes `config.json` and never calls `reload_config`.

### 6. Page rendering and English replacer (`src/page.rs`)

```rust
pub const LOG_VIEWER_HTML: &str = include_str!("../../../assets/console/page.html");

pub const EN_THINK_REPL: [(&str, &str); 2] = [("[关]", "[off]"), ("[开", "[on ")];

pub fn en_html_repl() -> &'static [[String; 2]] {
    en_html_repl_inner().as_slice()
}

pub fn en_think_repl() -> &'static [(&'static str, &'static str); 2] {
    &EN_THINK_REPL
}

pub fn en_replacer_ordered_pairs() -> Vec<(String, String)> {
    en_replacer_inner().pairs.clone()
}

pub fn render_log_viewer_en(page: &str) -> String {
    let with_doc = page.replacen("__DOC_BODY__", LOG_VIEWER_DOC_EN, 1);
    let r = en_replacer_inner();
    r.ac.replace_all(&with_doc, &r.vals)
}

pub fn render_log_viewer_zh(page: &str) -> String {
    page.replacen("__DOC_BODY__", LOG_VIEWER_DOC_ZH, 1)
}
```
- `LOG_VIEWER_HTML`: `include_str!("../../../assets/console/page.html")` (156,678 bytes). Verified LF-only (`\r` count = 0) and **byte-for-byte identical** to Go `page.go` `logViewerHTML` raw string literal (`page.go` on disk is CRLF; Go compiler strips `\r` from raw string literals, and `page.html` equals `go_literal.replace("\r\n", "\n")` exactly). Contains `__DOC_BODY__` and `__VERSION__` each once. `page_test.go`, `grok_test.go` marker tests, `claude_test.go`/`codex_test.go` page tests assert `strings.Contains(logViewerHTML, ...)` — in Rust assert against `lv::LOG_VIEWER_HTML` (or `go_source_text("page.go")`).
- `en_html_repl() -> &'static [[String; 2]]`: 279 `[zh, en]` pairs from `assets/console/en_html_repl.json`. Verified set-equal to Go `enHTMLRepl` and already sorted by descending UTF-8 byte length (`b[0].len()`); 4 duplicate keys have identical replacement values (275 distinct keys). `en_html_repl` pairs have **zero prefix overlaps** with `enThinkRepl` keys (`"[关]"`, `"[开"`).
- `EN_THINK_REPL: [(&str, &str); 2] = [("[关]", "[off]"), ("[开", "[on ")]`. Replacer priority: `en_html_repl` sorted descending by `b[0].len()`, then `EN_THINK_REPL` **appended after** `sorted` (matching Go `page.go:2670-2689` — `enThinkRepl` is NOT merge-sorted into `sorted`). Built once in `OnceLock` as `aho_corasick::AhoCorasick` with `MatchKind::LeftmostFirst` and applied via `replace_all` (single pass, never re-scans replacements — exact `strings.NewReplacer` equivalent).
- `render_log_viewer_en(page)`: `page.replacen("__DOC_BODY__", LOG_VIEWER_DOC_EN, 1)` then single-pass replacer (does NOT replace `__VERSION__` — `handle_log_viewer` replaces `__VERSION__` once with `deps.version` afterward per `logview.go:134-141`).
- `render_log_viewer_zh(page)`: `page.replacen("__DOC_BODY__", LOG_VIEWER_DOC_ZH, 1)` (does NOT replace `__VERSION__`).

### 7. Script baking helpers (`src/scripts.rs`) and tool script modules (`src/codex.rs`, `src/grok.rs`, `src/claude.rs`)

`src/scripts.rs` public items:
```rust
pub const SETUP_WINDOW_CTX_ERR: &str = "ctx parameter must be an integer in 4096..2000000";

pub const SETUP_WINDOW_COMPACT_ERR: &str = "compact parameter must be an integer in 1..99";

pub const SETUP_ACTION_ERR: &str = "action parameter must be restore";

pub const BASE_URL_ERR: &str = "base parameter is not a valid http(s) URL";

pub const CACHE_PARAM_ERR: &str = "cache parameter must be 0 or 1";

pub enum ScriptKind {
    Codex,
    Grok,
    Claude,
}

pub fn setup_window_query(ctx_win: &str, compact: &str, action: &str) -> String {
    if !ctx_win.is_empty() {
        let ok = digits_re().is_match(ctx_win)
            && ctx_win
                .parse::<i64>()
                .map(|n| (4096..=2_000_000).contains(&n))
                .unwrap_or(false);
        if !ok {
            return SETUP_WINDOW_CTX_ERR.to_string();
        }
    }
    if !compact.is_empty() {
        let ok = digits_re().is_match(compact)
            && compact
                .parse::<i64>()
                .map(|n| (1..=99).contains(&n))
                .unwrap_or(false);
        if !ok {
            return SETUP_WINDOW_COMPACT_ERR.to_string();
        }
    }
    if !action.is_empty() && action != "restore" {
        return SETUP_ACTION_ERR.to_string();
    }
    String::new()
}

pub fn legacy_setup_action(action: &str, model: &str) -> String {
    if action.is_empty() && model == "__restore__" {
        return "restore".to_string();
    }
    action.to_string()
}

pub fn bake_script_anchors(out: &[u8], anchors: &[&str], vals: &[&str]) -> Vec<u8> {
    let mut cur = out.to_vec();
    for (i, v) in vals.iter().enumerate() {
        if v.is_empty() {
            continue;
        }
        let a = anchors[i];
        let prefix = a.strip_suffix("''").unwrap_or(a);
        let repl = format!("{prefix}'{v}'");
        cur = replace_first_bytes(&cur, a.as_bytes(), repl.as_bytes());
    }
    cur
}

pub fn serve_script_template(
    kind: ScriptKind,
    tpl: &[u8],
    anchors: &[&str],
    is_sh: bool,
    req: &ProxyRequest,
) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let q = req.raw_query();
    let base = go_query_get(q, "base");
    let ctx_win = go_query_get(q, "ctx");
    let compact = go_query_get(q, "compact");
    let action = legacy_setup_action(&go_query_get(q, "action"), &go_query_get(q, "model"));
    if !base.is_empty() && (base.len() > 200 || !base_url_re().is_match(&base)) {
        return http_plain_error(400, BASE_URL_ERR);
    }
    let msg = setup_window_query(&ctx_win, &compact, &action);
    if !msg.is_empty() {
        return http_plain_error(400, &msg);
    }
    if kind == ScriptKind::Grok {
        let cache = go_query_get(q, "cache");
        if !cache.is_empty() && cache != "1" && cache != "0" {
            return http_plain_error(400, CACHE_PARAM_ERR);
        }
        let vals: [&str; 5] = [&base, &ctx_win, &compact, &cache, &action];
        return serve_baked(tpl, anchors, is_sh, &vals);
    }
    let vals: [&str; 4] = [&base, &ctx_win, &compact, &action];
    serve_baked(tpl, anchors, is_sh, &vals)
}
```

`src/codex.rs` public items (verbatim prohibition comments present):
```rust
pub const CODEX_PS1_TEMPLATE: &[u8] = include_bytes!("../../../assets/scripts/codex-setup.ps1");

pub const CODEX_SH_TEMPLATE: &[u8] = include_bytes!("../../../assets/scripts/codex-setup.sh");

pub const CODEX_SETUP_PS1: &[u8] = CODEX_PS1_TEMPLATE;

pub const CODEX_SETUP_SH: &[u8] = CODEX_SH_TEMPLATE;

pub const CODEX_PS1_ANCHORS: [&str; 4] = [
    "$BAKED_BASE_URL = ''",
    "$BAKED_CONTEXT_WINDOW = ''",
    "$BAKED_COMPACT_PERCENT = ''",
    "$BAKED_ACTION = ''",
];

pub const CODEX_SH_ANCHORS: [&str; 4] = [
    "BAKED_BASE_URL=''",
    "BAKED_CONTEXT_WINDOW=''",
    "BAKED_COMPACT_PERCENT=''",
    "BAKED_ACTION=''",
];

pub fn codex_script_response(
    tpl: &[u8],
    anchors: &[&str],
    is_sh: bool,
    req: &ProxyRequest,
) -> ProxyResponse {
    serve_script_template(ScriptKind::Codex, tpl, anchors, is_sh, req)
}

pub async fn handle_codex_script(
    _state: &LogviewState,
    tpl: &[u8],
    anchors: &[&str],
    is_sh: bool,
    req: ProxyRequest,
) -> ProxyResponse {
    codex_script_response(tpl, anchors, is_sh, &req)
}

pub async fn handle_codex_setup_ps1(
    _state: &LogviewState,
    req: ProxyRequest,
) -> ProxyResponse {
    codex_script_response(CODEX_PS1_TEMPLATE, &CODEX_PS1_ANCHORS, false, &req)
}

pub async fn handle_codex_setup_sh(
    _state: &LogviewState,
    req: ProxyRequest,
) -> ProxyResponse {
    codex_script_response(CODEX_SH_TEMPLATE, &CODEX_SH_ANCHORS, true, &req)
}

pub async fn codex_setup_ps1_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_codex_setup_ps1(state, req).await
}

pub async fn codex_setup_sh_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_codex_setup_sh(state, req).await
}
```

`src/grok.rs` public items:
```rust
pub const GROK_PS1_TEMPLATE: &[u8] = include_bytes!("../../../assets/scripts/grok-setup.ps1");

pub const GROK_SH_TEMPLATE: &[u8] = include_bytes!("../../../assets/scripts/grok-setup.sh");

pub const GROK_SETUP_PS1: &[u8] = GROK_PS1_TEMPLATE;

pub const GROK_SETUP_SH: &[u8] = GROK_SH_TEMPLATE;

pub const GROK_PS1_ANCHORS: [&str; 5] = [
    "$BAKED_BASE_URL = ''",
    "$BAKED_CONTEXT_WINDOW = ''",
    "$BAKED_COMPACT_PERCENT = ''",
    "$BAKED_CACHE_FRIENDLY = ''",
    "$BAKED_ACTION = ''",
];

pub const GROK_SH_ANCHORS: [&str; 5] = [
    "BAKED_BASE_URL=''",
    "BAKED_CONTEXT_WINDOW=''",
    "BAKED_COMPACT_PERCENT=''",
    "BAKED_CACHE_FRIENDLY=''",
    "BAKED_ACTION=''",
];

pub fn grok_script_response(
    tpl: &[u8],
    anchors: &[&str],
    is_sh: bool,
    req: &ProxyRequest,
) -> ProxyResponse {
    serve_script_template(ScriptKind::Grok, tpl, anchors, is_sh, req)
}

pub async fn handle_grok_script(
    _state: &LogviewState,
    tpl: &[u8],
    anchors: &[&str],
    is_sh: bool,
    req: ProxyRequest,
) -> ProxyResponse {
    grok_script_response(tpl, anchors, is_sh, &req)
}

pub async fn handle_grok_setup_ps1(
    _state: &LogviewState,
    req: ProxyRequest,
) -> ProxyResponse {
    grok_script_response(GROK_PS1_TEMPLATE, &GROK_PS1_ANCHORS, false, &req)
}

pub async fn handle_grok_setup_sh(
    _state: &LogviewState,
    req: ProxyRequest,
) -> ProxyResponse {
    grok_script_response(GROK_SH_TEMPLATE, &GROK_SH_ANCHORS, true, &req)
}

pub async fn grok_setup_ps1_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_grok_setup_ps1(state, req).await
}

pub async fn grok_setup_sh_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_grok_setup_sh(state, req).await
}
```

`src/claude.rs` public items:
```rust
pub const CLAUDE_PS1_TEMPLATE: &[u8] = include_bytes!("../../../assets/scripts/claude-setup.ps1");

pub const CLAUDE_SH_TEMPLATE: &[u8] = include_bytes!("../../../assets/scripts/claude-setup.sh");

pub const CLAUDE_SETUP_PS1: &[u8] = CLAUDE_PS1_TEMPLATE;

pub const CLAUDE_SETUP_SH: &[u8] = CLAUDE_SH_TEMPLATE;

pub const CLAUDE_PS1_ANCHORS: [&str; 4] = [
    "$BAKED_BASE_URL = ''",
    "$BAKED_CONTEXT_WINDOW = ''",
    "$BAKED_COMPACT_PERCENT = ''",
    "$BAKED_ACTION = ''",
];

pub const CLAUDE_SH_ANCHORS: [&str; 4] = [
    "BAKED_BASE_URL=''",
    "BAKED_CONTEXT_WINDOW=''",
    "BAKED_COMPACT_PERCENT=''",
    "BAKED_ACTION=''",
];

pub fn claude_script_response(
    tpl: &[u8],
    anchors: &[&str],
    is_sh: bool,
    req: &ProxyRequest,
) -> ProxyResponse {
    serve_script_template(ScriptKind::Claude, tpl, anchors, is_sh, req)
}

pub async fn handle_claude_script(
    _state: &LogviewState,
    tpl: &[u8],
    anchors: &[&str],
    is_sh: bool,
    req: ProxyRequest,
) -> ProxyResponse {
    claude_script_response(tpl, anchors, is_sh, &req)
}

pub async fn handle_claude_setup_ps1(
    _state: &LogviewState,
    req: ProxyRequest,
) -> ProxyResponse {
    claude_script_response(CLAUDE_PS1_TEMPLATE, &CLAUDE_PS1_ANCHORS, false, &req)
}

pub async fn handle_claude_setup_sh(
    _state: &LogviewState,
    req: ProxyRequest,
) -> ProxyResponse {
    claude_script_response(CLAUDE_SH_TEMPLATE, &CLAUDE_SH_ANCHORS, true, &req)
}

pub async fn claude_setup_ps1_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_claude_setup_ps1(state, req).await
}

pub async fn claude_setup_sh_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_claude_setup_sh(state, req).await
}
```

Script handler notes (verified against `codex.go`, `grok.go`, `claude.go`):
- No HTTP method check in any of the 6 script handlers (any HTTP method bakes, matching Go `codexScriptHandler`/`grokScriptHandler`/`claudeScriptHandler`).
- Non-local `remote_addr` -> `403` `"forbidden (local only)\n"`.
- Query parsing uses Go `url.ParseQuery` semantics via `go_query_get` (first value wins, `+`->space, `%XX` decoded, pairs with invalid `%` escapes or unescaped `;` skipped).
- `base` (`""` allowed): if non-empty and (`base.len() > 200` or fails regex `^https?://[A-Za-z0-9.:\[\]-]+(/[A-Za-z0-9._~/-]*)?$`) -> `400` `"base parameter is not a valid http(s) URL\n"`. Then `ctx`/`compact`/`action` via `setup_window_query` (`ctx` `^[0-9]{1,7}$` in `4096..=2000000` else `"ctx parameter must be an integer in 4096..2000000"`, `compact` in `1..=99` else `"compact parameter must be an integer in 1..99"`, `action` `""` or `"restore"` after `legacy_setup_action` (`action=="" && model=="__restore__"` -> `"restore"`) else `"action parameter must be restore"`). For Grok, `cache` is checked AFTER `setup_window_query`: non-empty and not `"0"`/`"1"` -> `400` `"cache parameter must be 0 or 1\n"`. Old params `model` (other than legacy `__restore__` action mapping), `native`, `catalog`, `search` are ignored (`TestGrokScriptHandlerIgnoresOldParams`).
- Templates embedded from `assets/scripts/<name>` (byte-identical content to Go embedded scripts modulo CRLF in `.ps1`, which Go `go:embed` also preserves on disk — handler normalizes: for `sh` (`is_sh=true`) `
` -> `
`; for `ps1` strips leading UTF-8 BOM `EF BB BF` if present, keeps CRLF/LF as in template — note `assets/scripts/*.ps1` have LF line endings, so served `.ps1` are LF, matching Go on this checkout).
- `bake_script_anchors(out, anchors, vals)`: for each `i` in `0..vals.len()`, if `vals[i]` non-empty replaces FIRST occurrence of `anchors[i]` with `anchors[i].strip_suffix("''").unwrap_or(anchors[i]) + "'" + vals[i] + "'"` (sequential first-occurrence replacement like Go `codex.go:99`).
- Success headers: `Content-Type: text/plain; charset=utf-8`, `Cache-Control: no-store`, status `200`. Error headers via `http_plain_error` (`text/plain; charset=utf-8`, `X-Content-Type-Options: nosniff`).
- `codex_script_response` / `grok_script_response` / `claude_script_response` and `handle_<tool>_script(_state, tpl, anchors, is_sh, req)` let byte-hygiene tests pass custom CRLF/BOM templates (Go `TestClaudeScriptHandlerByteHygiene`). In tests prefer `support::script_harness::serve_custom_script(...)` (async, returns `(u16, Vec<u8>)`) or `call_handle` for real routes.
- Verbatim prohibition comment lines present in `src/codex.rs`, `src/grok.rs`, `src/claude.rs`, `src/scripts.rs`, `src/logview.rs`, `src/lib.rs`:
  `// 严禁把模型名字显式写到编程工具的配置里！` and `// NEVER write any model name explicitly into a coding tool's configuration.`

### 8. Go-compatible JSON & query helpers (`src/gojson.rs`)

```rust
pub fn read_first_value_span(data: &[u8]) -> Result<(usize, usize), String> {
    let mut start = 0;
    while start < data.len() && is_json_space(data[start]) {
        start += 1;
    }
    if start >= data.len() {
        return Err("EOF".to_string());
    }
    let mut scan = Scanner::new();
    for i in start..data.len() {
        match scan.step(data[i]) {
            SCAN_END => return Ok((start, i)),
            SCAN_END_OBJECT | SCAN_END_ARRAY => {
                if scan.state_end_value(b' ') == SCAN_END {
                    return Ok((start, i + 1));
                }
            }
            SCAN_ERROR => {
                return Err(scan.err.clone().unwrap_or_else(|| "invalid JSON".to_string()));
            }
            _ => {}
        }
    }
    let mut probe = Scanner {
        step: scan.step,
        end_top: scan.end_top,
        parse_state: scan.parse_state.clone(),
        err: None,
    };
    if probe.step(b' ') == SCAN_END {
        Ok((start, data.len()))
    } else {
        Err("unexpected EOF".to_string())
    }
}

pub enum FieldKind {
    Str,
    Int,
}

pub enum DecodedField {
    Str(String),
    Int(i64),
}

pub fn decode_go_flat_struct(
    data: &[u8],
    struct_type_str: &str,
    fields: &[(&'static str, FieldKind)],
) -> Result<Vec<DecodedField>, String> {
    let (s, e) = read_first_value_span(data)?;
    let tok = &data[s..e];
    let mut defaults = Vec::with_capacity(fields.len());
    for (_, kind) in fields {
        defaults.push(match kind {
            FieldKind::Str => DecodedField::Str(String::new()),
            FieldKind::Int => DecodedField::Int(0),
        });
    }
    if tok == b"null" {
        return Ok(defaults);
    }
    if tok.first() != Some(&b'{') {
        let kind = match tok.first() {
            Some(b'"') => "string",
            Some(b't') | Some(b'f') => "bool",
            Some(b'[') => "array",
            Some(b'{') => "object",
            _ => "number",
        };
        return Err(format!(
            "json: cannot unmarshal {kind} into Go value of type {struct_type_str}"
        ));
    }
    let tags: Vec<&'static str> = fields.iter().map(|(t, _)| *t).collect();
    let mut first_err: Option<String> = None;
    for (key, val) in object_members_ordered(tok) {
        let Some(matched_tag) = lookup_tag(&key, &tags) else {
            continue;
        };
        let idx = tags.iter().position(|t| *t == matched_tag).unwrap();
        match fields[idx].1 {
            FieldKind::Str => {
                if val == b"null" {
                    continue;
                }
                if val.first() == Some(&b'"') {
                    defaults[idx] = DecodedField::Str(unquote_go_bytes(val));
                } else if first_err.is_none() {
                    first_err = Some(format!(
                        "json: cannot unmarshal {} into Go struct field .{} of type string",
                        kind_name(val),
                        matched_tag
                    ));
                }
            }
            FieldKind::Int => {
                if val == b"null" {
                    continue;
                }
                let raw = std::str::from_utf8(val).unwrap_or("");
                if matches!(val.first(), Some(b'-' | b'0'..=b'9')) {
                    match raw.parse::<i64>() {
                        Ok(n) => defaults[idx] = DecodedField::Int(n),
                        Err(_) => {
                            if first_err.is_none() {
                                first_err = Some(format!(
                                    "json: cannot unmarshal number {raw} into Go struct field .{} of type int",
                                    matched_tag
                                ));
                            }
                        }
                    }
                } else if first_err.is_none() {
                    first_err = Some(format!(
                        "json: cannot unmarshal {} into Go struct field .{} of type int",
                        kind_name(val),
                        matched_tag
                    ));
                }
            }
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(defaults),
    }
}

pub fn decode_lang_body(data: &[u8]) -> Result<String, String> {
    let mut out = decode_go_flat_struct(data, TYPE_LANG, &[("lang", FieldKind::Str)])?;
    Ok(out.pop().unwrap().into_str())
}

pub fn decode_name_body(data: &[u8]) -> Result<String, String> {
    let mut out = decode_go_flat_struct(data, TYPE_NAME, &[("name", FieldKind::Str)])?;
    Ok(out.pop().unwrap().into_str())
}

pub fn decode_old_new_body(data: &[u8]) -> Result<(String, String), String> {
    let out = decode_go_flat_struct(
        data,
        TYPE_OLD_NEW,
        &[("old", FieldKind::Str), ("new", FieldKind::Str)],
    )?;
    let old = out[0].clone().into_str();
    let new = out[1].clone().into_str();
    Ok((old, new))
}

pub fn decode_n_body(data: &[u8]) -> Result<i64, String> {
    let out = decode_go_flat_struct(data, TYPE_N, &[("n", FieldKind::Int)])?;
    Ok(out[0].as_i64())
}

pub fn parse_u64_base10(s: &str) -> Option<u64> {
    s.parse::<u64>().ok()
}

pub fn go_query_get(raw_query: Option<&str>, key: &str) -> String {
    let Some(q) = raw_query else {
        return String::new();
    };
    for pair in q.split('&') {
        if pair.is_empty() || pair.contains(';') {
            continue;
        }
        let (k_raw, v_raw) = match pair.find('=') {
            Some(eq) => (&pair[..eq], &pair[eq + 1..]),
            None => (pair, ""),
        };
        let Some(k_dec) = query_unescape(k_raw.as_bytes()) else {
            continue;
        };
        let Some(v_dec) = query_unescape(v_raw.as_bytes()) else {
            continue;
        };
        if k_dec == key.as_bytes() {
            return String::from_utf8_lossy(&v_dec).into_owned();
        }
    }
    String::new()
}

pub fn go_json_marshal<T: Serialize>(v: &T) -> Vec<u8> {
    let mut ser = serde_json::Serializer::with_formatter(Vec::new(), GoFloatFormatter);
    v.serialize(&mut ser).expect("serialize to Vec cannot fail");
    let raw = ser.into_inner();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0usize;
    while i < raw.len() {
        match raw[i] {
            b'<' => out.extend_from_slice(b"\\u003c"),
            b'>' => out.extend_from_slice(b"\\u003e"),
            b'&' => out.extend_from_slice(b"\\u0026"),
            0xE2 if i + 2 < raw.len() && raw[i + 1] == 0x80 && raw[i + 2] == 0xA8 => {
                out.extend_from_slice(b"\\u2028");
                i += 3;
                continue;
            }
            0xE2 if i + 2 < raw.len() && raw[i + 1] == 0x80 && raw[i + 2] == 0xA9 => {
                out.extend_from_slice(b"\\u2029");
                i += 3;
                continue;
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

pub fn go_json_encode<T: Serialize>(v: &T) -> Vec<u8> {
    let mut out = go_json_marshal(v);
    out.push(b'\n');
    out
}
```

Key helpers you will use in tests:
- `go_json_marshal<T: Serialize>(v: &T) -> Vec<u8>`: exact `json.Marshal` equivalent (Go float format `0` not `0.0`, HTML-escapes `<`/`>`/`&` as `<`/`>`/`&` and U+2028/U+2029 as ` `/` `, struct field declaration order preserved, `BTreeMap` map keys sorted, NO trailing newline).
- `go_json_encode<T: Serialize>(v: &T) -> Vec<u8>`: `go_json_marshal` + trailing `b'\n'` (exact `json.NewEncoder(w).Encode(v)`).
- `go_query_get(raw_query: Option<&str>, key: &str) -> String`: Go `r.URL.Query().Get(key)` (`url.Values.Get` first value). Returns `String::new()` when missing. `ProxyRequest::raw_query()` returns `Option<&str>`.
- `decode_lang_body` (`{"lang":...}`), `decode_name_body` (`{"name":...}`), `decode_old_new_body` (`{"old":...,"new":...}`), `decode_n_body` (`{"n":...}` -> `i64`), `decode_go_flat_struct(data, go_struct_type_str, fields: &[(&'static str, FieldKind)])`: exact Go `json.NewDecoder(r.Body).Decode(&v)` semantics:
  - `""` / whitespace only -> `Err("EOF".into())`
  - truncated JSON -> `Err("unexpected EOF".into())`
  - ignores trailing non-whitespace after first complete JSON value (`{"lang":"en"}trailing` -> `Ok("en")`)
  - `null` top-level into struct -> `Ok(defaults)` (`""` / `0`)
  - field type mismatch -> exact Go text e.g. `json: cannot unmarshal number into Go struct field .lang of type string`, `json: cannot unmarshal string into Go struct field .n of type int`, `json: cannot unmarshal number 1.5 into Go struct field .n of type int`, `json: cannot unmarshal bool into Go value of type struct { Lang string "json:\"lang\"" }`
  - integers reject fractional `1.5` and exponent `1e2` (`decode_n_body(br#"{"n":1e2}"#)` errors with `json: cannot unmarshal number 1e2 into Go struct field .n of type int` — verified against live Go probe in `--lib` unit test `gojson::tests::decoder_matches_go_probe`). `FieldKind::Int` accepts integer literals within `int64` range and rejects non-integers/out-of-range exactly as Go `int`.

### 9. Go unexported / package-level name -> Rust path mapping (all unexported symbols used in Go tests)

Every unexported Go package-level symbol referenced by any `internal/logview/*_test.go` file has a public Rust equivalent (either at crate root or under `p429_logview::test_internals` — both work; `test_internals` items are re-exports of the exact same items):

| Go symbol (package `logview`) | Kind in Go | Rust path (crate root AND `test_internals` where listed) | Signature / notes |
|---|---|---|---|
| `ViewerPath` | const | `p429_logview::VIEWER_PATH` | `&str` = `"/__logs"` |
| `RecentFlightsPath` | const | `p429_logview::RECENT_FLIGHTS_PATH` | `&str` = `"/__recentflights"` |
| `logDataPath`, `configPath`, `reloadPath`, `lazyPreviewPath`, `configsPath`, `switchPath`, `newConfigPath`, `codexSetupPS1Path`, `codexSetupSHPath`, `grokSetupPS1Path`, `grokSetupSHPath`, `claudeSetupPS1Path`, `claudeSetupSHPath`, `renameConfigPath`, `delConfigPath`, `resetStatsPath`, `clearLogsPath`, `flightPath`, `flightReqPath`, `lineagePath`, `finishedCapPath`, `uiLangPath`, `hijackDismissPath` | const | `p429_logview::LOG_DATA_PATH`, `CONFIG_PATH`, `RELOAD_PATH`, `LAZY_PREVIEW_PATH`, `CONFIGS_PATH`, `SWITCH_PATH`, `NEW_CONFIG_PATH`, `CODEX_SETUP_PS1_PATH`, `CODEX_SETUP_SH_PATH`, `GROK_SETUP_PS1_PATH`, `GROK_SETUP_SH_PATH`, `CLAUDE_SETUP_PS1_PATH`, `CLAUDE_SETUP_SH_PATH`, `RENAME_CONFIG_PATH`, `DEL_CONFIG_PATH`, `RESET_STATS_PATH`, `CLEAR_LOGS_PATH`, `FLIGHT_PATH`, `FLIGHT_REQ_PATH`, `LINEAGE_PATH`, `FINISHED_CAP_PATH`, `UI_LANG_PATH`, `HIJACK_DISMISS_PATH` | all `pub const _: &str` (full table in §2) |
| `deps` (global `Deps` var) / `Configure(d)` | var / func | `LogviewState::deps()` / `LogviewState::configure(d)` / `rig.apply_custom_deps(\|d\| ...)` | per-state interior `RwLock<Deps>` — never global |
| `Deps` | struct | `p429_logview::Deps` | fields `version`, `reload_config`, `switch_config`, `clear_stats`, `tray_cfg_changed`; `Deps::default()` / `Deps::noop()` |
| `flightInfo` | struct | `p429_logview::FlightInfo` (also `test_internals::FlightInfo`) | `#[derive(Default, Serialize, ...)]`, `pub` fields, exact serde tags |
| `logData` | struct | `p429_logview::LogData` (also `test_internals::LogData`) | `#[derive(Default, Serialize, ...)]` |
| `lineageUsageRow` | struct | `p429_logview::LineageUsageRow` (also `test_internals::LineageUsageRow`) | `pub` fields `id, last, model, cache_read, cache_creation, in_tokens, out_tokens` |
| `cacheAgeChild` | struct | `p429_logview::CacheAgeChild` (also `test_internals::CacheAgeChild`) | `pub` fields `start: SystemTime`, `finalized: bool` (Go unexported fields `start`, `finalized`) |
| `lineageModelTotal` (local type in `LineageHandler`) | struct | `p429_logview::LineageModelTotal` | serde tags `model`, `cacheRead`, `cacheCreation`, `input`, `output` |
| `logViewerHTML` | const | `p429_logview::LOG_VIEWER_HTML` (also `test_internals::LOG_VIEWER_HTML`) | `&'static str` |
| `logViewerDocZH`, `logViewerDocEN` | const | `p429_logview::LOG_VIEWER_DOC_ZH`, `p429_logview::LOG_VIEWER_DOC_EN` | `&'static str` |
| `enHTMLRepl` | var | `p429_logview::en_html_repl()` (also `test_internals::en_html_repl()`) | `-> &'static [[String; 2]]` (279 pairs) |
| `enThinkRepl` | var | `p429_logview::EN_THINK_REPL` or `en_think_repl()` (`test_internals` too) | `EN_THINK_REPL: [(&str, &str); 2]`; `en_think_repl() -> &'static [(&'static str, &'static str); 2]` |
| `enReplacer` | var | built internally in `OnceLock`; inspect priority via `test_internals::en_replacer_ordered_pairs() -> Vec<(String, String)>` | use `render_log_viewer_en(page)` to exercise real replacement |
| `renderLogViewerEN(page)` | func | `p429_logview::render_log_viewer_en(page: &str) -> String` | crate root + `test_internals` |
| (zh page branch in `logViewerHandler`) | — | `p429_logview::render_log_viewer_zh(page: &str) -> String` | crate root |
| `claudeSetupPS1`, `claudeSetupSH` | `[]byte` | `p429_logview::CLAUDE_SETUP_PS1`, `CLAUDE_SETUP_SH` (also `CLAUDE_PS1_TEMPLATE`, `CLAUDE_SH_TEMPLATE`) | `&'static [u8]` |
| `codexSetupPS1`, `codexSetupSH` | `[]byte` | `p429_logview::CODEX_SETUP_PS1`, `CODEX_SETUP_SH` (also `CODEX_PS1_TEMPLATE`, `CODEX_SH_TEMPLATE`) | `&'static [u8]` |
| `grokSetupPS1`, `grokSetupSH` | `[]byte` | `p429_logview::GROK_SETUP_PS1`, `GROK_SETUP_SH` (also `GROK_PS1_TEMPLATE`, `GROK_SH_TEMPLATE`) | `&'static [u8]` |
| `claudePS1Anchors`, `claudeSHAnchors` | `[4]string` | `p429_logview::CLAUDE_PS1_ANCHORS`, `CLAUDE_SH_ANCHORS` | `[&str; 4]` |
| `codexPS1Anchors`, `codexSHAnchors` | `[4]string` | `p429_logview::CODEX_PS1_ANCHORS`, `CODEX_SH_ANCHORS` | `[&str; 4]` |
| `grokPS1Anchors`, `grokSHAnchors` | `[5]string` | `p429_logview::GROK_PS1_ANCHORS`, `GROK_SH_ANCHORS` | `[&str; 5]` |
| `setupWindowQuery(ctx, compact, action)` | func | `p429_logview::setup_window_query(&str, &str, &str) -> String` | crate root + `test_internals` |
| `legacySetupAction(action, model)` | func | `p429_logview::legacy_setup_action(&str, &str) -> String` | crate root + `test_internals` |
| `bakeScriptAnchors(out, anchors, vals)` | func | `p429_logview::bake_script_anchors(&[u8], &[&str], &[&str]) -> Vec<u8>` | crate root + `test_internals` |
| `claudeScriptHandler(tpl, anchors, isSH)` | func returning `http.HandlerFunc` | `p429_logview::handle_claude_script` (`async fn(&LogviewState, &[u8], &[&str], bool, ProxyRequest) -> ProxyResponse`) or `claude_script_response(tpl, anchors, is_sh, &req)` (sync) or `support::script_harness::serve_custom_script(lv::ScriptKind::Claude, tpl, anchors, is_sh, target, "127.0.0.1:43210").await` (returns `(u16, Vec<u8>)`) | easiest for `serveCodexScript` ports is `serve_custom_script` |
| `codexScriptHandler(tpl, anchors, isSH)` | func | `handle_codex_script` / `codex_script_response` / `serve_custom_script(ScriptKind::Codex, ...)` | same pattern |
| `grokScriptHandler(tpl, anchors, isSH)` | func | `handle_grok_script` / `grok_script_response` / `serve_custom_script(ScriptKind::Grok, ...)` | same pattern |
| `logViewerHandler` | func | `p429_logview::handle_log_viewer` or `log_viewer_handler` | `(&LogviewState, ProxyRequest) -> ProxyResponse` |
| `uiLangHandler` | func | `p429_logview::handle_ui_lang` or `ui_lang_handler` | same |
| `logDataHandler` | func | `p429_logview::handle_log_data` or `log_data_handler` | same |
| `configGetHandler` | func | `p429_logview::handle_config_get` or `config_get_handler` | same |
| `ConfigPostHandler` | func | `p429_logview::handle_config_post` / `config_post` / `config_post_handler` | same |
| `reloadHandler` | func | `p429_logview::handle_reload` or `reload_handler` | same |
| `configsHandler` | func | `p429_logview::handle_configs` or `configs_handler` | same |
| `switchHandler` | func | `p429_logview::handle_switch` or `switch_handler` | same |
| `newConfigHandler` | func | `p429_logview::handle_new_config` or `new_config_handler` | same |
| `RenameConfigHandler` | func | `p429_logview::handle_rename_config` or `rename_config_handler` | same |
| `DelConfigHandler` | func | `p429_logview::handle_del_config` or `del_config_handler` | same |
| `resetStatsHandler` | func | `p429_logview::handle_reset_stats` or `reset_stats_handler` | same |
| `clearLogsHandler` | func | `p429_logview::handle_clear_logs` or `clear_logs_handler` | same |
| `FlightHandler` | func | `p429_logview::handle_flight` or `flight_handler` | same |
| `FlightReqHandler` | func | `p429_logview::handle_flight_req` or `flight_req_handler` | same |
| `RecentFlightsHandler` | func | `p429_logview::handle_recent_flights` or `recent_flights_handler` | same |
| `LineageHandler` | func | `p429_logview::handle_lineage` or `lineage_handler` | same |
| `finishedCapHandler` | func | `p429_logview::handle_finished_cap` or `finished_cap_handler` | same |
| `hijackDismissHandler` | func | `p429_logview::handle_hijack_dismiss` or `hijack_dismiss_handler` | same |
| `lazyApplyPreviewHandler` | func | `p429_logview::handle_lazy_apply_preview` or `lazy_apply_preview_handler` | same |
| `RegisterHandlers()` | func | `p429_logview::router(state: Arc<LogviewState>) -> axum::Router<()>` or `handle_proxy` | exact-path mux |
| `validConfigName(name) -> (string, bool)` | func | `p429_logview::valid_config_name(name: &str) -> Option<String>` (or `valid_config_name_bool(name: &str) -> (String, bool)` in `test_internals` / root) | `None` == `("", false)` |
| `readConfigTemplate()` | func | `p429_logview::test_internals::read_config_template() -> &'static [u8]` (or `p429_config::config_example_bytes()`) | embedded `config.example.json` |
| `pickFlightSide(side, up, down)` | func | `p429_logview::pick_flight_side(side: &str, up: &[u8], down: &[u8]) -> (Vec<u8>, String)` | also `pick_flight_side_opt(side, Option<Vec<u8>>, Option<Vec<u8>>)` in `status`/`test_internals` |
| `isCacheSideFlight(f)` | func | `p429_logview::is_cache_side_flight(f: &p429_recorder::Flight) -> bool` | — |
| `isCacheSideRow(ff)` | func | `p429_logview::is_cache_side_row(ff: &p429_recorder::FinishedFlight) -> bool` | — |

Complete `p429_logview::test_internals` contents (all items are also reachable at their original module paths):
- `read_config_template`, `valid_config_name_bool`, `extract_js_func`, `go_test_source_text`
- `decode_go_flat_struct`, `decode_lang_body`, `decode_name_body`, `decode_n_body`, `decode_old_new_body`, `parse_u64_base10`, `read_first_value_span`, `DecodedField`, `FieldKind` (`FieldKind::Str` | `FieldKind::Int`; `DecodedField::Str(String)` | `DecodedField::Int(i64)` with `.into_str()` and `.as_i64()`)
- `go_json_encode`, `go_json_marshal`, `go_query_get`
- `go_filepath_base`, `go_filepath_dir`, `json_response`, `ALL_ROUTE_PATHS`
- `en_html_repl`, `en_replacer_ordered_pairs`, `en_think_repl`, `render_log_viewer_en`, `render_log_viewer_zh`, `EN_THINK_REPL`, `LOG_VIEWER_HTML`, `LOG_VIEWER_DOC_EN`, `LOG_VIEWER_DOC_ZH`
- `bake_script_anchors`, `legacy_setup_action`, `serve_script_template`, `setup_window_query`, `ScriptKind`, `BASE_URL_ERR`, `CACHE_PARAM_ERR`, `SETUP_ACTION_ERR`, `SETUP_WINDOW_COMPACT_ERR`, `SETUP_WINDOW_CTX_ERR`
- `is_cache_side_flight`, `is_cache_side_row`, `pick_flight_side`, `pick_flight_side_opt`, `system_time_diff_ns`, `CacheAgeChild`, `FlightInfo`, `LineageModelTotal`, `LineageResponse`, `LineageUsageRow`, `LogData`

Also available at `p429_logview::status::now_unix_secs() -> i64`.

### 10. Cross-crate handles used by ported tests (verified method signatures)

Go package-level globals map to `rig` fields (never shared across tests):
- `config.CurrentConfigPath()` -> `rig.config.current_config_path()` (`PathBuf`)
- `config.SetCurrentConfigPath(p)` (tests that switch active path) -> `rig.config.set_current_path(p)` (`pub fn set_current_path(&self, p: impl Into<PathBuf>)`)
- `config.RenameCurrentPath(old, new)` -> `rig.config.rename_current_path(&old, &new)`
- `config.WriteActiveConfigState(path)` -> `rig.config.write_active_config_state(&path)`
- `config.ListConfigFiles()` -> `rig.config.list_config_files()`
- `config.ReadProgramSetting("ui-lang")` / `config.ProgramSettingsPath()` / `config.WriteProgramSetting(k, v)` -> `rig.config.read_program_setting("ui-lang")`, `rig.config.program_settings_path()`, `rig.config.write_program_setting(k, v)`
- `config.ConfigLoadError()` / `config.SetConfigLoadError(s)` -> `rig.config.config_load_error()`, `rig.config.set_config_load_error(s)`
- `platform.CurrentUILang()` / `platform.ApplyUILang(s)` -> `rig.platform.current_ui_lang()`, `rig.platform.apply_ui_lang(s)`
- `platform.ProxyHijackRisk()` / `ProxyHijackDetail()` / `ProxyHijackDismissed()` / `DismissProxyHijack()` -> `rig.platform.proxy_hijack_risk()` etc. See `arm_proxy_hijack_risk` in `tests/support` to arm risk deterministically in parallel tests.
- `recorder.LogBuf` -> `rig.recorder.logs` (`window(0, p429_recorder::MAX_LOG_BUF)`, `append("...\n")`, `clear()`, `len()`)
- `recorder.Stats` -> `rig.recorder.stats` (`snapshot()`, `recent_latency()`, `snapshot_model_stats()`, `zero_all_for_test()`, `reset_counters(window)`, and `pub` atomics `classifier_hits`, `classifier_rewrites`, `classifier_hits_cc`, `classifier_rewrites_cc`, `classifier_hits_codex`, `classifier_rewrites_codex`, `classifier_hits_grok`, `classifier_rewrites_grok`, `bytes_up`, `bytes_down`, `status_retries`; `StatsInner` fields via `stats.with_inner(|g| ...)` / `stats.with_inner_mut(|g| ...)` — inspect `crates/recorder/src/stats.rs` `StatsInner` for exact field names, or use `support::reset_stats(rig)` which ports `api_test.go:617` and avoids touching `StatsInner` directly).
- `recorder.Flights` -> `rig.recorder.flights` (`snapshot() -> Vec<Arc<Flight>>`, `get(id) -> Option<Arc<Flight>>`, `register(f)`, `unregister(id)`, `next_id()`, `clear_and_reset_ids()`) or `rig.recorder.register(f)` (registers and wires `finished_ref`).
- `recorder.Finished` -> `rig.recorder.finished` (`snapshot()`, `archive_snapshot()`, `cap_value()`, `set_cap(n)`, `set_cap_only(n)`, `replace_rows_for_test(rows)`, `append_row_for_test(row)` / `append_archive_row(a)`, `replace_all_for_test(rows, archive)`, `clear_stats_data()`).
- `recorder.FullStore` -> `rig.recorder.full_store` (`AtomicBool`, `.load(Ordering::SeqCst)` / `.store(v, Ordering::SeqCst)`).
- `recorder.FinishedCap` -> `rig.recorder.finished.cap_value()` / `set_cap(n)`.
- `recorder.SnapshotHeat()` -> `rig.recorder.heat.snapshot(now_unix_secs) -> (i64, Vec<[i64; 5]>)`; `recorder.Heat` add -> `rig.recorder.heat.add(unix_secs: i64, req: i64, out: i64, input: i64, up: i64, down: i64)` (`heat.rs:122` — takes UNIX seconds and computes slot `unix_secs / 900` internally, NOT a precomputed slot number! Row order in `heat` slots is `[req, out, in, up, down]`: verified in `support_smoke` where `heat.add(now_unix, 3, 30, 300, 3000, 30000)` produced slot `[3, 30, 300, 3000, 30000]`). `heat.path()` returns `Option<PathBuf>` of the heat file, `heat.reset_for_test()` / `heat.clear()` reset slots.
- `recorder.SnapshotCacheObs()` -> `rig.recorder.snapshot_cache_obs()`; adding cache-obs rows for tests: use `rig.recorder.finished.replace_cache_obs_for_test(map)` or observe via `add_finished` (read `cacheobs.rs` tests/fields).
- `api_test.go` `resetStats()` helper -> `support::reset_stats(&rig)` or `support::reset_recorder_stats(&recorder)` (already provided in `tests/support` — zeroes stats/active/waiting/sample cap, clears flights + resets next ID, clears log ring, clears finished + lineage archive + cache obs; leaves heat, cap, fullStore untouched like Go).

**IMPORTANT — Go `time.Time` zero value vs Rust `SystemTime`**: `crates/recorder` maps Go `time.Time{}` (`IsZero() == true`) to `std::time::UNIX_EPOCH`.
- `Flight::default()` sets `start = SystemTime::now()` (NOT zero!), whereas `FinishedFlight::default()` sets both `start: UNIX_EPOCH` and `ended: UNIX_EPOCH` (`flight.rs:1081,1049` — matches Go zero `time.Time{}`!). For a `Flight` fixture with Go `Start` unset (zero `time.Time`), use `p429_recorder::Flight::new(id, std::time::UNIX_EPOCH)`. `status.rs` treats `UNIX_EPOCH` as Go `IsZero()` (`format_hms_local` renders `UNIX_EPOCH` `ended` as `"00:00:00"` — exact match for Go `time.Time{}.Format("15:04:05")`). Conversely, when porting `Start: time.Now()` use `SystemTime::now()` or `SystemTime::now() - Duration::from_secs(...)`.
- `Flight` struct fields are mostly private/atomics — set via methods (`set_models(orig, target)`, `set_orig_model`, `set_target_model`, `set_conv_id`, `set_conv_anchor`, `set_last_flight`, `set_status(u16)`, `set_stage(i32)`, `stage.store(n, Ordering::SeqCst)` — `pub stage: AtomicI32`, `pub compaction: AtomicBool`, `pub title_refresh: AtomicBool`, `compaction`/`title_refresh` also on `with_inner`/`FlightInner` for `count_tokens`/`search_marker`: use `f.with_inner(|i| { i.count_tokens = true; i.search_marker = true; })`). Inspect `Flight`/`FinishedFlight`/`HeatMap` signatures below.

### Exact field types for common cross-crate struct literals / helpers (`p429_recorder`)

Use `..Default::default()` in struct literals and override only the fields your Go fixture sets:

- `p429_recorder::FinishedFlight` (`flight.rs:979-1034`, all fields `pub`, derives `Clone, Debug, PartialEq`):
  - `id: u64`, `model: String`, `upstream_model: String`, `route_reason: i32`, `status: u16` (**u16**, not i64), `gave_up: bool`, `no_stop: bool`, `search_guard: bool`, `attempts: i32`, `bytes: i64`, `stage: i32`, `ended: SystemTime`, `total_ms: i64`
  - `content: Vec<u8>` (**plain Vec**, default `[]` — for Go nil `Content` leave `vec![]`; `status.rs` treats empty as nil), `req_body: Option<Vec<u8>>`, `full_content: Option<Vec<u8>>`, `req_truncated: bool`, `req_down: Option<Vec<u8>>`, `req_down_truncated: bool`, `content_down: Vec<u8>` (**plain Vec**, default `[]`), `full_content_down: Option<Vec<u8>>`
  - `in_tokens: i64`, `cache_read: i64`, `cache_creation: i64`, `out_tokens: i64`, `tok_in: i64`, `tok_in_seen: bool`, `tok_out: i64`, `tok_out_seen: bool`, `first_byte_ms: i64`, `tps: f64`
  - `search_prompt: String`, `search_marker: bool`, `compaction: bool`, `title_refresh: bool`, `search_level: String`, `think_from: String`, `think_to: String`, `translated: String`, `count_tokens: bool`, `tools: String`, `search_stripped: i32` (**i32**), `conv_key: String`, `real_model: String`, `start: SystemTime` (**defaults to `UNIX_EPOCH`**, same as Go zero `time.Time`), `obs_key: String`, `upstream_key: String`, `think: String`, `conv_id: String`, `msg_hashes: Vec<u64>`, `reply_sigs: Vec<String>`, `msg_tail: Vec<u8>`, `last_flight: u64` (Go `LastFlight` -> `last_flight`, and `"last"` JSON key on `RecentFlights`).
  - Go field -> Rust field renames to watch for: `ID`->`id`, `NoStop`->`no_stop`, `Compaction`->`compaction`, `InTokens`->`in_tokens` (uncached miss input in `FinishedFlight` / `RecentFlights`!), `CacheRead`->`cache_read`, `CacheCreation`->`cache_creation`, `OutTokens`->`out_tokens`, `TokIn`->`tok_in`, `TokInSeen`->`tok_in_seen`, `TokOut`->`tok_out`, `TokOutSeen`->`tok_out_seen`, `LastFlight`->`last_flight`, `ConvKey`->`conv_key`, `TitleRefresh`->`title_refresh`, `CountTokens`->`count_tokens`, `SearchMarker`->`search_marker`, `Start`->`start`, `Ended`->`ended`. Note Go `FinishedFlight.InTokens` is uncached input (passed straight to `compact_result` and `cache_hit_rate`), whereas on a live `Flight` `LiveTokens()` returns total input (uncached + cr + cc) and `status.rs` computes `live_miss_in = total_in - cr - cc` for `inTokens` — `src/status.rs` already does this exact distinction.
- `p429_recorder::ArchivedLineage` (`flight.rs:1096`, `#[derive(Default)]`): `id: u64`, `last_flight: u64`, `real_model: String`, `cache_read: i64`, `cache_creation: i64`, `in_tokens: i64`, `out_tokens: i64`. Push via `rig.recorder.finished.append_archive_row(a)`.
- `p429_recorder::ModelUsageEntry` (`stats.rs:58`, serde tags shown): `model: String` (`"model"`), `cache_read: i64` (`"cacheRead"`), `cache_creation: i64` (`"cacheCreation"`), `input: i64` (`"input"`), `output: i64` (`"output"`), `retries: i64` (`"retries"`). Populate via `rig.recorder.stats.add_model_usage(model: &str, input: i64, cr: i64, cc: i64, out: i64)` and `add_model_retry(model: &str)` (never `null` when non-empty).
- `p429_recorder::CacheObsRow` (`cacheobs.rs:51`): `url: String` (`"url"`), `model: String` (`"model"`), `alive: String` (`"alive"`), `dead: String` (`"dead"`), `samples: i64` (`"samples"`), `alive_age: String` (`"aliveAge"`), `dead_age: String` (`"deadAge"`). Set test rows via `rig.recorder.finished.replace_cache_obs_for_test(map: BTreeMap<String, CacheObsEntry>)` or produce via real observation flow (check `crates/recorder/src/cacheobs.rs` `CacheObsEntry` fields if you use `replace_cache_obs_for_test` — `snapshot_cache_obs()` formats `CacheObsEntry` into `CacheObsRow`). To directly set `LogData.cache_obs` in a pure struct-serialization test, just put `Some(vec![CacheObsRow { ... }])` into `LogData`.
- `LiveStats` (`rig.recorder.stats`) public recording methods (safe for parallel tests on a fresh rig): `add_active(delta: i64)`, `add_waiting(delta: i64)`, `add_token_totals(input: i64, cr: i64, cc: i64, out: i64)` (`stats.rs:420` — adds `input` to `g.input_tokens`, `cr` to `g.cache_read`, `cc` to `g.cache_creation`, `out` to `g.output_tokens`); for setting `logData` counter fields that mirror Go `Stats.Active`/`CacheRead`/`InputTokens` assignments directly, use `rig.recorder.stats.with_inner_mut(|g| { g.active = 1; g.waiting = 2; g.cache_read = 30; g.cache_creation = 5; g.input_tokens = 100; g.output_tokens = 40; })` which matches Go `Stats.Mu.Lock(); Stats.Active = ...` verbatim!), `add_model_usage`, `add_model_retry`, `push_first_byte(ms: i64)` / `push_throughput(stream_ms: i64, out_tokens: i64)` (these feed `recent_latency()` -> `avgFirstByte` and `tps`), `snapshot()`.
- `Flight` setter helpers verified public (`flight.rs`): `Flight::new(id: u64, start: SystemTime) -> Arc<Flight>`, `set_models(orig: &str, target: &str)`, `set_orig_model(&str)`, `set_target_model(&str)`, `set_conv_id(&str)`, `set_conv_anchor(&str)`, `set_last_flight(u64)`, `set_status(u16)`, `set_stage(i32)`, `set_req_body(&[u8])`, `set_req_down(&[u8])`, `append_content(&[u8])`, `append_content_down(&[u8])`, `note_live_usage(input: i64, cache_read: i64, cache_creation: i64, out: i64, delta_seen: bool)` (first arg is UNCACHED input: `note_live_usage(10, 90, 5, 7, true)` => total input 105, `inTokens` 10, `cacheRead` 90, `cacheCreation` 5, `tokens` `"105/7"`), plus `f.stage.store(p429_recorder::STAGE_FORWARD, Ordering::SeqCst)` (`p429_recorder::STAGE_REQUEST = 0`, `STAGE_ROUTE = 1`, `STAGE_ATTEMPT = 2`, `STAGE_FORWARD = 3`), `f.compaction.store(true, Ordering::SeqCst)`, `f.title_refresh.store(true, Ordering::SeqCst)` (both are `pub` `AtomicBool` fields on `Flight`), and `f.with_inner(|i| { i.count_tokens = true; i.search_marker = true; i.think = "on".into(); i.gave_up = true; })` (`FlightInner` fields are all `pub` at `flight.rs:126-170`).

Extracted cross-crate method signatures (`crates/recorder`, `crates/config`, `crates/platform`):
```rust
// p429_recorder::Flight (note: returns Arc<Self> from Flight::new(id, start: SystemTime))
    pub fn new(id: u64, start: SystemTime) -> Arc<Self>
    pub fn with_inner<R>(&self, f: impl FnOnce(&mut FlightInner) -> R) -> R
    pub fn snapshot(&self) -> FlightSnapshot
    pub fn set_compact_effort(&self, level: &str)
    pub fn compact_effort_value(&self) -> String
    pub fn note_live_usage(&self, input: i64, cache_read: i64, cache_creation: i64, out: i64, delta_seen: bool)
    pub fn live_cache_split(&self) -> (i64, i64)
    pub fn live_tokens(&self) -> (i64, bool, i64, bool)
    pub fn reset_live_usage(&self)
    pub fn real_model(&self) -> String
    pub fn model_display(&self) -> String
    pub fn responses_raw(&self) -> bool
    pub fn note_tool_call(&self, name: &str)
    pub fn note_tool_call_empty(&self, name: &str)
    pub fn tool_calls_tag(&self) -> String
    pub fn set_stage(&self, s: i32)
    pub fn stage_ms(&self) -> i64
    pub fn attempt_ms(&self) -> i64
    pub fn full_store_enabled(&self) -> bool
    pub fn set_full_store(&self, on: bool)
    pub fn append_content(&self, data: &[u8])
    pub fn append_content_down(&self, data: &[u8])
    pub fn set_req_body(&self, b: &[u8])
    pub fn set_req_body_opt(&self, b: Option<&[u8]>)
    pub fn set_req_down(&self, b: &[u8])
    pub fn set_req_down_opt(&self, b: Option<&[u8]>)
    pub fn snapshot_content(&self) -> Vec<u8>
    pub fn snapshot_req_body(&self) -> Vec<u8>
    pub fn snapshot_req_body_opt(&self) -> Option<Vec<u8>>
    pub fn snapshot_full_content(&self) -> Vec<u8>
    pub fn snapshot_full_content_opt(&self) -> Option<Vec<u8>>
    pub fn snapshot_content_down(&self) -> Vec<u8>
    pub fn snapshot_content_down_opt(&self) -> Option<Vec<u8>>
    pub fn snapshot_req_down(&self) -> Vec<u8>
    pub fn snapshot_req_down_opt(&self) -> Option<Vec<u8>>
    pub fn snapshot_full_content_down(&self) -> Vec<u8>
    pub fn snapshot_full_content_down_opt(&self) -> Option<Vec<u8>>
    pub fn req_trunc(&self) -> bool
    pub fn has_req_body(&self) -> bool
    pub fn has_req_down(&self) -> bool
    pub fn has_content_down(&self) -> bool
    pub fn req_down_trunc(&self) -> bool
    pub fn has_full_content_down(&self) -> bool
    pub fn has_full_content(&self) -> bool
    pub fn req_down_len_nonnull(&self) -> bool
    pub fn conv_key(&self) -> String
    pub fn obs_key(&self) -> String
    pub fn reply_signatures(&self) -> Vec<String>
    pub fn mark_client_gone(&self, client_cancelled: bool)
    pub fn set_status(&self, status: u16)
    pub fn status(&self) -> u16
    pub fn set_gave_up(&self, v: bool)
    pub fn set_no_stop(&self, v: bool)
    pub fn set_count_tokens(&self, v: bool)
    pub fn count_tokens(&self) -> bool
    pub fn set_search_guard(&self, v: bool)
    pub fn set_search_guard_armed(&self, v: bool)
    pub fn set_search_marker(&self, v: bool)
    pub fn set_search_prompt(&self, s: &str)
    pub fn set_search_level(&self, s: &str)
    pub fn set_translated(&self, s: &str)
    pub fn translated(&self) -> String
    pub fn set_conv_id(&self, s: &str)
    pub fn conv_id(&self) -> String
    pub fn set_conv_anchor(&self, s: &str)
    pub fn set_upstream_key(&self, s: &str)
    pub fn set_think(&self, s: &str)
    pub fn set_effort(&self, s: &str)
    pub fn set_orig_model(&self, s: &str)
    pub fn set_target_model(&self, s: &str)
    pub fn set_upstream_model(&self, s: &str)
    pub fn set_models(&self, orig: &str, target: &str)
    pub fn set_usage_totals(&self, input: i64, cr: i64, cc: i64, out: i64)
    pub fn usage_totals(&self) -> (i64, i64, i64, i64)
    pub fn note_first_byte(&self, ms: i64)
    pub fn set_tps(&self, tps: f64)
    pub fn set_think_rewrite(&self, from: &str, to: &str)
    pub fn add_search_stripped(&self, n: i32)
    pub fn set_search_replay(&self, ctx: Option<SearchReplayCtx>)
    pub fn search_replay_snapshot(&self) -> Option<SearchReplayCtx>
    pub fn set_last_flight(&self, id: u64)
    pub fn last_flight(&self) -> u64
    pub fn msg_tail(&self) -> Vec<u8>
    pub fn msg_hashes(&self) -> Vec<u64>
    pub fn refresh_archived_down(&self)

// p429_recorder::FinishedStore
    pub fn new() -> Self
    pub fn cap_value(&self) -> i32
    pub fn ttl_secs(&self) -> i64
    pub fn set_default_cache_ttl_secs(&self, secs: i64)
    pub fn set_cap(&self, n: i32)
    pub fn set_cap_with_ttl(&self, n: i32, ttl_secs: i64)
    pub fn set_cap_only(&self, n: i32)
    pub fn trim_finished_locked(&self)
    pub fn trim_with_now(&self, ttl_secs: i64, now: SystemTime)
    pub fn add_finished(&self, f: &Flight)
    pub fn add_finished_at(&self, f: &Flight, now: SystemTime, ttl_secs: i64)
    pub fn refresh_archived_down(&self, f: &Flight)
    pub fn snapshot(&self) -> Vec<FinishedFlight>
    pub fn len(&self) -> usize
    pub fn is_empty(&self) -> bool
    pub fn archive_snapshot(&self) -> Vec<ArchivedLineage>
    pub fn replace_all_for_test(&self, rows: Vec<FinishedFlight>, archive: Vec<ArchivedLineage>)
    pub fn replace_rows_for_test(&self, rows: Vec<FinishedFlight>)
    pub fn append_row_for_test(&self, row: FinishedFlight)
    pub fn append_archive_row(&self, row: ArchivedLineage)
    pub fn clear_stats_data(&self)
    pub fn clear(&self)
    pub fn cache_obs_snapshot_entries(&self) -> BTreeMap<String, crate::cacheobs::CacheObsEntry>
    pub fn replace_cache_obs_for_test(&self, map: BTreeMap<String, crate::cacheobs::CacheObsEntry>)
    pub fn clear_cache_obs(&self)
    pub fn record_cache_obs(&self, key: &str, kind: CacheObsKind, interval_ns: i64)
    pub fn record_cache_obs_at(&self, key: &str, kind: CacheObsKind, interval_ns: i64, now: SystemTime)
    pub fn snapshot_cache_obs(&self, now: SystemTime) -> Vec<crate::cacheobs::CacheObsRow>
    pub fn find_req_body(&self, id: u64) -> Option<(Vec<u8>, String)>

// p429_recorder::FlightRegistry
    pub fn new() -> Self
    pub fn next_id(&self) -> u64
    pub fn register(&self, f: Arc<Flight>)
    pub fn unregister(&self, id: u64)
    pub fn get(&self, id: u64) -> Option<Arc<Flight>>
    pub fn snapshot(&self) -> Vec<Arc<Flight>>
    pub fn len(&self) -> usize
    pub fn is_empty(&self) -> bool
    pub fn clear(&self)
    pub fn clear_and_reset_ids(&self)
    pub fn find_req_body(&self, id: u64) -> Option<(Vec<u8>, String)>

// p429_recorder::HeatMap
    pub fn new() -> Self
    pub fn set_file_path(&self, p: Option<PathBuf>)
    pub fn path(&self) -> Option<PathBuf>
    pub fn legacy_path(&self) -> Option<PathBuf>
    pub fn set_from_config_path(&self, cfg_path: &Path)
    pub fn add(&self, unix_secs: i64, req: i64, out: i64, r#in: i64, up: i64, down: i64)
    pub fn at(&self, unix_secs: i64) -> [i64; 5]
    pub fn snapshot(&self, now_unix: i64) -> (i64, Vec<[i64; 5]>)
    pub fn is_dirty(&self) -> bool
    pub fn slots_array(&self) -> [HeatSlot; HEAT_SLOTS]
    pub fn save(&self) -> std::io::Result<()>
    pub fn load(&self, now_unix: i64) -> std::io::Result<()>
    pub fn clear(&self)
    pub fn reset_for_test(&self)
    pub fn saver_tick(&self) -> bool
    pub fn spawn_saver_loop(self: Arc<Self>, cancel: CancellationToken)
    pub fn spawn_saver_loop_handle( self: Arc<Self>, cancel: CancellationToken, ) -> tokio::task::JoinHandle<()>
    pub fn spawn_saver_loop_shared(&self, cancel: CancellationToken) -> tokio::task::JoinHandle<()>

// p429_recorder::LiveStats
    pub fn new() -> Self
    pub fn add_active(&self, delta: i64)
    pub fn add_waiting(&self, delta: i64)
    pub fn set_on_change(&self, f: Option<Arc<dyn Fn() + Send + Sync>>)
    pub fn reset_sample_cap(&self, cap: usize)
    pub fn sample_cap(&self) -> usize
    pub fn add_model_usage(&self, model: &str, input: i64, cr: i64, cc: i64, out: i64)
    pub fn add_model_retry(&self, model: &str)
    pub fn snapshot_model_stats(&self) -> Vec<ModelUsageEntry>
    pub fn push_first_byte(&self, first_byte_ms: i64)
    pub fn push_throughput(&self, stream_ms: i64, output_tokens: i64)
    pub fn recent_latency(&self) -> (f64, f64)
    pub fn reset_counters(&self, sample_window: usize)
    pub fn zero_all_for_test(&self)
    pub fn snapshot(&self) -> LiveStatsSnapshot
    pub fn with_inner<R>(&self, f: impl FnOnce(&StatsInner) -> R) -> R
    pub fn with_inner_mut<R>(&self, f: impl FnOnce(&mut StatsInner) -> R) -> R
    pub fn active_waiting(&self) -> (i64, i64)
    pub fn add_token_totals(&self, input: i64, cr: i64, cc: i64, out: i64)

// p429_recorder::LogRing
    pub fn new(cap: usize) -> Self
    pub fn append(&self, line: &str)
    pub fn write_bytes(&self, p: &[u8]) -> usize
    pub fn clear(&self)
    pub fn len(&self) -> usize
    pub fn is_empty(&self) -> bool
    pub fn window(&self, offset: usize, n: usize) -> Vec<String>
    pub fn snapshot_all(&self) -> Vec<String>

// p429_config::ConfigState
    pub fn new() -> Self
    pub fn current(&self) -> Option<Arc<Config>>
    pub fn store(&self, c: Config)
    pub fn store_arc(&self, c: Arc<Config>)
    pub fn set_current_path(&self, p: impl Into<PathBuf>)
    pub fn current_config_path(&self) -> PathBuf
    pub fn rename_current_path(&self, old_full: &Path, new_full: &Path) -> bool
    pub fn list_config_files(&self) -> Vec<String>
    pub fn read_active_config_state(&self) -> String
    pub fn write_active_config_state(&self, path: &Path)
    pub fn program_settings_path(&self) -> PathBuf
    pub fn read_program_setting(&self, key: &str) -> String
    pub fn write_program_setting(&self, key: &str, value: &str) -> Result<(), std::io::Error>
    pub fn set_config_warnings(&self, keys: Vec<String>)
    pub fn get_config_warnings(&self) -> Vec<String>
    pub fn set_config_load_error(&self, msg: &str)
    pub fn config_load_error(&self) -> String

// p429_platform::PlatformState
    pub fn new() -> Self
    pub fn with_lang_detector(f: impl Fn() -> String + Send + Sync + 'static) -> Self
    pub fn proxy_hijack_risk(&self) -> bool
    pub fn proxy_hijack_detail(&self) -> String
    pub fn proxy_hijack_dismissed(&self) -> bool
    pub fn dismiss_proxy_hijack(&self)
    pub fn detect_hijack_risk_with( &self, responses_listen: &str, probe: &dyn SystemProbe, ) -> (bool, String)
    pub async fn watch_proxy_hijack( &self, responses_listen: impl Fn() -> String + Send + 'static, probe: Arc<dyn SystemProbe>, cancel: tokio_util::sync::CancellationToken, )
    pub fn apply_ui_lang(&self, cfg_lang: &str)
    pub fn current_ui_lang(&self) -> String
```

---

## tests/support API surface

Module path inside every integration test target: put `mod support;` at the top of `tests/<group>.rs` (Rust resolves it to `tests/support/mod.rs` and `tests/support/script_harness.rs` — do NOT create `tests/support.rs` or `tests/fixtures.rs`, which Cargo would compile as standalone test targets!). Then `use support::*;` and `use support::script_harness as sh;` (or `use support::script_harness;`).

All items in `tests/support` are `pub` and parallel-safe (`support/mod.rs` has `#![allow(dead_code)]` so unused helpers in any one target never warn). Re-exports at `support::` root from `script_harness`:
`pub use script_harness::{msys_sh, msys_forward_path, powershell, test_msys_sh_available, win_slash_path};` — so both `support::msys_sh()` and `support::script_harness::msys_sh()` work.

### `tests/support/mod.rs` — exact types and signatures

```rust
pub mod script_harness;
pub type TestRig = LogviewRig; // alias for LogviewRig
pub type TestRig = LogviewRig;

pub const DEFAULT_RIG_CONFIG_JSON: &str =
    r#"{"listen":"127.0.0.1:8080","upstream":"http://127.0.0.1:9","vars":{"K":"v"}}"#;

pub struct LogviewRig {
    pub temp: TempConfigDir,
    pub config: Arc<ConfigState>,
    pub recorder: Arc<RecorderState>,
    pub platform: Arc<PlatformState>,
    pub state: Arc<LogviewState>,
    pub reload_calls: Arc<AtomicUsize>,
    pub switch_paths: Arc<Mutex<Vec<String>>>,
    pub clear_stats_calls: Arc<AtomicUsize>,
    pub tray_changed_calls: Arc<AtomicUsize>,
    pub reload_err: Arc<Mutex<Option<String>>>,
    pub switch_err: Arc<Mutex<Option<String>>>,
}

pub fn new_rig() -> LogviewRig {
    new_rig_with_config(DEFAULT_RIG_CONFIG_JSON)
}

pub fn new_rig_with_config(json: &str) -> LogviewRig {
    let temp = TempConfigDir::new(json);
    let config = Arc::new(ConfigState::new());
    config.set_current_path(temp.config_path.clone());
    if let Ok((c, _warns)) = parse_config(json.as_bytes()) {
        config.store(c);
    }

    let recorder = Arc::new(RecorderState::new());
    recorder.heat.set_file_path(Some(temp.heat_file.clone()));

    let platform = Arc::new(PlatformState::with_lang_detector(|| "en".to_string()));
    let state = Arc::new(LogviewState::new(
        config.clone(),
        recorder.clone(),
        platform.clone(),
    ));

    let reload_calls = Arc::new(AtomicUsize::new(0));
    let switch_paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let clear_stats_calls = Arc::new(AtomicUsize::new(0));
    let tray_changed_calls = Arc::new(AtomicUsize::new(0));
    let reload_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let switch_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let mut d = Deps::default();
    d.version = "v1.2.3-test".to_string();
    let reload_calls_c = reload_calls.clone();
    let reload_err_c = reload_err.clone();
    d.reload_config = Arc::new(move || {
        reload_calls_c.fetch_add(1, Ordering::SeqCst);
        match reload_err_c.lock().clone() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    });
    let switch_paths_c = switch_paths.clone();
    let switch_err_c = switch_err.clone();
    d.switch_config = Arc::new(move |path: &str| {
        switch_paths_c.lock().push(path.to_string());
        match switch_err_c.lock().clone() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    });
    let clear_stats_calls_c = clear_stats_calls.clone();
    let recorder_weak: Weak<RecorderState> = Arc::downgrade(&recorder);
    d.clear_stats = Arc::new(move || {
        clear_stats_calls_c.fetch_add(1, Ordering::SeqCst);
        if let Some(r) = recorder_weak.upgrade() {
            r.clear_stats(20);
        }
    });
    let tray_changed_calls_c = tray_changed_calls.clone();
    d.tray_cfg_changed = Arc::new(move || {
        tray_changed_calls_c.fetch_add(1, Ordering::SeqCst);
    });
    state.configure(d);

    LogviewRig {
        temp,
        config,
        recorder,
        platform,
        state,
        reload_calls,
        switch_paths,
        clear_stats_calls,
        tray_changed_calls,
        reload_err,
        switch_err,
    }
}

pub struct RespOut {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

pub async fn collect_proxy_response(
    resp: p429_pipeline::ProxyResponse,
) -> (u16, HeaderMap, Vec<u8>) {
    resp.collect(64 * 1024 * 1024)
        .await
        .map(|(st, h, b)| (st.as_u16(), h, b))
        .expect("collect ProxyResponse body")
}

pub async fn collect_axum_response(resp: axum::response::Response) -> (u16, HeaderMap, Vec<u8>) {
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let b = axum::body::to_bytes(resp.into_body(), 64 * 1024 * 1024)
        .await
        .expect("read axum body bytes");
    (status, headers, b.to_vec())
}

pub async fn call_handle(
    state: &LogviewState,
    method: &str,
    path_and_query: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    remote_addr: &str,
) -> RespOut {
    let m = Method::from_bytes(method.as_bytes())
        .unwrap_or_else(|e| panic!("invalid HTTP method {method:?}: {e}"));
    let hm = make_header_map(headers);
    let resp = p429_logview::handle_http(
        state,
        m,
        path_and_query,
        hm,
        Bytes::copy_from_slice(body),
        remote_addr,
    )
    .await;
    RespOut::from(collect_proxy_response(resp).await)
}

pub async fn call_local(
    state: &LogviewState,
    method: &str,
    path_and_query: &str,
    body: &[u8],
) -> RespOut {
    call_handle(state, method, path_and_query, &[], body, "127.0.0.1:50000").await
}

pub async fn call_json(
    state: &LogviewState,
    method: &str,
    path_and_query: &str,
    json_body: &str,
    remote_addr: &str,
) -> RespOut {
    call_handle(
        state,
        method,
        path_and_query,
        &[("Content-Type", "application/json")],
        json_body.as_bytes(),
        remote_addr,
    )
    .await
}

pub async fn router_call(
    state: Arc<LogviewState>,
    method: &str,
    path_and_query: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    remote_addr: &str,
) -> RespOut {
    use tower::ServiceExt as _;

    let mut builder = axum::http::Request::builder()
        .method(method)
        .uri(path_and_query);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let mut req = builder
        .body(axum::body::Body::from(Bytes::copy_from_slice(body)))
        .expect("build axum request");
    if let Ok(sa) = remote_addr.parse::<std::net::SocketAddr>() {
        req.extensions_mut().insert(axum::extract::ConnectInfo(sa));
    }
    let resp = p429_logview::router(state)
        .oneshot(req)
        .await
        .expect("router oneshot");
    RespOut::from(collect_axum_response(resp).await)
}

pub async fn handle_local(
    state: &LogviewState,
    method: &str,
    path_and_query: &str,
    body: &[u8],
) -> RespOut {
    call_local(state, method, path_and_query, body).await
}

pub fn go_source_text(go_filename: &str) -> String {
    go_source_text_opt(go_filename).unwrap_or_default()
}

pub fn go_source_text_opt(go_filename: &str) -> Option<String> {
    if let Some(s) = p429_logview::go_test_source_text(go_filename) {
        return Some(s);
    }
    let base = go_filename.rsplit(['/', '\\']).next().unwrap_or(go_filename);
    match base {
        "page.html" => Some(p429_logview::LOG_VIEWER_HTML.to_string()),
        "codex-setup.ps1" => Some(String::from_utf8_lossy(p429_logview::CODEX_PS1_TEMPLATE).into_owned()),
        "codex-setup.sh" => Some(String::from_utf8_lossy(p429_logview::CODEX_SH_TEMPLATE).into_owned()),
        "grok-setup.ps1" => Some(String::from_utf8_lossy(p429_logview::GROK_PS1_TEMPLATE).into_owned()),
        "grok-setup.sh" => Some(String::from_utf8_lossy(p429_logview::GROK_SH_TEMPLATE).into_owned()),
        "claude-setup.ps1" => Some(String::from_utf8_lossy(p429_logview::CLAUDE_PS1_TEMPLATE).into_owned()),
        "claude-setup.sh" => Some(String::from_utf8_lossy(p429_logview::CLAUDE_SH_TEMPLATE).into_owned()),
        _ => None,
    }
}

pub fn js_extract(source: &str, func_name: &str) -> Option<String> {
    p429_logview::extract_js_func(source, func_name)
}

pub fn js_extract_aware(source: &str, func_name: &str) -> Option<String> {
    p429_testkit::extract_js_func(source, func_name)
}

pub fn script_ranges(page: &str) -> Vec<(usize, usize)> {
    let b = page.as_bytes();
    let mut out = Vec::new();
    let mut off = 0usize;
    while off < b.len() {
        let Some(rel) = find_bytes(&b[off..], b"<script>") else {
            break;
        };
        let body_start = off + rel + b"<script>".len();
        let Some(end_rel) = find_bytes(&b[body_start..], b"</script>") else {
            break;
        };
        let body_end = body_start + end_rel;
        out.push((body_start, body_end));
        off = body_end + b"</script>".len();
    }
    out
}

pub fn bytes_contains(haystack: &[u8], needle: &[u8]) -> bool {
    find_bytes(haystack, needle).is_some()
}

pub fn count_subslice(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() {
        return String::from_utf8_lossy(haystack).chars().count() + 1;
    }
    let mut count = 0usize;
    let mut pos = 0usize;
    while pos + needle.len() <= haystack.len() {
        match find_bytes(&haystack[pos..], needle) {
            Some(rel) => {
                count += 1;
                pos += rel + needle.len();
            }
            None => break,
        }
    }
    count
}

pub fn doc_sections(body: &str) -> Vec<(String, String)> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r#"<section class="docSec" id="([^"]+)" data-group="([^"]+)">"#).unwrap()
    });
    re.captures_iter(body)
        .map(|c| (c[1].to_string(), c[2].to_string()))
        .collect()
}

pub fn group_shape(secs: &[(String, String)]) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    let mut last = "";
    for (i, (id, group)) in secs.iter().enumerate() {
        let _ = id;
        if i == 0 || group != last {
            out.push(1);
            last = group.as_str();
        } else {
            *out.last_mut().unwrap() += 1;
        }
    }
    out
}

pub fn equal_ints<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    a == b
}

pub fn strip_en_page_exemptions(en: &str) -> String {
    let mut s = en.to_string();
    if let Some(i) = s.find("// ---- 界面语言（i18n）----") {
        if let Some(j) = s[i..].find("</script>") {
            s = format!("{}{}", &s[..i], &s[i + j..]);
        }
    }
    if let Some(i) = s.find("function thinkEn(") {
        if let Some(j) = s[i..].find("\n}") {
            s = format!("{}{}", &s[..i], &s[i + j + 2..]);
        }
    }
    let mut b = String::new();
    for line in s.split('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        let code = match line.find("//") {
            Some(idx) => &line[..idx],
            None => line,
        };
        b.push_str(code);
        b.push('\n');
    }
    let mut body = b.replace(
        "<option value=\"zh\">中文</option>",
        "<option value=\"zh\"></option>",
    );
    loop {
        let Some(i) = body.find("/*") else {
            break;
        };
        let Some(j_rel) = body[i..].find("*/") else {
            break;
        };
        body = format!("{}{}", &body[..i], &body[i + j_rel + 2..]);
    }
    body
}

pub fn pure_ascii_errors(name: &str, b: &[u8]) -> Vec<String> {
    let mut errs = Vec::new();
    if b.starts_with(&[0xEF, 0xBB, 0xBF]) {
        errs.push(format!("{name} must not start with UTF-8 BOM"));
    }
    if !bytes_contains(b, "严禁把模型名字显式写到编程工具的配置里".as_bytes()) {
        errs.push(format!("{name} missing hard-rule sentence 严禁把模型名字显式写到编程工具的配置里"));
    }
    for (idx, line) in b.split(|c| *c == b'\n').enumerate() {
        let trimmed: &[u8] = {
            let mut s = 0usize;
            let mut e = line.len();
            while s < e && line[s].is_ascii_whitespace() {
                s += 1;
            }
            while e > s && line[e - 1].is_ascii_whitespace() {
                e -= 1;
            }
            &line[s..e]
        };
        if trimmed.first() == Some(&b'#') {
            continue;
        }
        if let Some(&c) = line.iter().find(|&&c| c >= 0x80) {
            errs.push(format!(
                "{name} line {} executable content has non-ASCII byte 0x{:02x}",
                idx + 1,
                c
            ));
        }
    }
    errs
}

pub fn assert_pure_ascii(name: &str, b: &[u8]) {
    let errs = pure_ascii_errors(name, b);
    assert!(errs.is_empty(), "assert_pure_ascii failed: {errs:?}");
}

pub async fn arm_proxy_hijack_risk(platform: &PlatformState, detail: &str) {
    let cancel = tokio_util::sync::CancellationToken::new();
    let cancel_in_closure = cancel.clone();
    let listen = move || {
        cancel_in_closure.cancel();
        "127.0.0.1:8081".to_string()
    };
    platform
        .watch_proxy_hijack(
            listen,
            Arc::new(ArmedWindowsProbe {
                detail: detail.to_string(),
            }),
            cancel,
        )
        .await;
}

pub async fn arm_default_proxy_hijack_risk(platform: &PlatformState) {
    arm_proxy_hijack_risk(platform, "127.0.0.1:7890").await;
}

pub async fn http_get_base(base_url: &str, path_and_query: &str) -> RespOut {
    let host_port = base_url
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/');
    let mut stream = tokio::net::TcpStream::connect(host_port)
        .await
        .expect("connect to local script server");
    let req = format!(
        "GET {path_and_query} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .await
        .expect("write HTTP request");
    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(30), stream.read_to_end(&mut raw))
        .await
        .expect("HTTP response timeout")
        .expect("read HTTP response");
    parse_http_response(&raw)
}

pub fn repo_asset_path(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel)
}

pub fn reset_recorder_stats(recorder: &p429_recorder::RecorderState) {
    recorder.stats.zero_all_for_test();
    recorder.flights.clear_and_reset_ids();
    recorder.logs.clear();
    recorder.finished.clear_stats_data();
}

pub fn reset_stats(rig: &LogviewRig) {
    reset_recorder_stats(&rig.recorder);
}
```

Inherent methods on `LogviewRig` and `RespOut` (all `pub`):
```rust
// impl LogviewRig
    pub fn new() -> Self
    pub fn with_config(json: &str) -> Self
    pub fn apply_custom_deps<F: FnOnce(&mut Deps)>(&self, f: F)
    pub fn set_version(&self, version: &str)
    pub fn set_reload_err(&self, err: Option<String>)
    pub fn set_switch_err(&self, err: Option<String>)
    pub fn reload_call_count(&self) -> usize
    pub fn clear_stats_call_count(&self) -> usize
    pub fn tray_changed_call_count(&self) -> usize
    pub fn switched_paths(&self) -> Vec<String>
    pub fn apply_ui_lang(&self, lang: &str)
    pub fn ui_lang(&self) -> String

// impl RespOut
    pub fn text(&self) -> String
    pub fn header(&self, k: &str) -> Option<String>
    pub fn json(&self) -> Value
    pub fn json_opt(&self) -> Option<Value>
```
Note: `LogviewRig` has `pub fn new() -> Self` and `pub fn with_config(json: &str) -> Self` (plus `Default` is NOT derived on `LogviewRig` — call `new_rig()` or `LogviewRig::new()`). `RespOut` derives `Clone, Debug, PartialEq, Eq` and implements `From<(u16, http::HeaderMap, Vec<u8>)>`.

### `tests/support/mod.rs` — usage examples

```rust
mod support;
use support::*;
use std::sync::atomic::Ordering;

#[tokio::test]
async fn example_handler_and_router() {
    let rig = new_rig(); // fresh temp config.json, isolated heat file, lang "en" detector
    // 1) Direct in-process call via handle_http -> handle_proxy:
    let r = call_local(&rig.state, "GET", "/__logs/data", &[]).await;
    assert_eq!(r.status, 200);
    let j = r.json();
    assert_eq!(j["version"], "v1.2.3-test");
    assert_eq!(j["currentCfg"], "config.json");

    // 2) With headers and custom remote_addr:
    let r403 = call_handle(&rig.state, "GET", "/__logs/data", &[("X-Test", "1")], b"", "10.0.0.5:1234").await;
    assert_eq!(r403.status, 403);
    assert_eq!(r403.text(), "forbidden (local only)\n");

    // 3) POST JSON with Content-Type application/json:
    let ok = call_json(&rig.state, "POST", "/__uilang", r#"{"lang":"zh"}"#, "127.0.0.1:1234").await;
    assert_eq!(ok.status, 200);
    assert_eq!(rig.ui_lang(), "zh");

    // 4) Through axum router (tower oneshot) with ConnectInfo<SocketAddr> from remote_addr:
    //    remote_addr "10.0.0.5:1234" -> inserts ConnectInfo -> 403; remote_addr "" -> no ConnectInfo -> 403.
    let rr = router_call(rig.state.clone(), "GET", "/__logs", &[], b"", "127.0.0.1:50000").await;
    assert_eq!(rr.status, 200);

    // 5) Spies on Deps callbacks:
    let _ = call_local(&rig.state, "POST", "/__reload", &[]).await;
    assert_eq!(rig.reload_call_count(), 1);
    rig.set_reload_err(Some("boom".to_string()));
    let rerr = call_local(&rig.state, "POST", "/__reload", &[]).await;
    assert_eq!(rerr.text(), "reload failed: boom\n");

    // 6) Proxy hijack risk flag (parallel-safe fake SystemProbe, no sleep/polling):
    assert_eq!(call_local(&rig.state, "POST", "/__hijackdismiss", &[]).await.status, 409);
    arm_proxy_hijack_risk(&rig.platform, "10.10.1.105:8118").await;
    assert!(rig.platform.proxy_hijack_risk());
    let dis = call_local(&rig.state, "POST", "/__hijackdismiss", &[]).await;
    assert_eq!(dis.status, 200);

    // 7) Direct canonical handler with ProxyRequest:
    let mut preq = p429_pipeline::ProxyRequest::new(http::Method::GET, "/__flight?id=1&side=down", bytes::Bytes::new());
    preq.remote_addr = "127.0.0.1:1234".to_string();
    let resp = p429_logview::handle_flight(&rig.state, preq).await;
    let (st, hdrs, body) = collect_proxy_response(resp).await;
    assert_eq!(st, 404);
    let _ = (hdrs, body, Ordering::SeqCst);
}
```

Default rig behavior (reversible choices recorded):
- `DEFAULT_RIG_CONFIG_JSON` = `{"listen":"127.0.0.1:8080","upstream":"http://127.0.0.1:9","vars":{"K":"v"}}` — `parse_config` yields 0 warnings.
- `new_rig()` -> `new_rig_with_config(DEFAULT_RIG_CONFIG_JSON)`. Creates `TempConfigDir::new(json)` (writes `config.json`, `active-config.txt`, `program-settings.txt` per `testkit`), fresh `ConfigState` with `set_current_path(temp.config_path.clone())` and parsed `Config` stored, fresh `RecorderState` with `heat.set_file_path(Some(temp.heat_file.clone()))` (so `heat.save()` never touches repo or real home), fresh `PlatformState::with_lang_detector(|| "en".to_string())` (deterministic `"en"` initial UI lang regardless of machine locale — matching `TestMain`/lang tests expectations), fresh `LogviewState`.
- Default `deps.version` is `"v1.2.3-test"` (override with `rig.set_version("...")` — Go tests set `deps.Version` directly). Spy `reload_config` increments `reload_calls` and returns `Err` iff `*reload_err.lock()` is `Some`. Spy `switch_config` records `path` into `switch_paths` and returns `Err` iff `*switch_err.lock()` is `Some`. `clear_stats` increments `clear_stats_calls` and runs `recorder.clear_stats(20)` on this rig's recorder (weak ref, no cycle). `tray_cfg_changed` increments `tray_changed_calls`.

### `tests/support/script_harness.rs` — exact public items

All functions below live at `support::script_harness::<name>` (and 5 path/shell helpers are re-exported at `support::<name>` as noted above). Items marked `async` take `.await`.

```rust
pub const CLAUDE_ENV_SHIM: &str = r#"Add-Type -TypeDefinition @'
using System;
namespace Proxy429Test {
  public static class Env {
    private static string PathFor(string name, string scope) {
      string d = System.IO.Path.Combine(Environment.GetEnvironmentVariable("PROXY429_TEST_ENV_DIR"), scope);
      System.IO.Directory.CreateDirectory(d);
      return System.IO.Path.Combine(d, name);
    }
    public static string GetEnvironmentVariable(string name, string scope) {
      string p = PathFor(name, scope);
      if (!System.IO.File.Exists(p)) { return null; }
      return System.IO.File.ReadAllText(p);
    }
    public static void SetEnvironmentVariable(string name, object value, string scope) {
      string p = PathFor(name, scope);
      if (value == null) { if (System.IO.File.Exists(p)) { System.IO.File.Delete(p); } return; }
      System.IO.File.WriteAllText(p, value.ToString());
    }
  }
}
'@

"#;

pub const CODEX_INSTALL_Q: &str = "?base=http://127.0.0.1:8081/v1&ctx=131072&compact=90";

pub const CODEX_RERUN_Q: &str = "?base=http://127.0.0.1:8081/v1&ctx=200000&compact=85";

pub const CODEX_RESTORE_Q: &str = "?action=restore";

pub const RICH_SEED: &str = r#"# user settings
approval_policy = "never"
sandbox_mode = "workspace-write"
model = "deepseek-v4-pro"
model_provider = "deepseek"
model_catalog_json = "~/.codex/models.json"
model_reasoning_effort = "high"
notify = ["notify-send", "codex"]

[model_providers.deepseek]
name = "deepseek"
base_url = "https://api.deepseek.com/"
wire_api = "responses"
experimental_bearer_token = "sk-TEST-ONLY"

[model_providers.Model_Studio]
name = "Model Studio"
base_url = "https://example.invalid/v1"
wire_api = "chat"

[projects.'d:\work\demo']
trust_level = "trusted"

[tui]
model = "deepseek-v4-flash"

[mcp_servers.demo]
command = "npx"
args = ["demo"]
"#;

pub fn powershell() -> PathBuf {
    powershell_exe().expect("powershell.exe available on host")
}

pub fn grok_shell(ps1: bool) -> PathBuf {
    if ps1 {
        powershell()
    } else {
        msys_sh()
    }
}

pub fn msys_path_str(p: &str) -> String {
    let norm = p.replace('\\', "/");
    let b = norm.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        let drive = (b[0] as char).to_ascii_lowercase();
        format!("/{drive}{}", &norm[2..])
    } else {
        norm
    }
}

pub fn env_with_overrides(overrides: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    let mut out: Vec<(OsString, OsString)> = Vec::new();
    for (k, v) in std::env::vars_os() {
        let ks = k.to_string_lossy().to_uppercase();
        if overrides.iter().any(|(ok, _)| ok.to_uppercase() == ks) {
            continue;
        }
        out.push((k, v));
    }
    for (k, v) in overrides {
        out.push((OsString::from(*k), OsString::from(*v)));
    }
    out
}

pub fn msys_sh() -> PathBuf {
    find_msys_sh().expect("MSYS sh.exe available on host")
}

pub fn test_msys_sh_available() {
    let sh = find_msys_sh().expect("MSYS sh.exe must be found on this host (no skipping .sh tests)");
    assert!(sh.is_file(), "MSYS sh.exe path is a file: {}", sh.display());
}

pub fn msys_forward_path(p: &Path) -> String {
    msys_path(p)
}

pub fn win_slash_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

pub fn native_win_path(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\")
}

pub fn apply_env_shim(script: &[u8]) -> Vec<u8> {
    let replaced = replace_subslice(script, b"[Environment]::", b"[Proxy429Test.Env]::");
    let mut out = Vec::with_capacity(CLAUDE_ENV_SHIM.len() + replaced.len());
    out.extend_from_slice(CLAUDE_ENV_SHIM.as_bytes());
    out.extend_from_slice(&replaced);
    out
}

pub fn rewrite_claude_ps1_for_shim(script: &[u8]) -> Vec<u8> {
    apply_env_shim(script)
}

pub fn write_sh_stubs(stub_dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(stub_dir)?;
    let sh = find_msys_sh().expect("MSYS sh.exe for bash stub");
    let sh_posix = msys_path(&sh);
    let bash_body = format!("#!/bin/sh\nexec \"{sh_posix}\" \"$@\"\n");
    let bash_path = stub_dir.join("bash");
    std::fs::write(&bash_path, bash_body.as_bytes())?;
    set_exec_permissions(&bash_path);

    let sleep_body = b"#!/bin/sh\nread -t \"${1:-0}\" < /dev/zero 2>/dev/null || true\n";
    let sleep_path = stub_dir.join("sleep");
    std::fs::write(&sleep_path, sleep_body)?;
    set_exec_permissions(&sleep_path);
    Ok(())
}

pub fn write_grok_stub(dir: &Path, fail: bool) -> (PathBuf, String) {
    let stub_dir = dir.join("stub");
    std::fs::create_dir_all(&stub_dir).expect("create grok stub dir");
    let mut bat = String::from("@echo off\r\n");
    let mut sh = String::from("#!/bin/sh\n");
    if fail {
        bat.push_str("exit /b 1\r\n");
        sh.push_str("exit 1\n");
    } else {
        bat.push_str("echo   * grok-4.6 (default)\r\necho   - grok-4.5\r\nexit /b 0\r\n");
        sh.push_str("echo '  * grok-4.6 (default)'\necho '  - grok-4.5'\n");
    }
    std::fs::write(stub_dir.join("grok.bat"), bat.as_bytes()).expect("write grok.bat");
    let sh_file = stub_dir.join("grok");
    std::fs::write(&sh_file, sh.as_bytes()).expect("write grok stub");
    set_exec_permissions(&sh_file);
    let msys = msys_path(&stub_dir);
    (stub_dir, msys)
}

pub fn ps_child_env(
    profile_root: &Path,
    extra_path_dirs: &[&Path],
    overrides: &[(&str, &str)],
) -> Vec<(OsString, OsString)> {
    let dir_str = |sub: &str| -> String {
        let p = profile_root.join(sub);
        std::fs::create_dir_all(&p).expect("create isolated profile subdir");
        p.to_string_lossy().into_owned()
    };
    let userprofile = dir_str("profile");
    let appdata = dir_str("appdata");
    let localappdata = dir_str("localappdata");
    let temp = dir_str("temp");
    let xdg = dir_str("xdg");

    let mut map: BTreeMap<String, (OsString, OsString)> = BTreeMap::new();
    for (k, v) in child_env_base(&[]) {
        map.insert(k.to_string_lossy().to_uppercase(), (k, v));
    }
    let inherited_path = map
        .get("PATH")
        .map(|(_, v)| v.to_string_lossy().into_owned())
        .unwrap_or_else(|| {
            r"C:\Windows\System32;C:\Windows;C:\Windows\System32\WindowsPowerShell\v1.0".to_string()
        });

    for clear in [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_MODEL",
        "ANTHROPIC_BASE_URL",
        "XAI_API_KEY",
        "GROK_HOME",
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "PROXY429_TEST_ENV_DIR",
    ] {
        map.remove(clear);
    }

    let mut path_parts: Vec<String> = extra_path_dirs
        .iter()
        .map(|p| p.to_string_lossy().replace('/', "\\"))
        .collect();
    path_parts.push(inherited_path);
    let path_val = path_parts.join(";");

    let fixed: Vec<(&str, String)> = vec![
        ("PATH", path_val),
        ("USERPROFILE", userprofile.clone()),
        ("HOME", userprofile),
        ("APPDATA", appdata),
        ("LOCALAPPDATA", localappdata),
        ("TEMP", temp.clone()),
        ("TMP", temp),
        ("XDG_CONFIG_HOME", xdg),
    ];
    for (k, v) in fixed {
        map.insert(k.to_uppercase(), (OsString::from(k), OsString::from(v)));
    }
    for (k, v) in overrides {
        map.insert(
            k.to_uppercase(),
            (OsString::from(*k), OsString::from(*v)),
        );
    }
    map.into_values().collect()
}

pub fn sh_child_env(
    home: &Path,
    stub_dirs: &[&Path],
    overrides: &[(&str, &str)],
) -> Vec<(OsString, OsString)> {
    if let Some(first) = stub_dirs.first() {
        write_sh_stubs(first).expect("write bash/sleep stubs into first stub dir");
    }
    let mut merged: Vec<(String, String)> = vec![
        ("SHELL".into(), "/bin/bash".into()),
        ("ANTHROPIC_MODEL".into(), String::new()),
        ("ANTHROPIC_API_KEY".into(), String::new()),
        ("ANTHROPIC_BASE_URL".into(), String::new()),
        ("CLAUDE_CONFIG_DIR".into(), String::new()),
        ("XAI_API_KEY".into(), String::new()),
        ("GROK_HOME".into(), String::new()),
        ("CODEX_HOME".into(), String::new()),
    ];
    for (k, v) in overrides {
        let ks = (*k).to_string();
        let vs = (*v).to_string();
        if let Some(existing) = merged.iter_mut().find(|(mk, _)| mk.eq_ignore_ascii_case(&ks)) {
            existing.1 = vs;
        } else {
            merged.push((ks, vs));
        }
    }
    let refs: Vec<(&str, &str)> = merged
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    script_child_env(Some(home), stub_dirs, &refs)
}

pub async fn run_command_output(
    program: &OsStr,
    args: &[OsString],
    env: &[(OsString, OsString)],
    cwd: Option<&Path>,
    stdin_bytes: &[u8],
    timeout_secs: u64,
) -> std::io::Result<std::process::Output> {
    run_command_timeout(
        program,
        args,
        env,
        cwd,
        stdin_bytes,
        Duration::from_secs(timeout_secs),
    )
    .await
}

pub fn combined_output(out: &std::process::Output) -> String {
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    s
}

pub async fn run_ps1_with_stdin(
    script_path: &Path,
    args: &[&str],
    env: &[(OsString, OsString)],
    cwd: Option<&Path>,
    stdin_bytes: &[u8],
    timeout_secs: u64,
) -> std::io::Result<std::process::Output> {
    let ps = powershell();
    let mut os_args: Vec<OsString> = vec![
        OsString::from("-NoProfile"),
        OsString::from("-ExecutionPolicy"),
        OsString::from("Bypass"),
        OsString::from("-File"),
        OsString::from(native_win_path(script_path)),
    ];
    for a in args {
        os_args.push(OsString::from(*a));
    }
    run_command_output(
        ps.as_os_str(),
        &os_args,
        env,
        cwd,
        stdin_bytes,
        timeout_secs,
    )
    .await
}

pub async fn run_ps1_file(
    script_path: &Path,
    args: &[&str],
    env: &[(OsString, OsString)],
    cwd: &Path,
    timeout_secs: u64,
) -> std::process::Output {
    run_ps1_with_stdin(script_path, args, env, Some(cwd), &[], timeout_secs)
        .await
        .expect("run_ps1_file completed without timeout/spawn error")
}

pub async fn run_sh_with_stdin(
    script_path: &Path,
    args: &[&str],
    env: &[(OsString, OsString)],
    cwd: Option<&Path>,
    stdin_bytes: &[u8],
    timeout_secs: u64,
) -> std::io::Result<std::process::Output> {
    let sh = msys_sh();
    let mut os_args: Vec<OsString> = vec![OsString::from(msys_forward_path(script_path))];
    for a in args {
        os_args.push(OsString::from(*a));
    }
    run_command_output(
        sh.as_os_str(),
        &os_args,
        env,
        cwd,
        stdin_bytes,
        timeout_secs,
    )
    .await
}

pub async fn run_sh_file(
    script_path: &Path,
    args: &[&str],
    env: &[(OsString, OsString)],
    cwd: &Path,
    timeout_secs: u64,
) -> std::process::Output {
    run_sh_with_stdin(script_path, args, env, Some(cwd), &[], timeout_secs)
        .await
        .expect("run_sh_file completed without timeout/spawn error")
}

pub async fn run_sh_c(
    snippet: &str,
    env: &[(OsString, OsString)],
    cwd: &Path,
    timeout_secs: u64,
) -> std::process::Output {
    run_sh_c_with_stdin(snippet, env, Some(cwd), &[], timeout_secs)
        .await
        .expect("run_sh_c completed without timeout/spawn error")
}

pub async fn run_sh_c_with_stdin(
    snippet: &str,
    env: &[(OsString, OsString)],
    cwd: Option<&Path>,
    stdin_bytes: &[u8],
    timeout_secs: u64,
) -> std::io::Result<std::process::Output> {
    let sh = msys_sh();
    let args = [OsString::from("-c"), OsString::from(snippet)];
    run_command_output(sh.as_os_str(), &args, env, cwd, stdin_bytes, timeout_secs).await
}

pub async fn start_script_server(
    state: Arc<LogviewState>,
) -> (String, tokio::task::JoinHandle<()>) {
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1:0");
    std_listener.set_nonblocking(true).expect("nonblocking listener");
    let listener = tokio::net::TcpListener::from_std(std_listener).expect("tokio listener");
    let addr = listener.local_addr().expect("local_addr");
    let base = format!("http://{addr}");
    let handle = tokio::spawn(async move {
        let svc = p429_logview::router(state).into_make_service_with_connect_info::<std::net::SocketAddr>();
        let _ = axum::serve(listener, svc).await;
    });
    (base, handle)
}

pub async fn fetch_baked_script(state: &LogviewState, path_and_query: &str) -> RespOut {
    call_local(state, "GET", path_and_query, &[]).await
}

pub async fn fetch_script_code_body(
    state: &LogviewState,
    path_and_query: &str,
) -> (u16, Vec<u8>) {
    let r = fetch_baked_script(state, path_and_query).await;
    (r.status, r.body)
}

pub async fn serve_custom_script(
    kind: ScriptKind,
    tpl: &[u8],
    anchors: &[&str],
    is_sh: bool,
    path_and_query: &str,
    remote_addr: &str,
) -> (u16, Vec<u8>) {
    let mut req = p429_pipeline::ProxyRequest::new(
        http::Method::GET,
        path_and_query,
        bytes::Bytes::new(),
    );
    req.remote_addr = remote_addr.to_string();
    let resp = p429_logview::serve_script_template(kind, tpl, anchors, is_sh, &req);
    let (st, _, b) = super::collect_proxy_response(resp).await;
    (st, b)
}

pub fn seed_user_env(env_dir: &Path, name: &str, value: &str) {
    let d = env_dir.join("User");
    std::fs::create_dir_all(&d).expect("create shim env User dir");
    std::fs::write(d.join(name), value.as_bytes()).expect("write shim user env value");
}

pub fn read_user_env(env_dir: &Path, name: &str) -> Option<String> {
    std::fs::read(env_dir.join("User").join(name))
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

pub fn assert_user_env(env_dir: &Path, name: &str, want: &str) {
    let got = read_user_env(env_dir, name);
    assert_eq!(got.as_deref(), Some(want), "shim user env {name} mismatch");
}

pub fn assert_user_env_unset(env_dir: &Path, name: &str) {
    let p = env_dir.join("User").join(name);
    assert!(!p.exists(), "shim user env {name} should be unset, found {:?}", read_user_env(env_dir, name));
}

pub async fn run_claude_ps1(
    script: &[u8],
    home: &Path,
    env_dir: &Path,
    stdin: &str,
) -> (String, bool) {
    let work = tempfile::tempdir().expect("temp dir for claude ps1");
    let script_path = work.path().join("claude-setup-baked.ps1");
    let wrapper = apply_env_shim(script);
    std::fs::write(&script_path, &wrapper).expect("write wrapped claude ps1");
    let home_s = home.to_string_lossy().into_owned();
    let env_s = env_dir.to_string_lossy().into_owned();
    let env = ps_child_env(
        work.path(),
        &[],
        &[
            ("CLAUDE_CONFIG_DIR", home_s.as_str()),
            ("PROXY429_TEST_ENV_DIR", env_s.as_str()),
        ],
    );
    match run_ps1_with_stdin(&script_path, &[], &env, None, stdin.as_bytes(), 120).await {
        Ok(out) => {
            let ok = out.status.success();
            (combined_output(&out), ok)
        }
        Err(e) => (format!("failed to run claude ps1: {e}"), false),
    }
}

pub async fn must_run_claude_ps1(
    script: &[u8],
    home: &Path,
    env_dir: &Path,
    stdin: &str,
) -> String {
    let (out, ok) = run_claude_ps1(script, home, env_dir, stdin).await;
    assert!(ok, "claude ps1 script failed:\n{out}");
    out
}

pub async fn run_codex_ps1(script: &[u8], home: &Path, stdin: &str) -> (String, bool) {
    let work = tempfile::tempdir().expect("temp dir for codex ps1");
    let script_path = work.path().join("codex-setup-baked.ps1");
    std::fs::write(&script_path, script).expect("write codex ps1");
    let home_s = home.to_string_lossy().into_owned();
    let env = ps_child_env(
        work.path(),
        &[],
        &[
            ("CODEX_HOME", home_s.as_str()),
            ("PROXY429_SKIP_PROXY_FIX", "1"),
        ],
    );
    match run_ps1_with_stdin(&script_path, &[], &env, None, stdin.as_bytes(), 120).await {
        Ok(out) => {
            let ok = out.status.success();
            (combined_output(&out), ok)
        }
        Err(e) => (format!("failed to run codex ps1: {e}"), false),
    }
}

pub async fn must_run_codex_ps1(script: &[u8], home: &Path, stdin: &str) -> String {
    let (out, ok) = run_codex_ps1(script, home, stdin).await;
    assert!(ok, "codex ps1 script failed:\n{out}");
    out
}

pub async fn run_sh_script(
    script: &[u8],
    script_name: &str,
    home: &Path,
    extra_stub_dirs: &[&Path],
    overrides: &[(&str, &str)],
    stdin: &str,
    timeout_secs: u64,
) -> (String, bool) {
    let work = tempfile::tempdir().expect("temp dir for sh script");
    let script_path = work.path().join(script_name);
    let normalized = replace_subslice(script, b"\r\n", b"\n");
    std::fs::write(&script_path, &normalized).expect("write sh script");
    let fallback_stub = work.path().join("shims");
    let dirs: Vec<&Path> = if extra_stub_dirs.is_empty() {
        std::fs::create_dir_all(&fallback_stub).expect("create fallback stub dir");
        vec![fallback_stub.as_path()]
    } else {
        extra_stub_dirs.to_vec()
    };
    let env = sh_child_env(home, &dirs, overrides);
    let sh = msys_sh();
    let args = [OsString::from(msys_forward_path(&script_path))];
    match run_command_output(
        sh.as_os_str(),
        &args,
        &env,
        None,
        stdin.as_bytes(),
        timeout_secs,
    )
    .await
    {
        Ok(out) => {
            let ok = out.status.success();
            (combined_output(&out), ok)
        }
        Err(e) => (format!("failed to run sh script: {e}"), false),
    }
}

pub async fn run_claude_sh(script: &[u8], home: &Path, stdin: &str) -> (String, bool) {
    run_sh_script(
        script,
        "claude-setup-baked.sh",
        home,
        &[],
        &[("SHELL", "/bin/bash")],
        stdin,
        120,
    )
    .await
}

pub fn read_file_lossy(path: &Path) -> String {
    let b = std::fs::read(path)
        .unwrap_or_else(|e| panic!("read {} failed: {e}", path.display()));
    String::from_utf8_lossy(&b).into_owned()
}

pub fn read_file_bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path)
        .unwrap_or_else(|e| panic!("read {} failed: {e}", path.display()))
}

pub fn manifest_has_line(path: &Path, line: &str) -> bool {
    let data = read_file_lossy(path);
    data.split('\n').any(|l| l.trim_end_matches('\r') == line)
}

pub fn keep_rebuilt_errors(cfg: &str, ctx_win: i64, limit: i64) -> Vec<String> {
    let mut errs = Vec::new();
    let wants = [
        "approval_policy = \"never\"".to_string(),
        "sandbox_mode = \"workspace-write\"".to_string(),
        "[projects.'d:\\work\\demo']".to_string(),
        "trust_level = \"trusted\"".to_string(),
        "model_provider = \"proxy429\"".to_string(),
        "forced_login_method = \"api\"".to_string(),
        format!("model_context_window = {ctx_win}"),
        format!("model_auto_compact_token_limit = {limit}"),
        "web_search = \"live\"".to_string(),
        "[model_providers.proxy429]".to_string(),
        "base_url = \"http://127.0.0.1:8081/v1\"".to_string(),
        "wire_api = \"responses\"".to_string(),
        "supports_standalone_web_search = true".to_string(),
        "experimental_bearer_token = \"proxy429\"".to_string(),
    ];
    for w in wants {
        if !cfg.contains(&w) {
            errs.push(format!("rebuilt config.toml missing {w:?}\nconfig:\n{cfg}"));
        }
    }
    for unwanted in [
        "deepseek",
        "Model_Studio",
        "model_reasoning_effort",
        "notify",
        "~/.codex/models.json",
        "[tui]",
        "[mcp_servers",
        "model = \"",
        "model_catalog_json",
        "proxy429-models",
    ] {
        if cfg.contains(unwanted) {
            errs.push(format!("rebuilt config.toml still has {unwanted:?}\nconfig:\n{cfg}"));
        }
    }
    let forced_count = cfg.matches("forced_login_method").count();
    if forced_count != 1 {
        errs.push(format!(
            "forced_login_method expected 1 occurrence, got {forced_count}\nconfig:\n{cfg}"
        ));
    }
    errs
}

pub fn assert_keep_rebuilt(cfg: &str, ctx_win: i64, limit: i64) {
    let errs = keep_rebuilt_errors(cfg, ctx_win, limit);
    assert!(errs.is_empty(), "assert_keep_rebuilt failed:\n{}", errs.join("\n"));
}

pub fn python_toml_argv() -> Vec<OsString> {
    toml_python_argv().expect("Python with tomllib is available on this host")
}

pub async fn assert_valid_toml_file(path: &Path) -> Result<(), String> {
    let argv = python_toml_argv();
    let mut args: Vec<OsString> = argv[1..].to_vec();
    args.push(path.as_os_str().to_os_string());
    let env = child_env_base(&[]);
    let out = run_command_output(argv[0].as_os_str(), &args, &env, None, &[], 30)
        .await
        .map_err(|e| format!("python tomllib run error: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("config is not valid TOML (tomllib rejected):\n{}", combined_output(&out)))
    }
}

pub async fn assert_valid_toml(text: &str) -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let p = dir.path().join("config.toml");
    std::fs::write(&p, text.as_bytes()).map_err(|e| e.to_string())?;
    assert_valid_toml_file(&p).await
}

pub async fn assert_valid_toml_at(path: &Path) -> Result<(), String> {
    assert_valid_toml_file(path).await
}

pub async fn python_toml_eval(toml_text: &str, py_expr: &str) -> Result<String, String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let p = dir.path().join("config.toml");
    std::fs::write(&p, toml_text.as_bytes()).map_err(|e| e.to_string())?;
    let code = concat!(
        "import sys, tomllib; d = tomllib.load(open(sys.argv[1], 'rb')); ",
        "v = eval(sys.argv[2], {}, {'d': d, 'toml': d, 't': d}); ",
        "print(v if isinstance(v, str) else repr(v))"
    );
    let argv = python_toml_argv();
    let args: Vec<OsString> = vec![
        OsString::from("-I"),
        OsString::from("-c"),
        OsString::from(code),
        p.as_os_str().to_os_string(),
        OsString::from(py_expr),
    ];
    let env = child_env_base(&[]);
    let out = run_command_output(argv[0].as_os_str(), &args, &env, None, &[], 30)
        .await
        .map_err(|e| format!("python tomllib eval error: {e}"))?;
    if out.status.success() {
        let s = String::from_utf8_lossy(&out.stdout).into_owned();
        Ok(s.trim_end_matches(['\r', '\n']).to_string())
    } else {
        Err(combined_output(&out))
    }
}

pub struct GrokScriptVariant {
    pub name: &'static str,
    pub endpoint: &'static str,
    pub file: &'static str,
    pub ps1: bool,
}

pub const GROK_SCRIPT_VARIANTS: [GrokScriptVariant; 2] = [
    GrokScriptVariant {
        name: "ps1",
        endpoint: "/__groksetup.ps1",
        file: "grok-setup.ps1",
        ps1: true,
    },
    GrokScriptVariant {
        name: "sh",
        endpoint: "/__groksetup.sh",
        file: "grok-setup.sh",
        ps1: false,
    },
];

pub struct GrokScriptCase {
    pub name: String,
    pub query: String,
    pub queries: Vec<String>,
    pub seed: BTreeMap<String, String>,
    pub runs: usize,
    pub ctx_win: i32,
    pub compact: i32,
    pub stub_fails: bool,
    pub want: BTreeMap<String, usize>,
    pub forbidden: Vec<String>,
    pub want_out: Vec<String>,
    pub want_manifest: String,
}

pub fn grok_script_cases() -> Vec<GrokScriptCase> {
    vec![
        GrokScriptCase {
            name: "fresh-install-addresses-only".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::new(),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[endpoints]".to_string(), 1usize), ("xai_api_base_url = \"http://127.0.0.1:8081/v1\"".to_string(), 1usize), ("[features]".to_string(), 1usize), ("remote_fetch = false".to_string(), 1usize)]),
            forbidden: vec!["[models]".to_string(), "reasoning_efforts".to_string(), "models_base_url".to_string(), "model = \"".to_string()],
            want_out: Vec::new(),
            want_manifest: "original_config_existed=0\nmanaged_models=\n".to_string(),
        },
        GrokScriptCase {
            name: "v1-migration-cleanup".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[endpoints]\nmodels_base_url = \"http://127.0.0.1:8081/v1\"\n\n[models]\ndefault = \"fable\"\ndefault_reasoning_effort = \"high\"\nweb_search = \"fable-search\"\n\n[model.fable]\nmodel = \"fable\"\nname = \"fable\"\napi_backend = \"responses\"\nreasoning_efforts = [\"low\", \"high\"]\n\n[model.fable-search]\nmodel = \"fable-search\"\nsupports_backend_search = true\n\n[model.\"grok-4.6\"]\nmodel = \"fable\"\n\n[model.grok-4.6]\ntemperature = 0.3\n".to_string()), ("backup-proxy429/config.toml".to_string(), "[models]\ndefault = \"grok-4.6\"\n".to_string()), ("backup-proxy429/manifest.txt".to_string(), "original_config_existed=1\nmanaged_models=fable,fable-search,grok-4.6\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[models]".to_string(), 1usize), ("default = \"grok-4.6\"".to_string(), 1usize), ("web_search".to_string(), 0usize), ("default_reasoning_effort = \"high\"".to_string(), 1usize), ("[model.fable]".to_string(), 0usize), ("[model.fable-search]".to_string(), 0usize), ("[model.\"grok-4.6\"]".to_string(), 1usize), ("[model.grok-4.6]".to_string(), 1usize), ("temperature = 0.3".to_string(), 1usize), ("models_base_url".to_string(), 0usize), ("xai_api_base_url = \"http://127.0.0.1:8081/v1\"".to_string(), 1usize), ("remote_fetch = false".to_string(), 1usize)]),
            forbidden: vec!["fable-search".to_string(), "supports_backend_search".to_string()],
            want_out: vec!["Removed old [model.fable] (written by an earlier proxy429 setup)".to_string(), "Removed old [model.fable-search] (written by an earlier proxy429 setup)".to_string(), "Removed old [model.grok-4.6] (written by an earlier proxy429 setup)".to_string(), "Removed endpoints.models_base_url".to_string(), "Removed models.web_search".to_string(), "Restored models.default from the pre-install backup".to_string()],
            want_manifest: "original_config_existed=1\nmanaged_models=\n".to_string(),
        },
        GrokScriptCase {
            name: "multiline-backup-value-not-restored".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[endpoints]\nmodels_base_url = \"http://old:9/v1\"\n\n[models]\ndefault = \"fable\"\nweb_search = \"fable-search\"\n".to_string()), ("backup-proxy429/config.toml".to_string(), "[models]\ndefault = [\n  \"grok-4.6\",\n]\nweb_search = \"grok-4.6\"\n".to_string()), ("backup-proxy429/manifest.txt".to_string(), "original_config_existed=1\nmanaged_models=fable,fable-search\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("default = ".to_string(), 0usize), ("web_search = \"grok-4.6\"".to_string(), 1usize), ("models_base_url".to_string(), 0usize)]),
            forbidden: Vec::new(),
            want_out: vec!["Removed models.default".to_string(), "Restored models.web_search from the pre-install backup".to_string()],
            want_manifest: "original_config_existed=1\nmanaged_models=\n".to_string(),
        },
        GrokScriptCase {
            name: "v1-migration-rerun-keeps-user-content".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[models]\ndefault = \"fable\"\n\n[model.fable]\nmodel = \"fable\"\n".to_string()), ("backup-proxy429/manifest.txt".to_string(), "original_config_existed=1\nmanaged_models=fable\n".to_string())]),
            runs: 2,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[model.fable]".to_string(), 0usize), ("web_search".to_string(), 0usize)]),
            forbidden: Vec::new(),
            want_out: Vec::new(),
            want_manifest: "original_config_existed=0\nmanaged_models=\n".to_string(),
        },
        GrokScriptCase {
            name: "rewrite-existing-endpoints-and-features".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[endpoints]\nmodels_base_url = \"http://old:9/v1\"\nxai_api_base_url = \"https://api.x.ai/v1\"\ntimeout_ms = 5000\n\n[features]\nremote_fetch = true\ntelemetry = false\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("models_base_url".to_string(), 0usize), ("xai_api_base_url".to_string(), 1usize), ("xai_api_base_url = \"http://127.0.0.1:8081/v1\"".to_string(), 1usize), ("timeout_ms = 5000".to_string(), 1usize), ("telemetry = false".to_string(), 1usize), ("remote_fetch = false".to_string(), 1usize)]),
            forbidden: vec!["http://old:9/v1".to_string(), "api.x.ai".to_string(), "remote_fetch = true".to_string()],
            want_out: vec!["Removed endpoints.models_base_url".to_string(), "Rewrote endpoints.xai_api_base_url".to_string(), "Rewrote features.remote_fetch".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "append-then-idempotent".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::new(),
            runs: 2,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: Vec::new(),
            want_out: vec!["Added [compaction.pruning] retained = \"after_request\"".to_string(), "Kept compaction.pruning.retained".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "rewrite-existing-retained".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction]\nkeep_last_n_turns = 5\n\n[compaction.pruning]\nenabled = true\nkeep_last_n_turns = 3\nretained = \"every_prompt\"\n\n[models]\ndefault = \"old\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize), ("enabled = true".to_string(), 1usize), ("keep_last_n_turns = 3".to_string(), 1usize), ("keep_last_n_turns = 5".to_string(), 1usize)]),
            forbidden: vec!["\"every_prompt\"".to_string()],
            want_out: vec!["Rewrote compaction.pruning.retained".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "insert-key-into-existing-table".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\nenabled = true\n\n[models]\ndefault = \"old\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize), ("enabled = true".to_string(), 1usize)]),
            forbidden: Vec::new(),
            want_out: vec!["Added retained = \"after_request\" to existing [compaction.pruning]".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "insert-key-at-eof".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[models]\ndefault = \"old\"\n\n[compaction.pruning]\nenabled = true\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: Vec::new(),
            want_out: vec!["Added retained = \"after_request\" to existing [compaction.pruning]".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "option-off-leaves-table-alone".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\nretained = \"every_prompt\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"every_prompt\"".to_string(), 1usize)]),
            forbidden: vec!["after_request".to_string()],
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "conflict-top-level-dotted-key".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "compaction.pruning.retained = \"every_prompt\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("compaction.pruning.retained = \"every_prompt\"".to_string(), 1usize), ("[endpoints]".to_string(), 1usize)]),
            forbidden: vec!["[compaction.pruning]".to_string(), "after_request".to_string()],
            want_out: vec!["Cache-friendly edit skipped".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "conflict-inline-pruning-in-compaction".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction]\npruning = { retained = \"every_prompt\" }\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("pruning = { retained = \"every_prompt\" }".to_string(), 1usize)]),
            forbidden: vec!["[compaction.pruning]".to_string(), "after_request".to_string()],
            want_out: vec!["Cache-friendly edit skipped".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "rewrite-quoted-retained".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\n\"retained\" = \"every_prompt\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: vec!["\"every_prompt\"".to_string(), "\"retained\"".to_string()],
            want_out: vec!["Rewrote compaction.pruning.retained".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "multiline-content-not-rewritten".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\nnote = \"\"\"\nretained = \"keep-me\"\n\"\"\"\ntags = [\n  \"retained = keep-me\",\n]\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"keep-me\"".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize), ("\"\"\"".to_string(), 2usize), ("\"retained = keep-me\",".to_string(), 1usize)]),
            forbidden: Vec::new(),
            want_out: vec!["Added retained = \"after_request\" to existing [compaction.pruning]".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "models-multiline-content-not-rewritten".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[models]\nnickname = \"\"\"\ndefault = \"inner\"\n\"\"\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("default = \"inner\"".to_string(), 1usize), ("\"\"\"".to_string(), 2usize), ("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: vec!["model = \"".to_string(), "default = \"fable\"".to_string()],
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "enumeration-failure-skips-model-windows".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::new(),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: true,
            want: BTreeMap::from([("[endpoints]".to_string(), 1usize), ("[session]".to_string(), 1usize), ("auto_compact_threshold_percent = 95".to_string(), 1usize)]),
            forbidden: vec!["[model.\"".to_string(), "context_window".to_string()],
            want_out: vec!["Could not list Grok's built-in models".to_string(), "per-model context_window writes are skipped".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "baked-window-values".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&ctx=131072&compact=90".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::new(),
            runs: 0,
            ctx_win: 131072,
            compact: 90,
            stub_fails: false,
            want: BTreeMap::new(),
            forbidden: Vec::new(),
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "conflict-inline-no-space".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction]\npruning={retained=\"every_prompt\"}\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("pruning={retained=\"every_prompt\"}".to_string(), 1usize)]),
            forbidden: vec!["[compaction.pruning]".to_string(), "after_request".to_string()],
            want_out: vec!["Cache-friendly edit skipped".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "conflict-quoted-pruning-in-compaction".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction]\n\"pruning\" = { retained = \"every_prompt\" }\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("\"pruning\" = { retained = \"every_prompt\" }".to_string(), 1usize)]),
            forbidden: vec!["[compaction.pruning]".to_string(), "after_request".to_string()],
            want_out: vec!["Cache-friendly edit skipped".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "conflict-top-level-quoted-inline".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "\"compaction\" = { pruning = { retained = \"every_prompt\" } }\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("\"compaction\" = { pruning = { retained = \"every_prompt\" } }".to_string(), 1usize)]),
            forbidden: vec!["[compaction.pruning]".to_string(), "after_request".to_string()],
            want_out: vec!["Cache-friendly edit skipped".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "sibling-dotted-key-still-appends".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "compaction.keep_last_n_turns = 5\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("compaction.keep_last_n_turns = 5".to_string(), 1usize), ("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: Vec::new(),
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "existing-spaced-header".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction . pruning]\nretained = \"every_prompt\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction . pruning]".to_string(), 1usize), ("[compaction.pruning]".to_string(), 0usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: vec!["\"every_prompt\"".to_string()],
            want_out: vec!["Rewrote compaction.pruning.retained".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "cache-off-removes-table".to_string(),
            query: "".to_string(),
            queries: vec!["?base=http://127.0.0.1:8081/v1&cache=1".to_string(), "?base=http://127.0.0.1:8081/v1&cache=0".to_string()],
            seed: BTreeMap::from([("config.toml".to_string(), "[features]\nremote_fetch = false\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 0usize), ("retained = \"after_request\"".to_string(), 0usize), ("remote_fetch = false".to_string(), 1usize)]),
            forbidden: vec!["after_request".to_string()],
            want_out: vec!["Removed [compaction.pruning] (cache-friendly off".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "cache-off-on-off-round-trip".to_string(),
            query: "".to_string(),
            queries: vec!["?base=http://127.0.0.1:8081/v1&cache=0".to_string(), "?base=http://127.0.0.1:8081/v1&cache=1".to_string(), "?base=http://127.0.0.1:8081/v1&cache=0".to_string()],
            seed: BTreeMap::from([("config.toml".to_string(), "[features]\nremote_fetch = false\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 0usize), ("retained = \"after_request\"".to_string(), 0usize)]),
            forbidden: vec!["after_request".to_string()],
            want_out: vec!["Removed [compaction.pruning] (cache-friendly off".to_string(), "Added [compaction.pruning] retained".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "cache-off-keeps-sibling-keys".to_string(),
            query: "".to_string(),
            queries: vec!["?base=http://127.0.0.1:8081/v1&cache=1".to_string(), "?base=http://127.0.0.1:8081/v1&cache=0".to_string()],
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\nenabled = true\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("enabled = true".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 0usize)]),
            forbidden: Vec::new(),
            want_out: vec!["Removed compaction.pruning.retained (cache-friendly off; other keys kept)".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "cache-off-leaves-user-value".to_string(),
            query: "".to_string(),
            queries: vec!["?base=http://127.0.0.1:8081/v1&cache=0".to_string()],
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\nretained = \"every_prompt\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"every_prompt\"".to_string(), 1usize)]),
            forbidden: vec!["after_request".to_string()],
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "cache-off-keeps-commented-table".to_string(),
            query: "".to_string(),
            queries: vec!["?base=http://127.0.0.1:8081/v1&cache=1".to_string(), "?base=http://127.0.0.1:8081/v1&cache=0".to_string()],
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\n# tuned by hand\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("# tuned by hand".to_string(), 1usize)]),
            forbidden: vec!["after_request".to_string()],
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "cache-unspecified-leaves-table".to_string(),
            query: "".to_string(),
            queries: vec!["?base=http://127.0.0.1:8081/v1&cache=1".to_string(), "?base=http://127.0.0.1:8081/v1".to_string()],
            seed: BTreeMap::new(),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: Vec::new(),
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
    ]
}

pub fn grok_case_by_name(name: &str) -> GrokScriptCase {
    grok_script_cases()
        .into_iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("unknown grok script case {name:?}"))
}

pub async fn run_grok_case_both_variants(state: &LogviewState, case_name: &str) {
    run_grok_named_case(state, "ps1", case_name).await;
    run_grok_named_case(state, "sh", case_name).await;
}

pub async fn run_grok_named_case(
    state: &LogviewState,
    variant_name: &str,
    case_name: &str,
) {
    let v = GROK_SCRIPT_VARIANTS
        .iter()
        .find(|v| v.name == variant_name)
        .unwrap_or_else(|| panic!("unknown grok variant {variant_name:?} (expected \"ps1\" or \"sh\")"));
    let c = grok_case_by_name(case_name);
    run_grok_script_case(state, &v, &c).await;
}

pub async fn run_grok_script_case(
    state: &LogviewState,
    v: &GrokScriptVariant,
    c: &GrokScriptCase,
) {
    let dir = tempfile::tempdir().expect("case temp dir");
    let home = dir.path().join("grokhome");
    std::fs::create_dir_all(&home).expect("create GROK_HOME");
    let (stub_native, _stub_msys) = write_grok_stub(dir.path(), c.stub_fails);
    for (name, content) in &c.seed {
        let path = home.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create seed parent dirs");
        }
        std::fs::write(&path, content.as_bytes()).expect("write seed file");
    }
    let mut runs = c.runs;
    if runs == 0 {
        runs = 1;
        if !c.queries.is_empty() {
            runs = c.queries.len();
        }
    }
    let mut all_out = String::new();
    let script_path = dir.path().join(v.file);
    for i in 0..runs {
        let mut query = c.query.clone();
        if !c.queries.is_empty() {
            query = c.queries[c.queries.len() - 1].clone();
            if i < c.queries.len() {
                query = c.queries[i].clone();
            }
        }
        let target = format!("{}{}", v.endpoint, query);
        let (code, body) = fetch_script_code_body(state, &target).await;
        assert_eq!(
            code,
            200,
            "baking {} returned HTTP {code}: {}",
            v.file,
            String::from_utf8_lossy(&body)
        );
        std::fs::write(&script_path, &body).expect("write baked grok script");

        let run_out = if v.ps1 {
            let home_s = home.to_string_lossy().into_owned();
            let env = ps_child_env(
                dir.path(),
                &[&stub_native],
                &[
                    ("GROK_HOME", home_s.as_str()),
                    ("XAI_API_KEY", "proxy429"),
                ],
            );
            run_ps1_with_stdin(&script_path, &[], &env, None, b"", 120).await
        } else {
            let home_msys = msys_forward_path(&home);
            let env = sh_child_env(
                &home,
                &[&stub_native],
                &[
                    ("GROK_HOME", home_msys.as_str()),
                    ("XAI_API_KEY", "proxy429"),
                ],
            );
            run_sh_with_stdin(&script_path, &[], &env, None, b"", 120).await
        };
        match run_out {
            Ok(out) => {
                let text = combined_output(&out);
                if !out.status.success() {
                    panic!(
                        "grok script {} run failed ({:?}):\n{}\nconfig.toml (if any):\n{}",
                        v.file,
                        out.status.code(),
                        text,
                        std::fs::read_to_string(home.join("config.toml")).unwrap_or_default()
                    );
                }
                all_out.push_str(&text);
            }
            Err(e) => panic!("grok script {} timed out / failed to spawn: {e}", v.file),
        }
    }

    let cfg_path = home.join("config.toml");
    let text = read_file_lossy(&cfg_path);
    if let Err(e) = assert_valid_toml_file(&cfg_path).await {
        panic!("grok script produced invalid TOML: {e}\nconfig:\n{text}");
    }

    let mut want: BTreeMap<String, usize> = BTreeMap::new();
    if !c.stub_fails {
        let ctx_win = if c.ctx_win != 0 { c.ctx_win } else { 500_000 };
        let compact = if c.compact != 0 { c.compact } else { 95 };
        want.insert("[session]".to_string(), 1);
        want.insert(format!("auto_compact_threshold_percent = {compact}"), 1);
        want.insert("[model.\"grok-4.6\"]".to_string(), 1);
        want.insert("[model.\"grok-4.5\"]".to_string(), 1);
        want.insert(format!("context_window = {ctx_win}"), 2);
    }
    for (s, n) in &c.want {
        want.insert(s.clone(), *n);
    }

    let mut errs: Vec<String> = Vec::new();
    for (s, n) in &want {
        let got = count_str(&text, s);
        if got != *n {
            errs.push(format!("config.toml {s:?} count {got}, expected {n}"));
        }
    }
    for s in &c.forbidden {
        if text.contains(s.as_str()) {
            errs.push(format!("config.toml must not contain {s:?}"));
        }
    }
    for s in &c.want_out {
        if !all_out.contains(s.as_str()) {
            errs.push(format!("combined script output missing {s:?}"));
        }
    }
    if !c.want_manifest.is_empty() {
        let mp = home.join("backup-proxy429").join("manifest.txt");
        let got = std::fs::read(&mp)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_else(|e| format!("<read error: {e}>"));
        if got != c.want_manifest {
            errs.push(format!("manifest.txt = {got:?}, expected {:?}", c.want_manifest));
        }
    }
    assert!(
        errs.is_empty(),
        "grok case {} ({}) failed:\n{}\nconfig.toml:\n{text}\ncombined output:\n{all_out}",
        c.name,
        v.name,
        errs.join("\n")
    );
}
```

Note on `python_toml_eval` return value (`script_harness` doc comment line 710 is slightly informal — exact behavior): Python runs `v = eval(sys.argv[2], {}, {'d': d, 'toml': d, 't': d})` and prints `v` directly if `isinstance(v, str)` else `repr(v)` (Python `repr` formatting for ints/bools/lists/dicts, e.g. `500000`, `'abc'` for strings inside a list repr, `True`/`False` for Python bools, `None` for `None`), with trailing `\r`/`\n` stripped. Bindings available in `py_expr`: `d`, `toml`, `t` (all bound to the parsed `dict`). Use `assert_valid_toml(text).await` or `assert_valid_toml_at(&path).await` to check TOML validity (returns `Result<(), String>`, runs `toml_python_argv()` = `[python, "-I", "-c", "import sys, tomllib; tomllib.load(open(sys.argv[1], 'rb'))", path]`).

`GrokScriptCase` field meanings (exact port of `grok_script_test.go` `runGrokScriptCase` `cases` slice — **all 29 Go table cases are included** in `grok_script_cases()` in exact Go order):
- `name: String`: Go case name (e.g. `"fresh-install-addresses-only"`, `"v1-migration-cleanup"`, ..., `"cache-unspecified-leaves-table"`). `grok_script_cases().len() == 29`.
- `query: String` or `queries: Vec<String>`: when `queries` non-empty, each query in `queries` is run sequentially (1 run per entry unless `runs > queries.len()`); else `runs` runs (`runs == 0` -> 1 run) using `query`.
- `seed: BTreeMap<String, String>`: relative files under `GROK_HOME` (`home = tempdir/grokhome`) written before running (e.g. `"config.toml"`, `"backup-proxy429/config.toml"`, `"backup-proxy429/manifest.txt"`).
- `runs: usize`, `ctx_win: i32` (0 -> 500000), `compact: i32` (0 -> 95), `stub_fails: bool`: `write_grok_stub(dir, c.stub_fails)` plants `grok.bat` + `grok` stubs in `tempdir/stub` (first on PATH).
- `want: BTreeMap<String, usize>`: substring -> exact occurrence count in final `config.toml` (`want` merged with default expectations when `!stub_fails`: `[session]` 1, `auto_compact_threshold_percent = <compact>` 1, `[model."grok-4.6"]` 1, `[model."grok-4.5"]` 1, `context_window = <ctx_win>` 2 — overridden by `c.want` entries on key collision, matching Go's map assignment order). `forbidden: Vec<String>` must not appear. `want_out: Vec<String>` substrings must appear in concatenated combined stdout+stderr across runs. `want_manifest: String` (when non-empty) exact string equality of `GROK_HOME/backup-proxy429/manifest.txt`.
- `run_grok_script_case(state, &GrokScriptVariant, &GrokScriptCase)` panics with FULL diagnostics (config text, combined output, every failed assertion listed) on any mismatch — never weakens an assertion. It also runs `assert_valid_toml_file` (Python `tomllib`) on the output `config.toml` every time (matching Go `assertValidTOML`).
- Variant `ps1` runs via `powershell.exe -NoProfile -ExecutionPolicy Bypass -File <script>` with hermetic `ps_child_env` (`GROK_HOME=<native home>`, `XAI_API_KEY=proxy429`, stub dir first on PATH, 120s timeout). Variant `sh` runs via MSYS `sh.exe <msys_path(script)>` with `sh_child_env` (`GROK_HOME=<MSYS home>`, `XAI_API_KEY=proxy429`, stub dir + bash/sleep stubs on MSYS PATH, 120s timeout).
- IMPORTANT for `TestGrokScriptCacheFriendlyMerge` (`go_subtests` mapping): Go's baseline manifest `go_subtests` for this test has **30 entries**: `.../ps1`, `.../sh`, and 28 `.../ps1/<case-name>` entries (all 29 case names except `fresh-install-addresses-only` which was not in baseline `t.Run` naming? Actually baseline listed 28 `/ps1/<case>` subtests — map each `.../ps1/<case>` key in `subtest_map` to the Rust test(s) that execute `run_grok_named_case(&state, "ps1", "<case>")`, map `.../ps1` and `.../sh` to the tests that run the full `ps1` and full `sh` suites respectively, AND also run the 28 `<case>` cases under `"sh"` in your tests so every Go case+variant branch runs for real even though `/sh/<case>` keys are absent from baseline `go_subtests`). A clean pattern:
  - `test_grok_script_cache_friendly_merge_ps1` -> loops all 29 `grok_script_cases()` and calls `run_grok_named_case(&state, "ps1", &c.name).await` (or loops inside one async test with per-case `tokio::spawn` for speed — note spawning tasks on a fresh runtime works and keeps wall time ~4-8s instead of ~40s sequential!).
  - `test_grok_script_cache_friendly_merge_sh` -> loops all 29 cases for `"sh"`.
  - Plus individual `#[tokio::test]` wrappers per case/variant if you want 1:1 fine-grained `subtest_map` entries (e.g. `test_grok_cfm_ps1_v1_migration_cleanup` calling `run_grok_named_case(&state, "ps1", "v1-migration-cleanup")` and `test_grok_cfm_sh_v1_migration_cleanup` for `"sh"`) — then `subtest_map` for `.../ps1/<case>` points to the exact `ps1` case test, and `.../ps1` / `.../sh` map to the aggregate test(s) (or array of all case tests) that run those variants. Both satisfy `check_wave.py` as long as every `subtest_map` value appears in `cargo test --test l_scripts -- --list`.

---

## Source file mapping for Go os.ReadFile tests

### Finding from exhaustive grep of `.baseline/go-src/internal/logview/*_test.go` (all 12 test files)

**Go `logview` tests perform ZERO `os.ReadFile` of `.go` source files.** Every `os.ReadFile` call in `internal/logview` `*_test.go` reads a **runtime artifact file** (shim env file, `manifest.txt`, `config.toml`, baked script on disk, `program-settings.txt`). `TestCodexSetupWritesNoModelName` reads `codexSetupPS1`/`codexSetupSH` (`go:embed` byte slices), and `TestClaudeScriptHandlerByteHygiene`/`TestGrokScriptHandlerIgnoresOldParams` use embedded `[]byte` template constants — NOT `os.ReadFile("codex.go")`.

Complete list of `os.ReadFile` calls in `.baseline/go-src/internal/logview/*_test.go` and their exact Rust equivalents:

| Go location | Go expression read | What the test checks | Rust equivalent |
|---|---|---|---|
| `claude_script_test.go:105` (`assertUserEnv`) | `filepath.Join(envDir, "User", name)` | shim User-scope env file bytes equal `want` | `script_harness::read_user_env(env_dir, name) -> Option<String>` or `script_harness::assert_user_env(env_dir, name, want)` |
| `claude_script_test.go:118` (`assertUserEnvUnset`) | `filepath.Join(envDir, "User", name)` | file must not exist (`os.IsNotExist`) | `script_harness::assert_user_env_unset(env_dir, name)` |
| `codex_script_test.go:90` (`manifestHasLine`) | `path` (`backup-proxy429/manifest.txt`) | any line (trim `\r`) equals `line` | `script_harness::manifest_has_line(path, line)` or `script_harness::read_file_lossy(path)` |
| `codex_script_test.go:620` (`readFile`) | `path` (e.g. `models.json`, `config.toml`, `rcPath`) | exact bytes/string equality | `script_harness::read_file_lossy(path)` (String) or `script_harness::read_file_bytes(path)` (`Vec<u8>`) or `std::fs::read(path)` |
| `grok_script_test.go:588` (`runGrokScriptCase`) | `filepath.Join(home, "config.toml")` | contains/want/forbidden substring counts + `assertValidTOML` | `script_harness::read_file_lossy(&home.join("config.toml"))` + `script_harness::assert_valid_toml_file(&cfg_path).await` |
| `grok_script_test.go:631` (`runGrokScriptCase`) | `filepath.Join(home, "backup-proxy429", "manifest.txt")` | exact `manifest.txt` string equality | `std::fs::read_to_string(mp)` / `read_file_lossy` (or let `script_harness::run_grok_script_case` do it) |
| `lang_test.go:48,62,67,71` (`TestUILangHandlerWritesProgramSettings`) | `path` (`config.ProgramSettingsPath()` = `<dir>/program-settings.txt`), `config.ProgramSettingsPath()`, `configPath` | exact byte comparison before/after `POST /__uilang` (`program-settings.txt` changed for `en`/`zh`, restored for `""`, unchanged on invalid `fr`, `config.json` NEVER changed) | `std::fs::read(&rig.config.program_settings_path()).unwrap()` and `std::fs::read(&rig.config.current_config_path()).unwrap()` (note: `TempConfigDir` also exposes `rig.temp.program_settings` and `rig.temp.config_path` `PathBuf` fields — `config.program_settings_path()` is the config package's path, prefer `rig.config.program_settings_path()` to match `config.ProgramSettingsPath()` exactly). |

`exec.Command` / `os.Getenv` external process uses in Go `logview` tests (all covered by `script_harness`):
- `claude_script_test.go` / `codex_script_test.go`: `powershell.exe -NoProfile -ExecutionPolicy Bypass -File <scriptPath>` -> `script_harness::run_claude_ps1`, `run_codex_ps1`, `run_ps1_file`, `run_ps1_with_stdin`.
- `grok_script_test.go:502`: `exec.Command(p, "-c", "[ -d /c/Windows ]")` — shell detection for `grokShell`; on Rust just use `script_harness::msys_sh()` / `test_msys_sh_available()` (never run `bash` from ambient PATH — it resolves to WSL!).
- `grok_script_test.go:650,670` (`assertValidTOML`/`tomlPython`): `python -I -c "import sys, tomllib; tomllib.load(open(sys.argv[1], 'rb'))" <path>` and `python -c "import tomllib"` -> `script_harness::python_toml_argv()`, `assert_valid_toml_file`, `assert_valid_toml`, `assert_valid_toml_at`, `python_toml_eval`.
- `lang_test.go:173`: `node --check <file.js>` -> use `p429_testkit::node_exe()` + `p429_testkit::run_command_timeout` with `child_env_base(&[])` (worked example in `tests/support_smoke.rs` `smoke_doc_en_source_and_node`).
- `parse_test.go:100`: `node <harness.js>` -> same (`p429_testkit::node_exe()`, `run_command_timeout` — write harness JS file in a tempdir and pass its path as arg).

### Provided source-mapping helpers anyway (in case any ported source-inspection or string-grep test wants Go file naming)

If you map a Go filename to Rust source text:
- `p429_logview::go_test_source_text(go_name: &str) -> Option<String>` (also `p429_logview::test_internals::go_test_source_text`) and `p429_logview::extract_js_func(src: &str, name: &str) -> Option<String>`.
- `support::go_source_text(go_filename: &str) -> String` (returns `""` for unknown names) and `support::go_source_text_opt(go_filename: &str) -> Option<String>`.

Exact mapping in `go_test_source_text` / `go_source_text_opt`:
| Input basename | Returned text | Notes |
|---|---|---|
| `"codex.go"` | `src/codex.rs` | contains verbatim ZH+EN prohibition comments |
| `"grok.go"` | `src/grok.rs` | contains verbatim ZH+EN prohibition comments |
| `"claude.go"` | `src/claude.rs` | contains verbatim ZH+EN prohibition comments |
| `"logview.go"` | `src/logview.rs` + `"\n"` + `src/lib.rs` | contains prohibition comments + handlers |
| `"config.go"` | `src/config.rs` | config handlers |
| `"status.go"` | `src/status.rs` | status handlers + `FlightInfo`/`LogData` |
| `"preview.go"` | `src/preview.rs` | preview handler |
| `"scripts.go"` | `src/scripts.rs` | shared bake/validation logic |
| `"page.go"` | `src/page.rs` + `"\n"` + `p429_logview::LOG_VIEWER_HTML` | `extract_js_func(&go_source_text("page.go"), "parseSSEHTML")` works — `parseSSEHTML` JS function is inside `LOG_VIEWER_HTML` |
| `"doc.go"` | `src/doc_generated.rs` | `LOG_VIEWER_DOC_ZH`/`EN` definitions |
| `"page.html"` (support `go_source_text` only) | `p429_logview::LOG_VIEWER_HTML` | HTML template |
| `"codex-setup.ps1"` / `".sh"`, `"grok-setup.ps1"` / `".sh"`, `"claude-setup.ps1"` / `".sh"` (support `go_source_text` only) | corresponding `include_bytes!` script template decoded UTF-8 lossy | raw embedded template before baking |

Additional JS/HTML test helpers in `support`:
- `support::js_extract(source, func_name) -> Option<String>`: Go `extractJSFunc` exact port (`parse_test.go:11`) — use this for `parse_test.go`.
- `support::js_extract_aware(source, func_name) -> Option<String>`: `p429_testkit::extract_js_func` (comment/template-literal aware).
- `support::script_ranges(page: &str) -> Vec<(usize, usize)>`: ports `lang_test.go:102` `scriptRanges` — returns byte ranges `[start, end)` of `<script>...</script>` bodies in order. Slice bytes `&page.as_bytes()[s..e]` and write to `.js` files for `node --check` (or `String::from_utf8_lossy`).

---

## Script harness guide (for l_scripts worker)

All script helpers are in `support::script_harness` (`use support::script_harness as sh;`). Every helper below is parallel-safe, hermetic (never touches real user profile, real HKCU/HKLM environment registry, or real `.bashrc`/`CODEX_HOME`/`GROK_HOME`), and uses real binaries on this host.

### Verified host tool paths
- PowerShell: `sh::powershell()` = `C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe` (from `p429_testkit::powershell_exe()`).
- MSYS shell: `sh::msys_sh()` = `C:\Users\aaahzb\AppData\Local\Programs\Git\usr\bin\sh.exe` (`p429_testkit::find_msys_sh()`, bash `5.3.20(1)-release`). `sh::test_msys_sh_available()` asserts it exists (panics if missing — never skip). `sh::grok_shell(ps1: bool) -> PathBuf` returns PowerShell if `ps1` else MSYS `sh.exe`.
- Node: `p429_testkit::node_exe()` = `C:\Program Files\nodejs\node.exe`.
- Python with `tomllib`: `sh::python_toml_argv() -> Vec<OsString>` (wraps `p429_testkit::toml_python_argv()`).

### Path rules (critical — do not mix up)
| Helper | Output form | Use for |
|---|---|---|
| `sh::msys_forward_path(p: &Path) -> String` | `/c/Users/...` (`p429_testkit::msys_path`, lowercase drive letter) | MSYS `sh.exe` positional script argument, shell redirections/builtins inside `.sh` or `-c` snippets, MSYS `HOME`/`GROK_HOME`/`rc_file` values inside `.sh` runs |
| `sh::msys_path_str(s: &str) -> String` | `/d/...` | Go `msysPath(string)` exact port when you already have a string path |
| `sh::win_slash_path(p: &Path) -> String` | `D:/...` | Native Windows programs accepting forward slashes (Python scripts, etc.) |
| `sh::native_win_path(p: &Path) -> String` | `D:\...` | `powershell.exe -File` argument and `CODEX_HOME`/`GROK_HOME`/`CLAUDE_CONFIG_DIR` env vars passed to `.ps1` |

`run_ps1_file` / `run_ps1_with_stdin` / `run_claude_ps1` / `run_codex_ps1` already apply `native_win_path` to the script `-File` argument for you — pass native `Path` objects.

### Running `.ps1` scripts

Invocation used by all `.ps1` runners: `<powershell.exe> -NoProfile -ExecutionPolicy Bypass -File <native_windows_script_path> [args...]` with stdin written as RAW bytes (`b"y\n"` for confirmation prompts — never CRLF-converted!).

Environment: `sh::ps_child_env(profile_root: &Path, extra_path_dirs: &[&Path], overrides: &[(&str, &str)]) -> Vec<(OsString, OsString)>` builds a hermetic Windows env:
- Creates and points `USERPROFILE`, `HOME`, `APPDATA`, `LOCALAPPDATA`, `TEMP`, `TMP`, `XDG_CONFIG_HOME` to isolated subdirs under `profile_root` (`profile`, `appdata`, `localappdata`, `temp`, `xdg`).
- `PATH` = native `extra_path_dirs` (`;`-joined, converted to `\`) FIRST, then inherited system `PATH` (so `grok.bat` and other stubs in `extra_path_dirs` win).
- Preserves `SystemRoot`/`SystemDrive`/`ComSpec`/`PATHEXT`.
- Removes ambient `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_MODEL`, `ANTHROPIC_BASE_URL`, `XAI_API_KEY`, `GROK_HOME`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `PROXY429_TEST_ENV_DIR` before applying `overrides`.

High-level `.ps1` helpers (all `async`):
1. `sh::fetch_baked_script(state: &LogviewState, path_and_query: &str) -> RespOut` or `sh::fetch_script_code_body(state, target) -> (u16, Vec<u8>)` — bakes via real local handler (`call_local` GET). Panics/asserts in higher helpers if status != 200. (Go `bakeClaudePS1`/`bakeCodexPS1`: `fetch_baked_script(&rig.state, &format!("/__claude...ps1{q}")).await` then assert `r.status == 200`, `r.body`.)
2. Claude `.ps1` (uses Go's exact C# `[Environment]::` shim — `sh::CLAUDE_ENV_SHIM`, never touches real user env):
   - `sh::run_claude_ps1(script: &[u8], home: &Path, env_dir: &Path, stdin: &str) -> (String, bool)` — Go `runClaudePS1`: wraps `CLAUDE_ENV_SHIM` + replaces `[Environment]::` with `[Proxy429Test.Env]::` via `sh::apply_env_shim(script)` (also exported as `rewrite_claude_ps1_for_shim`), writes `claude-setup-baked.ps1` in a fresh tempdir, sets `CLAUDE_CONFIG_DIR=<native home>` and `PROXY429_TEST_ENV_DIR=<native env_dir>`, timeout 120s. Returns `(combined_stdout_stderr, exit_success_bool)`.
   - `sh::must_run_claude_ps1(script: &[u8], home: &Path, env_dir: &Path, stdin: &str) -> String` — Go `mustRunClaudePS1`: panics on failure with full output, returns combined output on success.
   - Shim helpers: `sh::seed_user_env(env_dir, name, value)` (writes `<env_dir>/User/<name>`), `sh::read_user_env(env_dir, name) -> Option<String>`, `sh::assert_user_env(env_dir, name, want)`, `sh::assert_user_env_unset(env_dir, name)`.
   - `home` in Go `TestClaudeScriptPS1Lifecycle` is `t.TempDir()` (the script writes `backup-proxy429/manifest.txt` inside `CLAUDE_CONFIG_DIR`). Pass `CLAUDE_CONFIG_DIR` home and `PROXY429_TEST_ENV_DIR` shim dir per test (`let home = tempdir(); let env_dir = tempdir();`).
3. Codex `.ps1`:
   - Constants: `sh::CODEX_INSTALL_Q` (`"?base=http://127.0.0.1:8081/v1&ctx=131072&compact=90"`), `sh::CODEX_RERUN_Q` (`"?base=http://127.0.0.1:8081/v1&ctx=200000&compact=85"`), `sh::CODEX_RESTORE_Q` (`"?action=restore"`), `sh::RICH_SEED` (exact `richSeed` string from `codex_script_test.go`).
   - `sh::run_codex_ps1(script: &[u8], home: &Path, stdin: &str) -> (String, bool)` — sets `CODEX_HOME=<native home>` and `PROXY429_SKIP_PROXY_FIX=1` (skips real `NO_PROXY` registry write), timeout 120s.
   - `sh::must_run_codex_ps1(script: &[u8], home: &Path, stdin: &str) -> String` — panics on non-zero exit.
   - Assertions: `sh::assert_keep_rebuilt(cfg: &str, ctx_win: i64, limit: i64)` / `sh::keep_rebuilt_errors(...) -> Vec<String>` (exact `assertKeepRebuilt` from `codex_script_test.go:138` including `forced_login_method` count 1 and unwanted-substring checks), `sh::manifest_has_line(path, line)`, `sh::assert_valid_toml(text).await` / `assert_valid_toml_file(&path).await`.
4. Generic `.ps1` (for Grok or custom args):
   - `sh::run_ps1_file(script_path: &Path, args: &[&str], env: &[(OsString, OsString)], cwd: &Path, timeout_secs: u64) -> std::process::Output` (panics on spawn/timeout error) or `sh::run_ps1_with_stdin(..., stdin_bytes: &[u8], timeout_secs: u64) -> io::Result<Output>` (returns `Result` so timeout/spawn failures can be asserted!).
   - `sh::combined_output(out: &std::process::Output) -> String` concatenates `stdout` then `stderr` lossy (like Go `CombinedOutput`, modulo exact interleaving of stdout/stderr bytes — Go also concatenates from two buffers or one merged pipe; here `stdout` followed by `stderr`).
   - `sh::env_with_overrides(&[("KEY", "VAL")]) -> Vec<(OsString, OsString)>` = Go `envWithOverrides` over inherited env (use `ps_child_env` when you need full home isolation — `env_with_overrides` inherits ambient PATH and user vars except overridden keys, matching Go's `envWithOverrides` behavior when a test specifically wants inherited env).

### Running `.sh` scripts (MSYS `sh.exe` — NEVER skip, NEVER invoke bare `bash`)

MSYS environment & stubs:
- `sh::sh_child_env(home: &Path, stub_dirs: &[&Path], overrides: &[(&str, &str)]) -> Vec<(OsString, OsString)>` builds MSYS env via `p429_testkit::script_child_env(Some(home), stub_dirs, &refs)`:
  - MSYS `PATH` = `<stub_dirs msys paths...>:/usr/local/bin:/usr/bin:/bin` (stub dirs first). `HOME` is MSYS `/c/...` of `home`.
  - **Automatically writes LF `bash` and `sleep` stubs into `stub_dirs[0]`** if `stub_dirs` is non-empty (`sh::write_sh_stubs(stub_dirs[0])`). `bash` stub content: `#!/bin/sh\nexec "<msys_path(sh.exe)>" "$@"\n` — resolves to MSYS bash 5.3 instead of WSL `C:\Windows\System32\bash.exe`. `sleep` stub: `#!/bin/sh\nread -t "${1:-0}" < /dev/zero 2>/dev/null || true\n` (MinGit `usr/bin` has NO `sleep.exe`; verified `sleep 0.3` waits ~0.34s and exits 0).
  - Defaults `SHELL=/bin/bash` (only string-matched by scripts to pick `.bashrc`), clears `ANTHROPIC_MODEL`, `ANTHROPIC_API_KEY`, `ANTHROPIC_BASE_URL`, `CLAUDE_CONFIG_DIR`, `XAI_API_KEY`, `GROK_HOME`, `CODEX_HOME` to `""` before applying `overrides` (pass overrides AFTER to set specific values, e.g. `("XAI_API_KEY", "proxy429")`).
  - Note: `script_child_env` inherits ambient env vars via `child_env_base` (like `SystemRoot`, `SystemDrive`, `ComSpec`, `PATHEXT`, `TEMP`, `TMP`), with MSYS `PATH` and `HOME` overridden. Any ambient var you don't clear via defaults or `overrides` could theoretically leak in — `sh_child_env` already clears the tool-specific ones (`ANTHROPIC_*`, `XAI_API_KEY`, `GROK_HOME`, `CODEX_HOME`). If a script checks another var, pass `("VAR", "")` in `overrides`.
  - If you pass `stub_dirs: &[]` (empty) to `sh_child_env`, `bash` will NOT be on PATH (and bare `bash` could fall through to WSL if `/c/Windows/system32` were in PATH — it is NOT in MSYS `PATH` here, so bare `bash` fails with `command not found` rather than WSL, but scripts invoking `bash` need your stub!). **Recommendation: always pass at least one stub dir** `&[&stub]` (even an otherwise empty temp stub dir — `sh_child_env` puts `bash` and `sleep` stubs into it automatically), or call `sh::run_sh_script` / `sh::run_claude_sh` which create a fallback `shims` dir for you when `extra_stub_dirs` is empty.
- Grok binary stub: `sh::write_grok_stub(dir: &Path, fail: bool) -> (PathBuf, String)` — exact port of `writeGrokStub` (`grok_script_test.go:514`). Creates `<dir>/stub/grok.bat` (CRLF, prints `  * grok-4.6 (default)` and `  - grok-4.5`, `exit /b 0` — or `exit /b 1` when `fail=true`) and `<dir>/stub/grok` (LF `#!/bin/sh` printing the same two lines or `exit 1`). Returns `(native_stub_dir, msys_stub_dir)`. Pass `&native_stub_dir` in `extra_path_dirs` for `.ps1` (`ps_child_env`) and in `stub_dirs` for `.sh` (`sh_child_env`).

High-level `.sh` helpers (all `async`):
1. `sh::run_sh_with_stdin(script_path: &Path, args: &[&str], env: &[(OsString, OsString)], cwd: Option<&Path>, stdin_bytes: &[u8], timeout_secs: u64) -> std::io::Result<Output>`: runs `<sh.exe> <msys_forward_path(script_path)> [args...]`. Writes raw `stdin_bytes` (pass `b""` for empty, `b"y\n"` for confirm restore — **do not** use Python/text CRLF translation).
2. `sh::run_sh_file(script_path, args, env, cwd: &Path, timeout_secs) -> Output`: same with `stdin = b""`, panics on spawn/timeout error.
3. `sh::run_sh_c(snippet: &str, env, cwd: &Path, timeout_secs: u64) -> Output` and `sh::run_sh_c_with_stdin(snippet, env, cwd: Option<&Path>, stdin_bytes, timeout_secs) -> io::Result<Output>`: runs `<sh.exe> -c <snippet>` directly on `sh.exe`.
4. `sh::run_sh_script(script: &[u8], script_name: &str, home: &Path, extra_stub_dirs: &[&Path], overrides: &[(&str, &str)], stdin: &str, timeout_secs: u64) -> (String, bool)`: normalizes script bytes `\r\n` -> `\n` (LF-only on disk!), writes `<fresh_tempdir>/<script_name>`, builds `sh_child_env` (with `bash`/`sleep` stubs guaranteed in fallback dir if `extra_stub_dirs` empty), runs MSYS `sh.exe <msys script>`, returns `(combined_output, exit_ok)`.
5. `sh::run_claude_sh(script: &[u8], home: &Path, stdin: &str) -> (String, bool)`: convenience for Claude `.sh` with `SHELL=/bin/bash` and 120s timeout.
6. `sh::start_script_server(state: Arc<LogviewState>) -> (String, tokio::task::JoinHandle<()>)`: binds `127.0.0.1:0`, serves `p429_logview::router(state)` via `axum::serve` with `into_make_service_with_connect_info::<SocketAddr>()` (so `ConnectInfo` is populated from real TCP peer and `is_local_remote` passes). Returns `("http://127.0.0.1:<port>", join_handle)`. **Call `handle.abort()` at the end of your test** to stop the server task cleanly. Fetch over real HTTP with `support::http_get_base(&base, "/__codexsetup.ps1?ctx=131072").await -> RespOut` (handles `Transfer-Encoding: chunked` de-chunking, returns status/headers/body). Note: scripts baked via `serve_script_template` only bake `base`/`ctx`/`compact`/`cache`/`action` from the URL query — they fetch config/commands from the `base` you pass, NOT from the server that served the script, unless the test passes `base` explicitly. Most Go script tests bake `base=http://127.0.0.1:8081/v1` (or `http://127.0.0.1:8080`) via `serveCodexScript` without any real upstream listening — the setup scripts only write config files pointing at that URL (they do not contact `base` during setup). Check each Go test to confirm before assuming network calls happen.

### The 2 baseline-skipped tests — MUST run for real and be `status: "verified"`

`manifest.json` `go_baseline_skipped == true` entries (these are the ONLY 2 in the entire 695-entry manifest):
- `internal/logview::TestClaudeScriptSHLifecycle` (`kind=go_test`, `file=None`, `go_subtests=[]`, fragment=`logview_l_scripts.json`)
- `internal/logview::TestGrokScriptSHXaiApiKeyLifecycle` (`kind=go_test`, `file=None`, `go_subtests=[]`, fragment=`logview_l_scripts.json`)

Both are in `l_scripts`. Port every assertion branch from Go source (full bodies quoted/verified in smoke tests):
- `TestClaudeScriptSHLifecycle` (`claude_script_test.go:266-376`): `go_subtests` is `[]` -> `subtest_map: {}`. Full lifecycle install (`?base=http://127.0.0.1:8080&ctx=131072&compact=90`) -> refresh (`?base=http://127.0.0.1:8080&ctx=200000&compact=85` -> `CLAUDE_CODE_AUTO_COMPACT_WINDOW='170000'`, no `117964`, still 1 block) -> restore (`?action=restore`, stdin `"y\n"`, rc restored to `"# user line\nexport FOO=1\n"`, `ANTHROPIC_BASE_URL` gone, `~/.claude/backup-proxy429` directory deleted). Checks `manifest.txt` exact content `format=rc-v1\nrc_file=<msys_home>/.bashrc\n`, no `ANTHROPIC_MODEL` in rc. A verified reference port of this test runs green in `tests/support_smoke.rs` (`smoke_msys_stubs_and_sh_lifecycles`).
- `TestGrokScriptSHXaiApiKeyLifecycle` (`grok_script_test.go:712-891`): `go_subtests` is `[]` -> `subtest_map: {}`. All 3 home scenarios (Windows uses regular `.bashrc` file, NOT symlink — `grok_script_test.go:767-771`): (1) install `?base=http://127.0.0.1:8081/v1` -> 1 `# >>> proxy429 grok build setup >>>` block, `export XAI_API_KEY='proxy429'`, user lines kept, output contains `XAI_API_KEY placeholder written to`, marker `GROK_HOME/backup-proxy429/xai-api-key-created` content == `"rc_file=<msys_home>/.bashrc\n"`; rerun keeps 1 block; restore (`?action=restore`, stdin `b"y\n"`) removes block and backup dir. (2) rc seeded with `export XAI_API_KEY='sk-real'` -> no block added, output contains `already exported by`. (3) user edits `'proxy429'` -> `'sk-user'` -> rerun output contains `edited since installation`, restore leaves block and `sk-user` in place. MUST unset `XAI_API_KEY` in child env (`("XAI_API_KEY", "")`). A complete verified port of ALL of these assertions runs green in `tests/support_smoke.rs` (`smoke_grok_sh_xai_api_key_full_lifecycle`). You can copy that exact structure into `tests/l_scripts.rs` as your test (keep assertions intact!) plus run your full test suite twice.

### Parallel script test execution speed tip
Many `.ps1` cases take ~0.4-1.5s each and there are ~60+ script runs in `l_scripts`. They are completely independent when each uses its own `tempfile::tempdir()` (or `new_rig()`). Use default parallel cargo test threads; inside a single Go table test that loops independent subtests (like `TestGrokScriptCacheFriendlyMerge`'s 29 cases), you can `tokio::spawn` the per-case futures (passing `Arc<LogviewState>` clones from `rig.state.clone()`) to run cases concurrently within one Rust test and finish in a few seconds. `run_grok_script_case` uses only `tempfile::tempdir()` and per-call child envs — safe to run concurrently (verified in `smoke_ps1_lifecycles_and_grok_runner`).

### Python `tomllib` usage examples
```rust
// Validate file TOML:
sh::assert_valid_toml_at(&cfg_path).await.expect("valid TOML");
// Or from string:
sh::assert_valid_toml(&toml_text).await?;
// Or arbitrary Python expression over parsed dict (bound as d / toml / t):
let win = sh::python_toml_eval(&toml_text, "t['model']['grok-4.6']['context_window']").await?;
assert_eq!(win, "500000");
let has_cat = sh::python_toml_eval(&toml_text, "'model_catalog_json' in d").await?;
assert_eq!(has_cat, "False"); // Python repr of False
```

---

## Group ID partition summary

Sources read: `tools/coverage/plan/logview_groups.json`, `tools/coverage/plan/ownership.json` (dict keyed by fragment filename), `tools/coverage/manifest.json` (695 total entries: 79 `internal/logview::*` `go_test` IDs + 27 `/__*` `endpoint::*` IDs = 106 `logview` assigned manifest IDs total).

Partition totals check: 27 + 27 + 25 = **79 `go_test` IDs**; 6 + 16 + 5 = **27 `endpoint` IDs**; assigned IDs per fragment 33 + 43 + 30 = **106** — exact partition of all 106 IDs, verified equal to `ownership.json` lists programmatically.

### 1. `l_scripts` (33 assigned IDs: 27 `go_test` + 6 `endpoint`)

- Fragment: `tools/coverage/maps/logview_l_scripts.json` (registered in `ownership.json` under `logview_l_scripts.json`)
- Rust test target: `crates/logview/tests/l_scripts.rs` (run: `cargo test -p p429-logview --locked --offline --test l_scripts`)
- Source Go files: `internal/logview/claude_script_test.go`, `internal/logview/claude_test.go`, `internal/logview/codex_script_test.go`, `internal/logview/codex_test.go`, `internal/logview/grok_script_test.go`
- Counts: `27` `go_test` IDs + `6` `endpoint` IDs = **33 assigned IDs**; `test_count=27`, `subtest_count=32` (sum of `go_subtests` in `logview_groups.json`).
- All `assigned_ids` in `ownership.json` order (33):
  ```text
  endpoint::GET /__claudesetup.ps1
  endpoint::GET /__claudesetup.sh
  endpoint::GET /__codexsetup.ps1
  endpoint::GET /__codexsetup.sh
  endpoint::GET /__groksetup.ps1
  endpoint::GET /__groksetup.sh
  internal/logview::TestClaudeScriptHandlerBake
  internal/logview::TestClaudeScriptHandlerByteHygiene
  internal/logview::TestClaudeScriptHandlerLocalOnly
  internal/logview::TestClaudeScriptHandlerValidation
  internal/logview::TestClaudeScriptPS1LegacyV1Upgrade
  internal/logview::TestClaudeScriptPS1Lifecycle
  internal/logview::TestClaudeScriptPS1RestoreLeavesEditedValue
  internal/logview::TestClaudeScriptSHLifecycle
  internal/logview::TestClaudeSetupPS1Markers
  internal/logview::TestClaudeSetupSHMarkers
  internal/logview::TestCodexScriptDuplicateKeyPS1
  internal/logview::TestCodexScriptFreshMachinePS1
  internal/logview::TestCodexScriptHandlerBake
  internal/logview::TestCodexScriptHandlerLocalOnly
  internal/logview::TestCodexScriptHandlerValidation
  internal/logview::TestCodexScriptLeavesUserCatalogPS1
  internal/logview::TestCodexScriptLegacyCatalogCleanupPS1
  internal/logview::TestCodexScriptMenuBomAndCommentPS1
  internal/logview::TestCodexScriptNeverTouchesUserModelsPS1
  internal/logview::TestCodexScriptWindowLifecyclePS1
  internal/logview::TestCodexSetupPS1Markers
  internal/logview::TestCodexSetupSHMarkers
  internal/logview::TestCodexSetupWritesNoModelName
  internal/logview::TestGrokScriptCacheFriendlyMerge
  internal/logview::TestGrokScriptSHXaiApiKeyLifecycle
  internal/logview::TestLogViewerSetupClientSwitch
  internal/logview::TestLogViewerSharedWindowRow
  ```
- Per-Go-test mapping (`logview_groups.json` `go_tests`): exact `go_subtests` array for each `go_test` ID must appear as keys of `subtest_map` when `status` is `"verified"` (and run all table rows/subtests Go executes, including ones manifest omitted such as `/sh/...` under `TestGrokScriptCacheFriendlyMerge` — see notes below).

| Go test (`go_test`) | Manifest ID | Go file:lines | `go_subtests` count | `go_subtests` keys |
|---|---|---|---:|---|
| `TestClaudeScriptHandlerBake` | `internal/logview::TestClaudeScriptHandlerBake` | `internal/logview/claude_test.go:119-174` | 0 | (none — `subtest_map: {}`) |
| `TestClaudeScriptHandlerByteHygiene` | `internal/logview::TestClaudeScriptHandlerByteHygiene` | `internal/logview/claude_test.go:286-304` | 0 | (none — `subtest_map: {}`) |
| `TestClaudeScriptHandlerLocalOnly` | `internal/logview::TestClaudeScriptHandlerLocalOnly` | `internal/logview/claude_test.go:215-226` | 0 | (none — `subtest_map: {}`) |
| `TestClaudeScriptHandlerValidation` | `internal/logview::TestClaudeScriptHandlerValidation` | `internal/logview/claude_test.go:175-214` | 0 | (none — `subtest_map: {}`) |
| `TestClaudeScriptPS1LegacyV1Upgrade` | `internal/logview::TestClaudeScriptPS1LegacyV1Upgrade` | `internal/logview/claude_script_test.go:216-265` | 0 | (none — `subtest_map: {}`) |
| `TestClaudeScriptPS1Lifecycle` | `internal/logview::TestClaudeScriptPS1Lifecycle` | `internal/logview/claude_script_test.go:126-188` | 0 | (none — `subtest_map: {}`) |
| `TestClaudeScriptPS1RestoreLeavesEditedValue` | `internal/logview::TestClaudeScriptPS1RestoreLeavesEditedValue` | `internal/logview/claude_script_test.go:189-215` | 0 | (none — `subtest_map: {}`) |
| `TestClaudeScriptSHLifecycle` | `internal/logview::TestClaudeScriptSHLifecycle` | `internal/logview/claude_script_test.go:266-376` | 0 | (none — `subtest_map: {}`) |
| `TestClaudeSetupPS1Markers` | `internal/logview::TestClaudeSetupPS1Markers` | `internal/logview/claude_test.go:21-72` | 0 | (none — `subtest_map: {}`) |
| `TestClaudeSetupSHMarkers` | `internal/logview::TestClaudeSetupSHMarkers` | `internal/logview/claude_test.go:73-118` | 0 | (none — `subtest_map: {}`) |
| `TestCodexScriptDuplicateKeyPS1` | `internal/logview::TestCodexScriptDuplicateKeyPS1` | `internal/logview/codex_script_test.go:418-446` | 0 | (none — `subtest_map: {}`) |
| `TestCodexScriptFreshMachinePS1` | `internal/logview::TestCodexScriptFreshMachinePS1` | `internal/logview/codex_script_test.go:447-507` | 0 | (none — `subtest_map: {}`) |
| `TestCodexScriptHandlerBake` | `internal/logview::TestCodexScriptHandlerBake` | `internal/logview/codex_test.go:194-252` | 0 | (none — `subtest_map: {}`) |
| `TestCodexScriptHandlerLocalOnly` | `internal/logview::TestCodexScriptHandlerLocalOnly` | `internal/logview/codex_test.go:308-322` | 0 | (none — `subtest_map: {}`) |
| `TestCodexScriptHandlerValidation` | `internal/logview::TestCodexScriptHandlerValidation` | `internal/logview/codex_test.go:253-307` | 0 | (none — `subtest_map: {}`) |
| `TestCodexScriptLeavesUserCatalogPS1` | `internal/logview::TestCodexScriptLeavesUserCatalogPS1` | `internal/logview/codex_script_test.go:283-336` | 0 | (none — `subtest_map: {}`) |
| `TestCodexScriptLegacyCatalogCleanupPS1` | `internal/logview::TestCodexScriptLegacyCatalogCleanupPS1` | `internal/logview/codex_script_test.go:337-417` | 0 | (none — `subtest_map: {}`) |
| `TestCodexScriptMenuBomAndCommentPS1` | `internal/logview::TestCodexScriptMenuBomAndCommentPS1` | `internal/logview/codex_script_test.go:508-576` | 2 | `TestCodexScriptMenuBomAndCommentPS1/double-quoted`<br>`TestCodexScriptMenuBomAndCommentPS1/single-quoted` |
| `TestCodexScriptNeverTouchesUserModelsPS1` | `internal/logview::TestCodexScriptNeverTouchesUserModelsPS1` | `internal/logview/codex_script_test.go:577-625` | 0 | (none — `subtest_map: {}`) |
| `TestCodexScriptWindowLifecyclePS1` | `internal/logview::TestCodexScriptWindowLifecyclePS1` | `internal/logview/codex_script_test.go:176-282` | 0 | (none — `subtest_map: {}`) |
| `TestCodexSetupPS1Markers` | `internal/logview::TestCodexSetupPS1Markers` | `internal/logview/codex_test.go:22-101` | 0 | (none — `subtest_map: {}`) |
| `TestCodexSetupSHMarkers` | `internal/logview::TestCodexSetupSHMarkers` | `internal/logview/codex_test.go:102-193` | 0 | (none — `subtest_map: {}`) |
| `TestCodexSetupWritesNoModelName` | `internal/logview::TestCodexSetupWritesNoModelName` | `internal/logview/codex_test.go:323-356` | 0 | (none — `subtest_map: {}`) |
| `TestGrokScriptCacheFriendlyMerge` | `internal/logview::TestGrokScriptCacheFriendlyMerge` | `internal/logview/grok_script_test.go:73-711` | 30 | `TestGrokScriptCacheFriendlyMerge/ps1`<br>`TestGrokScriptCacheFriendlyMerge/ps1/append-then-idempotent`<br>`TestGrokScriptCacheFriendlyMerge/ps1/baked-window-values`<br>`TestGrokScriptCacheFriendlyMerge/ps1/cache-off-keeps-commented-table`<br>`TestGrokScriptCacheFriendlyMerge/ps1/cache-off-keeps-sibling-keys`<br>`TestGrokScriptCacheFriendlyMerge/ps1/cache-off-leaves-user-value`<br>`TestGrokScriptCacheFriendlyMerge/ps1/cache-off-on-off-round-trip`<br>`TestGrokScriptCacheFriendlyMerge/ps1/cache-off-removes-table`<br>`TestGrokScriptCacheFriendlyMerge/ps1/cache-unspecified-leaves-table`<br>`TestGrokScriptCacheFriendlyMerge/ps1/conflict-inline-no-space`<br>`TestGrokScriptCacheFriendlyMerge/ps1/conflict-inline-pruning-in-compaction`<br>`TestGrokScriptCacheFriendlyMerge/ps1/conflict-quoted-pruning-in-compaction`<br>`TestGrokScriptCacheFriendlyMerge/ps1/conflict-top-level-dotted-key`<br>`TestGrokScriptCacheFriendlyMerge/ps1/conflict-top-level-quoted-inline`<br>`TestGrokScriptCacheFriendlyMerge/ps1/enumeration-failure-skips-model-windows`<br>`TestGrokScriptCacheFriendlyMerge/ps1/existing-spaced-header`<br>`TestGrokScriptCacheFriendlyMerge/ps1/fresh-install-addresses-only`<br>`TestGrokScriptCacheFriendlyMerge/ps1/insert-key-at-eof`<br>`TestGrokScriptCacheFriendlyMerge/ps1/insert-key-into-existing-table`<br>`TestGrokScriptCacheFriendlyMerge/ps1/models-multiline-content-not-rewritten`<br>`TestGrokScriptCacheFriendlyMerge/ps1/multiline-backup-value-not-restored`<br>`TestGrokScriptCacheFriendlyMerge/ps1/multiline-content-not-rewritten`<br>`TestGrokScriptCacheFriendlyMerge/ps1/option-off-leaves-table-alone`<br>`TestGrokScriptCacheFriendlyMerge/ps1/rewrite-existing-endpoints-and-features`<br>`TestGrokScriptCacheFriendlyMerge/ps1/rewrite-existing-retained`<br>`TestGrokScriptCacheFriendlyMerge/ps1/rewrite-quoted-retained`<br>`TestGrokScriptCacheFriendlyMerge/ps1/sibling-dotted-key-still-appends`<br>`TestGrokScriptCacheFriendlyMerge/ps1/v1-migration-cleanup`<br>`TestGrokScriptCacheFriendlyMerge/ps1/v1-migration-rerun-keeps-user-content`<br>`TestGrokScriptCacheFriendlyMerge/sh` |
| `TestGrokScriptSHXaiApiKeyLifecycle` | `internal/logview::TestGrokScriptSHXaiApiKeyLifecycle` | `internal/logview/grok_script_test.go:712-891` | 0 | (none — `subtest_map: {}`) |
| `TestLogViewerSetupClientSwitch` | `internal/logview::TestLogViewerSetupClientSwitch` | `internal/logview/claude_test.go:227-285` | 0 | (none — `subtest_map: {}`) |
| `TestLogViewerSharedWindowRow` | `internal/logview::TestLogViewerSharedWindowRow` | `internal/logview/codex_test.go:357-387` | 0 | (none — `subtest_map: {}`) |

Notes for `l_scripts`:
- `l_scripts` owns the **6 script GET endpoint IDs**: `endpoint::GET /__claudesetup.ps1`, `endpoint::GET /__claudesetup.sh`, `endpoint::GET /__codexsetup.ps1`, `endpoint::GET /__codexsetup.sh`, `endpoint::GET /__groksetup.ps1`, `endpoint::GET /__groksetup.sh`. Write real HTTP handler tests (via `call_handle` / `call_local` / `router_call` hitting the exact `endpoint::` method+path from the manifest ID) asserting 200, `Content-Type: text/plain; charset=utf-8`, `Cache-Control: no-store`, local-only 403, baked anchors, CRLF/BOM hygiene. Each `endpoint::*` manifest entry has `go_subtests` absent/empty -> `subtest_map: {}`, `status: "verified"`, `rust_tests` listing your real test(s).
- `l_scripts` owns `TestLogViewerSetupClientSwitch` and `TestLogViewerSharedWindowRow` (page HTML markers for setup UI): assert against `p429_logview::LOG_VIEWER_HTML` (`strings.Contains` equivalents on all listed `want` strings and `banned` absent strings, plus `genClaudeCmds();` count >= 4 and ordering `setupClient < setupCtx < setupCompact < setupBox/codexBox` with no `</div>` between `setupClient` and `setupCompact` — read exact Go bodies at `claude_test.go:227-285` and `codex_test.go:357-387`).
- `TestCodexSetupWritesNoModelName` (`codex_test.go:323-356`) checks `CODEX_SETUP_PS1` and `CODEX_SETUP_SH` contents (`$script:KeepOut.Add("model_context_window = $($script:CtxWindow)")`, `KR_OUT[$n]="model_context_window = $CTX_WINDOW"`, no `preferred_auth_method`, `__keep__`, `严禁把模型名字显式写到编程工具的配置里` present in both, no `model_catalog_json = `, `web_search = "live"`, `supports_standalone_web_search = true`). All of these are already in the embedded `assets/scripts/codex-setup.ps1`/`.sh` templates (`support_smoke` `assert_pure_ascii` and bake tests pass).
- `TestGrokScriptCacheFriendlyMerge` baseline `go_subtests` (30 entries, sorted in manifest): listed in full above. Note `TestGrokScriptHandler...` tests for Grok are in `l_page_grok_doc`, NOT `l_scripts` — `l_scripts` only has `TestGrokScriptCacheFriendlyMerge`, `TestGrokScriptSHXaiApiKeyLifecycle`, `TestCodexSetup*`/`TestCodexScript*` and `TestClaude*Script*` + `TestClaudeSetup*Markers` listed above. Do not map IDs outside `ownership.json` for `logview_l_scripts.json`.

### 2. `l_api_lang` (43 assigned IDs: 27 `go_test` + 16 `endpoint`)

- Fragment: `tools/coverage/maps/logview_l_api_lang.json` (registered in `ownership.json` under `logview_l_api_lang.json`)
- Rust test target: `crates/logview/tests/l_api_lang.rs` (run: `cargo test -p p429-logview --locked --offline --test l_api_lang`)
- Source Go files: `internal/logview/api_test.go`, `internal/logview/lang_test.go`, `internal/logview/preview_test.go`
- Counts: `27` `go_test` IDs + `16` `endpoint` IDs = **43 assigned IDs**; `test_count=27`, `subtest_count=0` (sum of `go_subtests` in `logview_groups.json`).
- All `assigned_ids` in `ownership.json` order (43):
  ```text
  endpoint::GET /__config
  endpoint::GET /__flight
  endpoint::GET /__flightreq
  endpoint::GET /__lineage
  endpoint::GET /__logs
  endpoint::GET /__logs/data
  endpoint::GET /__recentflights
  endpoint::GET /__uilang
  endpoint::POST /__clearlogs
  endpoint::POST /__config
  endpoint::POST /__finishedcap
  endpoint::POST /__hijackdismiss
  endpoint::POST /__lazyapply
  endpoint::POST /__reload
  endpoint::POST /__resetstats
  endpoint::POST /__uilang
  internal/logview::TestHijackDismissHandlerRefusesWithoutRisk
  internal/logview::TestLazyApplyPreviewHandler
  internal/logview::TestLineageHandlerSumsWholeSeries
  internal/logview::TestLogDataClassifierSplit
  internal/logview::TestLogDataConfigError
  internal/logview::TestLogDataFlightCacheAgeFreeze
  internal/logview::TestLogDataFlightCacheAgeLineageParent
  internal/logview::TestLogDataFlightTokens
  internal/logview::TestLogDataFlightTotal
  internal/logview::TestLogDataHeat
  internal/logview::TestLogViewerHandlerZHDocBody
  internal/logview::TestLogViewerHeatmap
  internal/logview::TestLogViewerInflightCardMerged
  internal/logview::TestLogViewerInputCardUncached
  internal/logview::TestLogViewerTreeExpandsFirstLevel
  internal/logview::TestLogViewerTreeFallsBackToOnscreen
  internal/logview::TestLogViewerUpstreamByteCards
  internal/logview::TestLogViewerVersionBadge
  internal/logview::TestRecentFlightsCompactionFields
  internal/logview::TestRecentFlightsNoStopField
  internal/logview::TestRecentFlightsTokensField
  internal/logview::TestRenderLogViewerEN
  internal/logview::TestRenderLogViewerENJSQuoteSafety
  internal/logview::TestRenderLogViewerENJSSyntax
  internal/logview::TestRenderLogViewerENNoChinese
  internal/logview::TestStreamLineageCacheFields
  internal/logview::TestUILangHandlerWritesProgramSettings
  ```
- Per-Go-test mapping (`logview_groups.json` `go_tests`): exact `go_subtests` array for each `go_test` ID must appear as keys of `subtest_map` when `status` is `"verified"` (and run all table rows/subtests Go executes, including ones manifest omitted such as `/sh/...` under `TestGrokScriptCacheFriendlyMerge` — see notes below).

| Go test (`go_test`) | Manifest ID | Go file:lines | `go_subtests` count | `go_subtests` keys |
|---|---|---|---:|---|
| `TestHijackDismissHandlerRefusesWithoutRisk` | `internal/logview::TestHijackDismissHandlerRefusesWithoutRisk` | `internal/logview/api_test.go:658-675` | 0 | (none — `subtest_map: {}`) |
| `TestLazyApplyPreviewHandler` | `internal/logview::TestLazyApplyPreviewHandler` | `internal/logview/preview_test.go:14-61` | 0 | (none — `subtest_map: {}`) |
| `TestLineageHandlerSumsWholeSeries` | `internal/logview::TestLineageHandlerSumsWholeSeries` | `internal/logview/api_test.go:486-585` | 0 | (none — `subtest_map: {}`) |
| `TestLogDataClassifierSplit` | `internal/logview::TestLogDataClassifierSplit` | `internal/logview/api_test.go:50-84` | 0 | (none — `subtest_map: {}`) |
| `TestLogDataConfigError` | `internal/logview::TestLogDataConfigError` | `internal/logview/api_test.go:586-657` | 0 | (none — `subtest_map: {}`) |
| `TestLogDataFlightCacheAgeFreeze` | `internal/logview::TestLogDataFlightCacheAgeFreeze` | `internal/logview/api_test.go:283-355` | 0 | (none — `subtest_map: {}`) |
| `TestLogDataFlightCacheAgeLineageParent` | `internal/logview::TestLogDataFlightCacheAgeLineageParent` | `internal/logview/api_test.go:356-409` | 0 | (none — `subtest_map: {}`) |
| `TestLogDataFlightTokens` | `internal/logview::TestLogDataFlightTokens` | `internal/logview/api_test.go:196-238` | 0 | (none — `subtest_map: {}`) |
| `TestLogDataFlightTotal` | `internal/logview::TestLogDataFlightTotal` | `internal/logview/api_test.go:239-282` | 0 | (none — `subtest_map: {}`) |
| `TestLogDataHeat` | `internal/logview::TestLogDataHeat` | `internal/logview/api_test.go:18-49` | 0 | (none — `subtest_map: {}`) |
| `TestLogViewerHandlerZHDocBody` | `internal/logview::TestLogViewerHandlerZHDocBody` | `internal/logview/lang_test.go:272-291` | 0 | (none — `subtest_map: {}`) |
| `TestLogViewerHeatmap` | `internal/logview::TestLogViewerHeatmap` | `internal/logview/lang_test.go:366-409` | 0 | (none — `subtest_map: {}`) |
| `TestLogViewerInflightCardMerged` | `internal/logview::TestLogViewerInflightCardMerged` | `internal/logview/lang_test.go:329-344` | 0 | (none — `subtest_map: {}`) |
| `TestLogViewerInputCardUncached` | `internal/logview::TestLogViewerInputCardUncached` | `internal/logview/lang_test.go:345-365` | 0 | (none — `subtest_map: {}`) |
| `TestLogViewerTreeExpandsFirstLevel` | `internal/logview::TestLogViewerTreeExpandsFirstLevel` | `internal/logview/lang_test.go:302-310` | 0 | (none — `subtest_map: {}`) |
| `TestLogViewerTreeFallsBackToOnscreen` | `internal/logview::TestLogViewerTreeFallsBackToOnscreen` | `internal/logview/lang_test.go:292-301` | 0 | (none — `subtest_map: {}`) |
| `TestLogViewerUpstreamByteCards` | `internal/logview::TestLogViewerUpstreamByteCards` | `internal/logview/lang_test.go:311-328` | 0 | (none — `subtest_map: {}`) |
| `TestLogViewerVersionBadge` | `internal/logview::TestLogViewerVersionBadge` | `internal/logview/lang_test.go:182-209` | 0 | (none — `subtest_map: {}`) |
| `TestRecentFlightsCompactionFields` | `internal/logview::TestRecentFlightsCompactionFields` | `internal/logview/api_test.go:112-154` | 0 | (none — `subtest_map: {}`) |
| `TestRecentFlightsNoStopField` | `internal/logview::TestRecentFlightsNoStopField` | `internal/logview/api_test.go:85-111` | 0 | (none — `subtest_map: {}`) |
| `TestRecentFlightsTokensField` | `internal/logview::TestRecentFlightsTokensField` | `internal/logview/api_test.go:155-195` | 0 | (none — `subtest_map: {}`) |
| `TestRenderLogViewerEN` | `internal/logview::TestRenderLogViewerEN` | `internal/logview/lang_test.go:78-124` | 0 | (none — `subtest_map: {}`) |
| `TestRenderLogViewerENJSQuoteSafety` | `internal/logview::TestRenderLogViewerENJSQuoteSafety` | `internal/logview/lang_test.go:125-160` | 0 | (none — `subtest_map: {}`) |
| `TestRenderLogViewerENJSSyntax` | `internal/logview::TestRenderLogViewerENJSSyntax` | `internal/logview/lang_test.go:161-181` | 0 | (none — `subtest_map: {}`) |
| `TestRenderLogViewerENNoChinese` | `internal/logview::TestRenderLogViewerENNoChinese` | `internal/logview/lang_test.go:210-271` | 0 | (none — `subtest_map: {}`) |
| `TestStreamLineageCacheFields` | `internal/logview::TestStreamLineageCacheFields` | `internal/logview/api_test.go:410-485` | 0 | (none — `subtest_map: {}`) |
| `TestUILangHandlerWritesProgramSettings` | `internal/logview::TestUILangHandlerWritesProgramSettings` | `internal/logview/lang_test.go:20-77` | 0 | (none — `subtest_map: {}`) |

Notes for `l_api_lang`:
- `l_api_lang` owns these 16 `endpoint` IDs: 8 GET (`/__config`, `/__flight`, `/__flightreq`, `/__lineage`, `/__logs`, `/__logs/data`, `/__recentflights`, `/__uilang`) + 8 POST (`/__clearlogs`, `/__config`, `/__finishedcap`, `/__hijackdismiss`, `/__lazyapply`, `/__reload`, `/__resetstats`, `/__uilang`). For `endpoint::GET /__logs`, test `GET /__logs` returns 200 HTML `text/html; charset=utf-8` with `__DOC_BODY__`/`__VERSION__` substituted; for `endpoint::POST /__config`, test valid save + reload + validation rejection + local-only; for `endpoint::POST /__hijackdismiss`, test 409 without risk and 200 with armed risk via `support::arm_proxy_hijack_risk`.
- `l_api_lang` also owns the `api_test.go` handler tests, `lang_test.go` page/lang tests, and `preview_test.go` `TestLazyApplyPreviewHandler`. Use `support` helpers (`new_rig`, `call_local`, `call_json`, `doc_sections`, `script_ranges`, `strip_en_page_exemptions`, `js_extract`, `js_extract_aware`, `assert_no_han_in_en` — note `assert_no_han_in_en` in `support_smoke.rs` is private to `support_smoke`, use `support::strip_en_page_exemptions(&en)` then `.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))`).
- For `TestUILangHandlerWritesProgramSettings` (`lang_test.go:20-77`), remember `l_api_lang` calls `handle_ui_lang` which logs via `state.recorder.log_line` (only touches rig's in-memory `logs` ring and stderr — `log_file` is `None` in a fresh `RecorderState` unless set).
- `api_test.go` fixtures creating `recorder.Flight` with no `Start` set (Go zero `time.Time`): pass `std::time::UNIX_EPOCH` as `start` to `Flight::new(id, UNIX_EPOCH)` (see §10 note — `Flight::default()` uses `SystemTime::now()`). Read `crates/recorder/src/flight.rs` `Flight::set_*` methods in §10 for setting fields (`f.with_inner(|i| { i.count_tokens = true; ... })` for fields without dedicated setters — check `FlightInner` field names via `f.snapshot()` or `crates/recorder/src/flight.rs`).

### 3. `l_page_grok_doc` (30 assigned IDs: 25 `go_test` + 5 `endpoint`)

- Fragment: `tools/coverage/maps/logview_l_page_grok_doc.json` (registered in `ownership.json` under `logview_l_page_grok_doc.json`)
- Rust test target: `crates/logview/tests/l_page_grok_doc.rs` (run: `cargo test -p p429-logview --locked --offline --test l_page_grok_doc`)
- Source Go files: `internal/logview/doc_test.go`, `internal/logview/grok_test.go`, `internal/logview/page_test.go`, `internal/logview/parse_test.go`
- Counts: `25` `go_test` IDs + `5` `endpoint` IDs = **30 assigned IDs**; `test_count=25`, `subtest_count=0` (sum of `go_subtests` in `logview_groups.json`).
- All `assigned_ids` in `ownership.json` order (30):
  ```text
  endpoint::GET /__configs
  endpoint::POST /__delconfig
  endpoint::POST /__newconfig
  endpoint::POST /__renameconfig
  endpoint::POST /__switch
  internal/logview::TestCompactionConsoleBadge
  internal/logview::TestConfigErrorBanner
  internal/logview::TestDocBrowserChrome
  internal/logview::TestDocCoversConfigExampleKeys
  internal/logview::TestDocEnglishHasNoHan
  internal/logview::TestDocSectionParity
  internal/logview::TestFlightInfoCompactionJSON
  internal/logview::TestFlightInfoLastJSON
  internal/logview::TestFlightInfoTitleRefreshJSON
  internal/logview::TestGrokScriptHandlerBake
  internal/logview::TestGrokScriptHandlerIgnoresOldParams
  internal/logview::TestGrokScriptHandlerLocalOnly
  internal/logview::TestGrokScriptHandlerValidation
  internal/logview::TestGrokSetupPS1Markers
  internal/logview::TestGrokSetupSHMarkers
  internal/logview::TestLogViewerGrokCacheToggle
  internal/logview::TestLogViewerLineageLastTag
  internal/logview::TestLogViewerParserCoversSearchBlocks
  internal/logview::TestMergedStreamTable
  internal/logview::TestParseSSEHTMLRendersSearchBlocks
  internal/logview::TestSearchGuardConsoleBadge
  internal/logview::TestSingleScrollRegion
  internal/logview::TestStatusLampFixedSlot
  internal/logview::TestTitleRefreshConsoleBadge
  internal/logview::TestTokensColumn
  ```
- Per-Go-test mapping (`logview_groups.json` `go_tests`): exact `go_subtests` array for each `go_test` ID must appear as keys of `subtest_map` when `status` is `"verified"` (and run all table rows/subtests Go executes, including ones manifest omitted such as `/sh/...` under `TestGrokScriptCacheFriendlyMerge` — see notes below).

| Go test (`go_test`) | Manifest ID | Go file:lines | `go_subtests` count | `go_subtests` keys |
|---|---|---|---:|---|
| `TestCompactionConsoleBadge` | `internal/logview::TestCompactionConsoleBadge` | `internal/logview/page_test.go:226-258` | 0 | (none — `subtest_map: {}`) |
| `TestConfigErrorBanner` | `internal/logview::TestConfigErrorBanner` | `internal/logview/page_test.go:259-277` | 0 | (none — `subtest_map: {}`) |
| `TestDocBrowserChrome` | `internal/logview::TestDocBrowserChrome` | `internal/logview/doc_test.go:81-97` | 0 | (none — `subtest_map: {}`) |
| `TestDocCoversConfigExampleKeys` | `internal/logview::TestDocCoversConfigExampleKeys` | `internal/logview/doc_test.go:128-162` | 0 | (none — `subtest_map: {}`) |
| `TestDocEnglishHasNoHan` | `internal/logview::TestDocEnglishHasNoHan` | `internal/logview/doc_test.go:98-127` | 0 | (none — `subtest_map: {}`) |
| `TestDocSectionParity` | `internal/logview::TestDocSectionParity` | `internal/logview/doc_test.go:39-80` | 0 | (none — `subtest_map: {}`) |
| `TestFlightInfoCompactionJSON` | `internal/logview::TestFlightInfoCompactionJSON` | `internal/logview/page_test.go:20-30` | 0 | (none — `subtest_map: {}`) |
| `TestFlightInfoLastJSON` | `internal/logview::TestFlightInfoLastJSON` | `internal/logview/page_test.go:9-19` | 0 | (none — `subtest_map: {}`) |
| `TestFlightInfoTitleRefreshJSON` | `internal/logview::TestFlightInfoTitleRefreshJSON` | `internal/logview/page_test.go:31-43` | 0 | (none — `subtest_map: {}`) |
| `TestGrokScriptHandlerBake` | `internal/logview::TestGrokScriptHandlerBake` | `internal/logview/grok_test.go:164-249` | 0 | (none — `subtest_map: {}`) |
| `TestGrokScriptHandlerIgnoresOldParams` | `internal/logview::TestGrokScriptHandlerIgnoresOldParams` | `internal/logview/grok_test.go:296-321` | 0 | (none — `subtest_map: {}`) |
| `TestGrokScriptHandlerLocalOnly` | `internal/logview::TestGrokScriptHandlerLocalOnly` | `internal/logview/grok_test.go:322-335` | 0 | (none — `subtest_map: {}`) |
| `TestGrokScriptHandlerValidation` | `internal/logview::TestGrokScriptHandlerValidation` | `internal/logview/grok_test.go:250-295` | 0 | (none — `subtest_map: {}`) |
| `TestGrokSetupPS1Markers` | `internal/logview::TestGrokSetupPS1Markers` | `internal/logview/grok_test.go:21-96` | 0 | (none — `subtest_map: {}`) |
| `TestGrokSetupSHMarkers` | `internal/logview::TestGrokSetupSHMarkers` | `internal/logview/grok_test.go:97-163` | 0 | (none — `subtest_map: {}`) |
| `TestLogViewerGrokCacheToggle` | `internal/logview::TestLogViewerGrokCacheToggle` | `internal/logview/grok_test.go:336-346` | 0 | (none — `subtest_map: {}`) |
| `TestLogViewerLineageLastTag` | `internal/logview::TestLogViewerLineageLastTag` | `internal/logview/page_test.go:78-90` | 0 | (none — `subtest_map: {}`) |
| `TestLogViewerParserCoversSearchBlocks` | `internal/logview::TestLogViewerParserCoversSearchBlocks` | `internal/logview/parse_test.go:149-161` | 0 | (none — `subtest_map: {}`) |
| `TestMergedStreamTable` | `internal/logview::TestMergedStreamTable` | `internal/logview/page_test.go:129-189` | 0 | (none — `subtest_map: {}`) |
| `TestParseSSEHTMLRendersSearchBlocks` | `internal/logview::TestParseSSEHTMLRendersSearchBlocks` | `internal/logview/parse_test.go:49-148` | 0 | (none — `subtest_map: {}`) |
| `TestSearchGuardConsoleBadge` | `internal/logview::TestSearchGuardConsoleBadge` | `internal/logview/page_test.go:278-289` | 0 | (none — `subtest_map: {}`) |
| `TestSingleScrollRegion` | `internal/logview::TestSingleScrollRegion` | `internal/logview/page_test.go:190-225` | 0 | (none — `subtest_map: {}`) |
| `TestStatusLampFixedSlot` | `internal/logview::TestStatusLampFixedSlot` | `internal/logview/page_test.go:58-77` | 0 | (none — `subtest_map: {}`) |
| `TestTitleRefreshConsoleBadge` | `internal/logview::TestTitleRefreshConsoleBadge` | `internal/logview/page_test.go:44-57` | 0 | (none — `subtest_map: {}`) |
| `TestTokensColumn` | `internal/logview::TestTokensColumn` | `internal/logview/page_test.go:91-128` | 0 | (none — `subtest_map: {}`) |

Notes for `l_page_grok_doc`:
- `l_page_grok_doc` owns the remaining 5 `endpoint` IDs: `endpoint::GET /__configs`, `endpoint::POST /__delconfig`, `endpoint::POST /__newconfig`, `endpoint::POST /__renameconfig`, `endpoint::POST /__switch`. Write real HTTP handler tests via `call_handle`/`call_json`/`router_call` exercising these exact method+path pairs.
- `l_page_grok_doc` owns `grok_test.go` script handler/marker/cache-toggle tests (the 6 `grok_test.go` entries above), `doc_test.go` doc tests, `page_test.go` badge/column/JSON tests, and `parse_test.go` JS parser tests.
- `TestFlightInfoCompactionJSON` / `TestFlightInfoLastJSON` / `TestFlightInfoTitleRefreshJSON` (`page_test.go:9-43`): port using `p429_logview::FlightInfo` (`lv::FlightInfo { id: 80, compaction: true, ..Default::default() }` etc.) serialized with `p429_logview::go_json_marshal` (`json.Marshal` equivalent — no trailing `\n`) and assert exact substrings `"compaction":true`, `"last":73`, `"titleRefresh":true` and their absence on default fields.
- `TestDocCoversConfigExampleKeys` (`doc_test.go:128-162`): parse `p429_config::config_example_bytes()` (or `p429_config::CONFIG_EXAMPLE_BYTES`) as `serde_json::Value`, recursively walk all keys of objects (including array element objects) adding every key to a `HashSet<String>` except NOT recursing into values of `"vars"` (`"vars"` itself IS added as a key), assert `keys.len() >= 30`, and for both `LOG_VIEWER_DOC_ZH` and `LOG_VIEWER_DOC_EN` assert `doc.contains(&format!("<tr><td><code>{k}</code></td>"))`.
- `TestDocEnglishHasNoHan` (`doc_test.go:98-127`): if you format context on failure, slice BYTES safely: `let b = LOG_VIEWER_DOC_EN.as_bytes(); let lo = idx.saturating_sub(40); let hi = (end + 40).min(b.len()); String::from_utf8_lossy(&b[lo..hi])` — NEVER `&s[lo..hi]` on `&str` (panics on non-char boundary).
- `TestDocSectionParity` / `TestDocBrowserChrome` (`doc_test.go:15-97`): `support::doc_sections` parses `<section class="docSec" id="..." data-group="...">` into `(id, group)` pairs; `support::group_shape` returns consecutive run lengths of `data-group`; read `doc_test.go:39-97` for exact chrome strings.
- `TestParseSSEHTMLRendersSearchBlocks` / `TestLogViewerParserCoversSearchBlocks` (`parse_test.go:49-161`): use `support::js_extract(&p429_logview::LOG_VIEWER_HTML, "parseSSEHTML")` (exact Go `extractJSFunc`) to extract `parseSSEHTML` (and any helper JS functions Go extracts — read `parse_test.go:49-148` for the exact extraction list and harness template), write harness `.js` into `tempfile::tempdir()`, run with `p429_testkit::node_exe()` via `p429_testkit::run_command_timeout(node.as_os_str(), &args, &p429_testkit::child_env_base(&[]), None, &[], Duration::from_secs(60)).await`. Read exact expected strings in `parse_test.go` and never weaken them.

### 4. All 27 `/__*` `endpoint::*` manifest IDs and fragment ownership

`manifest.json` has **27** `kind: "endpoint"` entries whose path starts with `/__` (and zero others starting with `/__`). Go `logview.go:94-124` calls `http.HandleFunc` **25** times (25 distinct path strings). Why 27 vs 25: **`/__config` and `/__uilang` each appear TWICE in `manifest.json` — once as `GET` and once as `POST`** (`endpoint::GET /__config` + `endpoint::POST /__config`, `endpoint::GET /__uilang` + `endpoint::POST /__uilang`). All 27 entries have shape `{"id": "endpoint::<METHOD> <path>", "kind": "endpoint", "method": "<METHOD>", "path": "<path>", "rust_tests": [], "status": "pending", "notes": ""}` (no `go_subtests` field or empty; use `subtest_map: {}` and `notes: ""` for verified entries).

| # | Manifest ID | Method | Path | Assigned fragment | Canonical Rust handler (and exact Go method rule) |
|---:|---|---|---|---|---|
| 1 | `endpoint::GET /__claudesetup.ps1` | GET | `/__claudesetup.ps1` | `logview_l_scripts` | `handle_claude_setup_ps1` (no method check) |
| 2 | `endpoint::GET /__claudesetup.sh` | GET | `/__claudesetup.sh` | `logview_l_scripts` | `handle_claude_setup_sh` (no method check) |
| 3 | `endpoint::POST /__clearlogs` | POST | `/__clearlogs` | `logview_l_api_lang` | `handle_clear_logs` (405 non-POST) |
| 4 | `endpoint::GET /__codexsetup.ps1` | GET | `/__codexsetup.ps1` | `logview_l_scripts` | `handle_codex_setup_ps1` (no method check in Go) |
| 5 | `endpoint::GET /__codexsetup.sh` | GET | `/__codexsetup.sh` | `logview_l_scripts` | `handle_codex_setup_sh` (no method check) |
| 6 | `endpoint::GET /__config` | GET | `/__config` | `logview_l_api_lang` | `handle_config` (`POST` -> post, ANY other method -> get) |
| 7 | `endpoint::POST /__config` | POST | `/__config` | `logview_l_api_lang` | `handle_config` -> `handle_config_post` |
| 8 | `endpoint::GET /__configs` | GET | `/__configs` | `logview_l_page_grok_doc` | `handle_configs` (any HTTP method in Go) |
| 9 | `endpoint::POST /__delconfig` | POST | `/__delconfig` | `logview_l_page_grok_doc` | `handle_del_config` / `del_config_handler` (405 non-POST) |
| 10 | `endpoint::POST /__finishedcap` | POST | `/__finishedcap` | `logview_l_api_lang` | `handle_finished_cap` (405 non-POST) |
| 11 | `endpoint::GET /__flight` | GET | `/__flight` | `logview_l_api_lang` | `handle_flight` (no method check in Go) |
| 12 | `endpoint::GET /__flightreq` | GET | `/__flightreq` | `logview_l_api_lang` | `handle_flight_req` (no method check in Go) |
| 13 | `endpoint::GET /__groksetup.ps1` | GET | `/__groksetup.ps1` | `logview_l_scripts` | `handle_grok_setup_ps1` (no method check) |
| 14 | `endpoint::GET /__groksetup.sh` | GET | `/__groksetup.sh` | `logview_l_scripts` | `handle_grok_setup_sh` (no method check) |
| 15 | `endpoint::POST /__hijackdismiss` | POST | `/__hijackdismiss` | `logview_l_api_lang` | `handle_hijack_dismiss` (405 non-POST; 409 `"no system-proxy note to dismiss\n"` when `proxy_hijack_risk()` false) |
| 16 | `endpoint::POST /__lazyapply` | POST | `/__lazyapply` | `logview_l_api_lang` | `handle_lazy_apply_preview` (non-POST -> 405 `Allow: POST` `"POST only\n"`) |
| 17 | `endpoint::GET /__lineage` | GET | `/__lineage` | `logview_l_api_lang` | `handle_lineage` (no method check in Go) |
| 18 | `endpoint::GET /__logs` | GET | `/__logs` | `logview_l_api_lang` | `handle_log_viewer` (any HTTP method in Go) |
| 19 | `endpoint::GET /__logs/data` | GET | `/__logs/data` | `logview_l_api_lang` | `handle_log_data` (any HTTP method in Go) |
| 20 | `endpoint::POST /__newconfig` | POST | `/__newconfig` | `logview_l_page_grok_doc` | `handle_new_config` (non-POST -> 405) |
| 21 | `endpoint::GET /__recentflights` | GET | `/__recentflights` | `logview_l_api_lang` | `handle_recent_flights` (no method check in Go) |
| 22 | `endpoint::POST /__reload` | POST | `/__reload` | `logview_l_api_lang` | `handle_reload` (Go `config.go:83` has NO method check — accepts any method) |
| 23 | `endpoint::POST /__renameconfig` | POST | `/__renameconfig` | `logview_l_page_grok_doc` | `handle_rename_config` / `rename_config_handler` (405 non-POST) |
| 24 | `endpoint::POST /__resetstats` | POST | `/__resetstats` | `logview_l_api_lang` | `handle_reset_stats` (405 non-POST) |
| 25 | `endpoint::POST /__switch` | POST | `/__switch` | `logview_l_page_grok_doc` | `handle_switch` (non-POST -> 405 `"method not allowed\n"`) |
| 26 | `endpoint::GET /__uilang` | GET | `/__uilang` | `logview_l_api_lang` | `handle_ui_lang` (`GET` -> get) |
| 27 | `endpoint::POST /__uilang` | POST | `/__uilang` | `logview_l_api_lang` | `handle_ui_lang` (other non-GET non-POST -> 405 `"method not allowed\n"`) |

Summary by fragment:
- `l_scripts` (6 endpoint IDs): all 6 `/__*setup.ps1` and `/__*setup.sh` `GET` entries.
- `l_api_lang` (16 endpoint IDs): `GET /__config`, `POST /__config`, `GET /__uilang`, `POST /__uilang`, `GET /__logs`, `GET /__logs/data`, `GET /__flight`, `GET /__flightreq`, `GET /__lineage`, `GET /__recentflights`, `POST /__clearlogs`, `POST /__finishedcap`, `POST /__hijackdismiss`, `POST /__lazyapply`, `POST /__reload`, `POST /__resetstats`.
- `l_page_grok_doc` (5 endpoint IDs): `GET /__configs`, `POST /__delconfig`, `POST /__newconfig`, `POST /__renameconfig`, `POST /__switch`.

Every endpoint handler also enforces local-only (403 on non-local or empty `remote_addr`). Include local-only / non-local 403 assertions and method-check assertions in your endpoint tests where appropriate (Go's own handler contract).

Cross-package Go coverage evidence for `/__*` endpoints (useful reference for what behavior Go tests outside `internal/logview` lock down — port the observable HTTP behaviors into your assigned `endpoint::*` tests):
`lv_refs_in_proxy` (Go `logview.<Sym>` references in `.baseline/go-src/internal/proxy/*_test.go`):
- `logview.RecentFlightsHandler`: 20 refs — e.g. `cache_ttl_test.go:133`, `cache_ttl_test.go:198`, `cache_ttl_test.go:258`, `cache_ttl_test.go:312`, `cache_ttl_test.go:363`, `compaction_test.go:206`, `compaction_test.go:263`, `compaction_test.go:344`
- `logview.RegisterHandlers`: 1 refs — e.g. `compaction_test.go:99`
- `logview.RecentFlightsPath`: 15 refs — e.g. `compaction_test.go:204`, `compaction_test.go:261`, `compaction_test.go:342`, `compaction_test.go:395`, `compaction_test.go:446`, `retry_status_test.go:255`, `route_effort_test.go:238`, `route_effort_test.go:400`
- `logview.FlightHandler`: 2 refs — e.g. `dualside_test.go:41`, `flight_content_test.go:127`
- `logview.FlightReqHandler`: 2 refs — e.g. `dualside_test.go:61`, `flight_content_test.go:55`
- `logview.DelConfigHandler`: 1 refs — e.g. `tray_test.go:196`
- `logview.RenameConfigHandler`: 1 refs — e.g. `tray_test.go:244`
- `logview.ConfigPostHandler`: 2 refs — e.g. `tray_test.go:279`, `tray_test.go:321`

Plus direct path string literals in `internal/proxy` tests:
| Endpoint ID | Direct path-string occurrences in `.baseline/go-src/internal/proxy/*_test.go` |
|---|---|
| `endpoint::GET /__claudesetup.ps1` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::GET /__claudesetup.sh` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::POST /__clearlogs` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::GET /__codexsetup.ps1` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::GET /__codexsetup.sh` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::GET /__config` | 2 line refs — `tray_test.go` |
| `endpoint::POST /__config` | 2 line refs — `tray_test.go` |
| `endpoint::GET /__configs` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::POST /__delconfig` | 1 line refs — `tray_test.go` |
| `endpoint::POST /__finishedcap` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::GET /__flight` | 9 line refs — `dualside_test.go`, `flight_content_test.go` |
| `endpoint::GET /__flightreq` | 3 line refs — `dualside_test.go`, `flight_content_test.go` |
| `endpoint::GET /__groksetup.ps1` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::GET /__groksetup.sh` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::POST /__hijackdismiss` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::POST /__lazyapply` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::GET /__lineage` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::GET /__logs` | 6 line refs — `compaction_test.go`, `title_refresh_test.go` |
| `endpoint::GET /__logs/data` | 6 line refs — `compaction_test.go`, `title_refresh_test.go` |
| `endpoint::POST /__newconfig` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::GET /__recentflights` | 11 line refs — `cache_ttl_test.go`, `compaction_test.go`, `lineage_test.go`, `retry_status_test.go`, `title_refresh_test.go` |
| `endpoint::POST /__reload` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::POST /__renameconfig` | 1 line refs — `tray_test.go` |
| `endpoint::POST /__resetstats` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::POST /__switch` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::GET /__uilang` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |
| `endpoint::POST /__uilang` | 0 line refs — no direct string literal in `internal/proxy` tests (test via HTTP handler directly) |

Go exported path/handler symbols referenced cross-package (resolve via `p429_logview::<RUST_CONST>`): `ViewerPath` -> `VIEWER_PATH`, `RecentFlightsPath` -> `RECENT_FLIGHTS_PATH`; all other 23 path consts are `p429_logview::*_PATH` (see table above). Cross-package handler calls in `internal/proxy` tests (`FlightHandler`, `FlightReqHandler`, `ConfigPostHandler`, `RenameConfigHandler`, `DelConfigHandler`) map to `handle_flight`/`flight_handler`, `handle_flight_req`/`flight_req_handler`, `config_post`/`handle_config_post`/`config_post_handler`, `handle_rename_config`/`rename_config_handler`, `handle_del_config`/`del_config_handler` — plus `proxy` tests call many endpoints over `httptest`/TCP via path strings listed above. Also check `grep -rn 'logview\.' .baseline/go-src/internal/proxy/` for any `proxy` test call and port the observable HTTP behavior in your assigned endpoint test.

(Examples from reading those files: `dualside_test.go` `TestFlightSideEndpoints` and `TestFlightSideFullDownload` call `FlightHandler`/`FlightReqHandler` with `?id=N&side=down` and assert `X-Proxy429-Side` header and body fallback; `flight_content_test.go` tests `FlightReqHandler` and `full=1` `fullStore` guard; `tray_test.go` tests `DelConfigHandler`, `RenameConfigHandler`, `ConfigPostHandler` tray callback rules and removed-key rejection. Many of these behaviors are also already exercised in `support_smoke.rs`.)

### 5. Fragment JSON format and local verification (for each Stage B worker)

Write ONLY `tools/coverage/maps/<your_fragment>.json` where `<your_fragment>` is exactly one of the 3 filenames in `ownership.json` (`logview_l_scripts.json`, `logview_l_api_lang.json`, `logview_l_page_grok_doc.json`). Never write `maps/logview.json` and never run `merge_maps.py`, `check_wave.py`, or full `verify_completeness.py` (parent owns those).

JSON format (UTF-8, NO BOM — write via `Write` tool or Python `Path.write_text(..., encoding="utf-8")`):
```json
{
  "<manifest_id_from_your_ownership_list>": {
    "rust_tests": ["<exact test name from --list output (without ': test')>", "..."],
    "subtest_map": {
      "<exact go_subtests string from manifest.json>": "<exact --list name>"
    },
    "status": "verified",
    "notes": ""
  }
}
```
- `subtest_map` values may be a single string or an array of strings of `--list` names (both are supported by the recipe). Every `go_subtests` key listed for that ID in `manifest.json` must be a key in `subtest_map` (for all 77 non-subtest tests and all 27 `endpoint` IDs `go_subtests` is empty -> `{}`). For `TestCodexScriptMenuBomAndCommentPS1` the 2 keys are `TestCodexScriptMenuBomAndCommentPS1/double-quoted` and `.../single-quoted`.
- Top-level keys of your fragment MUST be a subset of `ownership.json["<your_fragment>.json"]` (and cover every ID in that list — `check_wave.py` expects full coverage unless a `Src Bugs Found` entry is documented `pending` with `rust_tests: []`, `subtest_map: {}`).
- Every string in `rust_tests` and `subtest_map` must appear verbatim in `cargo test -p p429-logview --locked --offline --test <group> -- --list` output (left of `: test`).
- Never use Rust's ignore test attribute, or `unimplemented!` / `todo!` macros anywhere in tests. Never skip tests — zero skips on this host (`status` `"verified"`, never `"verified_skip"`).

---

## Cross-Crate Issues

Proven bugs or missing public surface in other crates encountered during Stage A (we did NOT edit any other crate; local workarounds are in place and verified by passing tests):

1. **`p429_platform::PlatformState` — no public synchronous setter/test hook to arm `proxy_hijack_risk` + `proxy_hijack_detail` (fields are `pub(crate)`)**
   - Evidence: `crates/platform/src/proxycheck.rs:248-256` exposes `proxy_hijack_risk()`, `proxy_hijack_detail()` getters, `dismiss_proxy_hijack()`, `detect_hijack_risk_with(...)` (pure function), and `watch_proxy_hijack(listen_fn, Arc<dyn SystemProbe>, CancellationToken)` (async loop, sleeps 30s between ticks, checks `cancel.is_cancelled()` at loop top). Go tests set `platform` hijack globals directly (in Rust those fields are `pub(crate)` in `platform`, unreachable from `p429-logview` tests).
   - Verified local workaround (already implemented and tested in `tests/support/mod.rs`):
     `support::arm_proxy_hijack_risk(platform: &PlatformState, detail: &str)` and `support::arm_default_proxy_hijack_risk(platform: &PlatformState)` pass a fake `SystemProbe` (`os_name() = "windows"`, `windows_proxy_server() = Some(detail)`, all env/proxy-override probes returning empty) and a `listen_fn` closure that **cancels the token on its first invocation** (`cancel.is_cancelled()` is then true at loop top before the first 30s sleep). `watch_proxy_hijack` runs its first tick immediately (calling `listen_fn` first or arming before sleeping), sets risk+detail, and returns immediately on the second loop condition without sleeping. Verified in `support_smoke` (`hijackRisk`/`hijackDetail` appear in `/__logs/data` and `POST /__hijackdismiss` returns `{"ok":true}` and sets `proxy_hijack_dismissed()`). Takes < 1ms, no sleeps, no OS registry reads, parallel-safe.
   - Parent action (optional, outside Stage A scope): none required — workaround is deterministic and proven.

2. **`p429_recorder::RecorderState::clear_stats(recent_sample_window)` signature takes window arg (Go `clearStats(c)` reads `c.RecentSampleWindow`)**
   - Not a bug — documented behavior in `recorder` (`crates/recorder/src/lib.rs:206`). `Deps.clear_stats` closure in `support` calls `recorder.clear_stats(20)` on the rig's own `RecorderState` (weak reference, no ref cycle). `api_test.go` `resetStats()` helper (which does NOT clear heat or reset `finishedCap`) is ported separately as `support::reset_stats(&rig)` / `support::reset_recorder_stats(&recorder)` using public `stats.zero_all_for_test()`, `flights.clear_and_reset_ids()`, `logs.clear()`, `finished.clear_stats_data()`.

3. **`p429_recorder::Flight` zero-`Start` convention and private fields**
   - Not a bug — port convention to be aware of when writing tests: `Flight::default()` sets `start = SystemTime::now()` (`flight.rs:337`) while Go `&recorder.Flight{}` has zero `time.Time`. `logview` `status.rs` treats `start == UNIX_EPOCH` as Go `IsZero()`. Use `Flight::new(id, UNIX_EPOCH)` for zero-start fixtures and `Flight::default()`/`Flight::new(id, SystemTime::now())` for live fixtures. Fields without getters (`count_tokens`, `search_marker`, `status`, etc.) are set via `f.with_inner(|i| ...)` (`FlightInner` fields are `pub`) or public atomics/setters — all public in `recorder` (`with_inner` at `flight.rs:374`).

4. **`p429_pipeline::ProxyRequest::from_axum` remote_addr fallback vs `router` requirement (handled in `src/lib.rs`, documented so Stage B understands behavior)**
   - `ProxyRequest::from_axum(req, remote_addr, ...)` falls back to `peer_addr_from_extensions` when `remote_addr` is `""` (harmless since `ConnectInfo` is the only peer extension source, and absent `ConnectInfo` still yields `""` -> 403). To make "missing `ConnectInfo` extension -> `remote_addr == ""` -> 403" airtight and independent of fallback behavior, `src/lib.rs` `axum_entry` constructs `ProxyRequest { method, uri, headers, body, remote_addr, meta: RequestMeta::default() }` directly after `axum::body::to_bytes(body, AXUM_MAX_BODY)` (64 MiB; no `logview` handler uses `http.MaxBytesReader` or `LimitReader` — verified by grep over all Go `internal/logview` files). Also `axum_entry` removes `Content-Length` header before building `ProxyRequest` so collected body length never mismatches a stale header. All 25 routes verified via `router_call` (local 200, non-local 403, missing `ConnectInfo` 403, trailing slash `/__config/` -> axum 404 with empty body).

5. **`p429_testkit` / MinGit environment facts (documented behaviors, not crate bugs):**
   - `find_msys_sh()` returns `C:\Users\aaahzb\AppData\Local\Programs\Git\usr\bin\sh.exe` (MSYS bash 5.3.20). MinGit `usr/bin` has **no `bash`, `sleep`, `chmod`, `cygpath`, `ls` executables**. Unstubbed `bash` on an inherited Windows PATH can resolve to WSL `C:\Windows\System32\bash.exe`. `script_harness::write_sh_stubs` (auto-invoked by `sh_child_env` on `stub_dirs[0]`) plants LF `bash` (execs MSYS `sh.exe`) and `sleep` (`read -t`) stubs — both verified working in `support_smoke`.
   - Ambient env vars like `ANTHROPIC_API_KEY` are inherited by `testkit::child_env_base`/`script_child_env` — `script_harness::sh_child_env` and `ps_child_env` explicitly clear tool auth/home vars before applying caller `overrides` so parallel tests never read the real user's keys.
   - `testkit::run_command_timeout` writes raw `stdin_bytes` without CRLF translation — always pass `b"y\n"` (never `"y\r\n"`). Passing CRLF makes `read` in MSYS scripts read `"y\r"` and answer `Cancelled` with exit code 0 (a real footgun we hit and root-caused during Stage A probing!).
   - `python` on Windows cannot read MSYS `/tmp`/`/c/...` paths — do NOT put naive Windows Python shims on MSYS `PATH` for `.sh` scripts (`codex-setup.sh`'s optional `tomllib` check skips cleanly when Python isn't on MSYS PATH, which matches Go tests). Python `tomllib` assertions in Rust tests run natively via `sh::assert_valid_toml*` / `sh::python_toml_eval` using `toml_python_argv()` with native Windows temp file paths.

Everything else in `config`, `recorder`, `platform`, `pipeline`, `jsonutil`, `testkit`, `docgen` behaved as documented in `08-logview.md` bottom section and compiled code — no further cross-crate issues found.

---

## Ambiguities resolved with Go `file:line` evidence (decisions recorded)

1. **Canonical handler signature (`&LogviewState` + `ProxyRequest` -> `ProxyResponse`)**: prompt + bottom section of `08-logview.md` (lines 103-108) override earlier `Arc<LogviewState>`/`axum::response::Response` prose (`08-logview.md:31-34`). All handlers take `(&LogviewState, ProxyRequest)` and check `is_local_remote` first themselves (`logview.go:129` etc.). `Deps::default().version` is `String::new()` (`""`, matching Go initial `deps` at `logview.go:67-72` where `Version` is zero-value `""` until `Configure` — prompt explicitly specified `version: String::new()`).
2. **`enThinkRepl` priority order**: appended AFTER `sorted` `enHTMLRepl` (`page.go:2670-2689`), NOT merge-sorted by length (explicit prompt + bottom `08-logview.md:96-100` rule). Verified `en_html_repl.json` (279 pairs) set-equal to Go `enHTMLRepl`, already sorted desc by byte length, 4 duplicate keys with identical values, zero prefix overlap with `("[关]", "[off]")` and `("[开", "[on ")`.
3. **`LOG_VIEWER_HTML` parity with Go `page.go` `logViewerHTML`**: `assets/console/page.html` (156,678 B) contains **zero `\r` bytes** and is **byte-for-byte identical** to Go `page.go`'s raw string literal after CRLF->LF normalization (Go raw string literals strip `\r` at compile time; `page.go` on disk is 159,040 B CRLF). Both contain `__DOC_BODY__` and `__VERSION__` (`logview.go:133-141`). `render_log_viewer_en` does not replace `__VERSION__`; `handle_log_viewer` replaces it once with `deps.version` after EN or ZH doc substitution.
4. **Nil vs empty JSON slices**:
   - `lines`: `null` on empty (`internal/recorder/logring.go` `Window` returns `nil` when empty; `status.go:58` no `omitempty`).
   - `modelStats`: `null` on empty (`internal/recorder/stats.go` `SnapshotModelStats` returns `nil` on empty; `status.go:68` no `omitempty`).
   - `cacheObs`: `null` on empty (`internal/recorder/cacheobs.go` `SnapshotCacheObs` returns `nil` on empty; `status.go:69` no `omitempty`).
   - `flights`: `[]` on empty (`status.go:231-233` `if d.Flights == nil { d.Flights = []flightInfo{} }`).
   - `/__configs` `files`: `null` on empty (`config/state.go` `ListConfigFilesIn` uses `var files []string` -> nil; `config.go:109` no `omitempty`).
   - `RecentFlights` `list`: `[]` (`status.go:488` `make([]map[string]any, 0, ...)`).
   - `Lineage` `ids` and `models`: `[]` (`status.go:646` `make(..., 0)` and `status.go:664` `if chain == nil { chain = []uint64{} }`).
5. **Method checks & `Cache-Control: no-store` per endpoint** (verified via grep + reading Go handlers):
   - Method checks:
     - `POST` else get: `/__config` (`logview.go:97` — non-POST goes to `configGetHandler`, even `PUT`!).
     - `GET` / `POST` / else 405: `/__uilang` (`logview.go:158,166`).
     - Non-POST -> 405 `"method not allowed\n"`: `/__switch` (`config.go:120`), `/__newconfig` (`config.go:174`), `/__renameconfig` (`config.go`), `/__delconfig` (`config.go`), `/__resetstats` (`status.go:247`), `/__clearlogs` (`status.go:263`), `/__finishedcap` (`status.go:684`), `/__hijackdismiss` (`status.go:719`).
     - Non-POST -> 405 `"POST only\n"` + `Allow: POST`: `/__lazyapply` (`preview.go:20-23`).
     - **No method check (accepts any HTTP method)**: `/__logs`, `/__logs/data`, `/__reload` (`config.go:83`), `/__configs`, all 6 script endpoints (`codex.go` has zero `r.Method` references), `/__flight`, `/__flightreq`, `/__recentflights`, `/__lineage`. Manifest `POST /__reload` is just one valid method on an any-method handler.
   - `Cache-Control: no-store` set on success for: `/__logs`, `/__logs/data`, `/__config` GET (`config.go:28` — note `/__config` POST does NOT set it!), `/__lazyapply` (200 only), `/__configs`, all 6 scripts, `/__flight`, `/__flightreq`, `/__recentflights`, `/__lineage`. NOT set for `/__reload`, `/__config` POST, `/__switch`, `/__newconfig`, `/__renameconfig`, `/__delconfig`, `/__resetstats`, `/__clearlogs`, `/__finishedcap`, `/__uilang`, `/__hijackdismiss` (matching grep `no-store` in `.baseline/go-src/internal/logview/*.go` excluding `page.go` JS).
6. **`json.NewDecoder` error strings**: Go stdlib probed live with `go.exe` (`go version` host toolchain) in a scratch probe dir to confirm exact strings for `EOF`, `unexpected EOF`, syntax errors (`invalid character ...`), type errors (`json: cannot unmarshal number 1.5 into Go struct field .n of type int`), `null` into struct, and trailing-data behavior (first complete value decoded, trailing ignored). Implemented in `src/gojson.rs` and unit-tested in `--lib`.
7. **Go `os.ReadFile` of `.go` sources**: exhaustive grep showed Go `logview` tests never read `.go` files via `os.ReadFile` (all read runtime temp/profile files). Both `src/` source mapping (`go_test_source_text`, `go_source_text`) and runtime-file helpers (`read_file_lossy`, `read_user_env`, etc.) are provided and documented above.
