use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use p429_jsonutil::{
    compact_json, locate_top_fields, parse_go_value, set_top_level_json_value, to_go_vec,
};

use crate::responses::{
    effort_to_thinking_budget, reasoning_explicitly_disabled, uses_adaptive_thinking,
    UNCAPPED_MAX_TOKENS_TARGET,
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
/// and uncapped `budget_tokens` is set to the theoretical maximum (`max_tokens - 1`).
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
    let budget_ceiling_tokens = if uncap {
        max_tokens.max(UNCAPPED_MAX_TOKENS_TARGET)
    } else {
        max_tokens
    };
    let (thinking_json, output_config_json): (Vec<u8>, Option<Vec<u8>>) = if adaptive_shape {
        if !uncap && max_tokens > 0 && max_tokens < 2 * LOW_BUDGET_FLOOR {
            return (body.to_vec(), false, true);
        }
        (
            br#"{"type":"adaptive"}"#.to_vec(),
            Some(br#"{"effort":"low"}"#.to_vec()),
        )
    } else {
        let (b, ok) = if uncap {
            let b = budget_ceiling_tokens - 1;
            (b, b >= LOW_BUDGET_FLOOR)
        } else {
            low_thinking_budget(budget_ceiling_tokens)
        };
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
/// Strips upstream thinking blocks so a quiet `off -> low` upgrade stays invisible downstream.
///
/// Red-line invariants (do not regress to line-by-line `data:` dropping, see CLAUDE.md section 1):
/// - SSE mode processes whole blank-line-delimited event blocks: `event:` and `data:` lines are
///   always kept or dropped together (never an orphan `event:` line, and a bare `event:`-only block
///   is dropped whole), kept block indices are renumbered contiguously inside `data:` JSON, kept
///   multi-line `data:` runs are collapsed into one compact `data:` line, and already-clean
///   single-line blocks whose index is unchanged pass through byte-identical.
/// - If stripping removed every content block (`stripped > 0 && sse_kept_blocks == 0`), a minimal
///   `" "` text block is emitted before a genuine upstream terminal (`message_delta`/`message_stop`)
///   when no upstream error frame was seen; a stream that errored or ended at EOF without any
///   terminal never gets fabricated content. The non-stream JSON `content` array gets a
///   `{"type":"text","text":" "}` item so `content` is never
///   empty (an empty `content` would be rejected by upstream on the next conversation turn).
pub struct ThinkingStripper {
    pub sse: bool,
    pub pending: Vec<u8>,
    pub dropped: BTreeSet<i64>,
    pub renum: BTreeMap<i64, i64>,
    pub next_new: i64,
    pub buf: Vec<u8>,
    pub stripped: usize,
    sse_kept_blocks: usize,
    sse_synthetic_emitted: bool,
    sse_saw_terminal: bool,
    saw_error: bool,
}

fn synthetic_text_block_sse(crlf: bool) -> Vec<u8> {
    let s = b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\" \"}}\n\nevent: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n";
    if !crlf {
        return s.to_vec();
    }
    let mut out = Vec::with_capacity(s.len() + 32);
    for &b in s {
        if b == b'\n' {
            out.push(b'\r');
        }
        out.push(b);
    }
    out
}

impl ThinkingStripper {
    pub fn new(content_type: &str) -> Self {
        Self {
            sse: content_type
                .to_ascii_lowercase()
                .contains("text/event-stream"),
            pending: Vec::new(),
            dropped: BTreeSet::new(),
            renum: BTreeMap::new(),
            next_new: 0,
            buf: Vec::new(),
            stripped: 0,
            sse_kept_blocks: 0,
            sse_synthetic_emitted: false,
            sse_saw_terminal: false,
            saw_error: false,
        }
    }

    pub fn feed(&mut self, data: &[u8]) -> Vec<u8> {
        if !self.sse {
            self.buf.extend_from_slice(data);
            return Vec::new();
        }
        self.pending.extend_from_slice(data);
        let mut out = Vec::new();
        let mut block_start = 0usize;
        let mut offset = 0usize;
        while offset < self.pending.len() {
            let Some(rel_nl) = self.pending[offset..].iter().position(|&b| b == b'\n') else {
                break;
            };
            let line_end = offset + rel_nl + 1;
            let line = &self.pending[offset..line_end];
            let is_blank = line.iter().all(|b| b.is_ascii_whitespace());
            if is_blank {
                let block: Vec<u8> = self.pending[block_start..line_end].to_vec();
                out.extend_from_slice(&self.process_sse_block(&block));
                block_start = line_end;
            }
            offset = line_end;
        }
        if block_start > 0 {
            self.pending.drain(..block_start);
        }
        out
    }

    fn process_sse_block(&mut self, block: &[u8]) -> Vec<u8> {
        let mut first_data_start: Option<usize> = None;
        let mut last_data_end: usize = 0;
        let mut data_count: usize = 0;
        let mut has_event_line = false;
        let mut payload = Vec::new();
        let mut offset = 0usize;
        for line in block.split_inclusive(|&b| b == b'\n') {
            let raw = &line[..line.len() - if line.ends_with(b"\n") { 1 } else { 0 }];
            let raw = if raw.ends_with(b"\r") {
                &raw[..raw.len() - 1]
            } else {
                raw
            };
            if raw.starts_with(b"event:") {
                has_event_line = true;
                let ev = trim_space_bytes(&raw[6..]);
                if ev == b"error" || ev == b"response.failed" {
                    self.saw_error = true;
                }
            } else if raw.starts_with(b"data:") {
                if data_count > 0 {
                    payload.push(b'\n');
                }
                payload.extend_from_slice(trim_space_bytes(&raw[5..]));
                if first_data_start.is_none() {
                    first_data_start = Some(offset);
                }
                data_count += 1;
                last_data_end = offset + line.len();
            }
            offset += line.len();
        }
        let Some(ds) = first_data_start else {
            // Never emit an orphan `event:` line with no `data:` in the same event block.
            // Pure `:` comment blocks carry no `event:` field and pass through unchanged.
            if has_event_line {
                return Vec::new();
            }
            return block.to_vec();
        };
        let de = last_data_end;
        let crlf = block.windows(2).any(|w| w == b"\r\n");
        let payload_trim = trim_space_bytes(&payload);
        if payload_trim.is_empty()
            || payload_trim == b"[DONE]"
            || compact_json(payload_trim).is_err()
        {
            // An unparseable payload cannot be collapsed into a single `data:` line; keep the
            // original block bytes rather than emitting a line that is not a valid SSE field.
            return block.to_vec();
        }
        let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(payload_trim) else {
            return block.to_vec();
        };
        let typ = match obj.get("type") {
            None | Some(Value::Null) => "",
            Some(Value::String(s)) => s.as_str(),
            _ => {
                return emit_kept_data_block(block, ds, de, data_count, &obj, None, crlf);
            }
        };
        if typ == "error"
            || typ == "response.failed"
            || obj.get("error").is_some_and(|e| !e.is_null())
            || obj
                .get("response")
                .and_then(|r| r.get("error"))
                .is_some_and(|e| !e.is_null())
        {
            self.saw_error = true;
        }
        let idx: Option<i64> = match obj.get("index") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_i64() {
                Some(n) => Some(n),
                None => {
                    return emit_kept_data_block(block, ds, de, data_count, &obj, None, crlf);
                }
            },
        };

        match typ {
            "content_block_start" => {
                let Some(idx) = idx else {
                    self.sse_kept_blocks += 1;
                    return emit_kept_data_block(block, ds, de, data_count, &obj, None, crlf);
                };
                let cb_type = obj
                    .get("content_block")
                    .and_then(|cb| cb.as_object())
                    .and_then(|cb| cb.get("type"))
                    .and_then(|t| t.as_str())
                    .unwrap_or("");
                if cb_type == "thinking" || cb_type == "redacted_thinking" {
                    self.dropped.insert(idx);
                    self.stripped += 1;
                    return Vec::new();
                }
                self.sse_kept_blocks += 1;
                let new_idx = self.next_new;
                self.renum.insert(idx, new_idx);
                self.next_new += 1;
                emit_kept_data_block(block, ds, de, data_count, &obj, Some(new_idx), crlf)
            }
            "content_block_delta" | "content_block_stop" => {
                if let Some(idx) = idx {
                    if self.dropped.contains(&idx) {
                        return Vec::new();
                    }
                }
                let new_idx = idx.and_then(|i| self.renum.get(&i).copied());
                emit_kept_data_block(block, ds, de, data_count, &obj, new_idx, crlf)
            }
            "message_delta" | "message_stop" => {
                self.sse_saw_terminal = true;
                let kept = emit_kept_data_block(block, ds, de, data_count, &obj, None, crlf);
                if self.stripped > 0
                    && self.sse_kept_blocks == 0
                    && !self.sse_synthetic_emitted
                    && !self.saw_error
                {
                    self.sse_synthetic_emitted = true;
                    let mut out = synthetic_text_block_sse(crlf);
                    out.extend_from_slice(&kept);
                    return out;
                }
                kept
            }
            _ => emit_kept_data_block(block, ds, de, data_count, &obj, None, crlf),
        }
    }

    pub fn flush(&mut self) -> Vec<u8> {
        if self.sse {
            let tail = std::mem::take(&mut self.pending);
            let tail_crlf = tail.windows(2).any(|w| w == b"\r\n") || tail.ends_with(b"\r");
            let mut out = if tail.is_empty() {
                Vec::new()
            } else {
                self.process_sse_block(&tail)
            };
            if self.stripped > 0
                && self.sse_kept_blocks == 0
                && !self.sse_synthetic_emitted
                && self.sse_saw_terminal
                && !self.saw_error
            {
                self.sse_synthetic_emitted = true;
                out.extend_from_slice(&synthetic_text_block_sse(tail_crlf));
            }
            return out;
        }
        if self.buf.is_empty() {
            return Vec::new();
        }
        let mut obj = match parse_go_value(&self.buf) {
            Some(Value::Object(m)) => m,
            _ => return std::mem::take(&mut self.buf),
        };
        let Some(arr) = obj.get("content").and_then(|v| v.as_array()) else {
            return std::mem::take(&mut self.buf);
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
            return std::mem::take(&mut self.buf);
        }
        if kept.is_empty() {
            kept.push(serde_json::json!({"type": "text", "text": " "}));
        }
        obj.insert("content".to_string(), Value::Array(kept));
        to_go_vec(&Value::Object(obj), true)
    }
}

fn emit_kept_data_block(
    block: &[u8],
    ds: usize,
    de: usize,
    data_count: usize,
    obj: &Map<String, Value>,
    new_idx: Option<i64>,
    crlf: bool,
) -> Vec<u8> {
    let index_changed = match new_idx {
        Some(n) => obj.get("index").and_then(|v| v.as_i64()) != Some(n),
        None => false,
    };
    if data_count == 1 && !index_changed {
        return block.to_vec();
    }
    let mut m = obj.clone();
    if let Some(n) = new_idx {
        m.insert("index".to_string(), Value::from(n));
    }
    let compact = to_go_vec(&Value::Object(m), true);
    rewrite_block_data_raw(block, ds, de, &compact, crlf)
}

fn rewrite_block_data_raw(
    block: &[u8],
    ds: usize,
    de: usize,
    compact_json_bytes: &[u8],
    crlf: bool,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(ds + compact_json_bytes.len() + 8 + (block.len() - de));
    out.extend_from_slice(&block[..ds]);
    out.extend_from_slice(b"data: ");
    out.extend_from_slice(compact_json_bytes);
    if crlf {
        out.extend_from_slice(b"\r\n");
    } else {
        out.push(b'\n');
    }
    out.extend_from_slice(&block[de..]);
    out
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
