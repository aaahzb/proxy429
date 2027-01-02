#![allow(dead_code, unused_imports)]

//! Shared parallel-safe test harness for Stage B `internal/proxy` Go test ports.
//!
//! Every test creates its own `ProxyRig` (`ProxyRig::new()`, `ProxyRig::new_with_config(json)`,
//! `ProxyRig::new_with_cfg(cfg)` or `ProxyRig::builder()...build()`). No test mutates process env,
//! cwd, or fixed ports; all paths live under that rig's own `TempConfigDir` and all servers bind `127.0.0.1:0`.

pub mod fixtures;
pub mod server;
pub mod upstream;

pub use fixtures::*;
pub use server::*;
pub use upstream::*;

pub use p429_proxy::test_internals;
pub use p429_proxy::test_internals::{
    computeBackoff, computeBackoffNs, disableThinkingInBody, getBoolField, getStringField,
    maybeRewriteClassifier, peekHead, peekHeadBytes, sleepWithPing, writeSSEError, writeSSEPing,
    writeSSEUpstreamError,
};
pub use p429_proxy::{
    build_tray_menu_spec, compute_tray_poll_snapshot, config_menu_item_id, kick_tray, logs_label,
    make_status_icon, make_status_icon_format, notify_tray_cfg_changed, only_empty_search_results,
    open_log_viewer, parse_config_menu_item_id, poll_tray_decision, quit_label, refresh_list_label,
    rgba_to_ico, rgba_to_png, should_update_tray, status_circle_pixels, status_rgb_for_state,
    switch_cfg_label, synthesize_search_guard_sse, tray_info, tray_state, tray_stats_observer_for,
    tray_text, tray_tip, MENU_ID_CONFIG_PREFIX, MENU_ID_LOGS, MENU_ID_QUIT, MENU_ID_REFRESH,
    MENU_ID_SWITCH_CFG, SEARCH_GUARD_FIXED_TEXT, VERSION,
};
pub use p429_proxy::{
    clear_stats, clear_stats_window, clear_stats_with_cfg, collect_stream_to_json,
    collect_stream_to_json_to_sink, collect_stream_to_json_with_status, compute_backoff_ns,
    compute_backoff_ra, compute_backoff_with, console_addr, copy_headers, count_traffic_chunks,
    deterministic_4xx, deterministic_4xx_with, fatal_startup_error, first_line, forward_collect,
    forward_to_sink, head_has_error, load_startup_config, main_next_handler, main_pipeline,
    main_router, parse_cli_args, peek_head_from_bytes, reload_config, resolve_program_ui_lang,
    run_from_args, should_retry, should_retry_with, sse_error_body, sse_ping_bytes, start_server,
    start_sse_keepalive_to, switch_config, truncate, truncate_str, unix_nanos_now, unix_secs_now,
    wrap_counting_byte_stream, write_sse_error_to, write_sse_ping_to, write_sse_upstream_error_to,
    AppState, AppStateOptions, CliFlags, ClientWatchStream, FlightFinalizer, ForwardCollectResult,
    ForwardOpts, ForwardProcessor, SearchGuardUsage, SearchGuardWriter, ServerGuard, ServerHandle,
    StreamLineReader, TrayColor, TrayMenuItemSpec, TrayMenuSpec, TrayPollSnapshot, TrayState,
    UpstreamClient, UpstreamError, UpstreamResponse, COUNT_TOKENS_PATH, MAX_BODY,
};

