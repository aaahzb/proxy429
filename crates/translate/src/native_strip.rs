use std::collections::{BTreeMap, BTreeSet};

use p429_jsonutil::{parse_go_value, to_go_vec};
use serde_json::{json, Map, Value};

fn trim_space_bytes(mut b: &[u8]) -> &[u8] {
    while let Some(first) = b.first() {
        if first.is_ascii_whitespace() {
            b = &b[1..];
        } else {
            break;
        }
    }
    while let Some(last) = b.last() {
        if last.is_ascii_whitespace() {
            b = &b[..b.len() - 1];
        } else {
            break;
        }
    }
    b
}

fn obj_type_str<'a>(obj: &'a Map<String, Value>, key: &str) -> &'a str {
    obj.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn render_done_block(event_name: &str, has_event_line: bool, crlf: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if has_event_line && !event_name.is_empty() {
        out.extend_from_slice(b"event: ");
        out.extend_from_slice(event_name.as_bytes());
        out.extend_from_slice(if crlf { b"\r\n" } else { b"\n" });
    }
    out.extend_from_slice(b"data: [DONE]");
    out.extend_from_slice(if crlf { b"\r\n\r\n" } else { b"\n\n" });
    out
}

fn item_is_reasoning(item: &Value) -> bool {
    item.as_object()
        .map(|m| obj_type_str(m, "type") == "reasoning")
        .unwrap_or(false)
}

fn is_nonerror_final_status(status: &str) -> bool {
    matches!(status, "completed" | "incomplete")
}

fn item_status_for_terminal(terminal_status: &str) -> &'static str {
    if terminal_status == "incomplete" {
        "incomplete"
    } else {
        "completed"
    }
}

fn clean_usage_details_for_stripped(usage: &mut Map<String, Value>) {
    let has_real_reasoning_count = usage
        .get("output_tokens_details")
        .and_then(|d| d.as_object())
        .map(|d| {
            d.get("reasoning_tokens").is_some_and(|v| v.is_number())
                || d.get("thinking_tokens").is_some_and(|v| v.is_number())
        })
        .unwrap_or(false);
    if !has_real_reasoning_count {
        usage.remove("output_tokens_details");
    }
}

fn minimal_text_message_item(id_seed: &str, item_status: &str) -> Value {
    let id = crate::util::clean_openai_hex_id("msg_", id_seed);
    json!({
        "id": id,
        "type": "message",
        "status": item_status,
        "role": "assistant",
        "content": [{"type": "output_text", "text": " ", "annotations": []}],
    })
}

/// Strips `type == "reasoning"` items from a native Responses `output` array in-place (on a
/// `response` JSON object, or on an envelope carrying `response`). Returns the number of removed
/// reasoning items. Never touches `status`, `incomplete_details`, `error`, or token counts.
fn strip_reasoning_in_map(root: &mut Map<String, Value>, removed_units: &mut usize) -> usize {
    let target: &mut Map<String, Value> = if root.get("output").is_some() {
        root
    } else if let Some(Value::Object(r)) = root.get_mut("response") {
        r
    } else {
        return 0;
    };

    let mut removed = 0usize;
    let mut sorted_items: Vec<(i64, Value)> = Vec::new();
    if let Some(Value::Array(arr)) = target.get("output") {
        for (idx, item) in arr.iter().enumerate() {
            if item_is_reasoning(item) {
                removed += 1;
            } else {
                sorted_items.push((idx as i64, item.clone()));
            }
        }
    }

    let typ = obj_type_str(target, "type");
    let status = obj_type_str(target, "status");
    let has_error = target.get("error").is_some_and(|e| !e.is_null()) || typ == "error";
    let is_error_status = matches!(status, "failed" | "cancelled");

    if removed > 0 {
        *removed_units += removed;
        let mut filtered: Vec<Value> = sorted_items.into_iter().map(|(_, v)| v).collect();
        if filtered.is_empty() && !has_error && !is_error_status {
            let eff_status = if status.is_empty() {
                if typ == "response.incomplete" {
                    "incomplete"
                } else {
                    "completed"
                }
            } else {
                status
            };
            if is_nonerror_final_status(eff_status) {
                let item_status = item_status_for_terminal(eff_status);
                let seed = format!(
                    "{}_native_strip_min_text",
                    target.get("id").and_then(|v| v.as_str()).unwrap_or("resp")
                );
                filtered.push(minimal_text_message_item(&seed, item_status));
            }
        }
        target.insert("output".to_string(), Value::Array(filtered));
        if *removed_units > 0 {
            if let Some(Value::Object(u)) = target.get_mut("usage") {
                clean_usage_details_for_stripped(u);
            }
        }
    }
    removed
}

