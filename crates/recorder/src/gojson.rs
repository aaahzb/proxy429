//! Minimal Go-compatible JSON syntax and struct-field decoding helpers.
//!
//! Go's `encoding/json` struct decoder checks grammar on the raw token stream and then
//! converts each struct field independently: integer fields use base-10 `ParseInt`
//! semantics (so `1.0` and `1e2` fail), `null` is a no-op for non-pointer scalars and
//! nested structs, `RawMessage` captures exact token bytes (including `null`), and
//! duplicate keys apply in appearance order (merging nested structs, replacing maps).
//! Unknown fields are skipped without float64 conversion, so `1e400` in an unknown
//! field is accepted for struct targets while rejected for `map[string]interface{}`.

use p429_jsonutil::parse_go_value;
use serde_json::Value;

pub(crate) fn is_json_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

pub(crate) fn trim_json_ws(mut b: &[u8]) -> &[u8] {
    while !b.is_empty() && is_json_space(b[0]) {
        b = &b[1..];
    }
    while !b.is_empty() && is_json_space(b[b.len() - 1]) {
        b = &b[..b.len() - 1];
    }
    b
}

fn is_go_space_char(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{0b}'
            | '\u{0c}'
            | '\r'
            | ' '
            | '\u{85}'
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

fn decode_utf8_first(b: &[u8]) -> (char, usize) {
    if b.is_empty() {
        return ('\u{fffd}', 0);
    }
    let c = b[0];
    if c < 0x80 {
        return (c as char, 1);
    }
    let len = match c {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return ('\u{fffd}', 1),
    };
    if b.len() >= len {
        if let Ok(s) = std::str::from_utf8(&b[..len]) {
            if let Some(ch) = s.chars().next() {
                return (ch, len);
            }
        }
    }
    ('\u{fffd}', 1)
}

fn decode_utf8_last(b: &[u8]) -> (char, usize) {
    if b.is_empty() {
        return ('\u{fffd}', 0);
    }
    let mut start = b.len() - 1;
    let min_start = b.len().saturating_sub(4);
    while start > min_start && (b[start] & 0xc0) == 0x80 {
        start -= 1;
    }
    let (ch, size) = decode_utf8_first(&b[start..]);
    if start + size == b.len() {
        (ch, size)
    } else {
        ('\u{fffd}', 1)
    }
}

/// Equivalent to Go `bytes.TrimSpace` (Unicode White_Space, not just JSON whitespace).
pub(crate) fn trim_go_space(mut b: &[u8]) -> &[u8] {
    while !b.is_empty() {
        let c = b[0];
        if c.is_ascii() {
            if matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
                b = &b[1..];
                continue;
            }
            break;
        }
        let (ch, size) = decode_utf8_first(b);
        if is_go_space_char(ch) {
            b = &b[size..];
        } else {
            break;
        }
    }
    while !b.is_empty() {
        let last = b[b.len() - 1];
        if last.is_ascii() {
            if matches!(last, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
                b = &b[..b.len() - 1];
                continue;
            }
            break;
        }
        let (ch, size) = decode_utf8_last(b);
        if is_go_space_char(ch) {
            b = &b[..b.len() - size];
        } else {
            break;
        }
    }
    b
}

pub(crate) fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    index_subslice(haystack, needle, 0).is_some()
}

pub(crate) fn index_subslice(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > haystack.len() {
        return None;
    }
    if needle.is_empty() {
        return Some(from);
    }
    if needle.len() > haystack.len() - from {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| from + p)
}

fn scan_string(b: &[u8], start: usize) -> Option<usize> {
    if b.get(start) != Some(&b'"') {
        return None;
    }
    let mut i = start + 1;
    while i < b.len() {
        let c = b[i];
        if c == b'"' {
            return Some(i + 1);
        }
        if c < 0x20 {
            return None;
        }
        if c == b'\\' {
            i += 1;
            if i >= b.len() {
                return None;
            }
            match b[i] {
                b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => i += 1,
                b'u' => {
                    if i + 4 >= b.len() {
                        return None;
                    }
                    for k in 1..=4 {
                        if !b[i + k].is_ascii_hexdigit() {
                            return None;
                        }
                    }
                    i += 5;
                }
                _ => return None,
            }
        } else {
            i += 1;
        }
    }
    None
}

