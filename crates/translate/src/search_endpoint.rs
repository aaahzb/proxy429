use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use p429_jsonutil::{compact_json, obj_str, parse_go_value, to_go_json_vec, to_go_line};
use p429_pipeline::{http_plain_error, NextHandler, ProxyError, ProxyRequest, ProxyResponse};
use p429_platform::is_local_remote;

use crate::server::TranslateCore;
use crate::util::{go_json_type_name, go_quote_str, parse_go_map_bytes};

pub const ALPHA_SEARCH_MAX_BODY: usize = 8 << 20;
pub const ALPHA_SEARCH_CAPTURE_MAX: usize = 32 << 20;
pub const ALPHA_SEARCH_PAGE_MAX: usize = 2 << 20;
pub const ALPHA_SEARCH_TEXT_MAX: usize = 20000;
pub const ALPHA_SEARCH_HTTP_TIMEOUT_SECS: u64 = 20;

pub const ALPHA_SEARCH_INSTRUCTIONS: &str = "You are the web-search backend of a coding agent. Execute the requested web searches now with the web_search tool, then reply with a concise, factual summary of what you found. Include the source URLs inline. Do not ask clarifying questions. Write the summary in the same language as the user's request.";

fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

fn default_null_value() -> Value {
    Value::Null
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaSearchQuery {
    #[serde(default, deserialize_with = "null_default")]
    pub q: String,
    #[serde(default, deserialize_with = "null_default")]
    pub recency: i64,
    #[serde(default, deserialize_with = "null_default")]
    pub domains: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaOpenOp {
    #[serde(default, deserialize_with = "null_default")]
    pub ref_id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub lineno: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaClickOp {
    #[serde(default, deserialize_with = "null_default")]
    pub ref_id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub id: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaFindOp {
    #[serde(default, deserialize_with = "null_default")]
    pub ref_id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub pattern: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaScreenshotOp {
    #[serde(default, deserialize_with = "null_default")]
    pub ref_id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub pageno: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaFinanceOp {
    #[serde(default, deserialize_with = "null_default")]
    pub ticker: String,
    #[serde(rename = "type", default, deserialize_with = "null_default")]
    pub op_type: String,
    #[serde(default, deserialize_with = "null_default")]
    pub market: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaWeatherOp {
    #[serde(default, deserialize_with = "null_default")]
    pub location: String,
    #[serde(default, deserialize_with = "null_default")]
    pub start: String,
    #[serde(default, deserialize_with = "null_default")]
    pub duration: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaSportsOp {
    #[serde(default, deserialize_with = "null_default")]
    pub tool: String,
    #[serde(rename = "fn", default, deserialize_with = "null_default")]
    pub fn_name: String,
    #[serde(default, deserialize_with = "null_default")]
    pub league: String,
    #[serde(default, deserialize_with = "null_default")]
    pub team: String,
    #[serde(default, deserialize_with = "null_default")]
    pub opponent: String,
    #[serde(default, deserialize_with = "null_default")]
    pub date_from: String,
    #[serde(default, deserialize_with = "null_default")]
    pub date_to: String,
    #[serde(default, deserialize_with = "null_default")]
    pub num_games: i64,
    #[serde(default, deserialize_with = "null_default")]
    pub locale: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaTimeOp {
    #[serde(default, deserialize_with = "null_default")]
    pub utc_offset: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaSearchCommands {
    #[serde(default, deserialize_with = "null_default")]
    pub search_query: Vec<AlphaSearchQuery>,
    #[serde(default, deserialize_with = "null_default")]
    pub literature_search_query: Vec<AlphaSearchQuery>,
    #[serde(default, deserialize_with = "null_default")]
    pub image_query: Vec<AlphaSearchQuery>,
    #[serde(default, deserialize_with = "null_default")]
    pub open: Vec<AlphaOpenOp>,
    #[serde(default, deserialize_with = "null_default")]
    pub click: Vec<AlphaClickOp>,
    #[serde(default, deserialize_with = "null_default")]
    pub find: Vec<AlphaFindOp>,
    #[serde(default, deserialize_with = "null_default")]
    pub screenshot: Vec<AlphaScreenshotOp>,
    #[serde(default, deserialize_with = "null_default")]
    pub finance: Vec<AlphaFinanceOp>,
    #[serde(default, deserialize_with = "null_default")]
    pub weather: Vec<AlphaWeatherOp>,
    #[serde(default, deserialize_with = "null_default")]
    pub sports: Vec<AlphaSportsOp>,
    #[serde(default, deserialize_with = "null_default")]
    pub time: Vec<AlphaTimeOp>,
    #[serde(default, deserialize_with = "null_default")]
    pub response_length: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlphaSearchRequest {
    #[serde(default, deserialize_with = "null_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub model: String,
    #[serde(default = "default_null_value")]
    pub reasoning: Value,
    #[serde(default = "default_null_value")]
    pub input: Value,
    #[serde(default)]
    pub commands: Option<AlphaSearchCommands>,
    #[serde(default, deserialize_with = "null_default")]
    pub max_output_tokens: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlphaSearchResult {
    #[serde(rename = "type")]
    pub result_type: String,
    pub ref_id: String,
    pub url: String,
}

pub fn parse_alpha_search_request(raw: &[u8]) -> Result<AlphaSearchRequest, String> {
    if let Err(e) = compact_json(raw) {
        return Err(e.to_string());
    }
    match parse_go_value(raw) {
        None => Err("unexpected end of JSON input".to_string()),
        Some(Value::Null) => Ok(AlphaSearchRequest::default()),
        Some(Value::Object(_)) => {
            serde_json::from_slice::<AlphaSearchRequest>(raw).map_err(|e| e.to_string())
        }
        Some(other) => Err(format!(
            "json: cannot unmarshal {} into Go value of type translate.alphaSearchRequest",
            go_json_type_name(&other)
        )),
    }
}

pub fn alpha_search_handler(state: Arc<crate::TranslateState>, next: NextHandler) -> NextHandler {
    let core = state.core();
    Arc::new(move |req: ProxyRequest| {
        let core = core.clone();
        let next = next.clone();
        Box::pin(async move { serve_alpha_with_core(&core, next, req).await })
    })
}

pub async fn serve_alpha_search(
    state: Arc<crate::TranslateState>,
    next: NextHandler,
    req: ProxyRequest,
) -> Result<ProxyResponse, ProxyError> {
    serve_alpha_with_core(&state.core(), next, req).await
}

pub(crate) async fn serve_alpha_with_core(
    core: &TranslateCore,
    next: NextHandler,
    req: ProxyRequest,
) -> Result<ProxyResponse, ProxyError> {
    if !is_local_remote(&req.remote_addr) {
        return Ok(http_plain_error(403, "forbidden (local only)"));
    }
    if req.method == http::Method::HEAD {
        return Ok(ProxyResponse::empty(200));
    }
    if req.method != http::Method::POST {
        return Ok(http_plain_error(405, "only POST is supported"));
    }
    if req.body.len() > ALPHA_SEARCH_MAX_BODY {
        return Ok(http_plain_error(413, "request body too large"));
    }
    let sreq = match parse_alpha_search_request(&req.body) {
        Ok(r) => r,
        Err(e) => return Ok(http_plain_error(400, &format!("invalid JSON: {e}"))),
    };
    if sreq.model.trim().is_empty() {
        return Ok(http_plain_error(400, "model is required"));
    }

    let mut out_parts: Vec<String> = Vec::new();
    let mut results: Vec<AlphaSearchResult> = Vec::new();
    let mut add_results = |urls: &[String]| {
        for u in urls {
            if !u.is_empty() && !alpha_has_result(&results, u) {
                results.push(AlphaSearchResult {
                    result_type: "text_result".to_string(),
                    ref_id: u.clone(),
                    url: u.clone(),
                });
            }
        }
    };

    let (direct, direct_urls) = run_alpha_direct_commands(sreq.commands.as_ref()).await;
    if !direct.is_empty() {
        out_parts.push(direct);
    }
    add_results(&direct_urls);

    let queries = alpha_model_queries(sreq.commands.as_ref());
    if !queries.is_empty() {
        match run_alpha_model_search_with_core(core, &next, &req, &sreq, &queries).await {
            Ok((model_out, model_urls)) => {
                if !model_out.trim().is_empty() {
                    out_parts.push(model_out);
                }
                add_results(&model_urls);
            }
            Err(e) => {
                return Ok(http_plain_error(
                    502,
                    &format!("search upstream failed: {e}"),
                ));
            }
        }
    }

    let mut output = out_parts.join("\n\n").trim().to_string();
    if output.is_empty() {
        if !results.is_empty() {
            let mut s = String::from("The search completed; sources:");
            for res in &results {
                s.push_str(&format!("\n- {}", res.url));
            }
            output = s;
        } else {
            return Ok(http_plain_error(
                400,
                "no supported search command in the request",
            ));
        }
    }

    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
    );
    let results_val = if results.is_empty() {
        Value::Null
    } else {
        Value::Array(
            results
                .iter()
                .map(|r| serde_json::to_value(r).unwrap())
                .collect(),
        )
    };
    let body = to_go_line(&json!({
        "output": output,
        "results": results_val,
    }));
    Ok(ProxyResponse::from_parts(200, headers, body))
}

pub fn alpha_has_result(results: &[AlphaSearchResult], u: &str) -> bool {
    results.iter().any(|r| r.url == u)
}

pub fn alpha_has_result_url(urls: &[String], u: &str) -> bool {
    urls.iter().any(|x| x == u)
}

pub async fn run_alpha_direct_commands(
    cmds: Option<&AlphaSearchCommands>,
) -> (String, Vec<String>) {
    let Some(cmds) = cmds else {
        return (String::new(), Vec::new());
    };
    let mut parts: Vec<String> = Vec::new();
    let mut urls: Vec<String> = Vec::new();

    for op in &cmds.open {
        match fetch_title_text(&op.ref_id).await {
            Ok((title, text)) => {
                urls.push(op.ref_id.clone());
                let mut header = format!("Opened {}", op.ref_id);
                if !title.is_empty() {
                    header.push_str(&format!(" ({title})"));
                }
                parts.push(format!(
                    "{header}:\n{}",
                    alpha_clip(&text, ALPHA_SEARCH_TEXT_MAX)
                ));
            }
            Err(e) => parts.push(format!(
                "Could not open {}: {}",
                go_quote_str(&op.ref_id),
                e
            )),
        }
    }
    for op in &cmds.click {
        match fetch_title_text(&op.ref_id).await {
            Ok((title, text)) => {
                urls.push(op.ref_id.clone());
                let mut header = format!("Opened {}", op.ref_id);
                if !title.is_empty() {
                    header.push_str(&format!(" ({title})"));
                }
                parts.push(format!(
                    "{header}:\n{}",
                    alpha_clip(&text, ALPHA_SEARCH_TEXT_MAX)
                ));
            }
            Err(e) => parts.push(format!(
                "Could not open link {} from {}: {}",
                op.id,
                go_quote_str(&op.ref_id),
                e
            )),
        }
    }
    for op in &cmds.find {
        match fetch_title_text(&op.ref_id).await {
            Ok((title, text)) => {
                urls.push(op.ref_id.clone());
                let mut header = format!("Matches in {}", op.ref_id);
                if !title.is_empty() {
                    header.push_str(&format!(" ({title})"));
                }
                parts.push(format!(
                    "{header}:\n{}",
                    alpha_find_snippets(&text, &op.pattern)
                ));
            }
            Err(e) => parts.push(format!(
                "Could not search in {}: {}",
                go_quote_str(&op.ref_id),
                e
            )),
        }
    }
    for op in &cmds.screenshot {
        parts.push(format!(
            "Screenshots are not supported by this proxy (requested {} page {}).",
            go_quote_str(&op.ref_id),
            op.pageno
        ));
    }
    for op in &cmds.time {
        parts.push(crate::search_endpoint::alpha_time_at(
            crate::util::unix_secs_now(),
            &op.utc_offset,
        ));
    }
    (parts.join("\n\n"), urls)
}

pub fn alpha_literal_url(reference: &str) -> Result<String, crate::TranslateError> {
    let r = reference.trim();
    let fail = || -> crate::TranslateError {
        crate::TranslateError::Other(format!(
            "unsupported reference {} (only literal http(s) URLs are resolvable)",
            go_quote_str(r)
        ))
    };
    if r.is_empty() || r.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(fail());
    }
    let bytes = r.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return Err(fail());
            }
        }
    }
    let u = url::Url::parse(r).map_err(|_| fail())?;
    if (u.scheme() != "http" && u.scheme() != "https")
        || u.host_str().map_or(true, |h| h.is_empty())
    {
        return Err(fail());
    }
    let scheme_end = r.find("://").ok_or_else(fail)? + 3;
    let after = &r[scheme_end..];
    let path_start = after.find('/');
    let query_pos = after.find('?');
    let frag_pos = after.find('#');

    let mut out = format!("{}://", u.scheme());
    if !u.username().is_empty() {
        out.push_str(u.username());
        if let Some(pw) = u.password() {
            out.push(':');
            out.push_str(pw);
        }
        out.push('@');
    }
    if let Some(h) = u.host_str() {
        out.push_str(h);
    }
    if let Some(p) = u.port() {
        out.push(':');
        out.push_str(&p.to_string());
    }
    if let Some(ps) = path_start {
        if query_pos.map_or(true, |q| ps < q) && frag_pos.map_or(true, |f| ps < f) {
            out.push_str(u.path());
        }
    }
    if let Some(q) = u.query() {
        out.push('?');
        out.push_str(q);
    }
    if let Some(f) = u.fragment() {
        out.push('#');
        out.push_str(f);
    }
    Ok(out)
}

async fn fetch_title_text(ref_id: &str) -> Result<(String, String), String> {
    let u = alpha_literal_url(ref_id).map_err(|e| e.to_string())?;
    alpha_fetch_page(&u).await
}

pub async fn alpha_fetch_page(u: &str) -> Result<(String, String), String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(ALPHA_SEARCH_HTTP_TIMEOUT_SECS))
        .no_proxy()
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(u)
        .header(
            "User-Agent",
            "Mozilla/5.0 (compatible; proxy429-search/1.0)",
        )
        .header(
            "Accept",
            "text/html,application/xhtml+xml,text/plain,application/json;q=0.9,*/*;q=0.1",
        )
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    let ct_raw = resp
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let ct = ct_raw.to_lowercase();
    if !ct.is_empty()
        && !ct.contains("text/html")
        && !ct.contains("application/xhtml")
        && !ct.contains("text/plain")
        && !ct.contains("application/json")
    {
        return Err(format!(
            "unsupported content type {}",
            go_quote_str(&ct_raw)
        ));
    }
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(item) = stream.next().await {
        let chunk = item.map_err(|e| e.to_string())?;
        buf.extend_from_slice(&chunk);
        if buf.len() > ALPHA_SEARCH_PAGE_MAX {
            return Err(format!(
                "page is larger than {} bytes",
                ALPHA_SEARCH_PAGE_MAX
            ));
        }
    }
    let mut body = String::from_utf8_lossy(&buf).into_owned();
    let title = if ct.contains("html") || body.contains("<html") || body.contains("<!doctype") {
        let t = alpha_html_title(&body);
        body = alpha_html_to_text(&body);
        t
    } else {
        String::new()
    };
    let collapsed = body.split_whitespace().collect::<Vec<_>>().join(" ");
    Ok((title, collapsed))
}

static ALPHA_TITLE_RE: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"(?is)<title[^>]*>(.*?)</title>").unwrap());
static ALPHA_SCRIPT_RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(?is)<(script|style|noscript|template)(?-u:\b)[^>]*>.*?</(script|style|noscript|template)>")
        .unwrap()
});
static ALPHA_TAG_RE: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"(?s)<[^>]*>").unwrap());

