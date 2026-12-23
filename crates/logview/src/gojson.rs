//! Go `encoding/json` (`json.Marshal`, `json.NewEncoder().Encode`, `json.NewDecoder().Decode`)
//! and `net/url.ParseQuery` helpers matching Go byte output and error strings.

use std::io;

use p429_config::godecode::{lookup_tag, unquote_go_bytes};
use serde::ser::Serialize;
use serde_json::ser::Formatter;

fn is_json_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

fn is_hex(c: u8) -> bool {
    c.is_ascii_hexdigit()
}

fn hex_digit(c: u8) -> u32 {
    match c {
        b'0'..=b'9' => (c - b'0') as u32,
        b'a'..=b'f' => (c - b'a') as u32 + 10,
        b'A'..=b'F' => (c - b'A') as u32 + 10,
        _ => 0,
    }
}

// Go quoteChar (encoding/json/scanner.go:600): strconv.Quote(string(c)) for a byte value (Latin-1 rune).
fn quote_char(c: u8) -> String {
    if c == b'\'' {
        return r"'\''".to_string();
    }
    if c == b'"' {
        return r#"'\"'"#.to_string();
    }
    let inner = match c {
        0x07 => r"\a".to_string(),
        0x08 => r"\b".to_string(),
        b'\t' => r"\t".to_string(),
        b'\n' => r"\n".to_string(),
        0x0b => r"\v".to_string(),
        0x0c => r"\f".to_string(),
        b'\r' => r"\r".to_string(),
        b'\\' => r"\\".to_string(),
        0x20..=0x7e => (c as char).to_string(),
        0x00..=0x1f | 0x7f..=0xa0 | 0xad => format!("\\u{:04x}", c as u32),
        _ => (c as char).to_string(),
    };
    format!("'{inner}'")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    BeginValue,
    BeginValueOrEmpty,
    BeginStringOrEmpty,
    BeginString,
    EndValue,
    EndTop,
    InString,
    InStringEsc,
    InStringEscU,
    InStringEscU1,
    InStringEscU12,
    InStringEscU123,
    Neg,
    Num1,
    Num0,
    Dot,
    Dot0,
    E,
    ESign,
    E0,
    T,
    Tr,
    Tru,
    F,
    Fa,
    Fal,
    Fals,
    N,
    Nu,
    Nul,
    Error,
}

const PARSE_OBJECT_KEY: u8 = 0;
const PARSE_OBJECT_VALUE: u8 = 1;
const PARSE_ARRAY_VALUE: u8 = 2;
const MAX_NESTING_DEPTH: usize = 10000;

const SCAN_CONTINUE: u8 = 0;
const SCAN_BEGIN_LITERAL: u8 = 1;
const SCAN_BEGIN_OBJECT: u8 = 2;
const SCAN_OBJECT_KEY: u8 = 3;
const SCAN_OBJECT_VALUE: u8 = 4;
const SCAN_END_OBJECT: u8 = 5;
const SCAN_BEGIN_ARRAY: u8 = 6;
const SCAN_ARRAY_VALUE: u8 = 7;
const SCAN_END_ARRAY: u8 = 8;
const SCAN_SKIP_SPACE: u8 = 9;
const SCAN_END: u8 = 10;
const SCAN_ERROR: u8 = 11;

struct Scanner {
    step: Step,
    end_top: bool,
    parse_state: Vec<u8>,
    err: Option<String>,
}

impl Scanner {
    fn new() -> Self {
        Self {
            step: Step::BeginValue,
            end_top: false,
            parse_state: Vec::new(),
            err: None,
        }
    }

    fn error(&mut self, c: u8, context: &str) -> u8 {
        self.step = Step::Error;
        self.err = Some(format!("invalid character {} {}", quote_char(c), context));
        SCAN_ERROR
    }

    fn push_parse_state(&mut self, c: u8, new_parse_state: u8, success_state: u8) -> u8 {
        self.parse_state.push(new_parse_state);
        if self.parse_state.len() <= MAX_NESTING_DEPTH {
            return success_state;
        }
        self.error(c, "exceeded max depth")
    }

    fn pop_parse_state(&mut self) {
        self.parse_state.pop();
        if self.parse_state.is_empty() {
            self.step = Step::EndTop;
            self.end_top = true;
        } else {
            self.step = Step::EndValue;
        }
    }

