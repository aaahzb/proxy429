use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use p429_jsonutil::{compact_json, obj_str, parse_go_value};

pub fn go_json_type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Mirrors `json.Unmarshal(b, &map[string]interface{})`: validates the full JSON first
/// (Go `checkValid`), then rejects non-object top-level values other than `null`.
pub fn parse_go_map_bytes(b: &[u8]) -> Result<Option<Map<String, Value>>, String> {
    if let Err(e) = compact_json(b) {
        return Err(e.to_string());
    }
    match parse_go_value(b) {
        Some(Value::Object(m)) => Ok(Some(m)),
        Some(Value::Null) => Ok(None),
        Some(other) => Err(format!(
            "json: cannot unmarshal {} into Go value of type map[string]interface {{}}",
            go_json_type_name(&other)
        )),
        None => Err(format!(
            "json: cannot unmarshal number into Go value of type float64"
        )),
    }
}

pub fn go_unmarshal_any(raw: &[u8]) -> Result<Value, String> {
    if let Err(e) = compact_json(raw) {
        return Err(e.to_string());
    }
    match parse_go_value(raw) {
        Some(v) => Ok(v),
        None => Err("json: cannot unmarshal number into Go value of type float64".to_string()),
    }
}

pub fn go_quote_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{07}' => out.push_str("\\a"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0b}' => out.push_str("\\v"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c if c.is_control() => {
                let code = c as u32;
                if code <= 0xffff {
                    out.push_str(&format!("\\u{:04x}", code));
                } else {
                    out.push_str(&format!("\\U{:08x}", code));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn go_status_text(status: u16) -> &'static str {
    http::StatusCode::from_u16(status)
        .ok()
        .and_then(|s| s.canonical_reason())
        .unwrap_or("")
}

/// Go `time.Time{}.Unix()` is year 1 (unrepresentable on Windows `SystemTime`, which starts at 1601).
/// Use 1601-01-01T00:00:00Z (exact `FILETIME` zero) as the Go zero-time sentinel.
pub fn go_zero_system_time() -> SystemTime {
    UNIX_EPOCH
        .checked_sub(Duration::from_secs(11_644_473_600))
        .unwrap_or(UNIX_EPOCH)
}

pub fn is_go_zero_time(ts: SystemTime) -> bool {
    ts <= go_zero_system_time()
}

pub fn system_time_unix_secs(ts: SystemTime) -> i64 {
    match ts.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

pub fn unix_secs_now() -> i64 {
    system_time_unix_secs(SystemTime::now())
}

pub(crate) fn random_hex_token(bytes: usize) -> String {
    let mut out = String::with_capacity(bytes * 2);
    for _ in 0..bytes {
        let b: u8 = rand::random();
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub(crate) fn deterministic_hex_suffix(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

pub(crate) fn fallback_response_id(msg: &Map<String, Value>) -> String {
    let raw = crate::responses_tools::canonical_json(Some(msg));
    clean_openai_hex_id("resp_", &raw)
}

/// Deterministic 24-hex-character OpenAI-compatible ID with the given native prefix.
/// Suffixes are pure lowercase hex (no underscores, no upstream ID fragments, no brand strings).
pub fn clean_openai_hex_id(prefix: &str, seed: &str) -> String {
    let domain_seed = format!("{prefix}\u{1f}{seed}");
    let h1 = deterministic_hex_suffix(domain_seed.as_bytes());
    let mut h: u64 = 0x9e37_79b9_7f4a_7c15 ^ 0xcbf2_9ce4_8422_2325;
    for &b in domain_seed.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h ^= h >> 29;
    format!("{prefix}{h1}{:08x}", (h >> 16) & 0xffff_ffff)
}

fn is_clean_alnum_suffix(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Normalizes an upstream message ID into an OpenAI Responses `resp_<hex>` ID.
/// Keeps an already-clean `resp_<alnum>` value; never emits `resp_msg_...`.
pub fn clean_response_id(raw_id: &str, msg: Option<&Map<String, Value>>) -> String {
    if let Some(rest) = raw_id.strip_prefix("resp_") {
        if is_clean_alnum_suffix(rest) {
            return raw_id.to_string();
        }
    }
    if raw_id.is_empty() {
        if let Some(m) = msg {
            return fallback_response_id(m);
        }
    }
    clean_openai_hex_id("resp_", raw_id)
}

/// Normalizes an upstream tool-use ID into an OpenAI `call_<hex>` ID for downstream echo.
/// Round-trips symmetrically: the client echoes `call_<hex>` back in tool results, which request
/// translation already passes back as the matching `tool_use.id` / `tool_use_id` pair.
pub fn clean_call_id(raw_id: &str, fallback_seed: &str) -> String {
    if let Some(rest) = raw_id.strip_prefix("call_") {
        if is_clean_alnum_suffix(rest) {
            return raw_id.to_string();
        }
    }
    let seed = if raw_id.is_empty() {
        fallback_seed
    } else {
        raw_id
    };
    clean_openai_hex_id("call_", seed)
}

/// Normalizes an upstream chat/message ID into a clean `chatcmpl-<hex>` ID (never `chatcmpl-msg_...`).
pub fn clean_chat_completion_id(raw_id: &str, msg: Option<&Map<String, Value>>) -> String {
    if let Some(rest) = raw_id.strip_prefix("chatcmpl-") {
        if is_clean_alnum_suffix(rest) {
            return raw_id.to_string();
        }
    }
    if raw_id.is_empty() {
        if let Some(m) = msg {
            let raw = crate::responses_tools::canonical_json(Some(m));
            return clean_openai_hex_id("chatcmpl-", &raw);
        }
    }
    clean_openai_hex_id("chatcmpl-", raw_id)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UpstreamErrorDetail {
    pub raw_type: String,
    pub code: String,
    pub message: String,
    pub param: Option<Value>,
}

pub fn error_detail_from_map(obj: &Map<String, Value>) -> Option<UpstreamErrorDetail> {
    let non_null_clone = |m: &Map<String, Value>, k: &str| -> Option<Value> {
        m.get(k).filter(|v| !v.is_null()).cloned()
    };
    if let Some(err_v) = obj.get("error").filter(|v| !v.is_null()) {
        if let Some(err) = err_v.as_object() {
            let rt = obj_str(Some(err), "type");
            let raw_type = if rt == "error" { "" } else { rt }.to_string();
            let code = obj_str(Some(err), "code").to_string();
            let mut message = obj_str(Some(err), "message").to_string();
            if message.is_empty() {
                message = obj_str(Some(obj), "message").to_string();
            }
            let param = non_null_clone(err, "param").or_else(|| non_null_clone(obj, "param"));
            return Some(UpstreamErrorDetail {
                raw_type,
                code,
                message,
                param,
            });
        }
        if let Some(s) = err_v.as_str() {
            let message = if !s.is_empty() {
                s.to_string()
            } else {
                obj_str(Some(obj), "message").to_string()
            };
            return Some(UpstreamErrorDetail {
                raw_type: obj_str(Some(obj), "error_type").to_string(),
                code: obj_str(Some(obj), "code").to_string(),
                message,
                param: non_null_clone(obj, "param"),
            });
        }
        return Some(UpstreamErrorDetail {
            raw_type: String::new(),
            code: obj_str(Some(obj), "code").to_string(),
            message: obj_str(Some(obj), "message").to_string(),
            param: non_null_clone(obj, "param"),
        });
    }
    if obj.get("type").and_then(|v| v.as_str()) == Some("error") {
        let mut message = obj_str(Some(obj), "message").to_string();
        if message.is_empty() {
            message = obj_str(Some(obj), "error").to_string();
        }
        return Some(UpstreamErrorDetail {
            raw_type: String::new(),
            code: obj_str(Some(obj), "code").to_string(),
            message,
            param: non_null_clone(obj, "param"),
        });
    }
    if let Some(resp) = obj.get("response").and_then(|v| v.as_object()) {
        if resp.get("error").is_some_and(|e| !e.is_null()) {
            if let Some(mut det) = error_detail_from_map(resp) {
                if det.message.is_empty() {
                    det.message = obj_str(Some(obj), "message").to_string();
                }
                if det.param.is_none() {
                    det.param = non_null_clone(obj, "param");
                }
                return Some(det);
            }
        }
    }
    None
}

pub fn extract_upstream_error_detail(payload: &[u8]) -> Option<UpstreamErrorDetail> {
    for line in payload.split(|&c| c == b'\n') {
        let line = trim_go_slice(line);
        if let Some(rest) = line.strip_prefix(b"data:") {
            let rest = trim_go_slice(rest);
            if rest == b"[DONE]" {
                continue;
            }
            if let Some(Value::Object(obj)) = parse_go_value(rest) {
                if let Some(det) = error_detail_from_map(&obj) {
                    return Some(det);
                }
            }
        }
    }
    let trimmed = trim_go_slice(payload);
    if let Some(Value::Object(obj)) = parse_go_value(trimmed) {
        if let Some(det) = error_detail_from_map(&obj) {
            return Some(det);
        }
    }
    if let (Some(a), Some(b)) = (
        payload.iter().position(|&c| c == b'{'),
        payload.iter().rposition(|&c| c == b'}'),
    ) {
        if b > a {
            if let Some(Value::Object(obj)) = parse_go_value(&payload[a..=b]) {
                if let Some(det) = error_detail_from_map(&obj) {
                    return Some(det);
                }
            }
        }
    }
    None
}

fn official_openai_response_failed_code(s: &str) -> Option<&'static str> {
    match s {
        "server_error" => Some("server_error"),
        "rate_limit_exceeded" => Some("rate_limit_exceeded"),
        "invalid_prompt" => Some("invalid_prompt"),
        "data_residency_mismatch" => Some("data_residency_mismatch"),
        "bio_policy" => Some("bio_policy"),
        "misalignment_policy_violation" => Some("misalignment_policy_violation"),
        "vector_store_timeout" => Some("vector_store_timeout"),
        "invalid_image" => Some("invalid_image"),
        "invalid_image_format" => Some("invalid_image_format"),
        "invalid_base64_image" => Some("invalid_base64_image"),
        "invalid_image_url" => Some("invalid_image_url"),
        "image_too_large" => Some("image_too_large"),
        "image_too_small" => Some("image_too_small"),
        "image_parse_error" => Some("image_parse_error"),
        "image_content_policy_violation" => Some("image_content_policy_violation"),
        "invalid_image_mode" => Some("invalid_image_mode"),
        "image_file_too_large" => Some("image_file_too_large"),
        "unsupported_image_media_type" => Some("unsupported_image_media_type"),
        "empty_image_file" => Some("empty_image_file"),
        "failed_to_download_image" => Some("failed_to_download_image"),
        "image_file_not_found" => Some("image_file_not_found"),
        _ => None,
    }
}

pub fn openai_response_failed_code(code: &str, raw_type: &str, norm_type: &str) -> &'static str {
    if !code.is_empty() {
        if let Some(c) = official_openai_response_failed_code(code) {
            return c;
        }
    }
    if !raw_type.is_empty() {
        if let Some(c) = official_openai_response_failed_code(raw_type) {
            return c;
        }
    }
    if matches!(
        code,
        "insufficient_quota" | "rate_limit_exceeded" | "rate_limit_error" | "tokens" | "requests"
    ) || matches!(
        raw_type,
        "insufficient_quota" | "rate_limit_exceeded" | "rate_limit_error" | "tokens" | "requests"
    ) || norm_type == "rate_limit_error"
    {
        return "rate_limit_exceeded";
    }
    if matches!(
        code,
        "context_length_exceeded"
            | "invalid_prompt"
            | "invalid_request_error"
            | "unsupported_parameter"
    ) || matches!(
        raw_type,
        "context_length_exceeded"
            | "invalid_prompt"
            | "invalid_request_error"
            | "unsupported_parameter"
    ) || matches!(
        norm_type,
        "context_length_exceeded"
            | "invalid_prompt"
            | "invalid_request_error"
            | "unsupported_parameter"
    ) {
        return "invalid_prompt";
    }
    "server_error"
}

pub fn http_status_for_inband_error(
    detail: Option<&UpstreamErrorDetail>,
    norm_type: &str,
    upstream_http_status: u16,
) -> u16 {
    if (400..600).contains(&upstream_http_status) {
        return upstream_http_status;
    }
    let status_for_tag = |tag: &str| -> Option<u16> {
        match tag {
            "rate_limit_exceeded"
            | "insufficient_quota"
            | "rate_limit_error"
            | "tokens"
            | "requests" => Some(429),
            "invalid_api_key"
            | "authentication_error"
            | "invalid_authentication"
            | "unauthorized" => Some(401),
            "permission_denied" | "permission_error" | "forbidden" => Some(403),
            "model_not_found" | "not_found_error" | "not_found" => Some(404),
            "request_too_large" => Some(413),
            "context_length_exceeded"
            | "invalid_prompt"
            | "unsupported_parameter"
            | "invalid_request_error"
            | "string_above_max_length"
            | "invalid_value" => Some(400),
            t if t.starts_with("invalid_image") || t.starts_with("image_") => Some(400),
            _ => None,
        }
    };
    if let Some(d) = detail {
        for tag in [&d.code, &d.raw_type] {
            if !tag.is_empty() {
                if let Some(st) = status_for_tag(&tag.to_lowercase()) {
                    return st;
                }
            }
        }
    }
    stream_error_http_status(norm_type)
}

pub(crate) fn inband_error_state_parts(
    data: &Map<String, Value>,
) -> (String, String, String, String) {
    let det = error_detail_from_map(data);
    let code = det.as_ref().map(|d| d.code.clone()).unwrap_or_default();
    let raw_typ = det.as_ref().map(|d| d.raw_type.clone()).unwrap_or_default();
    let mut msg = det.map(|d| d.message).unwrap_or_default();
    if msg.is_empty() {
        msg = "Internal server error".to_string();
    }
    let mut typ = anthropic_error_type_for_detail(&raw_typ, &code, "");
    if typ.is_empty() {
        typ = "api_error".to_string();
    }
    (typ, msg, code, raw_typ)
}

/// OpenAI Responses `response.error.code` vocabulary (distinct from HTTP `error.type`).
#[allow(dead_code)]
pub(crate) fn openai_response_error_code(typ: &str) -> &'static str {
    openai_response_failed_code("", typ, &normalize_anthropic_error_type(typ, ""))
}

/// Code-aware Anthropic error type mapping: maps provider `(raw_type, code)` pairs into the
/// Anthropic `error.type` vocabulary. Shared by the proxy entry layer and the translate writers
/// so HTTP status and `error.type` stay truthful for code-carried errors such as
/// `insufficient_quota` (429 `rate_limit_error`), `invalid_api_key` (401) or
/// `context_length_exceeded` (400).
pub fn anthropic_error_type_for_detail(raw_type: &str, code: &str, fallback_typ: &str) -> String {
    if !raw_type.is_empty() && raw_type != "error" {
        let n = normalize_anthropic_error_type(raw_type, code);
        if n != "api_error" || raw_type == "api_error" {
            return n;
        }
    }
    let alias_typ = |tag: &str| -> &'static str {
        if tag.starts_with("invalid_image") || tag.starts_with("image_") {
            return "invalid_request_error";
        }
        match tag {
            "rate_limit_exceeded"
            | "rate_limit_error"
            | "insufficient_quota"
            | "tokens"
            | "requests" => "rate_limit_error",
            "invalid_api_key"
            | "invalid_authentication"
            | "authentication_error"
            | "unauthorized" => "authentication_error",
            "permission_denied" | "permission_error" | "forbidden" => "permission_error",
            "model_not_found" | "not_found" | "not_found_error" => "not_found_error",
            "request_too_large" => "request_too_large",
            "context_length_exceeded"
            | "invalid_prompt"
            | "invalid_request_error"
            | "invalid_value"
            | "string_above_max_length" => "invalid_request_error",
            "overloaded" | "overloaded_error" => "overloaded_error",
            _ => "",
        }
    };
    for tag in [code, raw_type] {
        if tag.is_empty() || tag == "error" {
            continue;
        }
        let mapped = alias_typ(&tag.to_lowercase());
        if !mapped.is_empty() {
            return normalize_anthropic_error_type(mapped, code);
        }
    }
    if !fallback_typ.is_empty() && fallback_typ != "error" {
        let n = normalize_anthropic_error_type(fallback_typ, code);
        if n != "api_error" || fallback_typ == "api_error" {
            return n;
        }
    }
    "api_error".to_string()
}

/// Shared SSE error-frame predicate so the writers' pre-head error detection and the converters'
/// `handle_event` always agree on whether a parsed SSE block is an upstream error.
pub fn sse_error_block(event: &str, data: &Map<String, Value>) -> bool {
    event == "error"
        || event == "response.failed"
        || obj_str(Some(data), "type") == "error"
        || obj_str(Some(data), "type") == "response.failed"
        || data.get("error").is_some_and(|e| !e.is_null())
        || data
            .get("response")
            .and_then(|r| r.get("error"))
            .is_some_and(|e| !e.is_null())
}

/// Maps provider error `type`/`code` pairs into Anthropic's native `error.type` vocabulary so
/// emitted downstream error bodies never carry foreign type strings such as OpenAI's `"tokens"` or
/// `"requests"` (a rate-limit error stays a rate-limit error, never `overloaded_error`).
pub fn normalize_anthropic_error_type(typ: &str, code: &str) -> String {
    if code == "rate_limit_exceeded"
        || matches!(
            typ,
            "rate_limit_error" | "rate_limit_exceeded" | "tokens" | "requests"
        )
    {
        return "rate_limit_error".to_string();
    }
    match typ {
        "invalid_request_error"
        | "authentication_error"
        | "permission_error"
        | "not_found_error"
        | "timeout_error"
        | "api_error"
        | "overloaded_error"
        | "request_too_large"
        | "billing_error" => typ.to_string(),
        _ => "api_error".to_string(),
    }
}

pub(crate) fn stream_error_http_status(typ: &str) -> u16 {
    match typ {
        "rate_limit_error" => 429,
        "overloaded_error" => 503,
        "invalid_request_error" => 400,
        "authentication_error" => 401,
        "permission_error" => 403,
        "not_found_error" => 404,
        "request_too_large" => 413,
        _ => 502,
    }
}

fn error_pair_from_json(obj: &Map<String, Value>) -> Option<(String, String)> {
    let det = error_detail_from_map(obj)?;
    let typ = anthropic_error_type_for_detail(&det.raw_type, &det.code, "");
    Some((typ, det.message))
}

pub fn extract_upstream_error(payload: &[u8]) -> Option<(String, String)> {
    for line in payload.split(|&c| c == b'\n') {
        let line = trim_go_slice(line);
        if let Some(rest) = line.strip_prefix(b"data:") {
            let rest = trim_go_slice(rest);
            if let Some(Value::Object(obj)) = parse_go_value(rest) {
                if let Some((typ, mut msg)) = error_pair_from_json(&obj) {
                    if msg.is_empty() {
                        msg = "Internal server error".to_string();
                    }
                    return Some((typ, msg));
                }
            }
        }
    }
    let trimmed = trim_go_slice(payload);
    if let Some(Value::Object(obj)) = parse_go_value(trimmed) {
        if let Some((typ, mut msg)) = error_pair_from_json(&obj) {
            if msg.is_empty() {
                msg = "upstream error".to_string();
            }
            return Some((typ, msg));
        }
    }
    if let (Some(a), Some(b)) = (
        payload.iter().position(|&c| c == b'{'),
        payload.iter().rposition(|&c| c == b'}'),
    ) {
        if b > a {
            if let Some(Value::Object(obj)) = parse_go_value(&payload[a..=b]) {
                if let Some((typ, mut msg)) = error_pair_from_json(&obj) {
                    if msg.is_empty() {
                        msg = "upstream error".to_string();
                    }
                    return Some((typ, msg));
                }
            }
        }
    }
    None
}

fn trim_go_slice(mut b: &[u8]) -> &[u8] {
    while let Some((first, rest)) = b.split_first() {
        if first.is_ascii_whitespace() {
            b = rest;
        } else {
            break;
        }
    }
    while let Some((last, rest)) = b.split_last() {
        if last.is_ascii_whitespace() {
            b = rest;
        } else {
            break;
        }
    }
    b
}