pub fn alpha_html_title(page: &str) -> String {
    if let Some(cap) = ALPHA_TITLE_RE.captures(page) {
        if let Some(inner) = cap.get(1) {
            let decoded = html_escape::decode_html_entities(inner.as_str());
            return decoded.split_whitespace().collect::<Vec<_>>().join(" ");
        }
    }
    String::new()
}

pub fn alpha_html_to_text(page: &str) -> String {
    let s1 = ALPHA_SCRIPT_RE.replace_all(page, " ");
    let s2 = ALPHA_TAG_RE.replace_all(&s1, " ");
    let decoded = html_escape::decode_html_entities(&s2);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn alpha_find_snippets(text: &str, pattern: &str) -> String {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return "No search pattern was provided.".to_string();
    }
    let lower_text = text.to_lowercase();
    let lower_pat = pattern.to_lowercase();
    let pat_len = pattern.len();
    let mut out: Vec<String> = Vec::new();
    let mut from = 0usize;
    while out.len() < 10 {
        if from > lower_text.len() {
            break;
        }
        let Some(i) = lower_text[from..].find(&lower_pat) else {
            break;
        };
        let pos = from + i;
        let lo = pos.saturating_sub(120);
        let hi = (pos + pat_len + 120).min(text.len());
        if lo < text.len() && lo < hi {
            let raw_slice = &text.as_bytes()[lo..hi];
            let s = String::from_utf8_lossy(raw_slice);
            out.push(format!("…{}…", s.trim()));
        }
        from = pos + pat_len;
    }
    if out.is_empty() {
        return format!("No match for {}.", go_quote_str(pattern));
    }
    out.join("\n---\n")
}

