//! Main request handler, routing, retry loop, and upstream forwarding driver
//! (`internal/proxy/handler.go`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method};
use p429_config::{
    allow_no_think_block4_anthropic, classifier_convert_off2low, classifier_thinking_mode_for,
    effective_convert_off2low, effective_direct_search_settings,
    effective_fallback_search_settings, effective_route_no_search, effective_route_text_only,
    effective_route_thinking, effective_search_guard, is_reserved_route_pattern, match_model,
    match_route_rule, model_max_output_token, model_response_api_url, resolve_search_behavior,
    ClassifierSource, Config, DEFAULT_MAX_OUTPUT_TOKEN,
};
use p429_jsonutil::set_top_level_json_value;
use p429_pipeline::{
    http_plain_error, DownMsg, N2LMode, NextHandler, ProxyError, ProxyRequest, ProxyResponse,
    RequestMeta, SharedFut,
};
use p429_recorder::{human_bytes, Flight, LiveStats, RecorderState, STAGE_ATTEMPT, STAGE_ROUTE};
use p429_recorder::{ROUTE_CLASSIFIER, ROUTE_FAST, ROUTE_MULTIMODAL, ROUTE_PATTERN, ROUTE_SEARCH};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::forward::{
    compute_backoff_ns, compute_backoff_ra, copy_headers, duration_from_signed_ns, first_line,
    head_has_error, keepalive_headers, peek_error_head_cancellable, peek_head_cancellable,
    read_line_cancellable, should_retry_with, sleep_with_ping, sse_ping_bytes, unix_nanos_now,
    ForwardOpts, ForwardProcessor, StreamLineReader,
};
use crate::main_state::{AppState, MAX_BODY};
use crate::request::{
    contains_subslice, count_classifier_rewrite_counters, detect_classifier,
    disable_thinking_in_body, echo_max_output_tokens_in_json_object,
    echo_max_output_tokens_in_sse_line, extract_conv_id, extract_model, extract_think_mode,
    force_adaptive_effort, force_responses_reasoning_effort, force_stream_true, get_bool_field,
    has_image, has_search_subagent_marker, has_web_search, inject_after_marker,
    inject_summary_into_responses_body, is_compaction_request_for_body, is_deepseek_harness_ua,
    is_legacy_title_refresh_request, is_standalone_search_request, is_title_refresh_request,
    lift_anthropic_max_tokens_target, log_request_detail,
    maybe_rewrite_classifier_with_client_effort, next_anthropic_max_tokens_fallback,
    next_anthropic_thinking_budget_fallback, next_responses_reasoning_fallback_mode,
    reconcile_thinking_budget_with_max_tokens_mode, responses_api_path, responses_reasoning_label,
    restore_reasoning_in_json_object, restore_reasoning_in_sse_line, restore_title_tools,
    rewrite_search_thinking, search_marker_query, set_responses_reasoning_effort_strip_sampling,
    strip_responses_max_output_tokens, summary_level_config, top_chat_max_tokens_value,
    top_max_output_tokens_value, top_max_tokens_value, top_reasoning_value,
};
use crate::search_guard::SEARCH_GUARD_FIXED_TEXT;

pub use crate::forward::COUNT_TOKENS_PATH;

pub struct FlightFinalizer {
    app: Arc<AppState>,
    pub f: Arc<Flight>,
    client_ctx: CancellationToken,
    meta_cancel: CancellationToken,
    done_token: CancellationToken,
    up_cancel: CancellationToken,
    finished: AtomicBool,
}

impl FlightFinalizer {
    pub fn finish_now(&self) {
        if self.finished.swap(true, Ordering::SeqCst) {
            return;
        }
        let client_cancelled = self.client_ctx.is_cancelled() || self.meta_cancel.is_cancelled();
        p429_recorder::mark_client_gone(&self.f, client_cancelled);
        self.app.recorder.finalize_flight(&self.f);
        self.done_token.cancel();
        self.up_cancel.cancel();
        self.client_ctx.cancel();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let app_w: Weak<AppState> = Arc::downgrade(&self.app);
            let f_c = self.f.clone();
            handle.spawn(async move {
                for ms in [20u64, 80, 200] {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                    if let Some(app) = app_w.upgrade() {
                        app.recorder.refresh_archived_down(&f_c);
                    } else {
                        break;
                    }
                }
            });
        }
    }
}

impl Drop for FlightFinalizer {
    fn drop(&mut self) {
        self.finish_now();
    }
}

pub struct ClientWatchStream {
    inner: p429_pipeline::ByteStream,
    client_ctx: CancellationToken,
    done_token: CancellationToken,
}

impl futures::Stream for ClientWatchStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

impl Drop for ClientWatchStream {
    fn drop(&mut self) {
        if !self.done_token.is_cancelled() {
            self.client_ctx.cancel();
        }
    }
}

pub fn main_router(app: Arc<AppState>) -> axum::Router<()> {
    let lv: axum::Router<()> = p429_logview::router(app.logview.clone());
    let core: axum::Router<Arc<AppState>> = axum::Router::new().fallback(proxy_entry);
    core.merge(lv.with_state(())).with_state(app)
}

pub async fn proxy_entry(
    axum::extract::State(app): axum::extract::State<Arc<AppState>>,
    req: axum::extract::Request,
) -> axum::response::Response {
    let remote_addr = p429_pipeline::peer_addr_from_extensions(req.extensions());
    let req_path = req.uri().path().to_string();
    let is_alpha = req_path.contains("alpha/search");
    let is_responses_api = req_path.contains("responses") && !is_alpha;
    match ProxyRequest::from_axum(req, remote_addr, RequestMeta::default(), MAX_BODY).await {
        Ok(preq) => match (main_next_handler(&app))(preq).await {
            Ok(resp) => resp.into_axum(),
            Err(e) => {
                app.recorder
                    .log_line(&format!("[error] proxy entry error: {e}"));
                native_api_json_error(502, is_responses_api, "api_error", "Internal server error")
                    .into_axum()
            }
        },
        Err(e) => {
            if is_alpha {
                return http_plain_error(400, "failed to read request body").into_axum();
            }
            let es = e.to_string().to_ascii_lowercase();
            let too_large =
                es.contains("length limit") || es.contains("too large") || es.contains("413");
            let (status, typ, msg) = if too_large {
                (413, "request_too_large", "request body too large")
            } else {
                (400, "invalid_request_error", "failed to read request body")
            };
            native_api_json_error(status, is_responses_api, typ, msg).into_axum()
        }
    }
}

pub fn main_next_handler(app: &Arc<AppState>) -> NextHandler {
    let app = app.clone();
    Arc::new(move |req: ProxyRequest| {
        let app = app.clone();
        let fut: SharedFut<Result<ProxyResponse, ProxyError>> = Box::pin(async move {
            if !p429_platform::is_local_remote(&req.remote_addr) {
                return Ok(http_plain_error(403, "forbidden (local only)"));
            }
            if req.method == Method::HEAD {
                return Ok(ProxyResponse::empty(200));
            }
            if req.path() == "/favicon.ico" {
                return Ok(ProxyResponse::empty(204));
            }
            main_pipeline(app, req).await
        });
        fut
    })
}

struct DriverParams {
    app: Arc<AppState>,
    cfg: Arc<Config>,
    method: Method,
    path: String,
    raw_query: Option<String>,
    client_headers: HeaderMap,
    upstream: String,
    auth_token: String,
    fast_route_hit: bool,
    body: Vec<u8>,
    orig_client_reasoning: Option<Vec<u8>>,
    pin_effort: String,
    orig_anthropic_max_tokens: Option<i64>,
    lifted_anthropic_max_tokens: bool,
    responses_echo_max_output_tokens: Option<i64>,
    client_stream_requested: bool,
    down_body: Option<Vec<u8>>,
    convert_to_stream: bool,
    n2l_mode: N2LMode,
    ctrl: Option<Arc<p429_pipeline::ResponseControl>>,
    downstream_tapped: bool,
    f: Arc<Flight>,
    finalizer: FlightFinalizer,
    client_ctx: CancellationToken,
    up_cancel: CancellationToken,
    tx: mpsc::Sender<DownMsg>,
}

async fn send_chunk(tx: &mpsc::Sender<DownMsg>, data: &[u8]) {
    if !data.is_empty() {
        let _ = tx.send(DownMsg::Chunk(Bytes::from(data.to_vec()))).await;
    }
}

async fn send_native_json_error(
    tx: &mpsc::Sender<DownMsg>,
    f: &Flight,
    status: u16,
    typ: &str,
    msg: &str,
    gave_up: bool,
    head_sent: &mut bool,
) {
    send_native_json_error_with_raw(tx, f, status, typ, msg, gave_up, head_sent, &[], &[]).await;
}

#[allow(clippy::too_many_arguments)]
async fn send_native_json_error_with_raw(
    tx: &mpsc::Sender<DownMsg>,
    f: &Flight,
    status: u16,
    typ: &str,
    msg: &str,
    gave_up: bool,
    head_sent: &mut bool,
    raw_err: &[u8],
    extra_slugs: &[&str],
) {
    let (orig_model, target_model, upstream_model) = f.with_inner(|i| {
        (
            i.orig_model.clone(),
            i.target_model.clone(),
            i.upstream_model.clone(),
        )
    });
    let det = if raw_err.is_empty() {
        None
    } else {
        extract_error_detail_from(raw_err)
    };
    let norm_for_msg = match &det {
        Some(d) => anthropic_type_for_detail(d, typ),
        None => p429_translate::normalize_anthropic_error_type(typ, ""),
    };
    let eff_msg = if !msg.is_empty() {
        msg
    } else {
        det.as_ref().map(|d| d.message.as_str()).unwrap_or("")
    };
    let eff_msg = if eff_msg.trim().is_empty() {
        neutral_error_message(&norm_for_msg)
    } else {
        eff_msg
    };
    let mut slug_strings: Vec<String> = Vec::new();
    for s in [target_model.as_str(), upstream_model.as_str()] {
        if !s.is_empty() {
            slug_strings.push(s.to_string());
        }
    }
    slug_strings.extend(body_model_slugs(raw_err));
    for s in extra_slugs {
        if !s.is_empty() {
            slug_strings.push((*s).to_string());
        }
    }
    let all_slug_refs = dedup_slug_refs(&slug_strings, &orig_model);
    let base_clean = crate::request::sanitize_error_model_message(
        eff_msg,
        &orig_model,
        &target_model,
        &upstream_model,
    );
    let extra_only: Vec<&str> = all_slug_refs
        .into_iter()
        .filter(|s| *s != target_model.as_str() && *s != upstream_model.as_str())
        .collect();
    let clean_msg = if extra_only.is_empty() {
        base_clean
    } else {
        crate::request::replace_model_slugs_in_text(&base_clean, &extra_only, &orig_model)
    };
    let msg = clean_msg.as_str();
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let body = if f.responses_raw() {
        let (code, http_typ, param_val) = if let Some(d) = &det {
            let fallback_code = match norm_for_msg.as_str() {
                "rate_limit_error" => "rate_limit_exceeded",
                "invalid_request_error"
                | "authentication_error"
                | "permission_error"
                | "not_found_error"
                | "request_too_large" => "invalid_request_error",
                _ => "server_error",
            };
            let code = if !d.code.is_empty() {
                d.code.clone()
            } else {
                fallback_code.to_string()
            };
            let http_typ = if !d.raw_type.is_empty() && d.raw_type != "error" {
                d.raw_type.clone()
            } else if norm_for_msg == "rate_limit_error"
                || matches!(
                    d.code.as_str(),
                    "rate_limit_exceeded" | "insufficient_quota" | "rate_limit_error"
                )
            {
                "rate_limit_error".to_string()
            } else {
                match norm_for_msg.as_str() {
                    "authentication_error" => "authentication_error",
                    "permission_error" => "permission_error",
                    "not_found_error" => "not_found_error",
                    "invalid_request_error" | "request_too_large" => "invalid_request_error",
                    _ => "server_error",
                }
                .to_string()
            };
            (
                code,
                http_typ,
                d.param.clone().unwrap_or(serde_json::Value::Null),
            )
        } else {
            let norm = p429_translate::normalize_anthropic_error_type(typ, "");
            let code = match norm.as_str() {
                "rate_limit_error" => "rate_limit_exceeded",
                "invalid_request_error"
                | "authentication_error"
                | "permission_error"
                | "not_found_error"
                | "request_too_large" => "invalid_request_error",
                _ => "server_error",
            }
            .to_string();
            let http_typ = match norm.as_str() {
                "rate_limit_error" => "rate_limit_error",
                "invalid_request_error"
                | "authentication_error"
                | "permission_error"
                | "not_found_error"
                | "request_too_large" => "invalid_request_error",
                _ => "server_error",
            }
            .to_string();
            (code, http_typ, serde_json::Value::Null)
        };
        p429_jsonutil::to_go_json_vec(&serde_json::json!({
            "error": {"code": code, "message": msg, "param": param_val, "type": http_typ}
        }))
    } else {
        let norm = if let Some(d) = &det {
            anthropic_type_for_detail(d, typ)
        } else {
            p429_translate::normalize_anthropic_error_type(typ, "")
        };
        p429_jsonutil::to_go_json_vec(&serde_json::json!({
            "type": "error",
            "error": {"type": norm, "message": msg},
        }))
    };
    if !*head_sent {
        let _ = tx.send(DownMsg::Head(status, headers)).await;
        *head_sent = true;
    }
    f.set_status(status);
    if gave_up {
        f.set_gave_up(true);
    }
    f.append_content(&body);
    f.append_content_down(&body);
    f.bytes.fetch_add(body.len() as i64, Ordering::SeqCst);
    send_chunk(tx, &body).await;
}

fn trim_ascii_bytes(mut b: &[u8]) -> &[u8] {
    while b.first().is_some_and(|c| c.is_ascii_whitespace()) {
        b = &b[1..];
    }
    while b.last().is_some_and(|c| c.is_ascii_whitespace()) {
        b = &b[..b.len() - 1];
    }
    b
}

/// Extracts upstream error detail preferring the last SSE `data:` frame that actually carries an
/// error (so earlier `response.created`/`message_start` frames or prior attempt bytes never shadow
/// the real terminal error), then falling back to parsing `raw` as a whole JSON body.
fn extract_error_detail_from(raw: &[u8]) -> Option<p429_translate::UpstreamErrorDetail> {
    if raw.is_empty() {
        return None;
    }
    for line in raw.split(|&c| c == b'\n').rev() {
        let t = trim_ascii_bytes(line);
        if let Some(rest) = t.strip_prefix(b"data:") {
            if let Some(d) = p429_translate::extract_upstream_error_detail(trim_ascii_bytes(rest)) {
                return Some(d);
            }
        }
    }
    p429_translate::extract_upstream_error_detail(raw)
}

