//! `p429-logview`: Rust port of Go `proxy429/internal/logview`.
//!
//! Canonical handlers take `(&LogviewState, ProxyRequest) -> ProxyResponse` and perform the
//! localhost-only guard themselves. `handle_proxy` and `handle_http` dispatch by exact path;
//! `router` mounts all 25 exact paths on axum without a fallback.

#![deny(clippy::await_holding_lock)]

// 严禁把模型名字显式写到编程工具的配置里！
// NEVER write any model name explicitly into a coding tool's configuration.

pub mod claude;
pub mod codex;
pub mod config;
pub mod doc_generated;
pub mod gojson;
pub mod grok;
pub mod logview;
pub mod page;
pub mod preview;
pub mod scripts;
pub mod status;

use std::sync::Arc;

use axum::extract::State;
use bytes::Bytes;
use http::{HeaderMap, Method};
use p429_pipeline::{http_plain_error, ProxyRequest, ProxyResponse, RequestMeta};

pub use doc_generated::{LOG_VIEWER_DOC_EN, LOG_VIEWER_DOC_ZH};
pub use logview::{
    Deps, LogviewState, ReloadFn, SwitchFn, ALL_ROUTE_PATHS, CLAUDE_SETUP_PS1_PATH,
    CLAUDE_SETUP_SH_PATH, CLEAR_LOGS_PATH, CODEX_SETUP_PS1_PATH, CODEX_SETUP_SH_PATH, CONFIGS_PATH,
    CONFIG_PATH, DEL_CONFIG_PATH, FINISHED_CAP_PATH, FLIGHT_PATH, FLIGHT_REQ_PATH,
    GROK_SETUP_PS1_PATH, GROK_SETUP_SH_PATH, HIJACK_DISMISS_PATH, LAZY_PREVIEW_PATH, LINEAGE_PATH,
    LOG_DATA_PATH, NEW_CONFIG_PATH, RECENT_FLIGHTS_PATH, RELOAD_PATH, RENAME_CONFIG_PATH,
    RESET_STATS_PATH, SWITCH_PATH, UI_LANG_PATH, VIEWER_PATH,
};

pub use claude::{
    claude_script_response, claude_setup_ps1_handler, claude_setup_sh_handler,
    handle_claude_script, handle_claude_setup_ps1, handle_claude_setup_sh, CLAUDE_PS1_ANCHORS,
    CLAUDE_PS1_TEMPLATE, CLAUDE_SETUP_PS1, CLAUDE_SETUP_SH, CLAUDE_SH_ANCHORS, CLAUDE_SH_TEMPLATE,
};
pub use codex::{
    codex_script_response, codex_setup_ps1_handler, codex_setup_sh_handler, handle_codex_script,
    handle_codex_setup_ps1, handle_codex_setup_sh, CODEX_PS1_ANCHORS, CODEX_PS1_TEMPLATE,
    CODEX_SETUP_PS1, CODEX_SETUP_SH, CODEX_SH_ANCHORS, CODEX_SH_TEMPLATE,
};
pub use config::{
    config_get_handler, config_handler, config_post, config_post_handler, configs_handler,
    del_config_handler, handle_config, handle_config_get, handle_config_post, handle_configs,
    handle_del_config, handle_new_config, handle_reload, handle_rename_config, handle_switch,
    new_config_handler, reload_handler, rename_config_handler, switch_handler, valid_config_name,
    valid_config_name_bool,
};
pub use gojson::{go_json_encode, go_json_marshal, go_query_get};
pub use grok::{
    grok_script_response, grok_setup_ps1_handler, grok_setup_sh_handler, handle_grok_script,
    handle_grok_setup_ps1, handle_grok_setup_sh, GROK_PS1_ANCHORS, GROK_PS1_TEMPLATE,
    GROK_SETUP_PS1, GROK_SETUP_SH, GROK_SH_ANCHORS, GROK_SH_TEMPLATE,
};
pub use logview::{handle_log_viewer, handle_ui_lang, log_viewer_handler, ui_lang_handler};
pub use page::{
    en_html_repl, en_think_repl, render_log_viewer_en, render_log_viewer_zh, EN_THINK_REPL,
    LOG_VIEWER_HTML,
};
pub use preview::{handle_lazy_apply_preview, lazy_apply_preview_handler};
pub use scripts::{
    bake_script_anchors, legacy_setup_action, serve_script_template, setup_window_query, ScriptKind,
};
pub use status::{
    clear_logs_handler, finished_cap_handler, flight_handler, flight_req_handler,
    handle_clear_logs, handle_finished_cap, handle_flight, handle_flight_req,
    handle_hijack_dismiss, handle_lineage, handle_log_data, handle_recent_flights,
    handle_reset_stats, hijack_dismiss_handler, is_cache_side_flight, is_cache_side_row,
    lineage_handler, log_data_handler, pick_flight_side, pick_flight_side_opt,
    recent_flights_handler, reset_stats_handler, system_time_diff_ns, CacheAgeChild, FlightInfo,
    LineageModelTotal, LineageResponse, LineageUsageRow, LogData,
};

pub const AXUM_MAX_BODY: usize = 64 * 1024 * 1024;

