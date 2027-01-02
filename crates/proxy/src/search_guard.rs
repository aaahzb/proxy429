//! Empty-search guard predicate, fixed-text SSE synthesizer, and buffering writer
//! (`internal/proxy/search_guard.go`).

use http::{header::HeaderValue, HeaderMap};
use p429_jsonutil::{parse_go_value, to_go_json_vec};
use serde_json::{json, Map, Value};

pub const SEARCH_GUARD_FIXED_TEXT: &str = "No results were found for this search query. Retry with different or broader keywords; do not fabricate an answer from prior knowledge.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchGuardUsage {
    pub input: i64,
    pub cache_read: i64,
    pub cache_creation: i64,
    pub output: i64,
}

fn trim_ascii_ws(b: &[u8]) -> &[u8] {
    let mut s = 0;
    let mut e = b.len();
    while s < e && matches!(b[s], b' ' | b'\t' | b'\r' | b'\n') {
        s += 1;
    }
    while e > s && matches!(b[e - 1], b' ' | b'\t' | b'\r' | b'\n') {
        e -= 1;
    }
    &b[s..e]
}

pub fn only_empty_search_results(raw: &[u8]) -> bool {
    let mut seen = false;
    for line in raw.split(|&c| c == b'\n') {
        let line = trim_ascii_ws(line);
        if !line.starts_with(b"data:") {
            continue;
        }
        let payload = trim_ascii_ws(&line[5..]);
        if payload.is_empty() || payload == b"[DONE]" {
            continue;
        }
        let Some(ev_val) = parse_go_value(payload) else {
            return false;
        };
        let ev_obj = match &ev_val {
            Value::Object(m) => m,
            Value::Null => continue,
            _ => return false,
        };
        let ev_type = match ev_obj.get("type") {
            None | Some(Value::Null) => "",
            Some(Value::String(s)) => s.as_str(),
            Some(_) => return false,
        };
        if ev_type != "content_block_start" {
            continue;
        }
        let Some(cb) = ev_obj.get("content_block") else {
            continue;
        };
        let block_obj = match cb {
            Value::Null => continue,
            Value::Object(m) => m,
            _ => return false,
        };
        let block_type = match block_obj.get("type") {
            None | Some(Value::Null) => "",
            Some(Value::String(s)) => s.as_str(),
            Some(_) => return false,
        };
        if block_type != "web_search_tool_result" {
            continue;
        }
        seen = true;
        match block_obj.get("content") {
            Some(Value::Array(items)) if items.is_empty() => continue,
            _ => return false,
        }
    }
    seen
}

fn guard_message_id(id: u64) -> String {
    let h1 = id ^ 0x9E37_79B9_7F4A_7C15u64;
    let h2 = id.wrapping_mul(0xBF58_476D_1CE4_E5B9u64) ^ 0x94D0_49BB_1331_11EBu64;
    format!("msg_{h1:016x}{:08x}", h2 & 0xffff_ffff)
}

pub fn synthesize_search_guard_sse(id: u64, model: &str, usage: SearchGuardUsage) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut write_ev = |name: &str, payload: Value| {
        let data = to_go_json_vec(&payload);
        buf.extend_from_slice(format!("event: {name}\ndata: ").as_bytes());
        buf.extend_from_slice(&data);
        buf.extend_from_slice(b"\n\n");
    };
    write_ev(
        "message_start",
        json!({
            "type": "message_start",
            "message": {
                "id": guard_message_id(id),
                "type": "message",
                "role": "assistant",
                "model": model,
                "content": [],
                "stop_reason": Value::Null,
                "stop_sequence": Value::Null,
                "usage": {
                    "input_tokens": usage.input,
                    "cache_read_input_tokens": usage.cache_read,
                    "cache_creation_input_tokens": usage.cache_creation,
                    "output_tokens": 0,
                },
            }
        }),
    );
    write_ev(
        "content_block_start",
        json!({
            "type": "content_block_start",
            "index": 0,
            "content_block": { "type": "text", "text": "" },
        }),
    );
    write_ev(
        "content_block_delta",
        json!({
            "type": "content_block_delta",
            "index": 0,
            "delta": { "type": "text_delta", "text": SEARCH_GUARD_FIXED_TEXT },
        }),
    );
    write_ev(
        "content_block_stop",
        json!({ "type": "content_block_stop", "index": 0 }),
    );
    write_ev(
        "message_delta",
        json!({
            "type": "message_delta",
            "delta": { "stop_reason": "end_turn", "stop_sequence": Value::Null },
            "usage": { "output_tokens": usage.output },
        }),
    );
    write_ev("message_stop", json!({ "type": "message_stop" }));
    buf
}