pub fn alpha_time_at(now_unix: i64, offset: &str) -> String {
    let mut offset = offset.trim().to_string();
    if offset.is_empty() || offset == "Z" || offset.eq_ignore_ascii_case("UTC") {
        offset = "+00:00".to_string();
    }
    let Some(secs) = alpha_utc_offset_seconds(&offset) else {
        return format!(
            "Invalid UTC offset {} (expected the form +03:00).",
            go_quote_str(&offset)
        );
    };
    let Some(zone) = chrono::FixedOffset::east_opt(secs as i32) else {
        return format!(
            "Invalid UTC offset {} (expected the form +03:00).",
            go_quote_str(&offset)
        );
    };
    let base = chrono::DateTime::from_timestamp(now_unix, 0)
        .unwrap_or_else(|| chrono::DateTime::from_timestamp(0, 0).unwrap());
    let local = base.with_timezone(&zone);
    let rfc = if secs == 0 {
        local.format("%Y-%m-%dT%H:%M:%SZ").to_string()
    } else {
        local.format("%Y-%m-%dT%H:%M:%S%:z").to_string()
    };
    let weekday = local.format("%A").to_string();
    format!("Current time at UTC{offset}: {rfc} ({weekday})")
}

pub fn alpha_time_at_now(offset: &str) -> String {
    alpha_time_at(crate::util::unix_secs_now(), offset)
}

