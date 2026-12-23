#![allow(dead_code)]

//! Shared test support for `p429-logview` integration tests (frozen by Stage A).
//!
//! All helpers are parallel-safe: every `LogviewRig` creates fresh `TempConfigDir`,
//! `ConfigState`, `RecorderState`, `PlatformState`, and `LogviewState`, and binds `127.0.0.1:0`
//! when serving over TCP. No process-global env mutation, cwd changes, or fixed ports.

pub mod script_harness;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method};
use p429_config::{parse_config, ConfigState};
use p429_logview::{Deps, LogviewState};
use p429_platform::{PlatformState, SystemProbe};
use p429_recorder::RecorderState;
use p429_testkit::TempConfigDir;
use parking_lot::Mutex;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[allow(unused_imports)]
pub use script_harness::{
    msys_forward_path, msys_sh, powershell, test_msys_sh_available, win_slash_path,
};

pub type TestRig = LogviewRig;

/// Default config JSON for a fresh rig: canonical keys only (`parse_config` yields 0 warnings).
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

impl LogviewRig {
    pub fn new() -> Self {
        new_rig()
    }

    pub fn with_config(json: &str) -> Self {
        new_rig_with_config(json)
    }

    /// Applies `f` to a clone of current `Deps` and installs it via `state.configure`.
    pub fn apply_custom_deps<F: FnOnce(&mut Deps)>(&self, f: F) {
        let mut d = self.state.deps();
        f(&mut d);
        self.state.configure(d);
    }

    pub fn set_version(&self, version: &str) {
        self.apply_custom_deps(|d| d.version = version.to_string());
    }

    pub fn set_reload_err(&self, err: Option<String>) {
        *self.reload_err.lock() = err;
    }

    pub fn set_switch_err(&self, err: Option<String>) {
        *self.switch_err.lock() = err;
    }

    pub fn reload_call_count(&self) -> usize {
        self.reload_calls.load(Ordering::SeqCst)
    }

    pub fn clear_stats_call_count(&self) -> usize {
        self.clear_stats_calls.load(Ordering::SeqCst)
    }

    pub fn tray_changed_call_count(&self) -> usize {
        self.tray_changed_calls.load(Ordering::SeqCst)
    }

    pub fn switched_paths(&self) -> Vec<String> {
        self.switch_paths.lock().clone()
    }

    pub fn apply_ui_lang(&self, lang: &str) {
        self.platform.apply_ui_lang(lang);
    }

