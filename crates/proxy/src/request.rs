//! Byte-preserving request body analysis and rewrites (`internal/proxy/request.go`).

use std::collections::HashMap;

use p429_config::{ClassifierSource, Config};
use p429_jsonutil::{
    compact_json, locate_top_fields, parse_go_value, set_top_level_json_value, to_go_vec, FieldSpan,
};
use p429_recorder::{FinishedStore, FlightRegistry, LiveStats, RecorderState};
use serde_json::Value;
use std::sync::atomic::Ordering;

pub const CLASSIFIER_SYSTEM_PREFIX: &str = "You are a security monitor";
pub const CODEX_GUARDIAN_SYSTEM_PREFIX: &str = "You are judging one planned coding-agent action.";
pub const CODEX_ASYNC_REVIEW_SYSTEM_PREFIX: &str =
    "You are acting as a first-step asynchronous security reviewer.";
pub const GROK_AUTO_MODE_SYSTEM_PREFIX: &str =
    "You review a command that a coding agent wants to run on its user's machine.";

pub const SEARCH_SUBAGENT_MARKER: &str = "Perform a web search for the query";
pub const COMPACTION_SIDE_CALL_SYSTEM: &str =
    "You are an intelligent assistant, tasked with summarizing the following conversation";
pub const COMPACTION_SIDE_CALL_CLOSE: &str = "</summarization_request>";
pub const TITLE_REFRESH_MARKER: &str =
    "<system-reminder>Generate a session title for the conversation above";
pub const TITLE_FIRST_PROMPT_SYSTEM: &str = "You are tasked with generating the session title.";
pub const TITLE_CONVERSATION_SYSTEM: &str =
    "Generate a session title for the conversation in <conversation>";

pub const COMPACTION_MARKERS: [&str; 5] = [
    "CRITICAL: Respond with TEXT ONLY",
    "Your task is to create a detailed summary of the conversation so far",
    "You are performing a CONTEXT CHECKPOINT COMPACTION",
    "Your task is to produce a faithful, concise summary of the conversation so far",
    "<summary_request>",
];

fn span_slice<'a>(body: &'a [u8], s: &FieldSpan) -> &'a [u8] {
    body.get(s.val_start..s.val_end).unwrap_or(&[])
}

/// Go strings.TrimSpace over byte-slice view (UTF-8 lossy equivalent for valid text; byte whitespace
/// plus common Unicode whitespace handled on decoded view where needed).
fn trim_go_bytes(b: &[u8]) -> &[u8] {
    let mut start = 0;
    let mut end = b.len();
    while start < end && matches!(b[start], b' ' | b'\t' | b'\n' | b'\r') {
        start += 1;
    }
    while end > start && matches!(b[end - 1], b' ' | b'\t' | b'\n' | b'\r') {
        end -= 1;
    }
    &b[start..end]
}

/// Decodes a JSON string token like Go json.Unmarshal into `string` (`null` yields Ok("")).
fn decode_go_json_string(raw: &[u8]) -> Option<String> {
    match parse_go_value(raw)? {
        Value::String(s) => Some(s),
        Value::Null => Some(String::new()),
        _ => None,
    }
}

fn find_key_span<'a>(spans: &'a [FieldSpan], name: &str) -> Option<&'a FieldSpan> {
    let mut found = None;
    for s in spans {
        if s.name == name {
            found = Some(s);
        }
    }
    if found.is_some() {
        return found;
    }
    for s in spans {
        if s.name.eq_ignore_ascii_case(name) {
            found = Some(s);
        }
    }
    found
}

fn struct_str_field(obj: &[u8], key: &str) -> Result<String, ()> {
    let spans = locate_top_fields(obj).ok_or(())?;
    let Some(s) = find_key_span(&spans, key) else {
        return Ok(String::new());
    };
    decode_go_json_string(span_slice(obj, s)).ok_or(())
}

fn struct_i64_field(obj: &[u8], key: &str) -> Result<i64, ()> {
    let spans = locate_top_fields(obj).ok_or(())?;
    let Some(s) = find_key_span(&spans, key) else {
        return Ok(0);
    };
    let raw = span_slice(obj, s);
    let t = trim_go_bytes(raw);
    if t == b"null" {
        return Ok(0);
    }
    let text = std::str::from_utf8(t).map_err(|_| ())?;
    text.parse::<i64>().map_err(|_| ())
}

pub fn classifier_system_matches(body: &[u8], spans: &[FieldSpan], prefix: &str) -> bool {
    for s in spans {
        if s.name != "system" {
            continue;
        }
        let sys_raw = span_slice(body, s);
        if let Some(v) = parse_go_value(sys_raw) {
            match v {
                Value::String(str_s) => return str_s.starts_with(prefix),
                Value::Null => return prefix.is_empty(),
                Value::Array(arr) => {
                    for item in &arr {
                        if let Some(m) = item.as_object() {
                            let t = m.get("text").and_then(|x| x.as_str()).unwrap_or("");
                            if t.starts_with(prefix) {
                                return true;
                            }
                        } else if !item.is_null() {
                            // Non-object element in []map[string]interface{} unmarshal fails.
                            return false;
                        }
                    }
                    return false;
                }
                _ => return false,
            }
        }
        return false;
    }
    false
}

fn field_delete_range(body: &[u8], f: &FieldSpan) -> (usize, usize) {
    let start = f.key_start;
    let end = f.val_end;
    if end < body.len() && body[end] == b',' {
        return (start, end + 1);
    }
    let mut i = start as isize - 1;
    while i >= 0 && matches!(body[i as usize], b' ' | b'\t' | b'\n' | b'\r') {
        i -= 1;
    }
    if i >= 0 && body[i as usize] == b',' {
        return (i as usize, end);
    }
    (start, end)
}

fn last_close_brace(body: &[u8]) -> Option<usize> {
    for i in (0..body.len()).rev() {
        if body[i] == b'}' {
            return Some(i);
        }
        if !matches!(body[i], b' ' | b'\t' | b'\n' | b'\r') {
            return None;
        }
    }
    None
}

pub fn apply_classifier_edits(body: &[u8], spans: &[FieldSpan]) -> Vec<u8> {
    let mut have: HashMap<&str, &FieldSpan> = HashMap::new();
    for s in spans {
        match s.name.as_str() {
            "thinking" | "reasoning_effort" | "reasoning" => {
                have.insert(s.name.as_str(), s);
            }
            _ => {}
        }
    }

    let mut edits: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    if let Some(r) = have.get("reasoning") {
        let (ds, de) = field_delete_range(body, r);
        edits.push((ds, de, Vec::new()));
    }
    if let Some(t) = have.get("thinking") {
        edits.push((t.val_start, t.val_end, b"{\"type\":\"disabled\"}".to_vec()));
    }
    if let Some(re) = have.get("reasoning_effort") {
        edits.push((re.val_start, re.val_end, b"\"none\"".to_vec()));
    }

    let mut append_fields: Vec<u8> = Vec::new();
    if !have.contains_key("thinking") {
        append_fields.extend_from_slice(b"\"thinking\":{\"type\":\"disabled\"}");
    }
    if !have.contains_key("reasoning_effort") {
        if !append_fields.is_empty() {
            append_fields.push(b',');
        }
        append_fields.extend_from_slice(b"\"reasoning_effort\":\"none\"");
    }
    if !append_fields.is_empty() {
        let brace_off = body.iter().position(|&c| c == b'{');
        let close_off = last_close_brace(body);
        let (Some(bo), Some(co)) = (brace_off, close_off) else {
            return body.to_vec();
        };
        if co <= bo {
            return body.to_vec();
        }
        let empty = body[bo + 1..co]
            .iter()
            .all(|&c| matches!(c, b' ' | b'\t' | b'\n' | b'\r'));
        if empty {
            edits.push((bo + 1, bo + 1, append_fields));
        } else {
            let mut ins = Vec::with_capacity(append_fields.len() + 1);
            ins.push(b',');
            ins.extend_from_slice(&append_fields);
            edits.push((co, co, ins));
        }
    }

    if edits.is_empty() {
        return body.to_vec();
    }
    edits.sort_by_key(|e| e.0);
    let mut buf = Vec::with_capacity(body.len() + 64);
    let mut prev = 0usize;
    for (st, en, repl) in edits {
        if st < prev || en < st || en > body.len() {
            continue;
        }
        buf.extend_from_slice(&body[prev..st]);
        buf.extend_from_slice(&repl);
        prev = en;
    }
    buf.extend_from_slice(&body[prev.min(body.len())..]);
    buf
}

pub fn is_fast_request(body: &[u8]) -> bool {
    get_string_field(body, "speed") == "fast"
}

pub fn is_fast_request_req(body: &[u8], _req: &p429_pipeline::ProxyRequest) -> bool {
    is_fast_request(body)
}

pub fn remove_speed_field(body: &[u8]) -> Vec<u8> {
    let Some(spans) = locate_top_fields(body) else {
        return body.to_vec();
    };
    for (i, s) in spans.iter().enumerate() {
        if s.name == "speed" {
            return delete_field_span(body, &spans, i);
        }
    }
    body.to_vec()
}

pub fn delete_field_span(body: &[u8], spans: &[FieldSpan], idx: usize) -> Vec<u8> {
    if spans.is_empty() || idx >= spans.len() {
        return body.to_vec();
    }
    let s = &spans[idx];
    let mut start = s.key_start;
    let mut end = s.val_end;
    if idx == 0 {
        let mut j = end;
        while j < body.len() && matches!(body[j], b' ' | b'\t' | b'\r' | b'\n') {
            j += 1;
        }
        if j < body.len() && body[j] == b',' {
            end = j + 1;
        }
    } else {
        while start > 0 && matches!(body[start - 1], b' ' | b'\t' | b'\r' | b'\n') {
            start -= 1;
        }
        if start > 0 && body[start - 1] == b',' {
            start -= 1;
        }
    }
    let mut out = Vec::with_capacity(body.len().saturating_sub(end.saturating_sub(start)));
    out.extend_from_slice(&body[..start.min(body.len())]);
    out.extend_from_slice(&body[end.min(body.len())..]);
    out
}

pub fn get_string_field(body: &[u8], key: &str) -> String {
    let Some(spans) = locate_top_fields(body) else {
        return String::new();
    };
    for s in &spans {
        if s.name != key {
            continue;
        }
        return decode_go_json_string(span_slice(body, s)).unwrap_or_default();
    }
    String::new()
}

/// Go `getBoolField` (`request.go:220`): `null` unmarshals into `bool` without error -> `(false, true)`
/// (`Some(false)` in Rust); missing key or non-bool non-null -> `None`.
pub fn get_bool_field(body: &[u8], key: &str) -> Option<bool> {
    let spans = locate_top_fields(body)?;
    for s in &spans {
        if s.name != key {
            continue;
        }
        return match parse_go_value(span_slice(body, s)) {
            Some(Value::Bool(b)) => Some(b),
            Some(Value::Null) => Some(false),
            _ => None,
        };
    }
    None
}

pub fn force_stream_true(body: &[u8]) -> Vec<u8> {
    let Some(spans) = locate_top_fields(body) else {
        return body.to_vec();
    };
    for s in &spans {
        if s.name != "stream" {
            continue;
        }
        if trim_go_bytes(span_slice(body, s)) == b"true" {
            return body.to_vec();
        }
        let mut out = Vec::with_capacity(body.len() + 4);
        out.extend_from_slice(&body[..s.val_start.min(body.len())]);
        out.extend_from_slice(b"true");
        out.extend_from_slice(&body[s.val_end.min(body.len())..]);
        return out;
    }
    if body.last() != Some(&b'}') {
        return body.to_vec();
    }
    let sep: &[u8] = if spans.is_empty() { b"" } else { b"," };
    let mut out = Vec::with_capacity(body.len() + sep.len() + 14);
    out.extend_from_slice(&body[..body.len() - 1]);
    out.extend_from_slice(sep);
    out.extend_from_slice(b"\"stream\":true}");
    out
}

pub fn disable_thinking_in_body(body: &[u8]) -> Option<Vec<u8>> {
    let nb = set_top_level_json_value(body, "thinking", Some(b"{\"type\":\"disabled\"}"))?;
    set_top_level_json_value(&nb, "output_config", None)
}

pub fn detect_classifier(body: &[u8]) -> ClassifierSource {
    let has_cc = contains_subslice(body, CLASSIFIER_SYSTEM_PREFIX.as_bytes());
    let has_cg = contains_subslice(body, CODEX_GUARDIAN_SYSTEM_PREFIX.as_bytes());
    let has_ca = contains_subslice(body, CODEX_ASYNC_REVIEW_SYSTEM_PREFIX.as_bytes());
    let has_grok = contains_subslice(body, GROK_AUTO_MODE_SYSTEM_PREFIX.as_bytes());
    if !has_cc && !has_cg && !has_ca && !has_grok {
        return ClassifierSource::None;
    }
    let Some(spans) = locate_top_fields(body) else {
        return ClassifierSource::None;
    };
    if has_cc && classifier_system_matches(body, &spans, CLASSIFIER_SYSTEM_PREFIX) {
        return ClassifierSource::Cc;
    }
    if has_cg && classifier_system_matches(body, &spans, CODEX_GUARDIAN_SYSTEM_PREFIX) {
        return ClassifierSource::Codex;
    }
    if has_ca && classifier_system_matches(body, &spans, CODEX_ASYNC_REVIEW_SYSTEM_PREFIX) {
        return ClassifierSource::Codex;
    }
    if has_grok && classifier_system_matches(body, &spans, GROK_AUTO_MODE_SYSTEM_PREFIX) {
        return ClassifierSource::Grok;
    }
    ClassifierSource::None
}

pub fn classifier_tag(kind: ClassifierSource) -> String {
    classifier_tag_i32(kind as i32)
}

