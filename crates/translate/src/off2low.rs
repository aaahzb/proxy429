use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use p429_jsonutil::{
    compact_json, locate_top_fields, parse_go_value, set_top_level_json_value, to_go_vec,
};

use crate::responses::{
    effort_to_thinking_budget, reasoning_explicitly_disabled, uses_adaptive_thinking,
};

pub const LOW_BUDGET_FLOOR: i64 = 1024;

pub fn low_thinking_budget(max_tokens: i64) -> (i64, bool) {
    let mut b = effort_to_thinking_budget("low");
    if max_tokens > 0 {
        let ceiling = max_tokens / 2;
        if b > ceiling {
            b = ceiling;
        }
    }
    if b < LOW_BUDGET_FLOOR {
        return (0, false);
    }
    (b, true)
}

pub fn maybe_upgrade_off_to_low(
    body: &[u8],
    eff_model: &str,
    think_style: &str,
) -> (Vec<u8>, bool, bool) {
    maybe_upgrade_off_to_low_impl(body, eff_model, think_style, false)
}

/// Same off->low upgrade for live routing where a tiny downstream `max_tokens` must not
/// abandon the upgrade: the downstream ceiling is lifted separately on the upstream body,
/// so the low budget is never halved into nothing and never skipped.
pub fn maybe_upgrade_off_to_low_uncapped(
    body: &[u8],
    eff_model: &str,
    think_style: &str,
) -> (Vec<u8>, bool, bool) {
    maybe_upgrade_off_to_low_impl(body, eff_model, think_style, true)
}

