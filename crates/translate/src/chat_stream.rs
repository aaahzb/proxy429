use std::collections::BTreeMap;
use std::sync::Arc;

use http::HeaderMap;
use serde_json::{json, Map, Value};

use p429_jsonutil::{obj_str, to_go_vec, to_int64};
use p429_pipeline::{BufferSink, ByteSink, FlightTap, ResponseControl};

use crate::responses::hold_search_query_echo_text;
use crate::responses::strip_search_query_echo;
use crate::responses_tools::canonical_json_value;
use crate::util::{go_status_text, parse_go_map_bytes};

pub const CHAT_COMPLETION_ID_PREFIX: &str = "chatcmpl-";

pub(crate) fn openai_chat_error_value(typ: &str, msg: &str) -> Value {
    json!({"error": {
        "code": p429_pipeline::openai_http_error_code(typ).map(|c| Value::String(c.to_string())).unwrap_or(Value::Null),
        "message": msg,
        "param": Value::Null,
        "type": typ,
    }})
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum ChatBlockKind {
    Text = 0,
    Thinking = 1,
    ToolUse = 2,
    Dropped = 3,
}

impl PartialEq<i32> for ChatBlockKind {
    fn eq(&self, other: &i32) -> bool {
        (*self as i32) == *other
    }
}
impl PartialEq<ChatBlockKind> for i32 {
    fn eq(&self, other: &ChatBlockKind) -> bool {
        *self == (*other as i32)
    }
}

#[derive(Clone, Debug)]
pub struct ChatBlockState {
    pub kind: ChatBlockKind,
    pub tool_index: i64,
    pub call_id: String,
    pub name: String,
    pub accum: String,
    pub start_input: String,
    pub sent_args: bool,
    pub held_text: bool,
}

impl Default for ChatBlockState {
    fn default() -> Self {
        Self {
            kind: ChatBlockKind::Text,
            tool_index: 0,
            call_id: String::new(),
            name: String::new(),
            accum: String::new(),
            start_input: String::new(),
            sent_args: false,
            held_text: false,
        }
    }
}

pub struct AnthToChatStream {
    emit_cb: Option<crate::responses_stream::EmitCallback>,
    outbox: Vec<String>,
    pub model: String,
    pub id: String,
    pub include_usage: bool,
    pub started: bool,
    pub completed: bool,
    pub terminal_emitted: bool,
    pub error_type: String,
    pub error_msg: String,
    pub last_error_detail: Option<crate::util::UpstreamErrorDetail>,
    pub blocks: BTreeMap<i64, ChatBlockState>,
    pub next_tool_index: i64,
    pub content: String,
    pub reasoning: String,
    pub tool_calls: Vec<Map<String, Value>>,
    pub usage: Map<String, Value>,
    pub stop_reason: String,
    pub strip_thinking: bool,
    pub stripped_thinking_any: bool,
    pub created_at: i64,
}

impl Default for AnthToChatStream {
    fn default() -> Self {
        Self::new(None, "", false)
    }
}

impl AnthToChatStream {
    pub fn new(
        emit: Option<crate::responses_stream::EmitCallback>,
        model: &str,
        include_usage: bool,
    ) -> Self {
        Self {
            emit_cb: emit,
            outbox: Vec::new(),
            model: model.to_string(),
            id: format!(
                "{CHAT_COMPLETION_ID_PREFIX}{}",
                crate::util::random_hex_token(12)
            ),
            include_usage,
            started: false,
            completed: false,
            terminal_emitted: false,
            error_type: String::new(),
            error_msg: String::new(),
            last_error_detail: None,
            blocks: BTreeMap::new(),
            next_tool_index: 0,
            content: String::new(),
            reasoning: String::new(),
            tool_calls: Vec::new(),
            usage: Map::new(),
            stop_reason: String::new(),
            strip_thinking: false,
            stripped_thinking_any: false,
            created_at: crate::util::unix_secs_now(),
        }
    }

    pub fn with_emitter<F>(emit: F, model: &str, include_usage: bool) -> Self
    where
        F: Fn(String) + Send + Sync + 'static,
    {
        Self::new(Some(Arc::new(emit)), model, include_usage)
    }

    pub fn take_outbox(&mut self) -> Vec<String> {
        std::mem::take(&mut self.outbox)
    }

    pub fn chunk(&self, delta: Map<String, Value>, finish: Value) -> Map<String, Value> {
        json!({
            "id": self.id,
            "object": "chat.completion.chunk",
            "created": self.created_at,
            "model": self.model,
            "choices": [{
                "index": 0,
                "delta": Value::Object(delta),
                "finish_reason": finish,
            }],
        })
        .as_object()
        .unwrap()
        .clone()
    }

    fn raw_send(&mut self, s: String) {
        if let Some(cb) = &self.emit_cb {
            cb(s.clone());
        }
        self.outbox.push(s);
    }

    pub fn send(&mut self, m: Map<String, Value>) {
        let b = to_go_vec(&Value::Object(m), true);
        let s = format!("data: {}\n\n", String::from_utf8_lossy(&b));
        self.raw_send(s);
    }

    pub fn send_done(&mut self) {
        self.raw_send("data: [DONE]\n\n".to_string());
    }

    pub fn handle_event(&mut self, event: &str, data: &Map<String, Value>) {
        let mut typ = obj_str(Some(data), "type").to_string();
        if typ.is_empty() {
            typ = event.to_string();
        }
        if crate::util::sse_error_block(event, data) {
            self.handle_error(data);
            return;
        }
        match typ.as_str() {
            "message_start" => {
                self.handle_message_start(data.get("message").and_then(|v| v.as_object()))
            }
            "content_block_start" => {
                let index = data.get("index").map(to_int64).unwrap_or(0);
                self.handle_block_start(
                    index,
                    data.get("content_block").and_then(|v| v.as_object()),
                );
            }
            "content_block_delta" => {
                let index = data.get("index").map(to_int64).unwrap_or(0);
                self.handle_block_delta(index, data.get("delta").and_then(|v| v.as_object()));
            }
            "content_block_stop" => {
                let index = data.get("index").map(to_int64).unwrap_or(0);
                self.handle_block_stop(index);
            }
            "message_delta" => {
                if let Some(d) = data.get("delta").and_then(|v| v.as_object()) {
                    let sr = obj_str(Some(d), "stop_reason");
                    if !sr.is_empty() {
                        self.stop_reason = sr.to_string();
                    }
                }
                if let Some(u) = data.get("usage").and_then(|v| v.as_object()) {
                    for (k, v) in u {
                        self.usage.insert(k.clone(), v.clone());
                    }
                }
            }
            "message_stop" => self.handle_message_stop(),
            "error" => self.handle_error(data),
            "ping" => {}
            _ => {}
        }
    }

    pub fn handle_message_start(&mut self, msg: Option<&Map<String, Value>>) {
        let id = obj_str(msg, "id");
        self.id = crate::util::clean_chat_completion_id(id, msg);
        if let Some(u) = msg.and_then(|m| m.get("usage")).and_then(|v| v.as_object()) {
            for (k, v) in u {
                self.usage.insert(k.clone(), v.clone());
            }
        }
        if self.started {
            return;
        }
        self.started = true;
        let delta = json!({"role": "assistant", "content": ""})
            .as_object()
            .unwrap()
            .clone();
        let ch = self.chunk(delta, Value::Null);
        self.send(ch);
    }

    pub fn handle_block_start(&mut self, index: i64, cb: Option<&Map<String, Value>>) {
        let Some(cb) = cb else { return };
        let mut bs = ChatBlockState::default();
        match obj_str(Some(cb), "type") {
            "text" => {
                bs.kind = ChatBlockKind::Text;
                bs.held_text = true;
                bs.accum = obj_str(Some(cb), "text").to_string();
            }
            "thinking" | "redacted_thinking" => {
                if self.strip_thinking {
                    self.stripped_thinking_any = true;
                    bs.kind = ChatBlockKind::Dropped;
                    self.blocks.insert(index, bs);
                    return;
                }
                bs.kind = ChatBlockKind::Thinking;
                if obj_str(Some(cb), "type") == "thinking" {
                    bs.accum = obj_str(Some(cb), "thinking").to_string();
                }
            }
            "tool_use" => {
                bs.kind = ChatBlockKind::ToolUse;
                let raw_call_id = obj_str(Some(cb), "id");
                bs.call_id =
                    crate::util::clean_call_id(raw_call_id, &format!("{}:tool:{index}", self.id));
                bs.name = obj_str(Some(cb), "name").to_string();
                bs.tool_index = self.next_tool_index;
                self.next_tool_index += 1;
                if let Some(inp) = cb.get("input").filter(|v| !v.is_null()) {
                    let b = canonical_json_value(inp);
                    if !b.is_empty() && b != "{}" {
                        bs.start_input = b;
                    }
                }
                let delta = json!({
                    "tool_calls": [{
                        "index": bs.tool_index,
                        "id": bs.call_id,
                        "type": "function",
                        "function": {"name": bs.name, "arguments": ""},
                    }],
                })
                .as_object()
                .unwrap()
                .clone();
                let ch = self.chunk(delta, Value::Null);
                self.send(ch);
            }
            _ => {
                bs.kind = ChatBlockKind::Dropped;
            }
        }
        self.blocks.insert(index, bs);
    }

    pub fn emit_text(&mut self, t: &str) {
        if t.is_empty() {
            return;
        }
        self.content.push_str(t);
        let delta = json!({"content": t}).as_object().unwrap().clone();
        let ch = self.chunk(delta, Value::Null);
        self.send(ch);
    }

    pub fn handle_block_delta(&mut self, index: i64, delta: Option<&Map<String, Value>>) {
        let Some(delta) = delta else { return };
        let Some(mut bs) = self.blocks.remove(&index) else {
            return;
        };
        self.handle_block_delta_inner(&mut bs, delta);
        self.blocks.insert(index, bs);
    }

    fn handle_block_delta_inner(&mut self, bs: &mut ChatBlockState, delta: &Map<String, Value>) {
        if bs.kind == ChatBlockKind::Dropped {
            return;
        }
        match obj_str(Some(delta), "type") {
            "text_delta" => {
                let t = obj_str(Some(delta), "text");
                bs.accum.push_str(t);
                if bs.held_text {
                    if hold_search_query_echo_text(&bs.accum) {
                        return;
                    }
                    let rest = strip_search_query_echo(&bs.accum);
                    bs.held_text = false;
                    self.emit_text(&rest);
                    return;
                }
                self.emit_text(t);
            }
            "thinking_delta" => {
                let t = obj_str(Some(delta), "thinking");
                bs.accum.push_str(t);
                if !t.is_empty() {
                    self.reasoning.push_str(t);
                    let delta_m = json!({"reasoning_content": t}).as_object().unwrap().clone();
                    let ch = self.chunk(delta_m, Value::Null);
                    self.send(ch);
                }
            }
            "input_json_delta" => {
                if bs.kind != ChatBlockKind::ToolUse {
                    return;
                }
                let t = obj_str(Some(delta), "partial_json");
                bs.accum.push_str(t);
                if !t.is_empty() {
                    bs.sent_args = true;
                    let delta_m = json!({
                        "tool_calls": [{
                            "index": bs.tool_index,
                            "function": {"arguments": t},
                        }],
                    })
                    .as_object()
                    .unwrap()
                    .clone();
                    let ch = self.chunk(delta_m, Value::Null);
                    self.send(ch);
                }
            }
            "signature_delta" => {}
            _ => {}
        }
    }

    pub fn handle_block_stop(&mut self, index: i64) {
        let Some(mut bs) = self.blocks.remove(&index) else {
            return;
        };
        match bs.kind {
            ChatBlockKind::Text => {
                if bs.held_text {
                    let rest = strip_search_query_echo(&bs.accum);
                    if !rest.trim().is_empty() {
                        self.emit_text(&rest);
                    }
                    bs.held_text = false;
                }
            }
            ChatBlockKind::Thinking => {}
            ChatBlockKind::ToolUse => {
                let mut args = bs.accum.clone();
                if args.is_empty() {
                    args = bs.start_input.clone();
                }
                if args.is_empty() {
                    args = "{}".to_string();
                }
                if !bs.sent_args {
                    let delta = json!({
                        "tool_calls": [{
                            "index": bs.tool_index,
                            "function": {"arguments": args},
                        }],
                    })
                    .as_object()
                    .unwrap()
                    .clone();
                    let ch = self.chunk(delta, Value::Null);
                    self.send(ch);
                }
                self.tool_calls.push(
                    json!({
                        "id": bs.call_id,
                        "type": "function",
                        "function": {"name": bs.name, "arguments": args},
                    })
                    .as_object()
                    .unwrap()
                    .clone(),
                );
            }
            ChatBlockKind::Dropped => {}
        }
    }

    pub fn handle_message_stop(&mut self) {
        if self.completed || !self.started {
            return;
        }
        self.completed = true;
        if self.strip_thinking
            && self.stripped_thinking_any
            && self.content.is_empty()
            && self.tool_calls.is_empty()
        {
            let d = json!({"content": " "}).as_object().unwrap().clone();
            self.send(self.chunk(d, Value::Null));
        }
        let ch = self.chunk(Map::new(), Value::String(self.finish_reason().to_string()));
        self.send(ch);
        if self.include_usage {
            let usage_obj = build_chat_usage_with_strip(Some(&self.usage), self.strip_thinking);
            let m = json!({
                "id": self.id,
                "object": "chat.completion.chunk",
                "created": self.created_at,
                "model": self.model,
                "choices": [],
                "usage": Value::Object(usage_obj),
            })
            .as_object()
            .unwrap()
            .clone();
            self.send(m);
        }
        self.send_done();
        self.terminal_emitted = true;
    }

    pub fn handle_error(&mut self, data: &Map<String, Value>) {
        let already_terminal = self.terminal_emitted;
        let (typ, msg, _, _) = crate::util::inband_error_state_parts(data);
        self.error_type = typ.clone();
        self.error_msg = msg.clone();
        self.last_error_detail = crate::util::error_detail_from_map(data);
        self.completed = true;
        if already_terminal {
            return;
        }
        self.terminal_emitted = true;
        let ev = openai_chat_error_value(&typ, &msg);
        if let Value::Object(m) = ev {
            self.send(m);
        }
    }

    pub fn record_error_only(&mut self, data: &Map<String, Value>) {
        let (typ, msg, _, _) = crate::util::inband_error_state_parts(data);
        self.error_type = typ;
        self.error_msg = msg;
        self.last_error_detail = crate::util::error_detail_from_map(data);
        self.completed = true;
    }

    pub fn finish_reason(&self) -> &'static str {
        match self.stop_reason.as_str() {
            "tool_use" => "tool_calls",
            "max_tokens" | "model_context_window_exceeded" => "length",
            "refusal" => "content_filter",
            _ => "stop",
        }
    }

    pub fn build_chat_completion(&self) -> Map<String, Value> {
        let mut msg = Map::new();
        msg.insert("role".to_string(), Value::String("assistant".to_string()));
        if self.strip_thinking
            && self.stripped_thinking_any
            && self.content.is_empty()
            && self.tool_calls.is_empty()
        {
            msg.insert("content".to_string(), Value::String(" ".to_string()));
        } else if !self.content.is_empty() {
            msg.insert("content".to_string(), Value::String(self.content.clone()));
        } else if !self.tool_calls.is_empty() {
            msg.insert("content".to_string(), Value::Null);
        } else {
            msg.insert("content".to_string(), Value::String(String::new()));
        }
        if !self.reasoning.is_empty() {
            msg.insert(
                "reasoning_content".to_string(),
                Value::String(self.reasoning.clone()),
            );
        }
        if !self.tool_calls.is_empty() {
            msg.insert(
                "tool_calls".to_string(),
                Value::Array(self.tool_calls.iter().cloned().map(Value::Object).collect()),
            );
        }
        let finish_reason = self.finish_reason();
        json!({
            "id": self.id,
            "object": "chat.completion",
            "created": self.created_at,
            "model": self.model,
            "choices": [{
                "index": 0,
                "message": Value::Object(msg),
                "finish_reason": finish_reason,
            }],
            "usage": Value::Object(build_chat_usage_with_strip(Some(&self.usage), self.strip_thinking)),
        })
        .as_object()
        .unwrap()
        .clone()
    }
}