/// Non-stream native Responses JSON reasoning stripper (works on a `response` JSON object).
/// Passes input bytes through untouched when no `reasoning` item was removed. Preserves real
/// `status`, `incomplete_details`, `error`, and token `usage` counts; adds the minimal `" "` message
/// item only when reasoning was actually removed, nothing else remains in `output`, and the response
/// carries a genuine non-error terminal status (`completed`/`incomplete`).
pub fn strip_reasoning_in_responses_json(body: &[u8]) -> Vec<u8> {
    let Some(Value::Object(mut m)) = parse_go_value(body) else {
        return body.to_vec();
    };
    let mut removed_units = 0usize;
    let removed = strip_reasoning_in_map(&mut m, &mut removed_units);
    if removed == 0 {
        return body.to_vec();
    }
    to_go_vec(&Value::Object(m), true)
}

/// Stream-native Responses `reasoning` stripper for `responses-raw` (`convertOff2Low` and
/// `claudeSearchThinking` on the native protocol lane).
///
/// Red-line invariants (mirroring `CLAUDE.md`):
/// - Operates on whole blank-line-delimited SSE event blocks: `event:` and `data:` stay or go
///   together; blocks with `event:` and no `data:` are dropped; multi-line `data:` payloads are
///   parsed and re-emitted as one compact single-line `data:` line.
/// - Drops `response.reasoning*` events and `reasoning` output items (plus any orphan follow-up
///   events referencing dropped `output_index` or `item_id`). Renumbers kept `output_index` and
///   `sequence_number` contiguously and filters `response.output` inside terminal `data.response`.
/// - Never fakes success or error state: `status`, `incomplete_details`, `error`, and `usage` token
///   totals pass through truthfully; `output_tokens_details` is omitted on stripped frames only
///   when no real reasoning-token count was reported by upstream.
/// - Emits the minimal `" "` 6-step message lifecycle before a real non-error terminal event only
///   when reasoning was actually stripped and zero non-reasoning output items remain.
pub struct ResponsesReasoningStripper {
    pub sse: bool,
    pub stripped: usize,
    pending: Vec<u8>,
    json_buf: Vec<u8>,
    dropped_indices: BTreeSet<i64>,
    dropped_item_ids: BTreeSet<String>,
    removed_index_by_item_id: BTreeMap<String, i64>,
    index_renum: BTreeMap<i64, i64>,
    next_new_index: i64,
    kept_indices: BTreeSet<i64>,
    stripped_units: BTreeSet<String>,
    anon_reasoning_seq: usize,
    next_seq: i64,
    saw_sequence_number: bool,
    saw_error: bool,
    synthetic_emitted: bool,
}

impl ResponsesReasoningStripper {
    pub fn new(content_type: &str) -> Self {
        Self {
            sse: content_type
                .to_ascii_lowercase()
                .contains("text/event-stream"),
            stripped: 0,
            pending: Vec::new(),
            json_buf: Vec::new(),
            dropped_indices: BTreeSet::new(),
            dropped_item_ids: BTreeSet::new(),
            removed_index_by_item_id: BTreeMap::new(),
            index_renum: BTreeMap::new(),
            next_new_index: 0,
            kept_indices: BTreeSet::new(),
            stripped_units: BTreeSet::new(),
            anon_reasoning_seq: 0,
            next_seq: 0,
            saw_sequence_number: false,
            saw_error: false,
            synthetic_emitted: false,
        }
    }