pub fn classifier_tag_i32(kind: i32) -> String {
    match kind {
        2 => "(codex)".to_string(),
        3 => "(grok)".to_string(),
        _ => String::new(),
    }
}

#[allow(non_snake_case)]
pub fn classifierTag(kind: i32) -> String {
    classifier_tag_i32(kind)
}

fn effort_word_of(v: &[u8]) -> String {
    match struct_str_field(v, "effort") {
        Ok(e) => e.trim().to_lowercase(),
        Err(()) => String::new(),
    }
}

pub fn classifier_thinking_shape(body: &[u8], spans: &[FieldSpan]) -> String {
    let mut think_val: Option<&[u8]> = None;
    let mut oc_val: Option<&[u8]> = None;
    for s in spans {
        match s.name.as_str() {
            "thinking" => think_val = Some(span_slice(body, s)),
            "output_config" => oc_val = Some(span_slice(body, s)),
            _ => {}
        }
    }
    let Some(tv) = think_val else {
        return String::new();
    };
    if tv.is_empty() {
        return String::new();
    }
    if contains_subslice(tv, b"\"disabled\"") {
        return "off".to_string();
    }
    let effort = oc_val.map(effort_word_of).unwrap_or_default();
    if contains_subslice(tv, b"\"adaptive\"") {
        if effort == "low" || effort == "minimal" {
            return "low".to_string();
        }
        return String::new();
    }
    if contains_subslice(tv, b"\"enabled\"") {
        if !effort.is_empty() && effort != "low" && effort != "minimal" {
            return String::new();
        }
        match struct_i64_field(tv, "budget_tokens") {
            Ok(bt) => {
                if bt <= 0 || bt > p429_translate::effort_to_thinking_budget("low") {
                    return String::new();
                }
            }
            Err(()) => return String::new(),
        }
        return "low".to_string();
    }
    String::new()
}

pub fn wire_effort(effort: &str) -> String {
    if effort == "mid" {
        "medium".to_string()
    } else {
        effort.to_string()
    }
}

pub fn force_adaptive_effort(body: &[u8], effort: &str) -> (Vec<u8>, String, bool) {
    if effort.is_empty() {
        return (body.to_vec(), String::new(), false);
    }
    let wire = effort;
    if !contains_subslice(body, b"\"adaptive\"") {
        return (body.to_vec(), String::new(), false);
    }
    let Some(spans) = locate_top_fields(body) else {
        return (body.to_vec(), String::new(), false);
    };
    let mut think_val: &[u8] = &[];
    let mut oc_val: &[u8] = &[];
    for s in &spans {
        match s.name.as_str() {
            "thinking" => think_val = span_slice(body, s),
            "output_config" => oc_val = span_slice(body, s),
            _ => {}
        }
    }
    let think_type = match struct_str_field(think_val, "type") {
        Ok(t) => t,
        Err(()) => return (body.to_vec(), String::new(), false),
    };
    if think_type != "adaptive" {
        return (body.to_vec(), String::new(), false);
    }
    if !oc_val.is_empty() && effort_word_exact_of(oc_val) == wire {
        return (body.to_vec(), wire.to_string(), false);
    }
    if parse_go_value(body).is_none() {
        return (body.to_vec(), String::new(), false);
    }
    let Ok(raw_eff) = serde_json::to_string(wire) else {
        return (body.to_vec(), String::new(), false);
    };
    let raw_val = format!("{{\"effort\":{raw_eff}}}");
    let Some(nb) = set_top_level_json_value(body, "output_config", Some(raw_val.as_bytes())) else {
        return (body.to_vec(), String::new(), false);
    };
    (nb, wire.to_string(), true)
}

fn effort_word_exact_of(v: &[u8]) -> String {
    match struct_str_field(v, "effort") {
        Ok(e) => e,
        Err(()) => String::new(),
    }
}

fn bump_classifier_rewrites(stats: &LiveStats, kind: ClassifierSource) {
    stats.classifier_rewrites.fetch_add(1, Ordering::SeqCst);
    match kind {
        ClassifierSource::Codex => {
            stats
                .classifier_rewrites_codex
                .fetch_add(1, Ordering::SeqCst);
        }
        ClassifierSource::Grok => {
            stats
                .classifier_rewrites_grok
                .fetch_add(1, Ordering::SeqCst);
        }
        _ => {
            stats.classifier_rewrites_cc.fetch_add(1, Ordering::SeqCst);
        }
    }
}

pub fn count_classifier_rewrite_counters(stats: &LiveStats, kind: ClassifierSource) {
    bump_classifier_rewrites(stats, kind);
}

pub fn maybe_rewrite_classifier(
    cfg: Option<&Config>,
    stats: &LiveStats,
    body: &[u8],
) -> (Vec<u8>, bool) {
    maybe_rewrite_classifier_with_client_effort(cfg, stats, body, None)
}

pub fn maybe_rewrite_classifier_with_client_effort(
    cfg: Option<&Config>,
    stats: &LiveStats,
    body: &[u8],
    client_orig_effort: Option<&str>,
) -> (Vec<u8>, bool) {
    let kind = detect_classifier(body);
    if kind == ClassifierSource::None {
        return (body.to_vec(), false);
    }
    let mode = p429_config::classifier_thinking_mode_for(cfg, kind);
    if mode.is_empty() || mode == "inherit" {
        return (body.to_vec(), false);
    }
    let Some(spans) = locate_top_fields(body) else {
        return (body.to_vec(), false);
    };
    let client_asked_low = client_orig_effort
        .map(|e| {
            let e = e.trim().to_ascii_lowercase();
            e == "low" || e == "minimal"
        })
        .unwrap_or(false);
    let cur_not_off = !contains_subslice(body, b"\"reasoning_effort\":\"none\"");
    match classifier_thinking_shape(body, &spans).as_str() {
        "off" => return (body.to_vec(), false),
        "low" if mode == "low" => return (body.to_vec(), false),
        _ if mode == "low" && client_asked_low && cur_not_off => return (body.to_vec(), false),
        _ => {}
    }
    let nb = apply_classifier_edits(body, &spans);
    if nb == body {
        return (body.to_vec(), false);
    }
    log::info!(
        "[rewrite] classifier{} signature hit; thinking disabled (body {}->{} bytes)",
        classifier_tag(kind),
        body.len(),
        nb.len()
    );
    bump_classifier_rewrites(stats, kind);
    (nb, true)
}

