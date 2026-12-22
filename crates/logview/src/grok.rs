//! Grok Build one-click setup script endpoint (`internal/logview/grok.go`).

// 严禁把模型名字显式写到编程工具的配置里！
// NEVER write any model name explicitly into a coding tool's configuration.
// Served scripts configure connectivity, context window, compaction and cache-friendly pruning only;
// Grok keeps its own built-in catalog. `[model."<id>"]` keys come from `grok models` at install time.

use p429_pipeline::{ProxyRequest, ProxyResponse};

use crate::logview::LogviewState;
use crate::scripts::{serve_script_template, ScriptKind};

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
