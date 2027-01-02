//! Forwarding, retry/backoff policy, peeking, SSE helpers, stream-to-JSON rebuild, and stats taps
//! (`internal/proxy/forward.go`).

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::{Bytes, BytesMut};
use futures::StreamExt;
use http::{header::HeaderValue, HeaderMap};
use p429_config::Config;
use p429_pipeline::{ByteSink, ByteStream};
use p429_recorder::{
    is_empty_args_json, parse_non_stream_usage, parse_responses_stream_stats,
    parse_responses_tool_done, parse_responses_tool_start, parse_sse_stats, parse_tool_args_delta,
    parse_tool_block_stop, parse_tool_call_start, rollback_usage_stats, Flight, LiveStats,
    OpenToolCall, UsageAccumulator,
};
use p429_translate::ThinkingStripper;
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::request::{contains_subslice, rewrite_response_model};
use crate::search_guard::{
    content_blocks_only_empty_search_results, is_empty_search_result_start_line, SearchGuardUsage,
    SearchGuardWriter, SEARCH_GUARD_FIXED_TEXT,
};

pub const COUNT_TOKENS_PATH: &str = "/v1/messages/count_tokens";

pub fn unix_secs_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn unix_nanos_now() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos().min(i64::MAX as u128) as i64,
        Err(e) => -((e.duration().as_nanos().min(i64::MAX as u128)) as i64),
    }
}

pub fn should_retry(cfg: &Config, code: u16) -> bool {
    should_retry_with(cfg, code)
}

pub fn should_retry_with(cfg: &Config, code: u16) -> bool {
    should_retry_i64(cfg, code as i64)
}

pub fn should_retry_i64(cfg: &Config, code: i64) -> bool {
    cfg.retry_status_codes.iter().any(|&rc| rc == code)
}

pub fn deterministic_4xx_with(cfg: &Config, code: u16) -> bool {
    (400..500).contains(&code)
        && code != 408
        && code != 425
        && code != 429
        && !should_retry_with(cfg, code)
}

pub fn deterministic_4xx(cfg: &Config, code: u16) -> bool {
    deterministic_4xx_with(cfg, code)
}

pub fn deterministic_4xx_codes(code: u16) -> bool {
    (400..500).contains(&code) && code != 408 && code != 425 && code != 429
}

#[allow(non_snake_case)]
pub fn deterministic4xx(cfg: &Config, code: u16) -> bool {
    deterministic_4xx_with(cfg, code)
}

/// Core Go `computeBackoff` returning signed nanoseconds (`time.Duration`).
/// Negative `Retry-After` integers produce negative durations, matching Go.
pub fn compute_backoff_ra(
    cfg: &Config,
    retry_after: Option<&str>,
    attempt: i64,
    rand01: f64,
) -> i64 {
    if cfg.respect_retry_after {
        if let Some(ra) = retry_after {
            if !ra.is_empty() {
                if let Ok(secs) = ra.parse::<i64>() {
                    return secs.wrapping_mul(1_000_000_000);
                }
            }
        }
    }
    let mut backoff_sec = cfg.base_delay_s * (2.0f64).powf(attempt as f64);
    if backoff_sec > cfg.max_delay_s {
        backoff_sec = cfg.max_delay_s;
    }
    let jitter = backoff_sec * 0.3 * rand01;
    ((backoff_sec + jitter) * 1_000_000_000.0) as i64
}

pub fn duration_from_signed_ns(ns: i64) -> Duration {
    if ns <= 0 {
        Duration::ZERO
    } else {
        Duration::from_nanos(ns as u64)
    }
}

pub fn compute_backoff_ns(
    cfg: &Config,
    headers: Option<&HeaderMap>,
    attempt: i64,
    rand01: f64,
) -> i64 {
    let ra = headers
        .and_then(|h| h.get(http::header::RETRY_AFTER))
        .and_then(|v| v.to_str().ok());
    compute_backoff_ra(cfg, ra, attempt, rand01)
}

pub fn compute_backoff_with(
    cfg: &Config,
    headers: Option<&HeaderMap>,
    attempt: i64,
    rand01: f64,
) -> Duration {
    duration_from_signed_ns(compute_backoff_ns(cfg, headers, attempt, rand01))
}

pub fn compute_backoff(cfg: &Config, headers: Option<&HeaderMap>, attempt: i64) -> Duration {
    compute_backoff_with(cfg, headers, attempt, rand::random::<f64>())
}

pub fn copy_headers(dst: &mut HeaderMap, src: &HeaderMap) {
    for key in src.keys() {
        let ks = key.as_str();
        if ks.eq_ignore_ascii_case("connection")
            || ks.eq_ignore_ascii_case("keep-alive")
            || ks.eq_ignore_ascii_case("transfer-encoding")
            || ks.eq_ignore_ascii_case("upgrade")
            || ks.eq_ignore_ascii_case("content-length")
            || ks.eq_ignore_ascii_case("host")
        {
            continue;
        }
        for v in src.get_all(key).iter() {
            dst.append(key.clone(), v.clone());
        }
    }
}

/// Filters upstream response headers on the proxy -> downstream side so vendor-identifying or
/// cookie headers never leak to downstream clients. Hop-by-hop headers are already skipped by
/// `copy_headers`. Preserves protocol headers (`content-type`, `request-id`, `anthropic-ratelimit-*`)
/// and explicit `fast_route` `anthropic-fast-*` headers injected only on real `fast_route` hits.
pub fn filter_downstream_response_headers(h: &mut HeaderMap) {
    let to_remove: Vec<http::HeaderName> = h
        .keys()
        .filter(|k| {
            let kl = k.as_str().to_ascii_lowercase();
            matches!(
                kl.as_str(),
                "server" | "set-cookie" | "via" | "anthropic-organization-id"
            ) || kl.starts_with("x-msh-")
                || kl.starts_with("x-kimi-")
                || kl.starts_with("moonshot-")
        })
        .cloned()
        .collect();
    for k in to_remove {
        h.remove(k);
    }
}

/// Rewrites upstream model slugs inside `data:` JSON error frames (`error.message` or
/// `response.error.message`) to the client's original model while leaving every other byte
/// (HTTP status, `error.type`/`code`, SSE event names, single-line framing) untouched.
fn sanitize_sse_error_lines(
    data: &[u8],
    orig_model: &str,
    target_model: &str,
    upstream_model: &str,
) -> Vec<u8> {
    if orig_model.is_empty() || !contains_subslice(data, b"data:") {
        return data.to_vec();
    }
    let base_slugs: Vec<&str> = [target_model, upstream_model]
        .into_iter()
        .filter(|s| !s.is_empty() && *s != orig_model)
        .collect();
    let base_hit = base_slugs
        .iter()
        .any(|s| contains_subslice(data, s.as_bytes()));
    if !base_hit && !contains_subslice(data, b"\"error\"") {
        return data.to_vec();
    }
    let mut out = Vec::with_capacity(data.len());
    let mut start = 0usize;
    while start < data.len() {
        let end = data[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|rel| start + rel + 1)
            .unwrap_or(data.len());
        let line = &data[start..end];
        let mut p = 0usize;
        while p < line.len() && (line[p] == b' ' || line[p] == b'\t' || line[p] == b'\r') {
            p += 1;
        }
        if line.get(p..p + 5) == Some(b"data:") {
            let mut j = p + 5;
            while j < line.len() && (line[j] == b' ' || line[j] == b'\t') {
                j += 1;
            }
            if line.get(j) == Some(&b'{') {
                let mut candidates: Vec<String> =
                    vec![target_model.to_string(), upstream_model.to_string()];
                if let Some(Value::Object(o)) = p429_jsonutil::parse_go_value(&line[j..]) {
                    for v in [
                        o.get("model"),
                        o.get("response").and_then(|r| r.get("model")),
                        o.get("message").and_then(|m| m.get("model")),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if let Some(ms) = v.as_str() {
                            if !ms.is_empty() {
                                candidates.push(ms.to_string());
                            }
                        }
                    }
                }
                let mut line_slugs: Vec<&str> = Vec::new();
                for c in &candidates {
                    if !c.is_empty() && c != orig_model && !line_slugs.contains(&c.as_str()) {
                        line_slugs.push(c.as_str());
                    }
                }
                if line_slugs.is_empty() {
                    out.extend_from_slice(line);
                    start = end;
                    continue;
                }
                let cleaned =
                    crate::request::sanitize_error_json_bytes(&line[j..], &line_slugs, orig_model);
                out.extend_from_slice(&line[..j]);
                out.extend_from_slice(&cleaned);
                start = end;
                continue;
            }
        }
        out.extend_from_slice(line);
        start = end;
    }
    out
}

pub fn canonical_mime_header_key(k: &str) -> String {
    let mut out = String::with_capacity(k.len());
    let mut upper_next = true;
    for ch in k.chars() {
        if ch.is_ascii_alphabetic() {
            if upper_next {
                out.push(ch.to_ascii_uppercase());
            } else {
                out.push(ch.to_ascii_lowercase());
            }
            upper_next = false;
        } else {
            out.push(ch);
            upper_next = ch == '-';
        }
    }
    out
}

pub fn go_lossy_utf8(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len());
    let mut pos = 0;
    while pos < b.len() {
        match std::str::from_utf8(&b[pos..]) {
            Ok(s) => {
                out.push_str(s);
                break;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                if valid > 0 {
                    if let Ok(vs) = std::str::from_utf8(&b[pos..pos + valid]) {
                        out.push_str(vs);
                    }
                }
                out.push('\u{fffd}');
                pos += valid + 1;
            }
        }
    }
    out
}

/// Protocol-level error envelope detector. Only recognizes structural error shapes (`event: error`
/// SSE lines, `data:` error envelopes, top-level `type:"error"` / non-null `error` object /
/// `response.status:"failed"` with error), never bare keywords like `rate_limit` in assistant prose.
pub fn head_has_error(head: &[u8]) -> bool {
    for raw_line in head.split(|&c| c == b'\n') {
        let line = trim_space_slice(trim_crlf_right(raw_line));
        if let Some(rest) = line.strip_prefix(b"event:") {
            if trim_space_slice(rest).eq_ignore_ascii_case(b"error") {
                return true;
            }
        } else if let Some(rest) = line.strip_prefix(b"data:") {
            let payload = trim_space_slice(rest);
            if !payload.is_empty() && payload != b"[DONE]" && json_slice_has_error_envelope(payload)
            {
                return true;
            }
        }
    }
    json_slice_has_error_envelope(head)
}

/// Legacy keyword scan used ONLY for non-200 upstream statuses (never for HTTP 200 success bodies).
pub fn legacy_status_error_scan(head: &[u8]) -> bool {
    let s = String::from_utf8_lossy(head).to_lowercase();
    s.contains("event: error")
        || s.contains("event:error")
        || s.contains("\"type\":\"error\"")
        || s.contains("\"type\": \"error\"")
        || s.contains("response.failed")
        || s.contains("rate_limit")
        || s.contains("overloaded")
        || s.contains("too many requests")
}

