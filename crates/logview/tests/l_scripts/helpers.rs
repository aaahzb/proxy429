use std::path::Path;

use p429_logview as lv;
use p429_logview::LogviewState;

use crate::support::script_harness as sh;
use crate::support::{collect_proxy_response, RespOut};

pub async fn call_claude_handler(
    state: &LogviewState,
    tpl: &[u8],
    anchors: &[&str],
    is_sh: bool,
    target: &str,
    remote: &str,
) -> RespOut {
    let mut req = p429_pipeline::ProxyRequest::new(http::Method::GET, target, bytes::Bytes::new());
    req.remote_addr = remote.to_string();
    let resp = lv::handle_claude_script(state, tpl, anchors, is_sh, req).await;
    RespOut::from(collect_proxy_response(resp).await)
}

pub async fn call_codex_handler(
    state: &LogviewState,
    tpl: &[u8],
    anchors: &[&str],
    is_sh: bool,
    target: &str,
    remote: &str,
) -> RespOut {
    let mut req = p429_pipeline::ProxyRequest::new(http::Method::GET, target, bytes::Bytes::new());
    req.remote_addr = remote.to_string();
    let resp = lv::handle_codex_script(state, tpl, anchors, is_sh, req).await;
    RespOut::from(collect_proxy_response(resp).await)
}

pub async fn bake_body(state: &LogviewState, path_and_query: &str) -> Vec<u8> {
    let r = sh::fetch_baked_script(state, path_and_query).await;
    assert_eq!(
        r.status,
        200,
        "bake {path_and_query} status {}: {}",
        r.status,
        r.text()
    );
    r.body
}

pub fn write_bytes(path: &Path, data: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, data).unwrap_or_else(|e| panic!("write {} failed: {e}", path.display()));
}

pub fn write_text(path: &Path, text: &str) {
    write_bytes(path, text.as_bytes());
}

pub fn read_text(path: &Path) -> String {
    sh::read_file_lossy(path)
}

pub fn assert_not_exists(path: &Path, msg: &str) {
    assert!(
        !path.exists(),
        "{msg}: expected {} not to exist",
        path.display()
    );
}

pub fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

pub fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    find_subslice(haystack, needle).is_some()
}
