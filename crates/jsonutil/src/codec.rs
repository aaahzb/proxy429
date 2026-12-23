use serde::de::Error as _;
use serde::Deserialize;
use serde_json::{Number, Value};

use crate::json::unquote_go_string;
use crate::scanner::{is_space, Scanner, SCAN_ERROR, SCAN_SKIP_SPACE};
use crate::JsonMap;

pub fn from_slice(bytes: &[u8]) -> Result<Value, serde_json::Error> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    de.disable_recursion_limit();
    let v = Value::deserialize(&mut de)?;
    de.end()?;
    Ok(v)
}

pub fn parse_go_value(bytes: &[u8]) -> Option<Value> {
    // Go json.Unmarshal into interface{} / map[string]interface{}: numbers decode as
    // float64 via strconv.ParseFloat (correctly rounded), strings via Go unquote
    // (U+FFFD for invalid UTF-8 or invalid surrogate escapes), duplicate keys keep
    // the last value, and maxNestingDepth is 10,000. Validate with the Go scanner
    // first, then walk tokens with an explicit stack so deep nesting never touches
    // the call stack.
    let mut scan = Scanner::new();
    scan.reset();
    for &c in bytes {
        scan.bytes += 1;
        if scan.step(c) == SCAN_ERROR {
            return None;
        }
    }
    if scan.eof() == SCAN_ERROR {
        return None;
    }

    enum Frame {
        Arr(Vec<Value>),
        Obj(JsonMap, String),
    }

    fn skip_ws(b: &[u8], pos: &mut usize) {
        while *pos < b.len() && is_space(b[*pos]) {
            *pos += 1;
        }
    }

    fn read_string_token(b: &[u8], pos: &mut usize) -> Option<String> {
        let start = *pos;
        let mut i = start + 1;
        while i < b.len() {
            match b[i] {
                b'\\' => i += 2,
                b'"' => {
                    *pos = i + 1;
                    return unquote_go_string(&b[start..=i]);
                }
                _ => i += 1,
            }
        }
        None
    }

    fn read_scalar(b: &[u8], pos: &mut usize) -> Option<Value> {
        skip_ws(b, pos);
        match b.get(*pos).copied()? {
            b'"' => read_string_token(b, pos).map(Value::String),
            b't' => {
                *pos += 4;
                Some(Value::Bool(true))
            }
            b'f' => {
                *pos += 5;
                Some(Value::Bool(false))
            }
            b'n' => {
                *pos += 4;
                Some(Value::Null)
            }
            _ => {
                let start = *pos;
                while *pos < b.len()
                    && matches!(b[*pos], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
                {
                    *pos += 1;
                }
                let s = std::str::from_utf8(&b[start..*pos]).ok()?;
                let f: f64 = s.parse().ok()?;
                if !f.is_finite() {
                    return None;
                }
                Number::from_f64(f).map(Value::Number)
            }
        }
    }

    let mut pos = 0usize;
    let mut stack: Vec<Frame> = Vec::new();
    let mut completed: Option<Value> = None;

    loop {
        if completed.is_none() {
            skip_ws(bytes, &mut pos);
            match bytes.get(pos).copied()? {
                b'{' => {
                    pos += 1;
                    skip_ws(bytes, &mut pos);
                    if bytes.get(pos) == Some(&b'}') {
                        pos += 1;
                        completed = Some(Value::Object(JsonMap::new()));
                    } else {
                        let k = read_string_token(bytes, &mut pos)?;
                        skip_ws(bytes, &mut pos);
                        if bytes.get(pos) != Some(&b':') {
                            return None;
                        }
                        pos += 1;
                        stack.push(Frame::Obj(JsonMap::new(), k));
                        continue;
                    }
                }
                b'[' => {
                    pos += 1;
                    skip_ws(bytes, &mut pos);
                    if bytes.get(pos) == Some(&b']') {
                        pos += 1;
                        completed = Some(Value::Array(Vec::new()));
                    } else {
                        stack.push(Frame::Arr(Vec::new()));
                        continue;
                    }
                }
                _ => completed = Some(read_scalar(bytes, &mut pos)?),
            }
        }

        // Attach completed value to top stack frame (if any), handling separators.
        if let Some(val) = completed.take() {
            match stack.last_mut() {
                None => {
                    skip_ws(bytes, &mut pos);
                    if pos != bytes.len() {
                        return None;
                    }
                    return Some(val);
                }
                Some(Frame::Arr(arr)) => {
                    arr.push(val);
                    skip_ws(bytes, &mut pos);
                    match bytes.get(pos)? {
                        b',' => {
                            pos += 1;
                            continue;
                        }
                        b']' => {
                            pos += 1;
                            let Frame::Arr(done) = stack.pop()? else {
                                return None;
                            };
                            completed = Some(Value::Array(done));
                        }
                        _ => return None,
                    }
                }
                Some(Frame::Obj(map, k)) => {
                    map.insert(std::mem::take(k), val);
                    skip_ws(bytes, &mut pos);
                    match bytes.get(pos)? {
                        b',' => {
                            pos += 1;
                            skip_ws(bytes, &mut pos);
                            let key = read_string_token(bytes, &mut pos)?;
                            skip_ws(bytes, &mut pos);
                            if bytes.get(pos) != Some(&b':') {
                                return None;
                            }
                            pos += 1;
                            if let Some(Frame::Obj(_, pk)) = stack.last_mut() {
                                *pk = key;
                            }
                            continue;
                        }
                        b'}' => {
                            pos += 1;
                            let Frame::Obj(done, _) = stack.pop()? else {
                                return None;
                            };
                            completed = Some(Value::Object(done));
                        }
                        _ => return None,
                    }
                }
            }
        }
    }
}

pub fn to_go_vec(v: &Value, escape_html: bool) -> Vec<u8> {
    let mut out = Vec::new();
    write_go_value(&mut out, v, escape_html);
    out
}

pub fn to_go_json_vec(v: &Value) -> Vec<u8> {
    to_go_vec(v, true)
}

pub fn to_go_line(v: &Value) -> Vec<u8> {
    let mut out = to_go_vec(v, true);
    out.push(b'\n');
    out
}

pub fn go_json_quote(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() + 2);
    write_json_string(&mut out, s, true);
    out
}

