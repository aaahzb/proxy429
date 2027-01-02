use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Map, Value};

use p429_jsonutil::parse_go_value;

use crate::responses_tools::{
    canonical_json_value, tool_call_item_from_registry, tool_call_item_id, ToolRegistry,
};

pub const DSML_SPACE: &str = r"[ \t\r\n\x{3000}]*";

fn dsml_marker() -> String {
    format!(
        "[<＜]{s}[|｜]{{1,4}}{s}DSML{s}[|｜]{{1,4}}{s}",
        s = DSML_SPACE
    )
}

static DSML_WRAPPER_OPEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        "(?i){}(?:tool_calls|function_calls|calls){}[>＞]",
        dsml_marker(),
        DSML_SPACE
    ))
    .unwrap()
});

static DSML_WRAPPER_CLOSE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        "(?i)</{}[|｜]{{1,4}}{}DSML{}[|｜]{{1,4}}{}(?:tool_calls|function_calls|calls){}[>＞]",
        DSML_SPACE, DSML_SPACE, DSML_SPACE, DSML_SPACE, DSML_SPACE
    ))
    .unwrap()
});

static DSML_INVOKE_OPEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        "(?i){}invoke(?-u:\\b)([^>＞]*)[>＞]",
        dsml_marker()
    ))
    .unwrap()
});

static DSML_INVOKE_CLOSE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        "(?i)</{}[|｜]{{1,4}}{}DSML{}[|｜]{{1,4}}{}invoke{}[>＞]",
        DSML_SPACE, DSML_SPACE, DSML_SPACE, DSML_SPACE, DSML_SPACE
    ))
    .unwrap()
});

static DSML_PARAM_OPEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        "(?i){}parameter(?-u:\\b)([^>＞]*)[>＞]",
        dsml_marker()
    ))
    .unwrap()
});

static DSML_PARAM_CLOSE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        "(?i)</{}[|｜]{{1,4}}{}DSML{}[|｜]{{1,4}}{}parameter{}[>＞]",
        DSML_SPACE, DSML_SPACE, DSML_SPACE, DSML_SPACE, DSML_SPACE
    ))
    .unwrap()
});

static DSML_NAME_ATTR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        "(?i)(?-u:\\b)name{}={}[\"“”']([^\"“”']*)[\"“”']",
        DSML_SPACE, DSML_SPACE
    ))
    .unwrap()
});

static DSML_STRING_ATTR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        "(?i)(?-u:\\b)string{}={}[\"“”']?(true|false)",
        DSML_SPACE, DSML_SPACE
    ))
    .unwrap()
});

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DsmlCall {
    pub name: String,
    pub args: Map<String, Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum DsmlEventKind {
    Text = 0,
    Call = 1,
}

impl PartialEq<i32> for DsmlEventKind {
    fn eq(&self, other: &i32) -> bool {
        (*self as i32) == *other
    }
}

impl PartialEq<DsmlEventKind> for i32 {
    fn eq(&self, other: &DsmlEventKind) -> bool {
        *self == (*other as i32)
    }
}

pub const DSML_TEXT_EVENT: i32 = 0;
pub const DSML_CALL_EVENT: i32 = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct DsmlEvent {
    pub kind: DsmlEventKind,
    pub text: String,
    pub call: DsmlCall,
}

#[derive(Clone, Debug, Default)]
pub struct DsmlScanner {
    pub buf: String,
    pub in_env: bool,
}

impl DsmlScanner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, s: &str) -> Vec<DsmlEvent> {
        let mut evs = Vec::new();
        if s.is_empty() {
            return evs;
        }
        self.buf.push_str(s);
        loop {
            if self.in_env {
                let Some(m) = DSML_WRAPPER_CLOSE_RE.find(&self.buf) else {
                    return evs;
                };
                let inner = &self.buf[..m.start()];
                evs.extend(dsml_calls_from_envelope(inner));
                let end = m.end();
                self.buf.drain(..end);
                self.in_env = false;
                continue;
            }
            let open = DSML_WRAPPER_OPEN_RE
                .find(&self.buf)
                .map(|m| (m.start(), m.end()));
            let hold = match open {
                Some((s, _)) => s,
                None => dsml_partial_marker_index(&self.buf).unwrap_or(self.buf.len()),
            };
            if hold > 0 {
                let text: String = self.buf.drain(..hold).collect();
                evs.push(DsmlEvent {
                    kind: DsmlEventKind::Text,
                    text,
                    call: DsmlCall::default(),
                });
            }
            let Some((_, open_end)) = open else {
                return evs;
            };
            let open_len = open_end - hold;
            self.buf.drain(..open_len);
            self.in_env = true;
        }
    }

    pub fn flush(&mut self) -> Vec<DsmlEvent> {
        let mut evs = Vec::new();
        if self.buf.is_empty() {
            return evs;
        }
        if self.in_env {
            evs.extend(dsml_calls_from_envelope(&self.buf));
            self.buf.clear();
            self.in_env = false;
            return evs;
        }
        if let Some(i) = dsml_partial_marker_index(&self.buf) {
            if dsml_looks_like_marker(&self.buf[i..]) {
                self.buf.truncate(i);
            }
        }
        if !self.buf.is_empty() {
            evs.push(DsmlEvent {
                kind: DsmlEventKind::Text,
                text: std::mem::take(&mut self.buf),
                call: DsmlCall::default(),
            });
        }
        evs
    }
}