fn scan_number(b: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    if b.get(i) == Some(&b'-') {
        i += 1;
    }
    match b.get(i).copied()? {
        b'0' => i += 1,
        b'1'..=b'9' => {
            i += 1;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        }
        _ => return None,
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        if b.get(i).map(|c| c.is_ascii_digit()) != Some(true) {
            return None;
        }
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    if matches!(b.get(i), Some(b'e') | Some(b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+') | Some(b'-')) {
            i += 1;
        }
        if b.get(i).map(|c| c.is_ascii_digit()) != Some(true) {
            return None;
        }
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    Some(i)
}

/// Go `encoding/json` `checkValid` grammar check (syntax only, max nesting depth 10,000).
pub(crate) fn validate(data: &[u8]) -> bool {
    const ST_TOP_VAL: u8 = 0;
    const ST_VAL: u8 = 1;
    const ST_ARR_VAL_OR_END: u8 = 2;
    const ST_ARR_VAL: u8 = 3;
    const ST_ARR_COMMA: u8 = 4;
    const ST_OBJ_KEY_OR_END: u8 = 5;
    const ST_OBJ_KEY: u8 = 6;
    const ST_OBJ_COLON: u8 = 7;
    const ST_OBJ_COMMA: u8 = 8;
    const ST_END: u8 = 9;

    fn after_value(stack: &[u8]) -> u8 {
        match stack.last() {
            None => ST_END,
            Some(&b'[') => ST_ARR_COMMA,
            Some(_) => ST_OBJ_COMMA,
        }
    }

    let mut stack: Vec<u8> = Vec::new();
    let mut state = ST_TOP_VAL;
    let mut i = 0usize;
    loop {
        match state {
            ST_TOP_VAL | ST_VAL | ST_ARR_VAL_OR_END | ST_ARR_VAL => {
                while i < data.len() && is_json_space(data[i]) {
                    i += 1;
                }
                let Some(&c) = data.get(i) else {
                    return false;
                };
                match c {
                    b'{' => {
                        if stack.len() >= 10_000 {
                            return false;
                        }
                        stack.push(b'{');
                        i += 1;
                        state = ST_OBJ_KEY_OR_END;
                    }
                    b'[' => {
                        if stack.len() >= 10_000 {
                            return false;
                        }
                        stack.push(b'[');
                        i += 1;
                        state = ST_ARR_VAL_OR_END;
                    }
                    b'"' => {
                        let Some(end) = scan_string(data, i) else {
                            return false;
                        };
                        i = end;
                        state = after_value(&stack);
                    }
                    b't' => {
                        if !data[i..].starts_with(b"true") {
                            return false;
                        }
                        i += 4;
                        state = after_value(&stack);
                    }
                    b'f' => {
                        if !data[i..].starts_with(b"false") {
                            return false;
                        }
                        i += 5;
                        state = after_value(&stack);
                    }
                    b'n' => {
                        if !data[i..].starts_with(b"null") {
                            return false;
                        }
                        i += 4;
                        state = after_value(&stack);
                    }
                    b']' if state == ST_ARR_VAL_OR_END => {
                        i += 1;
                        stack.pop();
                        state = after_value(&stack);
                    }
                    b'-' | b'0'..=b'9' => {
                        let Some(end) = scan_number(data, i) else {
                            return false;
                        };
                        i = end;
                        state = after_value(&stack);
                    }
                    _ => return false,
                }
            }
            ST_ARR_COMMA => {
                while i < data.len() && is_json_space(data[i]) {
                    i += 1;
                }
                match data.get(i) {
                    Some(b',') => {
                        i += 1;
                        state = ST_ARR_VAL;
                    }
                    Some(b']') => {
                        i += 1;
                        stack.pop();
                        state = after_value(&stack);
                    }
                    _ => return false,
                }
            }
            ST_OBJ_KEY_OR_END | ST_OBJ_KEY => {
                while i < data.len() && is_json_space(data[i]) {
                    i += 1;
                }
                let Some(&c) = data.get(i) else {
                    return false;
                };
                if c == b'}' && state == ST_OBJ_KEY_OR_END {
                    i += 1;
                    stack.pop();
                    state = after_value(&stack);
                } else if c == b'"' {
                    let Some(end) = scan_string(data, i) else {
                        return false;
                    };
                    i = end;
                    state = ST_OBJ_COLON;
                } else {
                    return false;
                }
            }
            ST_OBJ_COLON => {
                while i < data.len() && is_json_space(data[i]) {
                    i += 1;
                }
                if data.get(i) != Some(&b':') {
                    return false;
                }
                i += 1;
                state = ST_VAL;
            }
            ST_OBJ_COMMA => {
                while i < data.len() && is_json_space(data[i]) {
                    i += 1;
                }
                match data.get(i) {
                    Some(b',') => {
                        i += 1;
                        state = ST_OBJ_KEY;
                    }
                    Some(b'}') => {
                        i += 1;
                        stack.pop();
                        state = after_value(&stack);
                    }
                    _ => return false,
                }
            }
            ST_END => {
                while i < data.len() && is_json_space(data[i]) {
                    i += 1;
                }
                return i == data.len();
            }
            _ => return false,
        }
    }
}

fn scan_value_end(b: &[u8], start: usize) -> usize {
    match b.get(start).copied() {
        Some(b'"') => scan_string(b, start).unwrap_or(b.len()),
        Some(b'{') | Some(b'[') => {
            let mut stack: Vec<u8> = Vec::new();
            let mut i = start;
            while i < b.len() {
                match b[i] {
                    b'"' => {
                        i = scan_string(b, i).unwrap_or(b.len());
                        continue;
                    }
                    b'{' => stack.push(b'}'),
                    b'[' => stack.push(b']'),
                    b'}' | b']' => {
                        stack.pop();
                        if stack.is_empty() {
                            return i + 1;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            b.len()
        }
        _ => {
            let mut i = start;
            while i < b.len() && !matches!(b[i], b',' | b']' | b'}' | b' ' | b'\t' | b'\r' | b'\n')
            {
                i += 1;
            }
            i
        }
    }
}

fn unquote_token(tok: &[u8]) -> Option<String> {
    match parse_go_value(tok) {
        Some(Value::String(s)) => Some(s),
        _ => None,
    }
}

/// Struct-target object decode: validates full JSON syntax, returns `(is_null, members)`
/// in exact appearance order with exact raw value slices. `None` means Go `json.Unmarshal`
/// would return an error for a non-pointer struct target (`null` returns `Some((true, vec![]))`).
pub(crate) fn struct_members(input: &[u8]) -> Option<(bool, Vec<(String, &[u8])>)> {
    let t = trim_json_ws(input);
    if !validate(t) {
        return None;
    }
    if t == b"null" {
        return Some((true, Vec::new()));
    }
    if t.first() != Some(&b'{') {
        return None;
    }
    let mut out = Vec::new();
    let mut i = 1usize;
    while i < t.len() {
        while i < t.len() && is_json_space(t[i]) {
            i += 1;
        }
        if i >= t.len() || t[i] == b'}' {
            break;
        }
        let kstart = i;
        let kend = scan_string(t, i)?;
        let key = unquote_token(&t[kstart..kend])?;
        i = kend;
        while i < t.len() && is_json_space(t[i]) {
            i += 1;
        }
        if t.get(i) != Some(&b':') {
            return None;
        }
        i += 1;
        while i < t.len() && is_json_space(t[i]) {
            i += 1;
        }
        let vstart = i;
        let vend = scan_value_end(t, vstart);
        if vend <= vstart {
            return None;
        }
        out.push((key, &t[vstart..vend]));
        i = vend;
        while i < t.len() && is_json_space(t[i]) {
            i += 1;
        }
        if t.get(i) == Some(&b',') {
            i += 1;
        } else {
            break;
        }
    }
    Some((false, out))
}

/// Raw JSON array element slices (exact element token bytes), `None` for non-array or invalid JSON.
pub(crate) fn array_elements(input: &[u8]) -> Option<Vec<&[u8]>> {
    let t = trim_json_ws(input);
    if !validate(t) || t.first() != Some(&b'[') {
        return None;
    }
    let mut out = Vec::new();
    let mut i = 1usize;
    while i < t.len() {
        while i < t.len() && is_json_space(t[i]) {
            i += 1;
        }
        if i >= t.len() || t[i] == b']' {
            break;
        }
        let vstart = i;
        let vend = scan_value_end(t, vstart);
        if vend <= vstart {
            return None;
        }
        out.push(&t[vstart..vend]);
        i = vend;
        while i < t.len() && is_json_space(t[i]) {
            i += 1;
        }
        if t.get(i) == Some(&b',') {
            i += 1;
        } else {
            break;
        }
    }
    Some(out)
}

pub(crate) fn key_is(key: &str, tag: &str) -> bool {
    key == tag || key.eq_ignore_ascii_case(tag)
}

/// Go string field decode: `null` leaves current value unchanged, non-string sets `err`.
pub(crate) fn dec_string(cur: &mut String, val: &[u8], err: &mut bool) {
    let t = trim_json_ws(val);
    if t == b"null" {
        return;
    }
    if t.first() == Some(&b'"') {
        match parse_go_value(t) {
            Some(Value::String(s)) => *cur = s,
            _ => *err = true,
        }
    } else {
        *err = true;
    }
}

/// Go `int` / `int64` field decode: base-10 integer text only (`1.0`/`1e2` fail), `null` no-op.
pub(crate) fn dec_i64(cur: &mut i64, val: &[u8], err: &mut bool) {
    let t = trim_json_ws(val);
    if t == b"null" {
        return;
    }
    match std::str::from_utf8(t)
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
    {
        Some(n) => *cur = n,
        None => *err = true,
    }
}

/// Go `json.RawMessage` field decode: replaces with exact token bytes including `null`.
pub(crate) fn dec_raw(cur: &mut Option<Vec<u8>>, val: &[u8]) {
    *cur = Some(trim_json_ws(val).to_vec());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validator_matches_go_grammar_edges() {
        assert!(validate(
            b"{\"a\":[1,-0,1e2,1.5e-2],\"b\":\"\\uD834\\uDD1E\"}"
        ));
        assert!(validate(b"{\"unknown\":1e400}"));
        for bad in [
            "",
            "{",
            "{\"a\":1,}",
            "[1,]",
            "[1 2]",
            "01",
            "+1",
            ".5",
            "1.",
            "1e",
            "tru",
            "true false",
            "{\"a\" 1}",
            "{\"a\":}",
            "\"unclosed",
            "\"raw\nnewline\"",
            "\"\\x41\"",
            "['a']",
        ] {
            assert!(!validate(bad.as_bytes()), "should reject {bad:?}");
        }
    }

    #[test]
    fn struct_members_handles_null_and_raw() {
        let (is_null, m) = struct_members(b"null").unwrap();
        assert!(is_null && m.is_empty());
        assert!(struct_members(b"[1]").is_none());
        let (_, m) =
            struct_members(b"{\"index\":1,\"index\":2,\"input\": { \"a\" : 1 } }").unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m[2].1, b"{ \"a\" : 1 }");
    }

    #[test]
    fn trim_go_space_includes_unicode_and_vtab() {
        let b = "\u{00a0}\u{0b} x \u{3000}".as_bytes();
        assert_eq!(trim_go_space(b), b"x");
        assert_eq!(trim_json_ws(b" \r\n{}\t "), b"{}");
    }

    #[test]
    fn dec_i64_go_rules() {
        let mut v = 7;
        let mut err = false;
        dec_i64(&mut v, b"null", &mut err);
        assert_eq!(v, 7);
        dec_i64(&mut v, b"1e2", &mut err);
        assert_eq!(v, 7);
        assert!(err);
        err = false;
        dec_i64(&mut v, b"-0", &mut err);
        assert_eq!(v, 0);
        assert!(!err);
    }
}