pub use p429_config::{
    classifier_convert_off2low, classifier_thinking_mode_for, effective_search_guard, load_config,
    match_model, match_route_rule, parse_config, salvage_config, ClassifierCC, ClassifierCodex,
    ClassifierGrok, ClassifierNone, ClassifierRoute, ClassifierSource, Config, ConfigPresence,
    ConfigState, EnhanceSearchConfig, FastRoute, LazyApplyConfig, MultimodalRoute, RouteRule,
    SearchRoute, CLASSIFIER_CC, CLASSIFIER_CODEX, CLASSIFIER_GROK, CLASSIFIER_NONE,
};
pub use p429_pipeline::{
    http_plain_error, BufferSink, ByteSink, ByteStream, DownMsg, FlightTap, N2LMode, NextHandler,
    ProxyError, ProxyRequest, ProxyResponse, RequestMeta, ResponseControl, SearchReplayCtx,
    SharedFut, TranslatedKind, WriterKind, DEFAULT_LOCAL_ADDR, N2L_NONE, N2L_STEALTH, N2L_TRY_ON,
    TRANSLATED_CHAT, TRANSLATED_RESPONSES, TRANSLATED_RESPONSES_RAW,
};
pub use p429_recorder::{
    cache_hit_rate, classify_cache_observation, compact_result, conv_key_of, find_req_body,
    fmt_first_byte, fmt_ms, fmt_tokens, fmt_tps, human_bytes, human_num, is_empty_args_json,
    is_empty_args_json_bytes, mark_client_gone, obs_key_of, parse_non_stream_usage,
    parse_responses_stream_stats, parse_responses_stream_stats_opt, parse_responses_tool_done,
    parse_responses_tool_name, parse_responses_tool_start, parse_sse_stats, parse_sse_stats_opt,
    parse_tool_args_delta, parse_tool_block_stop, parse_tool_call_name, parse_tool_call_start,
    rollback_usage_stats, stage_color, FinishedFlight, Flight, FlightInner, FlightSnapshot,
    HeatMap, HeatSlot, LiveStats, LiveStatsSnapshot, OpenToolCall, RecorderState, StatsInner,
    ToolCallStart, UsageAccumulator, HEAT_SLOTS, MAX_LOG_BUF, OBS_ALIVE, OBS_DEAD, OBS_NONE,
    ROUTE_CLASSIFIER, ROUTE_FAST, ROUTE_MULTIMODAL, ROUTE_PASSTHROUGH, ROUTE_PATTERN, ROUTE_SEARCH,
    STAGE_ATTEMPT, STAGE_FORWARD, STAGE_REQUEST, STAGE_ROUTE,
};

pub use std::collections::{BTreeMap, HashMap};
pub use std::net::SocketAddr;
pub use std::path::{Path, PathBuf};
pub use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicUsize, Ordering};
pub use std::sync::Arc;
pub use std::time::{Duration, Instant, SystemTime};

pub use bytes::Bytes;
pub use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
pub use parking_lot::Mutex;
pub use serde_json::{json, Map as JsonMap, Value};
pub use tokio_util::sync::CancellationToken;

pub use p429_testkit::TempConfigDir;

/// Exact Go `main_test.go` `resetStats` (`main_test.go:53-91`), scoped to one `AppState`:
/// resets all `Stats` fields and sample buffers (`sample_cap = 0`), active flight map and `NextID`,
/// log ring lines, and `finished` + lineage archive + cache observations.
/// Unlike `RecorderState::reset_all_for_test`, this leaves `finished` cap, `full_store` flag, and
/// `heat` slots/file untouched (just like Go `resetStats`).
pub fn reset_stats(app: &AppState) {
    app.recorder.stats.zero_all_for_test();
    app.recorder.flights.clear_and_reset_ids();
    app.recorder.logs.clear();
    app.recorder.finished.clear_stats_data();
}

#[derive(Clone, Debug)]
pub struct RigOptions {
    pub cfg: Option<Config>,
    pub config_json: Option<String>,
    pub upstream_base: Option<String>,
    pub header_timeout: Option<Duration>,
    pub rng_seed: Option<u64>,
    pub version: Option<String>,
    pub no_tray: bool,
    /// Default `Some("en")` for deterministic English `tray_tip` / labels; use `Some("zh")` or `None`
    /// (`None` falls back to platform detector, pinned to `"en"` in default rigs).
    pub ui_lang: Option<String>,
    pub degraded_reason: Option<String>,
}

impl Default for RigOptions {
    fn default() -> Self {
        Self {
            cfg: None,
            config_json: None,
            upstream_base: None,
            header_timeout: None,
            rng_seed: Some(1),
            version: None,
            no_tray: true,
            ui_lang: Some("en".to_string()),
            degraded_reason: None,
        }
    }
}

pub type ProxyRigOptions = RigOptions;

pub struct ProxyRigBuilder {
    pub options: RigOptions,
    config_overrides: Vec<Box<dyn Fn(&mut Config) + Send>>,
}