pub fn new_dsml_scanner() -> DsmlScanner {
    DsmlScanner::new()
}

pub fn dsml_recovery_enabled(reg: Option<&ToolRegistry>) -> bool {
    reg.map_or(true, |r| !r.specs.is_empty())
}

pub fn split_dsml_text(text: &str) -> Vec<DsmlEvent> {
    let mut sc = DsmlScanner::new();
    let mut evs = sc.feed(text);
    evs.extend(sc.flush());
    evs
}

/// Byte offset in `s` where a partial DSML marker may begin (`None` == Go -1).
pub fn dsml_partial_marker_index(s: &str) -> Option<usize> {
    let mut last: Option<usize> = None;
    for (i, r) in s.char_indices() {
        if r == '<' || r == '＜' {
            last = Some(i);
        }
    }
    match last {
        Some(i) if is_dsml_marker_prefix(&s[i..]) => Some(i),
        _ => None,
    }
}

pub fn is_dsml_pipe(r: char) -> bool {
    r == '|' || r == '｜'
}

pub fn is_dsml_marker_prefix(s: &str) -> bool {
    let rs: Vec<char> = s.chars().collect();
    if rs.is_empty() || (rs[0] != '<' && rs[0] != '＜') {
        return false;
    }
    let mut i = 1usize;
    while i < rs.len() && is_dsml_pipe(rs[i]) {
        i += 1;
    }
    for c in ['D', 'S', 'M', 'L'] {
        if i >= rs.len() {
            return true;
        }
        let mut up = rs[i].to_uppercase();
        let u0 = up.next();
        if u0 != Some(c) || up.next().is_some() {
            return false;
        }
        i += 1;
    }
    while i < rs.len() && is_dsml_pipe(rs[i]) {
        i += 1;
    }
    while i < rs.len() && rs[i].is_whitespace() {
        i += 1;
    }
    let rest: String = rs[i..].iter().collect::<String>().to_lowercase();
    if rest.contains('>') || rest.contains('＞') {
        return false;
    }
    for tag in [
        "tool_calls",
        "function_calls",
        "calls",
        "invoke",
        "parameter",
    ] {
        if tag.starts_with(&rest) {
            return true;
        }
    }
    false
}

pub fn dsml_looks_like_marker(s: &str) -> bool {
    let rs: Vec<char> = s.chars().collect();
    if rs.is_empty() || (rs[0] != '<' && rs[0] != '＜') {
        return false;
    }
    let mut i = 1usize;
    let mut pipes = 0usize;
    while i < rs.len() && is_dsml_pipe(rs[i]) {
        i += 1;
        pipes += 1;
    }
    if pipes == 0 {
        return false;
    }
    for c in ['D', 'S', 'M', 'L'] {
        if i >= rs.len() {
            return false;
        }
        let mut up = rs[i].to_uppercase();
        if up.next() != Some(c) || up.next().is_some() {
            return false;
        }
        i += 1;
    }
    true
}

