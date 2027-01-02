//! Byte-preserving lazyApply preview materialization (`internal/config/lazy_apply_preview.go`).

use std::collections::{BTreeMap, BTreeSet};

use crate::godecode::{check_valid, unquote_go_bytes};
use crate::load::{parse_config, ConfigError};

pub const LAZY_APPLY_ROUTE_KEYS: [&str; 13] = [
    "text_only",
    "no_search",
    "thinking",
    "convertOff2Low",
    "enhance_search",
    "claudeSearchThinking",
    "claudeSearchSummary",
    "noBullshitOnEmptyStandaloneSearch",
    "url",
    "api",
    "model",
    "responseAPI_URL",
    "maxOutputToken",
];

pub const LAZY_APPLY_SEARCH_FALLBACK_KEYS: [&str; 13] = [
    "thinking",
    "convertOff2Low",
    "summary_mode",
    "summary_thinking",
    "summary_level",
    "claudeSearchThinking",
    "claudeSearchSummary",
    "noBullshitOnEmptyStandaloneSearch",
    "url",
    "api",
    "model",
    "responseAPI_URL",
    "maxOutputToken",
];

pub const LAZY_APPLY_CLASSIFIER_KEYS: [&str; 10] = [
    "classifier_thinking",
    "classifier_thinking_cc",
    "classifier_thinking_codex",
    "classifier_thinking_grok",
    "convertOff2Low",
    "url",
    "api",
    "model",
    "responseAPI_URL",
    "maxOutputToken",
];

pub const LAZY_APPLY_FAST_IMAGE_KEYS: [&str; 6] = [
    "convertOff2Low",
    "url",
    "api",
    "model",
    "responseAPI_URL",
    "maxOutputToken",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsonSpan {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug)]
pub struct JsonMember {
    pub key: String,
    pub key_start: usize,
    pub value: JsonSpan,
}

#[derive(Clone, Debug)]
struct JsonEdit {
    pos: usize,
    text: Vec<u8>,
}

fn winner_member(members: &[JsonMember], key: &str) -> Option<usize> {
    let mut exact: Option<usize> = None;
    let mut folded: Option<usize> = None;
    for (i, m) in members.iter().enumerate() {
        if m.key == key {
            exact = Some(i);
        } else if m.key.eq_ignore_ascii_case(key) {
            folded = Some(i);
        }
    }
    exact.or(folded)
}

pub fn materialize_lazy_apply(data: &[u8]) -> Result<Vec<u8>, ConfigError> {
    parse_config(data)?;

    let root_members = object_members(
        data,
        JsonSpan {
            start: 0,
            end: data.len(),
        },
    )
    .map_err(ConfigError::Parse)?;
    let Some(lazy_idx) = winner_member(&root_members, "lazyApply") else {
        return Ok(data.to_vec());
    };
    let lazy_span = root_members[lazy_idx].value;
    if is_json_null(&data[lazy_span.start..lazy_span.end]) {
        return Ok(data.to_vec());
    }
    let lazy_members = object_members(data, lazy_span).map_err(ConfigError::Parse)?;
    if lazy_members.is_empty() {
        return Ok(data.to_vec());
    }

    let mut lazy_values: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for m in &lazy_members {
        let compact =
            compact_json(&data[m.value.start..m.value.end]).map_err(ConfigError::Parse)?;
        lazy_values.insert(m.key.to_lowercase(), compact);
    }

    let mut targets: BTreeMap<usize, &'static [&'static str]> = BTreeMap::new();
    for (key, keys) in [
        ("search_fallback", &LAZY_APPLY_SEARCH_FALLBACK_KEYS[..]),
        ("fast_route", &LAZY_APPLY_FAST_IMAGE_KEYS[..]),
        ("multimodal_fallback", &LAZY_APPLY_FAST_IMAGE_KEYS[..]),
        ("classifier_route", &LAZY_APPLY_CLASSIFIER_KEYS[..]),
    ] {
        if let Some(idx) = winner_member(&root_members, key) {
            targets.insert(idx, keys);
        }
    }
    let routes_idx = winner_member(&root_members, "routes");

    let mut edits: Vec<JsonEdit> = Vec::new();
    for (i, m) in root_members.iter().enumerate() {
        if let Some(keys) = targets.get(&i) {
            if let Some(edit) = build_lazy_insertion(data, m.value, keys, &lazy_values)
                .map_err(ConfigError::Parse)?
            {
                edits.push(edit);
            }
            continue;
        }
        if Some(i) == routes_idx {
            let elems = array_elements(data, m.value).map_err(ConfigError::Parse)?;
            for elem in elems {
                if let Some(edit) =
                    build_lazy_insertion(data, elem, &LAZY_APPLY_ROUTE_KEYS, &lazy_values)
                        .map_err(ConfigError::Parse)?
                {
                    edits.push(edit);
                }
            }
        }
    }
    Ok(apply_json_edits(data, &edits))
}