pub fn content_blocks_only_empty_search_results<'a, I>(blocks: I) -> bool
where
    I: IntoIterator<Item = &'a Map<String, Value>>,
{
    let mut seen = false;
    for b in blocks {
        if b.get("type").and_then(|t| t.as_str()) != Some("web_search_tool_result") {
            continue;
        }
        seen = true;
        match b.get("content") {
            Some(Value::Array(items)) if items.is_empty() => continue,
            _ => return false,
        }
    }
    seen
}

/// True when a single SSE `data:` line starts a `web_search_tool_result` block whose `content` is
/// already present and is an exact empty array `[]` — the earliest point an empty search is known.
pub fn is_empty_search_result_start_line(line: &[u8]) -> bool {
    let line = trim_ascii_ws(line);
    let Some(payload) = line.strip_prefix(b"data:") else {
        return false;
    };
    let payload = trim_ascii_ws(payload);
    if !payload
        .windows(b"web_search_tool_result".len())
        .any(|w| w == b"web_search_tool_result")
    {
        return false;
    }
    let Some(ev) = parse_go_value(payload) else {
        return false;
    };
    let Some(ev_obj) = ev.as_object() else {
        return false;
    };
    if ev_obj.get("type").and_then(|t| t.as_str()) != Some("content_block_start") {
        return false;
    }
    let Some(cb) = ev_obj.get("content_block").and_then(|c| c.as_object()) else {
        return false;
    };
    if cb.get("type").and_then(|t| t.as_str()) != Some("web_search_tool_result") {
        return false;
    }
    matches!(cb.get("content"), Some(Value::Array(items)) if items.is_empty())
}

pub fn only_empty_search_message_json(raw: &[u8]) -> bool {
    let Some(v) = parse_go_value(raw) else {
        return false;
    };
    let Some(obj) = v.as_object() else {
        return false;
    };
    let Some(content) = obj.get("content").and_then(|c| c.as_array()) else {
        return false;
    };
    content_blocks_only_empty_search_results(content.iter().filter_map(|b| b.as_object()))
}

/// Synthesizes the fixed-text replacement JSON for an explicit user-enabled guard
/// (`noBullshitOnEmptyStandaloneSearch`). Per the documented `CLAUDE.md` narrow exemption for
/// this opt-in feature, replacement uses `stop_reason: "end_turn"` while `usage` always carries
/// the REAL upstream token counts accumulated at cut/completion time (never fabricated token
/// numbers to match the replacement text length; `output_tokens` may be smaller).
pub fn synthesize_search_guard_json(id: u64, model: &str, usage: SearchGuardUsage) -> Vec<u8> {
    to_go_json_vec(&json!({
        "id": guard_message_id(id),
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": [{ "type": "text", "text": SEARCH_GUARD_FIXED_TEXT }],
        "stop_reason": "end_turn",
        "stop_sequence": Value::Null,
        "usage": {
            "input_tokens": usage.input,
            "cache_read_input_tokens": usage.cache_read,
            "cache_creation_input_tokens": usage.cache_creation,
            "output_tokens": usage.output,
        },
    }))
}

pub struct SearchGuardWriter {
    pub headers: HeaderMap,
    pub status: u16,
    pub wrote_header: bool,
    pub headers_sent_initially: bool,
    pub sse: bool,
    pub force_replace: bool,
    pub stream_released: bool,
    pub upstream: Vec<u8>,
    pub downstream: Vec<u8>,
}