fn body_model_slugs(raw: &[u8]) -> Vec<String> {
    fn push_obj_slugs(o: &serde_json::Map<String, serde_json::Value>, out: &mut Vec<String>) {
        for v in [
            o.get("model"),
            o.get("response").and_then(|r| r.get("model")),
            o.get("message").and_then(|m| m.get("model")),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(s) = v.as_str() {
                if !s.is_empty() && !out.iter().any(|x| x == s) {
                    out.push(s.to_string());
                }
            }
        }
    }

    let mut out = Vec::new();
    if let Ok(serde_json::Value::Object(o)) = serde_json::from_slice::<serde_json::Value>(raw) {
        push_obj_slugs(&o, &mut out);
    }
    for line in raw.split(|&c| c == b'\n') {
        let t = trim_ascii_bytes(line);
        if let Some(rest) = t.strip_prefix(b"data:") {
            if let Some(serde_json::Value::Object(o)) =
                p429_jsonutil::parse_go_value(trim_ascii_bytes(rest))
            {
                push_obj_slugs(&o, &mut out);
            }
        }
    }
    out
}

fn dedup_slug_refs<'a>(slugs: &'a [String], orig_model: &str) -> Vec<&'a str> {
    let mut out: Vec<&'a str> = Vec::new();
    for s in slugs {
        let t = s.trim();
        if t.is_empty() || t == orig_model {
            continue;
        }
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

fn anthropic_type_for_detail(
    d: &p429_translate::UpstreamErrorDetail,
    fallback_typ: &str,
) -> String {
    p429_translate::anthropic_error_type_for_detail(&d.raw_type, &d.code, fallback_typ)
}

fn write_anthropic_json_error_response(status: u16, typ: &str, msg: &str) -> ProxyResponse {
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let norm = p429_translate::normalize_anthropic_error_type(typ, "");
    let body = p429_jsonutil::to_go_json_vec(&serde_json::json!({
        "type": "error",
        "error": {"type": norm, "message": msg},
    }));
    ProxyResponse::from_parts(status, headers, body)
}

fn native_api_json_error(status: u16, responses_raw: bool, typ: &str, msg: &str) -> ProxyResponse {
    if responses_raw {
        p429_pipeline::write_responses_error(status, typ, msg)
    } else {
        write_anthropic_json_error_response(status, typ, msg)
    }
}

/// Neutral native-vocabulary fallback messages when upstream gives no parseable error message:
/// never include internal upstream URLs, reqwest errors, or retry counts ("after retries").
fn neutral_error_message(typ: &str) -> &'static str {
    match typ {
        "rate_limit_error" | "rate_limit_exceeded" => "Rate limit exceeded",
        "invalid_request_error" => "Invalid request",
        "overloaded_error" => "Overloaded",
        _ => "Internal server error",
    }
}

fn default_anthropic_error_type_for_status(status: u16) -> &'static str {
    match status {
        401 => "authentication_error",
        403 => "permission_error",
        404 => "not_found_error",
        413 => "request_too_large",
        429 => "rate_limit_error",
        400..=499 => "invalid_request_error",
        _ => "overloaded_error",
    }
}

fn write_typed_sse_error(
    f: &Flight,
    head: &[u8],
    fallback_status: u16,
    gave_up: bool,
    status_override: Option<u16>,
) -> Vec<u8> {
    let fallback_typ = default_anthropic_error_type_for_status(fallback_status);
    let det = extract_error_detail_from(head);
    let (err_type_for_helper, det_code, raw_msg) = if let Some(d) = &det {
        let ant_typ = anthropic_type_for_detail(d, fallback_typ);
        let msg = if !d.message.is_empty() {
            d.message.clone()
        } else {
            p429_translate::extract_upstream_error(head)
                .map(|(_, m)| m)
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| neutral_error_message(&ant_typ).to_string())
        };
        let err_type = if !d.raw_type.is_empty() && d.raw_type != "error" && f.responses_raw() {
            d.raw_type.clone()
        } else {
            ant_typ
        };
        (err_type, d.code.as_str(), msg)
    } else {
        let (typ, msg) = p429_translate::extract_upstream_error(head).unwrap_or_else(|| {
            (
                fallback_typ.to_string(),
                neutral_error_message(fallback_typ).to_string(),
            )
        });
        (typ, "", msg)
    };
    let msg = if raw_msg.trim().is_empty() {
        neutral_error_message(&err_type_for_helper).to_string()
    } else {
        raw_msg
    };
    let (orig_model, target_model, upstream_model) = f.with_inner(|i| {
        (
            i.orig_model.clone(),
            i.target_model.clone(),
            i.upstream_model.clone(),
        )
    });
    let head_model = crate::request::extract_model(head);
    let mut slug_strings: Vec<String> = vec![target_model, upstream_model, head_model];
    slug_strings.extend(body_model_slugs(head));
    let slug_refs = dedup_slug_refs(&slug_strings, &orig_model);
    let clean_msg = crate::request::replace_model_slugs_in_text(&msg, &slug_refs, &orig_model);
    let data = crate::forward::sse_error_body_with_code_for(
        &err_type_for_helper,
        det_code,
        &clean_msg,
        f.responses_raw(),
        &orig_model,
    );
    f.append_content(&data);
    f.append_content_down(&data);
    if gave_up {
        f.set_gave_up(true);
    }
    if let Some(st) = status_override {
        f.set_status(st);
    }
    data
}

fn reasoning_value_differs(a: Option<&[u8]>, b: Option<&[u8]>) -> bool {
    match (a, b) {
        (None, None) => false,
        (Some(x), Some(y)) => {
            if x == y {
                return false;
            }
            match (
                serde_json::from_slice::<serde_json::Value>(x),
                serde_json::from_slice::<serde_json::Value>(y),
            ) {
                (Ok(vx), Ok(vy)) => vx != vy,
                _ => true,
            }
        }
        _ => true,
    }
}

fn format_water_time(ts: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(ts)
        .format("%m-%d %H:%M:%S")
        .to_string()
}

struct MaxOutputEchoBuf {
    max_out: i64,
    reasoning_restore: Option<Option<Vec<u8>>>,
    strip_reasoning: bool,
    sse: bool,
    pending: Vec<u8>,
    json_buf: Vec<u8>,
}

impl MaxOutputEchoBuf {
    fn new(
        max_out: Option<i64>,
        reasoning_restore: Option<Option<Vec<u8>>>,
        sse: bool,
        strip_reasoning: bool,
    ) -> Option<Self> {
        let mo = max_out.unwrap_or(0);
        if mo <= 0 && reasoning_restore.is_none() && !strip_reasoning {
            return None;
        }
        Some(Self {
            max_out: mo.max(0),
            reasoning_restore,
            strip_reasoning,
            sse,
            pending: Vec::new(),
            json_buf: Vec::new(),
        })
    }

    fn apply_sse_line(&self, line: &[u8]) -> Vec<u8> {
        let mut cur = line.to_vec();
        if self.max_out > 0 {
            cur = echo_max_output_tokens_in_sse_line(&cur, self.max_out);
        }
        if let Some(restore) = &self.reasoning_restore {
            cur = restore_reasoning_in_sse_line(&cur, restore);
        }
        cur
    }

    fn apply_json_bytes(&self, body: &[u8]) -> Vec<u8> {
        let mut cur = if self.strip_reasoning {
            p429_translate::strip_reasoning_in_responses_json(body)
        } else {
            body.to_vec()
        };
        if self.max_out > 0 {
            cur = echo_max_output_tokens_in_json_object(&cur, self.max_out);
        }
        if let Some(restore) = &self.reasoning_restore {
            cur = restore_reasoning_in_json_object(&cur, restore);
        }
        cur
    }

    fn feed(&mut self, chunk: &[u8]) -> Vec<u8> {
        if !self.sse {
            self.json_buf.extend_from_slice(chunk);
            return Vec::new();
        }
        self.pending.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.pending.iter().position(|&c| c == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=pos).collect();
            out.extend_from_slice(&self.apply_sse_line(&line));
        }
        out
    }

    fn finish(&mut self) -> Vec<u8> {
        if !self.sse {
            let body = std::mem::take(&mut self.json_buf);
            return self.apply_json_bytes(&body);
        }
        if self.pending.is_empty() {
            return Vec::new();
        }
        let tail = std::mem::take(&mut self.pending);
        self.apply_sse_line(&tail)
    }
}

fn apply_nonstream_json_echo(
    rebuilt: &[u8],
    f: &Flight,
    _status: u16,
    echo_max_out: Option<i64>,
    reasoning_restore: &Option<Option<Vec<u8>>>,
) -> Vec<u8> {
    if f.responses_raw() {
        let strip_r = f.strip_thinking.load(Ordering::SeqCst);
        let buf = MaxOutputEchoBuf::new(echo_max_out, reasoning_restore.clone(), false, strip_r)
            .unwrap_or_else(|| MaxOutputEchoBuf {
                max_out: 0,
                reasoning_restore: None,
                strip_reasoning: strip_r,
                sse: false,
                pending: Vec::new(),
                json_buf: Vec::new(),
            });
        buf.apply_json_bytes(rebuilt)
    } else {
        match echo_max_out {
            Some(mot) => echo_max_output_tokens_in_json_object(rebuilt, mot),
            None => rebuilt.to_vec(),
        }
    }
}

fn sse_frame(name: &str, payload: &serde_json::Value) -> Vec<u8> {
    let data = p429_jsonutil::to_go_json_vec(payload);
    let mut out = Vec::with_capacity(name.len() + data.len() + 16);
    out.extend_from_slice(b"event: ");
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(b"\ndata: ");
    out.extend_from_slice(&data);
    out.extend_from_slice(b"\n\n");
    out
}