impl Default for ProxyRigBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl ProxyRigBuilder {
    pub fn new() -> Self {
        Self {
            options: RigOptions::default(),
            config_overrides: Vec::new(),
        }
    }

    pub fn options(mut self, options: RigOptions) -> Self {
        self.options = options;
        self
    }

    pub fn config(mut self, cfg: Config) -> Self {
        self.options.cfg = Some(cfg);
        self.options.config_json = None;
        self
    }

    pub fn config_json(mut self, json: &str) -> Self {
        self.options.config_json = Some(json.to_string());
        self.options.cfg = None;
        self
    }

    pub fn upstream(mut self, upstream_base: &str) -> Self {
        self.options.upstream_base = Some(upstream_base.to_string());
        self
    }

    pub fn header_timeout(mut self, d: Duration) -> Self {
        self.options.header_timeout = Some(d);
        self
    }

    pub fn no_header_timeout(mut self) -> Self {
        self.options.header_timeout = Some(Duration::ZERO);
        self
    }

    pub fn rng_seed(mut self, seed: u64) -> Self {
        self.options.rng_seed = Some(seed);
        self
    }

    pub fn version(mut self, v: &str) -> Self {
        self.options.version = Some(v.to_string());
        self
    }

    pub fn no_tray(mut self, no_tray: bool) -> Self {
        self.options.no_tray = no_tray;
        self
    }

    pub fn ui_lang(mut self, lang: &str) -> Self {
        self.options.ui_lang = if lang.is_empty() {
            None
        } else {
            Some(lang.to_string())
        };
        self
    }

    pub fn degraded_reason(mut self, reason: &str) -> Self {
        self.options.degraded_reason = Some(reason.to_string());
        self
    }

    pub fn modify_config<F>(mut self, f: F) -> Self
    where
        F: Fn(&mut Config) + Send + 'static,
    {
        self.config_overrides.push(Box::new(f));
        self
    }

    pub fn build(self) -> ProxyRig {
        let initial_json_for_file: Option<String> = self.options.config_json.clone();
        let mut cfg = if let Some(j) = &self.options.config_json {
            match p429_config::parse_config(j.as_bytes()) {
                Ok((c, _warns)) => c,
                Err(e) => panic!("ProxyRig config_json parse failed: {e}\njson: {j}"),
            }
        } else if let Some(c) = self.options.cfg.clone() {
            c
        } else {
            Config::default()
        };

        if let Some(up) = &self.options.upstream_base {
            cfg.upstream = up.clone();
        }
        for f in &self.config_overrides {
            f(&mut cfg);
        }

        let raw_json_for_temp = match initial_json_for_file {
            Some(j) => j,
            None => serde_json::to_string_pretty(&cfg).expect("serialize rig config"),
        };
        let temp = TempConfigDir::new(&raw_json_for_temp);

        let platform = Arc::new(p429_platform::PlatformState::with_lang_detector(|| {
            "en".to_string()
        }));

        let app_opts = AppStateOptions {
            rng_seed: self.options.rng_seed,
            platform: Some(platform),
            version: self.options.version.clone(),
            degraded_reason: self.options.degraded_reason.clone(),
            ..Default::default()
        };

        let app = AppState::new_with_options(
            cfg,
            temp.config_path.clone(),
            self.options.no_tray,
            self.options.header_timeout,
            app_opts,
        );
        app.recorder
            .heat
            .set_file_path(Some(temp.heat_file.clone()));
        let lang = self.options.ui_lang.as_deref().unwrap_or("");
        app.platform.apply_ui_lang(lang);

        ProxyRig { app, temp }
    }
}

pub struct ProxyRig {
    pub app: Arc<AppState>,
    pub temp: TempConfigDir,
}

impl ProxyRig {
    pub fn new() -> Self {
        Self::builder().build()
    }

    pub fn new_with_config(json: &str) -> Self {
        Self::builder().config_json(json).build()
    }

    pub fn new_with_json(json: &str) -> Self {
        Self::new_with_config(json)
    }

    pub fn new_with_cfg(cfg: Config) -> Self {
        Self::builder().config(cfg).build()
    }

    pub fn builder() -> ProxyRigBuilder {
        ProxyRigBuilder::new()
    }