pub fn dsml_calls_from_envelope(inner: &str) -> Vec<DsmlEvent> {
    let mut evs = Vec::new();
    let mut pos = 0usize;
    while pos < inner.len() {
        let Some(cap) = DSML_INVOKE_OPEN_RE.captures(&inner[pos..]) else {
            break;
        };
        let full = cap.get(0).unwrap();
        let attrs_m = cap.get(1).unwrap();
        let attrs = &inner[pos + attrs_m.start()..pos + attrs_m.end()];
        let name = dsml_attr(&DSML_NAME_ATTR_RE, attrs, 1);
        let body_start = pos + full.end();
        let rest = &inner[body_start..];
        let Some(close) = DSML_INVOKE_CLOSE_RE.find(rest) else {
            break;
        };
        let body = &rest[..close.start()];
        let next = body_start + close.end();
        if !name.is_empty() {
            evs.push(DsmlEvent {
                kind: DsmlEventKind::Call,
                text: String::new(),
                call: DsmlCall {
                    name,
                    args: dsml_args(body),
                },
            });
        }
        pos = next;
    }
    evs
}

pub fn dsml_args(body: &str) -> Map<String, Value> {
    let mut args = Map::new();
    let mut pos = 0usize;
    while pos < body.len() {
        let Some(cap) = DSML_PARAM_OPEN_RE.captures(&body[pos..]) else {
            break;
        };
        let full = cap.get(0).unwrap();
        let attrs_m = cap.get(1).unwrap();
        let attrs = &body[pos + attrs_m.start()..pos + attrs_m.end()];
        let name = dsml_attr(&DSML_NAME_ATTR_RE, attrs, 1);
        let raw = dsml_attr(&DSML_STRING_ATTR_RE, attrs, 1).eq_ignore_ascii_case("true");
        let value_start = pos + full.end();
        let rest = &body[value_start..];
        let close = DSML_PARAM_CLOSE_RE.find(rest);
        let value = match &close {
            Some(c) => &rest[..c.start()],
            None => rest,
        };
        let next = match &close {
            Some(c) => value_start + c.end(),
            None => body.len(),
        };
        if !name.is_empty() {
            args.insert(name, dsml_decode_value(value, raw));
        }
        if close.is_none() {
            break;
        }
        pos = next;
    }
    args
}

pub fn dsml_attr(re: &Regex, attrs: &str, group: usize) -> String {
    if let Some(caps) = re.captures(attrs) {
        if let Some(g) = caps.get(group) {
            return g.as_str().to_string();
        }
    }
    String::new()
}

pub fn dsml_decode_value(value: &str, raw: bool) -> Value {
    if raw {
        return Value::String(value.to_string());
    }
    match parse_go_value(value.trim().as_bytes()) {
        Some(v) => v,
        None => Value::String(value.to_string()),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DsmlToolCallItem {
    pub call_id: String,
    pub item_id: String,
    pub args: String,
    pub item: Map<String, Value>,
}

pub fn build_dsml_tool_call_item(
    reg: Option<&ToolRegistry>,
    response_id: &str,
    seq: i64,
    call: &DsmlCall,
) -> DsmlToolCallItem {
    let trimmed_id = response_id.strip_prefix("resp_").unwrap_or(response_id);
    let trimmed_id = if trimmed_id.is_empty() {
        crate::util::deterministic_hex_suffix(response_id.as_bytes())
    } else {
        trimmed_id.to_string()
    };
    let call_id = crate::util::clean_openai_hex_id("call_", &format!("{trimmed_id}:{seq}"));
    let mut args = canonical_json_value(&Value::Object(call.args.clone()));
    if args.is_empty() {
        args = "{}".to_string();
    }
    let item_id = tool_call_item_id(reg, &call_id, &call.name);
    let item =
        tool_call_item_from_registry(reg, &item_id, "completed", &call_id, &call.name, &args);
    DsmlToolCallItem {
        call_id,
        item_id,
        args,
        item,
    }
}

pub fn dsml_event_json(e: &DsmlEvent) -> Value {
    json!({
        "kind": e.kind as i32,
        "text": e.text,
        "call_name": e.call.name,
        "call_args": if e.kind == DsmlEventKind::Text { Value::Null } else { Value::Object(e.call.args.clone()) },
    })
}

pub fn collect_dsml_events(evs: &[DsmlEvent]) -> (String, Vec<DsmlCall>) {
    let mut text = String::new();
    let mut calls = Vec::new();
    for ev in evs {
        match ev.kind {
            DsmlEventKind::Text => text.push_str(&ev.text),
            DsmlEventKind::Call => calls.push(ev.call.clone()),
        }
    }
    (text, calls)
}