/// After SSE keepalive has already committed `200 text/event-stream` to a native client, a later
/// attempt may still answer with plain JSON. Convert that JSON into well-formed native SSE events
/// (preserving real usage, real stop reason/status, client model write-back, and reasoning/max_tokens
/// echoes) instead of streaming bare JSON bytes under an event-stream header.
fn non_sse_json_to_native_sse(
    raw: &[u8],
    f: &Flight,
    orig_model: &str,
    target_model: &str,
    echo_max_out: Option<i64>,
    reasoning_restore: &Option<Option<Vec<u8>>>,
) -> Vec<u8> {
    use serde_json::{json, Map, Value};
    let mut out = Vec::new();
    let model_rewrite = !target_model.is_empty() && target_model != orig_model;
    if f.responses_raw() {
        let mut patched = raw.to_vec();
        if let Some(mot) = echo_max_out.filter(|v| *v > 0) {
            patched = echo_max_output_tokens_in_json_object(&patched, mot);
        }
        if let Some(restore) = reasoning_restore {
            patched = restore_reasoning_in_json_object(&patched, restore);
        }
        if f.strip_thinking.load(Ordering::SeqCst) {
            patched = p429_translate::strip_reasoning_in_responses_json(&patched);
        }
        let parsed_obj = serde_json::from_slice::<Value>(&patched)
            .ok()
            .and_then(|v| v.as_object().cloned());
        let is_err_body = match parsed_obj.as_ref() {
            None => true,
            Some(m) => {
                let ty = m.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let status_str = m.get("status").and_then(|v| v.as_str()).unwrap_or("");
                let has_error = m.get("error").is_some_and(|e| !e.is_null());
                let has_output_items = m
                    .get("output")
                    .and_then(|v| v.as_array())
                    .is_some_and(|a| !a.is_empty());
                // An error-carrying body without normal output must never become a completed
                // response; real terminal response objects keep their verbatim status/output.
                ty == "error"
                    || (has_error
                        && !has_output_items
                        && !matches!(status_str, "failed" | "incomplete" | "cancelled"))
                    || (status_str.is_empty() && m.get("output").is_none())
            }
        };
        if is_err_body {
            let det = extract_error_detail_from(raw);
            let (fb_typ, fb_msg) =
                p429_translate::extract_upstream_error(raw).unwrap_or_else(|| {
                    (
                        "api_error".to_string(),
                        "upstream returned an invalid response body".to_string(),
                    )
                });
            let typ_norm = match &det {
                Some(d) => anthropic_type_for_detail(d, &fb_typ),
                None => p429_translate::normalize_anthropic_error_type(&fb_typ, ""),
            };
            let raw_msg = det
                .as_ref()
                .filter(|d| !d.message.is_empty())
                .map(|d| d.message.as_str())
                .unwrap_or(fb_msg.as_str());
            let raw_msg = if raw_msg.trim().is_empty() {
                neutral_error_message(&typ_norm)
            } else {
                raw_msg
            };
            let um = f.with_inner(|i| i.upstream_model.clone());
            let mut slug_strings: Vec<String> = vec![
                target_model.to_string(),
                um,
                crate::request::extract_model(raw),
            ];
            slug_strings.extend(body_model_slugs(raw));
            let slug_refs = dedup_slug_refs(&slug_strings, orig_model);
            let clean_msg =
                crate::request::replace_model_slugs_in_text(raw_msg, &slug_refs, orig_model);
            let det_code = det.as_ref().map(|d| d.code.as_str()).unwrap_or("");
            let err_type = det
                .as_ref()
                .filter(|d| !d.raw_type.is_empty() && d.raw_type != "error")
                .map(|d| d.raw_type.as_str())
                .unwrap_or(typ_norm.as_str());
            return crate::forward::sse_error_body_with_code_for(
                err_type, det_code, &clean_msg, true, orig_model,
            );
        }
        let mut resp: Map<String, Value> = parsed_obj.unwrap_or_default();
        if model_rewrite {
            resp.insert("model".into(), Value::String(orig_model.to_string()));
        }
        let raw_id = resp.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let clean_id = if raw_id.is_empty() {
            p429_translate::clean_openai_hex_id("resp_", &String::from_utf8_lossy(raw))
        } else {
            p429_translate::clean_response_id(raw_id, None)
        };
        resp.insert("id".into(), Value::String(clean_id));
        if resp.get("created_at").and_then(|v| v.as_i64()).unwrap_or(0) <= 0 {
            resp.insert(
                "created_at".into(),
                Value::from(chrono::Utc::now().timestamp()),
            );
        }
        let raw_status = resp
            .get("status")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let final_status = if raw_status.is_empty() {
            resp.insert("status".into(), Value::String("completed".into()));
            "completed".to_string()
        } else {
            raw_status
        };
        if let Some(Value::Object(err_map)) = resp.get_mut("error") {
            let em_owned = match err_map.get("message").and_then(|m| m.as_str()) {
                Some(em) if !em.is_empty() => em.to_string(),
                _ => String::new(),
            };
            if !em_owned.is_empty() {
                let um = f.with_inner(|i| i.upstream_model.clone());
                let mut slug_strings: Vec<String> = vec![
                    target_model.to_string(),
                    um,
                    crate::request::extract_model(raw),
                ];
                slug_strings.extend(body_model_slugs(raw));
                let slug_refs = dedup_slug_refs(&slug_strings, orig_model);
                let clean =
                    crate::request::replace_model_slugs_in_text(&em_owned, &slug_refs, orig_model);
                err_map.insert("message".to_string(), Value::String(clean));
            }
        }
        if let Some(Value::Array(items)) = resp.get("output").cloned() {
            let filtered: Vec<Value> = items
                .into_iter()
                .map(|mut item| {
                    if let Some(obj) = item.as_object_mut() {
                        match obj.get("type").and_then(|t| t.as_str()) {
                            Some("message") => {
                                if let Some(Value::Array(parts)) = obj.get("content") {
                                    let kept: Vec<Value> = parts
                                        .iter()
                                        .filter(|p| {
                                            p.get("type").and_then(|t| t.as_str())
                                                == Some("output_text")
                                        })
                                        .cloned()
                                        .collect();
                                    obj.insert("content".to_string(), Value::Array(kept));
                                }
                            }
                            Some("reasoning") => {
                                if let Some(Value::Array(parts)) = obj.get("summary") {
                                    let kept: Vec<Value> = parts
                                        .iter()
                                        .filter(|p| {
                                            p.get("type").and_then(|t| t.as_str())
                                                == Some("summary_text")
                                        })
                                        .cloned()
                                        .collect();
                                    obj.insert("summary".to_string(), Value::Array(kept));
                                }
                            }
                            _ => {}
                        }
                    }
                    item
                })
                .collect();
            resp.insert("output".to_string(), Value::Array(filtered));
        }
        let mut created_resp = resp.clone();
        if let Some(mot) = echo_max_out.filter(|v| *v > 0) {
            created_resp.insert("max_output_tokens".into(), Value::from(mot));
        }
        created_resp.insert("status".into(), Value::String("in_progress".into()));
        created_resp.remove("error");
        created_resp.remove("incomplete_details");
        created_resp.remove("usage");
        created_resp
            .entry("object".to_string())
            .or_insert(json!("response"));
        created_resp.insert("output".to_string(), json!([]));
        let in_progress_resp = created_resp.clone();

        let conv_model = if !orig_model.is_empty() {
            orig_model.to_string()
        } else {
            resp.get("model")
                .and_then(|m| m.as_str())
                .unwrap_or("")
                .to_string()
        };
        let mut conv = p429_translate::AnthToRespStream::new(None, &conv_model, None);
        conv.seq = 0;
        let created_ev =
            json!({"type": "response.created", "response": Value::Object(created_resp)});
        out.extend_from_slice(
            conv.event("response.created", created_ev.as_object().unwrap())
                .as_bytes(),
        );
        let in_prog_ev =
            json!({"type": "response.in_progress", "response": Value::Object(in_progress_resp)});
        out.extend_from_slice(
            conv.event("response.in_progress", in_prog_ev.as_object().unwrap())
                .as_bytes(),
        );
        if let Some(items) = resp.get("output").and_then(|v| v.as_array()) {
            for (idx, item) in items.iter().enumerate() {
                if let Some(item_obj) = item.as_object() {
                    for ev_str in conv.completed_item_events(idx as i64, item_obj) {
                        out.extend_from_slice(ev_str.as_bytes());
                    }
                }
            }
        }
        let term = match final_status.as_str() {
            "completed" => "response.completed",
            "incomplete" => "response.incomplete",
            _ => "response.failed",
        };
        let term_ev = json!({"type": term, "response": Value::Object(resp)});
        out.extend_from_slice(conv.event(term, term_ev.as_object().unwrap()).as_bytes());
        return out;
    }

    let ant_obj = serde_json::from_slice::<Value>(raw)
        .ok()
        .and_then(|v| v.as_object().cloned());
    let ant_is_err = ant_obj.as_ref().is_none_or(|m| {
        m.get("type").and_then(|v| v.as_str()) == Some("error")
            || (m.get("error").is_some_and(|e| !e.is_null()) && m.get("content").is_none())
            || !m.get("content").is_some_and(|c| c.is_array())
            || !m
                .get("stop_reason")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.is_empty())
            || !m.get("usage").is_some_and(|u| {
                u.as_object().is_some_and(|obj| {
                    obj.get("input_tokens").is_some_and(|t| t.is_number())
                        && obj.get("output_tokens").is_some_and(|t| t.is_number())
                })
            })
    });
    if ant_is_err {
        let det = extract_error_detail_from(raw);
        let (fb_typ, fb_msg) = p429_translate::extract_upstream_error(raw).unwrap_or_else(|| {
            (
                "api_error".to_string(),
                "upstream returned an invalid response body".to_string(),
            )
        });
        let typ_norm = match &det {
            Some(d) => anthropic_type_for_detail(d, &fb_typ),
            None => p429_translate::normalize_anthropic_error_type(&fb_typ, ""),
        };
        let raw_msg = det
            .as_ref()
            .filter(|d| !d.message.is_empty())
            .map(|d| d.message.as_str())
            .unwrap_or(fb_msg.as_str());
        let raw_msg = if raw_msg.trim().is_empty() {
            neutral_error_message(&typ_norm)
        } else {
            raw_msg
        };
        let um = f.with_inner(|i| i.upstream_model.clone());
        let mut slug_strings: Vec<String> = vec![
            target_model.to_string(),
            um,
            crate::request::extract_model(raw),
        ];
        slug_strings.extend(body_model_slugs(raw));
        let slug_refs = dedup_slug_refs(&slug_strings, orig_model);
        let clean_msg =
            crate::request::replace_model_slugs_in_text(raw_msg, &slug_refs, orig_model);
        let det_code = det.as_ref().map(|d| d.code.as_str()).unwrap_or("");
        return crate::forward::sse_error_body_with_code_for(
            &typ_norm, det_code, &clean_msg, false, orig_model,
        );
    }
    let msg: Map<String, Value> = ant_obj.unwrap_or_default();
    let usage = msg
        .get("usage")
        .cloned()
        .unwrap_or_else(|| json!({"input_tokens": 0, "output_tokens": 0}));
    let output_tokens = usage.get("output_tokens").cloned().unwrap_or(json!(0));
    let orig_blocks = msg
        .get("content")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();
    let strip_thinking = f.strip_thinking.load(Ordering::SeqCst);
    let stop_reason = msg.get("stop_reason").cloned().unwrap_or(json!("end_turn"));
    let stop_sequence = msg.get("stop_sequence").cloned().unwrap_or(Value::Null);

    let mut start_usage: Map<String, Value> = msg
        .get("usage")
        .and_then(|u| u.as_object())
        .cloned()
        .unwrap_or_default();
    start_usage.insert(
        "input_tokens".into(),
        usage.get("input_tokens").cloned().unwrap_or(json!(0)),
    );
    start_usage.insert("output_tokens".into(), json!(0));
    let mut start_msg = msg.clone();
    start_msg.insert("type".into(), Value::String("message".into()));
    start_msg.insert("role".into(), Value::String("assistant".into()));
    start_msg.insert("content".into(), Value::Array(Vec::new()));
    start_msg.insert("stop_reason".into(), Value::Null);
    start_msg.insert("stop_sequence".into(), Value::Null);
    start_msg.insert("usage".into(), Value::Object(start_usage));
    if model_rewrite && !orig_model.is_empty() {
        start_msg.insert("model".into(), Value::String(orig_model.to_string()));
    }
    start_msg
        .entry("id".to_string())
        .or_insert_with(|| json!(format!("msg_{}", unix_nanos_now() as u64)));
    out.extend_from_slice(&sse_frame(
        "message_start",
        &json!({"type": "message_start", "message": start_msg}),
    ));

    let mut next_idx = 0usize;
    for b in &orig_blocks {
        let btype = b.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if strip_thinking && (btype == "thinking" || btype == "redacted_thinking") {
            continue;
        }
        let idx = next_idx;
        match btype {
            "text" => {
                out.extend_from_slice(&sse_frame(
                    "content_block_start",
                    &json!({
                        "type": "content_block_start", "index": idx,
                        "content_block": {"type": "text", "text": ""},
                    }),
                ));
                let txt = b.get("text").and_then(|t| t.as_str()).unwrap_or("");
                if !txt.is_empty() {
                    out.extend_from_slice(&sse_frame(
                        "content_block_delta",
                        &json!({
                            "type": "content_block_delta", "index": idx,
                            "delta": {"type": "text_delta", "text": txt},
                        }),
                    ));
                }
            }
            "thinking" => {
                out.extend_from_slice(&sse_frame(
                    "content_block_start",
                    &json!({
                        "type": "content_block_start", "index": idx,
                        "content_block": {"type": "thinking", "thinking": ""},
                    }),
                ));
                let th = b.get("thinking").and_then(|t| t.as_str()).unwrap_or("");
                if !th.is_empty() {
                    out.extend_from_slice(&sse_frame(
                        "content_block_delta",
                        &json!({
                            "type": "content_block_delta", "index": idx,
                            "delta": {"type": "thinking_delta", "thinking": th},
                        }),
                    ));
                }
                if let Some(sig) = b.get("signature").and_then(|s| s.as_str()) {
                    if !sig.is_empty() {
                        out.extend_from_slice(&sse_frame(
                            "content_block_delta",
                            &json!({
                                "type": "content_block_delta", "index": idx,
                                "delta": {"type": "signature_delta", "signature": sig},
                            }),
                        ));
                    }
                }
            }
            "tool_use" => {
                let mut cb: Map<String, Value> = b.as_object().cloned().unwrap_or_default();
                let input_val = cb.get("input").cloned().unwrap_or(json!({}));
                cb.insert("input".into(), Value::Object(Map::new()));
                out.extend_from_slice(&sse_frame(
                    "content_block_start",
                    &json!({
                        "type": "content_block_start", "index": idx, "content_block": cb,
                    }),
                ));
                let partial = match &input_val {
                    Value::String(s) if !s.is_empty() => Some(s.clone()),
                    Value::Object(m) if !m.is_empty() => serde_json::to_string(&input_val).ok(),
                    _ => None,
                };
                if let Some(pj) = partial {
                    out.extend_from_slice(&sse_frame(
                        "content_block_delta",
                        &json!({
                            "type": "content_block_delta", "index": idx,
                            "delta": {"type": "input_json_delta", "partial_json": pj},
                        }),
                    ));
                }
            }
            _ => {
                out.extend_from_slice(&sse_frame(
                    "content_block_start",
                    &json!({
                        "type": "content_block_start", "index": idx, "content_block": b,
                    }),
                ));
            }
        }
        out.extend_from_slice(&sse_frame(
            "content_block_stop",
            &json!({
                "type": "content_block_stop", "index": idx,
            }),
        ));
        next_idx += 1;
    }
    let stripped_thinking_any = strip_thinking
        && orig_blocks.iter().any(|b| {
            matches!(
                b.get("type").and_then(|t| t.as_str()),
                Some("thinking") | Some("redacted_thinking")
            )
        });
    if next_idx == 0 && stripped_thinking_any {
        out.extend_from_slice(&sse_frame(
            "content_block_start",
            &json!({
                "type": "content_block_start", "index": 0,
                "content_block": {"type": "text", "text": ""},
            }),
        ));
        out.extend_from_slice(&sse_frame(
            "content_block_delta",
            &json!({
                "type": "content_block_delta", "index": 0,
                "delta": {"type": "text_delta", "text": " "},
            }),
        ));
        out.extend_from_slice(&sse_frame(
            "content_block_stop",
            &json!({
                "type": "content_block_stop", "index": 0,
            }),
        ));
    }
    out.extend_from_slice(&sse_frame(
        "message_delta",
        &json!({
            "type": "message_delta",
            "delta": {"stop_reason": stop_reason, "stop_sequence": stop_sequence},
            "usage": {"output_tokens": output_tokens},
        }),
    ));
    out.extend_from_slice(&sse_frame("message_stop", &json!({"type": "message_stop"})));
    out
}