fn write_json_string(out: &mut Vec<u8>, s: &str, escape_html: bool) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(b'"');
    for c in s.chars() {
        match c {
            '\\' => out.extend_from_slice(b"\\\\"),
            '"' => out.extend_from_slice(b"\\\""),
            '\x08' => out.extend_from_slice(b"\\b"),
            '\x0c' => out.extend_from_slice(b"\\f"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\r' => out.extend_from_slice(b"\\r"),
            '\t' => out.extend_from_slice(b"\\t"),
            '\u{2028}' => out.extend_from_slice(b"\\u2028"),
            '\u{2029}' => out.extend_from_slice(b"\\u2029"),
            _ => {
                let code = c as u32;
                if code < 0x20 || (escape_html && matches!(c, '<' | '>' | '&')) {
                    out.extend_from_slice(b"\\u00");
                    out.push(HEX[((code >> 4) & 0xF) as usize]);
                    out.push(HEX[(code & 0xF) as usize]);
                } else if code < 0x80 {
                    out.push(code as u8);
                } else {
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                }
            }
        }
    }
    out.push(b'"');
}

fn write_go_value(out: &mut Vec<u8>, v: &Value, escape_html: bool) {
    match v {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or(0.0);
            out.extend_from_slice(format_go_float(f).as_bytes());
        }
        Value::String(s) => write_json_string(out, s, escape_html),
        Value::Array(arr) => {
            out.push(b'[');
            for (i, item) in arr.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_go_value(out, item, escape_html);
            }
            out.push(b']');
        }
        Value::Object(map) => {
            out.push(b'{');
            for (i, (k, val)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_json_string(out, k, escape_html);
                out.push(b':');
                write_go_value(out, val, escape_html);
            }
            out.push(b'}');
        }
    }
}

