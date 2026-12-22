use serde::{Deserialize, Serialize};

use crate::codec::trim_right_json_ws;
use crate::scanner::{get_u4, is_space, Scanner, SCAN_END, SCAN_END_ARRAY, SCAN_END_OBJECT, SCAN_ERROR};
use serde_json::Value;

pub fn to_int64(v: &Value) -> i64 {
    v.as_f64().map(|n| n as i64).unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldSpan {
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "KeyStart")]
    pub key_start: usize,
    #[serde(rename = "KeyEnd")]
    pub key_end: usize,
    #[serde(rename = "ValStart")]
    pub val_start: usize,
    #[serde(rename = "ValEnd")]
    pub val_end: usize,
}

// Token stream states mirroring Go encoding/json/stream.go tokenState constants.
const TOKEN_TOP_VALUE: u8 = 0;
const TOKEN_ARRAY_START: u8 = 1;
const TOKEN_ARRAY_VALUE: u8 = 2;
const TOKEN_ARRAY_COMMA: u8 = 3;
const TOKEN_OBJECT_START: u8 = 4;
const TOKEN_OBJECT_KEY: u8 = 5;
const TOKEN_OBJECT_COLON: u8 = 6;
const TOKEN_OBJECT_VALUE: u8 = 7;
const TOKEN_OBJECT_COMMA: u8 = 8;

enum GoToken {
    Delim(u8),
    Str(String),
}

struct GoDecoder<'a> {
    body: &'a [u8],
    pos: usize,
    token_state: u8,
    token_stack: Vec<u8>,
}

impl<'a> GoDecoder<'a> {
    fn new(body: &'a [u8]) -> Self {
        Self {
            body,
            pos: 0,
            token_state: TOKEN_TOP_VALUE,
            token_stack: Vec::new(),
        }
    }

    fn peek(&mut self) -> Option<u8> {
        while self.pos < self.body.len() && is_space(self.body[self.pos]) {
            self.pos += 1;
        }
        self.body.get(self.pos).copied()
    }

    fn input_offset(&self) -> usize {
        self.pos
    }

    fn more(&mut self) -> bool {
        match self.peek() {
            Some(c) => c != b']' && c != b'}',
            None => false,
        }
    }

    fn token_prepare_for_decode(&mut self) -> Result<(), ()> {
        if self.token_state == TOKEN_OBJECT_COLON {
            let c = self.peek().ok_or(())?;
            if c != b':' {
                return Err(());
            }
            self.pos += 1;
            self.token_state = TOKEN_OBJECT_VALUE;
        }
        Ok(())
    }

    fn token_value_allowed(&self) -> bool {
        matches!(
            self.token_state,
            TOKEN_TOP_VALUE | TOKEN_ARRAY_START | TOKEN_ARRAY_VALUE | TOKEN_OBJECT_VALUE
        )
    }

    fn token_value_end(&mut self) {
        match self.token_state {
            TOKEN_ARRAY_START | TOKEN_ARRAY_VALUE => self.token_state = TOKEN_ARRAY_COMMA,
            TOKEN_OBJECT_VALUE => self.token_state = TOKEN_OBJECT_COMMA,
            _ => {}
        }
    }

    fn read_value(&mut self) -> Result<usize, ()> {
        // Mirrors Go Decoder.readValue over an in-memory body slice. On success
        // self.pos advances past the value token (InputOffset).
        let mut scan = Scanner::new();
        scan.reset();
        let start = self.pos;
        let mut i = self.pos;
        loop {
            while i < self.body.len() {
                let c = self.body[i];
                scan.bytes += 1;
                match scan.step(c) {
                    SCAN_END => {
                        scan.bytes -= 1;
                        self.pos = i;
                        return Ok(i - start);
                    }
                    SCAN_END_OBJECT | SCAN_END_ARRAY => {
                        if scan.state_end_value(b' ') == SCAN_END {
                            i += 1;
                            self.pos = i;
                            return Ok(i - start);
                        }
                        i += 1;
                    }
                    SCAN_ERROR => return Err(()),
                    _ => i += 1,
                }
            }
            // Reached end of in-memory input: Go refills (gets io.EOF) and feeds ' '.
            if scan.step(b' ') == SCAN_END {
                self.pos = i;
                return Ok(i - start);
            }
            return Err(());
        }
    }