    fn state_end_value(&mut self, c: u8) -> u8 {
        let n = self.parse_state.len();
        if n == 0 {
            self.step = Step::EndTop;
            self.end_top = true;
            return self.state_end_top(c);
        }
        if is_json_space(c) {
            self.step = Step::EndValue;
            return SCAN_SKIP_SPACE;
        }
        match self.parse_state[n - 1] {
            PARSE_OBJECT_KEY => {
                if c == b':' {
                    self.parse_state[n - 1] = PARSE_OBJECT_VALUE;
                    self.step = Step::BeginValue;
                    return SCAN_OBJECT_KEY;
                }
                self.error(c, "after object key")
            }
            PARSE_OBJECT_VALUE => {
                if c == b',' {
                    self.parse_state[n - 1] = PARSE_OBJECT_KEY;
                    self.step = Step::BeginString;
                    return SCAN_OBJECT_VALUE;
                }
                if c == b'}' {
                    self.pop_parse_state();
                    return SCAN_END_OBJECT;
                }
                self.error(c, "after object key:value pair")
            }
            PARSE_ARRAY_VALUE => {
                if c == b',' {
                    self.step = Step::BeginValue;
                    return SCAN_ARRAY_VALUE;
                }
                if c == b']' {
                    self.pop_parse_state();
                    return SCAN_END_ARRAY;
                }
                self.error(c, "after array element")
            }
            _ => self.error(c, ""),
        }
    }

    fn state_end_top(&mut self, c: u8) -> u8 {
        if !is_json_space(c) {
            // Go stateEndTop records the error for the next Decode call and returns scanEnd now.
            self.error(c, "after top-level value");
        }
        SCAN_END
    }

