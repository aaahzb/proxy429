use std::collections::BTreeMap;
use std::sync::Arc;

use http::HeaderMap;
use serde_json::{json, Map, Value};

use p429_jsonutil::{obj_str, parse_go_value, to_go_vec, to_int64};
use p429_pipeline::{BufferSink, ByteSink, FlightTap, ResponseControl, SearchTriple};

use crate::dsml::{
    build_dsml_tool_call_item, dsml_recovery_enabled, DsmlCall, DsmlEvent, DsmlEventKind,
    DsmlScanner,
};
use crate::responses::{
    anthropic_search_evidence, anthropic_to_responses_object_opt, build_responses_usage_with_strip,
    citation_annotations, citations_from_search_result, count_search_source_urls,
    encode_search_envelope, encode_thinking_envelope, hold_search_query_echo_text,
    is_incomplete_max_output_tokens_map, map_stop_reason_to_status, merge_citations,
    strip_search_query_echo, web_search_call_item, WebCitation,
};
use crate::responses_tools::{
    canonical_json_value, canonicalize_tool_arguments, sanitize_tool_use_input_json,
    tool_call_item_from_registry, tool_call_item_id, ToolRegistry,
};
use crate::util::{go_status_text, parse_go_map_bytes};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Mode {
    Undecided = 0,
    SSE = 1,
    Buffered = 2,
}

pub const MODE_UNDECIDED: i32 = 0;
pub const MODE_SSE: i32 = 1;
pub const MODE_BUFFERED: i32 = 2;

impl PartialEq<i32> for Mode {
    fn eq(&self, other: &i32) -> bool {
        (*self as i32) == *other
    }
}
impl PartialEq<Mode> for i32 {
    fn eq(&self, other: &Mode) -> bool {
        *self == (*other as i32)
    }
}

pub fn resp_sse_event(event: &str, data: &Map<String, Value>) -> String {
    let b = to_go_vec(&Value::Object(data.clone()), true);
    format!(
        "event: {event}\ndata: {}\n\n",
        String::from_utf8(b).unwrap_or_default()
    )
}

pub fn resp_message_item(
    item_id: &str,
    status: &str,
    text: &str,
    annotations: Option<Vec<Value>>,
) -> Map<String, Value> {
    let annotations = annotations.unwrap_or_default();
    let mut content: Vec<Value> = Vec::new();
    if status != "in_progress" {
        content.push(json!({
            "type": "output_text",
            "text": text,
            "annotations": Value::Array(annotations),
        }));
    }
    json!({
        "id": item_id,
        "type": "message",
        "status": status,
        "role": "assistant",
        "content": Value::Array(content),
    })
    .as_object()
    .unwrap()
    .clone()
}