pub fn build_chat_usage(usage: Option<&Map<String, Value>>) -> Map<String, Value> {
    build_chat_usage_with_strip(usage, false)
}

/// Builds Chat Completions usage with real upstream token totals. When thinking was stripped,
/// omit `completion_tokens_details` unless upstream reported a real thinking/reasoning count.
pub fn build_chat_usage_with_strip(
    usage: Option<&Map<String, Value>>,
    strip_thinking: bool,
) -> Map<String, Value> {
    let get_i = |k: &str| -> i64 { usage.and_then(|u| u.get(k)).map(to_int64).unwrap_or(0) };
    let fresh = get_i("input_tokens");
    let output = get_i("output_tokens");
    let cache_read = get_i("cache_read_input_tokens");
    let cache_creation = get_i("cache_creation_input_tokens");
    let prompt = fresh + cache_read + cache_creation;
    let mut prompt_details = Map::new();
    prompt_details.insert("cached_tokens".to_string(), Value::from(cache_read));
    if cache_creation > 0 {
        prompt_details.insert(
            "cache_write_tokens".to_string(),
            Value::from(cache_creation),
        );
    }
    let real_reasoning = usage
        .and_then(|u| u.get("output_tokens_details"))
        .and_then(|v| v.as_object())
        .and_then(|d| {
            d.get("thinking_tokens")
                .map(to_int64)
                .or_else(|| d.get("reasoning_tokens").map(to_int64))
        });
    let mut out = json!({
        "prompt_tokens": prompt,
        "completion_tokens": output,
        "total_tokens": prompt + output,
        "prompt_tokens_details": Value::Object(prompt_details),
    })
    .as_object()
    .unwrap()
    .clone();
    if !strip_thinking {
        let reasoning = real_reasoning.unwrap_or(0);
        out.insert(
            "completion_tokens_details".to_string(),
            json!({"reasoning_tokens": reasoning}),
        );
    } else if let Some(reasoning) = real_reasoning {
        out.insert(
            "completion_tokens_details".to_string(),
            json!({"reasoning_tokens": reasoning}),
        );
    }
    out
}