fn trim_ascii_ws(b: &[u8]) -> &[u8] {
    let mut s = 0;
    let mut e = b.len();
    while s < e && b[s].is_ascii_whitespace() {
        s += 1;
    }
    while e > s && b[e - 1].is_ascii_whitespace() {
        e -= 1;
    }
    &b[s..e]
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn scan_quoted_string_end(b: &[u8], start: usize) -> Option<usize> {
    if start >= b.len() || b[start] != b'"' {
        return None;
    }
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// Extracts complete top-level `(key, value)` slices from a JSON object even when the tail is
/// truncated (e.g. `peek_head_cancellable` 8192-byte cap), ignoring nested `content` strings.
fn top_level_pairs(raw: &[u8]) -> Vec<(String, &[u8])> {
    let mut out = Vec::new();
    let b = trim_ascii_ws(raw);
    if b.first() != Some(&b'{') {
        return out;
    }
    let mut i = skip_ws(b, 1);
    while i < b.len() {
        if b[i] == b'}' {
            break;
        }
        if b[i] == b',' {
            i = skip_ws(b, i + 1);
            continue;
        }
        if b[i] != b'"' {
            break;
        }
        let Some(kend) = scan_quoted_string_end(b, i) else {
            break;
        };
        let Ok(key) = serde_json::from_slice::<String>(&b[i..kend]) else {
            break;
        };
        i = skip_ws(b, kend);
        if i >= b.len() || b[i] != b':' {
            break;
        }
        let vs = skip_ws(b, i + 1);
        if vs >= b.len() {
            break;
        }
        let (ve, closed) = match b[vs] {
            b'"' => match scan_quoted_string_end(b, vs) {
                Some(e) => (e, true),
                None => (b.len(), false),
            },
            b'{' | b'[' => {
                let mut depth: i64 = 0;
                let mut j = vs;
                let mut end = b.len();
                let mut ok = false;
                while j < b.len() {
                    match b[j] {
                        b'"' => {
                            if let Some(e) = scan_quoted_string_end(b, j) {
                                j = e;
                                continue;
                            }
                            break;
                        }
                        b'{' | b'[' => depth += 1,
                        b'}' | b']' => {
                            depth -= 1;
                            if depth == 0 {
                                end = j + 1;
                                ok = true;
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                (end, ok)
            }
            _ => {
                let mut j = vs;
                while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b',' && b[j] != b'}' {
                    j += 1;
                }
                (j, j < b.len())
            }
        };
        if ve > vs {
            out.push((key, trim_ascii_ws(&b[vs..ve])));
        }
        if !closed {
            break;
        }
        i = skip_ws(b, ve);
    }
    out
}

fn json_slice_has_error_envelope(raw: &[u8]) -> bool {
    let trimmed = trim_ascii_ws(raw);
    if trimmed.first() != Some(&b'{') {
        return false;
    }
    for (key, val) in top_level_pairs(trimmed) {
        match key.as_str() {
            "type" => {
                if matches!(
                    serde_json::from_slice::<Value>(val),
                    Ok(Value::String(ref s)) if s == "error" || s == "response.failed"
                ) {
                    return true;
                }
            }
            "error" => {
                if val != b"null" && val != b"{}" && !val.is_empty() {
                    return true;
                }
            }
            "response" if val.first() == Some(&b'{') => {
                if json_slice_has_error_envelope(val) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn trim_crlf_right(mut b: &[u8]) -> &[u8] {
    while let Some(&last) = b.last() {
        if last == b'\r' || last == b'\n' {
            b = &b[..b.len() - 1];
        } else {
            break;
        }
    }
    b
}

fn trim_space_slice(mut b: &[u8]) -> &[u8] {
    while let Some(&first) = b.first() {
        if matches!(first, b' ' | b'\t' | b'\r' | b'\n') {
            b = &b[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = b.last() {
        if matches!(last, b' ' | b'\t' | b'\r' | b'\n') {
            b = &b[..b.len() - 1];
        } else {
            break;
        }
    }
    b
}

pub fn first_line(b: &[u8]) -> String {
    let end_nl = b.iter().position(|&c| c == b'\n').unwrap_or(b.len());
    let mut s = &b[..end_nl];
    if s.len() > 200 {
        s = &s[..200];
    }
    go_lossy_utf8(s).trim().to_string()
}

pub fn truncate(s: &str, n: usize) -> String {
    truncate_str(s, n)
}

pub fn truncate_str(s: &str, n: usize) -> String {
    let replaced = s.replace('\n', " ");
    if replaced.len() > n {
        let mut out = go_lossy_utf8(&replaced.as_bytes()[..n.min(replaced.len())]);
        out.push_str("...");
        out
    } else {
        replaced
    }
}

pub fn sse_ping_bytes(responses_raw: bool) -> &'static [u8] {
    if responses_raw {
        b": ping\n\n"
    } else {
        b"event: ping\ndata: {\"type\":\"ping\"}\n\n"
    }
}

pub fn sse_error_body(msg: &str, responses_raw: bool) -> Vec<u8> {
    // Legacy bare-message fallback writer: never hardcode overloaded_error for 429/rate-limit
    // messages. Last-resort overloaded_error is only for 5xx/unknown overload fallbacks.
    let lower = msg.to_ascii_lowercase();
    let err_type = if lower.contains("429")
        || lower.contains("rate_limit")
        || lower.contains("rate limit")
        || lower.contains("too many requests")
    {
        "rate_limit_error"
    } else {
        "overloaded_error"
    };
    sse_error_body_with_type(err_type, msg, responses_raw)
}

pub fn sse_error_body_with_type(err_type: &str, msg: &str, responses_raw: bool) -> Vec<u8> {
    sse_error_body_with_type_for(err_type, msg, responses_raw, "")
}

pub fn sse_error_body_with_code_for(
    err_type: &str,
    code: &str,
    msg: &str,
    responses_raw: bool,
    model: &str,
) -> Vec<u8> {
    let norm_type = p429_translate::normalize_anthropic_error_type(err_type, code);
    if responses_raw {
        let ev_code = p429_translate::openai_response_failed_code(code, err_type, &norm_type);
        let id = format!(
            "resp_{:016x}{:08x}",
            rand::random::<u64>(),
            rand::random::<u32>()
        );
        let mut resp = json!({
            "id": id,
            "object": "response",
            "created_at": unix_secs_now(),
            "status": "failed",
            "output": [],
            "error": {"code": ev_code, "message": msg},
        });
        if !model.is_empty() {
            resp["model"] = Value::String(model.to_string());
        }
        let payload = json!({
            "type": "response.failed",
            "sequence_number": 0,
            "response": resp,
        });
        let mut out = b"event: response.failed\ndata: ".to_vec();
        out.extend_from_slice(&p429_jsonutil::to_go_json_vec(&payload));
        out.extend_from_slice(b"\n\n");
        out
    } else {
        let payload = json!({
            "type": "error",
            "error": {"type": norm_type, "message": msg},
        });
        let mut out = b"event: error\ndata: ".to_vec();
        out.extend_from_slice(&p429_jsonutil::to_go_json_vec(&payload));
        out.extend_from_slice(b"\n\n");
        out
    }
}

pub fn sse_error_body_with_type_for(
    err_type: &str,
    msg: &str,
    responses_raw: bool,
    model: &str,
) -> Vec<u8> {
    sse_error_body_with_code_for(err_type, "", msg, responses_raw, model)
}

pub fn keepalive_headers() -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    h.insert(
        http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache"),
    );
    h.insert(
        http::header::CONNECTION,
        HeaderValue::from_static("keep-alive"),
    );
    h
}

pub fn start_sse_keepalive_to(sink: &mut dyn ByteSink, f: Option<&Flight>) {
    sink.set_header("Content-Type", "text/event-stream");
    sink.set_header("Cache-Control", "no-cache");
    sink.set_header("Connection", "keep-alive");
    sink.write_head(200);
    write_sse_ping_to(sink, f);
}

pub fn write_sse_ping_to(sink: &mut dyn ByteSink, f: Option<&Flight>) {
    let raw = f.map_or(false, |f| f.responses_raw());
    sink.write(sse_ping_bytes(raw));
    sink.flush();
}

pub fn write_sse_error_body_to(sink: &mut dyn ByteSink, msg: &str, f: Option<&Flight>) {
    let raw = f.map_or(false, |f| f.responses_raw());
    let data = sse_error_body(msg, raw);
    sink.write(&data);
    sink.flush();
    if let Some(f) = f {
        f.append_content(&data);
    }
}

pub fn write_sse_error_to(sink: &mut dyn ByteSink, msg: &str, f: Option<&Flight>) {
    write_sse_error_body_to(sink, msg, f);
    if let Some(f) = f {
        f.set_gave_up(true);
    }
}

pub fn write_sse_upstream_error_to(
    sink: &mut dyn ByteSink,
    msg: &str,
    f: Option<&Flight>,
    status: u16,
) {
    write_sse_error_body_to(sink, msg, f);
    if let Some(f) = f {
        f.set_status(status);
    }
}

pub async fn sleep_with_ping(
    wait: Duration,
    interval: Duration,
    ping_out: Option<mpsc::Sender<Bytes>>,
    ping_bytes: Bytes,
    client_cancel: &CancellationToken,
) -> bool {
    let mut ticker = tokio::time::interval(interval.max(Duration::from_millis(1)));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await;
    let timer = tokio::time::sleep(wait);
    tokio::pin!(timer);
    loop {
        tokio::select! {
            _ = client_cancel.cancelled() => {
                return false;
            }
            _ = &mut timer => {
                return true;
            }
            _ = ticker.tick() => {
                if let Some(tx) = &ping_out {
                    let _ = tx.send(ping_bytes.clone()).await;
                }
            }
        }
    }
}

pub struct StreamLineReader {
    pub pending: BytesMut,
    pub stream: ByteStream,
    pub eof: bool,
    pending_err: Option<io::Error>,
}

impl Default for StreamLineReader {
    fn default() -> Self {
        Self::from_bytes(Bytes::new())
    }
}

impl StreamLineReader {
    pub fn new(stream: ByteStream) -> Self {
        Self {
            pending: BytesMut::new(),
            stream,
            eof: false,
            pending_err: None,
        }
    }

    pub fn from_bytes(b: impl Into<Bytes>) -> Self {
        let b = b.into();
        let stream: ByteStream = if b.is_empty() {
            Box::pin(futures::stream::empty())
        } else {
            Box::pin(futures::stream::once(async move { Ok(b) }))
        };
        Self::new(stream)
    }

    /// Equivalent of Go `bufio.Reader.ReadBytes('\n')`: returns the line through `\n` when present,
    /// a trailing partial line at EOF once, then `Ok(None)` on clean EOF (or `Err` on stream failure).
    pub async fn read_line(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            if let Some(pos) = self.pending.iter().position(|&c| c == b'\n') {
                let line = self.pending.split_to(pos + 1).to_vec();
                return Ok(Some(line));
            }
            if self.eof {
                if !self.pending.is_empty() {
                    let rest = self.pending.split().to_vec();
                    return Ok(Some(rest));
                }
                if let Some(e) = self.pending_err.take() {
                    return Err(e);
                }
                return Ok(None);
            }
            match self.stream.next().await {
                Some(Ok(bytes)) => {
                    if !bytes.is_empty() {
                        self.pending.extend_from_slice(&bytes);
                    }
                }
                Some(Err(e)) => {
                    self.eof = true;
                    self.pending_err = Some(e);
                }
                None => {
                    self.eof = true;
                }
            }
        }
    }

    pub async fn peek_head(&mut self, max_bytes: usize) -> Vec<u8> {
        peek_head(self, max_bytes).await
    }
}

pub async fn peek_head(reader: &mut StreamLineReader, max_bytes: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    while buf.len() < max_bytes {
        match reader.read_line().await {
            Ok(Some(line)) => {
                let blank = trim_crlf_right(&line).is_empty();
                buf.extend_from_slice(&line);
                if blank && buf.len() > 2 {
                    break;
                }
            }
            Ok(None) | Err(_) => break,
        }
    }
    buf
}

pub fn peek_head_from_bytes(input: &[u8], max_bytes: usize) -> (Vec<u8>, Vec<u8>) {
    let mut head = Vec::new();
    let mut pos = 0usize;
    while head.len() < max_bytes {
        if pos >= input.len() {
            break;
        }
        let nl = input[pos..].iter().position(|&c| c == b'\n');
        let end = match nl {
            Some(rel) => pos + rel + 1,
            None => input.len(),
        };
        let line = &input[pos..end];
        pos = end;
        let blank = trim_crlf_right(line).is_empty();
        head.extend_from_slice(line);
        if blank && head.len() > 2 {
            break;
        }
    }
    (head, input[pos..].to_vec())
}

/// Cancellable upstream line read mirroring Go `bufio.Reader.ReadBytes('\n')` under `upCtx`:
/// `(line, clean_eof, err_or_cancelled)`.
pub async fn read_line_cancellable(
    reader: &mut StreamLineReader,
    up_cancel: &CancellationToken,
) -> (Option<Vec<u8>>, bool, bool) {
    tokio::select! {
        biased;
        _ = up_cancel.cancelled() => (None, false, true),
        res = reader.read_line() => match res {
            Ok(Some(l)) => (Some(l), false, false),
            Ok(None) => (None, true, false),
            Err(_) => (None, false, true),
        },
    }
}

pub async fn peek_head_cancellable(
    reader: &mut StreamLineReader,
    max_bytes: usize,
    up_cancel: &CancellationToken,
) -> Vec<u8> {
    let mut buf = Vec::new();
    while buf.len() < max_bytes {
        let (line_opt, _, failed) = read_line_cancellable(reader, up_cancel).await;
        let Some(line) = line_opt else { break };
        let blank = trim_crlf_right(&line).is_empty();
        buf.extend_from_slice(&line);
        if failed || (blank && buf.len() > 2) {
            break;
        }
    }
    buf
}

/// Peeks an upstream error body across multiple SSE blocks until a structured error detail is
/// available (or the body ends / the byte cap is hit), so a leading keepalive, comment, or ping
/// block never hides the real upstream error message that follows it.
pub async fn peek_error_head_cancellable(
    reader: &mut StreamLineReader,
    max_bytes: usize,
    up_cancel: &CancellationToken,
) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut blocks = 0usize;
    while buf.len() < max_bytes && blocks < 64 {
        let (line_opt, _, failed) = read_line_cancellable(reader, up_cancel).await;
        let Some(line) = line_opt else { break };
        let blank = trim_crlf_right(&line).is_empty();
        buf.extend_from_slice(&line);
        if failed {
            break;
        }
        if blank && buf.len() > 2 {
            blocks += 1;
            if p429_translate::extract_upstream_error_detail(&buf).is_some()
                || p429_translate::extract_upstream_error(&buf).is_some()
            {
                break;
            }
        }
    }
    buf
}

fn sse_head_only_non_substantive(buf: &[u8]) -> bool {
    if buf.is_empty() {
        return true;
    }
    for line in buf.split(|&b| b == b'\n') {
        let s = trim_crlf_right(line);
        if !s.starts_with(b"data:") {
            continue;
        }
        let payload = trim_space_slice(&s[5..]);
        if payload.is_empty() {
            continue;
        }
        if payload == b"[DONE]" {
            return false;
        }
        let Some(ev) = p429_jsonutil::parse_go_value(payload) else {
            return false;
        };
        let t = ev
            .as_object()
            .and_then(|m| m.get("type"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        match t {
            "message_start" | "ping" | "response.created" | "response.in_progress" => {}
            _ => return false,
        }
    }
    true
}

/// Extends an initial SSE head peek while all complete events so far are non-substantive
/// lifecycle/ping blocks (`message_start`, `ping`, `response.created`, `response.in_progress`),
/// stopping as soon as an error envelope or the first content/output event appears.
/// Used by `off→low`/`none2low` so a late HTTP 200 `event: error` after `message_start` triggers
/// thinking-off fallback instead of leaking the proxy-induced upstream error downstream.
pub async fn peek_n2l_head_cancellable(
    reader: &mut StreamLineReader,
    head: &mut Vec<u8>,
    max_bytes: usize,
    up_cancel: &CancellationToken,
) {
    loop {
        if head.len() >= max_bytes || up_cancel.is_cancelled() {
            break;
        }
        if head_has_error(head) || !sse_head_only_non_substantive(head) {
            break;
        }
        loop {
            if head.len() >= max_bytes || up_cancel.is_cancelled() {
                return;
            }
            let (line_opt, _clean_eof, failed) = read_line_cancellable(reader, up_cancel).await;
            let Some(line) = line_opt else {
                return;
            };
            let blank = trim_crlf_right(&line).is_empty();
            head.extend_from_slice(&line);
            if failed || (blank && head.len() > 2) {
                break;
            }
        }
    }
}

pub fn peek_head_from_slice(input: &[u8], max_bytes: usize) -> (Vec<u8>, Vec<u8>) {
    peek_head_from_bytes(input, max_bytes)
}

#[derive(Clone, Debug, Default)]
pub struct ForwardOpts {
    pub headers_sent: bool,
    pub downstream_tapped: bool,
    pub request_cancelled: bool,
}

/// Finds the byte offset just past the first blank line (complete SSE event block) in `buf`.
fn complete_sse_block_end(buf: &[u8]) -> Option<usize> {
    let mut offset = 0usize;
    for line in buf.split_inclusive(|&c| c == b'\n') {
        offset += line.len();
        let t = trim_crlf_right(line);
        if t.iter().all(|b| b.is_ascii_whitespace()) {
            return Some(offset);
        }
    }
    None
}

/// Collapses an SSE block whose event is split across multiple `data:` lines into a single
/// compact `data:` line when the SSE-joined payload is valid JSON, so model write-back, error
/// slug cleaning, and `max_output_tokens` / `reasoning` echo apply to it like any other event.
/// Blocks that are not multi-line-data JSON pass through byte-identical.
fn coalesce_sse_multiline_data_block(block: &[u8]) -> Vec<u8> {
    let crlf = block.windows(2).any(|w| w == b"\r\n");
    let eol: &[u8] = if crlf { b"\r\n" } else { b"\n" };
    let mut lines: Vec<&[u8]> = Vec::new();
    let mut data_positions: Vec<usize> = Vec::new();
    let mut payload_parts: Vec<&[u8]> = Vec::new();
    for line in block.split_inclusive(|&b| b == b'\n') {
        let idx = lines.len();
        lines.push(line);
        let body = trim_crlf_right(line);
        if let Some(rest) = body.strip_prefix(b"data:") {
            data_positions.push(idx);
            payload_parts.push(trim_space_slice(rest));
        }
    }
    if data_positions.len() < 2 {
        return block.to_vec();
    }
    let mut joined: Vec<u8> = Vec::new();
    for (i, part) in payload_parts.iter().enumerate() {
        if i > 0 {
            joined.push(b'\n');
        }
        joined.extend_from_slice(part);
    }
    let Some(parsed) = p429_jsonutil::parse_go_value(&joined) else {
        return block.to_vec();
    };
    let compact = p429_jsonutil::to_go_json_vec(&parsed);
    let mut out: Vec<u8> = Vec::with_capacity(block.len());
    let first = data_positions[0];
    for (idx, line) in lines.iter().enumerate() {
        if idx == first {
            out.extend_from_slice(b"data: ");
            out.extend_from_slice(&compact);
            out.extend_from_slice(eol);
            continue;
        }
        if data_positions.contains(&idx) {
            continue;
        }
        out.extend_from_slice(line);
    }
    if !out.ends_with(b"\n") {
        out.extend_from_slice(eol);
    }
    out
}

/// Builds an error `(type, message)` pair for an SSE frame explicitly tagged `event: error` /
/// `event: response.failed` whose payload is not a standard structured error envelope.
fn shapeless_event_error_pair(
    payload: &[u8],
    fallback_typ: &str,
    fallback_msg: &str,
) -> (String, String) {
    let typ_fallback = p429_translate::normalize_anthropic_error_type(fallback_typ, "");
    if let Some(Value::Object(m)) = p429_jsonutil::parse_go_value(trim_space_slice(payload)) {
        let raw_t = m
            .get("error_type")
            .and_then(|v| v.as_str())
            .or_else(|| {
                m.get("type")
                    .and_then(|v| v.as_str())
                    .filter(|t| *t != "error")
            })
            .unwrap_or("");
        let code = m.get("code").and_then(|v| v.as_str()).unwrap_or("");
        let msg = m
            .get("message")
            .and_then(|v| v.as_str())
            .or_else(|| m.get("error").and_then(|v| v.as_str()))
            .unwrap_or("");
        let typ = p429_translate::anthropic_error_type_for_detail(raw_t, code, &typ_fallback);
        let msg_out = if msg.trim().is_empty() {
            fallback_msg.to_string()
        } else {
            msg.to_string()
        };
        return (typ, msg_out);
    }
    let text = String::from_utf8_lossy(trim_space_slice(payload));
    let text = text.trim();
    let msg = if text.is_empty() || text == "[DONE]" {
        fallback_msg.to_string()
    } else {
        text.to_string()
    };
    (typ_fallback, msg)
}

pub struct ForwardProcessor {
    pub status: u16,
    pub client_headers: HeaderMap,
    pub sse_stream: bool,
    pub tee_down: bool,
    pub stripper: Option<ThinkingStripper>,
    pub resp_reasoning_stripper: Option<p429_translate::ResponsesReasoningStripper>,
    pub guard: Option<SearchGuardWriter>,
    pub aborted_by_guard: bool,
    pub acc: UsageAccumulator,
    pub saw_stop: bool,
    pub open_tools: BTreeMap<i64, OpenToolCall>,
    pub resp_tools: HashMap<String, String>,
    pub finished: bool,
    active_added: bool,
    need_json_model_rewrite: bool,
    need_non200_json_sanitize: bool,
    json_model_buf: Vec<u8>,
    responses_raw: bool,
    last_resp_seq: i64,
    resp_created_at: i64,
    resp_upstream_model: String,
    saw_upstream_error: bool,
    sse_pending: Vec<u8>,
}

impl ForwardProcessor {
    pub fn new(
        status: u16,
        upstream_headers: &HeaderMap,
        f: &Flight,
        stats: &LiveStats,
        opts: &ForwardOpts,
    ) -> Self {
        f.reset_live_usage();
        let ct = upstream_headers
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let stripper =
            if f.strip_thinking.load(Ordering::SeqCst) && !f.responses_raw() && status == 200 {
                Some(ThinkingStripper::new(&ct))
            } else {
                None
            };
        let resp_reasoning_stripper =
            if f.strip_thinking.load(Ordering::SeqCst) && f.responses_raw() && status == 200 {
                Some(p429_translate::ResponsesReasoningStripper::new(&ct))
            } else {
                None
            };
        let sse_stream = ct.starts_with("text/event-stream");
        // Guard at the Anthropic upstream boundary: native clients receive its output directly,
        // and Responses/Chat bridges translate the (possibly replaced) stream for their clients.
        let guard = if f.with_inner(|i| i.search_guard_armed) && !f.responses_raw() && status == 200
        {
            let mut g = SearchGuardWriter::new(opts.headers_sent);
            g.sse = sse_stream;
            g.status = status;
            if !opts.headers_sent {
                let mut gh = HeaderMap::new();
                copy_headers(&mut gh, upstream_headers);
                filter_downstream_response_headers(&mut gh);
                g.headers = gh;
            }
            Some(g)
        } else {
            None
        };
        let mut client_headers = HeaderMap::new();
        let (orig_model, target_model) =
            f.with_inner(|i| (i.orig_model.clone(), i.target_model.clone()));
        let need_json_model_rewrite = status == 200
            && !sse_stream
            && !target_model.is_empty()
            && !orig_model.is_empty()
            && target_model != orig_model;
        let need_non200_json_sanitize = status != 200 && !sse_stream && !opts.headers_sent;
        if !opts.headers_sent {
            copy_headers(&mut client_headers, upstream_headers);
            filter_downstream_response_headers(&mut client_headers);
            if guard.is_some()
                || stripper.as_ref().map_or(false, |s| !s.sse)
                || resp_reasoning_stripper.as_ref().map_or(false, |s| !s.sse)
                || need_json_model_rewrite
                || need_non200_json_sanitize
            {
                client_headers.remove(http::header::CONTENT_LENGTH);
            }
        }
        let tee_down = !opts.downstream_tapped
            && (guard.is_some()
                || stripper.is_some()
                || resp_reasoning_stripper.is_some()
                || (!target_model.is_empty()
                    && !orig_model.is_empty()
                    && target_model != orig_model));

        f.phase.store(1, Ordering::SeqCst);
        f.set_status(status);
        f.set_stage(p429_recorder::STAGE_FORWARD);
        stats.add_active(1);

        Self {
            status,
            client_headers,
            sse_stream,
            tee_down,
            stripper,
            resp_reasoning_stripper,
            guard,
            aborted_by_guard: false,
            acc: UsageAccumulator::default(),
            saw_stop: false,
            open_tools: BTreeMap::new(),
            resp_tools: HashMap::new(),
            finished: false,
            active_added: true,
            need_json_model_rewrite,
            need_non200_json_sanitize,
            json_model_buf: Vec::new(),
            responses_raw: f.responses_raw(),
            last_resp_seq: -1,
            resp_created_at: 0,
            resp_upstream_model: String::new(),
            saw_upstream_error: false,
            sse_pending: Vec::new(),
        }
    }

    fn write_and_count(&mut self, data: &[u8], f: &Flight, stats: &LiveStats) -> Vec<u8> {
        if data.is_empty() || self.aborted_by_guard {
            return Vec::new();
        }
        if let Some(g) = &mut self.guard {
            g.observe_upstream(data);
        }
        f.append_content(data);
        let mut out = data.to_vec();
        let (orig_model, target_model, upstream_model) = f.with_inner(|i| {
            (
                i.orig_model.clone(),
                i.target_model.clone(),
                i.upstream_model.clone(),
            )
        });
        if !target_model.is_empty() && !orig_model.is_empty() && target_model != orig_model {
            let mut new_lines: Vec<Vec<u8>> = Vec::new();
            let mut modified = false;
            let mut actual_model = String::new();
            for line in data.split(|&c| c == b'\n') {
                let (nl, am, m) = rewrite_response_model(line, &orig_model);
                if m {
                    modified = true;
                    if actual_model.is_empty() {
                        actual_model = am;
                    }
                }
                new_lines.push(nl);
            }
            if modified {
                let mut joined = Vec::with_capacity(data.len());
                for (idx, l) in new_lines.iter().enumerate() {
                    if idx > 0 {
                        joined.push(b'\n');
                    }
                    joined.extend_from_slice(l);
                }
                out = joined;
                if upstream_model.is_empty() && !actual_model.is_empty() {
                    f.set_upstream_model(&actual_model);
                }
                if !f.model_logged.swap(true, Ordering::SeqCst) {
                    log::info!(
                        "[rewrite] #{} response stream model rewritten back {} -> {}",
                        f.id,
                        actual_model,
                        orig_model
                    );
                }
            }
        }
        if let Some(stripper) = &mut self.stripper {
            out = stripper.feed(&out);
        }
        if let Some(rs) = &mut self.resp_reasoning_stripper {
            out = rs.feed(&out);
        }
        if self.sse_stream {
            let up_model = if upstream_model.is_empty() {
                f.with_inner(|i| i.upstream_model.clone())
            } else {
                upstream_model.clone()
            };
            out = sanitize_sse_error_lines(&out, &orig_model, &target_model, &up_model);
        }
        let mut immediate = Vec::new();
        if (self.need_json_model_rewrite || self.need_non200_json_sanitize) && self.guard.is_none()
        {
            if !out.is_empty() {
                self.json_model_buf.extend_from_slice(&out);
            }
        } else if !out.is_empty() {
            f.bytes.fetch_add(out.len() as i64, Ordering::SeqCst);
            if self.tee_down {
                f.append_content_down(&out);
            }
            if let Some(g) = &mut self.guard {
                if g.stream_released {
                    immediate.extend_from_slice(&out);
                } else {
                    g.write(&out);
                }
            } else {
                immediate.extend_from_slice(&out);
            }
        }

        let responses_raw = f.responses_raw();
        for line in data.split(|&c| c == b'\n') {
            if responses_raw {
                if self.sse_stream {
                    let tline = trim_space_slice(line);
                    if let Some(rest) = tline.strip_prefix(b"event:") {
                        if trim_space_slice(rest) == b"error" {
                            self.saw_upstream_error = true;
                        }
                    }
                }
                parse_responses_stream_stats(stats, line, &mut self.acc);
                f.note_live_usage(
                    self.acc.last_input,
                    self.acc.last_cache_read,
                    self.acc.last_cache_creation,
                    self.acc.last_output,
                    self.acc.saw_delta_usage,
                );
                if let Some((item_id, name)) = parse_responses_tool_start(line) {
                    f.note_tool_call(&name);
                    self.resp_tools.insert(item_id, name);
                }
                if let Some((item_id, empty)) = parse_responses_tool_done(line) {
                    if let Some(name) = self.resp_tools.remove(&item_id) {
                        if !name.is_empty() && empty {
                            f.note_tool_call_empty(&name);
                        }
                    }
                }
                let trimmed = trim_space_slice(line);
                if self.sse_stream {
                    if let Some(payload) = trimmed.strip_prefix(b"data:") {
                        let p = trim_space_slice(payload);
                        if p.first() == Some(&b'{') {
                            if let Some(ev) = p429_jsonutil::parse_go_value(p) {
                                if let Some(seq_v) = ev.get("sequence_number") {
                                    let seq = p429_jsonutil::to_int64(seq_v);
                                    if seq >= self.last_resp_seq {
                                        self.last_resp_seq = seq;
                                    }
                                }
                                if self.resp_created_at <= 0 {
                                    let ts_top = ev
                                        .get("created_at")
                                        .map(p429_jsonutil::to_int64)
                                        .unwrap_or(0);
                                    let ts = if ts_top > 0 {
                                        ts_top
                                    } else {
                                        ev.get("response")
                                            .and_then(|r| r.get("created_at"))
                                            .map(p429_jsonutil::to_int64)
                                            .unwrap_or(0)
                                    };
                                    if ts > 0 {
                                        self.resp_created_at = ts;
                                    }
                                }
                                if self.resp_upstream_model.is_empty() {
                                    let m = ev
                                        .get("model")
                                        .and_then(|v| v.as_str())
                                        .filter(|s| !s.is_empty())
                                        .or_else(|| {
                                            ev.get("response")
                                                .and_then(|r| r.get("model"))
                                                .and_then(|v| v.as_str())
                                                .filter(|s| !s.is_empty())
                                        });
                                    if let Some(ms) = m {
                                        self.resp_upstream_model = ms.to_string();
                                    }
                                }
                                let ev_type = ev.get("type").and_then(|t| t.as_str());
                                if ev_type == Some("error")
                                    || ev_type == Some("response.failed")
                                    || ev.get("error").is_some_and(|e| !e.is_null())
                                {
                                    self.saw_upstream_error = true;
                                }
                                if matches!(
                                    ev_type,
                                    Some("response.completed")
                                        | Some("response.failed")
                                        | Some("response.incomplete")
                                ) {
                                    self.saw_stop = true;
                                    f.delivered.store(true, Ordering::SeqCst);
                                }
                            }
                        }
                    }
                }
                continue;
            }
            if self.sse_stream && !self.saw_upstream_error {
                let tline = trim_space_slice(line);
                if tline.starts_with(b"event:") {
                    if trim_space_slice(&tline[6..]) == b"error" {
                        self.saw_upstream_error = true;
                    }
                } else if tline.starts_with(b"data:") && contains_subslice(tline, b"\"error\"") {
                    let p = trim_space_slice(&tline[5..]);
                    if let Some(ev) = p429_jsonutil::parse_go_value(p) {
                        if ev.get("type").and_then(|t| t.as_str()) == Some("error")
                            || ev.get("error").is_some_and(|e| !e.is_null())
                        {
                            self.saw_upstream_error = true;
                        }
                    }
                }
            }
            parse_sse_stats(stats, line, &mut self.acc);
            f.note_live_usage(
                self.acc.last_input,
                self.acc.last_cache_read,
                self.acc.last_cache_creation,
                self.acc.last_output,
                self.acc.saw_delta_usage,
            );
            if let Some(ts) = parse_tool_call_start(line) {
                f.note_tool_call(&ts.name);
                let has_args = !is_empty_args_json(&String::from_utf8_lossy(&ts.input));
                self.open_tools
                    .insert(ts.index, OpenToolCall::new(&ts.name, has_args));
            }
            if let Some((idx, partial)) = parse_tool_args_delta(line) {
                if let Some(tr) = self.open_tools.get_mut(&idx) {
                    tr.note_partial(&partial);
                }
            }
            if let Some(idx) = parse_tool_block_stop(line) {
                if let Some(tr) = self.open_tools.remove(&idx) {
                    if tr.args_empty() {
                        f.note_tool_call_empty(&tr.name);
                    }
                }
            }
            let trimmed = trim_space_slice(line);
            if let Some(rest) = trimmed.strip_prefix(b"data:") {
                let p = trim_space_slice(rest);
                if p.first() == Some(&b'{') {
                    if let Some(ev) = p429_jsonutil::parse_go_value(p) {
                        if ev.get("type").and_then(|t| t.as_str()) == Some("message_stop") {
                            self.saw_stop = true;
                            f.delivered.store(true, Ordering::SeqCst);
                        }
                    }
                }
            }
        }
        if self.sse_stream {
            if let Some(g) = &mut self.guard {
                if !g.stream_released
                    && data
                        .split(|&c| c == b'\n')
                        .any(is_empty_search_result_start_line)
                {
                    self.aborted_by_guard = true;
                    g.force_replace = true;
                    return immediate;
                }
                if !g.stream_released && g.should_release_stream_now() {
                    if !g.downstream.is_empty() {
                        immediate.extend_from_slice(&g.downstream);
                        g.downstream.clear();
                    }
                    g.stream_released = true;
                }
            }
        }
        immediate
    }

    pub fn push(&mut self, data: &[u8], f: &Flight, stats: &LiveStats) -> Vec<u8> {
        if !self.sse_stream || self.aborted_by_guard || data.is_empty() {
            return self.write_and_count(data, f, stats);
        }
        self.sse_pending.extend_from_slice(data);
        let mut out = Vec::new();
        while let Some(end) = complete_sse_block_end(&self.sse_pending) {
            let block: Vec<u8> = self.sse_pending.drain(..end).collect();
            let coalesced = coalesce_sse_multiline_data_block(&block);
            out.extend_from_slice(&self.write_and_count(&coalesced, f, stats));
            if self.aborted_by_guard {
                self.sse_pending.clear();
                break;
            }
        }
        out
    }

    fn rewrite_json_model_bytes(&self, raw: &[u8], f: &Flight) -> Vec<u8> {
        let orig_model = f.with_inner(|i| i.orig_model.clone());
        let (out, actual_model, modified) =
            crate::request::rewrite_nonstream_response_model(raw, &orig_model);
        if modified {
            if f.with_inner(|i| i.upstream_model.is_empty()) && !actual_model.is_empty() {
                f.set_upstream_model(&actual_model);
            }
            if !f.model_logged.swap(true, Ordering::SeqCst) {
                log::info!(
                    "[rewrite] #{} response JSON model rewritten back {} -> {}",
                    f.id,
                    actual_model,
                    orig_model
                );
            }
            out
        } else {
            raw.to_vec()
        }
    }

    fn incomplete_live_error_frame(&self, f: &Flight) -> Vec<u8> {
        if self.responses_raw {
            let id = format!(
                "resp_{:016x}{:08x}",
                rand::random::<u64>(),
                rand::random::<u32>()
            );
            let created_at = if self.resp_created_at > 0 {
                self.resp_created_at
            } else {
                unix_secs_now()
            };
            let seq_next = if self.last_resp_seq >= 0 {
                self.last_resp_seq + 1
            } else {
                0
            };
            let mut resp = json!({
                "id": id,
                "object": "response",
                "created_at": created_at,
                "status": "failed",
                "output": [],
                "error": {"code": "server_error", "message": "upstream stream closed before completion"},
            });
            let (orig_model, target_model) =
                f.with_inner(|i| (i.orig_model.clone(), i.target_model.clone()));
            let model =
                if !orig_model.is_empty() && !target_model.is_empty() && target_model != orig_model
                {
                    orig_model
                } else {
                    self.resp_upstream_model.clone()
                };
            if !model.is_empty() {
                resp["model"] = Value::String(model);
            }
            let payload = json!({
                "type": "response.failed",
                "sequence_number": seq_next,
                "response": resp,
            });
            let mut out = b"event: response.failed\ndata: ".to_vec();
            out.extend_from_slice(&p429_jsonutil::to_go_json_vec(&payload));
            out.extend_from_slice(b"\n\n");
            out
        } else {
            let payload = json!({
                "type": "error",
                "error": {"type": "api_error", "message": "upstream stream closed before completion"},
            });
            let mut out = b"event: error\ndata: ".to_vec();
            out.extend_from_slice(&p429_jsonutil::to_go_json_vec(&payload));
            out.extend_from_slice(b"\n\n");
            out
        }
    }

    pub fn finish(
        &mut self,
        clean_eof: bool,
        up_cancelled: bool,
        f: &Flight,
        stats: &LiveStats,
    ) -> Vec<u8> {
        let mut direct_out = Vec::new();
        if self.finished {
            return direct_out;
        }
        self.finished = true;
        if self.sse_stream && !self.aborted_by_guard && !self.sse_pending.is_empty() {
            let pending = std::mem::take(&mut self.sse_pending);
            let coalesced = coalesce_sse_multiline_data_block(&pending);
            let flushed = self.write_and_count(&coalesced, f, stats);
            if !flushed.is_empty() {
                direct_out.extend_from_slice(&flushed);
            }
        }
        let mut guard_replaced = false;
        let incomplete_live = self.sse_stream
            && self.status == 200
            && !self.saw_stop
            && !up_cancelled
            && !self.aborted_by_guard;
        if clean_eof && !incomplete_live {
            f.delivered.store(true, Ordering::SeqCst);
        }
        if incomplete_live {
            f.set_no_stop(true);
        }
        if let Some(mut stripper) = self.stripper.take() {
            let mut tail = stripper.flush();
            if self.sse_stream {
                let (om, tm, um) = f.with_inner(|i| {
                    (
                        i.orig_model.clone(),
                        i.target_model.clone(),
                        i.upstream_model.clone(),
                    )
                });
                tail = sanitize_sse_error_lines(&tail, &om, &tm, &um);
            }
            if !tail.is_empty() {
                if (self.need_json_model_rewrite || self.need_non200_json_sanitize)
                    && self.guard.is_none()
                {
                    self.json_model_buf.extend_from_slice(&tail);
                } else {
                    f.bytes.fetch_add(tail.len() as i64, Ordering::SeqCst);
                    if let Some(g) = &mut self.guard {
                        if g.stream_released {
                            if self.tee_down {
                                f.append_content_down(&tail);
                            }
                            direct_out.extend_from_slice(&tail);
                        } else {
                            f.append_content_down(&tail);
                            g.write(&tail);
                        }
                    } else {
                        f.append_content_down(&tail);
                        direct_out.extend_from_slice(&tail);
                    }
                }
            }
            if stripper.stripped > 0 {
                log::info!(
                    "[off->low] #{} stripped {} thinking block(s) from the response (client sees thinking-off)",
                    f.id,
                    stripper.stripped
                );
            }
        }
        let mut incomplete_frame_handled = false;
        if let Some(mut rs) = self.resp_reasoning_stripper.take() {
            let mut combined_tail = Vec::new();
            if incomplete_live && !self.saw_upstream_error {
                let err_frame = self.incomplete_live_error_frame(f);
                if !err_frame.is_empty() {
                    combined_tail.extend_from_slice(&rs.feed(&err_frame));
                    incomplete_frame_handled = true;
                }
            }
            combined_tail.extend_from_slice(&rs.flush());
            if !combined_tail.is_empty() {
                if (self.need_json_model_rewrite || self.need_non200_json_sanitize)
                    && self.guard.is_none()
                {
                    self.json_model_buf.extend_from_slice(&combined_tail);
                } else {
                    f.bytes
                        .fetch_add(combined_tail.len() as i64, Ordering::SeqCst);
                    if self.tee_down {
                        f.append_content_down(&combined_tail);
                    }
                    direct_out.extend_from_slice(&combined_tail);
                }
            }
            if rs.stripped > 0 {
                log::info!(
                    "[off->low] #{} stripped {} native Responses reasoning unit(s) from the response (client sees thinking-off)",
                    f.id,
                    rs.stripped
                );
            }
        }
        let open: Vec<OpenToolCall> = std::mem::take(&mut self.open_tools).into_values().collect();
        for tr in open {
            if tr.args_empty() {
                f.note_tool_call_empty(&tr.name);
            }
        }
        if let Some(g) = self.guard.take() {
            let usage = if self.sse_stream {
                SearchGuardUsage {
                    input: self.acc.last_input,
                    cache_read: self.acc.last_cache_read,
                    cache_creation: self.acc.last_cache_creation,
                    output: self.acc.last_output,
                }
            } else {
                parse_non_stream_usage(&f.snapshot_content())
                    .map(
                        |(input, cache_read, cache_creation, output)| SearchGuardUsage {
                            input,
                            cache_read,
                            cache_creation,
                            output,
                        },
                    )
                    .unwrap_or(SearchGuardUsage {
                        input: self.acc.last_input,
                        cache_read: self.acc.last_cache_read,
                        cache_creation: self.acc.last_cache_creation,
                        output: self.acc.last_output,
                    })
            };
            let discarded = g.buffered_downstream_len();
            let (_st, _wh, mut payload, replaced) = if g.stream_released {
                (g.status, false, Vec::new(), false)
            } else {
                g.finish(f.id, &f.with_inner(|i| i.orig_model.clone()), usage)
            };
            if self.need_json_model_rewrite && !self.sse_stream {
                payload = self.rewrite_json_model_bytes(&payload, f);
            }
            if replaced {
                guard_replaced = true;
                f.set_search_guard(true);
                if self.aborted_by_guard {
                    // Archive status tracks whether upstream finished sending (cut mid-stream -> 499,
                    // matching the provider's disconnect view); downstream HTTP stays 200.
                    f.set_status(499);
                }
                if self.tee_down {
                    f.bytes.store(0, Ordering::SeqCst);
                    f.with_inner(|i| {
                        i.content_down.clear();
                        i.full_content_down = None;
                        i.full_partial_down = false;
                    });
                }
                log::info!(
                    "[search-guard] #{} {} (discarded {})",
                    f.id,
                    if self.aborted_by_guard {
                        "empty web_search_tool_result detected early; cut upstream connection immediately and synthesized the fixed no-results stream"
                    } else {
                        "all web search results were empty; synthesized the fixed no-results stream from the completed response"
                    },
                    p429_recorder::human_bytes(discarded as i64)
                );
                if !payload.is_empty() {
                    if self.tee_down {
                        f.bytes.fetch_add(payload.len() as i64, Ordering::SeqCst);
                        f.append_content_down(&payload);
                    }
                    f.delivered.store(true, Ordering::SeqCst);
                }
                direct_out.extend_from_slice(&payload);
            } else {
                direct_out.extend_from_slice(&payload);
            }
        }
        if (self.need_json_model_rewrite || self.need_non200_json_sanitize)
            && !self.json_model_buf.is_empty()
        {
            let raw = std::mem::take(&mut self.json_model_buf);
            let body_model = crate::request::extract_model(&raw);
            let rewritten = self.rewrite_json_model_bytes(&raw, f);
            let (orig_m, target_m, up_m) = f.with_inner(|i| {
                (
                    i.orig_model.clone(),
                    i.target_model.clone(),
                    i.upstream_model.clone(),
                )
            });
            let payload = crate::request::sanitize_error_json_bytes(
                &rewritten,
                &[&target_m, &up_m, &body_model],
                &orig_m,
            );
            if !payload.is_empty() {
                f.bytes.fetch_add(payload.len() as i64, Ordering::SeqCst);
                if self.tee_down {
                    f.append_content_down(&payload);
                }
                direct_out.extend_from_slice(&payload);
            }
        }

        if incomplete_live
            && !incomplete_frame_handled
            && !guard_replaced
            && !self.saw_upstream_error
        {
            let err_frame = self.incomplete_live_error_frame(f);
            if !err_frame.is_empty() {
                f.bytes.fetch_add(err_frame.len() as i64, Ordering::SeqCst);
                if self.tee_down {
                    f.append_content_down(&err_frame);
                }
                direct_out.extend_from_slice(&err_frame);
            }
        }

        let (mut counted, mut interrupted) = (false, false);
        if self.aborted_by_guard {
            // Intentional upstream cut: input/cache tokens already billed by upstream stay counted
            // (never rolled back), and missing message_stop / message_delta is expected, not an error.
            f.set_usage_totals(
                self.acc.last_input,
                self.acc.last_cache_read,
                self.acc.last_cache_creation,
                self.acc.last_output,
            );
            f.note_live_usage(
                self.acc.last_input,
                self.acc.last_cache_read,
                self.acc.last_cache_creation,
                self.acc.last_output,
                self.acc.last_output > 0,
            );
            counted = true;
        } else if self.acc.last_input == 0
            && self.acc.last_cache_read == 0
            && self.acc.last_cache_creation == 0
            && self.acc.last_output == 0
        {
            if let Some((input, cr, cc, out_t)) = parse_non_stream_usage(&f.snapshot_content()) {
                f.set_usage_totals(input, cr, cc, out_t);
                f.note_live_usage(input, cr, cc, out_t, true);
                stats.add_token_totals(input, cr, cc, out_t);
                counted = true;
            }
        } else if self.acc.saw_delta_usage {
            f.set_usage_totals(
                self.acc.last_input,
                self.acc.last_cache_read,
                self.acc.last_cache_creation,
                self.acc.last_output,
            );
            counted = true;
        } else {
            rollback_usage_stats(
                stats,
                self.acc.last_input,
                self.acc.last_cache_read,
                self.acc.last_cache_creation,
                self.acc.last_output,
            );
            f.set_usage_totals(0, 0, 0, 0);
            interrupted = true;
        }
        if counted {
            stats.add_model_usage(
                &f.real_model(),
                f.usage_totals().0,
                f.usage_totals().1,
                f.usage_totals().2,
                f.usage_totals().3,
            );
        }
        if interrupted {
            log::info!(
                "[interrupted] #{} response status {} size {} (stream incomplete; usage excluded from aggregates)",
                f.id,
                f.status(),
                p429_recorder::human_bytes(f.bytes.load(Ordering::SeqCst))
            );
        } else {
            let (it, cr, cc, _) = f.usage_totals();
            log::info!(
                "[done] #{} response status {} size {} cache-hit {}",
                f.id,
                f.status(),
                p429_recorder::human_bytes(f.bytes.load(Ordering::SeqCst)),
                p429_recorder::cache_hit_rate(cr, it, cc)
            );
        }
        if self.active_added {
            stats.add_active(-1);
            self.active_added = false;
        }
        direct_out
    }
}

pub struct ForwardCollectResult {
    pub status: u16,
    pub upstream_status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    pub last_output: i64,
}

impl ForwardCollectResult {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

pub async fn forward_collect(
    reader: &mut StreamLineReader,
    head: &[u8],
    status: u16,
    upstream_headers: &HeaderMap,
    f: &Flight,
    stats: &LiveStats,
    opts: ForwardOpts,
) -> ForwardCollectResult {
    let mut proc = ForwardProcessor::new(status, upstream_headers, f, stats, &opts);
    let mut body = Vec::new();
    if !head.is_empty() {
        body.extend_from_slice(&proc.push(head, f, stats));
    }
    let mut clean_eof = false;
    loop {
        match reader.read_line().await {
            Ok(Some(line)) => {
                if !line.is_empty() {
                    body.extend_from_slice(&proc.push(&line, f, stats));
                }
                if proc.aborted_by_guard {
                    break;
                }
            }
            Ok(None) => {
                clean_eof = true;
                break;
            }
            Err(_) => break,
        }
    }
    let up_cancelled = opts.request_cancelled;
    body.extend_from_slice(&proc.finish(clean_eof, up_cancelled, f, stats));
    ForwardCollectResult {
        status: if opts.headers_sent { 200 } else { status },
        upstream_status: status,
        headers: if opts.headers_sent {
            HeaderMap::new()
        } else {
            proc.client_headers.clone()
        },
        body,
        last_output: proc.acc.last_output,
    }
}

fn map_str(m: &Map<String, Value>, k: &str) -> String {
    m.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

fn to_int64_opt(m: &Map<String, Value>, k: &str) -> i64 {
    m.get(k).map(p429_jsonutil::to_int64).unwrap_or(0)
}

pub async fn collect_stream_to_json(
    reader: &mut StreamLineReader,
    head: &[u8],
    f: &Flight,
    stats: &LiveStats,
) -> (bool, i64, Vec<u8>) {
    let mut inband_err = None;
    let (ok, out, body) =
        collect_stream_to_json_impl(reader, head, f, stats, 200, None, &mut inband_err).await;
    (ok, out, body)
}

pub async fn collect_stream_to_json_with_status(
    reader: &mut StreamLineReader,
    head: &[u8],
    f: &Flight,
    stats: &LiveStats,
    status: u16,
) -> (bool, i64, Vec<u8>) {
    let mut inband_err = None;
    let (ok, out, body) =
        collect_stream_to_json_impl(reader, head, f, stats, status, None, &mut inband_err).await;
    (ok, out, body)
}

/// Collects a non-stream Anthropic SSE response into non-stream JSON. The 4th return value carries
/// `Some((type, message))` when upstream emitted an explicit in-band `error` frame (as opposed to a
/// silent EOF incomplete stream), so the caller can preserve the real error type/message/status.
pub async fn collect_stream_to_json_with_cancel(
    reader: &mut StreamLineReader,
    head: &[u8],
    f: &Flight,
    stats: &LiveStats,
    status: u16,
    up_cancel: &CancellationToken,
) -> (bool, i64, Vec<u8>, Option<(String, String)>) {
    let mut inband_err = None;
    let (ok, out, body) = collect_stream_to_json_impl(
        reader,
        head,
        f,
        stats,
        status,
        Some(up_cancel),
        &mut inband_err,
    )
    .await;
    (ok, out, body, inband_err)
}

pub async fn collect_stream_to_json_to_sink(
    reader: &mut StreamLineReader,
    head: &[u8],
    status: u16,
    f: &Flight,
    stats: &LiveStats,
    sink: &mut dyn ByteSink,
) -> (bool, i64) {
    let (ok, last_out, rebuilt) =
        collect_stream_to_json_with_status(reader, head, f, stats, status).await;
    if ok {
        sink.set_header("Content-Type", "application/json");
        sink.write_head(status);
        sink.write(&rebuilt);
        sink.flush();
    }
    (ok, last_out)
}

pub async fn forward_to_sink(
    reader: &mut StreamLineReader,
    head: &[u8],
    status: u16,
    upstream_headers: &HeaderMap,
    f: &Flight,
    stats: &LiveStats,
    opts: ForwardOpts,
    sink: &mut dyn ByteSink,
) -> i64 {
    let mut proc = ForwardProcessor::new(status, upstream_headers, f, stats, &opts);
    if !opts.headers_sent {
        for k in proc.client_headers.keys() {
            if let Some(v) = proc.client_headers.get(k).and_then(|v| v.to_str().ok()) {
                sink.set_header(k.as_str(), v);
            }
        }
        sink.write_head(status);
    }
    if !head.is_empty() {
        let out = proc.push(head, f, stats);
        if !out.is_empty() {
            sink.write(&out);
            sink.flush();
        }
    }
    let mut clean_eof = false;
    loop {
        match reader.read_line().await {
            Ok(Some(line)) => {
                if !line.is_empty() {
                    let out = proc.push(&line, f, stats);
                    if !out.is_empty() {
                        sink.write(&out);
                        sink.flush();
                    }
                }
                if proc.aborted_by_guard {
                    break;
                }
            }
            Ok(None) => {
                clean_eof = true;
                break;
            }
            Err(_) => break,
        }
    }
    let tail = proc.finish(clean_eof, opts.request_cancelled, f, stats);
    if !tail.is_empty() {
        sink.write(&tail);
        sink.flush();
    }
    proc.acc.last_output
}

async fn collect_stream_to_json_impl(
    reader: &mut StreamLineReader,
    head: &[u8],
    f: &Flight,
    stats: &LiveStats,
    status: u16,
    up_cancel: Option<&CancellationToken>,
    inband_err: &mut Option<(String, String)>,
) -> (bool, i64, Vec<u8>) {
    f.reset_live_usage();
    f.phase.store(1, Ordering::SeqCst);
    f.set_status(status);
    f.set_stage(p429_recorder::STAGE_FORWARD);
    stats.add_active(1);

    let mut msg_obj: Option<Map<String, Value>> = None;
    let mut usage_obj: Option<Map<String, Value>> = None;
    let mut blocks: BTreeMap<i64, Map<String, Value>> = BTreeMap::new();
    let mut acc = UsageAccumulator::default();
    let mut complete = false;
    let guard_armed = f.with_inner(|i| i.search_guard_armed);
    let mut guard_abort = false;
    let mut cur_event = String::new();

    let handle_chunk = |chunk: &[u8],
                        f: &Flight,
                        stats: &LiveStats,
                        msg_obj: &mut Option<Map<String, Value>>,
                        usage_obj: &mut Option<Map<String, Value>>,
                        blocks: &mut BTreeMap<i64, Map<String, Value>>,
                        acc: &mut UsageAccumulator,
                        complete: &mut bool,
                        guard_abort: &mut bool,
                        cur_event: &mut String,
                        inband_err: &mut Option<(String, String)>| {
        if *guard_abort || inband_err.is_some() {
            return;
        }
        for line in chunk.split_inclusive(|&c| c == b'\n') {
            if line.is_empty() {
                continue;
            }
            f.bytes.fetch_add(line.len() as i64, Ordering::SeqCst);
            f.append_content(line);
            parse_sse_stats(stats, line, acc);
            f.note_live_usage(
                acc.last_input,
                acc.last_cache_read,
                acc.last_cache_creation,
                acc.last_output,
                acc.saw_delta_usage,
            );
            let s = trim_crlf_right(line);
            if let Some(rest) = s.strip_prefix(b"event:") {
                *cur_event = String::from_utf8_lossy(trim_space_slice(rest))
                    .trim()
                    .to_string();
                continue;
            }
            if !s.starts_with(b"data:") {
                if s.is_empty() && !cur_event.is_empty() {
                    if cur_event == "error" || cur_event == "response.failed" {
                        *inband_err = Some(("api_error".to_string(), "upstream error".to_string()));
                    }
                    cur_event.clear();
                }
                continue;
            }
            let payload = trim_space_slice(&s[5..]);
            if payload.is_empty() || payload == b"[DONE]" {
                cur_event.clear();
                continue;
            }
            let event_is_error = cur_event == "error" || cur_event == "response.failed";
            cur_event.clear();
            let parsed = p429_jsonutil::parse_go_value(payload);
            if event_is_error {
                let (typ, msg) = match p429_translate::extract_upstream_error(payload) {
                    Some((t, m)) if !m.is_empty() => (t, m),
                    Some((t, _)) => {
                        let (_, m) = shapeless_event_error_pair(payload, &t, "upstream error");
                        (t, m)
                    }
                    None => shapeless_event_error_pair(payload, "api_error", "upstream error"),
                };
                *inband_err = Some((typ, msg));
                break;
            }
            let Some(ev) = parsed.as_ref().and_then(|v| v.as_object()) else {
                continue;
            };
            let ev_type = ev.get("type").and_then(|t| t.as_str()).unwrap_or("");
            if ev_type == "error"
                || (ev.get("error").is_some_and(|e| !e.is_null()) && ev_type != "message_start")
            {
                let (typ, msg) = p429_translate::extract_upstream_error(s)
                    .unwrap_or_else(|| ("api_error".to_string(), "upstream error".to_string()));
                *inband_err = Some((typ, msg));
                break;
            }
            match ev_type {
                "message_start" => {
                    if let Some(m) = ev.get("message").and_then(|m| m.as_object()) {
                        *msg_obj = Some(m.clone());
                        if let Some(u) = m.get("usage").and_then(|u| u.as_object()) {
                            *usage_obj = Some(u.clone());
                        }
                        let model = m.get("model").and_then(|v| v.as_str()).unwrap_or("");
                        if !model.is_empty() && f.with_inner(|i| i.upstream_model.is_empty()) {
                            f.set_upstream_model(model);
                        }
                    }
                }
                "content_block_start" => {
                    if let Some(cb) = ev.get("content_block").and_then(|c| c.as_object()) {
                        let idx = to_int64_opt(ev, "index");
                        blocks.insert(idx, cb.clone());
                        let t = cb.get("type").and_then(|v| v.as_str()).unwrap_or("");
                        if t == "tool_use" || t == "server_tool_use" {
                            f.note_tool_call(&map_str(cb, "name"));
                        }
                        if guard_armed
                            && t == "web_search_tool_result"
                            && matches!(cb.get("content"), Some(Value::Array(items)) if items.is_empty())
                        {
                            *guard_abort = true;
                            break;
                        }
                    }
                }
                "content_block_delta" => {
                    let idx = to_int64_opt(ev, "index");
                    let d = ev.get("delta").and_then(|d| d.as_object());
                    if let (Some(b), Some(d)) = (blocks.get_mut(&idx), d) {
                        match d.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                            "text_delta" => {
                                let v = format!("{}{}", map_str(b, "text"), map_str(d, "text"));
                                b.insert("text".into(), Value::String(v));
                            }
                            "thinking_delta" => {
                                let v =
                                    format!("{}{}", map_str(b, "thinking"), map_str(d, "thinking"));
                                b.insert("thinking".into(), Value::String(v));
                            }
                            "signature_delta" => {
                                let v = format!(
                                    "{}{}",
                                    map_str(b, "signature"),
                                    map_str(d, "signature")
                                );
                                b.insert("signature".into(), Value::String(v));
                            }
                            "input_json_delta" => {
                                let v = format!(
                                    "{}{}",
                                    map_str(b, "input"),
                                    map_str(d, "partial_json")
                                );
                                b.insert("input".into(), Value::String(v));
                            }
                            _ => {}
                        }
                    }
                }
                "message_delta" => {
                    if let Some(d) = ev.get("delta").and_then(|d| d.as_object()) {
                        if let Some(m) = msg_obj.as_mut() {
                            if let Some(sr) = d.get("stop_reason").and_then(|v| v.as_str()) {
                                m.insert("stop_reason".into(), Value::String(sr.to_string()));
                            }
                            if let Some(ss) = d.get("stop_sequence") {
                                m.insert("stop_sequence".into(), ss.clone());
                            }
                        }
                    }
                    if let Some(u) = ev.get("usage").and_then(|u| u.as_object()) {
                        let entry = usage_obj.get_or_insert_with(Map::new);
                        for (k, v) in u {
                            entry.insert(k.clone(), v.clone());
                        }
                    }
                }
                "message_stop" => {
                    *complete = true;
                }
                _ => {}
            }
        }
    };

    if !head.is_empty() {
        handle_chunk(
            head,
            f,
            stats,
            &mut msg_obj,
            &mut usage_obj,
            &mut blocks,
            &mut acc,
            &mut complete,
            &mut guard_abort,
            &mut cur_event,
            inband_err,
        );
    }
    loop {
        if guard_abort || inband_err.is_some() {
            break;
        }
        let next_line = match up_cancel {
            Some(tok) => read_line_cancellable(reader, tok).await.0,
            None => match reader.read_line().await {
                Ok(v) => v,
                Err(_) => None,
            },
        };
        match next_line {
            Some(line) => {
                if !line.is_empty() {
                    handle_chunk(
                        &line,
                        f,
                        stats,
                        &mut msg_obj,
                        &mut usage_obj,
                        &mut blocks,
                        &mut acc,
                        &mut complete,
                        &mut guard_abort,
                        &mut cur_event,
                        inband_err,
                    );
                }
            }
            None => break,
        }
    }
    if inband_err.is_some() {
        rollback_usage_stats(
            stats,
            acc.last_input,
            acc.last_cache_read,
            acc.last_cache_creation,
            acc.last_output,
        );
        log::info!(
            "[streamify] #{} upstream stream emitted in-band error; never faking 200 message JSON",
            f.id
        );
        stats.add_active(-1);
        return (false, acc.last_output, Vec::new());
    }
    if !complete && !guard_abort {
        rollback_usage_stats(
            stats,
            acc.last_input,
            acc.last_cache_read,
            acc.last_cache_creation,
            acc.last_output,
        );
        log::info!(
            "[streamify] #{} upstream stream incomplete (no message_stop); nothing written to client, whole request retried",
            f.id
        );
        stats.add_active(-1);
        return (false, acc.last_output, Vec::new());
    }

    let mut msg = msg_obj.unwrap_or_else(|| {
        let mut m = Map::new();
        m.insert("type".into(), Value::String("message".into()));
        m.insert("role".into(), Value::String("assistant".into()));
        m
    });
    msg.insert("type".into(), Value::String("message".into()));
    if msg.get("role").and_then(|v| v.as_str()).is_none() {
        msg.insert("role".into(), Value::String("assistant".into()));
    }
    let strip_thinking = f.strip_thinking.load(Ordering::SeqCst);
    let mut stripped_thinking_any = false;
    let mut content: Vec<Value> = Vec::with_capacity(blocks.len());
    for (_, mut b) in blocks {
        let btype = b
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if strip_thinking && (btype == "thinking" || btype == "redacted_thinking") {
            stripped_thinking_any = true;
            continue;
        }
        if let Some(Value::String(s)) = b.get("input") {
            if !s.is_empty() {
                if let Some(parsed) = p429_jsonutil::parse_go_value(s.as_bytes()) {
                    b.insert("input".into(), parsed);
                }
            }
        }
        if btype == "tool_use" || btype == "server_tool_use" {
            let empty = match b.get("input") {
                None | Some(Value::Null) => true,
                Some(Value::String(s)) => is_empty_args_json(s),
                Some(Value::Object(m)) => m.is_empty(),
                _ => false,
            };
            if empty {
                f.note_tool_call_empty(&map_str(&b, "name"));
            }
        }
        content.push(Value::Object(b));
    }
    let guard_replaced = guard_armed
        && (guard_abort || {
            let objs: Vec<&Map<String, Value>> =
                content.iter().filter_map(|v| v.as_object()).collect();
            content_blocks_only_empty_search_results(objs)
        });
    if guard_replaced {
        content = vec![json!({"type": "text", "text": SEARCH_GUARD_FIXED_TEXT})];
        msg.insert("stop_reason".into(), Value::String("end_turn".into()));
        msg.insert("stop_sequence".into(), Value::Null);
        if guard_abort {
            usage_obj = Some(
                json!({
                    "input_tokens": acc.last_input,
                    "cache_read_input_tokens": acc.last_cache_read,
                    "cache_creation_input_tokens": acc.last_cache_creation,
                    "output_tokens": acc.last_output,
                })
                .as_object()
                .cloned()
                .unwrap_or_default(),
            );
        }
        f.set_search_guard(true);
        if guard_abort {
            f.set_status(499);
        }
        log::info!(
            "[search-guard] #{} {}",
            f.id,
            if guard_abort {
                "empty web_search_tool_result detected early; cut upstream stream and replaced streamified JSON with the fixed no-results text"
            } else {
                "standalone search returned no results; replaced streamified JSON with the fixed no-results text"
            }
        );
    } else if content.is_empty() && strip_thinking && stripped_thinking_any {
        // All thinking blocks were stripped: emit a minimal non-empty text block so downstream
        // never sees an impossible empty assistant `content: []` on the next turn.
        content.push(json!({"type": "text", "text": " "}));
    }
    msg.insert("content".into(), Value::Array(content));
    if let Some(u) = usage_obj {
        msg.insert("usage".into(), Value::Object(u));
    }
    let (orig_model, target_model, upstream_model) = f.with_inner(|i| {
        (
            i.orig_model.clone(),
            i.target_model.clone(),
            i.upstream_model.clone(),
        )
    });
    if !target_model.is_empty() && !orig_model.is_empty() && target_model != orig_model {
        msg.insert("model".into(), Value::String(orig_model.clone()));
        if !upstream_model.is_empty() && !f.model_logged.swap(true, Ordering::SeqCst) {
            log::info!(
                "[rewrite] #{} response stream model rewritten back {} -> {}",
                f.id,
                upstream_model,
                orig_model
            );
        }
    }
    let out = p429_jsonutil::to_go_json_vec(&Value::Object(msg));

    f.set_usage_totals(
        acc.last_input,
        acc.last_cache_read,
        acc.last_cache_creation,
        acc.last_output,
    );
    stats.add_model_usage(
        &f.real_model(),
        acc.last_input,
        acc.last_cache_read,
        acc.last_cache_creation,
        acc.last_output,
    );
    log::info!(
        "[done] #{} response status {} size {} cache-hit {}",
        f.id,
        f.status(),
        p429_recorder::human_bytes(f.bytes.load(Ordering::SeqCst)),
        p429_recorder::cache_hit_rate(acc.last_cache_read, acc.last_input, acc.last_cache_creation)
    );

    if guard_replaced {
        f.bytes.store(out.len() as i64, Ordering::SeqCst);
    } else {
        f.bytes.fetch_add(out.len() as i64, Ordering::SeqCst);
    }
    f.append_content_down(&out);
    f.delivered.store(true, Ordering::SeqCst);
    log::info!(
        "[streamify] #{} stream complete; non-streaming JSON returned to client in one piece ({} output tokens)",
        f.id,
        acc.last_output
    );
    stats.add_active(-1);
    (true, acc.last_output, out)
}

pub async fn collect_responses_stream_to_json(
    reader: &mut StreamLineReader,
    head: &[u8],
    f: &Flight,
    stats: &LiveStats,
) -> (bool, i64, Vec<u8>) {
    let (ok, out, body, _) =
        collect_responses_stream_to_json_impl(reader, head, f, stats, 200, None).await;
    (ok, out, body)
}

pub async fn collect_responses_stream_to_json_with_status(
    reader: &mut StreamLineReader,
    head: &[u8],
    f: &Flight,
    stats: &LiveStats,
    status: u16,
) -> (bool, i64, Vec<u8>) {
    let (ok, out, body, _) =
        collect_responses_stream_to_json_impl(reader, head, f, stats, status, None).await;
    (ok, out, body)
}

/// Collects a non-stream native Responses SSE stream into JSON. The 4th return value carries
/// `Some((type, message))` on explicit upstream `response.failed` / `event: error` frames so
/// callers surface the real error instead of retrying as an incomplete EOF or faking success.
pub async fn collect_responses_stream_to_json_with_cancel(
    reader: &mut StreamLineReader,
    head: &[u8],
    f: &Flight,
    stats: &LiveStats,
    status: u16,
    up_cancel: &CancellationToken,
) -> (bool, i64, Vec<u8>, Option<(String, String)>) {
    collect_responses_stream_to_json_impl(reader, head, f, stats, status, Some(up_cancel)).await
}

fn collect_responses_note_model(f: &Flight, r: &Map<String, Value>) {
    let model = r.get("model").and_then(|v| v.as_str()).unwrap_or("");
    if !model.is_empty() && f.with_inner(|i| i.upstream_model.is_empty()) {
        f.set_upstream_model(model);
    }
}

#[derive(Default)]
struct ResponsesCollectState {
    resp_obj: Option<Map<String, Value>>,
    added_items: BTreeMap<i64, Value>,
    done_items: BTreeMap<i64, Value>,
    resp_tools: HashMap<String, String>,
    acc: UsageAccumulator,
    complete: bool,
    failed: bool,
    inband_err: Option<(String, String)>,
    cur_event: String,
}

/// Extracts `(type, message)` from a `response.failed` event without losing native Responses
/// `error.code` semantics (`code`/`type` preserved for native Responses downstream error JSON).
fn extract_responses_failed_pair(ev: &Map<String, Value>, raw_line: &[u8]) -> (String, String) {
    if let Some(err) = ev
        .get("response")
        .and_then(|r| r.as_object())
        .and_then(|r| r.get("error"))
        .and_then(|e| e.as_object())
    {
        let code = err.get("code").and_then(|c| c.as_str()).unwrap_or("");
        let et = err.get("type").and_then(|t| t.as_str()).unwrap_or("");
        let msg = err.get("message").and_then(|m| m.as_str()).unwrap_or("");
        let typ = if !et.is_empty() {
            et.to_string()
        } else if !code.is_empty() {
            code.to_string()
        } else {
            "server_error".to_string()
        };
        let msg = if msg.is_empty() {
            "upstream error".to_string()
        } else {
            msg.to_string()
        };
        return (typ, msg);
    }
    p429_translate::extract_upstream_error(raw_line)
        .unwrap_or_else(|| ("server_error".to_string(), "upstream error".to_string()))
}

fn collect_responses_handle_line(
    line: &[u8],
    f: &Flight,
    stats: &LiveStats,
    st: &mut ResponsesCollectState,
) {
    if st.failed || st.inband_err.is_some() {
        return;
    }
    f.bytes.fetch_add(line.len() as i64, Ordering::SeqCst);
    f.append_content(line);
    parse_responses_stream_stats(stats, line, &mut st.acc);
    f.note_live_usage(
        st.acc.last_input,
        st.acc.last_cache_read,
        st.acc.last_cache_creation,
        st.acc.last_output,
        st.acc.saw_delta_usage,
    );
    if let Some((item_id, name)) = parse_responses_tool_start(line) {
        f.note_tool_call(&name);
        st.resp_tools.insert(item_id, name);
    }
    if let Some((item_id, empty)) = parse_responses_tool_done(line) {
        if let Some(name) = st.resp_tools.remove(&item_id) {
            if !name.is_empty() && empty {
                f.note_tool_call_empty(&name);
            }
        }
    }
    let s = trim_crlf_right(line);
    if let Some(rest) = s.strip_prefix(b"event:") {
        st.cur_event = String::from_utf8_lossy(trim_space_slice(rest))
            .trim()
            .to_string();
        return;
    }
    if !s.starts_with(b"data:") {
        if s.is_empty() && !st.cur_event.is_empty() {
            if st.cur_event == "error" || st.cur_event == "response.failed" {
                st.failed = true;
                st.inband_err = Some(("server_error".to_string(), "upstream error".to_string()));
            }
            st.cur_event.clear();
        }
        return;
    }
    let payload = trim_space_slice(&s[5..]);
    if payload.is_empty() || payload == b"[DONE]" {
        st.cur_event.clear();
        return;
    }
    let event_is_error = st.cur_event == "error" || st.cur_event == "response.failed";
    st.cur_event.clear();
    let parsed = p429_jsonutil::parse_go_value(payload);
    if event_is_error {
        st.failed = true;
        st.inband_err = Some(match parsed.as_ref().and_then(|v| v.as_object()) {
            Some(ev) => {
                let ev_type = ev.get("type").and_then(|t| t.as_str()).unwrap_or("");
                if ev_type == "response.failed"
                    || ev_type == "error"
                    || ev
                        .get("response")
                        .and_then(|r| r.get("error"))
                        .is_some_and(|e| !e.is_null())
                {
                    extract_responses_failed_pair(ev, s)
                } else {
                    match p429_translate::extract_upstream_error(payload) {
                        Some((t, m)) if !m.is_empty() => (t, m),
                        _ => shapeless_event_error_pair(payload, "server_error", "upstream error"),
                    }
                }
            }
            None => shapeless_event_error_pair(payload, "server_error", "upstream error"),
        });
        return;
    }
    let Some(ev_val) = parsed else {
        return;
    };
    let Some(ev) = ev_val.as_object() else {
        return;
    };
    let ev_type = ev.get("type").and_then(|t| t.as_str()).unwrap_or("");
    if ev_type == "error"
        || (ev.get("error").is_some_and(|e| !e.is_null())
            && ev_type != "response.created"
            && ev_type != "response.in_progress"
            && ev_type != "response.completed"
            && ev_type != "response.incomplete")
    {
        st.failed = true;
        st.inband_err = Some(
            p429_translate::extract_upstream_error(s)
                .unwrap_or_else(|| ("api_error".to_string(), "upstream error".to_string())),
        );
        return;
    }
    if st.complete {
        // After a real terminal event only late error/failed frames still matter; ignore any
        // other trailing frames so the terminal response object is never overwritten.
        return;
    }
    match ev_type {
        "response.created" | "response.in_progress" => {
            if let Some(r) = ev.get("response").and_then(|r| r.as_object()) {
                if st.resp_obj.is_none() {
                    st.resp_obj = Some(r.clone());
                }
                collect_responses_note_model(f, r);
            }
        }
        "response.output_item.added" => {
            if let Some(item) = ev.get("item").and_then(|i| i.as_object()) {
                st.added_items.insert(
                    to_int64_opt(ev, "output_index"),
                    Value::Object(item.clone()),
                );
            }
        }
        "response.output_item.done" => {
            if let Some(item) = ev.get("item").and_then(|i| i.as_object()) {
                st.done_items.insert(
                    to_int64_opt(ev, "output_index"),
                    Value::Object(item.clone()),
                );
            }
        }
        "response.completed" | "response.incomplete" => {
            if !st.failed && !st.complete {
                if let Some(r) = ev.get("response").and_then(|r| r.as_object()) {
                    st.resp_obj = Some(r.clone());
                    collect_responses_note_model(f, r);
                }
                st.complete = true;
            }
        }
        "response.failed" => {
            if let Some(r) = ev.get("response").and_then(|r| r.as_object()) {
                st.resp_obj = Some(r.clone());
                collect_responses_note_model(f, r);
            }
            st.failed = true;
            st.inband_err = Some(extract_responses_failed_pair(ev, s));
        }
        _ => {}
    }
}

async fn collect_responses_stream_to_json_impl(
    reader: &mut StreamLineReader,
    head: &[u8],
    f: &Flight,
    stats: &LiveStats,
    status: u16,
    up_cancel: Option<&CancellationToken>,
) -> (bool, i64, Vec<u8>, Option<(String, String)>) {
    f.reset_live_usage();
    f.phase.store(1, Ordering::SeqCst);
    f.set_status(status);
    f.set_stage(p429_recorder::STAGE_FORWARD);
    stats.add_active(1);

    let mut st = ResponsesCollectState::default();

    if !head.is_empty() {
        for line in head.split_inclusive(|&c| c == b'\n') {
            if line.is_empty() {
                continue;
            }
            collect_responses_handle_line(line, f, stats, &mut st);
        }
    }
    loop {
        if st.failed || st.inband_err.is_some() {
            break;
        }
        let next_line = match up_cancel {
            Some(tok) => read_line_cancellable(reader, tok).await.0,
            None => reader.read_line().await.unwrap_or_default(),
        };
        match next_line {
            Some(line) => {
                if !line.is_empty() {
                    collect_responses_handle_line(&line, f, stats, &mut st);
                }
            }
            None => break,
        }
    }
    let acc = st.acc;
    if !st.complete || st.failed || st.inband_err.is_some() {
        rollback_usage_stats(
            stats,
            acc.last_input,
            acc.last_cache_read,
            acc.last_cache_creation,
            acc.last_output,
        );
        if st.failed || st.inband_err.is_some() {
            let pair = st.inband_err.unwrap_or_else(|| {
                (
                    "server_error".to_string(),
                    "upstream response failed".to_string(),
                )
            });
            log::info!(
                "[streamify] #{} upstream responses stream failed ({}); never faking 200 JSON",
                f.id,
                pair.0
            );
            stats.add_active(-1);
            return (false, acc.last_output, Vec::new(), Some(pair));
        }
        log::info!(
            "[streamify] #{} upstream responses stream incomplete (no response.completed); nothing written to client, whole request retried",
            f.id
        );
        stats.add_active(-1);
        return (false, acc.last_output, Vec::new(), None);
    }

    let mut resp = st.resp_obj.unwrap_or_default();
    resp.entry("object".to_string())
        .or_insert_with(|| Value::String("response".to_string()));
    resp.entry("status".to_string())
        .or_insert_with(|| Value::String("completed".to_string()));
    if resp
        .get("created_at")
        .map(p429_jsonutil::to_int64)
        .unwrap_or(0)
        <= 0
    {
        resp.insert("created_at".into(), Value::from(unix_secs_now()));
    }
    let terminal_has_items = resp
        .get("output")
        .and_then(|v| v.as_array())
        .map(|arr| !arr.is_empty())
        .unwrap_or(false);
    if !terminal_has_items && (!st.done_items.is_empty() || !st.added_items.is_empty()) {
        let mut merged: BTreeMap<i64, Value> = st.added_items;
        for (idx, item) in st.done_items {
            merged.insert(idx, item);
        }
        resp.insert(
            "output".into(),
            Value::Array(merged.into_values().collect()),
        );
    } else if !resp.contains_key("output") {
        resp.insert("output".into(), Value::Array(Vec::new()));
    }

    let (orig_model, target_model, upstream_model) = f.with_inner(|i| {
        (
            i.orig_model.clone(),
            i.target_model.clone(),
            i.upstream_model.clone(),
        )
    });
    if !target_model.is_empty() && !orig_model.is_empty() && target_model != orig_model {
        resp.insert("model".into(), Value::String(orig_model.clone()));
        if !upstream_model.is_empty() && !f.model_logged.swap(true, Ordering::SeqCst) {
            log::info!(
                "[rewrite] #{} response stream model rewritten back {} -> {}",
                f.id,
                upstream_model,
                orig_model
            );
        }
    }
    let out = p429_jsonutil::to_go_json_vec(&Value::Object(resp));

    f.set_usage_totals(
        acc.last_input,
        acc.last_cache_read,
        acc.last_cache_creation,
        acc.last_output,
    );
    stats.add_model_usage(
        &f.real_model(),
        acc.last_input,
        acc.last_cache_read,
        acc.last_cache_creation,
        acc.last_output,
    );
    log::info!(
        "[done] #{} response status {} size {} cache-hit {}",
        f.id,
        f.status(),
        p429_recorder::human_bytes(f.bytes.load(Ordering::SeqCst)),
        p429_recorder::cache_hit_rate(acc.last_cache_read, acc.last_input, acc.last_cache_creation)
    );

    f.bytes.fetch_add(out.len() as i64, Ordering::SeqCst);
    f.append_content_down(&out);
    f.delivered.store(true, Ordering::SeqCst);
    stats.add_active(-1);
    (true, acc.last_output, out, None)
}