    fn bump_stripped(&mut self, key: String) {
        self.stripped_units.insert(key);
        self.stripped = self.stripped_units.len();
    }

    fn unit_key(&mut self, oi: Option<i64>, iid: Option<&str>) -> String {
        if let Some(oi) = oi {
            return format!("oi:{oi}");
        }
        if let Some(iid) = iid.filter(|s| !s.is_empty()) {
            return format!("id:{iid}");
        }
        self.anon_reasoning_seq += 1;
        format!("anon:{}", self.anon_reasoning_seq)
    }

    fn mapped_new_index(&mut self, old_idx: i64) -> i64 {
        if let Some(n) = self.index_renum.get(&old_idx) {
            return *n;
        }
        let n = self.next_new_index;
        self.next_new_index += 1;
        self.index_renum.insert(old_idx, n);
        n
    }

    pub fn feed(&mut self, data: &[u8]) -> Vec<u8> {
        if !self.sse {
            self.json_buf.extend_from_slice(data);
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
            if line.iter().all(|b| b.is_ascii_whitespace()) {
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
        let crlf = block.windows(2).any(|w| w == b"\r\n");
        let mut event_name = String::new();
        let mut has_event_line = false;
        let mut data_parts: Vec<Vec<u8>> = Vec::new();
        let mut data_count = 0usize;
        for line in block.split_inclusive(|&b| b == b'\n') {
            let raw = &line[..line.len() - if line.ends_with(b"\n") { 1 } else { 0 }];
            let raw = if raw.ends_with(b"\r") {
                &raw[..raw.len() - 1]
            } else {
                raw
            };
            if raw.starts_with(b"event:") {
                has_event_line = true;
                event_name = String::from_utf8_lossy(trim_space_bytes(&raw[6..])).into_owned();
            } else if raw.starts_with(b"data:") {
                data_parts.push(trim_space_bytes(&raw[5..]).to_vec());
                data_count += 1;
            }
        }

        if data_count == 0 {
            if has_event_line {
                return Vec::new();
            }
            return block.to_vec();
        }

        let payload_nl = data_parts.join(&b"\n"[..]);
        let payload_joined = data_parts.concat();
        let nl_trim = trim_space_bytes(&payload_nl);
        let joined_trim = trim_space_bytes(&payload_joined);

        if data_count == 1 && (nl_trim.is_empty() || nl_trim == b"[DONE]") {
            if nl_trim == b"[DONE]" {
                return render_done_block(&event_name, has_event_line, crlf);
            }
            return block.to_vec();
        }

        let parsed_obj = serde_json::from_slice::<Value>(nl_trim)
            .ok()
            .filter(|v| v.is_object())
            .or_else(|| {
                serde_json::from_slice::<Value>(joined_trim)
                    .ok()
                    .filter(|v| v.is_object())
            });
        let Some(Value::Object(mut obj)) = parsed_obj else {
            if data_count == 1 {
                if joined_trim == b"[DONE]" {
                    return render_done_block(&event_name, has_event_line, crlf);
                }
                return block.to_vec();
            }
            // Never emit multi-line `data:` blocks; drop unparseable multi-data fragments rather
            // than risking malformed event framing.
            return Vec::new();
        };

        let mut typ = obj_type_str(&obj, "type").to_string();
        if typ.is_empty() {
            typ = event_name.clone();
        }

        if obj
            .get("sequence_number")
            .and_then(|v| v.as_i64())
            .is_some()
        {
            self.saw_sequence_number = true;
        }

        let is_error_ev = typ == "error"
            || typ == "response.failed"
            || event_name == "error"
            || obj.get("error").is_some_and(|e| !e.is_null());
        if is_error_ev {
            self.saw_error = true;
        }

        // Drop reasoning summary/text delta families and anything tied to dropped items.
        if typ.starts_with("response.reasoning") {
            let oi_val = obj.get("output_index").and_then(|v| v.as_i64());
            let iid_val = obj
                .get("item_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Some(oi) = oi_val {
                self.dropped_indices.insert(oi);
            }
            if let Some(ref iid) = iid_val {
                self.dropped_item_ids.insert(iid.clone());
                if let Some(oi) = self.removed_index_by_item_id.get(iid.as_str()).copied() {
                    self.dropped_indices.insert(oi);
                }
            }
            let key = self.unit_key(oi_val, iid_val.as_deref());
            self.bump_stripped(key);
            return Vec::new();
        }

        let obj_output_index = obj.get("output_index").and_then(|v| v.as_i64());
        let obj_item_id = obj
            .get("item_id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if let Some(oi) = obj_output_index {
            if self.dropped_indices.contains(&oi) {
                return Vec::new();
            }
        }
        if let Some(ref iid) = obj_item_id {
            if self.dropped_item_ids.contains(iid) {
                return Vec::new();
            }
        }

        let is_item_ev = matches!(
            typ.as_str(),
            "response.output_item.added"
                | "response.output_item.done"
                | "response.output_item.removed"
        );
        if is_item_ev {
            let item_type = obj
                .get("item")
                .and_then(|i| i.get("type"))
                .and_then(|t| t.as_str())
                .unwrap_or("");
            let item_id_in_obj = obj
                .get("item")
                .and_then(|i| i.get("id"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if item_type == "reasoning"
                || item_id_in_obj
                    .as_ref()
                    .is_some_and(|iid| self.dropped_item_ids.contains(iid))
            {
                if let Some(oi) = obj_output_index {
                    self.dropped_indices.insert(oi);
                }
                if let Some(ref iid) = item_id_in_obj {
                    self.dropped_item_ids.insert(iid.clone());
                    if let Some(oi) = obj_output_index {
                        self.removed_index_by_item_id.insert(iid.clone(), oi);
                    }
                }
                let key = self.unit_key(obj_output_index, item_id_in_obj.as_deref());
                self.bump_stripped(key);
                return Vec::new();
            }
            if let Some(oi) = obj_output_index {
                self.kept_indices.insert(oi);
            }
        }

        let has_response_obj = obj.get("response").and_then(|r| r.as_object()).is_some();
        let mut placeholder_to_prepend: Option<Vec<u8>> = None;

        if has_response_obj {
            if let Some(Value::Object(resp)) = obj.get_mut("response") {
                let r_status = obj_type_str(resp, "status").to_string();
                let r_err_nonnull = resp.get("error").is_some_and(|e| !e.is_null());
                if r_err_nonnull || matches!(r_status.as_str(), "failed" | "cancelled") {
                    self.saw_error = true;
                }
                let terminal_status = if r_status.is_empty() {
                    match typ.as_str() {
                        "response.completed" => "completed".to_string(),
                        "response.incomplete" => "incomplete".to_string(),
                        _ => String::new(),
                    }
                } else {
                    r_status
                };
                let is_terminal = matches!(
                    typ.as_str(),
                    "response.completed" | "response.incomplete" | "response.failed"
                );

                if resp.get("output").and_then(|o| o.as_array()).is_some() {
                    let mut surviving: Vec<(i64, Value)> = Vec::new();
                    let mut arr_removed = 0usize;
                    if let Some(Value::Array(arr)) = resp.get("output") {
                        for (pos, item) in arr.iter().enumerate() {
                            if item_is_reasoning(item) {
                                arr_removed += 1;
                                self.bump_stripped(format!("oi:{pos}"));
                                if let Some(iid) = item
                                    .get("id")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.is_empty())
                                {
                                    self.dropped_item_ids.insert(iid.to_string());
                                }
                            } else {
                                let new_oi = self.mapped_new_index(pos as i64);
                                surviving.push((new_oi, item.clone()));
                            }
                        }
                    }
                    surviving.sort_by_key(|(k, _)| *k);
                    let mut ordered_items: Vec<Value> =
                        surviving.iter().map(|(_, v)| v.clone()).collect();
                    let remaining_empty = ordered_items.is_empty() && self.kept_indices.is_empty();
                    let stripped_now = arr_removed > 0 || self.stripped > 0;

                    if is_terminal
                        && remaining_empty
                        && self.stripped > 0
                        && !self.saw_error
                        && !self.synthetic_emitted
                        && !typ.eq("response.failed")
                        && is_nonerror_final_status(&terminal_status)
                    {
                        self.synthetic_emitted = true;
                        let seed = format!(
                            "{}_native_strip_min_text",
                            resp.get("id").and_then(|v| v.as_str()).unwrap_or("resp")
                        );
                        let item_status = item_status_for_terminal(&terminal_status);
                        let msg_item = minimal_text_message_item(&seed, item_status);
                        ordered_items.push(msg_item.clone());
                        let lifecycle = self.build_placeholder_lifecycle(&msg_item, 0, crlf);
                        placeholder_to_prepend = Some(lifecycle);
                    }

                    resp.insert("output".to_string(), Value::Array(ordered_items));
                    if stripped_now {
                        if let Some(Value::Object(u)) = resp.get_mut("usage") {
                            clean_usage_details_for_stripped(u);
                        }
                    }
                } else if is_terminal
                    && self.stripped > 0
                    && self.kept_indices.is_empty()
                    && !self.saw_error
                    && !self.synthetic_emitted
                    && typ != "response.failed"
                    && is_nonerror_final_status(&terminal_status)
                {
                    self.synthetic_emitted = true;
                    let seed = format!(
                        "{}_native_strip_min_text",
                        resp.get("id").and_then(|v| v.as_str()).unwrap_or("resp")
                    );
                    let item_status = item_status_for_terminal(&terminal_status);
                    let msg_item = minimal_text_message_item(&seed, item_status);
                    let lifecycle = self.build_placeholder_lifecycle(&msg_item, 0, crlf);
                    resp.insert("output".to_string(), Value::Array(vec![msg_item]));
                    placeholder_to_prepend = Some(lifecycle);
                    if let Some(Value::Object(u)) = resp.get_mut("usage") {
                        clean_usage_details_for_stripped(u);
                    }
                }
            }
        }

        if let Some(oi) = obj_output_index {
            let mapped = self.mapped_new_index(oi);
            obj.insert("output_index".to_string(), Value::from(mapped));
        }

        let mut kept_block = self.render_sse_block(&mut obj, &event_name, has_event_line, crlf);

        if let Some(mut lifecycle) = placeholder_to_prepend {
            lifecycle.append(&mut kept_block);
            return lifecycle;
        }
        kept_block
    }

    fn next_seq_value(&mut self) -> Option<i64> {
        if self.saw_sequence_number {
            let s = self.next_seq;
            self.next_seq += 1;
            Some(s)
        } else {
            None
        }
    }

    fn render_sse_block(
        &mut self,
        obj: &mut Map<String, Value>,
        event_name: &str,
        has_event_line: bool,
        crlf: bool,
    ) -> Vec<u8> {
        if obj.get("sequence_number").is_some() {
            if let Some(seq) = self.next_seq_value() {
                obj.insert("sequence_number".to_string(), Value::from(seq));
            }
        }
        let ev_label = if !event_name.is_empty() {
            event_name.to_string()
        } else {
            obj_type_str(obj, "type").to_string()
        };
        let data_json = to_go_vec(&Value::Object(obj.clone()), true);
        let mut out = Vec::with_capacity(data_json.len() + ev_label.len() + 24);
        if has_event_line && !ev_label.is_empty() {
            out.extend_from_slice(b"event: ");
            out.extend_from_slice(ev_label.as_bytes());
            out.extend_from_slice(if crlf { b"\r\n" } else { b"\n" });
        }
        out.extend_from_slice(b"data: ");
        out.extend_from_slice(&data_json);
        out.extend_from_slice(if crlf { b"\r\n\r\n" } else { b"\n\n" });
        out
    }

    fn synthetic_event(
        &mut self,
        typ: &str,
        mut payload: Map<String, Value>,
        crlf: bool,
    ) -> Vec<u8> {
        payload.insert("type".to_string(), Value::String(typ.to_string()));
        if self.saw_sequence_number {
            let seq = self.next_seq;
            self.next_seq += 1;
            payload.insert("sequence_number".to_string(), Value::from(seq));
        }
        let data_json = to_go_vec(&Value::Object(payload), true);
        let mut out = Vec::with_capacity(data_json.len() + typ.len() + 24);
        out.extend_from_slice(b"event: ");
        out.extend_from_slice(typ.as_bytes());
        out.extend_from_slice(if crlf { b"\r\n" } else { b"\n" });
        out.extend_from_slice(b"data: ");
        out.extend_from_slice(&data_json);
        out.extend_from_slice(if crlf { b"\r\n\r\n" } else { b"\n\n" });
        out
    }

    fn build_placeholder_lifecycle(
        &mut self,
        item_done: &Value,
        output_index: i64,
        crlf: bool,
    ) -> Vec<u8> {
        let item_id = item_done
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let added_item = json!({
            "id": item_id,
            "type": "message",
            "status": "in_progress",
            "role": "assistant",
            "content": [],
        });
        let part_empty = json!({"type": "output_text", "text": "", "annotations": []});
        let part_full = json!({"type": "output_text", "text": " ", "annotations": []});
        let mut out = Vec::new();
        out.extend(
            self.synthetic_event(
                "response.output_item.added",
                json!({
                    "output_index": output_index,
                    "item": added_item,
                })
                .as_object()
                .unwrap()
                .clone(),
                crlf,
            ),
        );
        out.extend(
            self.synthetic_event(
                "response.content_part.added",
                json!({
                    "item_id": item_id,
                    "output_index": output_index,
                    "content_index": 0,
                    "part": part_empty,
                })
                .as_object()
                .unwrap()
                .clone(),
                crlf,
            ),
        );
        out.extend(
            self.synthetic_event(
                "response.output_text.delta",
                json!({
                    "item_id": item_id,
                    "output_index": output_index,
                    "content_index": 0,
                    "delta": " ",
                })
                .as_object()
                .unwrap()
                .clone(),
                crlf,
            ),
        );
        out.extend(
            self.synthetic_event(
                "response.output_text.done",
                json!({
                    "item_id": item_id,
                    "output_index": output_index,
                    "content_index": 0,
                    "text": " ",
                })
                .as_object()
                .unwrap()
                .clone(),
                crlf,
            ),
        );
        out.extend(
            self.synthetic_event(
                "response.content_part.done",
                json!({
                    "item_id": item_id,
                    "output_index": output_index,
                    "content_index": 0,
                    "part": part_full,
                })
                .as_object()
                .unwrap()
                .clone(),
                crlf,
            ),
        );
        out.extend(
            self.synthetic_event(
                "response.output_item.done",
                json!({
                    "output_index": output_index,
                    "item": item_done,
                })
                .as_object()
                .unwrap()
                .clone(),
                crlf,
            ),
        );
        out
    }

    pub fn flush(&mut self) -> Vec<u8> {
        if self.sse {
            let tail = std::mem::take(&mut self.pending);
            if tail.is_empty() {
                return Vec::new();
            }
            return self.process_sse_block(&tail);
        }
        if self.json_buf.is_empty() {
            return Vec::new();
        }
        let buf = std::mem::take(&mut self.json_buf);
        strip_reasoning_in_responses_json(&buf)
    }
}