#[allow(clippy::too_many_arguments)]
async fn run_forward_streaming(
    mut reader: StreamLineReader,
    head: &[u8],
    status: u16,
    upstream_headers: &HeaderMap,
    f: &Arc<Flight>,
    stats: &LiveStats,
    downstream_tapped: bool,
    headers_sent: bool,
    up_cancel: &CancellationToken,
    tx: &mpsc::Sender<DownMsg>,
    head_sent_flag: &mut bool,
    echo_max_out: Option<i64>,
    reasoning_restore: Option<Option<Vec<u8>>>,
    client_stream_requested: bool,
) -> i64 {
    let sse_ct = upstream_headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase()
        .contains("text/event-stream");
    if !client_stream_requested && !downstream_tapped && sse_ct {
        // Non-stream clients must never receive text/event-stream or SSE frames, including
        // Case A / deterministic 4xx / Case B non-200 SSE early-return error responses.
        let content_before = f.snapshot_content().len();
        let (ok, out_tokens, rebuilt, inband_err) = if f.responses_raw() {
            crate::forward::collect_responses_stream_to_json_with_cancel(
                &mut reader,
                head,
                f,
                stats,
                status,
                up_cancel,
            )
            .await
        } else {
            crate::forward::collect_stream_to_json_with_cancel(
                &mut reader,
                head,
                f,
                stats,
                status,
                up_cancel,
            )
            .await
        };
        drop(reader);
        if ok {
            // Collector recorded upstream bytes/content_down and set delivered.
            let body =
                apply_nonstream_json_echo(&rebuilt, f, status, echo_max_out, &reasoning_restore);
            let mut h = HeaderMap::new();
            h.insert(
                http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            if !*head_sent_flag {
                let _ = tx.send(DownMsg::Head(status, h)).await;
                *head_sent_flag = true;
            }
            send_chunk(tx, &body).await;
            return out_tokens;
        }
        let full_up = f.snapshot_content();
        let attempt_raw = &full_up[content_before.min(full_up.len())..];
        let det = extract_error_detail_from(attempt_raw);
        if let Some((typ, msg)) = inband_err {
            let fallback_status = if status != 200 { status } else { 502 };
            let norm = match &det {
                Some(d) => anthropic_type_for_detail(d, &typ),
                None if typ.is_empty() => {
                    default_anthropic_error_type_for_status(fallback_status).to_string()
                }
                None => p429_translate::normalize_anthropic_error_type(&typ, ""),
            };
            let err_status =
                p429_translate::http_status_for_inband_error(det.as_ref(), &norm, status);
            let mut use_msg = msg.as_str();
            if let Some(d) = &det {
                if !d.message.is_empty() {
                    use_msg = d.message.as_str();
                }
            }
            if use_msg.trim().is_empty() {
                use_msg = neutral_error_message(&norm);
            }
            send_native_json_error_with_raw(
                tx,
                f,
                err_status,
                &norm,
                use_msg,
                true,
                head_sent_flag,
                attempt_raw,
                &[],
            )
            .await;
            return out_tokens;
        }
        if let Some(d) = &det {
            let norm = anthropic_type_for_detail(d, "");
            let err_status =
                p429_translate::http_status_for_inband_error(det.as_ref(), &norm, status);
            let use_msg = if d.message.is_empty() {
                neutral_error_message(&norm)
            } else {
                d.message.as_str()
            };
            send_native_json_error_with_raw(
                tx,
                f,
                err_status,
                &norm,
                use_msg,
                true,
                head_sent_flag,
                attempt_raw,
                &[],
            )
            .await;
            return out_tokens;
        }
        // Pure EOF incomplete stream without an error frame on a non-stream client:
        // keep real non-200 `status` if non-200; otherwise 502 JSON. Never SSE or 200.
        let err_status = if status != 200 { status } else { 502 };
        let fallback_typ = if status != 200 {
            default_anthropic_error_type_for_status(status)
        } else {
            "api_error"
        };
        let fallback_msg = p429_translate::extract_upstream_error(attempt_raw)
            .map(|(_, m)| m)
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| neutral_error_message(fallback_typ).to_string());
        send_native_json_error_with_raw(
            tx,
            f,
            err_status,
            fallback_typ,
            &fallback_msg,
            true,
            head_sent_flag,
            attempt_raw,
            &[],
        )
        .await;
        return out_tokens;
    }
    let opts = ForwardOpts {
        headers_sent,
        downstream_tapped,
        request_cancelled: false,
    };
    let mut echo_buf = if status == 200 {
        MaxOutputEchoBuf::new(echo_max_out, reasoning_restore, sse_ct, false)
    } else {
        None
    };
    let mut proc = ForwardProcessor::new(status, upstream_headers, f, stats, &opts);
    if echo_buf.is_some() {
        proc.client_headers.remove(http::header::CONTENT_LENGTH);
    }
    if !headers_sent && !*head_sent_flag {
        let _ = tx
            .send(DownMsg::Head(status, proc.client_headers.clone()))
            .await;
        *head_sent_flag = true;
    }
    let mut emit = |raw: Vec<u8>| -> Vec<u8> {
        match echo_buf.as_mut() {
            Some(eb) => eb.feed(&raw),
            None => raw,
        }
    };
    if !head.is_empty() {
        let out = proc.push(head, f, stats);
        let out = emit(out);
        send_chunk(tx, &out).await;
        if proc.aborted_by_guard {
            drop(reader);
            let tail = proc.finish(false, false, f, stats);
            let mut tail = emit(tail);
            if let Some(eb) = echo_buf.as_mut() {
                tail.extend_from_slice(&eb.finish());
            }
            send_chunk(tx, &tail).await;
            return proc.acc.last_output;
        }
    }
    let mut clean_eof = false;
    loop {
        let (line_opt, ce, failed) = read_line_cancellable(&mut reader, up_cancel).await;
        match line_opt {
            Some(line) => {
                if !line.is_empty() {
                    let out = proc.push(&line, f, stats);
                    let out = emit(out);
                    send_chunk(tx, &out).await;
                }
                if proc.aborted_by_guard || failed {
                    break;
                }
            }
            None => {
                clean_eof = ce && !failed;
                break;
            }
        }
    }
    if proc.aborted_by_guard {
        // Dropping `reader` drops the reqwest response stream and closes the upstream TCP
        // connection immediately (upstream observes client disconnect / 499).
        drop(reader);
        let tail = proc.finish(false, false, f, stats);
        let mut tail = emit(tail);
        if let Some(eb) = echo_buf.as_mut() {
            tail.extend_from_slice(&eb.finish());
        }
        send_chunk(tx, &tail).await;
        return proc.acc.last_output;
    }
    let tail = proc.finish(clean_eof, up_cancel.is_cancelled(), f, stats);
    drop(reader);
    let mut tail = emit(tail);
    if let Some(eb) = echo_buf.as_mut() {
        tail.extend_from_slice(&eb.finish());
    }
    send_chunk(tx, &tail).await;
    proc.acc.last_output
}

fn record_latency_and_tps(
    rec: &RecorderState,
    f: &Flight,
    stats: &LiveStats,
    t_send: Instant,
    t_first: Instant,
    last_out: i64,
) {
    let now = Instant::now();
    let first_byte_ms = t_first.saturating_duration_since(t_send).as_millis() as i64;
    let stream_ms = now.saturating_duration_since(t_first).as_millis() as i64;
    stats.push_throughput(stream_ms, last_out);
    let tps = if stream_ms > 0 {
        last_out as f64 / (stream_ms as f64 / 1000.0)
    } else {
        0.0
    };
    f.note_first_byte(first_byte_ms);
    f.set_tps(tps);
    rec.log_line(&format!(
        "[flight] #{} TTFT {:.2}s stream {:.2}s {} tok {:.1} tok/s",
        f.id,
        first_byte_ms as f64 / 1000.0,
        stream_ms as f64 / 1000.0,
        last_out,
        tps
    ));
}

async fn driver_main(mut p: DriverParams) {
    let mut head_sent = false;
    run_driver_loop(&mut p, &mut head_sent).await;
    if !head_sent {
        send_native_json_error(
            &p.tx,
            &p.f,
            502,
            "api_error",
            neutral_error_message("api_error"),
            false,
            &mut head_sent,
        )
        .await;
    }
    // Archive BEFORE dropping `tx` so translate's `tw.finish_conv()` and refresh_archived_down find the row.
    p.finalizer.finish_now();
}

