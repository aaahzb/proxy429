//! Console core state, mount path constants, and page/language handlers (`internal/logview/logview.go`).

// 严禁把模型名字显式写到编程工具的配置里！
// NEVER write any model name explicitly into a coding tool's configuration.

use std::path::Path;
use std::sync::Arc;

use p429_config::ConfigState;
use p429_pipeline::{http_plain_error, ProxyRequest, ProxyResponse};
use p429_platform::{is_local_remote, PlatformState};
use p429_recorder::RecorderState;
use parking_lot::RwLock;

use crate::gojson::{decode_lang_body, go_json_encode};
use crate::page::{render_log_viewer_en, render_log_viewer_zh, LOG_VIEWER_HTML};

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

#[derive(Clone)]
pub struct Deps {
    pub version: String,
    pub reload_config: ReloadFn,
    pub switch_config: SwitchFn,
    pub clear_stats: Arc<dyn Fn() + Send + Sync>,
    pub tray_cfg_changed: Arc<dyn Fn() + Send + Sync>,
}

impl Default for Deps {
    fn default() -> Self {
        Self {
            version: String::new(),
            reload_config: Arc::new(|| Ok(())),
            switch_config: Arc::new(|_| Ok(())),
            clear_stats: Arc::new(|| {}),
            tray_cfg_changed: Arc::new(|| {}),
        }
    }
}

impl Deps {
    pub fn noop() -> Self {
        Self::default()
    }
}

pub struct LogviewState {
    pub config: Arc<ConfigState>,
    pub recorder: Arc<RecorderState>,
    pub platform: Arc<PlatformState>,
    deps: RwLock<Deps>,
}

impl LogviewState {
    pub fn new(
        config: Arc<ConfigState>,
        recorder: Arc<RecorderState>,
        platform: Arc<PlatformState>,
    ) -> Self {
        Self {
            config,
            recorder,
            platform,
            deps: RwLock::new(Deps::default()),
        }
    }

    pub fn configure(&self, d: Deps) {
        *self.deps.write() = d;
    }

    pub fn deps(&self) -> Deps {
        self.deps.read().clone()
    }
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

/// Go `filepath.Base` (`path/filepath`): `"."` for empty, separator for root, last path element otherwise.
pub fn go_filepath_base(p: &Path) -> String {
    let s = p.to_string_lossy();
    if s.is_empty() {
        return ".".to_string();
    }
    let trimmed = s.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return if cfg!(windows) {
            "\\".to_string()
        } else {
            "/".to_string()
        };
    }
    match trimmed.rfind(['/', '\\']) {
        Some(idx) if idx + 1 < trimmed.len() => trimmed[idx + 1..].to_string(),
        _ => trimmed.to_string(),
    }
}

/// Go `filepath.Dir` for normal config paths: directory part or `"."` when none.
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