    fn step(&mut self, c: u8) -> u8 {
        match self.step {
            Step::BeginValueOrEmpty => {
                if is_json_space(c) {
                    return SCAN_SKIP_SPACE;
                }
                if c == b']' {
                    return self.state_end_value(c);
                }
                self.state_begin_value(c)
            }
            Step::BeginValue => self.state_begin_value(c),
            Step::BeginStringOrEmpty => {
                if is_json_space(c) {
                    return SCAN_SKIP_SPACE;
                }
                if c == b'}' {
                    if let Some(last) = self.parse_state.last_mut() {
                        *last = PARSE_OBJECT_VALUE;
                    }
                    return self.state_end_value(c);
                }
                self.state_begin_string(c)
            }
            Step::BeginString => {
                if is_json_space(c) {
                    return SCAN_SKIP_SPACE;
                }
                if c == b'"' {
                    self.step = Step::InString;
                    return SCAN_BEGIN_LITERAL;
                }
                self.error(c, "looking for beginning of object key string")
            }
            Step::EndValue => self.state_end_value(c),
            Step::EndTop => self.state_end_top(c),
            Step::InString => {
                if c == b'"' {
                    self.step = Step::EndValue;
                    return SCAN_CONTINUE;
                }
                if c == b'\\' {
                    self.step = Step::InStringEsc;
                    return SCAN_CONTINUE;
                }
                if c < 0x20 {
                    return self.error(c, "in string literal");
                }
                SCAN_CONTINUE
            }
            Step::InStringEsc => match c {
                b'b' | b'f' | b'n' | b'r' | b't' | b'\\' | b'/' | b'"' => {
                    self.step = Step::InString;
                    SCAN_CONTINUE
                }
                b'u' => {
                    self.step = Step::InStringEscU;
                    SCAN_CONTINUE
                }
                _ => self.error(c, "in string escape code"),
            },
            Step::InStringEscU
            | Step::InStringEscU1
            | Step::InStringEscU12
            | Step::InStringEscU123 => {
                if is_hex(c) {
                    self.step = match self.step {
                        Step::InStringEscU => Step::InStringEscU1,
                        Step::InStringEscU1 => Step::InStringEscU12,
                        Step::InStringEscU12 => Step::InStringEscU123,
                        _ => Step::InString,
                    };
                    return SCAN_CONTINUE;
                }
                self.error(c, "in \\u hexadecimal character escape")
            }
            Step::Neg => {
                if c == b'0' {
                    self.step = Step::Num0;
                    return SCAN_CONTINUE;
                }
                if (b'1'..=b'9').contains(&c) {
                    self.step = Step::Num1;
                    return SCAN_CONTINUE;
                }
                self.error(c, "in numeric literal")
            }
            Step::Num1 => {
                if c.is_ascii_digit() {
                    self.step = Step::Num1;
                    return SCAN_CONTINUE;
                }
                self.state0(c)
            }
            Step::Num0 => self.state0(c),
            Step::Dot => {
                if c.is_ascii_digit() {
                    self.step = Step::Dot0;
                    return SCAN_CONTINUE;
                }
                self.error(c, "after decimal point in numeric literal")
            }
            Step::Dot0 => {
                if c.is_ascii_digit() {
                    return SCAN_CONTINUE;
                }
                if c == b'e' || c == b'E' {
                    self.step = Step::E;
                    return SCAN_CONTINUE;
                }
                self.state_end_value(c)
            }
            Step::E => {
                if c == b'+' || c == b'-' {
                    self.step = Step::ESign;
                    return SCAN_CONTINUE;
                }
                self.state_e_sign(c)
            }
            Step::ESign => self.state_e_sign(c),
            Step::E0 => {
                if c.is_ascii_digit() {
                    return SCAN_CONTINUE;
                }
                self.state_end_value(c)
            }
            Step::T => {
                if c == b'r' {
                    self.step = Step::Tr;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal true (expecting 'r')")
                }
            }
            Step::Tr => {
                if c == b'u' {
                    self.step = Step::Tru;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal true (expecting 'u')")
                }
            }
            Step::Tru => {
                if c == b'e' {
                    self.step = Step::EndValue;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal true (expecting 'e')")
                }
            }
            Step::F => {
                if c == b'a' {
                    self.step = Step::Fa;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal false (expecting 'a')")
                }
            }
            Step::Fa => {
                if c == b'l' {
                    self.step = Step::Fal;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal false (expecting 'l')")
                }
            }
            Step::Fal => {
                if c == b's' {
                    self.step = Step::Fals;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal false (expecting 's')")
                }
            }
            Step::Fals => {
                if c == b'e' {
                    self.step = Step::EndValue;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal false (expecting 'e')")
                }
            }
            Step::N => {
                if c == b'u' {
                    self.step = Step::Nu;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal null (expecting 'u')")
                }
            }
            Step::Nu => {
                if c == b'l' {
                    self.step = Step::Nul;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal null (expecting 'l')")
                }
            }
            Step::Nul => {
                if c == b'l' {
                    self.step = Step::EndValue;
                    SCAN_CONTINUE
                } else {
                    self.error(c, "in literal null (expecting 'l')")
                }
            }
            Step::Error => SCAN_ERROR,
        }
    }

    fn state_begin_value(&mut self, c: u8) -> u8 {
        if is_json_space(c) {
            return SCAN_SKIP_SPACE;
        }
        match c {
            b'{' => {
                self.step = Step::BeginStringOrEmpty;
                self.push_parse_state(c, PARSE_OBJECT_KEY, SCAN_BEGIN_OBJECT)
            }
            b'[' => {
                self.step = Step::BeginValueOrEmpty;
                self.push_parse_state(c, PARSE_ARRAY_VALUE, SCAN_BEGIN_ARRAY)
            }
            b'"' => {
                self.step = Step::InString;
                SCAN_BEGIN_LITERAL
            }
            b'-' => {
                self.step = Step::Neg;
                SCAN_BEGIN_LITERAL
            }
            b'0' => {
                self.step = Step::Num0;
                SCAN_BEGIN_LITERAL
            }
            b't' => {
                self.step = Step::T;
                SCAN_BEGIN_LITERAL
            }
            b'f' => {
                self.step = Step::F;
                SCAN_BEGIN_LITERAL
            }
            b'n' => {
                self.step = Step::N;
                SCAN_BEGIN_LITERAL
            }
            b'1'..=b'9' => {
                self.step = Step::Num1;
                SCAN_BEGIN_LITERAL
            }
            _ => self.error(c, "looking for beginning of value"),
        }
    }

    fn state_begin_string(&mut self, c: u8) -> u8 {
        if is_json_space(c) {
            return SCAN_SKIP_SPACE;
        }
        if c == b'"' {
            self.step = Step::InString;
            return SCAN_BEGIN_LITERAL;
        }
        self.error(c, "looking for beginning of object key string")
    }