pub(crate) fn format_go_float(f: f64) -> String {
    // Go encoding/json floatEncoder (encode.go:571):
    // strconv.AppendFloat(b, f, fmt, -1, 64) with fmt = 'e' iff abs != 0 &&
    // (abs < 1e-6 || abs >= 1e21), else 'f', and e-0X -> e-X.
    // Go's strconv shortest mode rounds to nearest, tie to even. serde_json's
    // Number formatting uses ryu which also rounds shortest ties to even; extract
    // its (digits, decimal point) and lay out 'f' or 'e' per Go's floatEncoder.
    if f == 0.0 {
        return if f.is_sign_negative() {
            "-0".to_string()
        } else {
            "0".to_string()
        };
    }
    if !f.is_finite() {
        return "null".to_string();
    }
    let num = Number::from_f64(f).unwrap();
    let ryu_str = num.to_string();
    let negative = ryu_str.starts_with('-');
    let unsigned = if negative {
        &ryu_str[1..]
    } else {
        &ryu_str[..]
    };
    let (mant_part, exp_part) = match unsigned.find(['e', 'E']) {
        Some(p) => (
            &unsigned[..p],
            unsigned[p + 1..].parse::<i32>().unwrap_or(0),
        ),
        None => (unsigned, 0),
    };
    let point_idx = mant_part.find('.').unwrap_or(mant_part.len());
    let all_digits: String = mant_part.chars().filter(|c| *c != '.').collect();
    let trimmed = all_digits.trim_start_matches('0');
    let lz = all_digits.len() - trimmed.len();
    let digits: &str = trimmed.trim_end_matches('0');
    let nd = digits.len() as i32;
    let dp = point_idx as i32 - lz as i32 + exp_part;

    let abs = f.abs();
    let body = if abs < 1e-6 || abs >= 1e21 {
        // Scientific: d[.ddd]e(+|-)X with unpadded exponent after Go's e-0X cleanup.
        let e = dp - 1;
        let mut s = String::with_capacity(digits.len() + 8);
        s.push(digits.as_bytes()[0] as char);
        if digits.len() > 1 {
            s.push('.');
            s.push_str(&digits[1..]);
        }
        s.push('e');
        if e < 0 {
            s.push('-');
            s.push_str(&(-e).to_string());
        } else {
            s.push('+');
            s.push_str(&e.to_string());
        }
        s
    } else {
        // Fixed point, no trailing fractional zeros, no decimal point when integral.
        let mut s = String::new();
        if dp <= 0 {
            s.push_str("0.");
            for _ in 0..(-dp) {
                s.push('0');
            }
            s.push_str(digits);
        } else if dp >= nd {
            s.push_str(digits);
            for _ in 0..(dp - nd) {
                s.push('0');
            }
        } else {
            s.push_str(&digits[..dp as usize]);
            s.push('.');
            s.push_str(&digits[dp as usize..]);
        }
        s
    };
    if negative {
        format!("-{}", body)
    } else {
        body
    }
}

pub fn compact_json(raw: &[u8]) -> Result<Vec<u8>, serde_json::Error> {
    // Go encoding/json appendCompact with escape=false (indent.go:50).
    let mut out = Vec::with_capacity(raw.len());
    let mut scan = Scanner::new();
    scan.reset();
    for &c in raw {
        scan.bytes += 1;
        let v = scan.step(c);
        if v == SCAN_ERROR {
            let msg = scan
                .err
                .clone()
                .unwrap_or_else(|| "invalid JSON".to_string());
            return Err(serde_json::Error::custom(msg));
        }
        if v < SCAN_SKIP_SPACE {
            out.push(c);
        }
    }
    if scan.eof() == SCAN_ERROR {
        let msg = scan
            .err
            .clone()
            .unwrap_or_else(|| "unexpected end of JSON input".to_string());
        return Err(serde_json::Error::custom(msg));
    }
    Ok(out)
}

pub(crate) fn trim_right_json_ws(s: &[u8]) -> &[u8] {
    let mut end = s.len();
    while end > 0 && is_space(s[end - 1]) {
        end -= 1;
    }
    &s[..end]
}