    fn decode_raw(&mut self) -> Result<&'a [u8], ()> {
        // Decodes into json.RawMessage: RawMessage.UnmarshalJSON receives the exact
        // value token bytes without surrounding whitespace (decode.go value/literalStore).
        self.token_prepare_for_decode()?;
        if !self.token_value_allowed() {
            return Err(());
        }
        let slice_start = self.pos;
        let n = self.read_value()?;
        self.token_value_end();
        let data = &self.body[slice_start..slice_start + n];
        let mut rel = 0;
        while rel < data.len() && is_space(data[rel]) {
            rel += 1;
        }
        Ok(&data[rel..])
    }

    fn decode_key_string(&mut self) -> Result<String, ()> {
        // Mirrors Token()'s '"' branch: temporarily tokenTopValue, Decode(&x string).
        let old = self.token_state;
        self.token_state = TOKEN_TOP_VALUE;
        let res = (|| -> Result<String, ()> {
            self.token_prepare_for_decode()?;
            if !self.token_value_allowed() {
                return Err(());
            }
            let slice_start = self.pos;
            let n = self.read_value()?;
            self.token_value_end();
            let data = &self.body[slice_start..slice_start + n];
            let mut rel = 0;
            while rel < data.len() && is_space(data[rel]) {
                rel += 1;
            }
            unquote_go_string(&data[rel..]).ok_or(())
        })();
        self.token_state = old;
        if res.is_ok() {
            self.token_state = TOKEN_OBJECT_COLON;
        }
        res
    }

    fn token(&mut self) -> Result<GoToken, ()> {
        loop {
            let c = self.peek().ok_or(())?;
            match c {
                b'[' => {
                    if !self.token_value_allowed() {
                        return Err(());
                    }
                    self.pos += 1;
                    self.token_stack.push(self.token_state);
                    self.token_state = TOKEN_ARRAY_START;
                    return Ok(GoToken::Delim(b'['));
                }
                b']' => {
                    if self.token_state != TOKEN_ARRAY_START && self.token_state != TOKEN_ARRAY_COMMA {
                        return Err(());
                    }
                    self.pos += 1;
                    self.token_state = self.token_stack.pop().ok_or(())?;
                    self.token_value_end();
                    return Ok(GoToken::Delim(b']'));
                }
                b'{' => {
                    if !self.token_value_allowed() {
                        return Err(());
                    }
                    self.pos += 1;
                    self.token_stack.push(self.token_state);
                    self.token_state = TOKEN_OBJECT_START;
                    return Ok(GoToken::Delim(b'{'));
                }
                b'}' => {
                    if self.token_state != TOKEN_OBJECT_START && self.token_state != TOKEN_OBJECT_COMMA
                    {
                        return Err(());
                    }
                    self.pos += 1;
                    self.token_state = self.token_stack.pop().ok_or(())?;
                    self.token_value_end();
                    return Ok(GoToken::Delim(b'}'));
                }
                b':' => {
                    if self.token_state != TOKEN_OBJECT_COLON {
                        return Err(());
                    }
                    self.pos += 1;
                    self.token_state = TOKEN_OBJECT_VALUE;
                }
                b',' => {
                    if self.token_state == TOKEN_ARRAY_COMMA {
                        self.pos += 1;
                        self.token_state = TOKEN_ARRAY_VALUE;
                        continue;
                    }
                    if self.token_state == TOKEN_OBJECT_COMMA {
                        self.pos += 1;
                        self.token_state = TOKEN_OBJECT_KEY;
                        continue;
                    }
                    return Err(());
                }
                b'"' => {
                    if self.token_state == TOKEN_OBJECT_START || self.token_state == TOKEN_OBJECT_KEY {
                        let s = self.decode_key_string()?;
                        return Ok(GoToken::Str(s));
                    }
                    return Err(());
                }
                _ => {
                    if !self.token_value_allowed() {
                        return Err(());
                    }
                    return Err(());
                }
            }
        }
    }
}