    fn state0(&mut self, c: u8) -> u8 {
        if c == b'.' {
            self.step = Step::Dot;
            return SCAN_CONTINUE;
        }
        if c == b'e' || c == b'E' {
            self.step = Step::E;
            return SCAN_CONTINUE;
        }
        self.state_end_value(c)
    }

    fn state_e_sign(&mut self, c: u8) -> u8 {
        if c.is_ascii_digit() {
            self.step = Step::E0;
            return SCAN_CONTINUE;
        }
        self.error(c, "in exponent of numeric literal")
    }
}

// Port of Go Decoder.readValue (encoding/json/stream.go:91): returns the exact byte span of
// the first complete JSON value, leaving trailing bytes after the value untouched.
pub fn read_first_value_span(data: &[u8]) -> Result<(usize, usize), String> {
    let mut start = 0;
    while start < data.len() && is_json_space(data[start]) {
        start += 1;
    }
    if start >= data.len() {
        return Err("EOF".to_string());
    }
    let mut scan = Scanner::new();
    for i in start..data.len() {
        match scan.step(data[i]) {
            SCAN_END => return Ok((start, i)),
            SCAN_END_OBJECT | SCAN_END_ARRAY => {
                if scan.state_end_value(b' ') == SCAN_END {
                    return Ok((start, i + 1));
                }
            }
            SCAN_ERROR => {
                return Err(scan
                    .err
                    .clone()
                    .unwrap_or_else(|| "invalid JSON".to_string()));
            }
            _ => {}
        }
    }
    let mut probe = Scanner {
        step: scan.step,
        end_top: scan.end_top,
        parse_state: scan.parse_state.clone(),
        err: None,
    };
    if probe.step(b' ') == SCAN_END {
        Ok((start, data.len()))
    } else {
        Err("unexpected EOF".to_string())
    }
}

