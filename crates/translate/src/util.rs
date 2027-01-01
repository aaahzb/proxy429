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
    format!("resp_{}", deterministic_hex_suffix(raw.as_bytes()))
}

/// OpenAI Responses `response.error.code` vocabulary (distinct from HTTP `error.type`).
pub(crate) fn openai_response_error_code(typ: &str) -> &'static str {
    match typ {
        "rate_limit_error" | "rate_limit_exceeded" | "tokens" | "requests" => "rate_limit_exceeded",
        _ => "server_error",
    }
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
    let err = obj.get("error").and_then(|v| v.as_object());
    if let Some(err) = err {
        let typ = obj_str(Some(err), "type").to_string();
        let code = obj_str(Some(err), "code").to_string();
        let norm = normalize_anthropic_error_type(&typ, &code);
        let msg = obj_str(Some(err), "message").to_string();
        return Some((norm, msg));
    }
    if obj.get("type").and_then(|v| v.as_str()) == Some("error") {
        let msg = obj_str(Some(obj), "message").to_string();
        let code = obj_str(Some(obj), "code").to_string();
        return Some((normalize_anthropic_error_type("", &code), msg));
    }
    if let Some(resp_err) = obj
        .get("response")
        .and_then(|v| v.as_object())
        .and_then(|r| r.get("error"))
        .and_then(|v| v.as_object())
    {
        let code = obj_str(Some(resp_err), "code").to_string();
        let typ = obj_str(Some(resp_err), "type").to_string();
        return Some((
            normalize_anthropic_error_type(&typ, &code),
            obj_str(Some(resp_err), "message").to_string(),
        ));
    }
    None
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