    pub fn with_options(options: RigOptions) -> Self {
        ProxyRigBuilder::new().options(options).build()
    }

    pub fn config_path(&self) -> &Path {
        &self.temp.config_path
    }

    pub fn config_state(&self) -> &Arc<ConfigState> {
        &self.app.config
    }

    pub fn current_config(&self) -> Config {
        self.app
            .config
            .current()
            .map(|c| (*c).clone())
            .unwrap_or_default()
    }

    /// Go `config.Store(cfg)` in-memory equivalent on this rig (does not write `config.json`).
    pub fn store_config(&self, cfg: Config) {
        self.app.config.store(cfg);
    }

    pub fn set_config(&self, cfg: Config) {
        self.store_config(cfg);
    }

    pub fn store_config_json(&self, json: &str) {
        let (cfg, _warns) = p429_config::parse_config(json.as_bytes())
            .unwrap_or_else(|e| panic!("store_config_json parse error: {e}"));
        self.app.config.store(cfg);
    }

    pub fn write_config_json(&self, json: &str) {
        self.temp.write_config(json);
    }

    pub fn set_config_json(&self, json: &str) {
        self.temp.write_config(json);
        self.store_config_json(json);
    }

    pub fn reload(&self) -> Result<(), String> {
        reload_config(&self.app)
    }

    pub fn switch_to(&self, path: impl AsRef<Path>) -> Result<(), String> {
        switch_config(&self.app, path)
    }

    pub fn reset_stats(&self) {
        reset_stats(&self.app);
    }

    pub fn recorder(&self) -> &Arc<RecorderState> {
        &self.app.recorder
    }

    pub fn platform(&self) -> &Arc<p429_platform::PlatformState> {
        &self.app.platform
    }

    pub fn translate(&self) -> &Arc<p429_translate::TranslateState> {
        &self.app.translate
    }

    pub fn finished(&self) -> Vec<FinishedFlight> {
        self.app.recorder.finished.snapshot()
    }

    pub fn active_flights(&self) -> Vec<Arc<Flight>> {
        self.app.recorder.flights.snapshot()
    }

    pub fn logs(&self) -> Vec<String> {
        self.app.recorder.logs.snapshot_all()
    }

    pub async fn recent_json(&self) -> String {
        recent_flights_json(&self.app).await
    }

    pub async fn clear_tray_cfg_channel(&self) {
        while self.app.tray.try_recv_cfg().await.is_some() {}
    }

    pub async fn clear_tray_kick_channel(&self) {
        while self.app.tray.try_recv_kick().await.is_some() {}
    }
}

impl Drop for ProxyRig {
    fn drop(&mut self) {
        self.app.cancel.cancel();
        self.app.translate.shutdown_responses_server();
        self.app.recorder.stats.set_on_change(None);
    }
}

#[derive(Clone, Debug, Default)]
pub struct RespOut {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl RespOut {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn body_str(&self) -> String {
        self.text()
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("RespOut.json failed ({e}): {}", self.text()))
    }

    pub fn try_json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }
}

impl From<(u16, HeaderMap, Vec<u8>)> for RespOut {
    fn from((status, headers, body): (u16, HeaderMap, Vec<u8>)) -> Self {
        Self {
            status,
            headers,
            body,
        }
    }
}

pub fn method_from_str(method: &str) -> Method {
    Method::from_bytes(method.as_bytes()).unwrap_or(Method::POST)
}

pub fn make_req(
    method: &str,
    path_and_query: &str,
    headers: &[(&str, &str)],
    body: impl Into<Bytes>,
) -> ProxyRequest {
    make_req_remote(method, path_and_query, headers, body, DEFAULT_LOCAL_ADDR)
}

pub fn make_req_remote(
    method: &str,
    path_and_query: &str,
    headers: &[(&str, &str)],
    body: impl Into<Bytes>,
    remote_addr: &str,
) -> ProxyRequest {
    let mut req = ProxyRequest::new(method_from_str(method), path_and_query, body);
    req.remote_addr = remote_addr.to_string();
    for (k, v) in headers {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            req.headers.insert(name, val);
        }
    }
    req
}

