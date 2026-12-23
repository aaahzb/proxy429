//! Empty-search guard predicate, fixed-text SSE synthesizer, and buffering writer
//! (`internal/proxy/search_guard.go`).

use http::{header::HeaderValue, HeaderMap};
use p429_jsonutil::{parse_go_value, to_go_json_vec};
use serde_json::{json, Value};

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
                "id": format!("msg_proxy429_search_guard_{id}"),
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

pub struct SearchGuardWriter {
    pub headers: HeaderMap,
    pub status: u16,
    pub wrote_header: bool,
    pub headers_sent_initially: bool,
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
        let replace = only_empty_search_results(&self.upstream);
        let payload = if replace {
            synthesize_search_guard_sse(id, orig_model, usage)
        } else {
            self.downstream.clone()
        };
        (self.status, !self.headers_sent_initially, payload, replace)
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