pub(crate) fn unquote_go_string(s: &[u8]) -> Option<String> {
    if s.len() < 2 || s[0] != b'"' || s[s.len() - 1] != b'"' {
        return None;
    }
    let inner = &s[1..s.len() - 1];
    let mut out: Vec<u8> = Vec::with_capacity(inner.len());
    let mut r = 0;
    while r < inner.len() {
        let c = inner[r];
        match c {
            b'\\' => {
                r += 1;
                if r >= inner.len() {
                    return None;
                }
                match inner[r] {
                    b'"' | b'\\' | b'/' => {
                        out.push(inner[r]);
                        r += 1;
                    }
                    b'b' => {
                        out.push(b'\x08');
                        r += 1;
                    }
                    b'f' => {
                        out.push(b'\x0c');
                        r += 1;
                    }
                    b'n' => {
                        out.push(b'\n');
                        r += 1;
                    }
                    b'r' => {
                        out.push(b'\r');
                        r += 1;
                    }
                    b't' => {
                        out.push(b'\t');
                        r += 1;
                    }
                    b'u' => {
                        r -= 1;
                        let rr = get_u4(&inner[r..]);
                        if rr < 0 {
                            return None;
                        }
                        let mut code = rr as u32;
                        r += 6;
                        if (0xD800..=0xDFFF).contains(&code) {
                            let rr1 = get_u4(if r < inner.len() { &inner[r..] } else { &[] });
                            let valid_pair = (0xD800..=0xDBFF).contains(&code)
                                && rr1 >= 0
                                && (0xDC00..=0xDFFF).contains(&(rr1 as u32));
                            if valid_pair {
                                let high = code - 0xD800;
                                let low = rr1 as u32 - 0xDC00;
                                code = (high << 10) + low + 0x10000;
                                r += 6;
                            } else {
                                code = 0xFFFD;
                            }
                        }
                        let ch = char::from_u32(code).unwrap_or('\u{FFFD}');
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                    }
                    _ => return None,
                }
            }
            b'"' => return None,
            c if c < b' ' => return None,
            c if c < 0x80 => {
                out.push(c);
                r += 1;
            }
            _ => {
                // Decode one UTF-8 rune like Go utf8.DecodeRune, which returns
                // (RuneError, 1) on every invalid byte sequence.
                let len = match c {
                    0xC2..=0xDF => 2,
                    0xE0..=0xEF => 3,
                    0xF0..=0xF4 => 4,
                    _ => 1,
                };
                if len > 1
                    && r + len <= inner.len()
                    && std::str::from_utf8(&inner[r..r + len]).is_ok()
                {
                    out.extend_from_slice(&inner[r..r + len]);
                    r += len;
                } else {
                    out.extend_from_slice(b"\xEF\xBF\xBD");
                    r += 1;
                }
            }
        }
    }
    String::from_utf8(out).ok()
}

pub fn locate_top_fields(body: &[u8]) -> Option<Vec<FieldSpan>> {
    let mut dec = GoDecoder::new(body);
    match dec.token() {
        Ok(GoToken::Delim(b'{')) => {}
        _ => return None,
    }
    let mut spans: Vec<FieldSpan> = Vec::new();
    while dec.more() {
        let key = match dec.token() {
            Ok(GoToken::Str(k)) => k,
            _ => return None,
        };
        let v = dec.decode_raw().ok()?;
        let off = dec.input_offset();
        let (val_start, val_end) = locate_value_range(body, v, off)?;
        let (key_start, key_end) = find_key_span(body, val_start, &key)?;
        spans.push(FieldSpan {
            name: key,
            key_start,
            key_end,
            val_start,
            val_end,
        });
    }
    Some(spans)
}

fn locate_value_range(body: &[u8], v: &[u8], off: usize) -> Option<(usize, usize)> {
    let approx = off as isize;
    for d in 0..=8isize {
        for end in [approx + d, approx - d] {
            let start = end - v.len() as isize;
            if start >= 0 && end >= 0 && end <= body.len() as isize {
                let (s, e) = (start as usize, end as usize);
                if &body[s..e] == v {
                    return Some((s, e));
                }
            }
        }
    }
    None
}