fn build_lazy_insertion(
    data: &[u8],
    span: JsonSpan,
    keys: &[&str],
    lazy: &BTreeMap<String, Vec<u8>>,
) -> Result<Option<JsonEdit>, String> {
    let pos = skip_json_space(data, span.start);
    if pos >= data.len() || data[pos] != b'{' {
        return Ok(None);
    }
    let members = object_members(data, span)?;
    let mut present: BTreeSet<String> = BTreeSet::new();
    let mut opt_out = false;
    for m in &members {
        present.insert(m.key.to_lowercase());
        if m.key.eq_ignore_ascii_case("noLazyApply") {
            opt_out = json_bool_true(&data[m.value.start..m.value.end]);
        }
    }
    if opt_out {
        return Ok(None);
    }
    let mut entries: Vec<Vec<u8>> = Vec::new();
    for key in keys {
        let lower = key.to_ascii_lowercase();
        if present.contains(&lower) {
            continue;
        }
        let Some(value) = lazy.get(&lower) else {
            continue;
        };
        let mut e = Vec::with_capacity(key.len() + value.len() + 3);
        e.push(b'"');
        e.extend_from_slice(key.as_bytes());
        e.extend_from_slice(b"\":");
        e.extend_from_slice(value);
        entries.push(e);
    }
    if entries.is_empty() {
        return Ok(None);
    }

    let multiline = data[span.start..span.end].contains(&b'\n');
    if let Some(last) = members.last() {
        if multiline {
            let indent = member_indent(data, last.key_start, span);
            let mut sep = Vec::with_capacity(indent.len() + 2);
            sep.extend_from_slice(b",\n");
            sep.extend_from_slice(&indent);
            let joined = join_bytes(&entries, &sep);
            let mut text = Vec::with_capacity(joined.len() + 2);
            text.extend_from_slice(b",\n");
            text.extend_from_slice(&indent);
            text.extend_from_slice(&joined);
            Ok(Some(JsonEdit {
                pos: last.value.end,
                text,
            }))
        } else {
            let mut out = Vec::new();
            out.push(b',');
            out.extend_from_slice(&join_bytes(&entries, b","));
            Ok(Some(JsonEdit {
                pos: last.value.end,
                text: out,
            }))
        }
    } else if multiline {
        let mut indent = line_indent(data, span.end - 1);
        indent.extend_from_slice(b"  ");
        let mut sep = Vec::with_capacity(indent.len() + 2);
        sep.extend_from_slice(b",\n");
        sep.extend_from_slice(&indent);
        let joined = join_bytes(&entries, &sep);
        let mut text = Vec::with_capacity(joined.len() + indent.len() + 1);
        text.push(b'\n');
        text.extend_from_slice(&indent);
        text.extend_from_slice(&joined);
        Ok(Some(JsonEdit { pos: pos + 1, text }))
    } else {
        Ok(Some(JsonEdit {
            pos: pos + 1,
            text: join_bytes(&entries, b","),
        }))
    }
}

fn join_bytes(parts: &[Vec<u8>], sep: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(sep);
        }
        out.extend_from_slice(p);
    }
    out
}

fn member_indent(data: &[u8], key_start: usize, span: JsonSpan) -> Vec<u8> {
    let start = data[..key_start]
        .iter()
        .rposition(|&b| b == b'\n')
        .map(|i| i + 1)
        .unwrap_or(0);
    let prefix = &data[start..key_start];
    if prefix.iter().all(|&b| b == b' ' || b == b'\t') {
        return prefix.to_vec();
    }
    let mut v = line_indent(data, span.end - 1);
    v.extend_from_slice(b"  ");
    v
}

fn line_indent(data: &[u8], pos: usize) -> Vec<u8> {
    let start = data[..pos]
        .iter()
        .rposition(|&b| b == b'\n')
        .map(|i| i + 1)
        .unwrap_or(0);
    let prefix = &data[start..pos];
    if prefix.iter().all(|&b| b == b' ' || b == b'\t') {
        prefix.to_vec()
    } else {
        Vec::new()
    }
}

fn apply_json_edits(data: &[u8], edits: &[JsonEdit]) -> Vec<u8> {
    if edits.is_empty() {
        return data.to_vec();
    }
    let extra: usize = edits.iter().map(|e| e.text.len()).sum();
    let mut out = Vec::with_capacity(data.len() + extra);
    let mut last = 0usize;
    for edit in edits {
        out.extend_from_slice(&data[last..edit.pos]);
        out.extend_from_slice(&edit.text);
        last = edit.pos;
    }
    out.extend_from_slice(&data[last..]);
    out
}

