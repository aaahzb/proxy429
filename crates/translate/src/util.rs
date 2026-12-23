use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use p429_jsonutil::{compact_json, parse_go_value};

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