fn is_loopback_web_origin(value: &str) -> bool {
    let s = value.trim();
    let rest = if let Some(r) = s
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("http://"))
        .map(|_| &s[7..])
    {
        r
    } else if let Some(r) = s
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case("https://"))
        .map(|_| &s[8..])
    {
        r
    } else {
        return false;
    };
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() || authority.contains('@') || authority.contains(' ') {
        return false;
    }
    let (host, port_opt) = if authority.starts_with('[') {
        let Some(close) = authority.find(']') else {
            return false;
        };
        let tail = &authority[close + 1..];
        let p = if tail.is_empty() {
            None
        } else if let Some(rest_p) = tail.strip_prefix(':') {
            Some(rest_p)
        } else {
            return false;
        };
        (&authority[1..close], p)
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if let Some(p) = port_opt {
        if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    let h = host.to_ascii_lowercase();
    h == "localhost"
        || h == "::1"
        || h.parse::<std::net::Ipv4Addr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

/// Console CSRF guard: localhost-only checks the TCP peer, but a browser visiting an
/// attacker site still connects from 127.0.0.1. Browser cross-site requests carry
/// `Sec-Fetch-Site` (cross-site/same-site) and/or a non-loopback `Origin`/`Referer`;
/// non-browser local tools and `router_call` tests send none of these.
pub fn is_cross_site_console_request(headers: &HeaderMap) -> bool {
    if let Some(v) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
        let v = v.trim().to_ascii_lowercase();
        if !v.is_empty() && v != "same-origin" && v != "none" {
            return true;
        }
    }
    for name in ["origin", "referer"] {
        if let Some(v) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let v = v.trim();
            if !v.is_empty() && !is_loopback_web_origin(v) {
                return true;
            }
        }
    }
    false
}

pub async fn handle_proxy(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if is_cross_site_console_request(&req.headers) {
        return http_plain_error(403, "forbidden (local only)");
    }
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

async fn axum_entry(
    State(state): State<Arc<LogviewState>>,
    req: axum::extract::Request,
) -> axum::response::Response {
    let remote_addr = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.to_string())
        .unwrap_or_default();
    let (parts, body) = req.into_parts();
    let bytes = match axum::body::to_bytes(body, AXUM_MAX_BODY).await {
        Ok(b) => b,
        Err(_) => return http_plain_error(400, "failed to read request body").into_axum(),
    };
    let mut headers = parts.headers;
    headers.remove(http::header::CONTENT_LENGTH);
    let preq = ProxyRequest {
        method: parts.method,
        uri: parts.uri,
        headers,
        body: bytes,
        remote_addr,
        meta: RequestMeta::default(),
    };
    handle_proxy(&state, preq).await.into_axum()
}

pub fn router(state: Arc<LogviewState>) -> axum::Router<()> {
    let mut r = axum::Router::new();
    for path in ALL_ROUTE_PATHS {
        r = r.route(path, axum::routing::any(axum_entry));
    }
    r.with_state(state)
}

/// Exact port of Go `extractJSFunc` (`parse_test.go:11-43`): brace-matching `function <name>(...)`
/// skipping single- and double-quoted string literals.
pub fn extract_js_func(src: &str, name: &str) -> Option<String> {
    let pat = format!("function {name}(");
    let b = src.as_bytes();
    let start = b.windows(pat.len()).position(|w| w == pat.as_bytes())?;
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

/// Maps a Go source filename (`codex.go`, `page.go`, ...) to corresponding Rust source text.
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

#[doc(hidden)]
pub mod test_internals {
    pub use crate::config::{read_config_template, valid_config_name_bool};
    pub use crate::doc_generated::{LOG_VIEWER_DOC_EN, LOG_VIEWER_DOC_ZH};
    pub use crate::extract_js_func;
    pub use crate::go_test_source_text;
    pub use crate::gojson::{
        decode_go_flat_struct, decode_lang_body, decode_n_body, decode_name_body,
        decode_old_new_body, parse_u64_base10, read_first_value_span, DecodedField, FieldKind,
    };
    pub use crate::gojson::{go_json_encode, go_json_marshal, go_query_get};
    pub use crate::logview::{go_filepath_base, go_filepath_dir, json_response, ALL_ROUTE_PATHS};
    pub use crate::page::{
        en_html_repl, en_replacer_ordered_pairs, en_think_repl, render_log_viewer_en,
        render_log_viewer_zh, EN_THINK_REPL, LOG_VIEWER_HTML,
    };
    pub use crate::scripts::{
        bake_script_anchors, legacy_setup_action, serve_script_template, setup_window_query,
        ScriptKind, BASE_URL_ERR, CACHE_PARAM_ERR, SETUP_ACTION_ERR, SETUP_WINDOW_COMPACT_ERR,
        SETUP_WINDOW_CTX_ERR,
    };
    pub use crate::status::{
        is_cache_side_flight, is_cache_side_row, pick_flight_side, pick_flight_side_opt,
        system_time_diff_ns, CacheAgeChild, FlightInfo, LineageModelTotal, LineageResponse,
        LineageUsageRow, LogData,
    };
}