impl SearchGuardWriter {
    pub fn new(headers_sent: bool) -> Self {
        Self {
            headers: HeaderMap::new(),
            status: 200,
            wrote_header: headers_sent,
            headers_sent_initially: headers_sent,
            sse: true,
            force_replace: false,
            stream_released: false,
            upstream: Vec::new(),
            downstream: Vec::new(),
        }
    }

    pub fn write_head(&mut self, status: u16) {
        if self.wrote_header {
            return;
        }
        self.status = status;
        self.wrote_header = true;
    }

    pub fn write(&mut self, p: &[u8]) -> usize {
        if !self.wrote_header {
            self.write_head(200);
        }
        self.downstream.extend_from_slice(p);
        p.len()
    }

    pub fn observe_upstream(&mut self, p: &[u8]) {
        self.upstream.extend_from_slice(p);
    }

    pub fn finish(
        &self,
        id: u64,
        orig_model: &str,
        usage: SearchGuardUsage,
    ) -> (u16, bool, Vec<u8>, bool) {
        let replace = self.force_replace
            || if self.sse {
                only_empty_search_results(&self.upstream)
            } else {
                only_empty_search_message_json(&self.upstream)
            };
        let payload = if replace {
            if self.sse {
                synthesize_search_guard_sse(id, orig_model, usage)
            } else {
                synthesize_search_guard_json(id, orig_model, usage)
            }
        } else {
            self.downstream.clone()
        };
        (self.status, !self.headers_sent_initially, payload, replace)
    }

    /// Returns true once the upstream SSE stream has proven the guard predicate can NEVER
    /// replace this response (so buffered SSE bytes can be flushed to a streaming client and
    /// subsequent bytes streamed live without whole-stream holdback).
    ///
    /// Safe to release only when:
    /// - no complete `web_search_tool_result` `content_block_start` line in `upstream` has an
    ///   empty `content: []` array (empty searches stay buffered until early-cut/replacement), AND
    /// - either a `web_search_tool_result` started with non-empty/non-array content (so
    ///   `only_empty_search_results` is permanently false), or a client `tool_use` block started
    ///   before any search result (client tool calls end the assistant turn, so no search result
    ///   block can follow in this turn and `only_empty_search_results` stays `seen == false`).
    pub fn should_release_stream_now(&self) -> bool {
        if self.stream_released || self.force_replace || !self.sse {
            return false;
        }
        let Some(last_nl) = self.upstream.iter().rposition(|&c| c == b'\n') else {
            return false;
        };
        let complete = &self.upstream[..=last_nl];
        let mut decisive_search = false;
        let mut client_tool_call = false;
        for line in complete.split(|&c| c == b'\n') {
            let line = trim_ascii_ws(line);
            let Some(payload) = line.strip_prefix(b"data:") else {
                continue;
            };
            let payload = trim_ascii_ws(payload);
            if payload.is_empty() || payload == b"[DONE]" {
                continue;
            }
            let Some(Value::Object(ev)) = parse_go_value(payload) else {
                continue;
            };
            if ev.get("type").and_then(|t| t.as_str()) != Some("content_block_start") {
                continue;
            }
            let Some(cb) = ev.get("content_block").and_then(|c| c.as_object()) else {
                continue;
            };
            match cb.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                "web_search_tool_result" => {
                    if matches!(cb.get("content"), Some(Value::Array(items)) if items.is_empty()) {
                        return false;
                    }
                    decisive_search = true;
                }
                "tool_use" => {
                    client_tool_call = true;
                }
                _ => {}
            }
        }
        decisive_search || client_tool_call
    }

    pub fn output_headers(&self, replace: bool) -> HeaderMap {
        let mut h = self.headers.clone();
        if replace {
            h.remove(http::header::CONTENT_LENGTH);
        }
        h
    }

    pub fn buffered_upstream_len(&self) -> usize {
        self.upstream.len()
    }

    pub fn buffered_downstream_len(&self) -> usize {
        self.downstream.len()
    }

    pub fn set_header(&mut self, key: &str, value: &str) {
        if let (Ok(k), Ok(v)) = (
            http::HeaderName::from_bytes(key.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            self.headers.insert(k, v);
        }
    }

    pub fn del_header(&mut self, key: &str) {
        self.headers.remove(key);
    }
}