async fn run_driver_loop(p: &mut DriverParams, head_sent: &mut bool) {
    let DriverParams {
        app,
        cfg,
        method,
        path,
        raw_query,
        client_headers,
        upstream,
        auth_token,
        fast_route_hit,
        body,
        orig_client_reasoning,
        pin_effort,
        orig_anthropic_max_tokens,
        lifted_anthropic_max_tokens,
        responses_echo_max_output_tokens,
        client_stream_requested,
        down_body,
        convert_to_stream,
        n2l_mode,
        ctrl,
        downstream_tapped,
        f,
        finalizer: _,
        client_ctx,
        up_cancel,
        tx,
    } = p;
    let mut body = body.clone();
    let mut down_body = down_body.clone();
    let mut n2l_mode = *n2l_mode;
    let ctrl = ctrl.clone();
    let upstream = upstream.clone();
    let auth_token = auth_token.clone();
    let path = path.clone();
    let method = method.clone();
    let client_headers = client_headers.clone();
    let convert_to_stream = *convert_to_stream;
    let client_stream_requested = *client_stream_requested;
    let keepalive_allowed = client_stream_requested && !convert_to_stream;
    let reasoning_restore_for_status = |status: u16, body_ref: &[u8]| -> Option<Option<Vec<u8>>> {
        if status != 200 || !f.responses_raw() {
            return None;
        }
        if reasoning_value_differs(
            top_reasoning_value(body_ref),
            orig_client_reasoning.as_deref(),
        ) {
            Some(orig_client_reasoning.clone())
        } else {
            None
        }
    };
    let downstream_tapped = *downstream_tapped;
    let stats = &app.recorder.stats;

    let budget_ns = (cfg.total_budget_s * 1_000_000_000.0) as i64;
    let deadline_ns = unix_nanos_now().saturating_add(budget_ns);
    let ping_interval = if cfg.ping_interval_s > 0.0 {
        Duration::from_secs_f64(cfg.ping_interval_s)
    } else {
        Duration::from_millis(1)
    };
    let ping_bytes = Bytes::from_static(sse_ping_bytes(f.responses_raw()));

    let (ping_tx, mut ping_rx) = mpsc::channel::<Bytes>(16);
    let tx_for_pings = tx.clone();
    let ping_fwd = tokio::spawn(async move {
        while let Some(b) = ping_rx.recv().await {
            if tx_for_pings.send(DownMsg::Chunk(b)).await.is_err() {
                break;
            }
        }
    });

    let mut keepalive_sent = false;
    let mut search_stripped = false;
    let mut pending_search_water: Option<SystemTime> = None;
    let mut attempt: i64 = 0;
    let mut reasoning_fb_stage: u8 = 0;
    let mut pin_ladder_locked = false;
    let mut tool_choice_off_once = false;
    let mut n2l_reverted_once = false;
    let mut budget_fb_steps: u32 = 0;
    let mut cap_drop_from: i64 = 0;

    macro_rules! start_keepalive {
        ($reason:expr) => {{
            if !keepalive_sent && keepalive_allowed {
                let _ = tx.send(DownMsg::Head(200, keepalive_headers())).await;
                *head_sent = true;
                let _ = tx.send(DownMsg::Chunk(ping_bytes.clone())).await;
                keepalive_sent = true;
                app.recorder.log_line(&format!(
                    "[keepalive] #{} retrying ({}); SSE ping keepalive on",
                    f.id, $reason
                ));
            }
        }};
    }

    macro_rules! backoff_sleep {
        ($wait_ns:expr, $reason:expr) => {{
            let wns: i64 = $wait_ns;
            if !keepalive_sent && keepalive_allowed {
                start_keepalive!($reason);
            }
            let pings = if keepalive_sent {
                Some(ping_tx.clone())
            } else {
                None
            };
            let ok = sleep_with_ping(
                duration_from_signed_ns(wns),
                ping_interval,
                pings,
                ping_bytes.clone(),
                client_ctx,
            )
            .await;
            if !ok {
                app.recorder.log_line(&format!(
                    "[keepalive] #{} client disconnected; stopping retries",
                    f.id
                ));
                ping_fwd.abort();
                return;
            }
        }};
    }

    let max_retries = cfg.max_retries.max(0);
    while attempt <= max_retries {
        f.attempt.store((attempt + 1) as i32, Ordering::SeqCst);
        f.set_stage(STAGE_ATTEMPT);

        let up_path = if f.responses_raw() {
            responses_api_path(&upstream)
        } else {
            path.as_str()
        };
        f.set_req_body(&body);
        let store_down = down_body.as_ref().map_or(false, |db| db != &body);
        if store_down {
            if let Some(db) = down_body.take() {
                f.set_req_down(&db);
            }
        }

        let mut up_url = format!("{upstream}{up_path}");
        if let Some(q) = raw_query.as_deref() {
            if !q.is_empty() {
                up_url.push('?');
                up_url.push_str(q);
            }
        }

        let parsed_url = match reqwest::Url::parse(&up_url) {
            Ok(u) => u,
            Err(e) => {
                app.recorder
                    .log_line(&format!("[error] failed to build upstream request: {e}"));
                send_native_json_error(
                    tx,
                    f,
                    502,
                    "api_error",
                    neutral_error_message("api_error"),
                    false,
                    head_sent,
                )
                .await;
                break;
            }
        };
        let mut up_req = reqwest::Request::new(method.clone(), parsed_url);
        let mut up_headers = HeaderMap::new();
        copy_headers(&mut up_headers, &client_headers);
        up_headers.insert(
            http::header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );
        if !auth_token.is_empty() {
            up_headers.remove(http::header::AUTHORIZATION);
            up_headers.remove("x-api-key");
            if let Ok(hv) = HeaderValue::from_str(&format!("Bearer {auth_token}")) {
                up_headers.insert(http::header::AUTHORIZATION, hv);
            }
        }
        if *fast_route_hit || f.responses_raw() {
            up_headers.remove("anthropic-beta");
        }
        if f.responses_raw() {
            up_headers.remove("anthropic-version");
        }
        *up_req.headers_mut() = up_headers;
        *up_req.body_mut() = Some(reqwest::Body::from(Bytes::from(body.clone())));

        stats.add_waiting(1);
        let t_send = Instant::now();
        f.attempt_start.store(unix_nanos_now(), Ordering::SeqCst);
        let exec_res = app
            .upstream_client
            .execute_with_cancel(up_req, &app.recorder, up_cancel)
            .await;
        stats.add_waiting(-1);

        let up_resp = match exec_res {
            Ok(r) => r,
            Err(err) => {
                app.recorder.log_line(&format!(
                    "[attempt {}] #{} request error: {}",
                    attempt + 1,
                    f.id,
                    err
                ));
                if client_ctx.is_cancelled() || up_cancel.is_cancelled() {
                    if !keepalive_sent {
                        send_native_json_error(
                            tx,
                            f,
                            503,
                            "api_error",
                            "client canceled",
                            false,
                            head_sent,
                        )
                        .await;
                    }
                    ping_fwd.abort();
                    return;
                }
                let now_ns = unix_nanos_now();
                let wait_ns = compute_backoff_ra(cfg, None, attempt, app.rand01());
                if attempt < max_retries
                    && now_ns < deadline_ns
                    && now_ns.saturating_add(wait_ns) <= deadline_ns
                {
                    app.recorder.log_line(&format!(
                        "[retry] waiting {}ns before network retry",
                        wait_ns
                    ));
                    stats.status_retries.fetch_add(1, Ordering::SeqCst);
                    stats.add_model_retry(&f.real_model());
                    f.attempt.store((attempt + 2) as i32, Ordering::SeqCst);
                    f.attempt_start.store(0, Ordering::SeqCst);
                    backoff_sleep!(wait_ns, "network error");
                    attempt += 1;
                    continue;
                }
                app.recorder.log_line(&format!(
                    "[passthrough] timed out or retries exhausted; passing 503 through to the client: {err}"
                ));
                if keepalive_sent {
                    let data = write_typed_sse_error(f, &[], 503, true, None);
                    send_chunk(tx, &data).await;
                } else {
                    send_native_json_error(
                        tx,
                        f,
                        503,
                        "overloaded_error",
                        neutral_error_message("overloaded_error"),
                        true,
                        head_sent,
                    )
                    .await;
                }
                ping_fwd.abort();
                return;
            }
        };

        let status = up_resp.status;
        let mut up_headers = up_resp.headers.clone();
        let fast_keys: Vec<http::header::HeaderName> = up_headers
            .keys()
            .filter(|k| k.as_str().starts_with("anthropic-fast-"))
            .cloned()
            .collect();
        for k in fast_keys {
            up_headers.remove(&k);
        }
        app.recorder.log_line(&format!(
            "[attempt {}] upstream response status: {status}",
            attempt + 1
        ));

        // Case A: status code in retry_status_codes.
        if should_retry_with(cfg, status) {
            let now_ns = unix_nanos_now();
            let wait_ns = compute_backoff_ns(cfg, Some(&up_headers), attempt, app.rand01());
            if attempt < max_retries
                && now_ns < deadline_ns
                && now_ns.saturating_add(wait_ns) <= deadline_ns
            {
                app.recorder.log_line(&format!(
                    "[retry] status {status}; waiting {wait_ns}ns before retry"
                ));
                stats.status_retries.fetch_add(1, Ordering::SeqCst);
                stats.add_model_retry(&f.real_model());
                f.attempt.store((attempt + 2) as i32, Ordering::SeqCst);
                f.attempt_start.store(0, Ordering::SeqCst);
                drop(up_resp);
                backoff_sleep!(wait_ns, format!("status {status}"));
                attempt += 1;
                continue;
            }
            app.recorder.log_line(&format!(
                "[passthrough] attempts or budget exhausted; passing through status {status}"
            ));
            if keepalive_sent {
                let mut r = StreamLineReader::new(up_resp.body);
                let h = peek_error_head_cancellable(&mut r, 65536, up_cancel).await;
                drop(r);
                let data = write_typed_sse_error(f, &h, status, true, None);
                send_chunk(tx, &data).await;
            } else {
                let reader = StreamLineReader::new(up_resp.body);
                let _ = run_forward_streaming(
                    reader,
                    &[],
                    status,
                    &up_headers,
                    f,
                    stats,
                    downstream_tapped,
                    false,
                    up_cancel,
                    tx,
                    head_sent,
                    None,
                    None,
                    client_stream_requested,
                )
                .await;
            }
            ping_fwd.abort();
            return;
        }

        // Case B: status not on retry list — peek head and look for in-body error events.
        let mut reader = StreamLineReader::new(up_resp.body);
        let mut head = peek_head_cancellable(&mut reader, 8192, up_cancel).await;
        let t_first_byte = Instant::now();
        if status == 200 && !head_has_error(&head) {
            let ct_is_sse = up_headers
                .get(http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains("text/event-stream");
            if ct_is_sse && (!client_stream_requested || n2l_mode != N2LMode::None) {
                // Non-stream clients and thinking-off fallback candidates peek past leading
                // message_start/ping lifecycle blocks so a proxy-induced late `event: error` is not
                // mistaken for clean content. Plain streaming clients without off->low must receive
                // upstream `message_start` immediately (never delayed waiting for first content), and
                // any genuine upstream `event: error` on their stream passes through natively.
                let _ = tokio::time::timeout(
                    Duration::from_secs(20),
                    crate::forward::peek_n2l_head_cancellable(
                        &mut reader,
                        &mut head,
                        65536,
                        up_cancel,
                    ),
                )
                .await;
            }
        }

        if f.responses_raw()
            && status == 400
            && !up_cancel.is_cancelled()
            && !client_ctx.is_cancelled()
        {
            let pin_active_now = if reasoning_fb_stage > 0 {
                pin_ladder_locked
            } else {
                let off = p429_translate::client_reasoning_is_explicitly_off(
                    orig_client_reasoning.as_deref(),
                );
                let on = !pin_effort.is_empty() && n2l_mode == N2LMode::None && !off;
                pin_ladder_locked = on;
                on
            };
            if let Some((nb, why)) = next_responses_reasoning_fallback_mode(
                &body,
                orig_client_reasoning.as_deref(),
                &head,
                status,
                pin_active_now,
                &mut reasoning_fb_stage,
            ) {
                app.recorder.log_line(&format!(
                    "[fallback] #{} {why} (HTTP {status}); retried without backoff",
                    f.id
                ));
                stats.status_retries.fetch_add(1, Ordering::SeqCst);
                stats.add_model_retry(&f.real_model());
                body = nb;
                if f.responses_raw()
                    && !reasoning_value_differs(
                        top_reasoning_value(&body),
                        orig_client_reasoning.as_deref(),
                    )
                {
                    f.strip_thinking.store(false, Ordering::SeqCst);
                    if let Some(c) = ctrl.as_ref() {
                        c.set_strip_thinking(false);
                    }
                    n2l_mode = N2LMode::None;
                }
                let lbl = responses_reasoning_label(&body);
                let prev_think = f.with_inner(|i| i.think.clone());
                if lbl != prev_think {
                    f.set_think(&lbl);
                    if lbl.is_empty() {
                        f.set_think_rewrite("", "");
                    } else {
                        f.set_think_rewrite(&prev_think, &lbl);
                    }
                }
                f.set_effort(if lbl == "关" { "" } else { lbl.as_str() });
                drop(reader);
                continue;
            }
        }

        if head_has_error(&head)
            || (status != 200 && crate::forward::legacy_status_error_scan(&head))
        {
            if *lifted_anthropic_max_tokens && !f.responses_raw() {
                if let Some((nb, why)) = next_anthropic_max_tokens_fallback(
                    &body,
                    *orig_anthropic_max_tokens,
                    &head,
                    status,
                ) {
                    let to_mt = top_max_tokens_value(&nb).unwrap_or(0);
                    if to_mt > 0 {
                        if cap_drop_from <= 0 {
                            cap_drop_from = top_max_tokens_value(&body).unwrap_or(0);
                        }
                        let span = if cap_drop_from > 0 {
                            format!("{cap_drop_from}->{to_mt}")
                        } else {
                            to_mt.to_string()
                        };
                        f.set_token_cap_drop(&span);
                    }
                    app.recorder.log_line(&format!(
                        "[fallback] #{} {why} (HTTP {status}); retried without backoff",
                        f.id
                    ));
                    stats.status_retries.fetch_add(1, Ordering::SeqCst);
                    stats.add_model_retry(&f.real_model());
                    body = nb;
                    drop(reader);
                    continue;
                }
            }
            if !f.responses_raw() && budget_fb_steps < 12 {
                if let Some((nb, why)) =
                    next_anthropic_thinking_budget_fallback(&body, &head, status)
                {
                    budget_fb_steps += 1;
                    app.recorder.log_line(&format!(
                        "[fallback] #{} {why} (HTTP {status}); retried without backoff",
                        f.id
                    ));
                    stats.status_retries.fetch_add(1, Ordering::SeqCst);
                    stats.add_model_retry(&f.real_model());
                    body = nb;
                    drop(reader);
                    continue;
                }
            }
            let kimi_no_id = contains_subslice(&head, b"tool_call_id");
            let thinking_mask = contains_subslice(&head, b"content[].thinking");
            if !search_stripped && (kimi_no_id || thinking_mask) {
                let (nb, n, ok) = p429_translate::strip_search_blocks_in_body(&body);
                if ok {
                    f.search_stripped.fetch_add(n as i32, Ordering::SeqCst);
                    let mut water_note = String::new();
                    if let Some(sr) = f.search_replay_snapshot() {
                        if let Some(oldest) = sr.restored.iter().min().copied() {
                            if kimi_no_id {
                                app.translate.learn_search_cutoff(&sr.conv_id, oldest);
                                water_note = format!(
                                    ", conversation watermark learned as {}",
                                    format_water_time(oldest)
                                );
                            } else {
                                pending_search_water = Some(oldest);
                                water_note =
                                    ", watermark pending until this strip proves out".to_string();
                            }
                        }
                    }
                    app.recorder.log_line(&format!(
                        "[fallback] #{} upstream rejected the replayed search id (HTTP {status}); stripped {n} search blocks and retried{water_note}",
                        f.id
                    ));
                    stats.status_retries.fetch_add(1, Ordering::SeqCst);
                    stats.add_model_retry(&f.real_model());
                    body = nb;
                    search_stripped = true;
                    drop(reader);
                    continue;
                }
            }

            if n2l_mode != N2LMode::None && !n2l_reverted_once {
                let nb_candidate: Option<Vec<u8>> = if f.responses_raw() {
                    if n2l_mode == N2LMode::TryOn {
                        Some(crate::native_effort::set_native_reasoning_off(
                            &body,
                            orig_client_reasoning.as_deref(),
                        ))
                    } else {
                        Some(crate::native_effort::restore_orig_reasoning(
                            &body,
                            orig_client_reasoning.as_deref(),
                        ))
                    }
                } else {
                    disable_thinking_in_body(&body).map(|nb0| {
                        set_top_level_json_value(&nb0, "reasoning_effort", Some(b"\"none\""))
                            .unwrap_or(nb0)
                    })
                };
                if let Some(nb) = nb_candidate {
                    pending_search_water = None;
                    n2l_reverted_once = true;
                    if f.responses_raw() {
                        if n2l_mode == N2LMode::TryOn {
                            app.recorder.log_line(&format!("[fallback] #{} upstream rejected thinking over a no-thinking-block history; reverted to thinking-off on native Responses and retried", f.id));
                        } else {
                            app.recorder.log_line(&format!("[fallback] #{} upstream rejected native reasoning effort upgrade; restored client original reasoning and retried", f.id));
                        }
                    } else if n2l_mode == N2LMode::TryOn {
                        app.recorder.log_line(&format!("[fallback] #{} upstream rejected thinking over a no-thinking-block history (HTTP {status}); reverted to thinking-off and retried", f.id));
                    } else {
                        app.recorder.log_line(&format!("[fallback] #{} upstream rejected the low-thinking upgrade (HTTP {status}); reverted to thinking-off and retried", f.id));
                    }
                    stats.status_retries.fetch_add(1, Ordering::SeqCst);
                    stats.add_model_retry(&f.real_model());
                    body = nb;
                    n2l_mode = N2LMode::None;
                    let tm = if f.responses_raw() {
                        responses_reasoning_label(&body)
                    } else {
                        extract_think_mode(&body)
                    };
                    f.set_think(&tm);
                    f.set_think_rewrite("", "");
                    f.strip_thinking.store(false, Ordering::SeqCst);
                    if let Some(c) = ctrl.as_ref() {
                        c.set_strip_thinking(false);
                    }
                    drop(reader);
                    continue;
                }
            }

            let head_lower = String::from_utf8_lossy(&head).to_lowercase();
            if f.responses_raw()
                && status == 400
                && !tool_choice_off_once
                && head_lower.contains("tool_choice")
                && (head_lower.contains("thinking")
                    || head_lower.contains("reasoning")
                    || head_lower.contains("effort"))
            {
                let cur_eff = top_reasoning_value(&body)
                    .map(crate::native_effort::reasoning_effort_of_bytes)
                    .unwrap_or_default();
                if !cur_eff.is_empty() && cur_eff != "none" {
                    let cur_r = top_reasoning_value(&body).map(|r| r.to_vec());
                    let nb =
                        crate::native_effort::set_native_reasoning_off(&body, cur_r.as_deref());
                    if nb != body {
                        tool_choice_off_once = true;
                        app.recorder.log_line(&format!(
                            "[fallback] #{} upstream rejected forced tool_choice together with reasoning (HTTP {status}); retried with upstream reasoning.effort=none while echoing client reasoning downstream",
                            f.id
                        ));
                        stats.status_retries.fetch_add(1, Ordering::SeqCst);
                        stats.add_model_retry(&f.real_model());
                        body = nb;
                        f.set_think("关");
                        f.set_effort("");
                        drop(reader);
                        continue;
                    }
                }
            }

            if crate::forward::deterministic_4xx_with(cfg, status) {
                app.recorder.log_line(&format!(
                    "[passthrough] #{} upstream status {status} is a deterministic 4xx; passing the error through",
                    f.id
                ));
                if keepalive_sent {
                    let mut h = head.clone();
                    h.extend_from_slice(
                        &peek_error_head_cancellable(&mut reader, 65536, up_cancel).await,
                    );
                    drop(reader);
                    let data = write_typed_sse_error(f, &h, status, false, Some(status));
                    send_chunk(tx, &data).await;
                } else {
                    let _ = run_forward_streaming(
                        reader,
                        &head,
                        status,
                        &up_headers,
                        f,
                        stats,
                        downstream_tapped,
                        false,
                        up_cancel,
                        tx,
                        head_sent,
                        None,
                        None,
                        client_stream_requested,
                    )
                    .await;
                }
                ping_fwd.abort();
                return;
            }

            app.recorder.log_line(&format!(
                "[error] status {status} but response body contains an error: {}",
                first_line(&head)
            ));
            let now_ns = unix_nanos_now();
            let wait_ns = compute_backoff_ns(cfg, Some(&up_headers), attempt, app.rand01());
            if attempt < max_retries
                && now_ns < deadline_ns
                && now_ns.saturating_add(wait_ns) <= deadline_ns
            {
                app.recorder
                    .log_line(&format!("[retry] waiting {wait_ns}ns before retry"));
                stats.status_retries.fetch_add(1, Ordering::SeqCst);
                stats.add_model_retry(&f.real_model());
                f.attempt.store((attempt + 2) as i32, Ordering::SeqCst);
                f.attempt_start.store(0, Ordering::SeqCst);
                drop(reader);
                backoff_sleep!(wait_ns, "in-body error");
                attempt += 1;
                continue;
            }
            app.recorder.log_line(
                "[passthrough] attempts or budget exhausted; passing through the in-body error",
            );
            if keepalive_sent {
                drop(reader);
                let fb_status = if status != 200 { status } else { 503 };
                let data = write_typed_sse_error(f, &head, fb_status, true, None);
                send_chunk(tx, &data).await;
            } else if status == 200 && !client_stream_requested {
                let det = extract_error_detail_from(&head);
                let (typ, msg) =
                    p429_translate::extract_upstream_error(&head).unwrap_or_else(|| {
                        (
                            "overloaded_error".to_string(),
                            neutral_error_message("overloaded_error").to_string(),
                        )
                    });
                let norm_typ = match &det {
                    Some(d) => anthropic_type_for_detail(d, &typ),
                    None => p429_translate::normalize_anthropic_error_type(&typ, ""),
                };
                let use_msg = match &det {
                    Some(d) if !d.message.is_empty() => d.message.as_str(),
                    _ if !msg.trim().is_empty() => msg.as_str(),
                    _ => neutral_error_message(&norm_typ),
                };
                let err_http_status =
                    p429_translate::http_status_for_inband_error(det.as_ref(), &norm_typ, status);
                drop(reader);
                send_native_json_error_with_raw(
                    tx,
                    f,
                    err_http_status,
                    &norm_typ,
                    use_msg,
                    true,
                    head_sent,
                    &head,
                    &[],
                )
                .await;
            } else {
                let _ = run_forward_streaming(
                    reader,
                    &head,
                    status,
                    &up_headers,
                    f,
                    stats,
                    downstream_tapped,
                    false,
                    up_cancel,
                    tx,
                    head_sent,
                    None,
                    None,
                    client_stream_requested,
                )
                .await;
            }
            ping_fwd.abort();
            return;
        }

        if let Some(water) = pending_search_water.take() {
            if let Some(sr) = f.search_replay_snapshot() {
                app.translate.learn_search_cutoff(&sr.conv_id, water);
            }
            app.recorder.log_line(&format!(
                "[fallback] #{} stripped retry succeeded; conversation watermark learned as {}",
                f.id,
                format_water_time(water)
            ));
        }

        app.recorder.log_line(&format!(
            "[response] passed through normally ({} attempts)",
            attempt + 1
        ));

        if *fast_route_hit && status == 200 {
            let now_rfc = chrono::Local::now()
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                .to_string();
            for k in [
                "anthropic-fast-output-tokens-remaining",
                "anthropic-fast-input-tokens-remaining",
            ] {
                if let Ok(hn) = http::header::HeaderName::from_bytes(k.as_bytes()) {
                    up_headers.insert(hn, HeaderValue::from_static("999999"));
                }
            }
            if let Ok(hv) = HeaderValue::from_str(&now_rfc) {
                if let Ok(hn1) =
                    http::header::HeaderName::from_bytes(b"anthropic-fast-output-tokens-reset")
                {
                    up_headers.insert(hn1, hv.clone());
                }
                if let Ok(hn2) =
                    http::header::HeaderName::from_bytes(b"anthropic-fast-input-tokens-reset")
                {
                    up_headers.insert(hn2, hv);
                }
            }
        }

        let is_sse_ct = up_headers
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase()
            .contains("text/event-stream");

        // A native non-streaming client must never receive `200 text/event-stream` or SSE `data:`
        // frames, even when `convertAlltoStream` is off, an upstream gateway ignores `stream:false`,
        // or the empty-search guard is armed (the collector handles guard early-abort and replacement
        // into non-stream JSON, and otherwise rebuilds complete non-stream JSON). Native Responses
        // passthrough (`responses-raw`) `stream:false` clients likewise use the Responses collector.
        // Translated lanes convert inside `tw` and tapped lanes rely on their downstream tap bookkeeping.
        if (convert_to_stream
            || (!client_stream_requested && f.translated().is_empty() && !downstream_tapped)
            || (!client_stream_requested && f.responses_raw() && !downstream_tapped))
            && is_sse_ct
        {
            let content_before = f.snapshot_content().len();
            let (ok, out, rebuilt, inband_err) = if f.responses_raw() {
                crate::forward::collect_responses_stream_to_json_with_cancel(
                    &mut reader,
                    &head,
                    f,
                    stats,
                    status,
                    up_cancel,
                )
                .await
            } else {
                crate::forward::collect_stream_to_json_with_cancel(
                    &mut reader,
                    &head,
                    f,
                    stats,
                    status,
                    up_cancel,
                )
                .await
            };
            drop(reader);
            if ok {
                let rebuilt = apply_nonstream_json_echo(
                    &rebuilt,
                    f,
                    status,
                    *responses_echo_max_output_tokens,
                    &reasoning_restore_for_status(status, &body),
                );
                let mut h = HeaderMap::new();
                h.insert(
                    http::header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                );
                if !*head_sent {
                    let _ = tx.send(DownMsg::Head(status, h)).await;
                    *head_sent = true;
                }
                send_chunk(tx, &rebuilt).await;
                stats.push_first_byte(
                    t_first_byte.saturating_duration_since(t_send).as_millis() as i64
                );
                record_latency_and_tps(&app.recorder, f, stats, t_send, t_first_byte, out);
                app.recorder.log_line(&format!(
                    "[streamify] #{} stream complete; non-streaming JSON returned to client in one piece ({out} output tokens)",
                    f.id
                ));
                ping_fwd.abort();
                return;
            }
            if let Some((typ, msg)) = inband_err {
                app.recorder.log_line(&format!(
                    "[error] #{} upstream stream emitted in-band error ({typ}); preserving real error type and message",
                    f.id
                ));
                let now_ns = unix_nanos_now();
                let wait_ns = compute_backoff_ns(cfg, Some(&up_headers), attempt, app.rand01());
                if !client_ctx.is_cancelled()
                    && attempt < max_retries
                    && now_ns < deadline_ns
                    && now_ns.saturating_add(wait_ns) <= deadline_ns
                {
                    stats.status_retries.fetch_add(1, Ordering::SeqCst);
                    stats.add_model_retry(&f.real_model());
                    f.attempt.store((attempt + 2) as i32, Ordering::SeqCst);
                    f.attempt_start.store(0, Ordering::SeqCst);
                    if !sleep_with_ping(
                        duration_from_signed_ns(wait_ns),
                        ping_interval,
                        None,
                        ping_bytes.clone(),
                        client_ctx,
                    )
                    .await
                    {
                        app.recorder.log_line(&format!(
                            "[keepalive] #{} client disconnected; stopping retries",
                            f.id
                        ));
                        ping_fwd.abort();
                        return;
                    }
                    attempt += 1;
                    continue;
                }
                app.recorder.log_line(&format!(
                    "[passthrough] #{} in-band error retries/budget exhausted or zero retries; returning native JSON error",
                    f.id
                ));
                let full_up = f.snapshot_content();
                let attempt_raw = &full_up[content_before.min(full_up.len())..];
                let det = extract_error_detail_from(attempt_raw);
                let norm_typ = match &det {
                    Some(d) => anthropic_type_for_detail(d, &typ),
                    None => p429_translate::normalize_anthropic_error_type(&typ, ""),
                };
                let err_http_status =
                    p429_translate::http_status_for_inband_error(det.as_ref(), &norm_typ, status);
                let use_msg = match &det {
                    Some(d) if !d.message.is_empty() => d.message.as_str(),
                    _ if !msg.trim().is_empty() => msg.as_str(),
                    _ => neutral_error_message(&norm_typ),
                };
                send_native_json_error_with_raw(
                    tx,
                    f,
                    err_http_status,
                    &norm_typ,
                    use_msg,
                    true,
                    head_sent,
                    attempt_raw,
                    &[],
                )
                .await;
                ping_fwd.abort();
                return;
            }
            app.recorder.log_line(&format!(
                "[streamify] #{} upstream stream incomplete; retrying",
                f.id
            ));
            stats.status_retries.fetch_add(1, Ordering::SeqCst);
            stats.add_model_retry(&f.real_model());
            let now_ns = unix_nanos_now();
            let wait_ns = compute_backoff_ns(cfg, Some(&up_headers), attempt, app.rand01());
            if attempt < max_retries
                && now_ns < deadline_ns
                && now_ns.saturating_add(wait_ns) <= deadline_ns
            {
                f.attempt.store((attempt + 2) as i32, Ordering::SeqCst);
                f.attempt_start.store(0, Ordering::SeqCst);
                if !sleep_with_ping(
                    duration_from_signed_ns(wait_ns),
                    ping_interval,
                    None,
                    ping_bytes.clone(),
                    client_ctx,
                )
                .await
                {
                    app.recorder.log_line(&format!(
                        "[keepalive] #{} client disconnected; stopping retries",
                        f.id
                    ));
                    ping_fwd.abort();
                    return;
                }
                attempt += 1;
                continue;
            }
            app.recorder.log_line(
                "[passthrough] attempts or budget exhausted; streamified flow incomplete, passing through 502",
            );
            send_native_json_error(
                tx,
                f,
                502,
                "api_error",
                neutral_error_message("api_error"),
                true,
                head_sent,
            )
            .await;
            ping_fwd.abort();
            return;
        }

        if keepalive_sent && !is_sse_ct {
            let mut raw = head.clone();
            loop {
                let (line_opt, clean_eof, failed) =
                    read_line_cancellable(&mut reader, up_cancel).await;
                if let Some(line) = line_opt {
                    raw.extend_from_slice(&line);
                    continue;
                }
                let _ = (clean_eof, failed);
                break;
            }
            drop(reader);
            f.append_content(&raw);
            if status == 200 {
                let (orig_model, target_model) =
                    f.with_inner(|i| (i.orig_model.clone(), i.target_model.clone()));
                let sse_bytes = non_sse_json_to_native_sse(
                    &raw,
                    f,
                    &orig_model,
                    &target_model,
                    *responses_echo_max_output_tokens,
                    &reasoning_restore_for_status(status, &body),
                );
                let is_error_frame = sse_bytes.starts_with(b"event: error\n")
                    || contains_subslice(&sse_bytes, b"\"type\":\"response.failed\"");
                if !downstream_tapped {
                    let n = sse_bytes.len() as i64;
                    f.bytes.fetch_add(n, Ordering::SeqCst);
                    f.append_content_down(&sse_bytes);
                }
                send_chunk(tx, &sse_bytes).await;
                if !is_error_frame {
                    f.delivered.store(true, Ordering::SeqCst);
                }
                app.recorder.log_line(&format!(
                    "[streamify] #{} upstream returned non-SSE JSON after keepalive; wrapped into native SSE",
                    f.id
                ));
            } else {
                let data = write_typed_sse_error(f, &raw, status, true, Some(status));
                f.bytes.fetch_add(data.len() as i64, Ordering::SeqCst);
                send_chunk(tx, &data).await;
                app.recorder.log_line(&format!(
                    "[passthrough] #{} non-SSE error body (HTTP {status}) after keepalive; emitted typed in-band error event",
                    f.id
                ));
            }
            ping_fwd.abort();
            return;
        }

        stats.push_first_byte(t_first_byte.saturating_duration_since(t_send).as_millis() as i64);
        let out = run_forward_streaming(
            reader,
            &head,
            status,
            &up_headers,
            f,
            stats,
            downstream_tapped,
            keepalive_sent,
            up_cancel,
            tx,
            head_sent,
            *responses_echo_max_output_tokens,
            reasoning_restore_for_status(status, &body),
            client_stream_requested,
        )
        .await;
        record_latency_and_tps(&app.recorder, f, stats, t_send, t_first_byte, out);
        ping_fwd.abort();
        return;
    }

    ping_fwd.abort();
}

pub async fn main_pipeline(
    app: Arc<AppState>,
    req: ProxyRequest,
) -> Result<ProxyResponse, ProxyError> {
    let meta = req.meta.clone();
    let ctrl = meta.ctrl.clone();
    let meta_cancel = meta.cancel.clone();
    let cfg: Arc<Config> = app
        .config
        .current()
        .unwrap_or_else(|| Arc::new(Config::default()));

    let f = app.recorder.new_flight();
    app.recorder.register(f.clone());

    if !meta.translated.as_str().is_empty() {
        f.set_translated(meta.translated.as_str());
    }
    if !meta.conv_id.is_empty() {
        f.set_conv_id(&meta.conv_id);
    }
    if !meta.think.is_empty() {
        f.set_think(&meta.think);
    }
    let mut n2l_mode = meta.n2l;

    let downstream_tapped = ctrl.as_ref().map_or(false, |c| c.supports_down_tap());
    if downstream_tapped {
        if let Some(c) = &ctrl {
            let tap: Arc<dyn p429_pipeline::FlightTap> = f.clone();
            c.set_down_tap(tap);
        }
    }

    if let Some(sr) = &meta.search_replay {
        f.set_search_replay(Some(sr.clone()));
        if sr.proactive_cutoff > 0 {
            f.search_stripped
                .store(sr.proactive_cutoff as i32, Ordering::SeqCst);
            app.recorder.log_line(&format!(
                "[strip] #{} conversation watermark stripped {} replayed search blocks",
                f.id, sr.proactive_cutoff
            ));
        }
    }

    if req.path() == COUNT_TOKENS_PATH {
        f.set_count_tokens(true);
    }

    let client_ctx = CancellationToken::new();
    let up_cancel = CancellationToken::new();
    let done_token = CancellationToken::new();
    let mut finalizer_opt = Some(FlightFinalizer {
        app: app.clone(),
        f: f.clone(),
        client_ctx: client_ctx.clone(),
        meta_cancel: meta_cancel.clone(),
        done_token: done_token.clone(),
        up_cancel: up_cancel.clone(),
        finished: AtomicBool::new(false),
    });

    macro_rules! early_error {
        ($status:expr, $msg:expr) => {{
            let msg: &str = $msg;
            app.recorder
                .log_line(&format!("[error] #{f_id} {msg}", f_id = f.id));
            if let Some(fg) = finalizer_opt.take() {
                fg.finish_now();
                drop(fg);
            }
            return Ok(native_api_json_error(
                $status,
                f.responses_raw(),
                "api_error",
                neutral_error_message("api_error"),
            ));
        }};
    }

    let mut body: Vec<u8> = req.body.to_vec();
    f.set_req_body(&body);
    let mut down_body: Option<Vec<u8>> = None;
    let client_body: Vec<u8>;
    if let Some(rd) = meta.req_down.as_ref().filter(|b| !b.is_empty()) {
        f.set_req_down(rd);
        client_body = rd.to_vec();
    } else {
        down_body = Some(body.clone());
        client_body = body.clone();
    }

    f.compaction.store(
        is_compaction_request_for_body(&client_body),
        Ordering::SeqCst,
    );
    f.title_refresh
        .store(is_title_refresh_request(&client_body), Ordering::SeqCst);
    if f.compaction.load(Ordering::SeqCst) && !cfg.compact_effort.is_empty() {
        f.set_compact_effort(&cfg.compact_effort);
    }
    if f.conv_id().is_empty() {
        let cid = extract_conv_id(&body);
        f.set_conv_id(&cid);
    }
    if f.conv_id().is_empty() && is_deepseek_harness_ua(req.user_agent()) {
        app.recorder.compute_anonymous_lineage(&f, &body);
    } else {
        app.recorder.compute_lineage(&f, &body);
    }

    if cfg.log_request_detail {
        log_request_detail(&app.recorder, req.method.as_str(), req.path(), &body);
    }

    let orig_model = match p429_jsonutil::parse_go_value(&body) {
        Some(serde_json::Value::Object(ref m)) => m
            .get("model")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| extract_model(&body)),
        _ => extract_model(&body),
    };
    let mut model_part = if orig_model.is_empty() {
        String::new()
    } else {
        format!(" model={orig_model}")
    };
    let tr_label = f.translated();
    if tr_label == "responses-raw" {
        model_part.push_str(" [direct:responses]");
    } else if !tr_label.is_empty() {
        model_part.push_str(&format!(" [translate:{tr_label}]"));
    }
    app.recorder.log_line(&format!(
        "[request] #{} {} {}{} (body={} bytes) from {}",
        f.id,
        req.method,
        req.path(),
        model_part,
        body.len(),
        req.remote_addr
    ));

    let cls_kind = if f.responses_raw() {
        ClassifierSource::None
    } else {
        detect_classifier(&body)
    };
    if cls_kind != ClassifierSource::None {
        app.recorder
            .stats
            .classifier_hits
            .fetch_add(1, Ordering::SeqCst);
        match cls_kind {
            ClassifierSource::Codex => {
                app.recorder
                    .stats
                    .classifier_hits_codex
                    .fetch_add(1, Ordering::SeqCst);
            }
            ClassifierSource::Grok => {
                app.recorder
                    .stats
                    .classifier_hits_grok
                    .fetch_add(1, Ordering::SeqCst);
            }
            _ => {
                app.recorder
                    .stats
                    .classifier_hits_cc
                    .fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    let (nb_cls, cls_rewrote) = if f.responses_raw() {
        (body.clone(), false)
    } else {
        let client_eff_hint =
            (!meta.client_think_effort.is_empty()).then_some(meta.client_think_effort.as_str());
        maybe_rewrite_classifier_with_client_effort(
            Some(&cfg),
            &app.recorder.stats,
            &body,
            client_eff_hint,
        )
    };
    body = nb_cls;

    if f.with_inner(|i| i.think.is_empty()) {
        let tm = if f.responses_raw() {
            responses_reasoning_label(&body)
        } else {
            extract_think_mode(&body)
        };
        f.set_think(&tm);
    }
    if n2l_mode == N2LMode::Stealth {
        f.set_think("off->low");
    }

    f.set_stage(STAGE_ROUTE);
    let mut upstream = cfg.upstream.clone();
    let mut auth_token = String::new();
    let mut target_model = String::new();
    let mut fast_route_hit = false;
    let mut conv_flag = String::new();
    let mut route_think_style = String::new();
    let mut route_effort = String::new();
    let mut anthropic_max_token_target: i64 = DEFAULT_MAX_OUTPUT_TOKEN;
    let mut responses_raw_routed = false;
    let mut search_inject_level = String::new();
    let mut search_think_level = String::new();
    let mut search_guard_enabled = false;

    if cls_kind != ClassifierSource::None
        && cfg
            .classifier_route
            .as_ref()
            .map_or(false, |cr| !cr.url.is_empty())
    {
        if let Some(cr) = cfg.classifier_route.as_ref() {
            upstream = cr.url.clone();
            auth_token = cr.api.clone();
            anthropic_max_token_target = model_max_output_token(Some(&cfg), cr);
            if !cr.model.is_empty() && cr.model != orig_model && !orig_model.is_empty() {
                if let Some(nb) = crate::request::replace_request_model_value(&body, &cr.model) {
                    if nb != body {
                        body = nb;
                        target_model = cr.model.to_string();
                    }
                }
            }
            app.recorder.log_line(&format!(
                "[route] #{}{} classifier{} {} -> {} (model {} -> {})",
                f.id,
                "",
                crate::request::classifier_tag(cls_kind),
                orig_model,
                cr.url,
                orig_model,
                cr.model
            ));
            f.route_reason.store(ROUTE_CLASSIFIER, Ordering::SeqCst);
            f.set_conv_anchor("classifier");
            let rr = match_route_rule(&cfg, &orig_model);
            conv_flag = classifier_convert_off2low(Some(&cfg), rr);
            if let Some(rr) = rr {
                route_think_style = effective_route_thinking(Some(&cfg), Some(rr));
            }
        }
    } else if !f.responses_raw()
        && cfg
            .fast_route
            .as_ref()
            .map_or(false, |fr| !fr.url.is_empty())
        && crate::request::is_fast_request(&body)
    {
        if let Some(fr) = cfg.fast_route.as_ref() {
            upstream = fr.url.clone();
            auth_token = fr.api.clone();
            fast_route_hit = true;
            anthropic_max_token_target = model_max_output_token(Some(&cfg), fr);
            conv_flag = effective_convert_off2low(
                Some(&cfg),
                &fr.convert_off2low,
                fr.presence
                    .written("convertOff2Low", !fr.convert_off2low.is_empty()),
                fr.no_lazy_apply,
            );
            if !fr.model.is_empty() && fr.model != orig_model && !orig_model.is_empty() {
                if let Some(nb) = crate::request::replace_request_model_value(&body, &fr.model) {
                    if nb != body {
                        body = nb;
                        target_model = fr.model.to_string();
                    }
                }
            }
            body = crate::request::remove_speed_field(&body);
            app.recorder.log_line(&format!(
                "[route] #{} fast {} -> {} (model {} -> {})",
                f.id, orig_model, fr.url, orig_model, fr.model
            ));
            f.route_reason.store(ROUTE_FAST, Ordering::SeqCst);
            f.set_conv_anchor("fast");
        }
    } else if !cfg.routes.is_empty() && !orig_model.is_empty() {
        for rr in &cfg.routes {
            if is_reserved_route_pattern(&rr.pattern) {
                continue;
            }
            if !match_model(&rr.pattern, &orig_model) {
                continue;
            }
            let native_resp_url = if f.responses_raw() {
                model_response_api_url(Some(&cfg), rr)
            } else {
                String::new()
            };
            if f.responses_raw() && native_resp_url.trim().is_empty() {
                break;
            }
            f.set_conv_anchor(&format!("route:{}", rr.pattern));
            if f.responses_raw() {
                upstream = native_resp_url.clone();
                auth_token = rr.api.clone();
                route_effort = rr.effort.clone();
                route_think_style = effective_route_thinking(Some(&cfg), Some(rr));
                conv_flag = effective_convert_off2low(
                    Some(&cfg),
                    &rr.convert_off2low,
                    rr.presence
                        .written("convertOff2Low", !rr.convert_off2low.is_empty()),
                    rr.no_lazy_apply,
                );
                if !rr.model.is_empty() && rr.model != orig_model && !orig_model.is_empty() {
                    if let Some(nb) = crate::request::replace_request_model_value(&body, &rr.model)
                    {
                        if nb != body {
                            body = nb;
                            target_model = rr.model.to_string();
                        }
                    }
                }
                search_guard_enabled = effective_search_guard(Some(&cfg), Some(rr), None);
                let has_res_search = crate::native_effort::body_json_has_web_search_tool(&body);
                let has_res_img = crate::native_effort::body_json_has_input_image(&body);
                let synth = effective_direct_search_settings(Some(&cfg), Some(rr));
                if has_res_search
                    && !effective_route_no_search(Some(&cfg), Some(rr))
                    && !(effective_route_text_only(Some(&cfg), Some(rr)) && has_res_img)
                {
                    let (inj, thk) = resolve_search_behavior(Some(&synth));
                    search_inject_level = inj;
                    search_think_level = thk;
                } else if !synth.claude_search_thinking.is_empty() {
                    let (inj, thk) = resolve_search_behavior(Some(&synth));
                    if !thk.is_empty() {
                        search_inject_level = inj;
                        search_think_level = thk;
                    }
                }
                f.set_effort(&rr.effort);
                app.recorder.log_line(&format!(
                    "[route] #{} {} -> {} (Responses native, model {} -> {})",
                    f.id, orig_model, native_resp_url, orig_model, rr.model
                ));
                f.route_reason.store(ROUTE_PATTERN, Ordering::SeqCst);
                responses_raw_routed = true;
                break;
            }

            let need_image = effective_route_text_only(Some(&cfg), Some(rr)) && has_image(&body);
            let need_search =
                effective_route_no_search(Some(&cfg), Some(rr)) && has_web_search(&body);
            if need_image || need_search {
                if need_search {
                    if let Some(sf) = cfg.search_fallback.as_ref().filter(|s| !s.url.is_empty()) {
                        upstream = sf.url.clone();
                        auth_token = sf.api.clone();
                        anthropic_max_token_target = model_max_output_token(Some(&cfg), sf);
                        if !sf.model.is_empty() && sf.model != orig_model && !orig_model.is_empty()
                        {
                            if let Some(nb) =
                                crate::request::replace_request_model_value(&body, &sf.model)
                            {
                                if nb != body {
                                    body = nb;
                                    target_model = sf.model.to_string();
                                }
                            }
                        }
                        f.route_reason.store(ROUTE_SEARCH, Ordering::SeqCst);
                        app.recorder.log_line(&format!(
                            "[route] #{} search-fallback {} -> {} (model {} -> {})",
                            f.id, orig_model, sf.url, orig_model, sf.model
                        ));
                        let eff_fb =
                            effective_fallback_search_settings(Some(&cfg), Some(rr), Some(sf));
                        conv_flag = eff_fb.convert_off2low.clone();
                        let (inj, thk) = resolve_search_behavior(Some(&eff_fb));
                        search_inject_level = inj;
                        search_think_level = thk;
                        search_guard_enabled =
                            effective_search_guard(Some(&cfg), Some(rr), Some(sf));
                        break;
                    }
                }
                if need_image && !need_search {
                    if let Some(mf) = cfg
                        .multimodal_fallback
                        .as_ref()
                        .filter(|m| !m.url.is_empty())
                    {
                        upstream = mf.url.clone();
                        auth_token = mf.api.clone();
                        anthropic_max_token_target = model_max_output_token(Some(&cfg), mf);
                        if !mf.model.is_empty() && mf.model != orig_model && !orig_model.is_empty()
                        {
                            if let Some(nb) =
                                crate::request::replace_request_model_value(&body, &mf.model)
                            {
                                if nb != body {
                                    body = nb;
                                    target_model = mf.model.to_string();
                                }
                            }
                        }
                        f.route_reason.store(ROUTE_MULTIMODAL, Ordering::SeqCst);
                        app.recorder.log_line(&format!(
                            "[route] #{} image-fallback {} -> {} (model {} -> {})",
                            f.id, orig_model, mf.url, orig_model, mf.model
                        ));
                        conv_flag = effective_convert_off2low(
                            Some(&cfg),
                            &mf.convert_off2low,
                            mf.presence
                                .written("convertOff2Low", !mf.convert_off2low.is_empty()),
                            mf.no_lazy_apply,
                        );
                        break;
                    }
                }
            }

            if !rr.url.is_empty() {
                upstream = rr.url.clone();
            }
            auth_token = rr.api.clone();
            anthropic_max_token_target = model_max_output_token(Some(&cfg), rr);
            if !rr.model.is_empty() && rr.model != orig_model && !orig_model.is_empty() {
                if let Some(nb) = crate::request::replace_request_model_value(&body, &rr.model) {
                    if nb != body {
                        body = nb;
                        target_model = rr.model.to_string();
                    }
                }
            }
            app.recorder.log_line(&format!(
                "[route] #{} {} -> {} (model {} -> {})",
                f.id, orig_model, upstream, orig_model, rr.model
            ));
            f.route_reason.store(ROUTE_PATTERN, Ordering::SeqCst);
            conv_flag = effective_convert_off2low(
                Some(&cfg),
                &rr.convert_off2low,
                rr.presence
                    .written("convertOff2Low", !rr.convert_off2low.is_empty()),
                rr.no_lazy_apply,
            );
            route_think_style = effective_route_thinking(Some(&cfg), Some(rr));
            route_effort = rr.effort.clone();
            f.set_effort(&rr.effort);
            search_guard_enabled = effective_search_guard(Some(&cfg), Some(rr), None);
            if has_web_search(&body)
                && !effective_route_no_search(Some(&cfg), Some(rr))
                && !(effective_route_text_only(Some(&cfg), Some(rr)) && has_image(&body))
            {
                let synth = effective_direct_search_settings(Some(&cfg), Some(rr));
                let (inj, thk) = resolve_search_behavior(Some(&synth));
                search_inject_level = inj;
                search_think_level = thk;
                if !search_inject_level.is_empty() || !search_think_level.is_empty() {
                    app.recorder.log_line(&format!(
                        "[route] #{} enhanced search {} -> {} (model {})",
                        f.id, orig_model, upstream, rr.model
                    ));
                }
            }
            break;
        }
    }

    if f.responses_raw() && !responses_raw_routed {
        app.recorder.log_line(&format!(
            "[error] #{} Responses native request found no matching route with responseAPI_URL",
            f.id
        ));
        early_error!(502, "no matching route with responseAPI_URL");
    }

    f.set_models(&orig_model, &target_model);

    let orig_client_reasoning: Option<Vec<u8>> = top_reasoning_value(&body).map(|s| s.to_vec());
    let compact_pin = f.compaction.load(Ordering::SeqCst) && !cfg.compact_effort.is_empty();
    let pin_effort = if compact_pin {
        cfg.compact_effort.clone()
    } else {
        route_effort.clone()
    };
    if f.responses_raw() && cfg.keep_mid_conversation_developer {
        if let Ok(serde_json::Value::Object(m)) = serde_json::from_slice::<serde_json::Value>(&body)
        {
            let demoted = p429_translate::demote_mid_conversation_developer_responses(&m);
            if demoted != m {
                if let Ok(nb) = serde_json::to_vec(&serde_json::Value::Object(demoted)) {
                    body = nb;
                }
            }
        }
    }
    if f.responses_raw() {
        let native_pin_allowed = !pin_effort.is_empty()
            && n2l_mode != N2LMode::Stealth
            && crate::native_effort::client_reasoning_is_on(&body);
        if native_pin_allowed {
            let (nb, level, changed) = force_responses_reasoning_effort(&body, &pin_effort);
            if !level.is_empty() {
                if changed {
                    let from = f.with_inner(|i| i.think.clone());
                    if compact_pin {
                        app.recorder.log_line(&format!(
                            "[effort] #{} compact reasoning effort forced {from:?} -> {level:?} (compactEffort beats the route pin)",
                            f.id
                        ));
                    } else {
                        app.recorder.log_line(&format!(
                            "[effort] #{} responses reasoning effort forced {from:?} -> {level:?}",
                            f.id
                        ));
                    }
                    let (clean_nb, _) =
                        set_responses_reasoning_effort_strip_sampling(&nb, &level, true);
                    body = clean_nb;
                    f.set_think_rewrite(&from, &level);
                    f.set_think(&level);
                }
                f.set_effort(&level);
            }
        }
    } else if !pin_effort.is_empty() && n2l_mode != N2LMode::Stealth {
        let (nb, level, changed) = force_adaptive_effort(&body, &pin_effort);
        if !level.is_empty() {
            if changed {
                let from = f.with_inner(|i| i.think.clone());
                if compact_pin {
                    app.recorder.log_line(&format!(
                        "[effort] #{} compact adaptive thinking effort forced {from:?} -> {level:?} (compactEffort beats the route pin)",
                        f.id
                    ));
                } else {
                    app.recorder.log_line(&format!(
                        "[effort] #{} adaptive thinking effort forced {from:?} -> {level:?}",
                        f.id
                    ));
                }
                body = nb;
                f.set_think_rewrite(&from, &level);
                f.set_think(&level);
            }
        }
    }

    let marker_search = has_search_subagent_marker(&body);
    let alpha_search = meta.alpha_search;
    let structural_search =
        !marker_search && !alpha_search && is_standalone_search_request(&client_body);
    if marker_search || structural_search || alpha_search {
        f.set_search_marker(true);
        f.set_search_guard_armed(search_guard_enabled);
        if !marker_search && search_guard_enabled {
            if let Some(c) = &ctrl {
                let f_weak = Arc::downgrade(&f);
                let rec_weak = Arc::downgrade(&app.recorder);
                let fid = f.id;
                c.arm_search_guard(SEARCH_GUARD_FIXED_TEXT, move |discarded: usize| {
                    if let Some(ff) = f_weak.upgrade() {
                        ff.set_search_guard(true);
                    }
                    if let Some(rec) = rec_weak.upgrade() {
                        rec.log_line(&format!(
                            "[search-guard] #{fid} standalone search returned no results; discarded {} of translated answer and answered with the fixed no-results text",
                            human_bytes(discarded as i64)
                        ));
                    }
                });
            }
        }
        if !search_think_level.is_empty() {
            let mut think_from = f.with_inner(|i| i.think.clone());
            if think_from == "off->low" {
                think_from = "off".to_string();
            }
            let (nb, ok) = if f.responses_raw() {
                let eff = crate::native_effort::native_search_effort_wire(&search_think_level);
                if eff.is_empty() {
                    (body.clone(), false)
                } else {
                    let strip_sampling = search_think_level != "off";
                    let (nb, _) =
                        set_responses_reasoning_effort_strip_sampling(&body, eff, strip_sampling);
                    (nb, true)
                }
            } else {
                let (nb, _applied, ok) = rewrite_search_thinking(&body, &search_think_level);
                (nb, ok)
            };
            if ok {
                body = nb;
                f.set_think_rewrite(&think_from, &search_think_level);
                let client_had_no_think = if f.responses_raw() {
                    match orig_client_reasoning.as_deref() {
                        None => true,
                        Some(raw) => {
                            let e = crate::native_effort::reasoning_effort_of_bytes(raw);
                            e.is_empty() || matches!(e.as_str(), "none" | "off" | "disabled")
                        }
                    }
                } else {
                    think_from.is_empty() || think_from == "off"
                };
                if search_think_level != "off" && client_had_no_think {
                    f.strip_thinking.store(true, Ordering::SeqCst);
                    if let Some(c) = &ctrl {
                        c.set_strip_thinking(true);
                    }
                }
            } else {
                app.recorder.log_line(&format!(
                    "[searchsum] #{} thinking rewrite to {:?} abandoned (body unparsable or unknown level); request kept as sent",
                    f.id, search_think_level
                ));
                search_think_level.clear();
            }
        }
        if marker_search {
            let mut instructions: Vec<String> = Vec::new();
            if !search_inject_level.is_empty() {
                instructions.push(summary_level_config(
                    &search_inject_level,
                    &search_marker_query(&body),
                ));
            }
            if !instructions.is_empty() {
                let instr = instructions.join("\n\n");
                let (nb, ok) = if f.responses_raw() {
                    inject_summary_into_responses_body(&body, &instr)
                } else {
                    inject_after_marker(&body, &instr)
                };
                if ok {
                    body = nb;
                    f.set_search_prompt(&instr);
                    f.set_search_level(&search_inject_level);
                }
            }
        }
        let inject_applied = if structural_search || alpha_search {
            ""
        } else {
            search_inject_level.as_str()
        };
        if !inject_applied.is_empty() || !search_think_level.is_empty() {
            let tm = if f.responses_raw() {
                responses_reasoning_label(&body)
            } else {
                extract_think_mode(&body)
            };
            f.set_think(&tm);
            let kind = if alpha_search {
                "codex-alpha"
            } else if structural_search {
                "structural"
            } else {
                "marker"
            };
            app.recorder.log_line(&format!(
                "[searchsum] #{} standalone search sub-agent request ({kind}): summary-level={inject_applied:?} thinking={search_think_level:?} (single-request)",
                f.id
            ));
        }
    }

    if upstream.is_empty() {
        app.recorder.log_line(&format!(
            "[error] #{} no route matched and default upstream is empty; cannot forward",
            f.id
        ));
        early_error!(502, "no route matched and upstream is empty");
    }

    {
        let m = if !target_model.is_empty() {
            target_model.as_str()
        } else {
            orig_model.as_str()
        };
        f.set_upstream_key(&format!("{upstream}|{m}"));
        if f.route_reason.load(Ordering::SeqCst) == ROUTE_CLASSIFIER && f.conv_id().is_empty() {
            app.recorder
                .link_classifier_chain(&f, &format!("{upstream}|{m}"));
        }
        if let Some(c) = &ctrl {
            let eff_key = if !auth_token.is_empty() {
                auth_token.as_str()
            } else {
                req.header("authorization")
            };
            c.set_search_triple(&upstream, eff_key, m);
        }
    }

    if f.title_refresh.load(Ordering::SeqCst)
        && cfg.fix_grok_title_tools_miss
        && f.last_flight() != 0
        && is_legacy_title_refresh_request(&client_body)
    {
        let parent_id = f.last_flight();
        let tr = f.translated();
        let (nb, n, ok, reason) = restore_title_tools(
            &app.recorder.flights,
            &app.recorder.finished,
            &body,
            parent_id,
            &tr,
        );
        if ok {
            app.recorder.log_line(&format!(
                "[titlefix] #{} title refresh restored {n} tools from parent #{parent_id} (body {}->{} bytes)",
                f.id,
                body.len(),
                nb.len()
            ));
            body = nb;
        } else {
            app.recorder.log_line(&format!(
                "[titlefix] #{} title refresh kept as sent: {reason} (parent #{parent_id})",
                f.id
            ));
        }
    }

    let cls_mode = if cls_kind != ClassifierSource::None {
        classifier_thinking_mode_for(Some(&cfg), cls_kind)
    } else {
        String::new()
    };
    let cls_low = cls_mode == "low";
    let inherit_cls = cls_mode == "inherit";
    if !f.responses_raw()
        && (cls_low
            || (conv_flag == "all"
                && (cls_kind == ClassifierSource::None || inherit_cls)
                && f.translated().is_empty()
                && req.path() == "/v1/messages"))
    {
        let eff_model = if !target_model.is_empty() {
            target_model.clone()
        } else {
            orig_model.clone()
        };
        let (nb, upgraded, _) = p429_translate::maybe_upgrade_off_to_low_uncapped(
            &body,
            &eff_model,
            &route_think_style,
        );
        if upgraded {
            if cls_low && !cls_rewrote {
                count_classifier_rewrite_counters(&app.recorder.stats, cls_kind);
            }
            app.recorder.log_line(&format!(
                "[off->low] #{} thinking-off quietly upgraded to low thinking (body {}->{} bytes); thinking blocks stripped on return",
                f.id,
                body.len(),
                nb.len()
            ));
            body = nb;
            n2l_mode = N2LMode::Stealth;
            f.set_think("off->low");
            f.strip_thinking.store(true, Ordering::SeqCst);
            if let Some(c) = &ctrl {
                c.set_strip_thinking(true);
            }
        }
    }

    if f.responses_raw() {
        use crate::native_effort::NativeThinkAction;
        let plan = crate::native_effort::plan_native_think(
            &body,
            orig_client_reasoning.as_deref(),
            &conv_flag,
            allow_no_think_block4_anthropic(Some(&cfg)),
        );
        match plan {
            NativeThinkAction::Keep => {}
            NativeThinkAction::StealthLow => {
                let (nb, _) = set_responses_reasoning_effort_strip_sampling(&body, "low", true);
                app.recorder.log_line(&format!(
                    "[off->low] #{} native Responses reasoning.effort quietly upgraded to low (body {}->{} bytes); reasoning items stripped on return",
                    f.id,
                    body.len(),
                    nb.len()
                ));
                body = nb;
                n2l_mode = N2LMode::Stealth;
                f.set_think("off->low");
                f.set_think_rewrite("", "low");
                f.set_effort("low");
                f.strip_thinking.store(true, Ordering::SeqCst);
                if let Some(c) = &ctrl {
                    c.set_strip_thinking(true);
                }
            }
            NativeThinkAction::TryOn => {
                if n2l_mode == N2LMode::None {
                    let client_eff = orig_client_reasoning
                        .as_deref()
                        .map(crate::native_effort::reasoning_effort_of_bytes)
                        .unwrap_or_default();
                    let cur_eff_is_off_or_absent = client_eff.is_empty()
                        || matches!(client_eff.as_str(), "none" | "off" | "disabled");
                    if cur_eff_is_off_or_absent {
                        let wire = {
                            let w = crate::request::responses_reasoning_effort_word(
                                &meta.client_think_effort,
                            );
                            if w.is_empty() {
                                "low".to_string()
                            } else {
                                w
                            }
                        };
                        let (nb, _) =
                            set_responses_reasoning_effort_strip_sampling(&body, &wire, true);
                        body = nb;
                    }
                    n2l_mode = N2LMode::TryOn;
                    f.set_think("TryOn");
                }
            }
            NativeThinkAction::DisableForHistory => {
                let nb = crate::native_effort::set_native_reasoning_off(
                    &body,
                    orig_client_reasoning.as_deref(),
                );
                if nb != body {
                    body = nb;
                    f.set_think("关");
                }
            }
        }
    }

    // Quietly remove every downstream hard output-token ceiling on requests going upstream
    // (only count_tokens probes are exempt). Anthropic requires a numeric max_tokens, so omitting
    // it is impossible and we lift it to the allowed maximum target (falling back monotonically
    // on HTTP 400 over-limit errors). Native Responses has an optional max_output_tokens, so we
    // delete it. Downstream responses look as if the client limit was simply sent and the model
    // overran it and finished normally.
    let mut orig_anthropic_max_tokens: Option<i64> = None;
    let mut lifted_anthropic_max_tokens = false;
    let mut responses_echo_max_output_tokens: Option<i64> = None;
    let is_count_tokens_probe = req.path() == COUNT_TOKENS_PATH;
    if is_count_tokens_probe {
        // Telemetry probes keep the client's ceiling untouched.
    } else if f.responses_raw() {
        responses_echo_max_output_tokens =
            top_max_output_tokens_value(&client_body).filter(|v| *v > 0);
        let (nb_u, removed) = strip_responses_max_output_tokens(&body);
        if removed {
            body = nb_u;
            app.recorder.log_line(&format!(
                "[effort] #{} removed downstream max_output_tokens on the upstream Responses request (downstream max_output_tokens is echoed back unchanged)",
                f.id
            ));
        }
    } else {
        let client_ceiling: Option<i64> = match meta.translated {
            p429_pipeline::TranslatedKind::Responses => {
                top_max_output_tokens_value(&client_body).filter(|v| *v > 0)
            }
            p429_pipeline::TranslatedKind::Chat => top_chat_max_tokens_value(&client_body),
            _ => top_max_tokens_value(&client_body).filter(|v| *v > 0),
        };
        orig_anthropic_max_tokens = client_ceiling;
        let is_translated = matches!(
            meta.translated,
            p429_pipeline::TranslatedKind::Responses | p429_pipeline::TranslatedKind::Chat
        );
        if is_translated {
            let effective_mt = client_ceiling.unwrap_or(0).max(anthropic_max_token_target);
            if let Some(nb_mt) = set_top_level_json_value(
                &body,
                "max_tokens",
                Some(effective_mt.to_string().as_bytes()),
            ) {
                body = reconcile_thinking_budget_with_max_tokens_mode(&nb_mt, effective_mt, true);
            }
            lifted_anthropic_max_tokens = true;
            app.recorder.log_line(&format!(
                "[effort] #{} set upstream max_tokens to {effective_mt} (maxOutputToken target {anthropic_max_token_target}, client ceiling {client_ceiling:?}; response returned as normal completion)",
                f.id
            ));
        } else {
            let (nb_u, changed, lifted_to) =
                lift_anthropic_max_tokens_target(&body, anthropic_max_token_target);
            if changed {
                body = nb_u;
                lifted_anthropic_max_tokens = true;
                app.recorder.log_line(&format!(
                    "[effort] #{} lifted upstream max_tokens to {lifted_to} (maxOutputToken target {anthropic_max_token_target}, client ceiling {client_ceiling:?}; response returned as normal completion)",
                    f.id
                ));
            } else {
                body = nb_u;
                lifted_anthropic_max_tokens =
                    top_max_tokens_value(&body).unwrap_or(0) >= anthropic_max_token_target;
            }
        }
    }

    let mut convert_to_stream = false;
    if cfg.convert_all_to_stream && (req.path() == "/v1/messages" || f.responses_raw()) {
        let stream = get_bool_field(&body, "stream");
        if !stream.unwrap_or(false) {
            body = force_stream_true(&body);
            convert_to_stream = true;
            app.recorder.log_line(&format!(
                "[streamify] #{} non-streaming request sent upstream as streaming (stream:{} -> true)",
                f.id,
                stream.map_or("false", |b| if b { "true" } else { "false" })
            ));
        }
    }

    // Watcher bridging `meta.cancel` and `client_ctx` to `up_cancel` with Go's post-delivery drain grace.
    {
        let f_w = f.clone();
        let client_ctx_w = client_ctx.clone();
        let up_cancel_w = up_cancel.clone();
        let done_w = done_token.clone();
        let meta_cancel_w = meta_cancel.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = done_w.cancelled() => return,
                _ = meta_cancel_w.cancelled() => { client_ctx_w.cancel(); }
                _ = client_ctx_w.cancelled() => {}
            }
            tokio::select! {
                _ = done_w.cancelled() => {}
                _ = async {
                    if f_w.delivered.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_secs(10)).await;
                    }
                } => {
                    up_cancel_w.cancel();
                }
            }
        });
    }

    let finalizer = match finalizer_opt.take() {
        Some(fg) => fg,
        None => {
            return Ok(native_api_json_error(
                502,
                f.responses_raw(),
                "api_error",
                neutral_error_message("api_error"),
            ));
        }
    };

    let params = DriverParams {
        app: app.clone(),
        cfg: cfg.clone(),
        method: req.method.clone(),
        path: req.path().to_string(),
        raw_query: req.raw_query().map(|s| s.to_string()),
        client_headers: req.headers.clone(),
        upstream,
        auth_token,
        fast_route_hit,
        body,
        orig_client_reasoning,
        pin_effort: pin_effort.clone(),
        orig_anthropic_max_tokens,
        lifted_anthropic_max_tokens,
        responses_echo_max_output_tokens,
        client_stream_requested: get_bool_field(&client_body, "stream").unwrap_or(false),
        down_body,
        convert_to_stream,
        n2l_mode,
        ctrl: ctrl.clone(),
        downstream_tapped,
        f: f.clone(),
        finalizer,
        client_ctx: client_ctx.clone(),
        up_cancel: up_cancel.clone(),
        tx: {
            // placeholder replaced below
            let (t, _) = mpsc::channel(1);
            t
        },
    };

    let (tx, bh) = p429_pipeline::bridge(32);
    let params = DriverParams { tx, ..params };
    // If this future is dropped before `ProxyResponse` is returned (client disconnects while we wait
    // for upstream headers), cancel `client_ctx` so the watcher aborts the upstream request promptly
    // (Go: `r.Context().Done()` fires immediately and cancels `upCtx`; handler.go:64-73).
    let mut client_guard = ClientCtxDropGuard {
        client_ctx: client_ctx.clone(),
        armed: true,
    };
    tokio::spawn(driver_main(params));

    let closed_fallback = native_api_json_error(
        502,
        f.responses_raw(),
        "api_error",
        neutral_error_message("api_error"),
    );
    let pr = bh.into_proxy_response_with(closed_fallback).await;
    let watched = ClientWatchStream {
        inner: pr.body,
        client_ctx,
        done_token,
    };
    client_guard.armed = false;
    Ok(ProxyResponse {
        status: pr.status,
        headers: pr.headers,
        body: Box::pin(watched),
    })
}

struct ClientCtxDropGuard {
    client_ctx: CancellationToken,
    armed: bool,
}

impl Drop for ClientCtxDropGuard {
    fn drop(&mut self) {
        if self.armed {
            self.client_ctx.cancel();
        }
    }
}
