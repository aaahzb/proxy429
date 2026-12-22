//! SSE usage accumulation, rollback, non-stream usage, and tool-call line parsers
//! (`internal/recorder/sse_stats.go`).

use serde_json::{Map, Value};

use crate::gojson::{
    array_elements, contains_subslice, dec_i64, dec_raw, dec_string, key_is, struct_members,
    trim_go_space, trim_json_ws,
};
use crate::stats::LiveStats;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsageAccumulator {
    pub last_output: i64,
    pub last_input: i64,
    pub last_cache_read: i64,
    pub last_cache_creation: i64,
    pub saw_delta_usage: bool,
}

fn apply_usage_fields(
    stats: &LiveStats,
    input: Option<i64>,
    cr: Option<i64>,
    cc: Option<i64>,
    out: Option<i64>,
    last_input: &mut i64,
    last_cr: &mut i64,
    last_cc: &mut i64,
    last_out: &mut i64,
) {
    stats.with_inner_mut(|s| {
        if let Some(in_v) = input {
            if in_v != *last_input {
                s.input_tokens = s.input_tokens.wrapping_add(in_v.wrapping_sub(*last_input));
                *last_input = in_v;
            }
        }
        if let Some(cr_v) = cr {
            if cr_v != *last_cr {
                s.cache_read = s.cache_read.wrapping_add(cr_v.wrapping_sub(*last_cr));
                *last_cr = cr_v;
            }
        }
        if let Some(cc_v) = cc {
            if cc_v != *last_cc {
                s.cache_creation = s.cache_creation.wrapping_add(cc_v.wrapping_sub(*last_cc));
                *last_cc = cc_v;
            }
        }
        if let Some(out_v) = out {
            if out_v != *last_out {
                s.output_tokens = s.output_tokens.wrapping_add(out_v.wrapping_sub(*last_out));
                *last_out = out_v;
            }
        }
    });
}

fn trim_right_crlf(mut b: &[u8]) -> &[u8] {
    while let Some(&last) = b.last() {
        if last == b'\r' || last == b'\n' {
            b = &b[..b.len() - 1];
        } else {
            break;
        }
    }
    b
}

pub fn parse_sse_stats(stats: &LiveStats, line: &[u8], acc: &mut UsageAccumulator) {
    parse_sse_stats_opt(
        stats,
        line,
        &mut acc.last_output,
        &mut acc.last_input,
        &mut acc.last_cache_read,
        &mut acc.last_cache_creation,
        Some(&mut acc.saw_delta_usage),
    );
}

/// Exact Go `ParseSSEStats(line, lastOutput, lastInput, lastCacheRead, lastCacheCreation, sawDeltaUsage)`
/// tracker-parameter order (output tracker FIRST, matching `sse_stats.go:16`). `saw_delta` may
/// be `None`, matching a `nil` `*bool` in Go.
pub fn parse_sse_stats_opt(
    stats: &LiveStats,
    line: &[u8],
    last_output: &mut i64,
    last_input: &mut i64,
    last_cache_read: &mut i64,
    last_cache_creation: &mut i64,
    saw_delta: Option<&mut bool>,
) {
    let s = trim_right_crlf(line);
    if !s.starts_with(b"data:") {
        return;
    }
    let payload = trim_go_space(&s[5..]);
    if payload.is_empty() || payload == b"[DONE]" {
        return;
    }
    let Some(parsed) = p429_jsonutil::parse_go_value(payload) else {
        return;
    };
    let Some(ev) = parsed.as_object() else {
        return;
    };
    let ev_type = ev.get("type").and_then(|t| t.as_str());
    let usage: Option<&Map<String, Value>> = match ev_type {
        Some("message_start") => ev
            .get("message")
            .and_then(|m| m.as_object())
            .and_then(|m| m.get("usage"))
            .and_then(|u| u.as_object()),
        Some("message_delta") => {
            let u = ev.get("usage").and_then(|u| u.as_object());
            if let (Some(_), Some(sd)) = (u, saw_delta) {
                *sd = true;
            }
            u
        }
        _ => None,
    };
    let Some(usage) = usage else {
        return;
    };
    let get = |k: &str| usage.get(k).map(p429_jsonutil::to_int64);
    apply_usage_fields(
        stats,
        get("input_tokens"),
        get("cache_read_input_tokens"),
        get("cache_creation_input_tokens"),
        get("output_tokens"),
        last_input,
        last_cache_read,
        last_cache_creation,
        last_output,
    );
}