pub fn alpha_utc_offset_seconds(offset: &str) -> Option<i64> {
    let b = offset.as_bytes();
    if b.len() != 6 || (b[0] != b'+' && b[0] != b'-') || b[3] != b':' {
        return None;
    }
    let h = std::str::from_utf8(&b[1..3]).ok()?.parse::<i64>().ok()?;
    let m = std::str::from_utf8(&b[4..6]).ok()?.parse::<i64>().ok()?;
    if h > 14 || m > 59 {
        return None;
    }
    let mut secs = h * 3600 + m * 60;
    if b[0] == b'-' {
        secs = -secs;
    }
    Some(secs)
}

pub fn alpha_utc_offset_seconds_pair(offset: &str) -> (i64, bool) {
    match alpha_utc_offset_seconds(offset) {
        Some(v) => (v, true),
        None => (0, false),
    }
}

pub fn alpha_clip(s: &str, n: usize) -> String {
    let r: Vec<char> = s.chars().collect();
    if r.len() <= n {
        return s.to_string();
    }
    let cut: String = r[..n].iter().collect();
    format!("{cut}\n… [truncated]")
}

pub fn alpha_model_queries(cmds: Option<&AlphaSearchCommands>) -> Vec<String> {
    let Some(cmds) = cmds else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    let mut add_query = |qs: &[AlphaSearchQuery]| {
        for q in qs {
            let mut qq = q.q.trim().to_string();
            if qq.is_empty() {
                continue;
            }
            let mut extra: Vec<String> = Vec::new();
            if q.recency > 0 {
                extra.push(format!("within the last {} days", q.recency));
            }
            if !q.domains.is_empty() {
                extra.push(format!("prefer these domains: {}", q.domains.join(", ")));
            }
            if !extra.is_empty() {
                qq = format!("{qq} ({})", extra.join("; "));
            }
            out.push(qq);
        }
    };
    add_query(&cmds.search_query);
    for q in &cmds.literature_search_query {
        let s = q.q.trim();
        if !s.is_empty() {
            out.push(format!("scientific papers and primary sources: {s}"));
        }
    }
    for q in &cmds.image_query {
        let s = q.q.trim();
        if !s.is_empty() {
            out.push(format!("images and descriptions: {s}"));
        }
    }
    for op in &cmds.finance {
        if op.ticker.is_empty() {
            continue;
        }
        let mut q = format!("current {} price for ticker {}", op.op_type, op.ticker);
        if !op.market.is_empty() {
            q.push_str(&format!(" in market {}", op.market));
        }
        out.push(q);
    }
    for op in &cmds.weather {
        if op.location.is_empty() {
            continue;
        }
        let mut q = format!("weather forecast for {}", op.location);
        if !op.start.is_empty() {
            q.push_str(&format!(" starting {}", op.start));
        }
        if op.duration > 0 {
            q.push_str(&format!(" for {} days", op.duration));
        }
        out.push(q);
    }
    for op in &cmds.sports {
        let fields = [
            "sports".to_string(),
            op.league.clone(),
            op.fn_name.clone(),
            op.team.clone(),
            op.opponent.clone(),
            op.date_from.clone(),
            op.date_to.clone(),
        ];
        let kept: Vec<String> = fields
            .iter()
            .map(|f| f.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
        if kept.len() > 2 {
            out.push(kept.join(" "));
        }
    }
    out
}

pub fn alpha_search_input(req: &AlphaSearchRequest, prompt: &str) -> Result<Value, String> {
    let mut items: Vec<Value> = Vec::new();
    match &req.input {
        Value::Null => {}
        Value::String(s) => {
            if !s.trim().is_empty() {
                items.push(json!({
                    "type": "message",
                    "role": "user",
                    "content": s,
                }));
            }
        }
        Value::Array(arr) => {
            for it in arr {
                if it.as_object().is_some() {
                    items.push(it.clone());
                }
            }
        }
        other => {
            return Err(format!(
                "invalid search input: json: cannot unmarshal {} into Go value of type []interface {{}}",
                go_json_type_name(other)
            ));
        }
    }
    items.push(json!({
        "type": "message",
        "role": "user",
        "content": prompt,
    }));
    Ok(Value::Array(items))
}

pub async fn run_alpha_model_search(
    state: &crate::TranslateState,
    next: &NextHandler,
    outer_req: &ProxyRequest,
    req: &AlphaSearchRequest,
    queries: &[String],
) -> Result<(String, Vec<String>), String> {
    run_alpha_model_search_with_core(&state.core(), next, outer_req, req, queries).await
}

pub async fn run_alpha_model_search_with_core(
    core: &TranslateCore,
    next: &NextHandler,
    outer_req: &ProxyRequest,
    req: &AlphaSearchRequest,
    queries: &[String],
) -> Result<(String, Vec<String>), String> {
    let mut prompt = String::from(
        "Run the following web search request(s) and summarize the findings with source URLs:\n",
    );
    for (i, q) in queries.iter().enumerate() {
        prompt.push_str(&format!("{}. {}\n", i + 1, q));
    }
    let mut body = Map::new();
    body.insert("model".to_string(), Value::String(req.model.clone()));
    body.insert("stream".to_string(), Value::Bool(false));
    body.insert(
        "instructions".to_string(),
        Value::String(ALPHA_SEARCH_INSTRUCTIONS.to_string()),
    );
    body.insert("tools".to_string(), json!([{"type": "web_search"}]));
    let input = alpha_search_input(req, &prompt)?;
    body.insert("input".to_string(), input);
    if req.max_output_tokens > 0 {
        body.insert(
            "max_output_tokens".to_string(),
            Value::from(req.max_output_tokens),
        );
    }
    let body_json = to_go_json_vec(&Value::Object(body));

    let mut meta = p429_pipeline::RequestMeta::default();
    meta.alpha_search = true;
    meta.cancel = outer_req.meta.cancel.clone();
    let mut r2 = outer_req.internal_child(
        "/v1/responses",
        Bytes::from(body_json),
        outer_req.headers.clone(),
        meta,
    );
    r2.method = http::Method::POST;
    r2.remote_addr = outer_req.remote_addr.clone();

    let resp = crate::server::serve_responses_with_core(core, next.clone(), r2)
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status.as_u16();
    let collected = resp.collect(ALPHA_SEARCH_CAPTURE_MAX).await;
    let (_st, _headers, b) = match collected {
        Ok(v) => v,
        Err(_) => {
            return Err(format!(
                "search response exceeded {} bytes",
                ALPHA_SEARCH_CAPTURE_MAX
            ));
        }
    };
    if status != 0 && status != 200 {
        let body_str = String::from_utf8_lossy(&b);
        return Err(format!(
            "HTTP {}: {}",
            status,
            alpha_clip(body_str.trim(), 500)
        ));
    }
    let root = match parse_go_map_bytes(&b) {
        Ok(Some(m)) => m,
        Ok(None) => Map::new(),
        Err(e) => return Err(format!("invalid search response: {e}")),
    };
    let mut text_parts: Vec<String> = Vec::new();
    let mut urls: Vec<String> = Vec::new();
    if let Some(out) = root.get("output").and_then(|v| v.as_array()) {
        for item in out {
            let item = item.as_object();
            match obj_str(item, "type") {
                "message" => {
                    if let Some(content) = item
                        .and_then(|m| m.get("content"))
                        .and_then(|v| v.as_array())
                    {
                        for c in content {
                            let cm = c.as_object();
                            match obj_str(cm, "type") {
                                "output_text" | "text" => {
                                    let t = obj_str(cm, "text");
                                    if !t.trim().is_empty() {
                                        text_parts.push(t.to_string());
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                "web_search_call" => {
                    let sources = item
                        .and_then(|m| m.get("action"))
                        .and_then(|v| v.as_object())
                        .and_then(|a| a.get("sources"))
                        .and_then(|v| v.as_array());
                    if let Some(sources) = sources {
                        for s in sources {
                            let u = obj_str(s.as_object(), "url");
                            if !u.is_empty() && !alpha_has_result_url(&urls, u) {
                                urls.push(u.to_string());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok((text_parts.join("\n"), urls))
}