/// Equivalent of `json.Compact` (whitespace outside strings removed, no HTML escaping, key order and
/// number literal text preserved).
fn compact_json(raw: &[u8]) -> Result<Vec<u8>, String> {
    check_valid(raw)?;
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0usize;
    while i < raw.len() {
        let b = raw[i];
        if b == b'"' {
            let start = i;
            i += 1;
            while i < raw.len() {
                if raw[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if raw[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.extend_from_slice(&raw[start..i.min(raw.len())]);
        } else if is_space_byte(b) {
            i += 1;
        } else {
            out.push(b);
            i += 1;
        }
    }
    Ok(out)
}

fn is_space_byte(b: u8) -> bool {
    b == b' ' || b == b'\t' || b == b'\r' || b == b'\n'
}

fn skip_json_space(data: &[u8], mut pos: usize) -> usize {
    while pos < data.len() && is_space_byte(data[pos]) {
        pos += 1;
    }
    pos
}

fn scan_json_string(data: &[u8], pos: usize) -> Result<usize, String> {
    if pos >= data.len() || data[pos] != b'"' {
        return Err(format!("expected string at byte {pos}"));
    }
    let mut i = pos + 1;
    while i < data.len() {
        if data[i] == 0x5c {
            i += 2;
            continue;
        }
        if data[i] == b'"' {
            return Ok(i + 1);
        }
        i += 1;
    }
    Err(format!("unterminated string at byte {pos}"))
}

fn scan_json_value(data: &[u8], pos: usize) -> Result<usize, String> {
    let pos = skip_json_space(data, pos);
    if pos >= data.len() {
        return Err(format!("unexpected end of JSON at byte {pos}"));
    }
    match data[pos] {
        b'"' => scan_json_string(data, pos),
        b'{' | b'[' => {
            let open = data[pos];
            let closer = if open == b'[' { b']' } else { b'}' };
            let mut depth = 0i32;
            let mut i = pos;
            while i < data.len() {
                match data[i] {
                    b'"' => {
                        let end = scan_json_string(data, i)?;
                        i = end;
                        continue;
                    }
                    c if c == open => depth += 1,
                    c if c == closer => {
                        depth -= 1;
                        if depth == 0 {
                            return Ok(i + 1);
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            Err(format!("unterminated container at byte {pos}"))
        }
        _ => {
            for i in pos..data.len() {
                match data[i] {
                    b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n' => return Ok(i),
                    _ => {}
                }
            }
            Ok(data.len())
        }
    }
}

pub fn object_members(data: &[u8], span: JsonSpan) -> Result<Vec<JsonMember>, String> {
    let mut pos = skip_json_space(data, span.start);
    if pos >= data.len() || data[pos] != b'{' {
        return Err(format!("expected object at byte {pos}"));
    }
    pos += 1;
    let mut members: Vec<JsonMember> = Vec::new();
    loop {
        pos = skip_json_space(data, pos);
        if pos >= span.end {
            return Err(format!("unterminated object at byte {}", span.start));
        }
        if data[pos] == b'}' {
            return Ok(members);
        }
        if !members.is_empty() {
            if data[pos] != b',' {
                return Err(format!("expected comma at byte {pos}"));
            }
            pos = skip_json_space(data, pos + 1);
        }
        let key_start = pos;
        let key_end = scan_json_string(data, pos)?;
        let key = unquote_go_bytes(&data[key_start..key_end]);
        pos = skip_json_space(data, key_end);
        if pos >= span.end || data[pos] != b':' {
            return Err(format!("expected colon at byte {pos}"));
        }
        pos = skip_json_space(data, pos + 1);
        let value_start = pos;
        let value_end = scan_json_value(data, pos)?;
        members.push(JsonMember {
            key,
            key_start,
            value: JsonSpan {
                start: value_start,
                end: value_end,
            },
        });
        pos = value_end;
    }
}

pub fn array_elements(data: &[u8], span: JsonSpan) -> Result<Vec<JsonSpan>, String> {
    let mut pos = skip_json_space(data, span.start);
    if pos >= data.len() || data[pos] != b'[' {
        return Ok(Vec::new());
    }
    pos += 1;
    let mut elems = Vec::new();
    loop {
        pos = skip_json_space(data, pos);
        if pos >= span.end {
            return Err(format!("unterminated array at byte {}", span.start));
        }
        if data[pos] == b']' {
            return Ok(elems);
        }
        if !elems.is_empty() {
            if data[pos] != b',' {
                return Err(format!("expected comma at byte {pos}"));
            }
            pos = skip_json_space(data, pos + 1);
        }
        let start = pos;
        let end = scan_json_value(data, pos)?;
        elems.push(JsonSpan { start, end });
        pos = end;
    }
}

fn is_json_null(raw: &[u8]) -> bool {
    raw.iter()
        .copied()
        .filter(|b| !is_space_byte(*b))
        .collect::<Vec<u8>>()
        == b"null"
}

fn json_bool_true(raw: &[u8]) -> bool {
    raw.iter()
        .copied()
        .filter(|b| !is_space_byte(*b))
        .collect::<Vec<u8>>()
        == b"true"
}
