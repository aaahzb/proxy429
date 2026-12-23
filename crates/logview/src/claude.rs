//! Claude Code one-click setup script endpoint (`internal/logview/claude.go`).

// 严禁把模型名字显式写到编程工具的配置里！
// NEVER write any model name explicitly into a coding tool's configuration.
// Served scripts configure connectivity only (base URL, placeholder token, context window);
// Claude Code keeps its own built-in model names. No model pin, catalog, or list is ever baked here.

use p429_pipeline::{ProxyRequest, ProxyResponse};

use crate::logview::LogviewState;
use crate::scripts::{serve_script_template, ScriptKind};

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