pub async fn collect_proxy_response(resp: ProxyResponse) -> (u16, HeaderMap, Vec<u8>) {
    use futures::StreamExt;
    let status = resp.status.as_u16();
    let headers = resp.headers.clone();
    let mut stream = resp.body;
    let mut buf = Vec::new();
    while let Some(item) = stream.next().await {
        match item {
            Ok(chunk) => {
                buf.extend_from_slice(&chunk);
                if buf.len() > MAX_BODY {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    (status, headers, buf)
}

pub async fn collect_proxy_resp_out(resp: ProxyResponse) -> RespOut {
    RespOut::from(collect_proxy_response(resp).await)
}

pub async fn call_next_in_process(next: &NextHandler, mut req: ProxyRequest) -> RespOut {
    if req.remote_addr.is_empty() {
        req.remote_addr = DEFAULT_LOCAL_ADDR.to_string();
    }
    match next(req).await {
        Ok(r) => collect_proxy_resp_out(r).await,
        Err(e) => {
            let mut headers = HeaderMap::new();
            headers.insert(
                "content-type",
                HeaderValue::from_static("text/plain; charset=utf-8"),
            );
            RespOut {
                status: 502,
                headers,
                body: e.to_string().into_bytes(),
            }
        }
    }
}

/// Full Go `handler` entry (outer 3 guards: non-local 403, HEAD 200, `/favicon.ico` 204) in-process.
pub async fn call_main_handler(app: &Arc<AppState>, req: ProxyRequest) -> RespOut {
    call_next_in_process(&main_next_handler(app), req).await
}

pub async fn call_handler_in_process(
    app: &Arc<AppState>,
    method: &str,
    path_and_query: &str,
    headers: &[(&str, &str)],
    body: impl Into<Bytes>,
    remote_addr: &str,
) -> RespOut {
    let req = make_req_remote(method, path_and_query, headers, body, remote_addr);
    call_main_handler(app, req).await
}

pub async fn call_handler(
    app: &Arc<AppState>,
    method: &str,
    path_and_query: &str,
    body: impl Into<Bytes>,
) -> RespOut {
    call_handler_in_process(app, method, path_and_query, &[], body, DEFAULT_LOCAL_ADDR).await
}

pub async fn call_handler_json(
    app: &Arc<AppState>,
    method: &str,
    path_and_query: &str,
    json_body: &str,
) -> RespOut {
    call_handler_in_process(
        app,
        method,
        path_and_query,
        &[("Content-Type", "application/json")],
        json_body.as_bytes().to_vec(),
        DEFAULT_LOCAL_ADDR,
    )
    .await
}

/// Direct `main_pipeline` (no outer guards); returns full `ProxyResponse` stream so tests can attach
/// `meta.ctrl`/`meta.n2l`/`meta.translated`/`meta.search_replay` and inspect `ResponseControl`.
pub async fn call_main_pipeline(
    app: &Arc<AppState>,
    req: ProxyRequest,
) -> Result<ProxyResponse, ProxyError> {
    main_pipeline(app.clone(), req).await
}

pub async fn call_main_pipeline_out(app: &Arc<AppState>, req: ProxyRequest) -> RespOut {
    let is_responses =
        req.uri.path().contains("responses") && !req.uri.path().contains("alpha/search");
    match call_main_pipeline(app, req).await {
        Ok(r) => collect_proxy_resp_out(r).await,
        Err(_) => {
            let resp = if is_responses {
                p429_pipeline::write_responses_error(502, "api_error", "Internal server error")
            } else {
                let mut headers = http::HeaderMap::new();
                headers.insert(
                    http::header::CONTENT_TYPE,
                    http::HeaderValue::from_static("application/json"),
                );
                ProxyResponse::from_parts(
                    502,
                    headers,
                    b"{\"type\":\"error\",\"error\":{\"type\":\"api_error\",\"message\":\"Internal server error\"}}"
                        .to_vec(),
                )
            };
            collect_proxy_resp_out(resp).await
        }
    }
}

pub async fn call_responses_in_process(
    app: &Arc<AppState>,
    method: &str,
    path_and_query: &str,
    body: &str,
) -> RespOut {
    let next = p429_translate::responses_handler(app.translate.clone(), main_next_handler(app));
    let req = make_req(
        method,
        path_and_query,
        &[("Content-Type", "application/json")],
        body.as_bytes().to_vec(),
    );
    call_next_in_process(&next, req).await
}

pub async fn call_chat_in_process(
    app: &Arc<AppState>,
    method: &str,
    path_and_query: &str,
    body: &str,
) -> RespOut {
    let next =
        p429_translate::chat_completions_handler(app.translate.clone(), main_next_handler(app));
    let req = make_req(
        method,
        path_and_query,
        &[("Content-Type", "application/json")],
        body.as_bytes().to_vec(),
    );
    call_next_in_process(&next, req).await
}

pub async fn call_alpha_in_process(
    app: &Arc<AppState>,
    method: &str,
    path_and_query: &str,
    body: &str,
) -> RespOut {
    let next = p429_translate::alpha_search_handler(app.translate.clone(), main_next_handler(app));
    let req = make_req(
        method,
        path_and_query,
        &[("Content-Type", "application/json")],
        body.as_bytes().to_vec(),
    );
    call_next_in_process(&next, req).await
}

/// Bare `reqwest` client for test -> local test server calls: `.no_proxy()`, follows up to 10 redirects
/// (Go `http.DefaultClient` policy), no total timeout so SSE streams run freely.
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::limited(10))
        .pool_idle_timeout(Duration::from_secs(90))
        .build()
        .expect("build test http client")
}

/// Live `reqwest::Response` for incremental reading (`resp.chunk().await`) and early-drop tests.
pub async fn http_send(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> reqwest::Response {
    let client = http_client();
    let m = method_from_str(method);
    let mut rb = client.request(m, url);
    for (k, v) in headers {
        rb = rb.header(*k, *v);
    }
    if !body.is_empty() || matches!(method, "POST" | "PUT" | "PATCH") {
        rb = rb.body(body.to_vec());
    }
    tokio::time::timeout(Duration::from_secs(30), rb.send())
        .await
        .expect("http_send timed out after 30s")
        .expect("http_send failed")
}

pub async fn http_client_call(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> RespOut {
    let mut resp = http_send(method, url, headers, body).await;
    let status = resp.status().as_u16();
    let headers_out = resp.headers().clone();
    let mut buf = Vec::new();
    while let Ok(Ok(Some(chunk))) =
        tokio::time::timeout(Duration::from_secs(30), resp.chunk()).await
    {
        buf.extend_from_slice(&chunk);
        if buf.len() > MAX_BODY {
            break;
        }
    }
    RespOut {
        status,
        headers: headers_out,
        body: buf,
    }
}

pub async fn http_post_json(url: &str, body: &str) -> RespOut {
    http_client_call(
        "POST",
        url,
        &[("Content-Type", "application/json")],
        body.as_bytes(),
    )
    .await
}

pub async fn call_logview_router(
    app: &Arc<AppState>,
    method: &str,
    path_and_query: &str,
    headers: &[(&str, &str)],
    body: &str,
    remote_addr: &str,
) -> RespOut {
    use tower::ServiceExt;
    let addr: SocketAddr = remote_addr
        .parse()
        .unwrap_or_else(|_| "127.0.0.1:12345".parse().unwrap());
    let mut builder = axum::extract::Request::builder()
        .method(method_from_str(method))
        .uri(path_and_query);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let mut req = builder
        .body(axum::body::Body::from(body.to_string()))
        .expect("build axum logview request");
    req.extensions_mut()
        .insert(axum::extract::ConnectInfo(addr));
    let router = p429_logview::router(app.logview.clone());
    let resp = router.oneshot(req).await.expect("logview router oneshot");
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), MAX_BODY)
        .await
        .unwrap_or_default();
    RespOut {
        status,
        headers,
        body: bytes.to_vec(),
    }
}

pub async fn recent_flights_json(app: &Arc<AppState>) -> String {
    let req = make_req_remote(
        "GET",
        p429_logview::RECENT_FLIGHTS_PATH,
        &[],
        Bytes::new(),
        "127.0.0.1:1",
    );
    let resp = p429_logview::handle_recent_flights(&app.logview, req).await;
    let (_st, _h, body) = collect_proxy_response(resp).await;
    String::from_utf8_lossy(&body).into_owned()
}

pub async fn poll_recent_flights_until<F>(app: &Arc<AppState>, pred: F, max_iters: usize) -> String
where
    F: Fn(&str) -> bool,
{
    let mut last = recent_flights_json(app).await;
    if !pred(&last) {
        for _ in 0..max_iters {
            tokio::time::sleep(Duration::from_millis(20)).await;
            last = recent_flights_json(app).await;
            if pred(&last) {
                break;
            }
        }
    }
    last
}

pub async fn wait_until<F, Fut>(max_wait: Duration, pred: F) -> bool
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let start = tokio::time::Instant::now();
    loop {
        if pred().await {
            return true;
        }
        if start.elapsed() >= max_wait {
            return pred().await;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub fn parse_sse_stats_go(
    stats: &LiveStats,
    line: &[u8],
    last_output: &mut i64,
    last_input: &mut i64,
    last_cr: &mut i64,
    last_cc: &mut i64,
    saw: &mut bool,
) {
    p429_recorder::parse_sse_stats_opt(
        stats,
        line,
        last_output,
        last_input,
        last_cr,
        last_cc,
        Some(saw),
    );
}

pub fn parse_responses_stream_stats_go(
    stats: &LiveStats,
    line: &[u8],
    last_output: &mut i64,
    last_input: &mut i64,
    last_cr: &mut i64,
    last_cc: &mut i64,
    saw: &mut bool,
) {
    p429_recorder::parse_responses_stream_stats_opt(
        stats,
        line,
        last_output,
        last_input,
        last_cr,
        last_cc,
        Some(saw),
    );
}

pub fn parse_non_stream_usage_go(content: &[u8]) -> (i64, i64, i64, i64, bool) {
    match p429_recorder::parse_non_stream_usage(content) {
        Some((i, cr, cc, o)) => (i, cr, cc, o, true),
        None => (0, 0, 0, 0, false),
    }
}

pub fn parse_tool_call_start_go(line: &[u8]) -> (ToolCallStart, bool) {
    match p429_recorder::parse_tool_call_start(line) {
        Some(ts) => (ts, true),
        None => (
            ToolCallStart {
                index: 0,
                name: String::new(),
                input: Vec::new(),
            },
            false,
        ),
    }
}

pub fn parse_tool_args_delta_go(line: &[u8]) -> (i64, String, bool) {
    match p429_recorder::parse_tool_args_delta(line) {
        Some((i, s)) => (i, s, true),
        None => (0, String::new(), false),
    }
}

pub fn parse_tool_block_stop_go(line: &[u8]) -> (i64, bool) {
    match p429_recorder::parse_tool_block_stop(line) {
        Some(i) => (i, true),
        None => (0, false),
    }
}

pub fn parse_responses_tool_start_go(line: &[u8]) -> (String, String, bool) {
    match p429_recorder::parse_responses_tool_start(line) {
        Some((id, n)) => (id, n, true),
        None => (String::new(), String::new(), false),
    }
}

pub fn parse_responses_tool_done_go(line: &[u8]) -> (String, bool, bool) {
    match p429_recorder::parse_responses_tool_done(line) {
        Some((id, empty)) => (id, empty, true),
        None => (String::new(), false, false),
    }
}

#[allow(non_snake_case)]
pub fn ParseSSEStats(
    stats: &LiveStats,
    line: &[u8],
    last_output: &mut i64,
    last_input: &mut i64,
    last_cr: &mut i64,
    last_cc: &mut i64,
    saw: &mut bool,
) {
    parse_sse_stats_go(stats, line, last_output, last_input, last_cr, last_cc, saw);
}

#[allow(non_snake_case)]
pub fn ParseResponsesStreamStats(
    stats: &LiveStats,
    line: &[u8],
    last_output: &mut i64,
    last_input: &mut i64,
    last_cr: &mut i64,
    last_cc: &mut i64,
    saw: &mut bool,
) {
    parse_responses_stream_stats_go(stats, line, last_output, last_input, last_cr, last_cc, saw);
}

#[allow(non_snake_case)]
pub fn ParseNonStreamUsage(content: &[u8]) -> (i64, i64, i64, i64, bool) {
    parse_non_stream_usage_go(content)
}