fn rfind_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(haystack.len());
    }
    if needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .rposition(|w| w == needle)
}

fn find_key_span(body: &[u8], val_start: usize, key: &str) -> Option<(usize, usize)> {
    let mut needle = Vec::with_capacity(key.len() + 2);
    needle.push(b'"');
    needle.extend_from_slice(key.as_bytes());
    needle.push(b'"');
    let mut end = val_start.min(body.len());
    loop {
        let idx = rfind_subslice(&body[..end], &needle)?;
        let mut i = idx + needle.len();
        while i < body.len() && matches!(body[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        if i < body.len() && body[i] == b':' {
            return Some((idx, idx + needle.len()));
        }
        end = idx;
    }
}

pub fn set_top_level_json_value(
    body: &[u8],
    key: &str,
    raw_value: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let spans = locate_top_fields(body)?;
    let mut found_idx: Option<usize> = None;
    for (i, s) in spans.iter().enumerate() {
        if s.name == key {
            found_idx = Some(i);
            break;
        }
    }
    if let Some(idx) = found_idx {
        let s = &spans[idx];
        if let Some(rv) = raw_value {
            let mut out = Vec::with_capacity(body.len() - (s.val_end - s.val_start) + rv.len());
            out.extend_from_slice(&body[..s.val_start]);
            out.extend_from_slice(rv);
            out.extend_from_slice(&body[s.val_end..]);
            return Some(out);
        }
        let mut start = s.key_start;
        let mut end = s.val_end;
        if idx == 0 {
            while start > 0 && (body[start - 1] == b' ' || body[start - 1] == b'\t') {
                start -= 1;
            }
            while end < body.len() && (body[end] == b' ' || body[end] == b'\t') {
                end += 1;
            }
            if end < body.len() && body[end] == b',' {
                end += 1;
            }
            while end < body.len() && (body[end] == b' ' || body[end] == b'\t') {
                end += 1;
            }
            if end < body.len() && body[end] == b'\r' {
                end += 1;
            }
            if end < body.len() && body[end] == b'\n' {
                end += 1;
            }
        } else {
            while start > 0 && matches!(body[start - 1], b' ' | b'\t' | b'\r' | b'\n') {
                start -= 1;
            }
            if start > 0 && body[start - 1] == b',' {
                start -= 1;
            }
        }
        let mut out = Vec::with_capacity(body.len() - (end - start));
        out.extend_from_slice(&body[..start]);
        out.extend_from_slice(&body[end..]);
        return Some(out);
    }
    let raw = match raw_value {
        Some(raw) => raw,
        None => return Some(body.to_vec()),
    };
    let trimmed_body = trim_right_json_ws(body);
    if trimmed_body.is_empty() {
        return None;
    }
    let close_pos = trimmed_body.len() - 1;
    if body[close_pos] != b'}' {
        return None;
    }
    let default_indent: &[u8] = b"  ";
    let mut indent: &[u8] = default_indent;
    if !spans.is_empty() {
        let first_key_start = spans[0].key_start;
        let before_key = &body[..first_key_start];
        let line_start = before_key
            .iter()
            .rposition(|&c| c == b'\n')
            .map(|p| p + 1)
            .unwrap_or(0);
        let ind = &body[line_start..first_key_start];
        let all_ws = !ind.is_empty() && ind.iter().all(|&c| c == b' ' || c == b'\t');
        if all_ws {
            indent = ind;
        }
    }
    let nl: &[u8] = if body.windows(2).any(|w| w == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    let trim_end = trim_right_json_ws(&body[..close_pos]).len();
    let mut out = Vec::with_capacity(body.len() + key.len() + raw.len() + 16);
    out.extend_from_slice(&body[..trim_end]);
    if !spans.is_empty() {
        out.push(b',');
    }
    out.extend_from_slice(nl);
    out.extend_from_slice(indent);
    out.push(b'"');
    out.extend_from_slice(key.as_bytes());
    out.extend_from_slice(b"\": ");
    out.extend_from_slice(raw);
    out.extend_from_slice(nl);
    out.extend_from_slice(&body[close_pos..]);
    Some(out)
}