pub fn feed_anthropic_message(conv: &mut AnthToChatStream, msg: &Map<String, Value>) {
    conv.handle_event(
        "message_start",
        json!({"message": Value::Object(msg.clone())})
            .as_object()
            .unwrap(),
    );
    if let Some(arr) = msg.get("content").and_then(|v| v.as_array()) {
        for (i, b) in arr.iter().enumerate() {
            let Some(blk) = b.as_object() else { continue };
            let typ = obj_str(Some(blk), "type").to_string();
            let start_blk = if typ == "text" || typ == "thinking" {
                let mut sb = Map::new();
                sb.insert("type".to_string(), Value::String(typ.clone()));
                let sig = obj_str(Some(blk), "signature");
                if !sig.is_empty() && typ == "thinking" {
                    sb.insert("signature".to_string(), Value::String(sig.to_string()));
                }
                sb
            } else {
                blk.clone()
            };
            conv.handle_event(
                "content_block_start",
                json!({"index": i as i64, "content_block": Value::Object(start_blk)})
                    .as_object()
                    .unwrap(),
            );
            match typ.as_str() {
                "text" => {
                    let t = obj_str(Some(blk), "text");
                    if !t.is_empty() {
                        conv.handle_event(
                            "content_block_delta",
                            json!({"index": i as i64, "delta": {"type": "text_delta", "text": t}})
                                .as_object()
                                .unwrap(),
                        );
                    }
                }
                "thinking" => {
                    let t = obj_str(Some(blk), "thinking");
                    if !t.is_empty() {
                        conv.handle_event(
                            "content_block_delta",
                            json!({"index": i as i64, "delta": {"type": "thinking_delta", "thinking": t}})
                                .as_object()
                                .unwrap(),
                        );
                    }
                }
                _ => {}
            }
            conv.handle_event(
                "content_block_stop",
                json!({"index": i as i64}).as_object().unwrap(),
            );
        }
    }
    let mut md = Map::new();
    md.insert(
        "type".to_string(),
        Value::String("message_delta".to_string()),
    );
    let sr = obj_str(Some(msg), "stop_reason");
    if !sr.is_empty() {
        md.insert("delta".to_string(), json!({"stop_reason": sr}));
    }
    if let Some(u) = msg.get("usage").and_then(|v| v.as_object()) {
        md.insert("usage".to_string(), Value::Object(u.clone()));
    }
    conv.handle_event("message_delta", &md);
    conv.handle_event("message_stop", json!({}).as_object().unwrap());
}