    pub fn ui_lang(&self) -> String {
        self.platform.current_ui_lang()
    }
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RespOut {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl RespOut {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn header(&self, k: &str) -> Option<String> {
        self.headers
            .get(k)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "expected JSON response body, decode failed ({e}): {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    pub fn json_opt(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

impl From<(u16, HeaderMap, Vec<u8>)> for RespOut {
    fn from(t: (u16, HeaderMap, Vec<u8>)) -> Self {
        RespOut {
            status: t.0,
            headers: t.1,
            body: t.2,
        }
    }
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

fn make_header_map(headers: &[(&str, &str)]) -> HeaderMap {
    let mut hm = HeaderMap::new();
    for (k, v) in headers {
        let name = HeaderName::from_bytes(k.as_bytes())
            .unwrap_or_else(|e| panic!("invalid header name {k:?}: {e}"));
        let val =
            HeaderValue::from_str(v).unwrap_or_else(|e| panic!("invalid header value {v:?}: {e}"));
        hm.append(name, val);
    }
    hm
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

/// Local in-process GET/POST equivalent of Go `httptest.NewRequest` + handler call.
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
    let base = go_filename
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(go_filename);
    match base {
        "page.html" => Some(p429_logview::LOG_VIEWER_HTML.to_string()),
        "codex-setup.ps1" => {
            Some(String::from_utf8_lossy(p429_logview::CODEX_PS1_TEMPLATE).into_owned())
        }
        "codex-setup.sh" => {
            Some(String::from_utf8_lossy(p429_logview::CODEX_SH_TEMPLATE).into_owned())
        }
        "grok-setup.ps1" => {
            Some(String::from_utf8_lossy(p429_logview::GROK_PS1_TEMPLATE).into_owned())
        }
        "grok-setup.sh" => {
            Some(String::from_utf8_lossy(p429_logview::GROK_SH_TEMPLATE).into_owned())
        }
        "claude-setup.ps1" => {
            Some(String::from_utf8_lossy(p429_logview::CLAUDE_PS1_TEMPLATE).into_owned())
        }
        "claude-setup.sh" => {
            Some(String::from_utf8_lossy(p429_logview::CLAUDE_SH_TEMPLATE).into_owned())
        }
        _ => None,
    }
}

/// Exact Go `extractJSFunc` (`parse_test.go:11`) brace matching (via `p429_logview::extract_js_func`).
pub fn js_extract(source: &str, func_name: &str) -> Option<String> {
    p429_logview::extract_js_func(source, func_name)
}

/// Comment/template/backtick-aware JS extractor from `p429_testkit`.
pub fn js_extract_aware(source: &str, func_name: &str) -> Option<String> {
    p429_testkit::extract_js_func(source, func_name)
}

/// Go `scriptRanges` (`lang_test.go:102`): byte ranges `[start, end)` of `<script>` bodies.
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

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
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

/// Strips the exact exemptions of `TestRenderLogViewerENNoChinese` (`lang_test.go:211-256`).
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
        errs.push(format!(
            "{name} missing hard-rule sentence 严禁把模型名字显式写到编程工具的配置里"
        ));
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

/// Ports `assertPureASCII` (`codex_test.go:152`), panicking with all violations on failure.
pub fn assert_pure_ascii(name: &str, b: &[u8]) {
    let errs = pure_ascii_errors(name, b);
    assert!(errs.is_empty(), "assert_pure_ascii failed: {errs:?}");
}

struct ArmedWindowsProbe {
    detail: String,
}

impl SystemProbe for ArmedWindowsProbe {
    fn os_name(&self) -> &'static str {
        "windows"
    }
    fn env(&self, _key: &str) -> String {
        String::new()
    }
    fn user_env_no_proxy(&self) -> String {
        String::new()
    }
    fn machine_env_no_proxy(&self) -> String {
        String::new()
    }
    fn proxy_override(&self) -> String {
        String::new()
    }
    fn windows_proxy_server(&self) -> Option<String> {
        Some(self.detail.clone())
    }
    fn scutil_proxy(&self) -> String {
        String::new()
    }
    fn launchd_env(&self, _name: &str) -> String {
        String::new()
    }
}

/// Deterministically arms `platform`'s in-memory system-proxy hijack flag (`proxy_hijack_risk`)
/// via one immediate `watch_proxy_hijack` tick with a fake `SystemProbe` and self-cancellation
/// (no sleeps, no polling, no OS registry reads).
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

/// Performs a minimal HTTP/1.1 request over real TCP to a local test server base URL (`http://127.0.0.1:PORT`).
pub async fn http_get_base(base_url: &str, path_and_query: &str) -> RespOut {
    let host_port = base_url
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/');
    let mut stream = tokio::net::TcpStream::connect(host_port)
        .await
        .expect("connect to local script server");
    let req =
        format!("GET {path_and_query} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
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

fn parse_http_response(raw: &[u8]) -> RespOut {
    let sep = b"\r\n\r\n";
    let split = find_bytes(raw, sep).expect("HTTP response header terminator");
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let mut headers = HeaderMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if let (Ok(n), Ok(val)) = (
                HeaderName::from_bytes(k.trim().as_bytes()),
                HeaderValue::from_str(v.trim()),
            ) {
                headers.append(n, val);
            }
        }
    }
    let mut body = raw[split + sep.len()..].to_vec();
    let is_chunked = headers
        .get(http::header::TRANSFER_ENCODING)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase().contains("chunked"))
        .unwrap_or(false);
    if is_chunked {
        body = decode_chunked(&body).unwrap_or(body);
    }
    RespOut {
        status,
        headers,
        body,
    }
}

fn decode_chunked(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let pos = find_bytes(b, b"\r\n")?;
        let line = std::str::from_utf8(&b[..pos]).ok()?;
        let size_str = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_str, 16).ok()?;
        b = &b[pos + 2..];
        if size == 0 {
            return Some(out);
        }
        if b.len() < size + 2 {
            return None;
        }
        out.extend_from_slice(&b[..size]);
        b = &b[size + 2..];
    }
}

pub fn repo_asset_path(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel)
}

/// Port of Go `api_test.go:617` `resetStats()` on a specific `RecorderState` (parallel-safe: pass
/// `rig.recorder.as_ref()`; never resets global state). Zeroes stats counters/active/waiting and sample
/// cap (0), clears active flights + resets next ID, clears log ring, clears finished ring + lineage
/// archive + cache-obs map. Leaves heatmap, `finishedCap`, and `fullStore` untouched like Go.
pub fn reset_recorder_stats(recorder: &p429_recorder::RecorderState) {
    recorder.stats.zero_all_for_test();
    recorder.flights.clear_and_reset_ids();
    recorder.logs.clear();
    recorder.finished.clear_stats_data();
}

/// Convenience wrapper calling `reset_recorder_stats` on `rig.recorder`.
pub fn reset_stats(rig: &LogviewRig) {
    reset_recorder_stats(&rig.recorder);
}