pub fn resp_reasoning_item(item_id: &str, text: &str, encrypted: &str) -> Map<String, Value> {
    let mut summary: Vec<Value> = Vec::new();
    if !text.is_empty() {
        summary.push(json!({"type": "summary_text", "text": text}));
    }
    let mut item = json!({
        "id": item_id,
        "type": "reasoning",
        "summary": Value::Array(summary),
    })
    .as_object()
    .unwrap()
    .clone();
    if !encrypted.is_empty() {
        item.insert(
            "encrypted_content".to_string(),
            Value::String(encrypted.to_string()),
        );
    }
    item
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum BlockKind {
    Text = 0,
    Thinking = 1,
    RedactedThinking = 2,
    ToolUse = 3,
    SearchUse = 4,
    InstantDone = 5,
    Dropped = 6,
}

impl PartialEq<i32> for BlockKind {
    fn eq(&self, other: &i32) -> bool {
        (*self as i32) == *other
    }
}
impl PartialEq<BlockKind> for i32 {
    fn eq(&self, other: &BlockKind) -> bool {
        *self == (*other as i32)
    }
}

#[derive(Clone, Debug)]
pub struct BlockState {
    pub kind: BlockKind,
    pub output_index: i64,
    pub item_id: String,
    pub call_id: String,
    pub name: String,
    pub accum: String,
    pub signature: String,
    pub start_input: String,
    pub search_blk: Option<Map<String, Value>>,
    pub held_text: bool,
    pub raw_text: String,
    pub dsml: Option<DsmlScanner>,
    pub text_started: bool,
}

impl Default for BlockState {
    fn default() -> Self {
        Self {
            kind: BlockKind::Text,
            output_index: 0,
            item_id: String::new(),
            call_id: String::new(),
            name: String::new(),
            accum: String::new(),
            signature: String::new(),
            start_input: String::new(),
            search_blk: None,
            held_text: false,
            raw_text: String::new(),
            dsml: None,
            text_started: false,
        }
    }
}

pub type EmitCallback = Arc<dyn Fn(String) + Send + Sync>;

struct PendingItemDone {
    output_index: i64,
    item: Map<String, Value>,
}

pub struct AnthToRespStream {
    emit_cb: Option<EmitCallback>,
    outbox: Vec<String>,
    pub model: String,
    pub reg: Option<ToolRegistry>,
    pub response_id: String,
    pub response_started: bool,
    pub completed: bool,
    pub terminal_emitted: bool,
    pub error_type: String,
    pub error_msg: String,
    pub last_error_detail: Option<crate::util::UpstreamErrorDetail>,
    pub created_at: i64,
    pub next_output_index: i64,
    pub blocks: BTreeMap<i64, BlockState>,
    pub items: Vec<Map<String, Value>>,
    pub usage: Map<String, Value>,
    pub stop_reason: String,
    pub triple: Option<SearchTriple>,
    pub last_search_use: Option<Map<String, Value>>,
    pub pending_citations: Vec<WebCitation>,
    pub strip_thinking: bool,
    pub stripped_thinking_any: bool,
    pub reasoning: Option<Map<String, Value>>,
    pub dsml_call_seq: i64,
    pub seq: i64,
    pub search_used: bool,
    pub search_sources: usize,
    pub max_output_tokens_echo: Option<i64>,
    pending_item_done: Option<PendingItemDone>,
}

impl Default for AnthToRespStream {
    fn default() -> Self {
        Self::new(None, "", None)
    }
}

impl AnthToRespStream {
    pub fn new(emit: Option<EmitCallback>, model: &str, reg: Option<ToolRegistry>) -> Self {
        Self {
            emit_cb: emit,
            outbox: Vec::new(),
            model: model.to_string(),
            reg,
            response_id: format!("resp_{}", crate::util::random_hex_token(12)),
            response_started: false,
            completed: false,
            terminal_emitted: false,
            error_type: String::new(),
            error_msg: String::new(),
            last_error_detail: None,
            created_at: crate::util::unix_secs_now(),
            next_output_index: 0,
            blocks: BTreeMap::new(),
            items: Vec::new(),
            usage: Map::new(),
            stop_reason: String::new(),
            triple: None,
            last_search_use: None,
            pending_citations: Vec::new(),
            strip_thinking: false,
            stripped_thinking_any: false,
            reasoning: None,
            dsml_call_seq: 0,
            seq: 0,
            search_used: false,
            search_sources: 0,
            max_output_tokens_echo: None,
            pending_item_done: None,
        }
    }

    pub fn with_emitter<F>(emit: F, model: &str, reg: Option<ToolRegistry>) -> Self
    where
        F: Fn(String) + Send + Sync + 'static,
    {
        Self::new(Some(Arc::new(emit)), model, reg)
    }

    pub fn take_outbox(&mut self) -> Vec<String> {
        std::mem::take(&mut self.outbox)
    }

    pub fn send(&mut self, ev: String) {
        if let Some(cb) = &self.emit_cb {
            cb(ev.clone());
        }
        self.outbox.push(ev);
    }

    pub fn event(&mut self, event: &str, data: &Map<String, Value>) -> String {
        let mut d = data.clone();
        d.insert("sequence_number".to_string(), Value::from(self.seq));
        self.seq += 1;
        resp_sse_event(event, &d)
    }

    pub fn output_item_added(&mut self, output_index: i64, item: &Map<String, Value>) -> String {
        let data = json!({
            "type": "response.output_item.added",
            "output_index": output_index,
            "item": Value::Object(item.clone()),
        });
        self.event("response.output_item.added", data.as_object().unwrap())
    }

    pub fn output_item_done(&mut self, output_index: i64, item: &Map<String, Value>) -> String {
        let data = json!({
            "type": "response.output_item.done",
            "output_index": output_index,
            "item": Value::Object(item.clone()),
        });
        self.event("response.output_item.done", data.as_object().unwrap())
    }

    fn stop_status(&self) -> &'static str {
        let (status, _) = map_stop_reason_to_status(&self.stop_reason);
        if status == "incomplete" {
            "incomplete"
        } else {
            "completed"
        }
    }

    /// Emits the deferred `response.output_item.done` event once the terminal stop reason is known
    /// so a truncated final item truthfully carries `status:"incomplete"` instead of `"completed"`.
    fn flush_pending_done(&mut self, status: &str) {
        let Some(mut pending) = self.pending_item_done.take() else {
            return;
        };
        if pending.item.contains_key("status") {
            pending
                .item
                .insert("status".to_string(), Value::String(status.to_string()));
        }
        if let Some(slot) = self.items.get_mut(pending.output_index as usize) {
            *slot = pending.item.clone();
        }
        let ev = self.output_item_done(pending.output_index, &pending.item);
        self.send(ev);
    }

    fn defer_item_done(&mut self, output_index: i64, item: Map<String, Value>) {
        self.flush_pending_done("completed");
        self.items.push(item.clone());
        self.pending_item_done = Some(PendingItemDone { output_index, item });
    }

    pub fn completed_item_events(
        &mut self,
        output_index: i64,
        item: &Map<String, Value>,
    ) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let item_id = obj_str(Some(item), "id").to_string();
        let mut added_item = item.clone();
        let mut done_item = item.clone();
        let item_type = obj_str(Some(item), "type").to_string();
        match item_type.as_str() {
            "message" => {
                added_item.insert(
                    "status".to_string(),
                    Value::String("in_progress".to_string()),
                );
                added_item.insert("content".to_string(), Value::Array(Vec::new()));
                out.push(self.output_item_added(output_index, &added_item));
                let filtered_parts: Vec<Value> = item
                    .get("content")
                    .and_then(|c| c.as_array())
                    .map(|parts| {
                        parts
                            .iter()
                            .filter(|p| obj_str(p.as_object(), "type") == "output_text")
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                for (ci, part) in filtered_parts.iter().enumerate() {
                    let text = obj_str(part.as_object(), "text");
                    let ci = ci as i64;
                    out.push(
                        self.event(
                            "response.content_part.added",
                            json!({
                                "type": "response.content_part.added",
                                "item_id": item_id,
                                "output_index": output_index,
                                "content_index": ci,
                                "part": {"type": "output_text", "text": "", "annotations": []},
                            })
                            .as_object()
                            .unwrap(),
                        ),
                    );
                    if !text.is_empty() {
                        out.push(
                            self.event(
                                "response.output_text.delta",
                                json!({
                                    "type": "response.output_text.delta",
                                    "item_id": item_id,
                                    "output_index": output_index,
                                    "content_index": ci,
                                    "delta": text,
                                })
                                .as_object()
                                .unwrap(),
                            ),
                        );
                    }
                    out.push(
                        self.event(
                            "response.output_text.done",
                            json!({
                                "type": "response.output_text.done",
                                "item_id": item_id,
                                "output_index": output_index,
                                "content_index": ci,
                                "text": text,
                            })
                            .as_object()
                            .unwrap(),
                        ),
                    );
                    out.push(
                        self.event(
                            "response.content_part.done",
                            json!({
                                "type": "response.content_part.done",
                                "item_id": item_id,
                                "output_index": output_index,
                                "content_index": ci,
                                "part": part.clone(),
                            })
                            .as_object()
                            .unwrap(),
                        ),
                    );
                }
                done_item.insert("content".to_string(), Value::Array(filtered_parts));
            }
            "reasoning" => {
                added_item.insert(
                    "status".to_string(),
                    Value::String("in_progress".to_string()),
                );
                added_item.insert("summary".to_string(), Value::Array(Vec::new()));
                out.push(self.output_item_added(output_index, &added_item));
                let filtered_summary: Vec<Value> = item
                    .get("summary")
                    .and_then(|s| s.as_array())
                    .map(|parts| {
                        parts
                            .iter()
                            .filter(|p| obj_str(p.as_object(), "type") == "summary_text")
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                for (si, part) in filtered_summary.iter().enumerate() {
                    let text = obj_str(part.as_object(), "text");
                    let si = si as i64;
                    out.push(
                        self.event(
                            "response.reasoning_summary_part.added",
                            json!({
                                "type": "response.reasoning_summary_part.added",
                                "item_id": item_id,
                                "output_index": output_index,
                                "summary_index": si,
                                "part": {"type": "summary_text", "text": ""},
                            })
                            .as_object()
                            .unwrap(),
                        ),
                    );
                    if !text.is_empty() {
                        out.push(
                            self.event(
                                "response.reasoning_summary_text.delta",
                                json!({
                                    "type": "response.reasoning_summary_text.delta",
                                    "item_id": item_id,
                                    "output_index": output_index,
                                    "summary_index": si,
                                    "delta": text,
                                })
                                .as_object()
                                .unwrap(),
                            ),
                        );
                    }
                    out.push(
                        self.event(
                            "response.reasoning_summary_text.done",
                            json!({
                                "type": "response.reasoning_summary_text.done",
                                "item_id": item_id,
                                "output_index": output_index,
                                "summary_index": si,
                                "text": text,
                            })
                            .as_object()
                            .unwrap(),
                        ),
                    );
                    out.push(
                        self.event(
                            "response.reasoning_summary_part.done",
                            json!({
                                "type": "response.reasoning_summary_part.done",
                                "item_id": item_id,
                                "output_index": output_index,
                                "summary_index": si,
                                "part": {"type": "summary_text", "text": text},
                            })
                            .as_object()
                            .unwrap(),
                        ),
                    );
                }
                done_item.insert("summary".to_string(), Value::Array(filtered_summary));
            }
            "function_call" | "custom_tool_call" => {
                added_item.insert(
                    "status".to_string(),
                    Value::String("in_progress".to_string()),
                );
                if item_type == "function_call" {
                    added_item.insert("arguments".to_string(), Value::String(String::new()));
                } else {
                    added_item.insert("input".to_string(), Value::String(String::new()));
                }
                out.push(self.output_item_added(output_index, &added_item));
                if item_type == "function_call" {
                    let args = obj_str(Some(item), "arguments");
                    if !args.is_empty() {
                        out.push(
                            self.event(
                                "response.function_call_arguments.delta",
                                json!({
                                    "type": "response.function_call_arguments.delta",
                                    "item_id": item_id,
                                    "output_index": output_index,
                                    "delta": args,
                                })
                                .as_object()
                                .unwrap(),
                            ),
                        );
                    }
                    out.push(
                        self.event(
                            "response.function_call_arguments.done",
                            json!({
                                "type": "response.function_call_arguments.done",
                                "item_id": item_id,
                                "output_index": output_index,
                                "arguments": args,
                            })
                            .as_object()
                            .unwrap(),
                        ),
                    );
                } else {
                    let input_str = obj_str(Some(item), "input");
                    out.push(
                        self.event(
                            "response.custom_tool_call_input.done",
                            json!({
                                "type": "response.custom_tool_call_input.done",
                                "item_id": item_id,
                                "output_index": output_index,
                                "input": input_str,
                            })
                            .as_object()
                            .unwrap(),
                        ),
                    );
                }
            }
            _ => {
                out.push(self.output_item_added(output_index, item));
            }
        }
        out.push(self.output_item_done(output_index, &done_item));
        out
    }

    pub fn response_skeleton(&self, status: &str) -> Map<String, Value> {
        let mut skeleton = json!({
            "id": self.response_id,
            "object": "response",
            "created_at": self.created_at,
            "status": status,
            "model": self.model,
            "output": [],
        })
        .as_object()
        .unwrap()
        .clone();
        if let Some(r) = &self.reasoning {
            skeleton.insert("reasoning".to_string(), Value::Object(r.clone()));
        }
        if let Some(v) = self.max_output_tokens_echo {
            skeleton.insert("max_output_tokens".to_string(), Value::from(v));
        }
        skeleton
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
                if !self.stop_reason.is_empty() && !self.terminal_emitted {
                    let item_status = self.stop_status();
                    self.flush_pending_done(item_status);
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
        self.response_id = crate::util::clean_response_id(id, msg);
        if let Some(u) = msg.and_then(|m| m.get("usage")).and_then(|v| v.as_object()) {
            for (k, v) in u {
                self.usage.insert(k.clone(), v.clone());
            }
        }
        if self.response_started {
            return;
        }
        self.response_started = true;
        let sk = self.response_skeleton("in_progress");
        let mut d1 = Map::new();
        d1.insert(
            "type".to_string(),
            Value::String("response.created".to_string()),
        );
        d1.insert("response".to_string(), Value::Object(sk.clone()));
        let s1 = self.event("response.created", &d1);
        self.send(s1);
        let mut d2 = Map::new();
        d2.insert(
            "type".to_string(),
            Value::String("response.in_progress".to_string()),
        );
        d2.insert("response".to_string(), Value::Object(sk));
        let s2 = self.event("response.in_progress", &d2);
        self.send(s2);
    }

    pub fn alloc_output_index(&mut self) -> i64 {
        let i = self.next_output_index;
        self.next_output_index += 1;
        i
    }

    pub fn emit_text_start(&mut self, bs: &mut BlockState) {
        if bs.text_started {
            return;
        }
        self.flush_pending_done("completed");
        if bs.output_index < 0 {
            bs.output_index = self.items.len() as i64;
        }
        if bs.item_id.is_empty() {
            bs.item_id = crate::util::clean_openai_hex_id(
                "msg_",
                &format!("{}:msg:{}", self.response_id, bs.output_index),
            );
        }
        bs.text_started = true;
        let s1 = self.output_item_added(
            bs.output_index,
            &resp_message_item(&bs.item_id, "in_progress", "", None),
        );
        self.send(s1);
        let s2 = self.event(
            "response.content_part.added",
            json!({
                "type": "response.content_part.added",
                "item_id": bs.item_id,
                "output_index": bs.output_index,
                "content_index": 0,
                "part": {"type": "output_text", "text": "", "annotations": []},
            })
            .as_object()
            .unwrap(),
        );
        self.send(s2);
    }

    pub fn emit_text_chunk(&mut self, bs: &mut BlockState, t: &str) {
        if t.is_empty() {
            return;
        }
        self.emit_text_start(bs);
        bs.accum.push_str(t);
        self.emit_text_delta(bs, t);
    }

    pub fn emit_text_delta(&mut self, bs: &mut BlockState, t: &str) {
        let s = self.event(
            "response.output_text.delta",
            json!({
                "type": "response.output_text.delta",
                "item_id": bs.item_id,
                "output_index": bs.output_index,
                "content_index": 0,
                "delta": t,
            })
            .as_object()
            .unwrap(),
        );
        self.send(s);
    }

    pub fn finish_text_item(&mut self, bs: &mut BlockState) {
        if !bs.text_started {
            return;
        }
        let s1 = self.event(
            "response.output_text.done",
            json!({
                "type": "response.output_text.done",
                "item_id": bs.item_id,
                "output_index": bs.output_index,
                "content_index": 0,
                "text": bs.accum,
            })
            .as_object()
            .unwrap(),
        );
        self.send(s1);
        let annotations = citation_annotations(&self.pending_citations, &bs.accum);
        self.pending_citations.clear();
        let s2 = self.event(
            "response.content_part.done",
            json!({
                "type": "response.content_part.done",
                "item_id": bs.item_id,
                "output_index": bs.output_index,
                "content_index": 0,
                "part": {
                    "type": "output_text",
                    "text": bs.accum,
                    "annotations": Value::Array(annotations.clone()),
                },
            })
            .as_object()
            .unwrap(),
        );
        self.send(s2);
        let item = resp_message_item(&bs.item_id, "completed", &bs.accum, Some(annotations));
        self.defer_item_done(bs.output_index, item);
        bs.text_started = false;
        bs.output_index = -1;
        bs.item_id.clear();
        bs.accum.clear();
    }

    pub fn consume_dsml(&mut self, bs: &mut BlockState, evs: Vec<DsmlEvent>) {
        for ev in evs {
            match ev.kind {
                DsmlEventKind::Text => self.emit_text_chunk(bs, &ev.text),
                DsmlEventKind::Call => {
                    self.finish_text_item(bs);
                    let idx = self.items.len() as i64;
                    bs.output_index = -1;
                    bs.item_id.clear();
                    self.emit_dsml_call(&ev.call, idx);
                }
            }
        }
    }

    fn is_tool_search_call(&self, chat_name: &str) -> bool {
        self.reg.as_ref().is_some_and(|r| {
            r.lookup(chat_name)
                .is_some_and(|spec| spec.kind == crate::responses_tools::ToolKind::ToolSearch)
        })
    }

    pub fn emit_dsml_call(&mut self, call: &DsmlCall, idx: i64) {
        if call.name.is_empty() {
            return;
        }
        self.flush_pending_done("completed");
        self.dsml_call_seq += 1;
        let tc = build_dsml_tool_call_item(
            self.reg.as_ref(),
            &self.response_id,
            self.dsml_call_seq,
            call,
        );
        let added = tool_call_item_from_registry(
            self.reg.as_ref(),
            &tc.item_id,
            "in_progress",
            &tc.call_id,
            &call.name,
            "",
        );
        let s1 = self.output_item_added(idx, &added);
        self.send(s1);
        if !self.is_tool_search_call(&call.name) {
            if self
                .reg
                .as_ref()
                .is_some_and(|r| r.is_custom_tool(&call.name))
            {
                let input_str = obj_str(Some(&tc.item), "input").to_string();
                let s2 = self.event(
                    "response.custom_tool_call_input.done",
                    json!({
                        "type": "response.custom_tool_call_input.done",
                        "item_id": tc.item_id,
                        "output_index": idx,
                        "input": input_str,
                    })
                    .as_object()
                    .unwrap(),
                );
                self.send(s2);
            } else {
                let s2 = self.event(
                    "response.function_call_arguments.delta",
                    json!({
                        "type": "response.function_call_arguments.delta",
                        "item_id": tc.item_id,
                        "output_index": idx,
                        "delta": tc.args,
                    })
                    .as_object()
                    .unwrap(),
                );
                self.send(s2);
                let s3 = self.event(
                    "response.function_call_arguments.done",
                    json!({
                        "type": "response.function_call_arguments.done",
                        "item_id": tc.item_id,
                        "output_index": idx,
                        "arguments": tc.args,
                    })
                    .as_object()
                    .unwrap(),
                );
                self.send(s3);
            }
        }
        self.defer_item_done(idx, tc.item);
    }

    pub fn handle_block_start(&mut self, index: i64, cb: Option<&Map<String, Value>>) {
        let Some(cb) = cb else { return };
        self.flush_pending_done("completed");
        let mut bs = BlockState {
            output_index: self.alloc_output_index(),
            ..Default::default()
        };
        let item_num = bs.output_index;
        match obj_str(Some(cb), "type") {
            "text" => {
                bs.kind = BlockKind::Text;
                bs.output_index = -1;
                bs.held_text = true;
                bs.raw_text = obj_str(Some(cb), "text").to_string();
                if dsml_recovery_enabled(self.reg.as_ref()) {
                    bs.dsml = Some(DsmlScanner::new());
                }
            }
            "thinking" | "redacted_thinking" => {
                if self.strip_thinking {
                    self.stripped_thinking_any = true;
                    bs.kind = BlockKind::Dropped;
                    self.next_output_index -= 1;
                    self.blocks.insert(index, bs);
                    return;
                }
                if obj_str(Some(cb), "type") == "thinking" {
                    bs.kind = BlockKind::Thinking;
                    bs.accum = obj_str(Some(cb), "thinking").to_string();
                    bs.signature = obj_str(Some(cb), "signature").to_string();
                } else {
                    bs.kind = BlockKind::RedactedThinking;
                    bs.signature = obj_str(Some(cb), "data").to_string();
                }
                bs.item_id = crate::util::clean_openai_hex_id(
                    "rs_",
                    &format!("{}:rs:{item_num}", self.response_id),
                );
                bs.output_index = self.items.len() as i64;
                let s1 = self.output_item_added(
                    bs.output_index,
                    json!({
                        "id": bs.item_id,
                        "type": "reasoning",
                        "status": "in_progress",
                        "summary": [],
                    })
                    .as_object()
                    .unwrap(),
                );
                self.send(s1);
                if bs.kind == BlockKind::Thinking {
                    let s2 = self.event(
                        "response.reasoning_summary_part.added",
                        json!({
                            "type": "response.reasoning_summary_part.added",
                            "item_id": bs.item_id,
                            "output_index": bs.output_index,
                            "summary_index": 0,
                            "part": {"type": "summary_text", "text": ""},
                        })
                        .as_object()
                        .unwrap(),
                    );
                    self.send(s2);
                }
            }
            "tool_use" => {
                bs.kind = BlockKind::ToolUse;
                bs.output_index = self.items.len() as i64;
                bs.call_id = crate::util::clean_call_id(
                    obj_str(Some(cb), "id"),
                    &format!("{}:call:{item_num}", self.response_id),
                );
                bs.name = obj_str(Some(cb), "name").to_string();
                bs.item_id = tool_call_item_id(self.reg.as_ref(), &bs.call_id, &bs.name);
                if let Some(inp) = cb.get("input").filter(|v| !v.is_null()) {
                    let b = canonical_json_value(inp);
                    if !b.is_empty() && b != "{}" {
                        bs.start_input = b;
                    }
                }
                let item = tool_call_item_from_registry(
                    self.reg.as_ref(),
                    &bs.item_id,
                    "in_progress",
                    &bs.call_id,
                    &bs.name,
                    "",
                );
                let s = self.output_item_added(bs.output_index, &item);
                self.send(s);
            }
            "server_tool_use" => {
                bs.kind = BlockKind::SearchUse;
                bs.search_blk = Some(cb.clone());
                if obj_str(Some(cb), "name") == "web_search" {
                    self.search_used = true;
                }
                if let Some(inp) = cb.get("input").filter(|v| !v.is_null()) {
                    let b = canonical_json_value(inp);
                    if !b.is_empty() && b != "{}" {
                        bs.start_input = b;
                    }
                }
            }
            "web_search_tool_result" => {
                bs.kind = BlockKind::InstantDone;
                self.search_used = true;
                self.search_sources += count_search_source_urls(cb);
                let paired_query = self
                    .last_search_use
                    .as_ref()
                    .and_then(|u| u.get("input"))
                    .and_then(|v| v.as_object())
                    .map(|i| obj_str(Some(i), "query").to_string())
                    .unwrap_or_default();
                if let Some(item) =
                    web_search_call_item(cb, &self.response_id, item_num, &paired_query)
                {
                    let ws_idx = self.items.len() as i64;
                    let s1 = self.output_item_added(ws_idx, &item);
                    self.send(s1);
                    let s2 = self.output_item_done(ws_idx, &item);
                    self.send(s2);
                    self.items.push(item);
                }
                let new_cits = citations_from_search_result(cb);
                self.pending_citations =
                    merge_citations(std::mem::take(&mut self.pending_citations), new_cits);
                if let Some(use_blk) = self.last_search_use.take() {
                    let enc =
                        encode_search_envelope(self.triple.as_ref(), Some(&use_blk), Some(cb));
                    if !enc.is_empty() {
                        let env_item = json!({
                            "id": crate::util::clean_openai_hex_id(
                                "rs_",
                                &format!("{}:env:{item_num}", self.response_id),
                            ),
                            "type": "reasoning",
                            "summary": [],
                            "encrypted_content": enc,
                        })
                        .as_object()
                        .unwrap()
                        .clone();
                        let env_idx = self.items.len() as i64;
                        let s1 = self.output_item_added(env_idx, &env_item);
                        self.send(s1);
                        let s2 = self.output_item_done(env_idx, &env_item);
                        self.send(s2);
                        self.items.push(env_item);
                    }
                }
            }
            _ => {
                bs.kind = BlockKind::InstantDone;
            }
        }
        self.blocks.insert(index, bs);
    }

    pub fn handle_block_delta(&mut self, index: i64, delta: Option<&Map<String, Value>>) {
        let Some(delta) = delta else { return };
        let Some(mut bs) = self.blocks.remove(&index) else {
            return;
        };
        self.handle_block_delta_inner(&mut bs, delta);
        self.blocks.insert(index, bs);
    }

    fn handle_block_delta_inner(&mut self, bs: &mut BlockState, delta: &Map<String, Value>) {
        if bs.kind == BlockKind::Dropped {
            return;
        }
        match obj_str(Some(delta), "type") {
            "text_delta" => {
                let t = obj_str(Some(delta), "text");
                if bs.held_text {
                    bs.raw_text.push_str(t);
                    if hold_search_query_echo_text(&bs.raw_text) {
                        return;
                    }
                    let rest = strip_search_query_echo(&bs.raw_text);
                    bs.raw_text.clear();
                    bs.held_text = false;
                    if bs.dsml.is_some() {
                        let evs = bs
                            .dsml
                            .as_mut()
                            .map(|sc| sc.feed(&rest))
                            .unwrap_or_default();
                        self.consume_dsml(bs, evs);
                    } else {
                        self.emit_text_chunk(bs, &rest);
                    }
                    return;
                }
                if !t.is_empty() {
                    if bs.dsml.is_some() {
                        let evs = bs.dsml.as_mut().map(|sc| sc.feed(t)).unwrap_or_default();
                        self.consume_dsml(bs, evs);
                    } else {
                        self.emit_text_chunk(bs, t);
                    }
                }
            }
            "thinking_delta" => {
                let t = obj_str(Some(delta), "thinking");
                bs.accum.push_str(t);
                if !t.is_empty() {
                    let s = self.event(
                        "response.reasoning_summary_text.delta",
                        json!({
                            "type": "response.reasoning_summary_text.delta",
                            "item_id": bs.item_id,
                            "output_index": bs.output_index,
                            "summary_index": 0,
                            "delta": t,
                        })
                        .as_object()
                        .unwrap(),
                    );
                    self.send(s);
                }
            }
            "signature_delta" => {
                bs.signature.push_str(obj_str(Some(delta), "signature"));
            }
            "input_json_delta" => {
                let t = obj_str(Some(delta), "partial_json");
                bs.accum.push_str(t);
                let is_custom = self
                    .reg
                    .as_ref()
                    .is_some_and(|r| r.is_custom_tool(&bs.name));
                if !t.is_empty()
                    && bs.kind == BlockKind::ToolUse
                    && bs.name != "Read"
                    && !is_custom
                    && !self.is_tool_search_call(&bs.name)
                {
                    let s = self.event(
                        "response.function_call_arguments.delta",
                        json!({
                            "type": "response.function_call_arguments.delta",
                            "item_id": bs.item_id,
                            "output_index": bs.output_index,
                            "delta": t,
                        })
                        .as_object()
                        .unwrap(),
                    );
                    self.send(s);
                }
            }
            _ => {}
        }
    }

    pub fn handle_block_stop(&mut self, index: i64) {
        let Some(mut bs) = self.blocks.remove(&index) else {
            return;
        };
        self.handle_block_stop_inner(&mut bs);
    }

    fn handle_block_stop_inner(&mut self, bs: &mut BlockState) {
        if bs.kind == BlockKind::Dropped {
            return;
        }
        self.flush_pending_done("completed");
        match bs.kind {
            BlockKind::Text => {
                if bs.held_text {
                    let rest = strip_search_query_echo(&bs.raw_text);
                    bs.raw_text.clear();
                    bs.held_text = false;
                    if bs.dsml.is_some() {
                        let evs = bs
                            .dsml
                            .as_mut()
                            .map(|sc| sc.feed(&rest))
                            .unwrap_or_default();
                        self.consume_dsml(bs, evs);
                    } else {
                        self.emit_text_chunk(bs, &rest);
                    }
                }
                if bs.dsml.is_some() {
                    let evs = bs.dsml.as_mut().map(|sc| sc.flush()).unwrap_or_default();
                    self.consume_dsml(bs, evs);
                }
                self.finish_text_item(bs);
            }
            BlockKind::Thinking | BlockKind::RedactedThinking => {
                if bs.kind == BlockKind::Thinking {
                    let s1 = self.event(
                        "response.reasoning_summary_text.done",
                        json!({
                            "type": "response.reasoning_summary_text.done",
                            "item_id": bs.item_id,
                            "output_index": bs.output_index,
                            "summary_index": 0,
                            "text": bs.accum,
                        })
                        .as_object()
                        .unwrap(),
                    );
                    self.send(s1);
                    let s2 = self.event(
                        "response.reasoning_summary_part.done",
                        json!({
                            "type": "response.reasoning_summary_part.done",
                            "item_id": bs.item_id,
                            "output_index": bs.output_index,
                            "summary_index": 0,
                            "part": {"type": "summary_text", "text": bs.accum},
                        })
                        .as_object()
                        .unwrap(),
                    );
                    self.send(s2);
                }
                let blk = if bs.kind == BlockKind::Thinking {
                    json!({"type": "thinking", "thinking": bs.accum, "signature": bs.signature})
                } else {
                    json!({"type": "redacted_thinking", "data": bs.signature})
                };
                let mut item = resp_reasoning_item(
                    &bs.item_id,
                    &bs.accum,
                    &encode_thinking_envelope(blk.as_object().unwrap()),
                );
                if bs.kind == BlockKind::Thinking {
                    item.insert(
                        "summary".to_string(),
                        json!([{"type": "summary_text", "text": bs.accum}]),
                    );
                }
                let s3 = self.output_item_done(bs.output_index, &item);
                self.send(s3);
                self.items.push(item);
            }
            BlockKind::SearchUse => {
                let mut raw = bs.accum.clone();
                if raw.is_empty() {
                    raw = bs.start_input.clone();
                }
                if !raw.is_empty() {
                    if let Some(inp) = parse_go_value(raw.as_bytes()) {
                        if let Some(blk) = bs.search_blk.as_mut() {
                            blk.insert("input".to_string(), inp);
                        }
                    }
                }
                let item_opt = bs.search_blk.as_ref().and_then(|blk| {
                    web_search_call_item(blk, &self.response_id, bs.output_index, "")
                });
                if let Some(item) = item_opt {
                    let ws_idx = self.items.len() as i64;
                    let s1 = self.output_item_added(ws_idx, &item);
                    self.send(s1);
                    let s2 = self.output_item_done(ws_idx, &item);
                    self.send(s2);
                    self.items.push(item);
                }
                self.last_search_use = bs.search_blk.clone();
            }
            BlockKind::ToolUse => {
                let mut args = bs.accum.clone();
                if args.is_empty() {
                    args = bs.start_input.clone();
                }
                if args.is_empty() {
                    args = "{}".to_string();
                } else if bs.name == "Read" {
                    args = sanitize_tool_use_input_json(&bs.name, &args);
                } else {
                    args = canonicalize_tool_arguments(&args);
                }
                let item = tool_call_item_from_registry(
                    self.reg.as_ref(),
                    &bs.item_id,
                    "completed",
                    &bs.call_id,
                    &bs.name,
                    &args,
                );
                if !self.is_tool_search_call(&bs.name) {
                    if self
                        .reg
                        .as_ref()
                        .is_some_and(|r| r.is_custom_tool(&bs.name))
                    {
                        let input_str = obj_str(Some(&item), "input").to_string();
                        let s = self.event(
                            "response.custom_tool_call_input.done",
                            json!({
                                "type": "response.custom_tool_call_input.done",
                                "item_id": bs.item_id,
                                "output_index": bs.output_index,
                                "input": input_str,
                            })
                            .as_object()
                            .unwrap(),
                        );
                        self.send(s);
                    } else {
                        let s = self.event(
                            "response.function_call_arguments.done",
                            json!({
                                "type": "response.function_call_arguments.done",
                                "item_id": bs.item_id,
                                "output_index": bs.output_index,
                                "arguments": args,
                            })
                            .as_object()
                            .unwrap(),
                        );
                        self.send(s);
                    }
                }
                self.defer_item_done(bs.output_index, item);
            }
            _ => {}
        }
    }

    fn has_visible_output_item(&self) -> bool {
        self.items
            .iter()
            .any(|it| obj_str(Some(it), "type") != "reasoning")
    }

    pub fn handle_message_stop(&mut self) {
        if self.completed || !self.response_started {
            return;
        }
        self.completed = true;
        let item_status = self.stop_status();
        self.flush_pending_done(item_status);
        if self.strip_thinking && self.stripped_thinking_any && !self.has_visible_output_item() {
            self.emit_minimal_text_item();
        }
        let final_resp = self.build_final_response();
        let event_name = match final_resp.get("status").and_then(|s| s.as_str()) {
            Some("incomplete") => "response.incomplete",
            _ => "response.completed",
        };
        let s = self.event(
            event_name,
            json!({"type": event_name, "response": Value::Object(final_resp)})
                .as_object()
                .unwrap(),
        );
        self.send(s);
        self.terminal_emitted = true;
    }

    /// Emits a minimal non-empty `" "` assistant message through the full native item lifecycle
    /// (`added` -> `content_part.added` -> `delta` -> `done` -> `content_part.done` -> `output_item.done`)
    /// and records it in `self.items` so `response.completed`/`response.incomplete` never contains an
    /// output item that the live SSE stream never announced.
    pub fn emit_minimal_text_item(&mut self) {
        let seed = format!("{}_min_text", self.response_id);
        let item_id = format!(
            "msg_{}",
            crate::util::deterministic_hex_suffix(seed.as_bytes())
        );
        let (final_status, _) = map_stop_reason_to_status(&self.stop_reason);
        let item_status = if final_status == "incomplete" {
            "incomplete"
        } else {
            "completed"
        };
        let output_index = self.items.len() as i64;
        let added_item = json!({
            "id": item_id,
            "type": "message",
            "status": "in_progress",
            "role": "assistant",
            "content": [],
        });
        let s1 = self.output_item_added(output_index, added_item.as_object().unwrap());
        self.send(s1);
        let s2 = self.event(
            "response.content_part.added",
            json!({
                "type": "response.content_part.added",
                "item_id": item_id,
                "output_index": output_index,
                "content_index": 0,
                "part": {"type": "output_text", "text": "", "annotations": []},
            })
            .as_object()
            .unwrap(),
        );
        self.send(s2);
        let s3 = self.event(
            "response.output_text.delta",
            json!({
                "type": "response.output_text.delta",
                "item_id": item_id,
                "output_index": output_index,
                "content_index": 0,
                "delta": " ",
            })
            .as_object()
            .unwrap(),
        );
        self.send(s3);
        let s4 = self.event(
            "response.output_text.done",
            json!({
                "type": "response.output_text.done",
                "item_id": item_id,
                "output_index": output_index,
                "content_index": 0,
                "text": " ",
            })
            .as_object()
            .unwrap(),
        );
        self.send(s4);
        let s5 = self.event(
            "response.content_part.done",
            json!({
                "type": "response.content_part.done",
                "item_id": item_id,
                "output_index": output_index,
                "content_index": 0,
                "part": {"type": "output_text", "text": " ", "annotations": []},
            })
            .as_object()
            .unwrap(),
        );
        self.send(s5);
        let item = json!({
            "id": item_id,
            "type": "message",
            "status": item_status,
            "role": "assistant",
            "content": [{"type": "output_text", "text": " ", "annotations": []}],
        })
        .as_object()
        .unwrap()
        .clone();
        let s6 = self.output_item_done(output_index, &item);
        self.send(s6);
        self.items.push(item);
    }

    pub fn handle_error(&mut self, data: &Map<String, Value>) {
        let already_terminal = self.terminal_emitted;
        let (typ, msg, code, raw_typ) = crate::util::inband_error_state_parts(data);
        self.error_type = typ.clone();
        self.error_msg = msg.clone();
        self.last_error_detail = crate::util::error_detail_from_map(data);
        self.completed = true;
        if already_terminal {
            return;
        }
        let item_status = self.stop_status();
        self.flush_pending_done(item_status);
        self.terminal_emitted = true;
        let mut resp = self.response_skeleton("failed");
        let code_val = crate::util::openai_response_failed_code(&code, &raw_typ, &typ);
        resp.insert(
            "error".to_string(),
            json!({"code": code_val, "message": msg}),
        );
        let s = self.event(
            "response.failed",
            json!({"type": "response.failed", "response": Value::Object(resp)})
                .as_object()
                .unwrap(),
        );
        self.send(s);
    }

    pub fn record_error_only(&mut self, data: &Map<String, Value>) {
        let (typ, msg, _, _) = crate::util::inband_error_state_parts(data);
        self.error_type = typ;
        self.error_msg = msg;
        self.last_error_detail = crate::util::error_detail_from_map(data);
        self.completed = true;
        self.pending_item_done = None;
    }

    pub fn empty_search(&self) -> bool {
        self.search_used && self.search_sources == 0
    }

    pub fn build_final_response(&self) -> Map<String, Value> {
        let (status, incomplete_reason) = map_stop_reason_to_status(&self.stop_reason);
        let mut output: Vec<Value> = self.items.iter().cloned().map(Value::Object).collect();
        if self.strip_thinking && self.stripped_thinking_any && !self.has_visible_output_item() {
            let seed = format!("{}_min_text", self.response_id);
            let item_status = if status == "incomplete" {
                "incomplete"
            } else {
                "completed"
            };
            output.push(json!({
                "id": format!("msg_{}", crate::util::deterministic_hex_suffix(seed.as_bytes())),
                "type": "message",
                "status": item_status,
                "role": "assistant",
                "content": [{"type": "output_text", "text": " ", "annotations": []}],
            }));
        }
        let mut result = json!({
            "id": self.response_id,
            "object": "response",
            "created_at": self.created_at,
            "status": status,
            "model": self.model,
            "output": Value::Array(output),
            "usage": Value::Object(build_responses_usage_with_strip(Some(&self.usage), self.strip_thinking)),
            "error": Value::Null,
        })
        .as_object()
        .unwrap()
        .clone();
        if let Some(r) = &self.reasoning {
            result.insert("reasoning".to_string(), Value::Object(r.clone()));
        }
        if !incomplete_reason.is_empty() {
            result.insert(
                "incomplete_details".to_string(),
                json!({"reason": incomplete_reason}),
            );
        }
        let omit_max_echo = status == "incomplete" && incomplete_reason == "max_output_tokens";
        if let Some(v) = self.max_output_tokens_echo.filter(|_| !omit_max_echo) {
            result.insert("max_output_tokens".to_string(), Value::from(v));
        }
        result
    }
}

pub struct TranslatingWriter {
    pub sink: BufferSink,
    pub client_stream: bool,
    pub model: String,
    pub reg: Option<ToolRegistry>,
    pub triple: Option<SearchTriple>,
    pub strip_thinking: bool,
    pub header: HeaderMap,
    pub status: u16,
    pub mode: Mode,
    pub buf: Vec<u8>,
    pub conv: AnthToRespStream,
    pub head_written: bool,
    pub pending_http_error: bool,
    pub down_tap: Option<Arc<dyn FlightTap>>,
    pub guard_text: String,
    pub guard_on_hit: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    pub ctrl: Option<Arc<ResponseControl>>,
    pub echo_max_output_tokens: Option<i64>,
    last_applied_triple: Option<(String, String, String)>,
    guard_applied_from_ctrl: bool,
}

impl TranslatingWriter {
    pub fn new(client_stream: bool, model: &str, reg: Option<ToolRegistry>) -> Self {
        Self {
            sink: BufferSink::default(),
            client_stream,
            model: model.to_string(),
            reg: reg.clone(),
            triple: None,
            strip_thinking: false,
            header: HeaderMap::new(),
            status: 0,
            mode: Mode::Undecided,
            buf: Vec::new(),
            conv: AnthToRespStream::new(None, model, reg),
            head_written: false,
            pending_http_error: false,
            down_tap: None,
            guard_text: String::new(),
            guard_on_hit: None,
            ctrl: None,
            echo_max_output_tokens: None,
            last_applied_triple: None,
            guard_applied_from_ctrl: false,
        }
    }

    pub fn set_ctrl(&mut self, ctrl: Arc<ResponseControl>) {
        self.ctrl = Some(ctrl);
        self.sync_from_ctrl();
    }

    pub fn set_down_tap(&mut self, tap: Arc<dyn FlightTap>) {
        self.down_tap = Some(tap);
    }

    pub fn set_conv_strip_thinking(&mut self, v: bool) {
        self.conv.strip_thinking = v;
    }

    pub fn set_strip_thinking(&mut self, v: bool) {
        self.strip_thinking = v;
        self.conv.strip_thinking = v;
    }

    pub fn set_search_triple(&mut self, url: &str, api: &str, model: &str) {
        let t = SearchTriple::new(url, model, api);
        self.triple = Some(t.clone());
        self.conv.triple = Some(t);
    }

    pub fn set_reasoning_echo(&mut self, reasoning: Option<Map<String, Value>>) {
        self.conv.reasoning = reasoning;
    }

    pub fn arm_search_guard(
        &mut self,
        fixed_text: &str,
        on_hit: impl Fn(usize) + Send + Sync + 'static,
    ) {
        self.arm_search_guard_arc(fixed_text, Arc::new(on_hit));
    }

    pub fn arm_search_guard_arc(
        &mut self,
        fixed_text: &str,
        on_hit: Arc<dyn Fn(usize) + Send + Sync>,
    ) {
        self.guard_text = fixed_text.to_string();
        self.guard_on_hit = Some(on_hit);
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
        if ctrl.supports_resp_hooks() {
            self.echo_max_output_tokens = ctrl.peek_max_output_tokens_echo();
            self.conv.max_output_tokens_echo = self.echo_max_output_tokens;
            // Never sync `ctrl.peek_reasoning_effort()` into `self.conv.reasoning`: route pins and
            // thinking-off fallbacks must not overwrite the client's original `reasoning` echo
            // (`echo_client_original` downstream-invisibility red line, see CLAUDE.md section 1).
            if let Some((url, api, model)) = ctrl.peek_triple() {
                let next_t = (url.clone(), api.clone(), model.clone());
                if self.last_applied_triple.as_ref() != Some(&next_t) {
                    self.set_search_triple(&url, &api, &model);
                    self.last_applied_triple = Some(next_t);
                }
            }
            if !self.guard_applied_from_ctrl {
                if let Some(g) = ctrl.peek_guard() {
                    self.arm_search_guard_arc(&g.fixed_text, g.on_hit);
                    self.guard_applied_from_ctrl = true;
                }
            }
        }
        if let Some(st) = ctrl.strip_thinking_override() {
            self.strip_thinking = st;
            self.conv.strip_thinking = st;
        }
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
        if self.mode == Mode::Undecided {
            let ct = self
                .header
                .get(http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_ascii_lowercase();
            self.mode = if self.status != 200 || !ct.contains("text/event-stream") {
                Mode::Buffered
            } else {
                Mode::SSE
            };
        }
        self.buf.extend_from_slice(p);
        if self.mode == Mode::Buffered {
            return;
        }
        for block in drain_complete_sse_blocks(&mut self.buf) {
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
                log::warn!("[Responses] failed to parse SSE data (event={event}): {e}");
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

    fn write_responses_error_to_sink(&mut self, status: u16, typ: &str, msg: &str) {
        self.sink.set_header("Content-Type", "application/json");
        ByteSink::write_head(&mut self.sink, status);
        let code = p429_pipeline::openai_http_error_code(typ)
            .map(|c| Value::String(c.to_string()))
            .unwrap_or(Value::Null);
        let body = to_go_vec(
            &json!({"error": {"code": code, "message": msg, "param": Value::Null, "type": typ}}),
            true,
        );
        let mut line = body;
        line.push(b'\n');
        self.write_client_bytes(&line);
        self.sink.flush();
    }

    pub fn finish(&mut self) {
        self.sync_from_ctrl();
        match self.mode {
            Mode::SSE => {
                for block in drain_remaining_sse_blocks(&mut self.buf) {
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
                    self.write_responses_error_to_sink(st, &typ, &msg);
                    return;
                }
                if self.client_stream {
                    if !self.conv.completed {
                        if self.head_written {
                            self.conv.handle_error(
                                json!({"error": {"type": "api_error", "message": "upstream stream interrupted"}})
                                    .as_object()
                                    .unwrap(),
                            );
                            self.drain_conv_outbox();
                        } else {
                            self.write_responses_error_to_sink(
                                502,
                                "api_error",
                                "upstream stream interrupted",
                            );
                        }
                    }
                    return;
                }
                if !self.conv.error_type.is_empty() {
                    let typ = self.conv.error_type.clone();
                    let mut msg = self.conv.error_msg.clone();
                    if msg.is_empty() {
                        msg = "Internal server error".to_string();
                    }
                    let st = crate::util::http_status_for_inband_error(
                        self.conv.last_error_detail.as_ref(),
                        &typ,
                        0,
                    );
                    self.write_responses_error_to_sink(st, &typ, &msg);
                    return;
                }
                if !self.conv.completed {
                    self.write_responses_error_to_sink(
                        502,
                        "api_error",
                        "upstream stream interrupted",
                    );
                    return;
                }
                let resp_obj = self.conv.build_final_response();
                let orig = to_go_vec(&Value::Object(resp_obj.clone()), true);
                let b = if self.conv.empty_search() {
                    self.guard_body(resp_obj, &orig)
                } else {
                    orig
                };
                self.write_dst_header(200, "application/json");
                self.write_client_bytes(&b);
            }
            Mode::Buffered => self.finish_buffered(),
            Mode::Undecided => {
                self.write_responses_error_to_sink(502, "api_error", "no upstream response");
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
            self.write_responses_error_to_sink(self.status, &typ, &msg);
            return;
        }
        let msg = match parse_go_map_bytes(&self.buf) {
            Ok(Some(m)) => m,
            Ok(None) | Err(_) => {
                self.write_responses_error_to_sink(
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
                self.write_responses_error_to_sink(st, &typ, &m);
                return;
            }
            self.write_responses_error_to_sink(
                502,
                "api_error",
                "upstream returned an invalid non-message response",
            );
            return;
        }
        let strip_thinking_any = self.strip_thinking || self.conv.strip_thinking;
        let mut resp_obj = anthropic_to_responses_object_opt(
            &msg,
            &self.model,
            self.reg.as_ref(),
            self.triple.as_ref(),
            strip_thinking_any,
        );
        resp_obj.insert("model".to_string(), Value::String(self.model.clone()));
        resp_obj.insert(
            "created_at".to_string(),
            Value::from(crate::util::unix_secs_now()),
        );
        if let Some(r) = &self.conv.reasoning {
            resp_obj.insert("reasoning".to_string(), Value::Object(r.clone()));
        }
        if !is_incomplete_max_output_tokens_map(&resp_obj) {
            if let Some(v) = self.echo_max_output_tokens {
                resp_obj.insert("max_output_tokens".to_string(), Value::from(v));
            }
        }
        if !self.client_stream {
            let orig = to_go_vec(&Value::Object(resp_obj.clone()), true);
            let (used, sources) = anthropic_search_evidence(&msg);
            let b = if used && sources == 0 {
                self.guard_body(resp_obj, &orig)
            } else {
                orig
            };
            self.write_dst_header(200, "application/json");
            self.write_client_bytes(&b);
            return;
        }
        let mut created = json!({
            "id": resp_obj.get("id").cloned().unwrap_or(Value::Null),
            "object": "response",
            "created_at": resp_obj.get("created_at").cloned().unwrap_or(Value::from(crate::util::unix_secs_now())),
            "status": "in_progress",
            "model": resp_obj.get("model").cloned().unwrap_or(Value::Null),
            "output": [],
        })
        .as_object()
        .unwrap()
        .clone();
        if let Some(r) = &self.conv.reasoning {
            created.insert("reasoning".to_string(), Value::Object(r.clone()));
        }
        if let Some(v) = self.echo_max_output_tokens {
            created.insert("max_output_tokens".to_string(), Value::from(v));
        }
        let ev_created = self.conv.event(
            "response.created",
            json!({"type": "response.created", "response": Value::Object(created.clone())})
                .as_object()
                .unwrap(),
        );
        self.emit_client_str(&ev_created);
        let ev_in_progress = self.conv.event(
            "response.in_progress",
            json!({"type": "response.in_progress", "response": Value::Object(created)})
                .as_object()
                .unwrap(),
        );
        self.emit_client_str(&ev_in_progress);
        let out_items = resp_obj
            .get("output")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for (i, it) in out_items.iter().enumerate() {
            let item = it.as_object().cloned().unwrap_or_default();
            for ev in self.conv.completed_item_events(i as i64, &item) {
                self.emit_client_str(&ev);
            }
        }
        let ev_completed = {
            let final_status = resp_obj
                .get("status")
                .and_then(|s| s.as_str())
                .unwrap_or("completed")
                .to_string();
            let event_name = match final_status.as_str() {
                "incomplete" => "response.incomplete",
                "completed" => "response.completed",
                _ => "response.failed",
            };
            self.conv.event(
                event_name,
                json!({"type": event_name, "response": Value::Object(resp_obj)})
                    .as_object()
                    .unwrap(),
            )
        };
        self.emit_client_str(&ev_completed);
    }

    pub fn guard_body(&mut self, mut resp: Map<String, Value>, orig: &[u8]) -> Vec<u8> {
        if self.guard_text.is_empty() {
            return orig.to_vec();
        }
        let orig_len = orig.len();
        let id_v = resp.get("id").cloned().unwrap_or(Value::Null);
        let id_str = match &id_v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        resp.insert(
            "output".to_string(),
            json!([{
                "id": format!("msg_{}", crate::util::deterministic_hex_suffix(format!("{id_str}_fixed_item_{orig_len}").as_bytes())),
                "type": "message",
                "status": "completed",
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": self.guard_text,
                    "annotations": [],
                }],
            }]),
        );
        resp.insert("status".to_string(), Value::String("completed".to_string()));
        resp.remove("incomplete_details");
        if let Some(cb) = &self.guard_on_hit {
            cb(orig_len);
        }
        to_go_vec(&Value::Object(resp), true)
    }
}

/// Splits a partially buffered SSE byte stream into complete blank-line-delimited event blocks.
/// Handles both LF (`\n\n`) and CRLF (`\r\n\r\n`) framing, including mixed line endings and chunks
/// split anywhere (partial trailing lines and unclosed trailing blocks stay in `buf` for the next
/// feed). Each returned block excludes the separating blank line and keeps per-line newlines.
pub(crate) fn drain_complete_sse_blocks(buf: &mut Vec<u8>) -> Vec<Vec<u8>> {
    let mut blocks = Vec::new();
    let mut line_start = 0usize;
    let mut block_start = 0usize;
    while let Some(rel) = buf[line_start..].iter().position(|&b| b == b'\n') {
        let line_end = line_start + rel + 1;
        let mut bare_end = line_end - 1;
        if bare_end > line_start && buf[bare_end - 1] == b'\r' {
            bare_end -= 1;
        }
        if buf[line_start..bare_end]
            .iter()
            .all(|b| b.is_ascii_whitespace())
        {
            if block_start < line_start {
                blocks.push(buf[block_start..line_start].to_vec());
            }
            block_start = line_end;
        }
        line_start = line_end;
    }
    if block_start > 0 {
        buf.drain(..block_start);
    }
    blocks
}

/// At EOF, emits any complete blocks plus a final non-empty trailing block missing its blank line.
pub(crate) fn drain_remaining_sse_blocks(buf: &mut Vec<u8>) -> Vec<Vec<u8>> {
    let mut blocks = drain_complete_sse_blocks(buf);
    let tail_non_empty = !crate::off2low::trim_space_bytes(buf).is_empty();
    if tail_non_empty {
        blocks.push(std::mem::take(buf));
    } else {
        buf.clear();
    }
    blocks
}

pub fn feed_sse_to_conv(conv: &mut AnthToRespStream, sse: &str) {
    for block in sse.split("\n\n") {
        let block = block.trim();
        if block.is_empty() {
            continue;
        }
        let mut event = String::new();
        let mut data_lines: Vec<&str> = Vec::new();
        for line in block.split('\n') {
            if let Some(rest) = line.strip_prefix("event:") {
                event = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("data:") {
                data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
            }
        }
        if let Some(Value::Object(data)) = parse_go_value(data_lines.join("\n").as_bytes()) {
            conv.handle_event(&event, &data);
        }
    }
}