pub fn log_request_detail(rec: &RecorderState, method: &str, path: &str, body: &[u8]) {
    let Some(parsed) = parse_go_value(body) else {
        rec.log_line(&format!("[detail] {method} {path} (non-JSON)"));
        return;
    };
    let obj = match &parsed {
        Value::Object(m) => Some(m),
        Value::Null => None,
        _ => {
            rec.log_line(&format!("[detail] {method} {path} (non-JSON)"));
            return;
        }
    };
    let stream = obj
        .and_then(|m| m.get("stream"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let mut tools = 0usize;
    let mut tool_names: Vec<String> = Vec::new();
    if let Some(arr) = obj.and_then(|m| m.get("tools")).and_then(|v| v.as_array()) {
        tools = arr.len();
        for t in arr {
            if let Some(m) = t.as_object() {
                let name = m.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let typ = m.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if !name.is_empty() {
                    tool_names.push(name.to_string());
                } else if !typ.is_empty() {
                    tool_names.push(typ.to_string());
                }
            }
        }
    }
    let mut sys_prefix = String::new();
    if let Some(sys) = obj.and_then(|m| m.get("system")) {
        match sys {
            Value::String(s) => sys_prefix = crate::forward::truncate(s, 60),
            Value::Array(arr) => {
                for blk in arr {
                    if let Some(m) = blk.as_object() {
                        let t = m.get("text").and_then(|v| v.as_str()).unwrap_or("");
                        if !t.is_empty() {
                            sys_prefix = crate::forward::truncate(t, 60);
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    rec.log_line(&format!(
        "[detail] {method} {path} stream={stream} tools={tools} [{}] sys={} image={} search={}",
        tool_names.join(" "),
        p429_pipeline::quote_go_json_str(&sys_prefix, false),
        has_image(body),
        has_web_search(body)
    ));
}

pub fn locate_model(body: &[u8]) -> (String, usize, usize, bool) {
    let Some(spans) = locate_top_fields(body) else {
        return (String::new(), 0, 0, false);
    };
    for s in &spans {
        if s.name == "model" {
            return model_in_span(body, s);
        }
    }
    (String::new(), 0, 0, false)
}

pub fn model_in_span(body: &[u8], s: &FieldSpan) -> (String, usize, usize, bool) {
    if s.val_end < s.val_start || s.val_end - s.val_start < 2 || s.val_end > body.len() {
        return (String::new(), 0, 0, false);
    }
    if body[s.val_start] != b'"' || body[s.val_end - 1] != b'"' {
        return (String::new(), 0, 0, false);
    }
    let val = crate::forward::go_lossy_utf8(&body[s.val_start + 1..s.val_end - 1]);
    (val, s.val_start + 1, s.val_end - 1, true)
}

pub fn extract_model(body: &[u8]) -> String {
    let (v, _, _, ok) = locate_model(body);
    if ok {
        v
    } else {
        String::new()
    }
}

pub fn is_deepseek_harness_ua(ua: &str) -> bool {
    ua.to_lowercase().contains("deepseek-harness/")
}

pub fn extract_conv_id(body: &[u8]) -> String {
    let Some(spans) = locate_top_fields(body) else {
        return String::new();
    };
    for s in &spans {
        if s.name != "metadata" {
            continue;
        }
        let md = span_slice(body, s);
        let Ok(user_id) = struct_str_field(md, "user_id") else {
            return String::new();
        };
        if user_id.is_empty() {
            return String::new();
        }
        if user_id.starts_with('{') {
            if let Ok(sid) = struct_str_field(user_id.as_bytes(), "session_id") {
                if !sid.is_empty() {
                    return sid;
                }
            }
        }
        return user_id;
    }
    String::new()
}

pub fn extract_think_mode(body: &[u8]) -> String {
    let Some(spans) = locate_top_fields(body) else {
        return String::new();
    };
    let mut mode = String::new();
    let mut effort = String::new();
    for s in &spans {
        match s.name.as_str() {
            "thinking" => {
                let raw = span_slice(body, s);
                let is_null = trim_go_bytes(raw) == b"null";
                if is_null {
                    mode.clear();
                } else if locate_top_fields(raw).is_some() {
                    let t_type = match struct_str_field(raw, "type") {
                        Ok(t) => t,
                        Err(()) => continue,
                    };
                    let budget = match struct_i64_field(raw, "budget_tokens") {
                        Ok(b) => b,
                        Err(()) => continue,
                    };
                    match t_type.as_str() {
                        "disabled" => mode = "off".to_string(),
                        "enabled" => {
                            if budget > 0 {
                                mode = format!("on {budget}");
                            } else {
                                mode = "on".to_string();
                            }
                        }
                        other => mode = other.to_string(),
                    }
                } else {
                    continue;
                }
            }
            "output_config" => {
                let raw = span_slice(body, s);
                if trim_go_bytes(raw) == b"null" {
                    effort.clear();
                } else if let Ok(e) = struct_str_field(raw, "effort") {
                    effort = e;
                }
            }
            _ => {}
        }
    }
    if !effort.is_empty() && (mode.is_empty() || mode == "adaptive") {
        return effort;
    }
    mode
}

pub fn replace_model_value(body: &[u8], new_model: &str) -> Vec<u8> {
    let (_, start, end, ok) = locate_model(body);
    if !ok {
        return body.to_vec();
    }
    let mut out = Vec::with_capacity(body.len() - (end - start) + new_model.len());
    out.extend_from_slice(&body[..start]);
    out.extend_from_slice(new_model.as_bytes());
    out.extend_from_slice(&body[end..]);
    out
}

pub fn replace_request_model_value(body: &[u8], new_model: &str) -> Option<Vec<u8>> {
    let clean_top = !object_has_dup_or_unparseable_spans(body, &["model"]);
    if clean_top {
        if let Some(spans) = locate_top_fields(body) {
            if let Some(sp) = spans.iter().find(|sp| sp.name == "model") {
                if sp.val_end <= body.len() && sp.val_end > sp.val_start {
                    let mut out = Vec::with_capacity(body.len() + new_model.len());
                    out.extend_from_slice(&body[..sp.val_start]);
                    out.extend_from_slice(
                        &serde_json::to_vec(new_model).unwrap_or_else(|_| b"\"\"".to_vec()),
                    );
                    out.extend_from_slice(&body[sp.val_end..]);
                    return Some(out);
                }
            }
        }
    }
    let mut m = match p429_jsonutil::parse_go_value(body) {
        Some(Value::Object(m)) => m,
        _ => return None,
    };
    if !m.contains_key("model") {
        return None;
    }
    m.insert("model".to_string(), Value::String(new_model.to_string()));
    Some(p429_jsonutil::to_go_json_vec(&Value::Object(m)))
}

pub fn has_image(body: &[u8]) -> bool {
    contains_subslice(body, b"\"type\":\"image\"")
}

pub fn has_web_search(body: &[u8]) -> bool {
    if !contains_subslice(body, b"web_search") {
        return false;
    }
    let Some(parsed) = parse_go_value(body) else {
        return false;
    };
    json_has_web_search_type(&parsed)
}

fn json_has_web_search_type(v: &Value) -> bool {
    match v {
        Value::Object(m) => {
            if let Some(Value::String(t)) = m.get("type") {
                if t.starts_with("web_search") {
                    return true;
                }
            }
            m.values().any(json_has_web_search_type)
        }
        Value::Array(a) => a.iter().any(json_has_web_search_type),
        _ => false,
    }
}

pub fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

pub fn last_index_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

#[derive(Clone, Debug)]
pub(crate) struct ChatMsg {
    pub role: String,
    pub content: Option<Vec<u8>>,
}

fn decode_chat_messages(raw: &[u8]) -> Option<Vec<ChatMsg>> {
    let t = trim_go_bytes(raw);
    if t == b"null" {
        return Some(Vec::new());
    }
    let v = parse_go_value(t)?;
    let Value::Array(arr) = v else {
        return None;
    };
    // Validate element/field types exactly like Go json.Unmarshal into []chatMessage.
    for item in &arr {
        match item {
            Value::Null => continue,
            Value::Object(m) => {
                if let Some(r) = m.get("role") {
                    if !r.is_null() && !r.is_string() {
                        return None;
                    }
                }
            }
            _ => return None,
        }
    }
    // Extract raw `content` slices using item spans from the original bytes.
    let Some(ranges) = top_array_element_ranges(t) else {
        return None;
    };
    let raw_items: Vec<&[u8]> = ranges.iter().filter_map(|&(s, e)| t.get(s..e)).collect();
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        match item {
            Value::Null => out.push(ChatMsg {
                role: String::new(),
                content: None,
            }),
            Value::Object(m) => {
                let role = m
                    .get("role")
                    .and_then(|r| r.as_str())
                    .unwrap_or("")
                    .to_string();
                let content = m.get("content").and_then(|_| {
                    let item_raw = raw_items.get(idx).copied()?;
                    let spans = locate_top_fields(item_raw)?;
                    let s = find_key_span(&spans, "content")?;
                    Some(span_slice(item_raw, s).to_vec())
                });
                out.push(ChatMsg { role, content });
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Returns byte ranges `(start, end)` relative to `raw` of each element in a top-level JSON array.
pub fn top_array_element_ranges(raw: &[u8]) -> Option<Vec<(usize, usize)>> {
    let t = trim_go_bytes(raw);
    if t.first() != Some(&b'[') || t.last() != Some(&b']') {
        return None;
    }
    let lead_trim = raw.len() - trim_go_left(raw).len();
    let arr = &raw[lead_trim..];
    let end_close = arr.iter().rposition(|&c| c == b']')?;
    let inner_start = 1usize;
    let inner_end = end_close;
    let mut out = Vec::new();
    let mut i = inner_start;
    while i < inner_end {
        while i < inner_end && matches!(arr[i], b' ' | b'\t' | b'\r' | b'\n' | b',') {
            i += 1;
        }
        if i >= inner_end {
            break;
        }
        let start = i;
        let mut depth = 0i32;
        let mut in_str = false;
        let mut esc = false;
        while i < inner_end {
            let c = arr[i];
            if in_str {
                if esc {
                    esc = false;
                } else if c == b'\\' {
                    esc = true;
                } else if c == b'"' {
                    in_str = false;
                }
                i += 1;
                continue;
            }
            match c {
                b'"' => {
                    in_str = true;
                    i += 1;
                }
                b'{' | b'[' => {
                    depth += 1;
                    i += 1;
                }
                b'}' | b']' => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    i += 1;
                }
                b',' if depth == 0 => break,
                _ => i += 1,
            }
        }
        let mut e = i;
        while e > start && matches!(arr[e - 1], b' ' | b'\t' | b'\r' | b'\n') {
            e -= 1;
        }
        if e > start {
            out.push((lead_trim + start, lead_trim + e));
        }
        while i < inner_end && arr[i] != b',' {
            i += 1;
        }
        if i < inner_end && arr[i] == b',' {
            i += 1;
        }
    }
    Some(out)
}

fn trim_go_left(b: &[u8]) -> &[u8] {
    let mut i = 0;
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    &b[i..]
}

fn message_request_items_raw(body: &[u8]) -> Option<(Vec<ChatMsg>, Option<Vec<u8>>)> {
    let parsed = parse_go_value(body)?;
    if !parsed.is_object() && !parsed.is_null() {
        return None;
    }
    let top_spans = locate_top_fields(body).unwrap_or_default();
    let mut messages: Vec<ChatMsg> = Vec::new();
    for s in &top_spans {
        if s.name == "messages" || s.name.eq_ignore_ascii_case("messages") {
            messages = decode_chat_messages(span_slice(body, s))?;
        }
    }
    let mut input: Option<Vec<u8>> = None;
    for s in &top_spans {
        if s.name == "input" || s.name.eq_ignore_ascii_case("input") {
            input = Some(span_slice(body, s).to_vec());
        }
    }
    if input.as_ref().map_or(false, |r| r.is_empty()) {
        input = None;
    }
    Some((messages, input))
}

pub fn first_system_item_text(body: &[u8]) -> String {
    let Some((mut items, input)) = message_request_items_raw(body) else {
        return String::new();
    };
    if items.is_empty() {
        if let Some(inp) = input {
            if !inp.is_empty() {
                let Some(arr) = decode_chat_messages(&inp) else {
                    return String::new();
                };
                items = arr;
            }
        }
    }
    if items.is_empty() || items[0].role != "system" {
        return String::new();
    }
    message_text(items[0].content.as_deref()).trim().to_string()
}

pub fn final_user_message_content(body: &[u8]) -> Option<Vec<u8>> {
    let (mut items, input) = message_request_items_raw(body)?;
    if items.is_empty() {
        if let Some(inp) = input {
            if !inp.is_empty() {
                let t = trim_go_bytes(&inp);
                if t.starts_with(b"\"") || t == b"null" {
                    return Some(inp);
                }
                let arr = decode_chat_messages(&inp)?;
                items = arr;
            }
        }
    }
    for item in items.into_iter().rev() {
        if item.role == "user" {
            return item.content;
        }
    }
    None
}

pub fn message_text(raw: Option<&[u8]>) -> String {
    let Some(raw) = raw else {
        return String::new();
    };
    if raw.is_empty() {
        return String::new();
    }
    if let Some(s) = decode_go_json_string(raw) {
        return s;
    }
    let Some(v) = parse_go_value(raw) else {
        return String::new();
    };
    let Value::Array(blocks) = v else {
        return String::new();
    };
    for b in &blocks {
        match b {
            Value::Null => {}
            Value::Object(m) => {
                if let Some(t) = m.get("text") {
                    if !t.is_null() && !t.is_string() {
                        return String::new();
                    }
                }
            }
            _ => return String::new(),
        }
    }
    let mut parts = Vec::with_capacity(blocks.len());
    for b in &blocks {
        let t = b
            .as_object()
            .and_then(|m| m.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        parts.push(t);
    }
    parts.join("\n")
}

pub fn last_user_message_text(body: &[u8]) -> String {
    let raw = final_user_message_content(body);
    message_text(raw.as_deref())
}

pub fn non_null_json(raw: Option<&Value>) -> bool {
    match raw {
        None => false,
        Some(v) => !v.is_null(),
    }
}

pub fn is_standalone_search_request(body: &[u8]) -> bool {
    if !contains_subslice(body, b"\"web_search") || !contains_subslice(body, b"\"input\"") {
        return false;
    }
    let Some(parsed) = parse_go_value(body) else {
        return false;
    };
    let obj = match &parsed {
        Value::Object(m) => Some(m),
        Value::Null => None,
        _ => return false,
    };
    let tools_val = obj.and_then(|m| m.get("tools"));
    let tools_arr = match tools_val {
        None | Some(Value::Null) => return false,
        Some(Value::Array(a)) if !a.is_empty() => a,
        _ => return false,
    };
    let prev_id = obj.and_then(|m| m.get("previous_response_id"));
    let conv = obj.and_then(|m| m.get("conversation"));
    if non_null_json(prev_id) || non_null_json(conv) {
        return false;
    }
    for tool in tools_arr {
        let typ = match tool {
            Value::Object(m) => match m.get("type") {
                None | Some(Value::Null) => "",
                Some(Value::String(s)) => s.as_str(),
                Some(_) => return false,
            },
            Value::Null => "",
            _ => return false,
        };
        if typ != "web_search" && typ != "web_search_preview" {
            return false;
        }
    }
    let spans = locate_top_fields(body).unwrap_or_default();
    let raw_inp = find_key_span(&spans, "input")
        .map(|s| span_slice(body, s))
        .unwrap_or(&[]);
    let raw = trim_go_bytes(raw_inp);
    if raw.is_empty() {
        return false;
    }
    if raw[0] == b'"' {
        let Some(q) = decode_go_json_string(raw) else {
            return false;
        };
        return !q.trim().is_empty();
    }
    let Some(arr) = decode_chat_messages(raw) else {
        return false;
    };
    if arr.len() != 1 || arr[0].role != "user" {
        return false;
    }
    // Check `type` field of the single item (must be "" or "message").
    if let Some(item_obj) = obj
        .and_then(|m| m.get("input"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_object())
    {
        if let Some(t) = item_obj.get("type") {
            if !t.is_null() {
                let Some(ts) = t.as_str() else { return false };
                if !ts.is_empty() && ts != "message" {
                    return false;
                }
            }
        }
    }
    !message_text(arr[0].content.as_deref()).trim().is_empty()
}

pub fn summary_level_config(level: &str, query: &str) -> String {
    summary_level_config_at(level, query, chrono::Utc::now())
}

pub fn summary_level_config_at(
    level: &str,
    query: &str,
    now_utc: chrono::DateTime<chrono::Utc>,
) -> String {
    let mut q = query.trim().to_string();
    if q.is_empty() {
        q = "search".to_string();
    }
    let tz = chrono::FixedOffset::east_opt(8 * 3600).expect("valid UTC+8 offset");
    let now = now_utc
        .with_timezone(&tz)
        .format("%Y-%m-%d %H:%M")
        .to_string();
    let base = format!(
        "Current date and time is {now} (UTC+8, Beijing time).\n\
         The user's original question (the search intent) is: \"{q}\".\n\
         After performing the web search, %s IN ORDER. \
         While summarizing each result, pay special attention to and explicitly call out information that addresses or relates to the user's question above, but still cover the other key content of each result. \
         Format each as 'Result N: <summary>' where N starts at 1 and goes in order across all search results. \
         Do not answer the original question, just summarize each result."
    );
    let detail = match level.trim().to_lowercase().as_str() {
        "mid" | "medium" => "write a medium-detail plaintext summary for EACH search result, including key facts and relevant data points",
        "max" | "full" => "write a detailed comprehensive plaintext summary for EACH search result, including all key facts, data points, direct quotes, dates, numbers, and relevant context; be thorough. When you encounter any steps, methods, code, or formulas, you MUST reproduce them completely and verbatim in full detail",
        "high" => "write a detailed comprehensive plaintext summary for EACH search result, including all key facts, data points, direct quotes, dates, numbers, and relevant context; be thorough",
        _ => "write a short plaintext summary for EACH search result",
    };
    base.replacen("%s", detail, 1)
}

pub fn has_search_subagent_marker(body: &[u8]) -> bool {
    if !contains_subslice(body, SEARCH_SUBAGENT_MARKER.as_bytes()) {
        return false;
    }
    search_marker_span(body).is_some()
}

pub fn is_compaction_request(body: &[u8]) -> bool {
    if contains_subslice(body, b"tasked with summarizing the following conversation")
        && first_system_item_text(body).starts_with(COMPACTION_SIDE_CALL_SYSTEM)
        && last_user_message_text(body)
            .trim()
            .ends_with(COMPACTION_SIDE_CALL_CLOSE)
    {
        return true;
    }
    let mut found = false;
    for marker in COMPACTION_MARKERS {
        if contains_subslice(body, marker.as_bytes()) {
            found = true;
            break;
        }
    }
    if !found {
        return false;
    }
    let text = last_user_message_text(body);
    let text = text.trim();
    for marker in COMPACTION_MARKERS {
        if text.starts_with(marker) {
            return true;
        }
    }
    false
}

fn responses_item_content_text(c: Option<&Value>) -> String {
    match c {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => {
            let mut out = Vec::new();
            for p in parts {
                if let Some(pm) = p.as_object() {
                    let ty = pm.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    if ty == "text" || ty == "input_text" || ty == "output_text" || ty.is_empty() {
                        if let Some(t) = pm.get("text").and_then(|v| v.as_str()) {
                            out.push(t.to_string());
                        }
                    }
                }
            }
            out.join("\n")
        }
        _ => String::new(),
    }
}

fn responses_compaction_texts(body: &[u8]) -> Option<(String, String)> {
    let v = parse_go_parse_or_none(body)?;
    let Value::Object(m) = v else {
        return None;
    };
    let input = m.get("input")?;
    let mut sys_parts: Vec<String> = Vec::new();
    if let Some(ins) = m.get("instructions").and_then(|v| v.as_str()) {
        if !ins.trim().is_empty() {
            sys_parts.push(ins.trim().to_string());
        }
    }
    let mut last_user = String::new();
    match input {
        Value::String(s) => {
            last_user = s.trim().to_string();
        }
        Value::Array(items) => {
            for it in items {
                let Some(o) = it.as_object() else {
                    continue;
                };
                let role = o.get("role").and_then(|v| v.as_str()).unwrap_or("");
                let ty = o.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if role.is_empty() && ty != "message" {
                    continue;
                }
                if role == "system" || role == "developer" {
                    let t = responses_item_content_text(o.get("content"));
                    if !t.trim().is_empty() {
                        sys_parts.push(t.trim().to_string());
                    }
                } else if role == "user" {
                    last_user = responses_item_content_text_owned(o.get("content"))
                        .trim()
                        .to_string();
                }
            }
        }
        _ => return None,
    }
    Some((sys_parts.join("\n\n"), last_user))
}

fn responses_item_content_text_owned(c: Option<&Value>) -> String {
    responses_item_content_text(c)
}

fn parse_go_parse_or_none(body: &[u8]) -> Option<Value> {
    parse_go_value(body)
}

pub fn is_compaction_request_for_body(body: &[u8]) -> bool {
    if !contains_subslice(body, b"\"input\"") {
        return is_compaction_request(body);
    }
    let Some((sys_text, last_user)) = responses_compaction_texts(body) else {
        return is_compaction_request(body);
    };
    if sys_text.starts_with(COMPACTION_SIDE_CALL_SYSTEM)
        && last_user.ends_with(COMPACTION_SIDE_CALL_CLOSE)
    {
        return true;
    }
    if last_user.is_empty() {
        return false;
    }
    for marker in COMPACTION_MARKERS {
        if last_user.starts_with(marker) {
            return true;
        }
    }
    false
}

pub fn inject_summary_into_responses_body(body: &[u8], instruction: &str) -> (Vec<u8>, bool) {
    if instruction.is_empty() {
        return (body.to_vec(), false);
    }
    let Ok(v) = serde_json::from_slice::<Value>(body) else {
        return (body.to_vec(), false);
    };
    let mut m = match v {
        Value::Object(m) => m,
        _ => return (body.to_vec(), false),
    };
    let suffix = format!("\n\n{instruction}");
    match m.get_mut("input") {
        Some(Value::String(s)) => {
            s.push_str(&suffix);
        }
        Some(Value::Array(items)) => {
            let mut done = false;
            for it in items.iter_mut().rev() {
                let Some(o) = it.as_object_mut() else {
                    continue;
                };
                if o.get("role").and_then(|r| r.as_str()) != Some("user") {
                    continue;
                }
                match o.get_mut("content") {
                    Some(Value::String(cs)) => {
                        cs.push_str(&suffix);
                        done = true;
                    }
                    Some(Value::Array(parts)) => {
                        parts.push(serde_json::json!({
                            "type": "input_text",
                            "text": suffix,
                        }));
                        done = true;
                    }
                    _ => {}
                }
                break;
            }
            if !done {
                return (body.to_vec(), false);
            }
        }
        _ => return (body.to_vec(), false),
    }
    let mut compact = Vec::new();
    if serde_json::to_writer(&mut compact, &Value::Object(m)).is_err() {
        return (body.to_vec(), false);
    }
    (compact, true)
}

pub fn is_title_refresh_request(body: &[u8]) -> bool {
    let first_prompt = contains_subslice(body, TITLE_FIRST_PROMPT_SYSTEM.as_bytes());
    let conversation = contains_subslice(body, TITLE_CONVERSATION_SYSTEM.as_bytes());
    if first_prompt || conversation {
        let system = first_system_item_text(body);
        if first_prompt
            && system.starts_with(TITLE_FIRST_PROMPT_SYSTEM)
            && last_user_message_text(body)
                .trim()
                .starts_with("<user_query>")
        {
            return true;
        }
        if conversation
            && system.starts_with(TITLE_CONVERSATION_SYSTEM)
            && last_user_message_text(body)
                .trim()
                .starts_with("<conversation>")
        {
            return true;
        }
    }
    is_legacy_title_refresh_request(body)
}

pub fn is_legacy_title_refresh_request(body: &[u8]) -> bool {
    if !contains_subslice(body, TITLE_REFRESH_MARKER.as_bytes()) {
        return false;
    }
    last_user_message_text(body)
        .trim()
        .starts_with(TITLE_REFRESH_MARKER)
}

pub fn req_shape(translated: &str) -> &'static str {
    if translated == "responses-raw" {
        "responses"
    } else {
        "anthropic"
    }
}

pub fn restore_title_tools(
    flights: &FlightRegistry,
    finished: &FinishedStore,
    body: &[u8],
    parent_id: u64,
    refresh_translated: &str,
) -> (Vec<u8>, usize, bool, String) {
    let Some(spans) = locate_top_fields(body) else {
        return (
            body.to_vec(),
            0,
            false,
            "refresh body unparsable".to_string(),
        );
    };
    for s in &spans {
        if s.name == "tools" {
            return (
                body.to_vec(),
                0,
                false,
                "refresh already carries tools".to_string(),
            );
        }
    }
    let (parent, parent_translated) = p429_recorder::find_req_body(flights, finished, parent_id);
    if parent.is_empty() {
        return (
            body.to_vec(),
            0,
            false,
            "parent body not recorded".to_string(),
        );
    }
    if req_shape(&parent_translated) != req_shape(refresh_translated) {
        return (
            body.to_vec(),
            0,
            false,
            "parent recorded on the other protocol lane".to_string(),
        );
    }
    let Some(pspans) = locate_top_fields(&parent) else {
        return (
            body.to_vec(),
            0,
            false,
            "parent body unparsable".to_string(),
        );
    };
    let mut tools: Option<&[u8]> = None;
    for s in &pspans {
        if s.name == "tools" {
            tools = Some(span_slice(&parent, s));
            break;
        }
    }
    let tools = tools.unwrap_or(&[]);
    let arr_count = match parse_go_value(tools) {
        Some(Value::Array(a)) if !a.is_empty() => a.len(),
        _ => {
            return (
                body.to_vec(),
                0,
                false,
                "parent has no usable tools".to_string(),
            );
        }
    };
    // Go unmarshals tools into []json.RawMessage: validate JSON already done by parse_go_value.
    let Some(out) = set_top_level_json_value(body, "tools", Some(tools)) else {
        return (body.to_vec(), 0, false, "splice failed".to_string());
    };
    (out, arr_count, true, String::new())
}

pub fn restore_title_tools_rec(
    rec: &RecorderState,
    body: &[u8],
    parent_id: u64,
    refresh_translated: &str,
) -> (Vec<u8>, usize, bool, String) {
    restore_title_tools(
        &rec.flights,
        &rec.finished,
        body,
        parent_id,
        refresh_translated,
    )
}

pub fn search_marker_span(body: &[u8]) -> Option<(usize, usize)> {
    let content = final_user_message_content(body)?;
    let (str_raw, at, end) = marker_in_content(&content)?;
    let base = last_index_subslice(body, &str_raw)?;
    Some((base + at, base + end))
}

fn marker_in_content(content: &[u8]) -> Option<(Vec<u8>, usize, usize)> {
    if content.is_empty() {
        return None;
    }
    if content[0] == b'"' {
        return marker_in_string(content);
    }
    let v = parse_go_value(content)?;
    let Value::Array(blocks) = v else {
        return None;
    };
    for b in &blocks {
        match b {
            Value::Null | Value::Object(_) => {}
            _ => return None,
        }
    }
    let tc = trim_go_bytes(content);
    if let Some(ranges) = top_array_element_ranges(tc) {
        for (s, e) in ranges {
            let Some(item_raw) = tc.get(s..e) else {
                continue;
            };
            let item_spans = locate_top_fields(item_raw).unwrap_or_default();
            let text_raw = find_key_span(&item_spans, "text").map(|ts| span_slice(item_raw, ts));
            let Some(tr) = text_raw else { continue };
            if tr.is_empty() {
                continue;
            }
            let Some(text_s) = decode_go_json_string(tr) else {
                continue;
            };
            if text_s.trim().is_empty() {
                continue;
            }
            return marker_in_string(tr);
        }
    }
    None
}

fn marker_in_string(raw: &[u8]) -> Option<(Vec<u8>, usize, usize)> {
    if raw.len() < 2 || raw[0] != b'"' || raw[raw.len() - 1] != b'"' {
        return None;
    }
    let s = decode_go_json_string(raw)?;
    if !s.trim().starts_with(SEARCH_SUBAGENT_MARKER) {
        return None;
    }
    let inner = &raw[1..raw.len() - 1];
    let at = inner
        .windows(SEARCH_SUBAGENT_MARKER.len())
        .position(|w| w == SEARCH_SUBAGENT_MARKER.as_bytes())?;
    Some((raw.to_vec(), 1 + at, raw.len() - 1))
}

pub fn search_marker_query(body: &[u8]) -> String {
    let Some((at, end)) = search_marker_span(body) else {
        return String::new();
    };
    let marker_len = SEARCH_SUBAGENT_MARKER.len();
    if at + marker_len > end || end > body.len() {
        return String::new();
    }
    let raw = &body[at + marker_len..end];
    let mut quoted = Vec::with_capacity(raw.len() + 2);
    quoted.push(b'"');
    quoted.extend_from_slice(raw);
    quoted.push(b'"');
    let Some(Value::String(mut q)) = parse_go_value(&quoted) else {
        return String::new();
    };
    q = q.trim().to_string();
    if let Some(rest) = q.strip_prefix(':') {
        q = rest.trim().to_string();
    } else {
        q = q.trim().to_string();
    }
    q
}

pub fn inject_after_marker(body: &[u8], instruction: &str) -> (Vec<u8>, bool) {
    let Some((_, end)) = search_marker_span(body) else {
        return (body.to_vec(), false);
    };
    let esc = to_go_vec(&Value::String(format!("\n\n{instruction}")), true);
    if esc.len() < 2 {
        return (body.to_vec(), false);
    }
    let ins = &esc[1..esc.len() - 1];
    let mut out = Vec::with_capacity(body.len() + ins.len());
    out.extend_from_slice(&body[..end]);
    out.extend_from_slice(ins);
    out.extend_from_slice(&body[end..]);
    (out, true)
}

pub fn rewrite_search_thinking(body: &[u8], level: &str) -> (Vec<u8>, String, bool) {
    if level.is_empty() {
        return (body.to_vec(), String::new(), false);
    }
    if level == "off" {
        let Some(nb) = set_top_level_json_value(body, "thinking", Some(b"{\"type\":\"disabled\"}"))
        else {
            return (body.to_vec(), String::new(), false);
        };
        let nb = set_top_level_json_value(&nb, "output_config", None).unwrap_or(nb);
        return (nb, "off".to_string(), true);
    }
    let lv = if level == "mid" { "medium" } else { level };
    let effort = p429_translate::codex_effort_to_anthropic(lv);
    if effort.is_empty() {
        return (body.to_vec(), String::new(), false);
    }
    let Some(nb) = set_top_level_json_value(body, "thinking", Some(b"{\"type\":\"adaptive\"}"))
    else {
        return (body.to_vec(), String::new(), false);
    };
    let oc = format!("{{\"effort\":\"{effort}\"}}");
    let nb = set_top_level_json_value(&nb, "output_config", Some(oc.as_bytes())).unwrap_or(nb);
    let nb = set_top_level_json_value(&nb, "temperature", None).unwrap_or(nb);
    let nb = set_top_level_json_value(&nb, "top_p", None).unwrap_or(nb);
    (nb, effort, true)
}

pub fn locate_response_model(payload: &[u8]) -> (String, usize, usize, bool) {
    let Some(spans) = locate_top_fields(payload) else {
        return (String::new(), 0, 0, false);
    };
    for s in &spans {
        match s.name.as_str() {
            "model" => return model_in_span(payload, s),
            "message" | "response" => {
                let obj = span_slice(payload, s);
                if obj.len() >= 2 && obj[0] == b'{' {
                    let (v, a, b, ok) = locate_model(obj);
                    if ok {
                        return (v, s.val_start + a, s.val_start + b, true);
                    }
                }
            }
            _ => {}
        }
    }
    (String::new(), 0, 0, false)
}

pub fn json_escaped_inner_bytes(s: &str) -> Vec<u8> {
    let enc = serde_json::to_vec(s).unwrap_or_default();
    if enc.len() >= 2 {
        enc[1..enc.len() - 1].to_vec()
    } else {
        Vec::new()
    }
}

fn count_key_spans(spans: &[FieldSpan], name: &str) -> usize {
    spans.iter().filter(|s| s.name == name).count()
}

fn object_has_dup_or_unparseable_spans(obj_bytes: &[u8], keys: &[&str]) -> bool {
    let Some(spans) = locate_top_fields(obj_bytes) else {
        return true;
    };
    keys.iter().any(|k| count_key_spans(&spans, k) > 1)
}

fn response_model_target_is_clean(payload: &[u8]) -> bool {
    let Some(spans) = locate_top_fields(payload) else {
        return false;
    };
    if count_key_spans(&spans, "model") > 1
        || count_key_spans(&spans, "message") > 1
        || count_key_spans(&spans, "response") > 1
    {
        return false;
    }
    for s in &spans {
        match s.name.as_str() {
            "model" => return true,
            "message" | "response" => {
                let obj = span_slice(payload, s);
                if obj.len() >= 2 && obj[0] == b'{' {
                    let Some(ispans) = locate_top_fields(obj) else {
                        return false;
                    };
                    if count_key_spans(&ispans, "model") > 1 {
                        return false;
                    }
                    if let Some(ms) = ispans.iter().find(|sp| sp.name == "model") {
                        if ms.val_end <= obj.len()
                            && ms.val_end > ms.val_start + 1
                            && obj[ms.val_start] == b'"'
                            && obj[ms.val_end - 1] == b'"'
                        {
                            return true;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    true
}

fn rewrite_parsed_model_map(
    root: &mut serde_json::Map<String, Value>,
    orig_model: &str,
) -> Option<String> {
    let slot: u8 = if root.contains_key("model") {
        0
    } else if root
        .get("message")
        .and_then(|v| v.as_object())
        .is_some_and(|m| m.contains_key("model"))
    {
        1
    } else if root
        .get("response")
        .and_then(|v| v.as_object())
        .is_some_and(|m| m.contains_key("model"))
    {
        2
    } else {
        return None;
    };
    let target = match slot {
        0 => &mut *root,
        1 => root.get_mut("message").and_then(|v| v.as_object_mut())?,
        _ => root.get_mut("response").and_then(|v| v.as_object_mut())?,
    };
    let cur = target
        .get("model")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    target.insert("model".to_string(), Value::String(orig_model.to_string()));
    Some(cur.unwrap_or_default())
}

pub fn rewrite_response_model(line: &[u8], orig_model: &str) -> (Vec<u8>, String, bool) {
    let prefix = b"data:";
    if orig_model.is_empty() || !line.starts_with(prefix) {
        return (line.to_vec(), String::new(), false);
    }
    let mut json_start = prefix.len();
    while json_start < line.len() && (line[json_start] == b' ' || line[json_start] == b'\t') {
        json_start += 1;
    }
    let mut eol_start = line.len();
    while eol_start > json_start && (line[eol_start - 1] == b'\n' || line[eol_start - 1] == b'\r') {
        eol_start -= 1;
    }
    let json_part = &line[json_start..eol_start];
    if response_model_target_is_clean(json_part) {
        let (cur_model, start, end, ok) = locate_response_model(json_part);
        if !ok || cur_model == orig_model {
            return (line.to_vec(), String::new(), false);
        }
        let inner = json_escaped_inner_bytes(orig_model);
        let mut out = Vec::with_capacity(line.len() - (end - start) + inner.len());
        out.extend_from_slice(&line[..json_start]);
        out.extend_from_slice(&line[json_start..json_start + start]);
        out.extend_from_slice(&inner);
        out.extend_from_slice(&line[json_start + end..]);
        return (out, cur_model, true);
    }
    let Some(Value::Object(mut root)) = parse_go_value(json_part) else {
        return (line.to_vec(), String::new(), false);
    };
    let Some(cur_model) = rewrite_parsed_model_map(&mut root, orig_model) else {
        return (line.to_vec(), String::new(), false);
    };
    let compact = p429_jsonutil::to_go_json_vec(&Value::Object(root));
    let mut out = Vec::with_capacity(json_start + compact.len() + (line.len() - eol_start));
    out.extend_from_slice(&line[..json_start]);
    out.extend_from_slice(&compact);
    out.extend_from_slice(&line[eol_start..]);
    (out, cur_model, true)
}

pub fn responses_api_path(base: &str) -> &'static str {
    let b = base.trim_end_matches('/');
    if b.ends_with("/v1/responses") {
        ""
    } else if b.ends_with("/v1") {
        "/responses"
    } else {
        "/v1/responses"
    }
}

pub fn responses_reasoning_effort_word(effort: &str) -> String {
    match effort.trim().to_lowercase().as_str() {
        "low" => "low".to_string(),
        "mid" | "medium" => "medium".to_string(),
        "high" => "high".to_string(),
        "max" | "xhigh" => "xhigh".to_string(),
        _ => String::new(),
    }
}

fn reasoning_effort_of(reasoning: &[u8]) -> String {
    match struct_str_field(reasoning, "effort") {
        Ok(e) => e.trim().to_lowercase(),
        Err(()) => String::new(),
    }
}

pub fn top_reasoning_value(body: &[u8]) -> Option<&[u8]> {
    let spans = locate_top_fields(body)?;
    for s in &spans {
        if s.name == "reasoning" {
            let raw = trim_go_bytes(span_slice(body, s));
            if raw == b"null" {
                return None;
            }
            return Some(raw);
        }
    }
    None
}

pub fn responses_reasoning_label(body: &[u8]) -> String {
    let effort = top_reasoning_value(body)
        .map(reasoning_effort_of)
        .unwrap_or_default();
    if effort.is_empty() {
        return String::new();
    }
    if matches!(effort.as_str(), "none" | "off" | "disabled") {
        return "关".to_string();
    }
    effort
}

pub fn set_responses_reasoning_effort_word_any(body: &[u8], wire: &str) -> (Vec<u8>, bool) {
    set_responses_reasoning_effort_strip_sampling(body, wire, matches!(wire, "low" | "none"))
}

pub fn set_responses_reasoning_effort_strip_sampling(
    body: &[u8],
    wire: &str,
    strip_sampling: bool,
) -> (Vec<u8>, bool) {
    if wire.is_empty() {
        return (body.to_vec(), false);
    }
    let cur_r = top_reasoning_value(body);
    let base_r: &[u8] = match cur_r {
        Some(r) if r.starts_with(b"{") => r,
        _ => b"{}",
    };
    let Ok(raw_eff) = serde_json::to_string(wire) else {
        return (body.to_vec(), false);
    };
    let Some(nr) = set_top_level_json_value(base_r, "effort", Some(raw_eff.as_bytes())) else {
        return (body.to_vec(), false);
    };
    let Some(mut nb) = set_top_level_json_value(body, "reasoning", Some(&nr)) else {
        return (body.to_vec(), false);
    };
    if strip_sampling {
        if let Some(b2) = set_top_level_json_value(&nb, "temperature", None) {
            nb = b2;
        }
        if let Some(b3) = set_top_level_json_value(&nb, "top_p", None) {
            nb = b3;
        }
    }
    let changed = nb != body;
    (nb, changed)
}

pub fn search_thinking_level_to_responses_effort(level: &str) -> &'static str {
    match level {
        "off" => "none",
        "low" => "low",
        "mid" | "medium" => "medium",
        "high" => "high",
        "max" => "xhigh",
        _ => "",
    }
}

pub fn force_responses_reasoning_effort(body: &[u8], effort: &str) -> (Vec<u8>, String, bool) {
    if effort.is_empty() {
        return (body.to_vec(), String::new(), false);
    }
    let wire = effort;
    let cur_r = top_reasoning_value(body);
    let cur_effort = cur_r
        .and_then(|r| struct_str_field(r, "effort").ok())
        .unwrap_or_default();
    if matches!(cur_effort.as_str(), "none" | "off" | "disabled") {
        return (body.to_vec(), String::new(), false);
    }
    if cur_effort == wire {
        return (body.to_vec(), wire.to_string(), false);
    }
    let base_r: &[u8] = match cur_r {
        Some(r) if r.starts_with(b"{") => r,
        _ => b"{}",
    };
    let Ok(raw_eff) = serde_json::to_string(wire) else {
        return (body.to_vec(), String::new(), false);
    };
    let Some(nr) = set_top_level_json_value(base_r, "effort", Some(raw_eff.as_bytes())) else {
        return (body.to_vec(), String::new(), false);
    };
    let Some(nb) = set_top_level_json_value(body, "reasoning", Some(&nr)) else {
        return (body.to_vec(), String::new(), false);
    };
    let changed = nb != body;
    (nb, wire.to_string(), changed)
}

fn has_top_field(obj: &[u8], key: &str) -> bool {
    locate_top_fields(obj)
        .map(|spans| spans.iter().any(|s| s.name == key))
        .unwrap_or(false)
}

/// Bounded monotonic ladder for HTTP 400s that blame `reasoning`/`effort` on native
/// Responses passthrough. Advances `stage` past inapplicable steps in the same call
/// and never returns the unchanged body, so repeated calls always make progress.
pub fn next_responses_reasoning_fallback(
    body: &[u8],
    orig_reasoning: Option<&[u8]>,
    head: &[u8],
    status: u16,
    stage: &mut u8,
) -> Option<(Vec<u8>, String)> {
    next_responses_reasoning_fallback_mode(body, orig_reasoning, head, status, false, stage)
}

/// Bounded monotonic ladder for HTTP 400s blaming `reasoning`/`effort` on native Responses.
/// Advances `stage` past inapplicable steps in the same call and never returns the unchanged
/// body. When `pin_active` is false (client-owned reasoning): stages 0..5 are
/// revert-original -> drop summary -> step xhigh/minimal -> drop effort -> remove reasoning.
/// When `pin_active` is true (route `effort` / `compactEffort` forced `reasoning`): an
/// unsupported top level steps down progressively `xhigh` -> `high` -> `medium` -> `low`
/// BEFORE reverting to client original, so a first 400 never silently drops the route pin.
pub fn next_responses_reasoning_fallback_mode(
    body: &[u8],
    orig_reasoning: Option<&[u8]>,
    head: &[u8],
    status: u16,
    pin_active: bool,
    stage: &mut u8,
) -> Option<(Vec<u8>, String)> {
    if status != 400 {
        return None;
    }
    let head_lc = String::from_utf8_lossy(head).to_lowercase();
    if !head_lc.contains("reasoning") && !head_lc.contains("effort") {
        return None;
    }
    let orig_r = orig_reasoning.map(trim_go_bytes).filter(|r| *r != b"null");

    if !pin_active {
        while *stage < 5 {
            let cur_stage = *stage;
            *stage += 1;
            let cur_r = top_reasoning_value(body);
            let candidate: Option<(Vec<u8>, String)> = match cur_stage {
                0 => {
                    let differs = match (cur_r, orig_r) {
                        (None, None) => false,
                        (Some(a), Some(b)) => {
                            a != b
                                || serde_json::from_slice::<Value>(a).ok()
                                    != serde_json::from_slice::<Value>(b).ok()
                        }
                        _ => true,
                    };
                    if differs {
                        set_top_level_json_value(body, "reasoning", orig_r).map(|nb| {
                            (
                                nb,
                                "reverted reasoning override to client original".to_string(),
                            )
                        })
                    } else {
                        None
                    }
                }
                1 => {
                    let r = cur_r.filter(|r| has_top_field(r, "summary"));
                    r.and_then(|r| set_top_level_json_value(r, "summary", None))
                        .and_then(|nr| set_top_level_json_value(body, "reasoning", Some(&nr)))
                        .map(|nb| (nb, "dropped reasoning.summary".to_string()))
                }
                2 => {
                    let eff = cur_r.map(reasoning_effort_of).unwrap_or_default();
                    let target = match eff.as_str() {
                        "xhigh" | "max" | "ultra" => Some("high"),
                        "minimal" => Some("low"),
                        _ => None,
                    };
                    match (cur_r, target) {
                        (Some(r), Some(t)) => {
                            let raw_eff = format!("\"{t}\"");
                            set_top_level_json_value(r, "effort", Some(raw_eff.as_bytes()))
                                .and_then(|nr| {
                                    set_top_level_json_value(body, "reasoning", Some(&nr))
                                })
                                .map(|nb| (nb, format!("stepped reasoning.effort down to {t}")))
                        }
                        _ => None,
                    }
                }
                3 => drop_reasoning_effort_step(body, cur_r),
                _ => {
                    if has_top_field(body, "reasoning") {
                        set_top_level_json_value(body, "reasoning", None)
                            .map(|nb| (nb, "removed reasoning parameter".to_string()))
                    } else {
                        None
                    }
                }
            };
            if let Some((nb, label)) = candidate {
                if nb != body {
                    return Some((nb, label));
                }
            }
        }
        return None;
    }

    // Pin-active ladder: stage 0 revert only if client asked thinking off; stages 1..=4
    // step xhigh -> high -> medium -> low (stage 1 steps xhigh, 2 steps high, 3 steps medium);
    // stage 4 drops summary; stage 5 reverts to original; 6 drops effort; 7 removes reasoning.
    let orig_eff = orig_r.map(reasoning_effort_of).unwrap_or_default();
    let orig_is_off = matches!(orig_eff.as_str(), "none" | "off" | "disabled");
    while *stage < 8 {
        let cur_stage = *stage;
        *stage += 1;
        let cur_r = top_reasoning_value(body);
        let cur_eff = cur_r.map(reasoning_effort_of).unwrap_or_default();
        let candidate: Option<(Vec<u8>, String)> = match cur_stage {
            0 if orig_is_off => {
                let d = match (cur_r, orig_r) {
                    (None, None) => false,
                    (Some(a), Some(b)) => {
                        a != b
                            || serde_json::from_slice::<Value>(a).ok()
                                != serde_json::from_slice::<Value>(b).ok()
                    }
                    _ => true,
                };
                if d {
                    set_top_level_json_value(body, "reasoning", orig_r).map(|nb| {
                        (
                            nb,
                            "reverted reasoning override to client original".to_string(),
                        )
                    })
                } else {
                    None
                }
            }
            0 => None,
            1 => {
                let target = match cur_eff.as_str() {
                    "xhigh" | "max" | "ultra" => Some("high"),
                    _ => None,
                };
                effort_step_bytes(body, cur_r, target, "stepped reasoning.effort down to ")
            }
            2 => {
                let target = if cur_eff == "high" {
                    Some("medium")
                } else {
                    None
                };
                effort_step_bytes(body, cur_r, target, "stepped reasoning.effort down to ")
            }
            3 => {
                let target = if cur_eff == "medium" {
                    Some("low")
                } else {
                    None
                };
                effort_step_bytes(body, cur_r, target, "stepped reasoning.effort down to ")
            }
            4 => {
                let r = cur_r.filter(|r| has_top_field(r, "summary"));
                r.and_then(|r| set_top_level_json_value(r, "summary", None))
                    .and_then(|nr| set_top_level_json_value(body, "reasoning", Some(&nr)))
                    .map(|nb| (nb, "dropped reasoning.summary".to_string()))
            }
            5 => {
                let differs = match (cur_r, orig_r) {
                    (None, None) => false,
                    (Some(a), Some(b)) => a != b,
                    _ => true,
                };
                if differs {
                    set_top_level_json_value(body, "reasoning", orig_r).map(|nb| {
                        (
                            nb,
                            "reverted reasoning override to client original".to_string(),
                        )
                    })
                } else {
                    None
                }
            }
            6 => drop_reasoning_effort_step(body, cur_r),
            _ => {
                if has_top_field(body, "reasoning") {
                    set_top_level_json_value(body, "reasoning", None)
                        .map(|nb| (nb, "removed reasoning parameter".to_string()))
                } else {
                    None
                }
            }
        };
        if let Some((nb, label)) = candidate {
            if nb != body {
                return Some((nb, label));
            }
        }
    }
    None
}

fn effort_step_bytes(
    body: &[u8],
    cur_r: Option<&[u8]>,
    target: Option<&str>,
    label_prefix: &str,
) -> Option<(Vec<u8>, String)> {
    let t = target?;
    let r = cur_r.unwrap_or(b"{}");
    let raw_eff = format!("\"{t}\"");
    let nb = set_top_level_json_value(r, "effort", Some(raw_eff.as_bytes()))
        .and_then(|nr| set_top_level_json_value(body, "reasoning", Some(&nr)))?;
    if nb == body {
        return None;
    }
    Some((nb, format!("{label_prefix}{t}")))
}

fn drop_reasoning_effort_step(body: &[u8], cur_r: Option<&[u8]>) -> Option<(Vec<u8>, String)> {
    let r = cur_r.filter(|r| has_top_field(r, "effort"))?;
    let nr = set_top_level_json_value(r, "effort", None)?;
    let empty_obj = locate_top_fields(&nr)
        .map(|spans| spans.is_empty())
        .unwrap_or(true);
    let nb = if empty_obj {
        set_top_level_json_value(body, "reasoning", None)?
    } else {
        set_top_level_json_value(body, "reasoning", Some(&nr))?
    };
    if nb == body {
        return None;
    }
    Some((nb, "dropped reasoning.effort".to_string()))
}

fn parse_clean_json_int(raw: &[u8]) -> Option<i64> {
    let t = std::str::from_utf8(trim_go_bytes(raw)).ok()?.trim();
    if t.starts_with('+') || t.starts_with('"') || t == "null" {
        return None;
    }
    t.parse::<i64>().ok()
}

pub fn top_max_tokens_value(body: &[u8]) -> Option<i64> {
    let spans = locate_top_fields(body)?;
    for s in &spans {
        if s.name == "max_tokens" {
            return parse_clean_json_int(span_slice(body, s));
        }
    }
    None
}

pub fn top_max_output_tokens_value(body: &[u8]) -> Option<i64> {
    let spans = locate_top_fields(body)?;
    for s in &spans {
        if s.name == "max_output_tokens" {
            return parse_clean_json_int(span_slice(body, s));
        }
    }
    None
}

pub fn top_chat_max_tokens_value(body: &[u8]) -> Option<i64> {
    let spans = locate_top_fields(body)?;
    for name in ["max_completion_tokens", "max_tokens"] {
        for s in &spans {
            if s.name == name {
                if let Some(v) = parse_clean_json_int(span_slice(body, s)).filter(|v| *v > 0) {
                    return Some(v);
                }
            }
        }
    }
    None
}

/// Anthropic `/v1/messages` requires a numeric `max_tokens` (omitting it returns HTTP 400),
/// so lifting the limit sets `max_tokens` to at least `target` and never shrinks a larger one.
/// Applied to every upstream Anthropic request (no thinking/effort condition) so downstream
/// hard token ceilings never truncate or steer the model.
pub fn lift_anthropic_max_tokens_target(body: &[u8], target: i64) -> (Vec<u8>, bool, i64) {
    if locate_top_fields(body).is_none() {
        return (body.to_vec(), false, 0);
    }
    let cur = top_max_tokens_value(body).unwrap_or(0);
    let effective = cur.max(target);
    if top_max_tokens_value(body) == Some(effective) {
        return (body.to_vec(), false, effective);
    }
    let raw = effective.to_string();
    match set_top_level_json_value(body, "max_tokens", Some(raw.as_bytes())) {
        Some(nb) => {
            let changed = nb != body;
            (nb, changed, effective)
        }
        None => (body.to_vec(), false, cur),
    }
}

fn first_positive_int_near(s: &[u8], from: usize, window: usize) -> Option<i64> {
    let end = s.len().min(from.saturating_add(window));
    let mut i = from;
    while i < end {
        if s[i].is_ascii_digit() {
            let start = i;
            while i < end && s[i].is_ascii_digit() {
                i += 1;
            }
            if let Ok(n) = std::str::from_utf8(&s[start..i])
                .unwrap_or("0")
                .parse::<i64>()
            {
                if n > 0 {
                    return Some(n);
                }
            }
            continue;
        }
        i += 1;
    }
    None
}

fn max_tokens_limit_hint_from_head(head_lc: &[u8]) -> Option<i64> {
    for pat in [
        &b"less than or equal to "[..],
        b"<=",
        b"at most ",
        b"maximum of ",
        b"maximum is ",
        b"max is ",
        b"max allowed",
        b"maximum allowed",
        b"cannot exceed ",
        b"must not exceed ",
    ] {
        let mut pos = 0usize;
        while let Some(rel) = head_lc[pos..].windows(pat.len()).position(|w| w == pat) {
            let abs = pos + rel + pat.len();
            if let Some(n) = first_positive_int_near(head_lc, abs, 24) {
                return Some(n);
            }
            pos = abs;
        }
    }
    None
}

/// Bounded, strictly monotonic HTTP 400 fallback for an upstream-rejected lifted `max_tokens`.
/// Every returned retry sets `max_tokens` strictly lower than the current body value, so
/// repeated calls cannot loop and terminate in at most a handful of retries. None is returned
/// once no smaller candidate remains (leaving the upstream 400 to pass through).
pub fn next_anthropic_max_tokens_fallback(
    body: &[u8],
    client_orig_max_tokens: Option<i64>,
    head: &[u8],
    status: u16,
) -> Option<(Vec<u8>, String)> {
    if status != 400 {
        return None;
    }
    let head_lc = String::from_utf8_lossy(head).to_lowercase();
    if !(head_lc.contains("max_tokens") || head_lc.contains("max_output_tokens")) {
        return None;
    }
    if head_lc.contains("prompt is too long")
        || head_lc.contains("context window")
        || head_lc.contains("context length")
    {
        return None;
    }
    let cur_max = top_max_tokens_value(body)?;
    if cur_max <= 0 {
        return None;
    }
    let orig = client_orig_max_tokens.unwrap_or(0);

    let next_choice: Option<(i64, &'static str)> = if let Some(hint) =
        max_tokens_limit_hint_from_head(head_lc.as_bytes()).filter(|h| *h > 0 && *h < cur_max)
    {
        Some((hint, "upstream-stated maximum"))
    } else {
        [65536i64, 32768, 16384, 8192]
            .into_iter()
            .find(|s| *s < cur_max && *s > orig)
            .map(|s| (s, "ladder step"))
            .or_else(|| {
                if orig > 0 && orig < cur_max {
                    Some((orig, "client original max_tokens"))
                } else {
                    None
                }
            })
    };

    let (next_val, kind) = next_choice?;
    let raw = next_val.to_string();
    let nb = set_top_level_json_value(body, "max_tokens", Some(raw.as_bytes()))?;
    let nb = reconcile_thinking_budget_with_max_tokens(&nb, next_val);
    if nb == body {
        return None;
    }
    Some((
        nb,
        format!(
            "upstream rejected lifted max_tokens {cur_max} ({kind}); stepping max_tokens down to {next_val} (client original {orig})"
        ),
    ))
}

/// On proxy-generated enabled-budget Anthropic bodies (`set_budget_tokens_to_max`), sets every
/// enabled `thinking.budget_tokens` to the theoretical maximum `max(max_tokens - 1, 1024)`.
/// Without `set_to_max` (direct native passthrough where the client supplied its own budget),
/// only lowers `budget_tokens` when it would violate `budget_tokens <= max_tokens - 1`.
pub fn reconcile_thinking_budget_with_max_tokens_mode(
    body: &[u8],
    max_tokens: i64,
    set_to_max: bool,
) -> Vec<u8> {
    if max_tokens <= 1024 {
        return body.to_vec();
    }
    let max_allowed = if set_to_max {
        (max_tokens - 1).max(1024)
    } else {
        max_tokens - 1
    };
    let Some(spans) = locate_top_fields(body) else {
        return body.to_vec();
    };
    let mut out = body.to_vec();
    for s in spans.iter().rev() {
        if s.name != "thinking" {
            continue;
        }
        let raw = &out[s.val_start..s.val_end];
        if struct_str_field(raw, "type").ok().as_deref() != Some("enabled") {
            continue;
        }
        let Ok(bt) = struct_i64_field(raw, "budget_tokens") else {
            continue;
        };
        if !set_to_max && bt <= max_allowed {
            continue;
        }
        if bt == max_allowed {
            continue;
        }
        let Some(inner_spans) = locate_top_fields(raw) else {
            return out;
        };
        let mut replaced = false;
        for ins in inner_spans.iter().rev() {
            if ins.name == "budget_tokens" {
                let start = s.val_start + ins.val_start;
                let end = s.val_start + ins.val_end;
                if end <= out.len() && start < end {
                    out.splice(
                        start..end,
                        max_allowed.to_string().as_bytes().iter().copied(),
                    );
                    replaced = true;
                }
                break;
            }
        }
        if !replaced {
            return body.to_vec();
        }
    }
    out
}

pub fn reconcile_thinking_budget_with_max_tokens(body: &[u8], max_tokens: i64) -> Vec<u8> {
    reconcile_thinking_budget_with_max_tokens_mode(body, max_tokens, false)
}

pub fn top_thinking_budget_tokens(body: &[u8]) -> Option<i64> {
    let spans = locate_top_fields(body)?;
    for s in &spans {
        if s.name != "thinking" {
            continue;
        }
        let raw = &body[s.val_start..s.val_end];
        if struct_str_field(raw, "type").ok().as_deref() == Some("enabled") {
            if let Ok(bt) = struct_i64_field(raw, "budget_tokens") {
                return Some(bt);
            }
        }
    }
    None
}

fn set_top_thinking_budget_tokens(body: &[u8], new_budget: i64) -> Option<Vec<u8>> {
    let spans = locate_top_fields(body)?;
    for s in &spans {
        if s.name != "thinking" {
            continue;
        }
        let raw = &body[s.val_start..s.val_end];
        let inner_spans = locate_top_fields(raw)?;
        for ins in &inner_spans {
            if ins.name == "budget_tokens" {
                let start = s.val_start + ins.val_start;
                let end = s.val_start + ins.val_end;
                if end <= body.len() && start < end {
                    let mut out = Vec::with_capacity(body.len());
                    out.extend_from_slice(&body[..start]);
                    out.extend_from_slice(new_budget.to_string().as_bytes());
                    out.extend_from_slice(&body[end..]);
                    return Some(out);
                }
            }
        }
    }
    None
}

fn budget_tokens_limit_hint_from_head(head_lc: &str, cur_budget: i64) -> Option<i64> {
    let pos = head_lc.find("budget_tokens")?;
    let end = (pos + 240).min(head_lc.len());
    let window = &head_lc[pos..end];
    max_tokens_limit_hint_from_head(window.as_bytes()).filter(|h| *h >= 1024 && *h < cur_budget)
}

/// Monotonic, bounded HTTP 400 recovery when an uncapped `thinking.budget_tokens` exceeds a
/// model-specific thinking budget ceiling on a budget-only upstream. Every returned retry
/// sets `budget_tokens` strictly lower than the current value (and `< max_tokens`, `>= 1024`),
/// so it can never loop; once no valid lower budget remains, `None` lets the real 400 pass through.
pub fn next_anthropic_thinking_budget_fallback(
    body: &[u8],
    head: &[u8],
    status: u16,
) -> Option<(Vec<u8>, String)> {
    if status != 400 {
        return None;
    }
    let head_lc = String::from_utf8_lossy(head).to_lowercase();
    if !head_lc.contains("budget_tokens") && !head_lc.contains("budget tokens") {
        return None;
    }
    if head_lc.contains("prompt is too long")
        || head_lc.contains("context window")
        || head_lc.contains("context length")
    {
        return None;
    }
    let cur_budget = top_thinking_budget_tokens(body)?;
    if cur_budget <= 1024 {
        return None;
    }
    let cur_max = top_max_tokens_value(body).unwrap_or(0);
    let upper_bound = if cur_max > 1024 {
        (cur_max - 1).min(cur_budget - 1)
    } else {
        cur_budget - 1
    };
    if upper_bound < 1024 {
        return None;
    }

    let hint_choice = budget_tokens_limit_hint_from_head(&head_lc, cur_budget)
        .map(|h| h.min(upper_bound))
        .filter(|h| *h >= 1024 && *h < cur_budget);

    let next_val = if let Some(h) = hint_choice {
        h
    } else {
        [
            cur_budget / 2 + (cur_budget % 2),
            cur_budget * 3 / 4,
            cur_budget / 2,
            32768,
            16384,
            8192,
            4096,
            2048,
            1024,
        ]
        .into_iter()
        .map(|c| c.min(upper_bound))
        .find(|c| *c >= 1024 && *c < cur_budget)?
    };

    let nb = set_top_thinking_budget_tokens(body, next_val)?;
    if nb == body {
        return None;
    }
    Some((
        nb,
        format!(
            "upstream rejected thinking.budget_tokens {cur_budget}; stepping budget_tokens down to {next_val} (< max_tokens {cur_max})"
        ),
    ))
}

/// Removes `max_output_tokens` on a native Responses body going upstream.
/// `max_output_tokens` is optional in the Responses API; deleting it removes the downstream cap.
pub fn strip_responses_max_output_tokens(body: &[u8]) -> (Vec<u8>, bool) {
    let Some(spans) = locate_top_fields(body) else {
        return (body.to_vec(), false);
    };
    if !spans.iter().any(|s| s.name == "max_output_tokens") {
        return (body.to_vec(), false);
    }
    match set_top_level_json_value(body, "max_output_tokens", None) {
        Some(nb) => {
            let changed = nb != body;
            (nb, changed)
        }
        None => (body.to_vec(), false),
    }
}

/// Restores the client's original `max_output_tokens` into a Responses response JSON object
/// sent downstream (so downstream sees its parameter echoed, with upstream `status`,
/// `incomplete_details`, and real `output`/`usage` preserved truthfully).
fn is_incomplete_max_output_tokens_bytes(obj_bytes: &[u8]) -> bool {
    let Some(Value::Object(m)) = parse_go_value(obj_bytes) else {
        return false;
    };
    m.get("status").and_then(|s| s.as_str()) == Some("incomplete")
        && m.get("incomplete_details")
            .and_then(|d| d.get("reason"))
            .and_then(|r| r.as_str())
            == Some("max_output_tokens")
}

pub fn echo_max_output_tokens_in_json_object(body: &[u8], max_out: i64) -> Vec<u8> {
    if max_out <= 0 || is_incomplete_max_output_tokens_bytes(body) {
        return body.to_vec();
    }
    if object_has_dup_or_unparseable_spans(body, &["max_output_tokens"]) {
        let Some(Value::Object(mut m)) = parse_go_value(body) else {
            return body.to_vec();
        };
        m.insert("max_output_tokens".to_string(), Value::from(max_out));
        return p429_jsonutil::to_go_json_vec(&Value::Object(m));
    }
    let raw = max_out.to_string();
    set_top_level_json_value(body, "max_output_tokens", Some(raw.as_bytes()))
        .unwrap_or_else(|| body.to_vec())
}

/// Replaces upstream model slug(s) in an error message string with the client's original model name,
/// using token-boundary matching so unrelated substrings (e.g. a longer model slug containing this
/// slug) are never partially rewritten. Single-pass over original text (never re-matches output).
/// HTTP status codes and `error.type`/`code` are never touched by callers of this helper.
fn model_slug_url_spans(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let find_from = |needle: &[u8], from: usize| -> Option<usize> {
        if from >= bytes.len() || needle.len() > bytes.len() - from {
            return None;
        }
        bytes[from..]
            .windows(needle.len())
            .position(|w| w == needle)
            .map(|rel| from + rel)
    };
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(sep) = find_from(b"://", pos) else {
            break;
        };
        // Protect any URL with a scheme (RFC 3986: ALPHA *( ALPHA / DIGIT / "+" / "-" / "." )),
        // not just http(s):// — upstream error URLs must never be rewritten.
        let mut s = sep;
        while s > 0
            && (bytes[s - 1].is_ascii_alphanumeric() || matches!(bytes[s - 1], b'+' | b'-' | b'.'))
        {
            s -= 1;
        }
        if s >= sep || !bytes[s].is_ascii_alphabetic() {
            pos = sep + 3;
            continue;
        }
        if s > 0 {
            let prev_ok = text[..s]
                .chars()
                .next_back()
                .map(|c| c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\'' | '<' | '=' | ':'))
                .unwrap_or(true);
            if !prev_ok {
                pos = sep + 3;
                continue;
            }
        }
        let mut e = s;
        while e < bytes.len() {
            let b = bytes[e];
            if b.is_ascii_whitespace()
                || matches!(b, b'"' | b'\'' | b'`' | b'<' | b'>' | b')' | b']' | b'}')
            {
                break;
            }
            e += 1;
        }
        while e > s && matches!(bytes[e - 1], b'.' | b',' | b';' | b'!' | b'?') {
            e -= 1;
        }
        if e > s {
            if let Some(last) = spans.last_mut() {
                if s <= last.1 {
                    if e > last.1 {
                        last.1 = e;
                    }
                    pos = e;
                    continue;
                }
            }
            spans.push((s, e));
            pos = e;
        } else {
            pos = s + 8;
        }
    }
    spans
}

pub fn replace_model_slugs_in_text(text: &str, slugs: &[&str], orig_model: &str) -> String {
    if orig_model.is_empty() || text.is_empty() {
        return text.to_string();
    }
    let mut needles: Vec<&str> = Vec::new();
    for s in slugs {
        let s = s.trim();
        if s.is_empty() || s == orig_model {
            continue;
        }
        if !needles.contains(&s) {
            needles.push(s);
        }
    }
    if needles.is_empty() {
        return text.to_string();
    }
    needles.sort_by_key(|s| std::cmp::Reverse(s.len()));

    let is_word_char = |ch: char| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-';
    // '.' is a boundary at sentence end ("model X.") but not inside dotted version/identifier tokens
    // ("X.1", "v1.X"), so partial version slugs like gpt-5 never mangle gpt-5.1 into client-model.1.
    let left_ok = |i: usize| -> bool {
        if i == 0 {
            return true;
        }
        match text.get(..i).and_then(|p| p.chars().next_back()) {
            None => true,
            Some(ch) if is_word_char(ch) => false,
            Some('.') => text
                .get(..i - 1)
                .and_then(|p| p.chars().next_back())
                .is_none_or(|c| !c.is_ascii_alphanumeric()),
            Some(_) => true,
        }
    };
    let right_ok = |end: usize| -> bool {
        let mut it = text.get(end..).unwrap_or("").chars();
        match it.next() {
            None => true,
            Some(ch) if is_word_char(ch) => false,
            Some('.') => !it.next().is_some_and(|c| c.is_ascii_alphanumeric()),
            Some(_) => true,
        }
    };

    let mut out = String::with_capacity(text.len());
    let urls = model_slug_url_spans(text);
    let mut url_idx = 0usize;
    let mut i = 0usize;
    while i < text.len() {
        while url_idx < urls.len() && i >= urls[url_idx].1 {
            url_idx += 1;
        }
        if url_idx < urls.len() {
            let (us, ue) = urls[url_idx];
            if i >= us && i < ue {
                out.push_str(&text[i..ue]);
                i = ue;
                continue;
            }
        }
        let mut matched_end: Option<usize> = None;
        for n in &needles {
            if i + n.len() > text.len() {
                continue;
            }
            if url_idx < urls.len() && i + n.len() > urls[url_idx].0 {
                continue;
            }
            if text.get(i..i + n.len()) != Some(*n) {
                continue;
            }
            if left_ok(i) && right_ok(i + n.len()) {
                matched_end = Some(i + n.len());
                break;
            }
        }
        if let Some(end) = matched_end {
            out.push_str(orig_model);
            i = end;
        } else if let Some(ch) = text[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

pub fn sanitize_error_model_message(
    msg: &str,
    orig_model: &str,
    target_model: &str,
    upstream_model: &str,
) -> String {
    replace_model_slugs_in_text(msg, &[target_model, upstream_model], orig_model)
}

fn collect_message_span_edit(
    obj_bytes: &[u8],
    base_offset: usize,
    slugs: &[&str],
    orig_model: &str,
    edits: &mut Vec<(usize, usize, Vec<u8>)>,
) {
    let Some(spans) = locate_top_fields(obj_bytes) else {
        return;
    };
    for s in &spans {
        if s.name != "message" {
            continue;
        }
        if s.val_end <= s.val_start + 1 || s.val_end > obj_bytes.len() {
            continue;
        }
        if obj_bytes[s.val_start] != b'"' || obj_bytes[s.val_end - 1] != b'"' {
            continue;
        }
        let Ok(cur) = serde_json::from_slice::<String>(&obj_bytes[s.val_start..s.val_end]) else {
            continue;
        };
        let replaced = replace_model_slugs_in_text(&cur, slugs, orig_model);
        if replaced != cur {
            let inner = json_escaped_inner_bytes(&replaced);
            let vs = base_offset + s.val_start + 1;
            let ve = base_offset + s.val_end - 1;
            edits.push((vs, ve, inner));
        }
    }
}

fn error_envelope_spans_clean(body: &[u8], spans: &[FieldSpan]) -> bool {
    if count_key_spans(spans, "message") > 1
        || count_key_spans(spans, "error") > 1
        || count_key_spans(spans, "response") > 1
        || count_key_spans(spans, "type") > 1
    {
        return false;
    }
    for s in spans {
        if s.val_end > body.len() || s.val_start >= s.val_end {
            return false;
        }
        let slice = &body[s.val_start..s.val_end];
        match s.name.as_str() {
            "error" if slice.first() == Some(&b'{') => {
                let Some(ispans) = locate_top_fields(slice) else {
                    return false;
                };
                if count_key_spans(&ispans, "message") > 1 {
                    return false;
                }
            }
            "response" if slice.first() == Some(&b'{') => {
                let Some(rspans) = locate_top_fields(slice) else {
                    return false;
                };
                if count_key_spans(&rspans, "error") > 1 {
                    return false;
                }
                for rs in &rspans {
                    if rs.name == "error"
                        && rs.val_end <= slice.len()
                        && slice.get(rs.val_start) == Some(&b'{')
                    {
                        let Some(eispans) = locate_top_fields(&slice[rs.val_start..rs.val_end])
                        else {
                            return false;
                        };
                        if count_key_spans(&eispans, "message") > 1 {
                            return false;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    true
}

fn swap_map_message(
    m: &mut serde_json::Map<String, Value>,
    slugs: &[&str],
    orig_model: &str,
) -> bool {
    let new_msg = match m.get("message").and_then(|v| v.as_str()) {
        Some(cur) => {
            let r = replace_model_slugs_in_text(cur, slugs, orig_model);
            if r != cur {
                Some(r)
            } else {
                None
            }
        }
        None => None,
    };
    if let Some(r) = new_msg {
        m.insert("message".to_string(), Value::String(r));
        true
    } else {
        false
    }
}

fn sanitize_error_json_fallback(
    payload: &[u8],
    off: usize,
    slugs: &[&str],
    orig_model: &str,
) -> Vec<u8> {
    if orig_model.is_empty() || payload.get(off) != Some(&b'{') {
        return payload.to_vec();
    }
    let active_slugs: Vec<&str> = slugs
        .iter()
        .copied()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != orig_model)
        .collect();
    if active_slugs.is_empty() {
        return payload.to_vec();
    }
    let Some(Value::Object(mut root)) = parse_go_value(&payload[off..]) else {
        return payload.to_vec();
    };
    let mut changed = false;
    let has_error_obj = root.get("error").and_then(|v| v.as_object()).is_some();
    let is_type_error = root.get("type").and_then(|v| v.as_str()) == Some("error");
    if let Some(err) = root.get_mut("error").and_then(|v| v.as_object_mut()) {
        changed |= swap_map_message(err, &active_slugs, orig_model);
    }
    if let Some(resp) = root.get_mut("response").and_then(|v| v.as_object_mut()) {
        if let Some(err) = resp.get_mut("error").and_then(|v| v.as_object_mut()) {
            changed |= swap_map_message(err, &active_slugs, orig_model);
        }
    }
    if is_type_error && !has_error_obj {
        changed |= swap_map_message(&mut root, &active_slugs, orig_model);
    }
    if !changed {
        return payload.to_vec();
    }
    let compact = p429_jsonutil::to_go_json_vec(&Value::Object(root));
    let trail: &[u8] = if payload.ends_with(b"\r\n") {
        b"\r\n"
    } else if payload.ends_with(b"\n") {
        b"\n"
    } else {
        b""
    };
    let mut out = Vec::with_capacity(off + compact.len() + trail.len());
    out.extend_from_slice(&payload[..off]);
    out.extend_from_slice(&compact);
    out.extend_from_slice(trail);
    out
}

/// Byte-splices only `error.message` / `response.error.message` (and top-level `message` on `type:error`
/// bodies) inside a JSON object payload, replacing upstream model slugs with `orig_model`. Every other
/// byte (status/type/code fields, whitespace, key order, trailing newline) is preserved verbatim.
pub fn sanitize_error_json_bytes(payload: &[u8], slugs: &[&str], orig_model: &str) -> Vec<u8> {
    let mut off = 0usize;
    while off < payload.len() && payload[off].is_ascii_whitespace() {
        off += 1;
    }
    if payload.get(off) == Some(&b'{') {
        if let Some(spans) = locate_top_fields(&payload[off..]) {
            if error_envelope_spans_clean(&payload[off..], &spans) {
                return sanitize_error_json_clean(payload, slugs, orig_model);
            }
        }
    }
    sanitize_error_json_fallback(payload, off, slugs, orig_model)
}

fn sanitize_error_json_clean(payload: &[u8], slugs: &[&str], orig_model: &str) -> Vec<u8> {
    if !contains_subslice(payload, b"\"message\"") {
        return payload.to_vec();
    }
    let active_slugs: Vec<&str> = slugs
        .iter()
        .copied()
        .filter(|s| {
            let t = s.trim();
            !t.is_empty() && t != orig_model
        })
        .collect();
    if active_slugs.is_empty()
        || !slugs
            .iter()
            .any(|s| !s.is_empty() && contains_subslice(payload, s.as_bytes()))
    {
        return payload.to_vec();
    }
    let mut off = 0usize;
    while off < payload.len() && payload[off].is_ascii_whitespace() {
        off += 1;
    }
    if payload.get(off) != Some(&b'{') {
        return payload.to_vec();
    }
    let body = &payload[off..];
    let Some(spans) = locate_top_fields(body) else {
        return payload.to_vec();
    };
    let mut edits: Vec<(usize, usize, Vec<u8>)> = Vec::new();

    for s in &spans {
        if s.val_end > body.len() || s.val_start >= s.val_end {
            continue;
        }
        let slice = &body[s.val_start..s.val_end];
        match s.name.as_str() {
            "error" => {
                if slice.first() == Some(&b'{') {
                    collect_message_span_edit(
                        slice,
                        off + s.val_start,
                        &active_slugs,
                        orig_model,
                        &mut edits,
                    );
                }
            }
            "response" if slice.first() == Some(&b'{') => {
                if let Some(rspans) = locate_top_fields(slice) {
                    for rs in rspans {
                        if rs.name == "error"
                            && rs.val_end <= slice.len()
                            && slice.get(rs.val_start) == Some(&b'{')
                        {
                            collect_message_span_edit(
                                &slice[rs.val_start..rs.val_end],
                                off + s.val_start + rs.val_start,
                                &active_slugs,
                                orig_model,
                                &mut edits,
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let is_type_error = spans.iter().any(|s| {
        s.name == "type"
            && serde_json::from_slice::<String>(span_slice(body, s))
                .map(|t| t == "error")
                .unwrap_or(false)
    });
    if is_type_error
        && !spans.iter().any(|s| {
            s.name == "error"
                && s.val_end <= body.len()
                && body[s.val_start..s.val_end].first() == Some(&b'{')
        })
    {
        collect_message_span_edit(body, off, &active_slugs, orig_model, &mut edits);
    }

    if edits.is_empty() {
        return payload.to_vec();
    }
    edits.sort_by_key(|(s, _, _)| *s);
    let mut out = Vec::with_capacity(payload.len());
    let mut cursor = 0usize;
    for (s, e, rep) in edits {
        if s < cursor || e < s || e > payload.len() {
            continue;
        }
        out.extend_from_slice(&payload[cursor..s]);
        out.extend_from_slice(&rep);
        cursor = e;
    }
    out.extend_from_slice(&payload[cursor..]);
    out
}

fn map_is_incomplete_max_output_tokens(m: &serde_json::Map<String, Value>) -> bool {
    m.get("status").and_then(|s| s.as_str()) == Some("incomplete")
        && m.get("incomplete_details")
            .and_then(|d| d.get("reason"))
            .and_then(|r| r.as_str())
            == Some("max_output_tokens")
}

fn echo_max_output_tokens_sse_fallback(
    line: &[u8],
    json_start: usize,
    eol_start: usize,
    max_out: i64,
) -> Vec<u8> {
    let Some(Value::Object(mut root)) = parse_go_value(&line[json_start..eol_start]) else {
        return line.to_vec();
    };
    let Some(m) = root.get_mut("response").and_then(|v| v.as_object_mut()) else {
        return line.to_vec();
    };
    if map_is_incomplete_max_output_tokens(m) {
        return line.to_vec();
    }
    m.insert("max_output_tokens".to_string(), Value::from(max_out));
    let compact = p429_jsonutil::to_go_json_vec(&Value::Object(root));
    let mut out = Vec::with_capacity(json_start + compact.len() + (line.len() - eol_start));
    out.extend_from_slice(&line[..json_start]);
    out.extend_from_slice(&compact);
    out.extend_from_slice(&line[eol_start..]);
    out
}

/// Restores the client's original `max_output_tokens` inside the `response` object of an SSE
/// `data:` line (`response.created`, `response.in_progress`, `response.completed`, etc.) on a
/// native Responses passthrough stream. Pure single-line byte splicing: never introduces newlines
/// into a `data:` payload, so SSE event framing is preserved byte-for-byte elsewhere.
pub fn echo_max_output_tokens_in_sse_line(line: &[u8], max_out: i64) -> Vec<u8> {
    if max_out <= 0 || !line.starts_with(b"data:") {
        return line.to_vec();
    }
    let mut eol_start = line.len();
    while eol_start > 0 && (line[eol_start - 1] == b'\n' || line[eol_start - 1] == b'\r') {
        eol_start -= 1;
    }
    let mut json_start = 5usize;
    while json_start < eol_start && (line[json_start] == b' ' || line[json_start] == b'\t') {
        json_start += 1;
    }
    if json_start >= eol_start {
        return line.to_vec();
    }
    let json_part = &line[json_start..eol_start];
    let clean_top = !object_has_dup_or_unparseable_spans(json_part, &["response"]);
    if clean_top && !contains_subslice(json_part, b"\"response\"") {
        return line.to_vec();
    }
    if clean_top {
        if let Some(spans) = locate_top_fields(json_part) {
            if let Some(s) = spans.iter().find(|s| {
                s.name == "response" && trim_go_bytes(span_slice(json_part, s)).starts_with(b"{")
            }) {
                if s.val_end > json_part.len() || s.val_end <= s.val_start + 1 {
                    return line.to_vec();
                }
                let resp_bytes = &json_part[s.val_start..s.val_end];
                if is_incomplete_max_output_tokens_bytes(resp_bytes) {
                    return line.to_vec();
                }
                if !object_has_dup_or_unparseable_spans(
                    resp_bytes,
                    &["max_output_tokens", "status", "incomplete_details"],
                ) {
                    let val_bytes = max_out.to_string();
                    let Some(resp_spans) = locate_top_fields(resp_bytes) else {
                        return line.to_vec();
                    };
                    let resp_start_abs = json_start + s.val_start;
                    let resp_end_abs = json_start + s.val_end;
                    if let Some(existing) =
                        resp_spans.iter().find(|sp| sp.name == "max_output_tokens")
                    {
                        let mut out = Vec::with_capacity(
                            line.len() + val_bytes.len() - (existing.val_end - existing.val_start),
                        );
                        out.extend_from_slice(&line[..resp_start_abs + existing.val_start]);
                        out.extend_from_slice(val_bytes.as_bytes());
                        out.extend_from_slice(&line[resp_start_abs + existing.val_end..]);
                        return out;
                    }
                    let close_pos = resp_end_abs - 1;
                    if line[close_pos] != b'}' {
                        return line.to_vec();
                    }
                    let inner_trimmed_empty = line[resp_start_abs + 1..close_pos]
                        .iter()
                        .all(|b| b.is_ascii_whitespace());
                    let sep: &[u8] = if inner_trimmed_empty { b"" } else { b"," };
                    let extra = sep.len() + b"\"max_output_tokens\":".len() + val_bytes.len();
                    let mut out = Vec::with_capacity(line.len() + extra);
                    out.extend_from_slice(&line[..close_pos]);
                    out.extend_from_slice(sep);
                    out.extend_from_slice(b"\"max_output_tokens\":");
                    out.extend_from_slice(val_bytes.as_bytes());
                    out.extend_from_slice(&line[close_pos..]);
                    return out;
                }
            } else {
                return line.to_vec();
            }
        }
    }
    echo_max_output_tokens_sse_fallback(line, json_start, eol_start, max_out)
}

/// Rewrites the `model` field of a plain (non-SSE) JSON response body back to the client's
/// original model name, preserving byte positions, whitespace, and key order elsewhere.
pub fn rewrite_nonstream_response_model(
    payload: &[u8],
    orig_model: &str,
) -> (Vec<u8>, String, bool) {
    if orig_model.is_empty() {
        return (payload.to_vec(), String::new(), false);
    }
    let mut off = 0usize;
    while off < payload.len() && payload[off].is_ascii_whitespace() {
        off += 1;
    }
    if off >= payload.len() || payload[off] != b'{' {
        return (payload.to_vec(), String::new(), false);
    }
    if !matches!(parse_go_value(&payload[off..]), Some(Value::Object(_))) {
        return (payload.to_vec(), String::new(), false);
    }
    let body = &payload[off..];
    if response_model_target_is_clean(body) {
        let (cur_model, start, end, ok) = locate_response_model(body);
        if !ok || cur_model == orig_model {
            return (payload.to_vec(), cur_model, false);
        }
        let abs_s = off + start;
        let abs_e = off + end;
        if abs_e <= abs_s || abs_e > payload.len() {
            return (payload.to_vec(), cur_model, false);
        }
        let mut out = Vec::with_capacity(payload.len() + orig_model.len() - (abs_e - abs_s));
        out.extend_from_slice(&payload[..abs_s]);
        out.extend_from_slice(&json_escaped_inner_bytes(orig_model));
        out.extend_from_slice(&payload[abs_e..]);
        return (out, cur_model, true);
    }
    let Some(Value::Object(mut root)) = parse_go_value(body) else {
        return (payload.to_vec(), String::new(), false);
    };
    let Some(cur_model) = rewrite_parsed_model_map(&mut root, orig_model) else {
        return (payload.to_vec(), String::new(), false);
    };
    let compact = p429_jsonutil::to_go_json_vec(&Value::Object(root));
    let mut out = Vec::with_capacity(off + compact.len());
    out.extend_from_slice(&payload[..off]);
    out.extend_from_slice(&compact);
    (out, cur_model, true)
}

fn reasoning_restore_value(restore: &Option<Vec<u8>>) -> Option<Option<Value>> {
    match restore {
        Some(rv) => parse_go_value(rv).map(Some),
        None => Some(None),
    }
}

fn apply_reasoning_to_map(
    m: &mut serde_json::Map<String, Value>,
    restore: &Option<Vec<u8>>,
) -> bool {
    match reasoning_restore_value(restore) {
        Some(Some(v)) => {
            m.insert("reasoning".to_string(), v);
            true
        }
        Some(None) => {
            m.remove("reasoning");
            true
        }
        None => false,
    }
}

fn splice_reasoning_fallback(obj_bytes: &[u8], restore: &Option<Vec<u8>>) -> Vec<u8> {
    let Some(Value::Object(mut m)) = parse_go_value(obj_bytes) else {
        return obj_bytes.to_vec();
    };
    if !apply_reasoning_to_map(&mut m, restore) {
        return obj_bytes.to_vec();
    }
    p429_jsonutil::to_go_vec(&Value::Object(m), false)
}

fn splice_reasoning_compact(obj_bytes: &[u8], restore: &Option<Vec<u8>>) -> Vec<u8> {
    let mut trimmed_end = obj_bytes.len();
    while trimmed_end > 0 && obj_bytes[trimmed_end - 1].is_ascii_whitespace() {
        trimmed_end -= 1;
    }
    if trimmed_end < 2 || obj_bytes[0] != b'{' || obj_bytes[trimmed_end - 1] != b'}' {
        return obj_bytes.to_vec();
    }
    if object_has_dup_or_unparseable_spans(&obj_bytes[..trimmed_end], &["reasoning"]) {
        return splice_reasoning_fallback(obj_bytes, restore);
    }
    let close_pos = trimmed_end - 1;
    let val_compact: Option<Vec<u8>> = match restore {
        Some(rv) => Some(compact_json(rv).unwrap_or_else(|_| rv.clone())),
        None => None,
    };
    let Some(spans) = locate_top_fields(&obj_bytes[..trimmed_end]) else {
        return obj_bytes.to_vec();
    };
    if let Some(existing) = spans.iter().find(|sp| sp.name == "reasoning") {
        return match val_compact {
            Some(vc) => {
                if compact_json(&obj_bytes[existing.val_start..existing.val_end])
                    .ok()
                    .as_deref()
                    == Some(vc.as_slice())
                {
                    return obj_bytes.to_vec();
                }
                let mut out = Vec::with_capacity(
                    obj_bytes.len() + vc.len() - (existing.val_end - existing.val_start),
                );
                out.extend_from_slice(&obj_bytes[..existing.val_start]);
                out.extend_from_slice(&vc);
                out.extend_from_slice(&obj_bytes[existing.val_end..]);
                out
            }
            None => set_top_level_json_value(obj_bytes, "reasoning", None)
                .and_then(|removed| compact_json(&removed).ok())
                .unwrap_or_else(|| obj_bytes.to_vec()),
        };
    }
    let Some(vc) = val_compact else {
        return obj_bytes.to_vec();
    };
    let inner_trimmed_empty = obj_bytes[1..close_pos]
        .iter()
        .all(|b| b.is_ascii_whitespace());
    let sep: &[u8] = if inner_trimmed_empty { b"" } else { b"," };
    let extra = sep.len() + b"\"reasoning\":".len() + vc.len();
    let mut out = Vec::with_capacity(obj_bytes.len() + extra);
    out.extend_from_slice(&obj_bytes[..close_pos]);
    out.extend_from_slice(sep);
    out.extend_from_slice(b"\"reasoning\":");
    out.extend_from_slice(&vc);
    out.extend_from_slice(&obj_bytes[close_pos..]);
    out
}

pub fn restore_reasoning_in_json_object(body: &[u8], restore: &Option<Vec<u8>>) -> Vec<u8> {
    splice_reasoning_compact(body, restore)
}

pub fn restore_reasoning_in_sse_line(line: &[u8], restore: &Option<Vec<u8>>) -> Vec<u8> {
    if !line.starts_with(b"data:") {
        return line.to_vec();
    }
    let mut eol_start = line.len();
    while eol_start > 0 && (line[eol_start - 1] == b'\n' || line[eol_start - 1] == b'\r') {
        eol_start -= 1;
    }
    let mut json_start = 5usize;
    while json_start < eol_start && (line[json_start] == b' ' || line[json_start] == b'\t') {
        json_start += 1;
    }
    if json_start >= eol_start {
        return line.to_vec();
    }
    let json_part = &line[json_start..eol_start];
    let clean_top = !object_has_dup_or_unparseable_spans(json_part, &["response"]);
    if clean_top && !contains_subslice(json_part, b"\"response\"") {
        return line.to_vec();
    }
    if clean_top {
        if let Some(spans) = locate_top_fields(json_part) {
            let Some(s) = spans.iter().find(|s| {
                s.name == "response" && trim_go_bytes(span_slice(json_part, s)).starts_with(b"{")
            }) else {
                return line.to_vec();
            };
            if s.val_end > json_part.len() || s.val_end <= s.val_start + 1 {
                return line.to_vec();
            }
            let resp_bytes = &json_part[s.val_start..s.val_end];
            if !object_has_dup_or_unparseable_spans(resp_bytes, &["reasoning"]) {
                let new_resp = splice_reasoning_compact(resp_bytes, restore);
                if new_resp == resp_bytes {
                    return line.to_vec();
                }
                let resp_start_abs = json_start + s.val_start;
                let resp_end_abs = json_start + s.val_end;
                let mut out = Vec::with_capacity(
                    line.len() + new_resp.len().saturating_sub(resp_bytes.len()),
                );
                out.extend_from_slice(&line[..resp_start_abs]);
                out.extend_from_slice(&new_resp);
                out.extend_from_slice(&line[resp_end_abs..]);
                return out;
            }
        }
    }
    let Some(Value::Object(mut root)) = parse_go_value(json_part) else {
        return line.to_vec();
    };
    let Some(m) = root.get_mut("response").and_then(|v| v.as_object_mut()) else {
        return line.to_vec();
    };
    if !apply_reasoning_to_map(m, restore) {
        return line.to_vec();
    }
    let compact = p429_jsonutil::to_go_json_vec(&Value::Object(root));
    let mut out = Vec::with_capacity(json_start + compact.len() + (line.len() - eol_start));
    out.extend_from_slice(&line[..json_start]);
    out.extend_from_slice(&compact);
    out.extend_from_slice(&line[eol_start..]);
    out
}