pub struct ChatTranslatingWriter {
    pub sink: BufferSink,
    pub client_stream: bool,
    pub model: String,
    pub header: HeaderMap,
    pub status: u16,
    pub mode: crate::responses_stream::Mode,
    pub buf: Vec<u8>,
    pub conv: AnthToChatStream,
    pub head_written: bool,
    pub pending_http_error: bool,
    pub strip_thinking: bool,
    pub down_tap: Option<Arc<dyn FlightTap>>,
    pub ctrl: Option<Arc<ResponseControl>>,
}

impl ChatTranslatingWriter {
    pub fn new(client_stream: bool, include_usage: bool, model: &str) -> Self {
        Self {
            sink: BufferSink::default(),
            client_stream,
            model: model.to_string(),
            header: HeaderMap::new(),
            status: 0,
            mode: crate::responses_stream::Mode::Undecided,
            buf: Vec::new(),
            conv: AnthToChatStream::new(None, model, include_usage),
            head_written: false,
            pending_http_error: false,
            strip_thinking: false,
            down_tap: None,
            ctrl: None,
        }
    }

    pub fn set_strip_thinking(&mut self, v: bool) {
        self.strip_thinking = v;
        self.conv.strip_thinking = v;
    }

    pub fn set_conv_strip_thinking(&mut self, v: bool) {
        self.conv.strip_thinking = v;
    }

