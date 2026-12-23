//! Codex one-click setup script endpoint (`internal/logview/codex.go`).

// 严禁把模型名字显式写到编程工具的配置里！
// NEVER write any model name explicitly into a coding tool's configuration.
// Served scripts configure connectivity only (provider/base_url/wire_api/context window/web_search);
// Codex keeps its own built-in model names. No model pin, catalog, or model list is ever baked here.

use p429_pipeline::{ProxyRequest, ProxyResponse};

use crate::logview::LogviewState;
use crate::scripts::{serve_script_template, ScriptKind};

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
