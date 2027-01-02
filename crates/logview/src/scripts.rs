//! Shared setup-script baking and query whitelist rules (`codex.go`, `grok.go`, `claude.go`).

// 严禁把模型名字显式写到编程工具的配置里！
// NEVER write any model name explicitly into a coding tool's configuration.

use std::sync::OnceLock;

use p429_pipeline::{http_plain_error, ProxyRequest, ProxyResponse};
use p429_platform::is_local_remote;
use regex::Regex;

use crate::gojson::go_query_get;

pub const SETUP_WINDOW_CTX_ERR: &str = "ctx parameter must be an integer in 4096..2000000";
pub const SETUP_WINDOW_COMPACT_ERR: &str = "compact parameter must be an integer in 1..99";
pub const SETUP_ACTION_ERR: &str = "action parameter must be restore";
pub const BASE_URL_ERR: &str = "base parameter is not a valid http(s) URL";
pub const CACHE_PARAM_ERR: &str = "cache parameter must be 0 or 1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptKind {
    Codex,
    Grok,
    Claude,
}

fn base_url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\Ahttps?://[A-Za-z0-9.:\[\]-]+(/[A-Za-z0-9._~/-]*)?\z").unwrap()
    })
}

fn canonical_decimal_query(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    s.parse::<i64>()
        .map(|n| n.to_string())
        .unwrap_or_else(|_| s.to_string())
}

fn digits_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[0-9]{1,7}$").unwrap())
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

fn replace_all_bytes(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Vec<u8> {
    if needle.is_empty() {
        return haystack.to_vec();
    }
    let mut out = Vec::with_capacity(haystack.len());
    let mut i = 0usize;
    while i < haystack.len() {
        if i + needle.len() <= haystack.len() && &haystack[i..i + needle.len()] == needle {
            out.extend_from_slice(replacement);
            i += needle.len();
        } else {
            out.push(haystack[i]);
            i += 1;
        }
    }
    out
}

fn replace_first_bytes(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Vec<u8> {
    if needle.is_empty() {
        return haystack.to_vec();
    }
    if let Some(pos) = haystack.windows(needle.len()).position(|w| w == needle) {
        let mut out = Vec::with_capacity(haystack.len() - needle.len() + replacement.len());
        out.extend_from_slice(&haystack[..pos]);
        out.extend_from_slice(replacement);
        out.extend_from_slice(&haystack[pos + needle.len()..]);
        return out;
    }
    haystack.to_vec()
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

fn ok_script_response(out: Vec<u8>) -> ProxyResponse {
    let mut resp = ProxyResponse::from_parts(200, http::HeaderMap::new(), out);
    resp.headers.insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    resp.headers.insert(
        http::header::CACHE_CONTROL,
        http::HeaderValue::from_static("no-store"),
    );
    resp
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
    let ctx_canon = canonical_decimal_query(&ctx_win);
    let compact_canon = canonical_decimal_query(&compact);
    if kind == ScriptKind::Grok {
        let cache = go_query_get(q, "cache");
        if !cache.is_empty() && cache != "1" && cache != "0" {
            return http_plain_error(400, CACHE_PARAM_ERR);
        }
        let vals: [&str; 5] = [&base, &ctx_canon, &compact_canon, &cache, &action];
        return serve_baked(tpl, anchors, is_sh, &vals);
    }
    let vals: [&str; 4] = [&base, &ctx_canon, &compact_canon, &action];
    serve_baked(tpl, anchors, is_sh, &vals)
}

fn serve_baked(tpl: &[u8], anchors: &[&str], is_sh: bool, vals: &[&str]) -> ProxyResponse {
    let out = if is_sh {
        replace_all_bytes(tpl, b"\r\n", b"\n")
    } else {
        tpl.strip_prefix(&[0xEF, 0xBB, 0xBF])
            .unwrap_or(tpl)
            .to_vec()
    };
    ok_script_response(bake_script_anchors(&out, anchors, vals))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_query_validation() {
        assert_eq!(setup_window_query("", "", ""), "");
        assert_eq!(setup_window_query("4096", "1", "restore"), "");
        assert_eq!(setup_window_query("2000000", "99", ""), "");
        assert_eq!(setup_window_query("4095", "", ""), SETUP_WINDOW_CTX_ERR);
        assert_eq!(setup_window_query("2000001", "", ""), SETUP_WINDOW_CTX_ERR);
        assert_eq!(setup_window_query("12345678", "", ""), SETUP_WINDOW_CTX_ERR);
        assert_eq!(setup_window_query("+4096", "", ""), SETUP_WINDOW_CTX_ERR);
        assert_eq!(setup_window_query("", "0", ""), SETUP_WINDOW_COMPACT_ERR);
        assert_eq!(setup_window_query("", "100", ""), SETUP_WINDOW_COMPACT_ERR);
        assert_eq!(setup_window_query("", "", "keep"), SETUP_ACTION_ERR);
        assert_eq!(setup_window_query("", "", "RESTORE"), SETUP_ACTION_ERR);
    }

    #[test]
    fn legacy_action_and_bake() {
        assert_eq!(legacy_setup_action("", "__restore__"), "restore");
        assert_eq!(legacy_setup_action("restore", "x"), "restore");
        assert_eq!(legacy_setup_action("", "other"), "");
        assert_eq!(legacy_setup_action("keep", "__restore__"), "keep");
        let out = bake_script_anchors(b"A='' A='' B=''", &["A=''", "B=''"], &["one", ""]);
        assert_eq!(out, b"A='one' A='' B=''");
    }
}