pub fn parse_responses_stream_stats(
    stats: &LiveStats,
    line: &[u8],
    acc: &mut UsageAccumulator,
) {
    parse_responses_stream_stats_opt(
        stats,
        line,
        &mut acc.last_output,
        &mut acc.last_input,
        &mut acc.last_cache_read,
        &mut acc.last_cache_creation,
        Some(&mut acc.saw_delta_usage),
    );
}

/// Exact Go `ParseResponsesStreamStats(line, lastOutput, lastInput, lastCacheRead, lastCacheCreation, sawDeltaUsage)`.
pub fn parse_responses_stream_stats_opt(
    stats: &LiveStats,
    line: &[u8],
    last_output: &mut i64,
    last_input: &mut i64,
    last_cache_read: &mut i64,
    last_cache_creation: &mut i64,
    saw_delta: Option<&mut bool>,
) {
    let s = trim_go_space(line);
    if !s.starts_with(b"data:") {
        return;
    }
    let payload = trim_go_space(&s[5..]);
    if !contains_subslice(payload, b"response.completed")
        && !contains_subslice(payload, b"response.incomplete")
    {
        return;
    }
    let Some((is_null, members)) = struct_members(payload) else {
        return;
    };
    let mut ev_type = String::new();
    let mut resp_usage: Option<ResUsage> = None;
    let mut err = false;
    if !is_null {
        for (k, v) in members {
            if key_is(&k, "type") {
                dec_string(&mut ev_type, v, &mut err);
            } else if key_is(&k, "response") {
                match struct_members(v) {
                    None => err = true,
                    Some((rnull, rms)) => {
                        if !rnull {
                            for (rk, rv) in rms {
                                if key_is(&rk, "usage") {
                                    match struct_members(rv) {
                                        None => err = true,
                                        Some((unull, ums)) => {
                                            if unull {
                                                resp_usage = None;
                                            } else {
                                                let u =
                                                    resp_usage.get_or_insert_with(ResUsage::default);
                                                for (uk, uv) in ums {
                                                    if key_is(&uk, "input_tokens") {
                                                        dec_i64(&mut u.input_tokens, uv, &mut err);
                                                    } else if key_is(&uk, "output_tokens") {
                                                        dec_i64(&mut u.output_tokens, uv, &mut err);
                                                    } else if key_is(
                                                        &uk,
                                                        "cache_creation_input_tokens",
                                                    ) {
                                                        dec_i64(
                                                            &mut u.cache_creation,
                                                            uv,
                                                            &mut err,
                                                        );
                                                    } else if key_is(
                                                        &uk,
                                                        "input_tokens_details",
                                                    ) {
                                                        match struct_members(uv) {
                                                            None => err = true,
                                                            Some((dnull, dms)) => {
                                                                if !dnull {
                                                                    for (dk, dv) in dms {
                                                                        if key_is(
                                                                            &dk,
                                                                            "cached_tokens",
                                                                        ) {
                                                                            dec_i64(
                                                                                &mut u.cached_tokens,
                                                                                dv,
                                                                                &mut err,
                                                                            );
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if err || (ev_type != "response.completed" && ev_type != "response.incomplete") {
        return;
    }
    let Some(u) = resp_usage else {
        return;
    };
    let mut input = u.input_tokens.wrapping_sub(u.cached_tokens);
    if input < 0 {
        input = 0;
    }
    if let Some(sd) = saw_delta {
        *sd = true;
    }
    apply_usage_fields(
        stats,
        Some(input),
        Some(u.cached_tokens),
        Some(u.cache_creation),
        Some(u.output_tokens),
        last_input,
        last_cache_read,
        last_cache_creation,
        last_output,
    );
}

#[derive(Default)]
struct ResUsage {
    input_tokens: i64,
    output_tokens: i64,
    cache_creation: i64,
    cached_tokens: i64,
}

pub fn rollback_usage_stats(stats: &LiveStats, input: i64, cr: i64, cc: i64, out: i64) {
    stats.with_inner_mut(|s| {
        s.input_tokens = s.input_tokens.wrapping_sub(input);
        s.cache_read = s.cache_read.wrapping_sub(cr);
        s.cache_creation = s.cache_creation.wrapping_sub(cc);
        s.output_tokens = s.output_tokens.wrapping_sub(out);
    });
}

/// Returns `Some((input, cache_read, cache_creation, output))` or `None` when Go's `ok` is false.
pub fn parse_non_stream_usage(content: &[u8]) -> Option<(i64, i64, i64, i64)> {
    let parsed = p429_jsonutil::parse_go_value(content)?;
    let obj = parsed.as_object()?;
    let u = obj.get("usage")?.as_object()?;
    let get = |m: &Map<String, Value>, k: &str| m.get(k).map(p429_jsonutil::to_int64).unwrap_or(0);

    if let Some(det) = u.get("input_tokens_details").and_then(|d| d.as_object()) {
        let cached = get(det, "cached_tokens");
        let mut input = get(u, "input_tokens").wrapping_sub(cached);
        if input < 0 {
            input = 0;
        }
        let cache_read = cached;
        let cache_creation = get(u, "cache_creation_input_tokens");
        let output = get(u, "output_tokens");
        if input == 0 && cache_read == 0 && cache_creation == 0 && output == 0 {
            return None;
        }
        return Some((input, cache_read, cache_creation, output));
    }

    let mut input = get(u, "input_tokens");
    let cache_read = get(u, "cache_read_input_tokens");
    let cache_creation = get(u, "cache_creation_input_tokens");
    let mut output = get(u, "output_tokens");
    if input == 0 && cache_read == 0 && cache_creation == 0 && output == 0 {
        input = get(u, "prompt_tokens");
        output = get(u, "completion_tokens");
    }
    if input == 0 && cache_read == 0 && cache_creation == 0 && output == 0 {
        return None;
    }
    Some((input, cache_read, cache_creation, output))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolCallStart {
    pub index: i64,
    pub name: String,
    pub input: Vec<u8>,
}

fn sse_payload_trimmed<'a>(line: &'a [u8], needle: &[u8]) -> Option<&'a [u8]> {
    let s = trim_go_space(line);
    if !s.starts_with(b"data:") {
        return None;
    }
    let payload = trim_go_space(&s[5..]);
    if !contains_subslice(payload, needle) {
        return None;
    }
    Some(payload)
}

pub fn parse_tool_call_start(line: &[u8]) -> Option<ToolCallStart> {
    let s = trim_go_space(line);
    if !s.starts_with(b"data:") {
        return None;
    }
    let payload = trim_go_space(&s[5..]);
    if !contains_subslice(payload, b"content_block_start")
        || !contains_subslice(payload, b"tool_use")
    {
        return None;
    }
    let (is_null, members) = struct_members(payload)?;
    let mut ev_type = String::new();
    let mut index = 0i64;
    let mut cb_type = String::new();
    let mut cb_name = String::new();
    let mut cb_input: Option<Vec<u8>> = None;
    let mut err = false;
    if !is_null {
        for (k, v) in members {
            if key_is(&k, "type") {
                dec_string(&mut ev_type, v, &mut err);
            } else if key_is(&k, "index") {
                dec_i64(&mut index, v, &mut err);
            } else if key_is(&k, "content_block") {
                match struct_members(v) {
                    None => err = true,
                    Some((cnull, ms)) => {
                        if !cnull {
                            for (ck, cv) in ms {
                                if key_is(&ck, "type") {
                                    dec_string(&mut cb_type, cv, &mut err);
                                } else if key_is(&ck, "name") {
                                    dec_string(&mut cb_name, cv, &mut err);
                                } else if key_is(&ck, "input") {
                                    dec_raw(&mut cb_input, cv);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if err || ev_type != "content_block_start" {
        return None;
    }
    match cb_type.as_str() {
        "tool_use" | "server_tool_use" => Some(ToolCallStart {
            index,
            name: cb_name,
            input: cb_input.unwrap_or_default(),
        }),
        _ => None,
    }
}

pub fn parse_tool_call_name(line: &[u8]) -> String {
    parse_tool_call_start(line).map(|t| t.name).unwrap_or_default()
}

pub fn parse_tool_args_delta(line: &[u8]) -> Option<(i64, String)> {
    let payload = sse_payload_trimmed(line, b"input_json_delta")?;
    let (is_null, members) = struct_members(payload)?;
    let mut ev_type = String::new();
    let mut index = 0i64;
    let mut d_type = String::new();
    let mut partial = String::new();
    let mut err = false;
    if !is_null {
        for (k, v) in members {
            if key_is(&k, "type") {
                dec_string(&mut ev_type, v, &mut err);
            } else if key_is(&k, "index") {
                dec_i64(&mut index, v, &mut err);
            } else if key_is(&k, "delta") {
                match struct_members(v) {
                    None => err = true,
                    Some((dnull, ms)) => {
                        if !dnull {
                            for (dk, dv) in ms {
                                if key_is(&dk, "type") {
                                    dec_string(&mut d_type, dv, &mut err);
                                } else if key_is(&dk, "partial_json") {
                                    dec_string(&mut partial, dv, &mut err);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if err || ev_type != "content_block_delta" || d_type != "input_json_delta" {
        None
    } else {
        Some((index, partial))
    }
}

pub fn parse_tool_block_stop(line: &[u8]) -> Option<i64> {
    let payload = sse_payload_trimmed(line, b"content_block_stop")?;
    let (is_null, members) = struct_members(payload)?;
    let mut ev_type = String::new();
    let mut index = 0i64;
    let mut err = false;
    if !is_null {
        for (k, v) in members {
            if key_is(&k, "type") {
                dec_string(&mut ev_type, v, &mut err);
            } else if key_is(&k, "index") {
                dec_i64(&mut index, v, &mut err);
            }
        }
    }
    if err || ev_type != "content_block_stop" {
        None
    } else {
        Some(index)
    }
}

pub fn is_empty_args_json_bytes(b: &[u8]) -> bool {
    let mut kept = Vec::with_capacity(b.len());
    for &c in b {
        if !matches!(c, b' ' | b'\t' | b'\n' | b'\r') {
            kept.push(c);
        }
    }
    kept.is_empty() || kept == b"{}" || kept == b"null"
}

pub fn is_empty_args_json(s: &str) -> bool {
    is_empty_args_json_bytes(s.as_bytes())
}

#[derive(Clone, Debug, Default)]
pub struct OpenToolCall {
    pub name: String,
    pub has_args: bool,
    buf: Vec<u8>,
}

impl OpenToolCall {
    pub fn new(name: &str, has_args: bool) -> Self {
        Self {
            name: name.to_string(),
            has_args,
            buf: Vec::new(),
        }
    }

    pub fn note_partial(&mut self, p: &str) {
        if self.buf.len() >= 64 {
            return;
        }
        let n = (64 - self.buf.len()).min(p.len());
        self.buf.extend_from_slice(&p.as_bytes()[..n]);
    }

    pub fn args_empty(&self) -> bool {
        !self.has_args && is_empty_args_json_bytes(&self.buf)
    }

    pub fn buffer(&self) -> &[u8] {
        self.buf.as_slice()
    }
}

pub fn parse_responses_tool_start(line: &[u8]) -> Option<(String, String)> {
    let payload = sse_payload_trimmed(line, b"output_item.added")?;
    let (is_null, members) = struct_members(payload)?;
    let mut ev_type = String::new();
    let mut item_id = String::new();
    let mut item_type = String::new();
    let mut item_name = String::new();
    let mut err = false;
    if !is_null {
        for (k, v) in members {
            if key_is(&k, "type") {
                dec_string(&mut ev_type, v, &mut err);
            } else if key_is(&k, "item") {
                match struct_members(v) {
                    None => err = true,
                    Some((inull, ms)) => {
                        if !inull {
                            for (ik, iv) in ms {
                                if key_is(&ik, "id") {
                                    dec_string(&mut item_id, iv, &mut err);
                                } else if key_is(&ik, "type") {
                                    dec_string(&mut item_type, iv, &mut err);
                                } else if key_is(&ik, "name") {
                                    dec_string(&mut item_name, iv, &mut err);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if err || ev_type != "response.output_item.added" {
        return None;
    }
    match item_type.as_str() {
        "function_call" | "custom_tool_call" => Some((item_id, item_name)),
        "web_search_call" => Some((item_id, "web_search".to_string())),
        _ => None,
    }
}

pub fn parse_responses_tool_name(line: &[u8]) -> String {
    parse_responses_tool_start(line)
        .map(|(_, name)| name)
        .unwrap_or_default()
}

pub fn parse_responses_tool_done(line: &[u8]) -> Option<(String, bool)> {
    let payload = sse_payload_trimmed(line, b"output_item.done")?;
    let (is_null, members) = struct_members(payload)?;
    let mut ev_type = String::new();
    let mut item_id = String::new();
    let mut item_type = String::new();
    let mut arguments = String::new();
    let mut input_raw: Option<Vec<u8>> = None;
    let mut action_raw: Option<Vec<u8>> = None;
    let mut err = false;
    if !is_null {
        for (k, v) in members {
            if key_is(&k, "type") {
                dec_string(&mut ev_type, v, &mut err);
            } else if key_is(&k, "item") {
                match struct_members(v) {
                    None => err = true,
                    Some((inull, ms)) => {
                        if !inull {
                            for (ik, iv) in ms {
                                if key_is(&ik, "id") {
                                    dec_string(&mut item_id, iv, &mut err);
                                } else if key_is(&ik, "type") {
                                    dec_string(&mut item_type, iv, &mut err);
                                } else if key_is(&ik, "arguments") {
                                    dec_string(&mut arguments, iv, &mut err);
                                } else if key_is(&ik, "input") {
                                    dec_raw(&mut input_raw, iv);
                                } else if key_is(&ik, "action") {
                                    dec_raw(&mut action_raw, iv);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if err || ev_type != "response.output_item.done" {
        return None;
    }
    match item_type.as_str() {
        "function_call" => Some((item_id, is_empty_args_json(&arguments))),
        "custom_tool_call" => {
            let raw = input_raw.unwrap_or_default();
            let empty =
                raw.is_empty() || is_empty_args_json_bytes(&raw) || raw == b"\"\"";
            Some((item_id, empty))
        }
        "web_search_call" => {
            let raw_action = action_raw.unwrap_or_default();
            let mut query = String::new();
            let mut sources_len: i64 = 0;
            let mut ignored_err = false;
            if let Some((_anull, ams)) = struct_members(&raw_action) {
                for (ak, av) in ams {
                    if key_is(&ak, "query") {
                        dec_string(&mut query, av, &mut ignored_err);
                    } else if key_is(&ak, "sources") {
                        let t = trim_json_ws(av);
                        if t == b"null" {
                            sources_len = 0;
                        } else if let Some(elems) = array_elements(t) {
                            sources_len = elems.len() as i64;
                        } else {
                            ignored_err = true;
                        }
                    }
                }
            }
            Some((item_id, query.is_empty() && sources_len == 0))
        }
        _ => None,
    }
}