// Scan one complete JSON token starting at `pos` (already grammar-validated token).
fn token_end(b: &[u8], pos: usize) -> usize {
    match b.get(pos).copied() {
        Some(b'"') => {
            let mut i = pos + 1;
            while i < b.len() {
                if b[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if b[i] == b'"' {
                    return i + 1;
                }
                i += 1;
            }
            b.len()
        }
        Some(b'{') | Some(b'[') => {
            let mut depth = 0usize;
            let mut i = pos;
            while i < b.len() {
                match b[i] {
                    b'"' => {
                        i = token_end(b, i);
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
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
            let mut i = pos;
            while i < b.len() && !matches!(b[i], b',' | b']' | b'}' | b' ' | b'\t' | b'\r' | b'\n')
            {
                i += 1;
            }
            i
        }
    }
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && is_json_space(b[i]) {
        i += 1;
    }
    i
}

// Top-level object members in exact appearance order (duplicates preserved).
fn object_members_ordered(tok: &[u8]) -> Vec<(String, &[u8])> {
    let mut out = Vec::new();
    let mut i = skip_ws(tok, 1);
    while i < tok.len() && tok[i] != b'}' {
        if tok[i] != b'"' {
            break;
        }
        let kend = token_end(tok, i);
        let key = unquote_go_bytes(&tok[i..kend]);
        i = skip_ws(tok, kend);
        if i >= tok.len() || tok[i] != b':' {
            break;
        }
        let vstart = skip_ws(tok, i + 1);
        let vend = token_end(tok, vstart);
        out.push((key, &tok[vstart..vend]));
        i = skip_ws(tok, vend);
        if i < tok.len() && tok[i] == b',' {
            i = skip_ws(tok, i + 1);
        } else {
            break;
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Str,
    Int,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodedField {
    Str(String),
    Int(i64),
}

impl DecodedField {
    pub fn into_str(self) -> String {
        match self {
            DecodedField::Str(s) => s,
            DecodedField::Int(_) => String::new(),
        }
    }

    pub fn as_i64(&self) -> i64 {
        match self {
            DecodedField::Int(n) => *n,
            DecodedField::Str(_) => 0,
        }
    }
}

// Go json.NewDecoder(r).Decode(&struct{...}) for flat structs of string/int fields.
pub fn decode_go_flat_struct(
    data: &[u8],
    struct_type_str: &str,
    fields: &[(&'static str, FieldKind)],
) -> Result<Vec<DecodedField>, String> {
    let (s, e) = read_first_value_span(data)?;
    let tok = &data[s..e];
    let mut defaults = Vec::with_capacity(fields.len());
    for (_, kind) in fields {
        defaults.push(match kind {
            FieldKind::Str => DecodedField::Str(String::new()),
            FieldKind::Int => DecodedField::Int(0),
        });
    }
    if tok == b"null" {
        return Ok(defaults);
    }
    if tok.first() != Some(&b'{') {
        let kind = match tok.first() {
            Some(b'"') => "string",
            Some(b't') | Some(b'f') => "bool",
            Some(b'[') => "array",
            Some(b'{') => "object",
            _ => "number",
        };
        return Err(format!(
            "json: cannot unmarshal {kind} into Go value of type {struct_type_str}"
        ));
    }
    let tags: Vec<&'static str> = fields.iter().map(|(t, _)| *t).collect();
    let mut first_err: Option<String> = None;
    for (key, val) in object_members_ordered(tok) {
        let Some(matched_tag) = lookup_tag(&key, &tags) else {
            continue;
        };
        let idx = tags.iter().position(|t| *t == matched_tag).unwrap();
        match fields[idx].1 {
            FieldKind::Str => {
                if val == b"null" {
                    continue;
                }
                if val.first() == Some(&b'"') {
                    defaults[idx] = DecodedField::Str(unquote_go_bytes(val));
                } else if first_err.is_none() {
                    first_err = Some(format!(
                        "json: cannot unmarshal {} into Go struct field .{} of type string",
                        kind_name(val),
                        matched_tag
                    ));
                }
            }
            FieldKind::Int => {
                if val == b"null" {
                    continue;
                }
                let raw = std::str::from_utf8(val).unwrap_or("");
                if matches!(val.first(), Some(b'-' | b'0'..=b'9')) {
                    match raw.parse::<i64>() {
                        Ok(n) => defaults[idx] = DecodedField::Int(n),
                        Err(_) => {
                            if first_err.is_none() {
                                first_err = Some(format!(
                                    "json: cannot unmarshal number {raw} into Go struct field .{} of type int",
                                    matched_tag
                                ));
                            }
                        }
                    }
                } else if first_err.is_none() {
                    first_err = Some(format!(
                        "json: cannot unmarshal {} into Go struct field .{} of type int",
                        kind_name(val),
                        matched_tag
                    ));
                }
            }
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(defaults),
    }
}

fn kind_name(val: &[u8]) -> &'static str {
    match val.first() {
        Some(b'"') => "string",
        Some(b't') | Some(b'f') => "bool",
        Some(b'[') => "array",
        Some(b'{') => "object",
        _ => "number",
    }
}

const TYPE_LANG: &str = r#"struct { Lang string "json:\"lang\"" }"#;
const TYPE_NAME: &str = r#"struct { Name string "json:\"name\"" }"#;
const TYPE_OLD_NEW: &str = r#"struct { Old string "json:\"old\""; New string "json:\"new\"" }"#;
const TYPE_N: &str = r#"struct { N int "json:\"n\"" }"#;

pub fn decode_lang_body(data: &[u8]) -> Result<String, String> {
    let mut out = decode_go_flat_struct(data, TYPE_LANG, &[("lang", FieldKind::Str)])?;
    Ok(out.pop().unwrap().into_str())
}

pub fn decode_name_body(data: &[u8]) -> Result<String, String> {
    let mut out = decode_go_flat_struct(data, TYPE_NAME, &[("name", FieldKind::Str)])?;
    Ok(out.pop().unwrap().into_str())
}

pub fn decode_old_new_body(data: &[u8]) -> Result<(String, String), String> {
    let out = decode_go_flat_struct(
        data,
        TYPE_OLD_NEW,
        &[("old", FieldKind::Str), ("new", FieldKind::Str)],
    )?;
    let old = out[0].clone().into_str();
    let new = out[1].clone().into_str();
    Ok((old, new))
}

pub fn decode_n_body(data: &[u8]) -> Result<i64, String> {
    let out = decode_go_flat_struct(data, TYPE_N, &[("n", FieldKind::Int)])?;
    Ok(out[0].as_i64())
}

// Go strconv.ParseUint(s, 10, 64) -> uint64.
pub fn parse_u64_base10(s: &str) -> Option<u64> {
    s.parse::<u64>().ok()
}

// Go url.Values.Get after url.ParseQuery (first value; skips pairs with unescaped ';' or bad %XX escapes).
pub fn go_query_get(raw_query: Option<&str>, key: &str) -> String {
    let Some(q) = raw_query else {
        return String::new();
    };
    for pair in q.split('&') {
        if pair.is_empty() || pair.contains(';') {
            continue;
        }
        let (k_raw, v_raw) = match pair.find('=') {
            Some(eq) => (&pair[..eq], &pair[eq + 1..]),
            None => (pair, ""),
        };
        let Some(k_dec) = query_unescape(k_raw.as_bytes()) else {
            continue;
        };
        let Some(v_dec) = query_unescape(v_raw.as_bytes()) else {
            continue;
        };
        if k_dec == key.as_bytes() {
            return String::from_utf8_lossy(&v_dec).into_owned();
        }
    }
    String::new()
}

fn query_unescape(b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= b.len() || !is_hex(b[i + 1]) || !is_hex(b[i + 2]) {
                    return None;
                }
                let v = (hex_digit(b[i + 1]) << 4) | hex_digit(b[i + 2]);
                out.push(v as u8);
                i += 3;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    Some(out)
}

fn format_go_float(f: f64) -> String {
    if !f.is_finite() {
        return "null".to_string();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0" } else { "0" }.to_string();
    }
    let ryu_str = serde_json::Number::from_f64(f)
        .map(|n| n.to_string())
        .unwrap_or_else(|| format!("{f}"));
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
    let digits = trimmed.trim_end_matches('0');
    if digits.is_empty() {
        return "0".to_string();
    }
    let nd = digits.len() as i32;
    let dp = point_idx as i32 - lz as i32 + exp_part;
    let abs = f.abs();
    let body = if abs < 1e-6 || abs >= 1e21 {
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
        format!("-{body}")
    } else {
        body
    }
}

struct GoFloatFormatter;

impl Formatter for GoFloatFormatter {
    fn write_f32<W>(&mut self, writer: &mut W, value: f32) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.write_f64(writer, value as f64)
    }

    fn write_f64<W>(&mut self, writer: &mut W, value: f64) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        writer.write_all(format_go_float(value).as_bytes())
    }
}

// Byte-exact Go json.Marshal for valid-UTF-8 values (struct field order, sorted map keys,
// HTML escaping of <>& and U+2028/U+2029, Go float formatting, no trailing newline).
pub fn go_json_marshal<T: Serialize>(v: &T) -> Vec<u8> {
    let mut ser = serde_json::Serializer::with_formatter(Vec::new(), GoFloatFormatter);
    v.serialize(&mut ser).expect("serialize to Vec cannot fail");
    let raw = ser.into_inner();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0usize;
    while i < raw.len() {
        match raw[i] {
            b'<' => out.extend_from_slice(b"\\u003c"),
            b'>' => out.extend_from_slice(b"\\u003e"),
            b'&' => out.extend_from_slice(b"\\u0026"),
            0xE2 if i + 2 < raw.len() && raw[i + 1] == 0x80 && raw[i + 2] == 0xA8 => {
                out.extend_from_slice(b"\\u2028");
                i += 3;
                continue;
            }
            0xE2 if i + 2 < raw.len() && raw[i + 1] == 0x80 && raw[i + 2] == 0xA9 => {
                out.extend_from_slice(b"\\u2029");
                i += 3;
                continue;
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

// Byte-exact Go json.NewEncoder(w).Encode(v): json.Marshal + trailing '\n'.
pub fn go_json_encode<T: Serialize>(v: &T) -> Vec<u8> {
    let mut out = go_json_marshal(v);
    out.push(b'\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Serialize;

    #[test]
    fn float_format_matches_go() {
        assert_eq!(format_go_float(0.0), "0");
        assert_eq!(format_go_float(100.0), "100");
        assert_eq!(format_go_float(1.5), "1.5");
        assert_eq!(format_go_float(1e21), "1e+21");
        assert_eq!(format_go_float(1e-7), "1e-7");
        assert_eq!(format_go_float(1e-5), "0.00001");
    }

    #[test]
    fn json_marshal_escapes_and_orders() {
        #[derive(Serialize)]
        struct S {
            b: i64,
            #[serde(rename = "a")]
            a: &'static str,
        }
        let b = go_json_encode(&S {
            b: 2,
            a: "<>&\u{2028}\u{2029}",
        });
        assert_eq!(
            String::from_utf8(b).unwrap(),
            "{\"b\":2,\"a\":\"\\u003c\\u003e\\u0026\\u2028\\u2029\"}\n"
        );
    }

    #[test]
    fn decoder_matches_go_probe() {
        assert_eq!(decode_lang_body(b"").unwrap_err(), "EOF");
        assert_eq!(decode_lang_body(b"  \n\t ").unwrap_err(), "EOF");
        assert_eq!(
            decode_lang_body(br#"{"upstream":"#).unwrap_err(),
            "unexpected EOF"
        );
        assert_eq!(
            decode_lang_body(br#"{"lang":123}"#).unwrap_err(),
            "json: cannot unmarshal number into Go struct field .lang of type string"
        );
        assert_eq!(
            decode_lang_body(b"123").unwrap_err(),
            r#"json: cannot unmarshal number into Go value of type struct { Lang string "json:\"lang\"" }"#
        );
        assert_eq!(
            decode_lang_body(br#"{'lang':'en'}"#).unwrap_err(),
            r"invalid character '\'' looking for beginning of object key string"
        );
        assert_eq!(decode_lang_body(b"null").unwrap(), "");
        assert_eq!(
            decode_lang_body(br#"{"lang":"en"} trailing"#).unwrap(),
            "en"
        );
        assert_eq!(decode_lang_body(br#"{"lang":"en"}x"#).unwrap(), "en");
        assert_eq!(decode_lang_body(br#"{"LANG":"en"}"#).unwrap(), "en");
        assert_eq!(
            decode_lang_body(br#"{"lang":"\q"}"#).unwrap_err(),
            "invalid character 'q' in string escape code"
        );
        assert_eq!(
            decode_n_body(br#"{"n":1.5}"#).unwrap_err(),
            "json: cannot unmarshal number 1.5 into Go struct field .n of type int"
        );
        assert_eq!(
            decode_n_body(br#"{"n":1e2}"#).unwrap_err(),
            "json: cannot unmarshal number 1e2 into Go struct field .n of type int"
        );
        assert_eq!(decode_n_body(br#"{"n":-0}"#).unwrap(), 0);
        assert_eq!(decode_n_body(br#"{"n":null}"#).unwrap(), 0);
        assert_eq!(
            decode_n_body(b"\x0b{}").unwrap_err(),
            r"invalid character '\v' looking for beginning of value"
        );
        assert_eq!(
            decode_n_body(&[0xe4]).unwrap_err(),
            "invalid character 'ä' looking for beginning of value"
        );
        assert_eq!(
            decode_n_body(&[0xa0]).unwrap_err(),
            r"invalid character '\u00a0' looking for beginning of value"
        );
    }

    #[test]
    fn query_get_matches_go_parse_query() {
        assert_eq!(
            go_query_get(Some("base=http://a/b&ctx=123&base=http://c"), "base"),
            "http://a/b"
        );
        assert_eq!(
            go_query_get(Some("a=1;b=2&base=http://ok"), "base"),
            "http://ok"
        );
        assert_eq!(go_query_get(Some("a=1;b=2"), "a"), "");
        assert_eq!(go_query_get(Some("base=http://a%zz&ctx=5"), "base"), "");
        assert_eq!(go_query_get(Some("base=http://a%zz&ctx=5"), "ctx"), "5");
        assert_eq!(go_query_get(Some("base=a+b%20c"), "base"), "a b c");
        assert_eq!(go_query_get(None, "base"), "");
    }

    #[test]
    fn uint_parse_base10() {
        assert_eq!(parse_u64_base10("01"), Some(1));
        assert_eq!(parse_u64_base10("+1"), Some(1));
        assert_eq!(parse_u64_base10("-1"), None);
        assert_eq!(parse_u64_base10(""), None);
        assert_eq!(parse_u64_base10("18446744073709551616"), None);
    }
}