fn maybe_upgrade_off_to_low_impl(
    body: &[u8],
    eff_model: &str,
    think_style: &str,
    uncap: bool,
) -> (Vec<u8>, bool, bool) {
    let Some(spans) = locate_top_fields(body) else {
        return (body.to_vec(), false, false);
    };
    let mut think_val: Option<&[u8]> = None;
    let mut effort_val: Option<&[u8]> = None;
    let mut max_tokens: i64 = 0;
    for s in &spans {
        let raw = &body[s.val_start..s.val_end];
        match s.name.as_str() {
            "thinking" => think_val = Some(raw),
            "reasoning_effort" => effort_val = Some(raw),
            "max_tokens" => {
                let text = String::from_utf8_lossy(raw);
                max_tokens = text.trim().parse::<i64>().unwrap_or(0);
            }
            _ => {}
        }
    }
    let explicit_off = if let Some(tv) = think_val {
        tv.windows(b"\"disabled\"".len())
            .any(|w| w == b"\"disabled\"")
    } else if let Some(ev) = effort_val {
        let s = String::from_utf8_lossy(ev);
        reasoning_explicitly_disabled(s.trim_matches('"'))
    } else {
        false
    };
    if !explicit_off {
        return (body.to_vec(), false, false);
    }
    let mut adaptive_shape = uses_adaptive_thinking(eff_model);
    match think_style {
        "adaptive" => adaptive_shape = true,
        "budget" => adaptive_shape = false,
        _ => {}
    }
    let budget_ceiling_tokens = if uncap { 0 } else { max_tokens };
    let (thinking_json, output_config_json): (Vec<u8>, Option<Vec<u8>>) = if adaptive_shape {
        if !uncap && max_tokens > 0 && max_tokens < 2 * LOW_BUDGET_FLOOR {
            return (body.to_vec(), false, true);
        }
        (
            br#"{"type":"adaptive"}"#.to_vec(),
            Some(br#"{"effort":"low"}"#.to_vec()),
        )
    } else {
        let (b, ok) = low_thinking_budget(budget_ceiling_tokens);
        if !ok {
            return (body.to_vec(), false, true);
        }
        (
            format!("{{\"type\":\"enabled\",\"budget_tokens\":{b}}}").into_bytes(),
            None,
        )
    };

    let mut nb = match set_top_level_json_value(body, "thinking", Some(&thinking_json)) {
        Some(nb) => nb,
        None => return (body.to_vec(), false, false),
    };
    nb = set_top_level_json_value(
        nb.as_slice(),
        "output_config",
        output_config_json.as_deref(),
    )
    .unwrap_or(nb);
    nb = set_top_level_json_value(nb.as_slice(), "reasoning_effort", Some(br#""low""#))
        .unwrap_or(nb);
    nb = set_top_level_json_value(nb.as_slice(), "reasoning", None).unwrap_or(nb);
    nb = set_top_level_json_value(nb.as_slice(), "temperature", None).unwrap_or(nb);
    nb = set_top_level_json_value(nb.as_slice(), "top_p", None).unwrap_or(nb);
    (nb, true, false)
}

#[derive(Clone, Debug)]
pub struct ThinkingStripper {
    pub sse: bool,
    pub pending: Vec<u8>,
    pub dropped: BTreeSet<i64>,
    pub renum: BTreeMap<i64, i64>,
    pub next_new: i64,
    pub buf: Vec<u8>,
    pub stripped: usize,
}

impl ThinkingStripper {
    pub fn new(content_type: &str) -> Self {
        Self {
            sse: content_type.contains("text/event-stream"),
            pending: Vec::new(),
            dropped: BTreeSet::new(),
            renum: BTreeMap::new(),
            next_new: 0,
            buf: Vec::new(),
            stripped: 0,
        }
    }

    pub fn feed(&mut self, data: &[u8]) -> Vec<u8> {
        if !self.sse {
            self.buf.extend_from_slice(data);
            return Vec::new();
        }
        let mut chunk = std::mem::take(&mut self.pending);
        chunk.extend_from_slice(data);
        let Some(last) = chunk.iter().rposition(|&c| c == b'\n') else {
            self.pending = chunk;
            return Vec::new();
        };
        if last + 1 < chunk.len() {
            self.pending = chunk[last + 1..].to_vec();
        } else {
            self.pending.clear();
        }
        let full = &chunk[..last + 1];
        let mut out = Vec::new();
        for line in full.split_inclusive(|&b| b == b'\n') {
            if let Some(kept) = self.feed_line(line) {
                out.extend_from_slice(&kept);
            }
        }
        out
    }

    pub fn feed_line(&mut self, line: &[u8]) -> Option<Vec<u8>> {
        if !line.starts_with(b"data:") || !contains_subslice(line, b"content_block_") {
            return Some(line.to_vec());
        }
        let trimmed = trim_space_bytes(&line[5..]);
        // Validate with Go scanner first so malformed JSON passes through byte-identical.
        if compact_json(trimmed).is_err() {
            return Some(line.to_vec());
        }
        let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(trimmed) else {
            return Some(line.to_vec());
        };
        let typ = match obj.get("type") {
            None | Some(Value::Null) => "",
            Some(Value::String(s)) => s.as_str(),
            _ => return Some(line.to_vec()),
        };
        let idx: Option<i64> = match obj.get("index") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_i64() {
                Some(n) => Some(n),
                None => return Some(line.to_vec()),
            },
        };
        let cb_type = match obj.get("content_block") {
            None | Some(Value::Null) => "",
            Some(Value::Object(cb)) => match cb.get("type") {
                None | Some(Value::Null) => "",
                Some(Value::String(s)) => s.as_str(),
                _ => return Some(line.to_vec()),
            },
            _ => return Some(line.to_vec()),
        };

        match typ {
            "content_block_start" => {
                let Some(idx) = idx else {
                    return Some(line.to_vec());
                };
                if cb_type == "thinking" || cb_type == "redacted_thinking" {
                    self.dropped.insert(idx);
                    self.stripped += 1;
                    return None;
                }
                let new_idx = self.next_new;
                self.renum.insert(idx, new_idx);
                self.next_new += 1;
                if new_idx == idx {
                    Some(line.to_vec())
                } else {
                    Some(rewrite_block_index(line, new_idx))
                }
            }
            "content_block_delta" | "content_block_stop" => {
                let Some(idx) = idx else {
                    return Some(line.to_vec());
                };
                if self.dropped.contains(&idx) {
                    return None;
                }
                if let Some(&new_idx) = self.renum.get(&idx) {
                    if new_idx != idx {
                        return Some(rewrite_block_index(line, new_idx));
                    }
                }
                Some(line.to_vec())
            }
            _ => Some(line.to_vec()),
        }
    }

    pub fn flush(&mut self) -> Vec<u8> {
        if self.sse {
            return self.pending.clone();
        }
        if self.buf.is_empty() {
            return Vec::new();
        }
        let mut obj = match parse_go_value(&self.buf) {
            Some(Value::Object(m)) => m,
            _ => return self.buf.clone(),
        };
        let Some(arr) = obj.get("content").and_then(|v| v.as_array()) else {
            return self.buf.clone();
        };
        let mut kept: Vec<Value> = Vec::with_capacity(arr.len());
        for b in arr {
            if let Some(m) = b.as_object() {
                let t = m.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if t == "thinking" || t == "redacted_thinking" {
                    self.stripped += 1;
                    continue;
                }
            }
            kept.push(b.clone());
        }
        if self.stripped == 0 {
            return self.buf.clone();
        }
        obj.insert("content".to_string(), Value::Array(kept));
        to_go_vec(&Value::Object(obj), true)
    }
}

pub fn rewrite_block_index(line: &[u8], new_idx: i64) -> Vec<u8> {
    let has_nl = line.ends_with(b"\n");
    let mut end = line.len();
    while end > 0 && (line[end - 1] == b'\r' || line[end - 1] == b'\n') {
        end -= 1;
    }
    let trimmed = &line[..end];
    if trimmed.len() < 5 {
        return line.to_vec();
    }
    let mut obj: Map<String, Value> = match parse_go_value(&trimmed[5..]) {
        Some(Value::Object(m)) => m,
        _ => return line.to_vec(),
    };
    obj.insert("index".to_string(), Value::from(new_idx));
    let nb = to_go_vec(&Value::Object(obj), true);
    let mut out = Vec::with_capacity(nb.len() + 8);
    out.extend_from_slice(b"data: ");
    out.extend_from_slice(&nb);
    if has_nl {
        out.push(b'\n');
    }
    out
}

pub(crate) fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

pub(crate) fn trim_space_bytes(mut b: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = b.split_first() {
        if first.is_ascii_whitespace() {
            b = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = b.split_last() {
        if last.is_ascii_whitespace() {
            b = rest;
        } else {
            break;
        }
    }
    b
}
