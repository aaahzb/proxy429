//! Local Go `encoding/json`-faithful decoding, scanning, string quoting, and serde helpers.
//!
//! `p429-config` has zero internal crate dependencies, so the JSON syntax scanner, unquoting,
//! struct type-error formatting, and serde null/presence helpers live here. `parse_config`
//! uses the AST-based `GoCtx` decoder to reproduce Go's exact `json.Unmarshal` and
//! `json.Decoder` (`DisallowUnknownFields`) error strings and field-merge/null semantics.

use std::collections::BTreeMap;
use std::marker::PhantomData;

use serde::de::{DeserializeOwned, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use crate::types::{
    ClassifierRoute, Config, ConfigPresence, EnhanceSearchConfig, FastRoute, LazyApplyConfig,
    MultimodalRoute, RouteRule, SearchRoute,
};

pub fn is_empty_str(s: &String) -> bool {
    s.is_empty()
}

pub fn is_false(b: &bool) -> bool {
    !*b
}

pub fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// Case-insensitive whitelist check mirroring Go's `DisallowUnknownFields` key matching.
pub fn check_known_keys(keys: &[String], allowed: &[&str], context: &str) -> Result<(), String> {
    for key in keys {
        if !allowed.iter().any(|a| a.eq_ignore_ascii_case(key)) {
            let msg = format!("json: unknown field {}", go_quote(key));
            return Err(if context.is_empty() {
                msg
            } else {
                format!("{context}: {msg}")
            });
        }
    }
    Ok(())
}

pub fn lookup_tag(key: &str, tags: &[&'static str]) -> Option<&'static str> {
    for &t in tags {
        if t == key {
            return Some(t);
        }
    }
    for &t in tags {
        if t.eq_ignore_ascii_case(key) {
            return Some(t);
        }
    }
    // Match Go encoding/json's Unicode SimpleFold for the two non-ASCII runes that fold to ASCII.
    let folded = go_fold_key(key);
    for &t in tags {
        if t.len() == folded.len() && t.as_bytes().eq_ignore_ascii_case(folded.as_bytes()) {
            return Some(t);
        }
    }
    None
}

fn go_fold_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for c in key.chars() {
        match c {
            '\u{212A}' => out.push('k'),
            '\u{017F}' => out.push('s'),
            _ => out.extend(c.to_lowercase()),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// String escaping and quoting
// ---------------------------------------------------------------------------

pub fn append_json_string(out: &mut Vec<u8>, s: &str, escape_html: bool) {
    out.push(b'"');
    let mut rest = s;
    while let Some(idx) = rest.find(['\u{2028}', '\u{2029}']) {
        append_json_string_inner_no_ls(out, &rest[..idx], escape_html);
        if rest[idx..].starts_with('\u{2028}') {
            out.extend_from_slice(b"\\u2028");
            rest = &rest[idx + 3..];
        } else {
            out.extend_from_slice(b"\\u2029");
            rest = &rest[idx + 3..];
        }
    }
    append_json_string_inner_no_ls(out, rest, escape_html);
    out.push(b'"');
}

fn append_json_string_inner_no_ls(out: &mut Vec<u8>, s: &str, escape_html: bool) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &b in s.as_bytes() {
        match b {
            b'"' | b'\\' => {
                out.push(b'\\');
                out.push(b);
            }
            b'<' | b'>' | b'&' if escape_html => {
                out.extend_from_slice(b"\\u00");
                out.push(HEX[(b >> 4) as usize]);
                out.push(HEX[(b & 0xf) as usize]);
            }
            b'\x08' => out.extend_from_slice(b"\\b"),
            b'\x0c' => out.extend_from_slice(b"\\f"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0x00..=0x1f => {
                out.extend_from_slice(b"\\u00");
                out.push(HEX[(b >> 4) as usize]);
                out.push(HEX[(b & 0xf) as usize]);
            }
            _ => out.push(b),
        }
    }
}

pub fn go_json_string(s: &str, escape_html: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() + 2);
    append_json_string(&mut out, s, escape_html);
    out
}

/// Go `strconv.Quote` / `fmt %q` for strings.
pub fn go_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0b' => out.push_str("\\v"),
            _ if (' '..='~').contains(&c) => out.push(c),
            _ if go_is_print(c) => out.push(c),
            _ => {
                let u = c as u32;
                if u < 0x100 {
                    out.push_str(&format!("\\x{u:02x}"));
                } else if u < 0x10000 {
                    out.push_str(&format!("\\u{u:04x}"));
                } else {
                    out.push_str(&format!("\\U{u:08x}"));
                }
            }
        }
    }
    out.push('"');
    out
}

fn go_is_print(c: char) -> bool {
    if c.is_control() {
        return false;
    }
    // Exclude separator (Zl/Zp) and common Cf format runes that Go's unicode.IsPrint excludes.
    let u = c as u32;
    !matches!(
        u,
        0x00ad
            | 0x061c
            | 0x180e
            | 0x1680
            | 0x2000..=0x200f
            | 0x2028..=0x202e
            | 0x205f..=0x206f
            | 0x3000
            | 0xd800..=0xdfff
            | 0xfeff
            | 0xfff9..=0xfffb
            | 0x20000..=0xe0001
    ) && !(u >= 0x2028 && u <= 0x2029)
}

fn quote_char(c: u8) -> String {
    if c == b'\'' {
        return "'\\''".to_string();
    }
    if c == b'"' {
        return "'\"'".to_string();
    }
    let s: String = (c as char).to_string();
    let inner = go_quote(&s);
    format!("'{}'", &inner[1..inner.len() - 1])
}

// ---------------------------------------------------------------------------
// Go encoding/json scanner (syntax validation + single-value scanning)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
    State1,
    State0,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanOp {
    Continue,
    Stop,
    Error,
}

struct GoScanner {
    step: Step,
    end_top: bool,
    parse_state: Vec<u8>,
    err: Option<String>,
}

fn is_json_space(c: u8) -> bool {
    c == b' ' || c == b'\t' || c == b'\r' || c == b'\n'
}

impl GoScanner {
    fn new() -> Self {
        Self {
            step: Step::BeginValue,
            end_top: false,
            parse_state: Vec::new(),
            err: None,
        }
    }

    fn error(&mut self, c: u8, context: &str) -> ScanOp {
        self.step = Step::Error;
        self.err = Some(format!("invalid character {} {}", quote_char(c), context));
        ScanOp::Error
    }

    fn push_parse_state(&mut self, c: u8, new_ps: u8, next_step: Step) -> ScanOp {
        self.parse_state.push(new_ps);
        if self.parse_state.len() > MAX_NESTING_DEPTH {
            return self.error(c, "exceeded max depth");
        }
        self.step = next_step;
        ScanOp::Continue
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

    fn end_value(&mut self, c: u8) -> ScanOp {
        let n = self.parse_state.len();
        if n == 0 {
            self.step = Step::EndTop;
            self.end_top = true;
            return self.end_top_step(c);
        }
        if is_json_space(c) {
            self.step = Step::EndValue;
            return ScanOp::Continue;
        }
        match self.parse_state[n - 1] {
            PARSE_OBJECT_KEY => {
                if c == b':' {
                    self.parse_state[n - 1] = PARSE_OBJECT_VALUE;
                    self.step = Step::BeginValue;
                    return ScanOp::Continue;
                }
                self.error(c, "after object key")
            }
            PARSE_OBJECT_VALUE => {
                if c == b',' {
                    self.parse_state[n - 1] = PARSE_OBJECT_KEY;
                    self.step = Step::BeginString;
                    return ScanOp::Continue;
                }
                if c == b'}' {
                    self.pop_parse_state();
                    return ScanOp::Continue;
                }
                self.error(c, "after object key:value pair")
            }
            PARSE_ARRAY_VALUE => {
                if c == b',' {
                    self.step = Step::BeginValue;
                    return ScanOp::Continue;
                }
                if c == b']' {
                    self.pop_parse_state();
                    return ScanOp::Continue;
                }
                self.error(c, "after array element")
            }
            _ => self.error(c, ""),
        }
    }

    fn end_top_step(&mut self, c: u8) -> ScanOp {
        if !is_json_space(c) {
            self.error(c, "after top-level value");
        }
        ScanOp::Stop
    }

    fn step_once(&mut self, c: u8) -> ScanOp {
        if self.step == Step::Error {
            return ScanOp::Error;
        }
        let st = self.step;
        match st {
            Step::BeginValueOrEmpty => {
                if is_json_space(c) {
                    return ScanOp::Continue;
                }
                if c == b']' {
                    return self.end_value(c);
                }
                self.step = Step::BeginValue;
                self.step_once(c)
            }
            Step::BeginValue => {
                if is_json_space(c) {
                    return ScanOp::Continue;
                }
                match c {
                    b'{' => self.push_parse_state(c, PARSE_OBJECT_KEY, Step::BeginStringOrEmpty),
                    b'[' => self.push_parse_state(c, PARSE_ARRAY_VALUE, Step::BeginValueOrEmpty),
                    b'"' => {
                        self.step = Step::InString;
                        ScanOp::Continue
                    }
                    b'-' => {
                        self.step = Step::Neg;
                        ScanOp::Continue
                    }
                    b'0' => {
                        self.step = Step::State0;
                        ScanOp::Continue
                    }
                    b't' => {
                        self.step = Step::T;
                        ScanOp::Continue
                    }
                    b'f' => {
                        self.step = Step::F;
                        ScanOp::Continue
                    }
                    b'n' => {
                        self.step = Step::N;
                        ScanOp::Continue
                    }
                    b'1'..=b'9' => {
                        self.step = Step::State1;
                        ScanOp::Continue
                    }
                    _ => self.error(c, "looking for beginning of value"),
                }
            }
            Step::BeginStringOrEmpty => {
                if is_json_space(c) {
                    return ScanOp::Continue;
                }
                if c == b'}' {
                    let n = self.parse_state.len();
                    self.parse_state[n - 1] = PARSE_OBJECT_VALUE;
                    return self.end_value(c);
                }
                self.step = Step::BeginString;
                self.step_once(c)
            }
            Step::BeginString => {
                if is_json_space(c) {
                    return ScanOp::Continue;
                }
                if c == b'"' {
                    self.step = Step::InString;
                    return ScanOp::Continue;
                }
                self.error(c, "looking for beginning of object key string")
            }
            Step::EndValue => self.end_value(c),
            Step::EndTop => self.end_top_step(c),
            Step::InString => {
                if c == b'"' {
                    self.step = Step::EndValue;
                    return ScanOp::Continue;
                }
                if c == b'\\' {
                    self.step = Step::InStringEsc;
                    return ScanOp::Continue;
                }
                if c < 0x20 {
                    return self.error(c, "in string literal");
                }
                ScanOp::Continue
            }
            Step::InStringEsc => match c {
                b'b' | b'f' | b'n' | b'r' | b't' | b'\\' | b'/' | b'"' => {
                    self.step = Step::InString;
                    ScanOp::Continue
                }
                b'u' => {
                    self.step = Step::InStringEscU;
                    ScanOp::Continue
                }
                _ => self.error(c, "in string escape code"),
            },
            Step::InStringEscU
            | Step::InStringEscU1
            | Step::InStringEscU12
            | Step::InStringEscU123 => {
                let is_hex = c.is_ascii_hexdigit();
                if is_hex {
                    self.step = match st {
                        Step::InStringEscU => Step::InStringEscU1,
                        Step::InStringEscU1 => Step::InStringEscU12,
                        Step::InStringEscU12 => Step::InStringEscU123,
                        _ => Step::InString,
                    };
                    ScanOp::Continue
                } else {
                    self.error(c, "in \\u hexadecimal character escape")
                }
            }
            Step::Neg => {
                if c == b'0' {
                    self.step = Step::State0;
                    return ScanOp::Continue;
                }
                if (b'1'..=b'9').contains(&c) {
                    self.step = Step::State1;
                    return ScanOp::Continue;
                }
                self.error(c, "in numeric literal")
            }
            Step::State1 => {
                if c.is_ascii_digit() {
                    self.step = Step::State1;
                    return ScanOp::Continue;
                }
                self.step = Step::State0;
                self.step_once(c)
            }
            Step::State0 => {
                if c == b'.' {
                    self.step = Step::Dot;
                    return ScanOp::Continue;
                }
                if c == b'e' || c == b'E' {
                    self.step = Step::E;
                    return ScanOp::Continue;
                }
                self.step = Step::EndValue;
                self.step_once(c)
            }
            Step::Dot => {
                if c.is_ascii_digit() {
                    self.step = Step::Dot0;
                    return ScanOp::Continue;
                }
                self.error(c, "after decimal point in numeric literal")
            }
            Step::Dot0 => {
                if c.is_ascii_digit() {
                    return ScanOp::Continue;
                }
                if c == b'e' || c == b'E' {
                    self.step = Step::E;
                    return ScanOp::Continue;
                }
                self.step = Step::EndValue;
                self.step_once(c)
            }
            Step::E => {
                if c == b'+' || c == b'-' {
                    self.step = Step::ESign;
                    return ScanOp::Continue;
                }
                self.step = Step::ESign;
                self.step_once(c)
            }
            Step::ESign => {
                if c.is_ascii_digit() {
                    self.step = Step::E0;
                    return ScanOp::Continue;
                }
                self.error(c, "in exponent of numeric literal")
            }
            Step::E0 => {
                if c.is_ascii_digit() {
                    return ScanOp::Continue;
                }
                self.step = Step::EndValue;
                self.step_once(c)
            }
            Step::T => {
                if c == b'r' {
                    self.step = Step::Tr;
                    return ScanOp::Continue;
                }
                self.error(c, "in literal true (expecting 'r')")
            }
            Step::Tr => {
                if c == b'u' {
                    self.step = Step::Tru;
                    return ScanOp::Continue;
                }
                self.error(c, "in literal true (expecting 'u')")
            }
            Step::Tru => {
                if c == b'e' {
                    self.step = Step::EndValue;
                    return ScanOp::Continue;
                }
                self.error(c, "in literal true (expecting 'e')")
            }
            Step::F => {
                if c == b'a' {
                    self.step = Step::Fa;
                    return ScanOp::Continue;
                }
                self.error(c, "in literal false (expecting 'a')")
            }
            Step::Fa => {
                if c == b'l' {
                    self.step = Step::Fal;
                    return ScanOp::Continue;
                }
                self.error(c, "in literal false (expecting 'l')")
            }
            Step::Fal => {
                if c == b's' {
                    self.step = Step::Fals;
                    return ScanOp::Continue;
                }
                self.error(c, "in literal false (expecting 'l')")
            }
            Step::Fals => {
                if c == b'e' {
                    self.step = Step::EndValue;
                    return ScanOp::Continue;
                }
                self.error(c, "in literal false (expecting 'e')")
            }
            Step::N => {
                if c == b'u' {
                    self.step = Step::Nu;
                    return ScanOp::Continue;
                }
                self.error(c, "in literal null (expecting 'u')")
            }
            Step::Nu => {
                if c == b'l' {
                    self.step = Step::Nul;
                    return ScanOp::Continue;
                }
                self.error(c, "in literal null (expecting 'l')")
            }
            Step::Nul => {
                if c == b'l' {
                    self.step = Step::EndValue;
                    return ScanOp::Continue;
                }
                self.error(c, "in literal null (expecting 'l')")
            }
            Step::Error => ScanOp::Error,
        }
    }
}

pub fn check_valid(data: &[u8]) -> Result<(), String> {
    let mut scan = GoScanner::new();
    for &c in data {
        if scan.step_once(c) == ScanOp::Error {
            return Err(scan
                .err
                .take()
                .unwrap_or_else(|| "invalid JSON".to_string()));
        }
        if scan.err.is_some() && scan.step == Step::Error {
            return Err(scan
                .err
                .take()
                .unwrap_or_else(|| "invalid JSON".to_string()));
        }
    }
    if scan.err.is_some() {
        return Err(scan.err.take().unwrap());
    }
    if scan.end_top {
        return Ok(());
    }
    scan.step_once(b' ');
    if scan.err.is_some() {
        return Err(scan.err.take().unwrap());
    }
    if scan.end_top {
        return Ok(());
    }
    Err("unexpected end of JSON input".to_string())
}

/// Scan the first complete JSON value like `json.Decoder.Decode` (leading space skipped,
/// trailing bytes after the value ignored). Returns `(value_start, value_end)` byte offsets
/// such that `&data[value_start..]` parses one complete value.
pub fn scan_first_value(data: &[u8]) -> Result<(usize, usize), ()> {
    let mut start = 0;
    while start < data.len() && is_json_space(data[start]) {
        start += 1;
    }
    if start >= data.len() {
        return Err(());
    }
    let mut scan = GoScanner::new();
    for i in start..data.len() {
        let op = scan.step_once(data[i]);
        if op == ScanOp::Error {
            return Err(());
        }
        if scan.end_top {
            return Ok((start, data.len()));
        }
    }
    scan.step_once(b' ');
    if scan.end_top {
        return Ok((start, data.len()));
    }
    Err(())
}

// ---------------------------------------------------------------------------
// Unquoting and AST
// ---------------------------------------------------------------------------

fn hex_val(b: u8) -> Option<u16> {
    match b {
        b'0'..=b'9' => Some((b - b'0') as u16),
        b'a'..=b'f' => Some((b - b'a' + 10) as u16),
        b'A'..=b'F' => Some((b - b'A' + 10) as u16),
        _ => None,
    }
}

fn read_u16_hex(b: &[u8]) -> u16 {
    let mut v = 0u16;
    for &c in &b[..4] {
        v = (v << 4) | hex_val(c).unwrap_or(0);
    }
    v
}

fn decode_utf8_rune(data: &[u8]) -> (char, usize) {
    let b0 = data[0];
    if b0 < 0x80 {
        return (b0 as char, 1);
    }
    if (0xC2..=0xDF).contains(&b0) {
        if data.len() >= 2 && (data[1] & 0xC0) == 0x80 {
            let u = (((b0 & 0x1F) as u32) << 6) | ((data[1] & 0x3F) as u32);
            return (char::from_u32(u).unwrap_or('\u{FFFD}'), 2);
        }
        return ('\u{FFFD}', 1);
    }
    if (0xE0..=0xEF).contains(&b0) {
        if data.len() >= 3 {
            let b1 = data[1];
            let b2 = data[2];
            let b1_ok = match b0 {
                0xE0 => (0xA0..=0xBF).contains(&b1),
                0xED => (0x80..=0x9F).contains(&b1),
                _ => (b1 & 0xC0) == 0x80,
            };
            if b1_ok && (b2 & 0xC0) == 0x80 {
                let u = (((b0 & 0x0F) as u32) << 12)
                    | (((b1 & 0x3F) as u32) << 6)
                    | ((b2 & 0x3F) as u32);
                return (char::from_u32(u).unwrap_or('\u{FFFD}'), 3);
            }
        }
        return ('\u{FFFD}', 1);
    }
    if (0xF0..=0xF4).contains(&b0) {
        if data.len() >= 4 {
            let b1 = data[1];
            let b2 = data[2];
            let b3 = data[3];
            let b1_ok = match b0 {
                0xF0 => (0x90..=0xBF).contains(&b1),
                0xF4 => (0x80..=0x8F).contains(&b1),
                _ => (b1 & 0xC0) == 0x80,
            };
            if b1_ok && (b2 & 0xC0) == 0x80 && (b3 & 0xC0) == 0x80 {
                let u = (((b0 & 0x07) as u32) << 18)
                    | (((b1 & 0x3F) as u32) << 12)
                    | (((b2 & 0x3F) as u32) << 6)
                    | ((b3 & 0x3F) as u32);
                return (char::from_u32(u).unwrap_or('\u{FFFD}'), 4);
            }
        }
        return ('\u{FFFD}', 1);
    }
    ('\u{FFFD}', 1)
}

pub fn unquote_go_bytes(token: &[u8]) -> String {
    let mut out = String::with_capacity(token.len());
    let mut i = 1usize; // skip opening quote
    let end = token.len().saturating_sub(1);
    while i < end {
        let b = token[i];
        if b == b'\\' {
            i += 1;
            if i >= end {
                break;
            }
            match token[i] {
                b'"' => {
                    out.push('"');
                    i += 1;
                }
                b'\\' => {
                    out.push('\\');
                    i += 1;
                }
                b'/' => {
                    out.push('/');
                    i += 1;
                }
                b'b' => {
                    out.push('\u{8}');
                    i += 1;
                }
                b'f' => {
                    out.push('\u{c}');
                    i += 1;
                }
                b'n' => {
                    out.push('\n');
                    i += 1;
                }
                b'r' => {
                    out.push('\r');
                    i += 1;
                }
                b't' => {
                    out.push('\t');
                    i += 1;
                }
                b'u' => {
                    let r = read_u16_hex(&token[i + 1..i + 5]);
                    i += 5;
                    if (0xD800..=0xDBFF).contains(&r) {
                        if i + 6 <= end && token[i] == b'\\' && token[i + 1] == b'u' {
                            let r2 = read_u16_hex(&token[i + 2..i + 6]);
                            if (0xDC00..=0xDFFF).contains(&r2) {
                                let cp =
                                    0x10000 + (((r - 0xD800) as u32) << 10) + (r2 - 0xDC00) as u32;
                                out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                                i += 6;
                                continue;
                            }
                        }
                        out.push('\u{FFFD}');
                    } else if (0xDC00..=0xDFFF).contains(&r) {
                        out.push('\u{FFFD}');
                    } else {
                        out.push(char::from_u32(r as u32).unwrap_or('\u{FFFD}'));
                    }
                }
                other => {
                    out.push(other as char);
                    i += 1;
                }
            }
        } else if b < 0x80 {
            out.push(b as char);
            i += 1;
        } else {
            let (ch, size) = decode_utf8_rune(&token[i..end.min(token.len())]);
            out.push(ch);
            i += size;
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum JsonNode {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<JsonNode>),
    Object(BTreeMap<String, JsonNode>),
}

impl JsonNode {
    pub fn json_type(&self) -> &'static str {
        match self {
            JsonNode::Null => "null",
            JsonNode::Bool(_) => "bool",
            JsonNode::Number(_) => "number",
            JsonNode::String(_) => "string",
            JsonNode::Array(_) => "array",
            JsonNode::Object(_) => "object",
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, JsonNode::Null)
    }
}

/// Parse a syntactically validated slice containing one JSON value (may have surrounding space).
/// Uses an explicit container stack so deep nesting never overflows the call stack.
pub fn parse_node(data: &[u8]) -> JsonNode {
    let mut pos = 0usize;
    skip_ws(data, &mut pos);
    parse_value_at(data, &mut pos)
}

fn skip_ws(data: &[u8], pos: &mut usize) {
    while *pos < data.len() && is_json_space(data[*pos]) {
        *pos += 1;
    }
}

enum Container {
    Obj(BTreeMap<String, JsonNode>),
    Arr(Vec<JsonNode>),
}

struct Frame {
    container: Container,
    pending_key: Option<String>,
    st: u8,
}

fn parse_string_token_end(data: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < data.len() {
        match data[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    data.len()
}

fn push_frame(stack: &mut Vec<Frame>, is_obj: bool) {
    if is_obj {
        stack.push(Frame {
            container: Container::Obj(BTreeMap::new()),
            pending_key: None,
            st: 0,
        });
    } else {
        stack.push(Frame {
            container: Container::Arr(Vec::new()),
            pending_key: None,
            st: 0,
        });
    }
}

fn close_top(stack: &mut Vec<Frame>) -> Option<JsonNode> {
    let frame = stack.pop().unwrap();
    let node = match frame.container {
        Container::Obj(m) => JsonNode::Object(m),
        Container::Arr(a) => JsonNode::Array(a),
    };
    if let Some(parent) = stack.last_mut() {
        match &mut parent.container {
            Container::Obj(m) => {
                if let Some(k) = parent.pending_key.take() {
                    m.insert(k, node);
                }
                parent.st = 2;
            }
            Container::Arr(a) => {
                a.push(node);
                parent.st = 1;
            }
        }
        None
    } else {
        Some(node)
    }
}

fn parse_value_at(data: &[u8], pos: &mut usize) -> JsonNode {
    skip_ws(data, pos);
    if *pos >= data.len() {
        return JsonNode::Null;
    }
    if data[*pos] != b'{' && data[*pos] != b'[' {
        return parse_leaf(data, pos);
    }
    let mut stack: Vec<Frame> = Vec::new();
    let root_is_obj = data[*pos] == b'{';
    push_frame(&mut stack, root_is_obj);
    *pos += 1;

    loop {
        skip_ws(data, pos);
        let Some(top) = stack.last() else {
            return JsonNode::Null;
        };
        let is_obj = matches!(top.container, Container::Obj(_));
        let st = top.st;

        if is_obj && st == 0 {
            if *pos < data.len() && data[*pos] == b'}' {
                *pos += 1;
                if let Some(root) = close_top(&mut stack) {
                    return root;
                }
                continue;
            }
            if *pos >= data.len() || data[*pos] != b'"' {
                break;
            }
            let kend = parse_string_token_end(data, *pos);
            let key = unquote_go_bytes(&data[*pos..kend]);
            *pos = kend;
            skip_ws(data, pos);
            if *pos < data.len() && data[*pos] == b':' {
                *pos += 1;
            }
            if let Some(t) = stack.last_mut() {
                t.pending_key = Some(key);
                t.st = 1;
            }
            continue;
        }

        if is_obj && st == 1 {
            if *pos >= data.len() {
                break;
            }
            match data[*pos] {
                b'{' => {
                    *pos += 1;
                    push_frame(&mut stack, true);
                    continue;
                }
                b'[' => {
                    *pos += 1;
                    push_frame(&mut stack, false);
                    continue;
                }
                _ => {
                    let val = parse_leaf(data, pos);
                    if let Some(parent) = stack.last_mut() {
                        if let Some(k) = parent.pending_key.take() {
                            if let Container::Obj(m) = &mut parent.container {
                                m.insert(k, val);
                            }
                        }
                        parent.st = 2;
                    }
                    continue;
                }
            }
        }

        if is_obj && st == 2 {
            if *pos < data.len() && data[*pos] == b',' {
                *pos += 1;
                if let Some(t) = stack.last_mut() {
                    t.st = 0;
                }
                continue;
            }
            if *pos < data.len() && data[*pos] == b'}' {
                *pos += 1;
                if let Some(root) = close_top(&mut stack) {
                    return root;
                }
                continue;
            }
            break;
        }

        if !is_obj && st == 0 {
            if *pos < data.len() && data[*pos] == b']' {
                *pos += 1;
                if let Some(root) = close_top(&mut stack) {
                    return root;
                }
                continue;
            }
            if *pos >= data.len() {
                break;
            }
            match data[*pos] {
                b'{' => {
                    *pos += 1;
                    push_frame(&mut stack, true);
                    continue;
                }
                b'[' => {
                    *pos += 1;
                    push_frame(&mut stack, false);
                    continue;
                }
                _ => {
                    let val = parse_leaf(data, pos);
                    if let Some(t) = stack.last_mut() {
                        if let Container::Arr(a) = &mut t.container {
                            a.push(val);
                        }
                        t.st = 1;
                    }
                    continue;
                }
            }
        }

        // Array st == 1: after an element, expect ',' or ']'.
        if *pos < data.len() && data[*pos] == b',' {
            *pos += 1;
            if let Some(t) = stack.last_mut() {
                t.st = 0;
            }
            continue;
        }
        if *pos < data.len() && data[*pos] == b']' {
            *pos += 1;
            if let Some(root) = close_top(&mut stack) {
                return root;
            }
            continue;
        }
        break;
    }

    JsonNode::Null
}

fn parse_leaf(data: &[u8], pos: &mut usize) -> JsonNode {
    skip_ws(data, pos);
    if *pos >= data.len() {
        return JsonNode::Null;
    }
    match data[*pos] {
        b'"' => {
            let end = parse_string_token_end(data, *pos);
            let s = unquote_go_bytes(&data[*pos..end]);
            *pos = end;
            JsonNode::String(s)
        }
        b't' => {
            *pos = (*pos + 4).min(data.len());
            JsonNode::Bool(true)
        }
        b'f' => {
            *pos = (*pos + 5).min(data.len());
            JsonNode::Bool(false)
        }
        b'n' => {
            *pos = (*pos + 4).min(data.len());
            JsonNode::Null
        }
        _ => {
            let start = *pos;
            while *pos < data.len() {
                match data[*pos] {
                    b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n' => break,
                    _ => *pos += 1,
                }
            }
            let lit = String::from_utf8_lossy(&data[start..*pos]).into_owned();
            JsonNode::Number(lit)
        }
    }
}

pub fn append_go_json(out: &mut Vec<u8>, node: &JsonNode, escape_html: bool) {
    match node {
        JsonNode::Null => out.extend_from_slice(b"null"),
        JsonNode::Bool(true) => out.extend_from_slice(b"true"),
        JsonNode::Bool(false) => out.extend_from_slice(b"false"),
        JsonNode::Number(lit) => out.extend_from_slice(lit.as_bytes()),
        JsonNode::String(s) => append_json_string(out, s, escape_html),
        JsonNode::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                append_go_json(out, item, escape_html);
            }
            out.push(b']');
        }
        JsonNode::Object(m) => {
            out.push(b'{');
            for (i, (k, v)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                append_json_string(out, k, escape_html);
                out.push(b':');
                append_go_json(out, v, escape_html);
            }
            out.push(b'}');
        }
    }
}

pub fn to_go_json_vec(node: &JsonNode, escape_html: bool) -> Vec<u8> {
    let mut out = Vec::new();
    append_go_json(&mut out, node, escape_html);
    out
}

/// Equivalent of `json.Unmarshal(data, &m)` for `map[string]json.RawMessage`.
pub fn parse_map_raw(data: &[u8]) -> Result<Option<BTreeMap<String, JsonNode>>, String> {
    check_valid(data)?;
    match parse_node(data) {
        JsonNode::Null => Ok(None),
        JsonNode::Object(m) => Ok(Some(m)),
        other => Err(format!(
            "json: cannot unmarshal {} into Go value of type map[string]json.RawMessage",
            other.json_type()
        )),
    }
}

// ---------------------------------------------------------------------------
// Serde Deserialize support (input-order MapAccess application with Go rules)
// ---------------------------------------------------------------------------

pub trait GoFromMap: Sized + Default {
    fn go_from_map<'de, A: MapAccess<'de>>(map: A, out: Self) -> Result<Self, A::Error>;
}

pub fn ignored_next<'de, A: MapAccess<'de>>(map: &mut A) -> Result<(), A::Error> {
    map.next_value::<IgnoredAny>()?;
    Ok(())
}

struct StrSeed(String);
struct BoolSeed(bool);
struct I64Seed(i64);
struct F64Seed(f64);
struct OptBoolSeed;
struct OptI64Seed;
struct OptStructSeed<T>(Option<T>);
struct VecStructSeed<T>(PhantomData<T>);
struct MapStrSeed(BTreeMap<String, String>);

macro_rules! seed_de {
    ($seed:ty, $val:ty, $visitor:expr) => {
        impl<'de> DeserializeSeed<'de> for $seed {
            type Value = $val;
            fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
                d.deserialize_any($visitor)
            }
        }
    };
}

struct StrVisitor(String);
impl<'de> Visitor<'de> for StrVisitor {
    type Value = String;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a string or null")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<String, E> {
        Ok(self.0)
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<String, E> {
        Ok(v.to_owned())
    }
    fn visit_string<E: serde::de::Error>(self, v: String) -> Result<String, E> {
        Ok(v)
    }
}
impl<'de> DeserializeSeed<'de> for StrSeed {
    type Value = String;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<String, D::Error> {
        d.deserialize_any(StrVisitor(self.0))
    }
}

struct BoolVisitor(bool);
impl<'de> Visitor<'de> for BoolVisitor {
    type Value = bool;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a boolean or null")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<bool, E> {
        Ok(self.0)
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<bool, E> {
        Ok(v)
    }
}
impl<'de> DeserializeSeed<'de> for BoolSeed {
    type Value = bool;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<bool, D::Error> {
        d.deserialize_any(BoolVisitor(self.0))
    }
}

struct I64Visitor(i64);
impl<'de> Visitor<'de> for I64Visitor {
    type Value = i64;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an integer or null")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<i64, E> {
        Ok(self.0)
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<i64, E> {
        Ok(v)
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<i64, E> {
        i64::try_from(v).map_err(|_| E::custom(format!("number {v} overflows int64")))
    }
}
impl<'de> DeserializeSeed<'de> for I64Seed {
    type Value = i64;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<i64, D::Error> {
        d.deserialize_any(I64Visitor(self.0))
    }
}

struct F64Visitor(f64);
impl<'de> Visitor<'de> for F64Visitor {
    type Value = f64;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a number or null")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<f64, E> {
        Ok(self.0)
    }
    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<f64, E> {
        if v.is_finite() {
            Ok(v)
        } else {
            Err(E::custom("non-finite float64"))
        }
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<f64, E> {
        Ok(v as f64)
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<f64, E> {
        Ok(v as f64)
    }
}
impl<'de> DeserializeSeed<'de> for F64Seed {
    type Value = f64;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<f64, D::Error> {
        d.deserialize_any(F64Visitor(self.0))
    }
}

struct OptBoolVisitor;
impl<'de> Visitor<'de> for OptBoolVisitor {
    type Value = Option<bool>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a boolean or null")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Option<bool>, E> {
        Ok(None)
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Option<bool>, E> {
        Ok(Some(v))
    }
}
seed_de!(OptBoolSeed, Option<bool>, OptBoolVisitor);

struct OptI64Visitor;
impl<'de> Visitor<'de> for OptI64Visitor {
    type Value = Option<i64>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an integer or null")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Option<i64>, E> {
        Ok(None)
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Option<i64>, E> {
        Ok(Some(v))
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Option<i64>, E> {
        i64::try_from(v)
            .map(Some)
            .map_err(|_| E::custom(format!("number {v} overflows int64")))
    }
}
seed_de!(OptI64Seed, Option<i64>, OptI64Visitor);

struct OptStructVisitor<T>(Option<T>);
impl<'de, T: GoFromMap + Default> Visitor<'de> for OptStructVisitor<T> {
    type Value = Option<T>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object or null")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Option<T>, E> {
        Ok(None)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Option<T>, A::Error> {
        let base = self.0.unwrap_or_default();
        T::go_from_map(map, base).map(Some)
    }
}
impl<'de, T: GoFromMap + Default> DeserializeSeed<'de> for OptStructSeed<T> {
    type Value = Option<T>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Option<T>, D::Error> {
        d.deserialize_any(OptStructVisitor(self.0))
    }
}

struct VecStructVisitor<T>(PhantomData<T>);
impl<'de, T: GoFromMap + Default> Visitor<'de> for VecStructVisitor<T> {
    type Value = Vec<T>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an array of objects or null")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Vec<T>, E> {
        Ok(Vec::new())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
        let mut out = Vec::new();
        while let Some(elem) = seq.next_element_seed(GoStructElemSeed::<T>(PhantomData))? {
            out.push(elem);
        }
        Ok(out)
    }
}
impl<'de, T: GoFromMap + Default> DeserializeSeed<'de> for VecStructSeed<T> {
    type Value = Vec<T>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Vec<T>, D::Error> {
        d.deserialize_any(VecStructVisitor(PhantomData))
    }
}

struct GoStructElemSeed<T>(PhantomData<T>);
struct GoStructElemVisitor<T>(PhantomData<T>);
impl<'de, T: GoFromMap + Default> Visitor<'de> for GoStructElemVisitor<T> {
    type Value = T;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object or null")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<T, E> {
        Ok(T::default())
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
        T::go_from_map(map, T::default())
    }
}
impl<'de, T: GoFromMap + Default> DeserializeSeed<'de> for GoStructElemSeed<T> {
    type Value = T;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<T, D::Error> {
        d.deserialize_any(GoStructElemVisitor(PhantomData))
    }
}

struct VecI64Visitor;
impl<'de> Visitor<'de> for VecI64Visitor {
    type Value = Vec<i64>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an array of integers or null")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Vec<i64>, E> {
        Ok(Vec::new())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<i64>, A::Error> {
        let mut out = Vec::new();
        while let Some(v) = seq.next_element_seed(I64Seed(0))? {
            out.push(v);
        }
        Ok(out)
    }
}
struct VecI64Seed;
seed_de!(VecI64Seed, Vec<i64>, VecI64Visitor);

impl<'de> Visitor<'de> for MapStrSeed {
    type Value = BTreeMap<String, String>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object of string values or null")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<BTreeMap<String, String>, E> {
        Ok(BTreeMap::new())
    }
    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> Result<BTreeMap<String, String>, A::Error> {
        let mut m = self.0;
        while let Some(k) = map.next_key::<String>()? {
            let v: Option<String> = map.next_value()?;
            m.insert(k, v.unwrap_or_default());
        }
        Ok(m)
    }
}
impl<'de> DeserializeSeed<'de> for MapStrSeed {
    type Value = BTreeMap<String, String>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<BTreeMap<String, String>, D::Error> {
        d.deserialize_any(self)
    }
}

pub fn next_str<'de, A: MapAccess<'de>>(map: &mut A, cur: String) -> Result<String, A::Error> {
    map.next_value_seed(StrSeed(cur))
}
pub fn next_bool<'de, A: MapAccess<'de>>(map: &mut A, cur: bool) -> Result<bool, A::Error> {
    map.next_value_seed(BoolSeed(cur))
}
pub fn next_i64<'de, A: MapAccess<'de>>(map: &mut A, cur: i64) -> Result<i64, A::Error> {
    map.next_value_seed(I64Seed(cur))
}
pub fn next_f64<'de, A: MapAccess<'de>>(map: &mut A, cur: f64) -> Result<f64, A::Error> {
    map.next_value_seed(F64Seed(cur))
}
pub fn next_opt_bool<'de, A: MapAccess<'de>>(map: &mut A) -> Result<Option<bool>, A::Error> {
    map.next_value_seed(OptBoolSeed)
}
pub fn next_opt_i64<'de, A: MapAccess<'de>>(map: &mut A) -> Result<Option<i64>, A::Error> {
    map.next_value_seed(OptI64Seed)
}
pub fn next_opt_struct<'de, A: MapAccess<'de>, T: GoFromMap + Default>(
    map: &mut A,
    cur: Option<T>,
) -> Result<Option<T>, A::Error> {
    map.next_value_seed(OptStructSeed(cur))
}
pub fn next_vec_struct<'de, A: MapAccess<'de>, T: GoFromMap + Default>(
    map: &mut A,
) -> Result<Vec<T>, A::Error> {
    map.next_value_seed(VecStructSeed(PhantomData))
}
pub fn next_vec_i64<'de, A: MapAccess<'de>>(map: &mut A) -> Result<Vec<i64>, A::Error> {
    map.next_value_seed(VecI64Seed)
}
pub fn next_map_str<'de, A: MapAccess<'de>>(
    map: &mut A,
    cur: BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, A::Error> {
    map.next_value_seed(MapStrSeed(cur))
}

// ---------------------------------------------------------------------------
// Exact Go struct decoding from AST (used by parse_config)
// ---------------------------------------------------------------------------

pub(crate) struct GoCtx {
    saved_error: Option<String>,
    disallow_unknown_fields: bool,
    ctx_struct: String,
    field_stack: Vec<String>,
}

impl GoCtx {
    fn new(disallow_unknown_fields: bool) -> Self {
        Self {
            saved_error: None,
            disallow_unknown_fields,
            ctx_struct: String::new(),
            field_stack: Vec::new(),
        }
    }

    fn type_err(&mut self, value: &str, type_name: &str) {
        if self.saved_error.is_some() {
            return;
        }
        let msg = if self.ctx_struct.is_empty() && self.field_stack.is_empty() {
            format!("json: cannot unmarshal {value} into Go value of type {type_name}")
        } else {
            format!(
                "json: cannot unmarshal {value} into Go struct field {}.{} of type {type_name}",
                self.ctx_struct,
                self.field_stack.join(".")
            )
        };
        self.saved_error = Some(msg);
    }

    fn unknown_field(&mut self, key: &str) {
        if self.saved_error.is_none() {
            self.saved_error = Some(format!("json: unknown field {}", go_quote(key)));
        }
    }

    fn finish<T>(&mut self, val: T) -> Result<T, String> {
        match self.saved_error.take() {
            Some(e) => Err(e),
            None => Ok(val),
        }
    }
}

fn ast_str(cur: &mut String, val: &JsonNode, ctx: &mut GoCtx) {
    match val {
        JsonNode::Null => {}
        JsonNode::String(s) => *cur = s.clone(),
        other => ctx.type_err(other.json_type(), "string"),
    }
}

fn ast_bool(cur: &mut bool, val: &JsonNode, ctx: &mut GoCtx) {
    match val {
        JsonNode::Null => {}
        JsonNode::Bool(b) => *cur = *b,
        other => ctx.type_err(other.json_type(), "bool"),
    }
}

fn ast_i64(cur: &mut i64, val: &JsonNode, ctx: &mut GoCtx) {
    match val {
        JsonNode::Null => {}
        JsonNode::Number(n) => match n.parse::<i64>() {
            Ok(v) => *cur = v,
            Err(_) => ctx.type_err(&format!("number {n}"), "int"),
        },
        other => ctx.type_err(other.json_type(), "int"),
    }
}

fn ast_f64(cur: &mut f64, val: &JsonNode, ctx: &mut GoCtx) {
    match val {
        JsonNode::Null => {}
        JsonNode::Number(n) => match n.parse::<f64>() {
            Ok(v) if v.is_finite() => *cur = v,
            _ => ctx.type_err(&format!("number {n}"), "float64"),
        },
        other => ctx.type_err(other.json_type(), "float64"),
    }
}

fn ast_opt_bool(cur: &mut Option<bool>, val: &JsonNode, ctx: &mut GoCtx) {
    match val {
        JsonNode::Null => *cur = None,
        JsonNode::Bool(b) => *cur = Some(*b),
        other => ctx.type_err(other.json_type(), "bool"),
    }
}

fn ast_opt_i64(cur: &mut Option<i64>, val: &JsonNode, ctx: &mut GoCtx) {
    match val {
        JsonNode::Null => *cur = None,
        JsonNode::Number(n) => match n.parse::<i64>() {
            Ok(v) => *cur = Some(v),
            Err(_) => ctx.type_err(&format!("number {n}"), "int"),
        },
        other => ctx.type_err(other.json_type(), "int"),
    }
}

fn ast_vec_i64(cur: &mut Vec<i64>, val: &JsonNode, ctx: &mut GoCtx) {
    match val {
        JsonNode::Null => cur.clear(),
        JsonNode::Array(items) => {
            let mut out = vec![0i64; items.len()];
            for (i, item) in items.iter().enumerate() {
                ast_i64(&mut out[i], item, ctx);
            }
            *cur = out;
        }
        other => ctx.type_err(other.json_type(), "[]int"),
    }
}

fn ast_map_str(cur: &mut BTreeMap<String, String>, val: &JsonNode, ctx: &mut GoCtx) {
    match val {
        JsonNode::Null => cur.clear(),
        JsonNode::Object(m) => {
            for (k, v) in m {
                let mut s = String::new();
                ast_str(&mut s, v, ctx);
                cur.insert(k.clone(), s);
            }
        }
        other => ctx.type_err(other.json_type(), "map[string]string"),
    }
}

fn ast_opt_struct<T: Default>(
    cur: &mut Option<T>,
    val: &JsonNode,
    type_name: &str,
    decode_obj: fn(&BTreeMap<String, JsonNode>, T, &mut GoCtx) -> T,
    ctx: &mut GoCtx,
) {
    match val {
        JsonNode::Null => *cur = None,
        JsonNode::Object(m) => {
            let base = cur.take().unwrap_or_default();
            *cur = Some(decode_obj(m, base, ctx));
        }
        other => {
            let base = cur.take().unwrap_or_default();
            ctx.type_err(other.json_type(), type_name);
            *cur = Some(base);
        }
    }
}

fn walk_ast_struct(
    obj: &BTreeMap<String, JsonNode>,
    struct_name: &str,
    tags: &[&'static str],
    ctx: &mut GoCtx,
    mut apply: impl FnMut(&str, &JsonNode, &mut GoCtx),
) {
    let orig_struct = ctx.ctx_struct.clone();
    let orig_len = ctx.field_stack.len();
    for (key, val) in obj {
        if let Some(tag) = lookup_tag(key, tags) {
            ctx.ctx_struct = struct_name.to_string();
            ctx.field_stack.truncate(orig_len);
            ctx.field_stack.push(tag.to_string());
            apply(tag, val, ctx);
            ctx.ctx_struct = orig_struct.clone();
            ctx.field_stack.truncate(orig_len);
        } else if ctx.disallow_unknown_fields {
            ctx.unknown_field(key);
        }
    }
    ctx.ctx_struct = orig_struct;
    ctx.field_stack.truncate(orig_len);
}

pub(crate) fn decode_enhance_search_ast(
    obj: &BTreeMap<String, JsonNode>,
    mut out: EnhanceSearchConfig,
    ctx: &mut GoCtx,
) -> EnhanceSearchConfig {
    const TAGS: &[&str] = &["summary_thinking", "summary_level"];
    walk_ast_struct(
        obj,
        "EnhanceSearchConfig",
        TAGS,
        ctx,
        |tag, val, ctx| match tag {
            "summary_thinking" => ast_bool(&mut out.summary_thinking, val, ctx),
            "summary_level" => ast_str(&mut out.summary_level, val, ctx),
            _ => {}
        },
    );
    out
}

pub(crate) fn decode_route_rule_ast(
    obj: &BTreeMap<String, JsonNode>,
    mut out: RouteRule,
    ctx: &mut GoCtx,
) -> RouteRule {
    const TAGS: &[&str] = &[
        "pattern",
        "url",
        "api",
        "model",
        "text_only",
        "no_search",
        "enhance_search",
        "responseAPI_URL",
        "maxOutputToken",
        "thinking",
        "effort",
        "convertOff2Low",
        "claudeSearchThinking",
        "claudeSearchSummary",
        "noBullshitOnEmptyStandaloneSearch",
        "noLazyApply",
    ];
    walk_ast_struct(obj, "RouteRule", TAGS, ctx, |tag, val, ctx| match tag {
        "pattern" => ast_str(&mut out.pattern, val, ctx),
        "url" => ast_str(&mut out.url, val, ctx),
        "api" => ast_str(&mut out.api, val, ctx),
        "model" => ast_str(&mut out.model, val, ctx),
        "text_only" => ast_bool(&mut out.text_only, val, ctx),
        "no_search" => ast_bool(&mut out.no_search, val, ctx),
        "enhance_search" => ast_opt_struct(
            &mut out.enhance_search,
            val,
            "config.EnhanceSearchConfig",
            decode_enhance_search_ast,
            ctx,
        ),
        "responseAPI_URL" => ast_str(&mut out.response_api_url, val, ctx),
        "maxOutputToken" => ast_opt_i64(&mut out.max_output_token, val, ctx),
        "thinking" => ast_str(&mut out.thinking, val, ctx),
        "effort" => ast_str(&mut out.effort, val, ctx),
        "convertOff2Low" => ast_str(&mut out.convert_off2low, val, ctx),
        "claudeSearchThinking" => ast_str(&mut out.claude_search_thinking, val, ctx),
        "claudeSearchSummary" => ast_str(&mut out.claude_search_summary, val, ctx),
        "noBullshitOnEmptyStandaloneSearch" => {
            ast_opt_bool(&mut out.no_bullshit_on_empty_standalone_search, val, ctx)
        }
        "noLazyApply" => ast_bool(&mut out.no_lazy_apply, val, ctx),
        _ => {}
    });
    out
}

fn decode_classifier_route_ast(
    obj: &BTreeMap<String, JsonNode>,
    mut out: ClassifierRoute,
    ctx: &mut GoCtx,
) -> ClassifierRoute {
    const TAGS: &[&str] = &[
        "url",
        "api",
        "model",
        "classifier_thinking",
        "classifier_thinking_cc",
        "classifier_thinking_codex",
        "classifier_thinking_grok",
        "convertOff2Low",
        "responseAPI_URL",
        "maxOutputToken",
        "noLazyApply",
    ];
    walk_ast_struct(
        obj,
        "ClassifierRoute",
        TAGS,
        ctx,
        |tag, val, ctx| match tag {
            "url" => ast_str(&mut out.url, val, ctx),
            "api" => ast_str(&mut out.api, val, ctx),
            "model" => ast_str(&mut out.model, val, ctx),
            "classifier_thinking" => ast_str(&mut out.classifier_thinking, val, ctx),
            "classifier_thinking_cc" => ast_str(&mut out.classifier_thinking_cc, val, ctx),
            "classifier_thinking_codex" => ast_str(&mut out.classifier_thinking_codex, val, ctx),
            "classifier_thinking_grok" => ast_str(&mut out.classifier_thinking_grok, val, ctx),
            "convertOff2Low" => ast_str(&mut out.convert_off2low, val, ctx),
            "responseAPI_URL" => ast_str(&mut out.response_api_url, val, ctx),
            "maxOutputToken" => ast_opt_i64(&mut out.max_output_token, val, ctx),
            "noLazyApply" => ast_bool(&mut out.no_lazy_apply, val, ctx),
            _ => {}
        },
    );
    out
}

fn decode_fast_route_ast(
    obj: &BTreeMap<String, JsonNode>,
    mut out: FastRoute,
    ctx: &mut GoCtx,
) -> FastRoute {
    const TAGS: &[&str] = &[
        "url",
        "api",
        "model",
        "convertOff2Low",
        "responseAPI_URL",
        "maxOutputToken",
        "noLazyApply",
    ];
    walk_ast_struct(obj, "FastRoute", TAGS, ctx, |tag, val, ctx| match tag {
        "url" => ast_str(&mut out.url, val, ctx),
        "api" => ast_str(&mut out.api, val, ctx),
        "model" => ast_str(&mut out.model, val, ctx),
        "convertOff2Low" => ast_str(&mut out.convert_off2low, val, ctx),
        "responseAPI_URL" => ast_str(&mut out.response_api_url, val, ctx),
        "maxOutputToken" => ast_opt_i64(&mut out.max_output_token, val, ctx),
        "noLazyApply" => ast_bool(&mut out.no_lazy_apply, val, ctx),
        _ => {}
    });
    out
}

fn decode_multimodal_route_ast(
    obj: &BTreeMap<String, JsonNode>,
    mut out: MultimodalRoute,
    ctx: &mut GoCtx,
) -> MultimodalRoute {
    const TAGS: &[&str] = &[
        "url",
        "api",
        "model",
        "convertOff2Low",
        "responseAPI_URL",
        "maxOutputToken",
        "noLazyApply",
    ];
    walk_ast_struct(
        obj,
        "MultimodalRoute",
        TAGS,
        ctx,
        |tag, val, ctx| match tag {
            "url" => ast_str(&mut out.url, val, ctx),
            "api" => ast_str(&mut out.api, val, ctx),
            "model" => ast_str(&mut out.model, val, ctx),
            "convertOff2Low" => ast_str(&mut out.convert_off2low, val, ctx),
            "responseAPI_URL" => ast_str(&mut out.response_api_url, val, ctx),
            "maxOutputToken" => ast_opt_i64(&mut out.max_output_token, val, ctx),
            "noLazyApply" => ast_bool(&mut out.no_lazy_apply, val, ctx),
            _ => {}
        },
    );
    out
}

fn decode_search_route_ast(
    obj: &BTreeMap<String, JsonNode>,
    mut out: SearchRoute,
    ctx: &mut GoCtx,
) -> SearchRoute {
    const TAGS: &[&str] = &[
        "url",
        "api",
        "model",
        "convertOff2Low",
        "thinking",
        "summary_mode",
        "summary_thinking",
        "summary_level",
        "claudeSearchThinking",
        "claudeSearchSummary",
        "noBullshitOnEmptyStandaloneSearch",
        "responseAPI_URL",
        "maxOutputToken",
        "noLazyApply",
    ];
    walk_ast_struct(obj, "SearchRoute", TAGS, ctx, |tag, val, ctx| match tag {
        "url" => ast_str(&mut out.url, val, ctx),
        "api" => ast_str(&mut out.api, val, ctx),
        "model" => ast_str(&mut out.model, val, ctx),
        "convertOff2Low" => ast_str(&mut out.convert_off2low, val, ctx),
        "thinking" => ast_str(&mut out.thinking, val, ctx),
        "summary_mode" => ast_bool(&mut out.summary_mode, val, ctx),
        "summary_thinking" => ast_bool(&mut out.summary_thinking, val, ctx),
        "summary_level" => ast_str(&mut out.summary_level, val, ctx),
        "claudeSearchThinking" => ast_str(&mut out.claude_search_thinking, val, ctx),
        "claudeSearchSummary" => ast_str(&mut out.claude_search_summary, val, ctx),
        "noBullshitOnEmptyStandaloneSearch" => {
            ast_opt_bool(&mut out.no_bullshit_on_empty_standalone_search, val, ctx)
        }
        "responseAPI_URL" => ast_str(&mut out.response_api_url, val, ctx),
        "maxOutputToken" => ast_opt_i64(&mut out.max_output_token, val, ctx),
        "noLazyApply" => ast_bool(&mut out.no_lazy_apply, val, ctx),
        _ => {}
    });
    out
}

pub(crate) fn decode_lazy_apply_config_ast(
    obj: &BTreeMap<String, JsonNode>,
    mut out: LazyApplyConfig,
    ctx: &mut GoCtx,
) -> LazyApplyConfig {
    const TAGS: &[&str] = &[
        "url",
        "api",
        "model",
        "text_only",
        "no_search",
        "thinking",
        "convertOff2Low",
        "enhance_search",
        "summary_mode",
        "summary_thinking",
        "summary_level",
        "claudeSearchThinking",
        "claudeSearchSummary",
        "noBullshitOnEmptyStandaloneSearch",
        "classifier_thinking",
        "classifier_thinking_cc",
        "classifier_thinking_codex",
        "classifier_thinking_grok",
        "responseAPI_URL",
        "maxOutputToken",
    ];
    walk_ast_struct(
        obj,
        "LazyApplyConfig",
        TAGS,
        ctx,
        |tag, val, ctx| match tag {
            "url" => ast_str(&mut out.url, val, ctx),
            "api" => ast_str(&mut out.api, val, ctx),
            "model" => ast_str(&mut out.model, val, ctx),
            "text_only" => ast_bool(&mut out.text_only, val, ctx),
            "no_search" => ast_bool(&mut out.no_search, val, ctx),
            "thinking" => ast_str(&mut out.thinking, val, ctx),
            "convertOff2Low" => ast_str(&mut out.convert_off2low, val, ctx),
            "enhance_search" => ast_opt_struct(
                &mut out.enhance_search,
                val,
                "config.EnhanceSearchConfig",
                decode_enhance_search_ast,
                ctx,
            ),
            "summary_mode" => ast_bool(&mut out.summary_mode, val, ctx),
            "summary_thinking" => ast_bool(&mut out.summary_thinking, val, ctx),
            "summary_level" => ast_str(&mut out.summary_level, val, ctx),
            "claudeSearchThinking" => ast_str(&mut out.claude_search_thinking, val, ctx),
            "claudeSearchSummary" => ast_str(&mut out.claude_search_summary, val, ctx),
            "noBullshitOnEmptyStandaloneSearch" => {
                ast_opt_bool(&mut out.no_bullshit_on_empty_standalone_search, val, ctx)
            }
            "classifier_thinking" => ast_str(&mut out.classifier_thinking, val, ctx),
            "classifier_thinking_cc" => ast_str(&mut out.classifier_thinking_cc, val, ctx),
            "classifier_thinking_codex" => ast_str(&mut out.classifier_thinking_codex, val, ctx),
            "classifier_thinking_grok" => ast_str(&mut out.classifier_thinking_grok, val, ctx),
            "responseAPI_URL" => ast_str(&mut out.response_api_url, val, ctx),
            "maxOutputToken" => ast_opt_i64(&mut out.max_output_token, val, ctx),
            _ => {}
        },
    );
    out
}

fn decode_config_ast(obj: &BTreeMap<String, JsonNode>, mut c: Config, ctx: &mut GoCtx) -> Config {
    const TAGS: &[&str] = &[
        "listen",
        "upstream",
        "vars",
        "max_retries",
        "base_delay_s",
        "max_delay_s",
        "total_budget_s",
        "retry_status_codes",
        "respect_retry_after",
        "upstream_header_timeout_s",
        "ping_interval_s",
        "log_request_detail",
        "log_file",
        "recent_sample_window",
        "compactEffort",
        "fixGrokTitleToolsMiss",
        "lazyApply",
        "routes",
        "classifier_route",
        "fast_route",
        "multimodal_fallback",
        "search_fallback",
        "convertAlltoStream",
        "preferNativeProtocol",
        "responses_listen",
        "allowNoThinkBlock4Anthropic",
        "keepMidConversationDeveloper",
    ];
    walk_ast_struct(obj, "Config", TAGS, ctx, |tag, val, ctx| match tag {
        "listen" => ast_str(&mut c.listen, val, ctx),
        "upstream" => ast_str(&mut c.upstream, val, ctx),
        "vars" => ast_map_str(&mut c.vars, val, ctx),
        "max_retries" => ast_i64(&mut c.max_retries, val, ctx),
        "base_delay_s" => ast_f64(&mut c.base_delay_s, val, ctx),
        "max_delay_s" => ast_f64(&mut c.max_delay_s, val, ctx),
        "total_budget_s" => ast_f64(&mut c.total_budget_s, val, ctx),
        "retry_status_codes" => ast_vec_i64(&mut c.retry_status_codes, val, ctx),
        "respect_retry_after" => ast_bool(&mut c.respect_retry_after, val, ctx),
        "upstream_header_timeout_s" => ast_f64(&mut c.upstream_header_timeout_s, val, ctx),
        "ping_interval_s" => ast_f64(&mut c.ping_interval_s, val, ctx),
        "log_request_detail" => ast_bool(&mut c.log_request_detail, val, ctx),
        "log_file" => ast_str(&mut c.log_file, val, ctx),
        "recent_sample_window" => ast_i64(&mut c.recent_sample_window, val, ctx),
        "compactEffort" => ast_str(&mut c.compact_effort, val, ctx),
        "fixGrokTitleToolsMiss" => ast_bool(&mut c.fix_grok_title_tools_miss, val, ctx),
        "lazyApply" => ast_opt_struct(
            &mut c.lazy_apply,
            val,
            "config.LazyApplyConfig",
            decode_lazy_apply_config_ast,
            ctx,
        ),
        "routes" => match val {
            JsonNode::Null => c.routes.clear(),
            JsonNode::Array(items) => {
                let mut routes = Vec::with_capacity(items.len());
                for item in items {
                    match item {
                        JsonNode::Object(m) => {
                            routes.push(decode_route_rule_ast(m, RouteRule::default(), ctx));
                        }
                        JsonNode::Null => routes.push(RouteRule::default()),
                        other => {
                            ctx.type_err(other.json_type(), "config.RouteRule");
                            routes.push(RouteRule::default());
                        }
                    }
                }
                c.routes = routes;
            }
            other => ctx.type_err(other.json_type(), "[]config.RouteRule"),
        },
        "classifier_route" => ast_opt_struct(
            &mut c.classifier_route,
            val,
            "config.ClassifierRoute",
            decode_classifier_route_ast,
            ctx,
        ),
        "fast_route" => ast_opt_struct(
            &mut c.fast_route,
            val,
            "config.FastRoute",
            decode_fast_route_ast,
            ctx,
        ),
        "multimodal_fallback" => ast_opt_struct(
            &mut c.multimodal_fallback,
            val,
            "config.MultimodalRoute",
            decode_multimodal_route_ast,
            ctx,
        ),
        "search_fallback" => ast_opt_struct(
            &mut c.search_fallback,
            val,
            "config.SearchRoute",
            decode_search_route_ast,
            ctx,
        ),
        "convertAlltoStream" => ast_bool(&mut c.convert_all_to_stream, val, ctx),
        "preferNativeProtocol" => ast_bool(&mut c.prefer_native_protocol, val, ctx),
        "responses_listen" => ast_str(&mut c.responses_listen, val, ctx),
        "allowNoThinkBlock4Anthropic" => {
            ast_opt_bool(&mut c.allow_no_think_block4_anthropic, val, ctx)
        }
        "keepMidConversationDeveloper" => {
            ast_bool(&mut c.keep_mid_conversation_developer, val, ctx)
        }
        _ => {}
    });
    c
}

pub fn decode_config_from_ast(top: &BTreeMap<String, JsonNode>) -> Result<Config, String> {
    let mut ctx = GoCtx::new(false);
    let c = decode_config_ast(top, Config::default(), &mut ctx);
    ctx.finish(c)
}

/// Port of Go `decodeLazyApply` (`load.go:503-528`).
pub fn decode_lazy_apply_strict(
    raw: &JsonNode,
) -> Result<(Option<LazyApplyConfig>, ConfigPresence), String> {
    if raw.is_null() {
        return Ok((None, ConfigPresence::Untracked));
    }
    let m = match raw {
        JsonNode::Object(m) => m,
        other => {
            return Err(format!(
            "lazyApply: json: cannot unmarshal {} into Go value of type map[string]json.RawMessage",
            other.json_type()
        ))
        }
    };
    if let Some(er) = m.get("enhance_search") {
        if !er.is_null() {
            let mut ctx = GoCtx::new(true);
            let es = EnhanceSearchConfig::default();
            let es = match er {
                JsonNode::Object(emo) => decode_enhance_search_ast(emo, es, &mut ctx),
                other => {
                    ctx.type_err(other.json_type(), "config.EnhanceSearchConfig");
                    es
                }
            };
            let _ = es;
            if let Some(err) = ctx.saved_error {
                return Err(format!("lazyApply.enhance_search: {err}"));
            }
        }
    }
    let mut ctx = GoCtx::new(true);
    let la = decode_lazy_apply_config_ast(m, LazyApplyConfig::default(), &mut ctx);
    let la = ctx.finish(la).map_err(|e| format!("lazyApply: {e}"))?;
    let presence = ConfigPresence::Keys(m.keys().cloned().collect());
    Ok((Some(la), presence))
}