    pub fn set_ctrl(&mut self, ctrl: Arc<ResponseControl>) {
        self.ctrl = Some(ctrl);
        self.sync_from_ctrl();
    }

    pub fn sync_from_ctrl(&mut self) {
        let Some(ctrl) = self.ctrl.clone() else {
            return;
        };
        if ctrl.supports_down_tap() {
            if let Some(t) = ctrl.down_tap() {
                let same = self
                    .down_tap
                    .as_ref()
                    .is_some_and(|cur| Arc::ptr_eq(cur, &t));
                if !same {
                    self.set_down_tap(t);
                }
            }
        }
        if let Some(st) = ctrl.strip_thinking_override() {
            self.strip_thinking = st;
            self.conv.strip_thinking = st;
        }
    }

    pub fn set_down_tap(&mut self, tap: Arc<dyn FlightTap>) {
        self.down_tap = Some(tap);
    }

    pub fn set_status(&mut self, status: u16) {
        self.status = status;
    }

    pub fn headers_mut(&mut self) -> &mut HeaderMap {
        &mut self.header
    }

    pub fn sink(&self) -> &BufferSink {
        &self.sink
    }

    pub fn sink_mut(&mut self) -> &mut BufferSink {
        &mut self.sink
    }

    pub fn take_pending_bytes(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.sink.body)
    }

    pub fn down_tap_handle(&self) -> Option<Arc<dyn FlightTap>> {
        self.down_tap.clone()
    }

    pub fn write(&mut self, p: &[u8]) {
        self.write_inner(p);
    }

    pub fn write_bytes(&mut self, p: &[u8]) -> usize {
        self.write_inner(p);
        p.len()
    }

    fn write_inner(&mut self, p: &[u8]) {
        self.sync_from_ctrl();
        if self.status == 0 {
            self.status = 200;
        }
        if self.mode == crate::responses_stream::Mode::Undecided {
            let ct = self
                .header
                .get(http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_ascii_lowercase();
            self.mode = if self.status != 200 || !ct.contains("text/event-stream") {
                crate::responses_stream::Mode::Buffered
            } else {
                crate::responses_stream::Mode::SSE
            };
        }
        self.buf.extend_from_slice(p);
        if self.mode == crate::responses_stream::Mode::Buffered {
            return;
        }
        for block in crate::responses_stream::drain_complete_sse_blocks(&mut self.buf) {
            self.handle_sse_block(&block);
        }
    }

    pub fn handle_sse_block(&mut self, block: &[u8]) {
        let s = String::from_utf8_lossy(block);
        let mut event = String::new();
        let mut data_lines: Vec<String> = Vec::new();
        for line in s.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.starts_with(':') {
                continue;
            } else if let Some(rest) = line.strip_prefix("event:") {
                event = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("data:") {
                data_lines.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            }
        }
        if data_lines.is_empty() {
            return;
        }
        let joined = data_lines.join("\n");
        match parse_go_map_bytes(joined.as_bytes()) {
            Ok(opt) => {
                if self.pending_http_error {
                    return;
                }
                if self.client_stream && self.conv.terminal_emitted {
                    return;
                }
                let data = opt.unwrap_or_default();
                let is_err_block = crate::util::sse_error_block(&event, &data);
                if is_err_block && self.client_stream && !self.head_written {
                    self.conv.record_error_only(&data);
                    self.conv.take_outbox();
                    self.pending_http_error = true;
                    return;
                }
                self.conv.handle_event(&event, &data);
                self.drain_conv_outbox();
            }
            Err(e) => {
                log::warn!("[Chat] failed to parse SSE data (event={event}): {e}");
            }
        }
    }

    fn write_client_bytes(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if let Some(tap) = &self.down_tap {
            tap.append_content_down(data);
        }
        ByteSink::write(&mut self.sink, data);
    }

    pub fn write_dst_header(&mut self, status: u16, content_type: &str) {
        self.sink.set_header("Content-Type", content_type);
        if content_type.starts_with("text/event-stream") {
            self.sink.set_header("Cache-Control", "no-cache");
            self.sink.set_header("Connection", "keep-alive");
        }
        ByteSink::write_head(&mut self.sink, status);
    }

    fn emit_client_str(&mut self, ev: &str) {
        if !self.client_stream {
            return;
        }
        if !self.head_written {
            self.head_written = true;
            self.write_dst_header(200, "text/event-stream");
        }
        self.write_client_bytes(ev.as_bytes());
        self.sink.flush();
    }

    fn drain_conv_outbox(&mut self) {
        let evs = self.conv.take_outbox();
        for ev in evs {
            self.emit_client_str(&ev);
        }
    }

    fn write_chat_error_to_sink(&mut self, status: u16, typ: &str, msg: &str) {
        self.sink.set_header("Content-Type", "application/json");
        ByteSink::write_head(&mut self.sink, status);
        let body = to_go_vec(&openai_chat_error_value(typ, msg), true);
        let mut line = body;
        line.push(b'\n');
        self.write_client_bytes(&line);
        self.sink.flush();
    }

    pub fn finish(&mut self) {
        self.sync_from_ctrl();
        match self.mode {
            crate::responses_stream::Mode::SSE => {
                for block in crate::responses_stream::drain_remaining_sse_blocks(&mut self.buf) {
                    self.handle_sse_block(&block);
                }
                if self.pending_http_error {
                    let typ = if self.conv.error_type.is_empty() {
                        "api_error".to_string()
                    } else {
                        self.conv.error_type.clone()
                    };
                    let mut msg = self.conv.error_msg.clone();
                    if msg.is_empty() {
                        msg = "Internal server error".to_string();
                    }
                    let st = crate::util::http_status_for_inband_error(
                        self.conv.last_error_detail.as_ref(),
                        &typ,
                        0,
                    );
                    self.write_chat_error_to_sink(st, &typ, &msg);
                    return;
                }
                if !self.conv.completed {
                    if self.head_written {
                        self.conv.handle_error(
                            json!({"error": {"type": "api_error", "message": "upstream stream interrupted"}})
                                .as_object()
                                .unwrap(),
                        );
                        self.drain_conv_outbox();
                    } else {
                        self.write_chat_error_to_sink(
                            502,
                            "api_error",
                            "upstream stream interrupted",
                        );
                        return;
                    }
                }
                if !self.client_stream {
                    if !self.conv.error_type.is_empty() || !self.conv.completed {
                        let mut typ = self.conv.error_type.clone();
                        let mut msg = self.conv.error_msg.clone();
                        if typ.is_empty() {
                            typ = "api_error".to_string();
                            msg = "upstream stream interrupted".to_string();
                        }
                        let st = crate::util::http_status_for_inband_error(
                            self.conv.last_error_detail.as_ref(),
                            &typ,
                            0,
                        );
                        self.write_chat_error_to_sink(st, &typ, &msg);
                        return;
                    }
                    let b = to_go_vec(&Value::Object(self.conv.build_chat_completion()), true);
                    self.write_dst_header(200, "application/json");
                    self.write_client_bytes(&b);
                }
            }
            crate::responses_stream::Mode::Buffered => self.finish_buffered(),
            crate::responses_stream::Mode::Undecided => {
                self.write_chat_error_to_sink(502, "api_error", "no upstream response");
            }
        }
    }

    pub fn finish_buffered(&mut self) {
        if self.status != 200 {
            let mut typ = "api_error".to_string();
            let mut msg = String::from_utf8_lossy(&self.buf).trim().to_string();
            if let Some((t, m)) = crate::util::extract_upstream_error(&self.buf) {
                typ = t;
                if !m.is_empty() {
                    msg = m;
                }
            } else if let Ok(Some(body)) = parse_go_map_bytes(&self.buf) {
                if let Some(err_obj) = body.get("error").and_then(|v| v.as_object()) {
                    let t = obj_str(Some(err_obj), "type");
                    if !t.is_empty() {
                        typ = t.to_string();
                    }
                    let m = obj_str(Some(err_obj), "message");
                    if !m.is_empty() {
                        msg = m.to_string();
                    }
                }
            }
            if msg.is_empty() {
                msg = go_status_text(self.status).to_string();
            }
            self.write_chat_error_to_sink(self.status, &typ, &msg);
            return;
        }
        let msg = match parse_go_map_bytes(&self.buf) {
            Ok(Some(m)) => m,
            Ok(None) | Err(_) => {
                self.write_chat_error_to_sink(
                    502,
                    "api_error",
                    "upstream returned an invalid non-message response",
                );
                return;
            }
        };
        if msg.get("type").and_then(|v| v.as_str()) != Some("message") {
            if let Some(det) = crate::util::error_detail_from_map(&msg)
                .or_else(|| crate::util::extract_upstream_error_detail(&self.buf))
            {
                let typ = {
                    let t =
                        crate::util::anthropic_error_type_for_detail(&det.raw_type, &det.code, "");
                    if t.is_empty() {
                        "api_error".to_string()
                    } else {
                        t
                    }
                };
                let mut m = det.message.clone();
                if m.trim().is_empty() {
                    m = "upstream error".to_string();
                }
                let st = crate::util::http_status_for_inband_error(Some(&det), &typ, 0);
                self.write_chat_error_to_sink(st, &typ, &m);
                return;
            }
            self.write_chat_error_to_sink(
                502,
                "api_error",
                "upstream returned an invalid non-message response",
            );
            return;
        }
        self.conv.strip_thinking = self.strip_thinking || self.conv.strip_thinking;
        self.conv.strip_thinking = self.strip_thinking || self.conv.strip_thinking;
        feed_anthropic_message(&mut self.conv, &msg);
        self.conv.model = self.model.clone();
        self.drain_conv_outbox();
        if !self.client_stream {
            let b = to_go_vec(&Value::Object(self.conv.build_chat_completion()), true);
            self.write_dst_header(200, "application/json");
            self.write_client_bytes(&b);
        }
    }
}
