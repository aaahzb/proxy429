use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use p429_config::{match_route_rule, Config, ConfigState};
use p429_jsonutil::{obj_str, to_go_json_vec, to_go_vec, to_int64};
use p429_pipeline::{SearchReplayCtx, SearchTriple};
use p429_platform::PlatformState;

use crate::dsml::{dsml_recovery_enabled, split_dsml_text, DsmlEventKind};
use crate::off2low::{low_thinking_budget, LOW_BUDGET_FLOOR};
use crate::responses_tools::{
    build_tool_registry, canonical_json_value, chat_name_for_function,
    document_block_from_input_file, responses_tool_name, sanitize_tool_use_input,
    tool_call_item_from_registry, tool_call_item_id, ToolRegistry, CUSTOM_TOOL_INPUT_FIELD,
    TOOL_RESULT_ERROR_MARKER, TOOL_SEARCH_PROXY_NAME,
};
use crate::server::{ResponsesServerSlot, TranslateCore};
use crate::util::{go_unmarshal_any, go_zero_system_time, is_go_zero_time, parse_go_map_bytes};

pub const TRANSLATED_RESPONSES: &str = "responses";
pub const TRANSLATED_RESPONSES_RAW: &str = "responses-raw";
pub const TRANSLATED_CHAT: &str = "chat";
pub const N2L_NONE: i32 = 0;
pub const N2L_STEALTH: i32 = 1;
pub const N2L_TRY_ON: i32 = 2;

// LEGACY DECODE-ONLY prefixes: kept ONLY so history envelopes written by older proxy versions still
// decode on input (`decode_thinking_envelope` / `decode_search_envelope_inner`). NEVER prepend them
// when encoding — encoded `encrypted_content` is bare base64url with no prefix (red line: no proxy
// brand literals in downstream payloads; see CLAUDE.md section 1).
pub const THINKING_ENVELOPE_PREFIX: &str = "p429-ant-thinking-v1:";
pub const SEARCH_ENVELOPE_PREFIX: &str = "p429-ant-search-v2:";
pub const DEFAULT_RESPONSES_MAX_TOKENS: i64 = 32000;
/// Upstream output ceiling used when live translation uncaps `max_output_tokens` for
/// adjustable-effort requests. Doubles as the internal budget ceiling so `budget_tokens`
/// is never shrunk to `max_tokens/2` by a small client cap. Anthropic `/v1/messages` requires
/// a numeric `max_tokens`, so "removing the limit" means setting it to this maximum target
/// (and stepping down on a 400 if a particular model/upstream allows less).
pub const UNCAPPED_MAX_TOKENS_TARGET: i64 = 131072;
pub const MID_CONVERSATION_SYSTEM_NOTE: &str = "Operator note (not from the user): the text below was originally a system-role reminder sent mid-conversation.";
pub const KIMI_SEARCH_PREAMBLE: &str = "Search results for query: ";

pub struct TranslateState {
    pub config: Arc<ConfigState>,
    pub platform: Arc<PlatformState>,
    pub(crate) cutoff: Arc<SearchCutoffMap>,
    pub(crate) responses_srv: Mutex<ResponsesServerSlot>,
}

impl Default for TranslateState {
    fn default() -> Self {
        Self::new(Arc::new(ConfigState::new()), Arc::new(PlatformState::new()))
    }
}

impl TranslateState {
    pub fn new(config: Arc<ConfigState>, platform: Arc<PlatformState>) -> Self {
        Self {
            config,
            platform,
            cutoff: Arc::new(SearchCutoffMap::new()),
            responses_srv: Mutex::new(ResponsesServerSlot::default()),
        }
    }

    pub fn search_cutoff_for(&self, conv_id: &str) -> Option<SystemTime> {
        self.cutoff.cutoff_for(conv_id)
    }

    pub fn learn_search_cutoff(&self, conv_id: &str, ts: SystemTime) {
        self.cutoff.learn(conv_id, ts);
    }

    pub(crate) fn core(&self) -> TranslateCore {
        TranslateCore {
            config: self.config.clone(),
            cutoff: self.cutoff.clone(),
        }
    }
}

#[derive(Debug, Default)]
pub struct SearchCutoffMap {
    inner: Mutex<BTreeMap<String, SystemTime>>,
}

impl SearchCutoffMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cutoff_for(&self, conv_id: &str) -> Option<SystemTime> {
        self.inner.lock().get(conv_id).copied()
    }

    pub fn learn(&self, conv_id: &str, ts: SystemTime) {
        if conv_id.is_empty() || is_go_zero_time(ts) {
            return;
        }
        let mut map = self.inner.lock();
        match map.get(conv_id) {
            Some(&cur) if ts <= cur => {}
            _ => {
                map.insert(conv_id.to_string(), ts);
            }
        }
    }

    pub fn clear(&self) {
        self.inner.lock().clear();
    }
}

pub fn is_meaningful_text(s: &str) -> bool {
    !s.trim().is_empty()
}

pub fn responses_tools(body: &Map<String, Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut add = |raw: &Value| {
        let name = match raw {
            Value::String(s) => s.trim().to_string(),
            Value::Object(m) => responses_tool_name(m),
            _ => String::new(),
        };
        if !name.is_empty() {
            if seen.contains(&name) {
                return;
            }
            seen.insert(name);
        }
        out.push(raw.clone());
    };
    if let Some(arr) = body.get("tools").and_then(|v| v.as_array()) {
        for t in arr {
            add(t);
        }
    }
    if let Some(input) = body.get("input").and_then(|v| v.as_array()) {
        for it in input {
            let m = it.as_object();
            if m.is_none() || obj_str(m, "type") != "additional_tools" {
                continue;
            }
            if let Some(ts) = m.and_then(|m| m.get("tools")).and_then(|v| v.as_array()) {
                for t in ts {
                    add(t);
                }
            }
        }
    }
    out
}

pub fn responses_has_web_search(body: &Map<String, Value>) -> bool {
    for t in responses_tools(body) {
        let tm = t.as_object();
        match obj_str(tm, "type") {
            "web_search" | "web_search_preview" => return true,
            _ => {}
        }
    }
    false
}

pub fn responses_fast_route_takes(c: &Config, model: &str) -> bool {
    model == "fast_route"
        && c.fast_route
            .as_ref()
            .is_some_and(|fr| !fr.url.is_empty() && !fr.model.is_empty())
}

pub fn effective_key(route_api: &str, authorization_header: &str) -> String {
    if !route_api.is_empty() {
        route_api.to_string()
    } else {
        authorization_header.to_string()
    }
}

pub fn match_search_triple_for_request(
    c: &Config,
    model: &str,
    authorization: &str,
    fast_model: &str,
) -> Option<SearchTriple> {
    let model_eff = if model.is_empty() && !fast_model.is_empty() {
        fast_model
    } else {
        model
    };
    if let Some(fr) = c.fast_route.as_ref() {
        if !fr.url.is_empty() && !fr.model.is_empty() && model_eff == "fast_route" {
            let api = effective_key(&fr.api, authorization);
            return Some(SearchTriple::new(&fr.url, &fr.model, &api));
        }
    }
    if let Some(rr) = match_route_rule(c, model_eff) {
        let m = if rr.model.is_empty() {
            model_eff
        } else {
            &rr.model
        };
        let url = if rr.url.is_empty() {
            &c.upstream
        } else {
            &rr.url
        };
        if url.is_empty() {
            return None;
        }
        let api = effective_key(&rr.api, authorization);
        return Some(SearchTriple::new(url, m, &api));
    }
    if c.upstream.is_empty() {
        return None;
    }
    let api = effective_key("", authorization);
    Some(SearchTriple::new(&c.upstream, model_eff, &api))
}

pub fn predict_search_triple(c: &Config, authorization: &str, model: &str) -> Option<SearchTriple> {
    match_search_triple_for_request(c, model, authorization, "")
}

pub fn responses_to_anthropic(
    body: &Map<String, Value>,
) -> Result<(Map<String, Value>, ToolRegistry), crate::TranslateError> {
    let (out, reg, _) = responses_to_anthropic_triple(body, None, None, "", false, true, false)?;
    Ok((out, reg))
}

pub fn responses_to_anthropic_triple(
    body: &Map<String, Value>,
    req_triple: Option<&SearchTriple>,
    replay: Option<&mut SearchReplayCtx>,
    think_style: &str,
    none2low: bool,
    allow_no_think: bool,
    keep_mid_dev: bool,
) -> Result<(Map<String, Value>, ToolRegistry, p429_pipeline::N2LMode), crate::TranslateError> {
    responses_to_anthropic_triple_cutoff(
        body,
        req_triple,
        replay,
        think_style,
        none2low,
        allow_no_think,
        keep_mid_dev,
        None,
    )
}

pub fn responses_to_anthropic_triple_cutoff(
    body: &Map<String, Value>,
    req_triple: Option<&SearchTriple>,
    replay: Option<&mut SearchReplayCtx>,
    think_style: &str,
    none2low: bool,
    allow_no_think: bool,
    keep_mid_dev: bool,
    cutoff: Option<SystemTime>,
) -> Result<(Map<String, Value>, ToolRegistry, p429_pipeline::N2LMode), crate::TranslateError> {
    responses_to_anthropic_triple_cutoff_inner(
        body,
        req_triple,
        replay,
        think_style,
        none2low,
        allow_no_think,
        keep_mid_dev,
        cutoff,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn responses_to_anthropic_triple_uncapped(
    body: &Map<String, Value>,
    req_triple: Option<&SearchTriple>,
    replay: Option<&mut SearchReplayCtx>,
    think_style: &str,
    none2low: bool,
    allow_no_think: bool,
    keep_mid_dev: bool,
) -> Result<(Map<String, Value>, ToolRegistry, p429_pipeline::N2LMode), crate::TranslateError> {
    responses_to_anthropic_triple_cutoff_inner(
        body,
        req_triple,
        replay,
        think_style,
        none2low,
        allow_no_think,
        keep_mid_dev,
        None,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn responses_to_anthropic_triple_uncapped_cutoff(
    body: &Map<String, Value>,
    req_triple: Option<&SearchTriple>,
    replay: Option<&mut SearchReplayCtx>,
    think_style: &str,
    none2low: bool,
    allow_no_think: bool,
    keep_mid_dev: bool,
    cutoff: Option<SystemTime>,
) -> Result<(Map<String, Value>, ToolRegistry, p429_pipeline::N2LMode), crate::TranslateError> {
    responses_to_anthropic_triple_cutoff_inner(
        body,
        req_triple,
        replay,
        think_style,
        none2low,
        allow_no_think,
        keep_mid_dev,
        cutoff,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn responses_to_anthropic_triple_cutoff_inner(
    body: &Map<String, Value>,
    req_triple: Option<&SearchTriple>,
    mut replay: Option<&mut SearchReplayCtx>,
    think_style: &str,
    none2low: bool,
    allow_no_think: bool,
    keep_mid_dev: bool,
    cutoff: Option<SystemTime>,
    uncap_max_tokens: bool,
) -> Result<(Map<String, Value>, ToolRegistry, p429_pipeline::N2LMode), crate::TranslateError> {
    let demoted;
    let body = if keep_mid_dev {
        demoted = demote_mid_conversation_system(body);
        &demoted
    } else {
        body
    };
    let mut result = Map::new();
    let model_str = obj_str(Some(body), "model").to_string();
    if !model_str.is_empty() {
        result.insert("model".to_string(), Value::String(model_str.clone()));
    }

    let tools_in = responses_tools(body);
    let reg = build_tool_registry(&tools_in);

    let mut sys_parts: Vec<String> = Vec::new();
    let ins = obj_str(Some(body), "instructions");
    if is_meaningful_text(ins) {
        sys_parts.push(ins.trim().to_string());
    }
    if let Some(items) = body.get("input").and_then(|v| v.as_array()) {
        for it in items {
            let m = it.as_object();
            if m.is_none() {
                continue;
            }
            let role = obj_str(m, "role");
            if role == "system" || role == "developer" {
                if let Some(m) = m {
                    sys_parts.extend(responses_system_text(m));
                }
            }
        }
    }
    if !sys_parts.is_empty() {
        result.insert("system".to_string(), Value::String(sys_parts.join("\n\n")));
    }

    let mut msgs: Vec<Map<String, Value>> = Vec::new();
    match body.get("input") {
        Some(Value::String(s)) => {
            if is_meaningful_text(s) {
                msgs.push(
                    json!({"role": "user", "content": [{"type": "text", "text": s}]})
                        .as_object()
                        .cloned()
                        .unwrap(),
                );
            }
        }
        Some(Value::Array(items)) => {
            msgs = convert_input_to_messages_with_cutoff(
                items,
                Some(&reg),
                req_triple,
                replay.as_deref_mut(),
                cutoff,
            )?;
        }
        _ => {}
    }

    let mut msgs = drop_incomplete_tool_turns(msgs);
    msgs = drop_empty_messages(msgs);
    msgs = ensure_leading_user_message(msgs);
    if msgs.is_empty() {
        return Err(crate::TranslateError::InvalidRequest(
            "cannot convert request: empty messages".to_string(),
        ));
    }
    trim_trailing_assistant_text(&mut msgs);
    msgs = drop_empty_messages(msgs);
    if msgs.is_empty() {
        return Err(crate::TranslateError::InvalidRequest(
            "cannot convert request: empty messages".to_string(),
        ));
    }
    result.insert(
        "messages".to_string(),
        Value::Array(msgs.iter().cloned().map(Value::Object).collect()),
    );

    let mut max_tokens = body.get("max_output_tokens").map(to_int64).unwrap_or(0);
    if max_tokens <= 0 {
        max_tokens = DEFAULT_RESPONSES_MAX_TOKENS;
    }
    let budget_max_tokens = if uncap_max_tokens {
        max_tokens.max(UNCAPPED_MAX_TOKENS_TARGET)
    } else {
        max_tokens
    };
    result.insert("max_tokens".to_string(), Value::from(budget_max_tokens));
    let max_tokens = budget_max_tokens;

    let effort = obj_str(body.get("reasoning").and_then(|v| v.as_object()), "effort").to_string();
    let model = obj_str(Some(body), "model");
    let mut adaptive_model = uses_adaptive_thinking(model);
    let mut cannot_disable = thinking_cannot_be_disabled(model);
    match think_style {
        "adaptive" => {
            adaptive_model = true;
            cannot_disable = false;
        }
        "budget" => {
            adaptive_model = false;
            cannot_disable = false;
        }
        _ => {}
    }
    let explicitly_disabled = reasoning_explicitly_disabled(&effort);
    let adaptive_effort = codex_effort_to_anthropic(&effort);
    let adaptive_should_think =
        adaptive_model && (adaptive_thinking_is_default(model) || !adaptive_effort.is_empty());
    let history_valid = trailing_turn_supports_thinking(&msgs);
    let mut thinking_enabled = false;
    let mut budget = if uncap_max_tokens && effort_to_thinking_budget(&effort) > 0 {
        uncapped_budget_for_effort(&effort, max_tokens)
    } else {
        effort_to_thinking_budget(&effort)
    };
    let mut n2l = p429_pipeline::N2LMode::None;

    if !history_valid && cannot_disable {
        return Err(crate::TranslateError::InvalidRequest(
            "Anthropic model requires thinking, but the tool history has no signed thinking block to replay"
                .to_string(),
        ));
    }

    if !history_valid && explicitly_disabled {
        if none2low
            && upgrade_none_to_low(
                &mut result,
                adaptive_model,
                max_tokens,
                uncap_max_tokens,
                &mut budget,
                &mut thinking_enabled,
            )
        {
            n2l = p429_pipeline::N2LMode::Stealth;
        } else if adaptive_should_think {
            result.insert("thinking".to_string(), json!({"type": "disabled"}));
        }
    } else if !history_valid && none2low && allow_no_think {
        if try_requested_thinking(
            &mut result,
            adaptive_model,
            &adaptive_effort,
            &effort,
            max_tokens,
            uncap_max_tokens,
            &mut budget,
            &mut thinking_enabled,
        ) {
            n2l = p429_pipeline::N2LMode::TryOn;
        }
    } else if !history_valid && !allow_no_think {
        if adaptive_should_think {
            result.insert("thinking".to_string(), json!({"type": "disabled"}));
        }
    } else if adaptive_should_think && (!explicitly_disabled || cannot_disable) {
        thinking_enabled = true;
        result.insert("thinking".to_string(), json!({"type": "adaptive"}));
        if !adaptive_effort.is_empty() {
            result.insert(
                "output_config".to_string(),
                json!({"effort": adaptive_effort}),
            );
        } else if explicitly_disabled && cannot_disable {
            result.insert("output_config".to_string(), json!({"effort": "low"}));
            if none2low {
                n2l = p429_pipeline::N2LMode::Stealth;
            }
        }
        if !history_valid {
            n2l = p429_pipeline::N2LMode::TryOn;
        }
    } else if explicitly_disabled {
        if none2low
            && upgrade_none_to_low(
                &mut result,
                adaptive_model,
                max_tokens,
                uncap_max_tokens,
                &mut budget,
                &mut thinking_enabled,
            )
        {
            n2l = p429_pipeline::N2LMode::Stealth;
        } else {
            result.insert("thinking".to_string(), json!({"type": "disabled"}));
        }
    } else if budget > 0 {
        if !uncap_max_tokens {
            let ceiling = max_tokens / 2;
            if budget > ceiling {
                budget = ceiling;
            }
        }
        if budget >= 1024 {
            thinking_enabled = true;
            if !history_valid {
                n2l = p429_pipeline::N2LMode::TryOn;
            }
        }
    }

    if thinking_enabled && !adaptive_model {
        result.insert(
            "thinking".to_string(),
            json!({"type": "enabled", "budget_tokens": budget}),
        );
    }
    if !thinking_enabled {
        if let Some(v) = body.get("temperature") {
            result.insert("temperature".to_string(), v.clone());
        }
        if let Some(v) = body.get("top_p") {
            result.insert("top_p".to_string(), v.clone());
        }
    }

    if !reg.tools.is_empty() {
        result.insert("tools".to_string(), Value::Array(reg.tools.clone()));
        if let Some(tc) = body.get("tool_choice").filter(|v| !v.is_null()) {
            let mapped = map_tool_choice_to_anthropic(tc, Some(&reg));
            let t = obj_str(Some(&mapped), "type");
            if thinking_enabled && (t == "any" || t == "tool") {
                if cannot_disable {
                    return Err(crate::TranslateError::InvalidRequest(
                        "Anthropic model requires adaptive thinking and cannot honor a forced tool_choice"
                            .to_string(),
                    ));
                }
                result.insert("thinking".to_string(), json!({"type": "disabled"}));
                result.remove("output_config");
                n2l = p429_pipeline::N2LMode::None;
                if let Some(v) = body.get("temperature") {
                    result.insert("temperature".to_string(), v.clone());
                }
                if let Some(v) = body.get("top_p") {
                    result.insert("top_p".to_string(), v.clone());
                }
            }
            result.insert("tool_choice".to_string(), Value::Object(mapped));
        }
        if body.get("parallel_tool_calls").and_then(|v| v.as_bool()) == Some(false) {
            let mut tc = result
                .get("tool_choice")
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_else(|| {
                    let mut m = Map::new();
                    m.insert("type".to_string(), Value::String("auto".to_string()));
                    m
                });
            tc.insert("disable_parallel_tool_use".to_string(), Value::Bool(true));
            result.insert("tool_choice".to_string(), Value::Object(tc));
        }
    }

    Ok((result, reg, n2l))
}

fn upgrade_none_to_low(
    result: &mut Map<String, Value>,
    adaptive_model: bool,
    max_tokens: i64,
    uncap: bool,
    budget: &mut i64,
    thinking_enabled: &mut bool,
) -> bool {
    if adaptive_model {
        result.insert("thinking".to_string(), json!({"type": "adaptive"}));
        result.insert("output_config".to_string(), json!({"effort": "low"}));
        *thinking_enabled = true;
        return true;
    }
    let (b, ok) = if uncap {
        let mut b = effort_to_thinking_budget("low");
        if max_tokens > 0 && b >= max_tokens {
            b = max_tokens - 1;
        }
        (b, b >= LOW_BUDGET_FLOOR)
    } else {
        low_thinking_budget(max_tokens)
    };
    if !ok {
        return false;
    }
    *budget = b;
    *thinking_enabled = true;
    true
}

#[allow(clippy::too_many_arguments)]
fn uncapped_budget_for_effort(effort: &str, max_tokens: i64) -> i64 {
    let low_base = effort_to_thinking_budget("low");
    let req = effort_to_thinking_budget(effort);
    let mut b = if req == low_base || req <= 0 {
        low_base
    } else {
        max_tokens - 1
    };
    if max_tokens > 0 && b >= max_tokens {
        b = max_tokens - 1;
    }
    b
}

fn try_requested_thinking(
    result: &mut Map<String, Value>,
    adaptive_model: bool,
    adaptive_effort: &str,
    effort: &str,
    max_tokens: i64,
    uncap: bool,
    budget: &mut i64,
    thinking_enabled: &mut bool,
) -> bool {
    if adaptive_model {
        let e = if adaptive_effort.is_empty() {
            "low"
        } else {
            adaptive_effort
        };
        result.insert("thinking".to_string(), json!({"type": "adaptive"}));
        result.insert("output_config".to_string(), json!({"effort": e}));
        *thinking_enabled = true;
        return true;
    }
    if uncap {
        let b = uncapped_budget_for_effort(effort, max_tokens);
        if b < LOW_BUDGET_FLOOR {
            return false;
        }
        *budget = b;
        *thinking_enabled = true;
        return true;
    }
    let mut b = effort_to_thinking_budget(effort);
    if b <= 0 {
        b = effort_to_thinking_budget("low");
    }
    let ceiling = max_tokens / 2;
    if b > ceiling {
        b = ceiling;
    }
    if b < LOW_BUDGET_FLOOR {
        return false;
    }
    *budget = b;
    *thinking_enabled = true;
    true
}

pub fn responses_system_text(item: &Map<String, Value>) -> Vec<String> {
    let mut out = Vec::new();
    match item.get("content") {
        Some(Value::String(c)) => {
            if is_meaningful_text(c) {
                out.push(c.trim().to_string());
            }
        }
        Some(Value::Array(arr)) => {
            for p in arr {
                let pm = p.as_object();
                match obj_str(pm, "type") {
                    "input_text" | "output_text" | "text" => {
                        let t = obj_str(pm, "text");
                        if is_meaningful_text(t) {
                            out.push(t.trim().to_string());
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    out
}

pub fn demote_mid_conversation_system(body: &Map<String, Value>) -> Map<String, Value> {
    let Some(items) = body.get("input").and_then(|v| v.as_array()) else {
        return body.clone();
    };
    if items.is_empty() {
        return body.clone();
    }
    let mut out = items.clone();
    let mut started = false;
    let mut changed = false;
    for (i, raw) in items.iter().enumerate() {
        let m = raw.as_object();
        if m.is_none() {
            started = true;
            continue;
        }
        match obj_str(m, "type") {
            "additional_tools" => continue,
            "" | "message" => {}
            _ => {
                started = true;
                continue;
            }
        }
        match obj_str(m, "role") {
            "system" | "developer" => {}
            _ => {
                started = true;
                continue;
            }
        }
        if !started {
            continue;
        }
        let texts = responses_system_text(m.unwrap());
        if texts.is_empty() {
            continue;
        }
        out[i] = json!({
            "type": "message",
            "role": "user",
            "content": [{
                "type": "input_text",
                "text": format!("{MID_CONVERSATION_SYSTEM_NOTE}\n\n{}", texts.join("\n\n")),
            }],
        });
        changed = true;
    }
    if !changed {
        return body.clone();
    }
    let mut cp = body.clone();
    cp.insert("input".to_string(), Value::Array(out));
    cp
}

pub fn convert_input_to_messages(
    items: &[Value],
    reg: &ToolRegistry,
    req_triple: Option<&SearchTriple>,
    replay: Option<&mut SearchReplayCtx>,
) -> Result<Vec<Map<String, Value>>, crate::TranslateError> {
    convert_input_to_messages_with_cutoff(items, Some(reg), req_triple, replay, None)
}

pub fn convert_input_to_messages_opt(
    items: &[Value],
    reg: Option<&ToolRegistry>,
    req_triple: Option<&SearchTriple>,
    replay: Option<&mut SearchReplayCtx>,
) -> Result<Vec<Map<String, Value>>, crate::TranslateError> {
    convert_input_to_messages_with_cutoff(items, reg, req_triple, replay, None)
}

#[derive(Clone)]
struct PendingResult {
    block: Map<String, Value>,
    trail: bool,
}

fn flush_pending_msgs(
    msgs: &mut Vec<Map<String, Value>>,
    pending: &mut Vec<PendingResult>,
    all: bool,
) {
    let mut kept = Vec::new();
    for p in pending.drain(..) {
        if all || !p.trail {
            push_block(msgs, "assistant", p.block);
        } else {
            kept.push(p);
        }
    }
    *pending = kept;
}

pub fn convert_input_to_messages_with_cutoff(
    items: &[Value],
    reg: Option<&ToolRegistry>,
    req_triple: Option<&SearchTriple>,
    mut replay: Option<&mut SearchReplayCtx>,
    cutoff: Option<SystemTime>,
) -> Result<Vec<Map<String, Value>>, crate::TranslateError> {
    let mut msgs: Vec<Map<String, Value>> = Vec::new();
    let req_mask: Option<Vec<u8>> = req_triple.map(|t| t.mask().to_vec());
    let mut pending_search: Vec<PendingResult> = Vec::new();

    let mut trail_after = vec![false; items.len()];
    let mut has_tool = false;
    for i in (0..items.len()).rev() {
        trail_after[i] = has_tool;
        let item = items[i].as_object();
        if item.is_none() {
            continue;
        }
        match obj_str(item, "type") {
            "function_call" | "custom_tool_call" | "tool_search_call" => {
                if obj_str(item, "status") == "incomplete" {
                    continue;
                }
                has_tool = true;
            }
            "function_call_output"
            | "custom_tool_call_output"
            | "tool_search_output"
            | "input_text"
            | "input_image"
            | "input_file" => {
                has_tool = false;
            }
            "reasoning" | "web_search_call" | "server_tool_use" | "web_search_tool_result" => {}
            _ => match obj_str(item, "role") {
                "assistant" | "system" | "developer" => {}
                _ => has_tool = false,
            },
        }
    }

    for (idx, it) in items.iter().enumerate() {
        let Some(item) = it.as_object() else { continue };
        let item_type = obj_str(Some(item), "type").to_string();
        match item_type.as_str() {
            "function_call" | "custom_tool_call" | "tool_search_call" => {
                if obj_str(Some(item), "status") == "incomplete" {
                    continue;
                }
            }
            _ => {}
        }
        match item_type.as_str() {
            "function_call" => {
                let mut call_id = obj_str(Some(item), "call_id").to_string();
                if call_id.is_empty() {
                    call_id = obj_str(Some(item), "id").to_string();
                }
                let name = obj_str(Some(item), "name").to_string();
                let upstream_name =
                    chat_name_for_function(reg, &name, obj_str(Some(item), "namespace"));
                let args_str = obj_str(Some(item), "arguments");
                let input = if args_str.trim().is_empty() {
                    Value::Object(Map::new())
                } else {
                    go_unmarshal_any(args_str.as_bytes()).map_err(|e| {
                        crate::TranslateError::InvalidRequest(format!(
                            "invalid function_call arguments for '{name}': {e}"
                        ))
                    })?
                };
                let input_map = input.as_object().ok_or_else(|| {
                    crate::TranslateError::InvalidRequest(format!(
                        "function_call arguments for '{name}' must be a JSON object"
                    ))
                })?;
                let clean_input = sanitize_tool_use_input(&name, Some(input_map))
                    .map(Value::Object)
                    .unwrap_or(Value::Null);
                let mut blk = Map::new();
                blk.insert("type".to_string(), Value::String("tool_use".to_string()));
                blk.insert("id".to_string(), Value::String(call_id));
                blk.insert("name".to_string(), Value::String(upstream_name));
                blk.insert("input".to_string(), clean_input);
                push_block(&mut msgs, "assistant", blk);
            }
            "custom_tool_call" => {
                let mut call_id = obj_str(Some(item), "call_id").to_string();
                if call_id.is_empty() {
                    call_id = obj_str(Some(item), "id").to_string();
                }
                let input = item.get("input").cloned().unwrap_or(Value::Null);
                let name = obj_str(Some(item), "name");
                let up_name = chat_name_for_function(reg, name, obj_str(Some(item), "namespace"));
                let mut blk = Map::new();
                blk.insert("type".to_string(), Value::String("tool_use".to_string()));
                blk.insert("id".to_string(), Value::String(call_id));
                blk.insert("name".to_string(), Value::String(up_name));
                blk.insert(
                    "input".to_string(),
                    json!({ CUSTOM_TOOL_INPUT_FIELD: input }),
                );
                push_block(&mut msgs, "assistant", blk);
            }
            "tool_search_call" => {
                let mut call_id = obj_str(Some(item), "call_id").to_string();
                if call_id.is_empty() {
                    call_id = obj_str(Some(item), "id").to_string();
                }
                let input = item
                    .get("arguments")
                    .and_then(|v| v.as_object())
                    .cloned()
                    .unwrap_or_default();
                let mut blk = Map::new();
                blk.insert("type".to_string(), Value::String("tool_use".to_string()));
                blk.insert("id".to_string(), Value::String(call_id));
                blk.insert(
                    "name".to_string(),
                    Value::String(TOOL_SEARCH_PROXY_NAME.to_string()),
                );
                blk.insert("input".to_string(), Value::Object(input));
                push_block(&mut msgs, "assistant", blk);
            }
            "function_call_output" | "custom_tool_call_output" | "tool_search_output" => {
                flush_pending_msgs(&mut msgs, &mut pending_search, true);
                let call_id = obj_str(Some(item), "call_id").to_string();
                let (content, is_error) = tool_result_content_from_responses_item(item);
                let mut block = Map::new();
                block.insert("type".to_string(), Value::String("tool_result".to_string()));
                block.insert("tool_use_id".to_string(), Value::String(call_id));
                block.insert("content".to_string(), content);
                if is_error {
                    block.insert("is_error".to_string(), Value::Bool(true));
                }
                push_tool_result_block(&mut msgs, block);
            }
            "input_text" => {
                flush_pending_msgs(&mut msgs, &mut pending_search, true);
                let t = strip_search_query_echo(obj_str(Some(item), "text"));
                if is_meaningful_text(&t) {
                    push_block(
                        &mut msgs,
                        "user",
                        json!({"type": "text", "text": t})
                            .as_object()
                            .unwrap()
                            .clone(),
                    );
                }
            }
            "input_image" | "input_file" => {
                flush_pending_msgs(&mut msgs, &mut pending_search, true);
                push_media_part(&mut msgs, "user", item);
            }
            "reasoning" => {
                let enc = obj_str(Some(item), "encrypted_content");
                if let Some(b) = decode_thinking_envelope(enc) {
                    flush_pending_msgs(&mut msgs, &mut pending_search, false);
                    push_assistant_thinking_block(&mut msgs, b);
                } else if let Some((tri, blocks, ts_opt)) =
                    decode_search_envelope_inner(enc, req_mask.as_deref().unwrap_or(&[]))
                {
                    let origin_ok = req_triple.map_or(false, |rt| rt.same_origin(&tri));
                    if origin_ok {
                        let active_cutoff = match (&replay, cutoff) {
                            (Some(r), Some(c)) if !r.conv_id.is_empty() => Some(c),
                            _ => None,
                        };
                        let strip = match active_cutoff {
                            Some(c) => ts_opt.map_or(true, |t| t <= c),
                            None => false,
                        };
                        if strip {
                            if let Some(r) = replay.as_deref_mut() {
                                r.proactive_cutoff += blocks.len();
                            }
                        } else {
                            flush_pending_msgs(&mut msgs, &mut pending_search, false);
                            for b in blocks {
                                if obj_str(Some(&b), "type") == "web_search_tool_result" {
                                    pending_search.push(PendingResult {
                                        block: b,
                                        trail: trail_after[idx],
                                    });
                                } else {
                                    push_block(&mut msgs, "assistant", b);
                                }
                            }
                            if let Some(r) = replay.as_deref_mut() {
                                if let Some(t) = ts_opt {
                                    r.restored.push(t);
                                }
                            }
                        }
                    }
                }
            }
            "web_search_call" | "server_tool_use" | "web_search_tool_result" => {
                flush_pending_msgs(&mut msgs, &mut pending_search, false);
                for b in search_blocks_from_responses_item(item) {
                    if obj_str(Some(&b), "type") == "web_search_tool_result" {
                        pending_search.push(PendingResult {
                            block: b,
                            trail: trail_after[idx],
                        });
                    } else {
                        push_block(&mut msgs, "assistant", b);
                    }
                }
            }
            _ => {
                let mut role = obj_str(Some(item), "role").to_string();
                if role.is_empty() {
                    role = "user".to_string();
                }
                if role == "system" || role == "developer" {
                    continue;
                }
                let anth_role = if role == "assistant" {
                    "assistant"
                } else {
                    "user"
                };
                if anth_role == "user" {
                    flush_pending_msgs(&mut msgs, &mut pending_search, true);
                } else {
                    flush_pending_msgs(&mut msgs, &mut pending_search, false);
                }
                match item.get("content") {
                    Some(Value::String(c)) => {
                        let t = strip_search_query_echo(c);
                        if is_meaningful_text(&t) {
                            push_block(
                                &mut msgs,
                                anth_role,
                                json!({"type": "text", "text": t})
                                    .as_object()
                                    .unwrap()
                                    .clone(),
                            );
                        }
                    }
                    Some(Value::Array(arr)) => {
                        for p in arr {
                            let pm = p.as_object();
                            match obj_str(pm, "type") {
                                "input_text" | "output_text" => {
                                    let t = strip_search_query_echo(obj_str(pm, "text"));
                                    if is_meaningful_text(&t) {
                                        push_block(
                                            &mut msgs,
                                            anth_role,
                                            json!({"type": "text", "text": t})
                                                .as_object()
                                                .unwrap()
                                                .clone(),
                                        );
                                    }
                                }
                                "refusal" => {
                                    let t = strip_search_query_echo(obj_str(pm, "refusal"));
                                    if is_meaningful_text(&t) {
                                        push_block(
                                            &mut msgs,
                                            anth_role,
                                            json!({"type": "text", "text": t})
                                                .as_object()
                                                .unwrap()
                                                .clone(),
                                        );
                                    }
                                }
                                "input_image" | "input_file" => {
                                    if let Some(pm) = pm {
                                        push_media_part(&mut msgs, anth_role, pm);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    flush_pending_msgs(&mut msgs, &mut pending_search, true);
    Ok(msgs)
}

pub fn tool_result_content_from_responses_item(item: &Map<String, Value>) -> (Value, bool) {
    match item.get("output") {
        Some(Value::String(out)) => {
            let (content, is_error, ok) =
                crate::responses_tools::alternate_image_tool_result_content(&Value::String(
                    out.clone(),
                ));
            if ok {
                return (Value::Array(content), is_error);
            }
            (Value::String(out.clone()), false)
        }
        Some(Value::Array(arr)) => {
            let mut content: Vec<Value> = Vec::new();
            let mut is_error = false;
            for p in arr {
                let pm = p.as_object();
                match obj_str(pm, "type") {
                    "input_text" | "output_text" => {
                        let t = obj_str(pm, "text");
                        if t == TOOL_RESULT_ERROR_MARKER {
                            is_error = true;
                        } else if !t.is_empty() {
                            content.push(json!({"type": "text", "text": t}));
                        }
                    }
                    "input_image" => {
                        if let Some(b) = image_block_from_input_image(pm) {
                            content.push(Value::Object(b));
                        } else {
                            content.push(json!({"type": "text", "text": canonical_json_value(p)}));
                        }
                    }
                    "input_file" => {
                        if let Some(b) = document_block_from_input_file(pm) {
                            content.push(Value::Object(b));
                        } else {
                            content.push(json!({"type": "text", "text": canonical_json_value(p)}));
                        }
                    }
                    _ => {
                        let (ac, ae, ok) =
                            crate::responses_tools::alternate_image_tool_result_content(p);
                        if ok {
                            is_error = is_error || ae;
                            content.extend(ac);
                        } else {
                            content.push(json!({"type": "text", "text": canonical_json_value(p)}));
                        }
                    }
                }
            }
            let v = if content.is_empty() {
                Value::Null
            } else {
                Value::Array(content)
            };
            (v, is_error)
        }
        None | Some(Value::Null) => (
            Value::String(canonical_json_value(&Value::Object(item.clone()))),
            false,
        ),
        Some(out) => {
            let (content, is_error, ok) =
                crate::responses_tools::alternate_image_tool_result_content(out);
            if ok {
                return (Value::Array(content), is_error);
            }
            (Value::String(canonical_json_value(out)), false)
        }
    }
}

pub fn image_block_from_input_image(
    part: Option<&Map<String, Value>>,
) -> Option<Map<String, Value>> {
    let part = part?;
    let mut url = obj_str(Some(part), "image_url").to_string();
    if url.is_empty() {
        url = obj_str(part.get("image_url").and_then(|v| v.as_object()), "url").to_string();
    }
    if url.is_empty() {
        return None;
    }
    if let Some(rest) = url.strip_prefix("data:") {
        let comma = rest.find(',')?;
        let meta = &rest[..comma];
        let data = &rest[comma + 1..];
        let mut media_type = meta.split(';').next().unwrap_or("");
        if media_type.is_empty() {
            media_type = "image/png";
        }
        return Some(
            json!({
                "type": "image",
                "source": {"type": "base64", "media_type": media_type, "data": data},
            })
            .as_object()
            .unwrap()
            .clone(),
        );
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        return Some(
            json!({"type": "image", "source": {"type": "url", "url": url}})
                .as_object()
                .unwrap()
                .clone(),
        );
    }
    None
}

pub fn push_block(msgs: &mut Vec<Map<String, Value>>, role: &str, block: Map<String, Value>) {
    if let Some(last) = msgs.last_mut() {
        if obj_str(Some(last), "role") == role {
            if let Some(arr) = last.get("content").and_then(|v| v.as_array()).cloned() {
                let mut arr = arr;
                arr.push(Value::Object(block));
                last.insert("content".to_string(), Value::Array(arr));
                return;
            }
        }
    }
    msgs.push(
        json!({"role": role, "content": [Value::Object(block)]})
            .as_object()
            .unwrap()
            .clone(),
    );
}

pub fn push_media_part(msgs: &mut Vec<Map<String, Value>>, role: &str, pm: &Map<String, Value>) {
    let mut b: Option<Map<String, Value>> = match obj_str(Some(pm), "type") {
        "input_image" => image_block_from_input_image(Some(pm)),
        "input_file" => document_block_from_input_file(Some(pm)),
        _ => None,
    };
    if b.is_none() {
        b = Some(
            json!({"type": "text", "text": canonical_json_value(&Value::Object(pm.clone()))})
                .as_object()
                .unwrap()
                .clone(),
        );
    }
    push_block(msgs, role, b.unwrap());
}

pub fn push_tool_result_block(msgs: &mut Vec<Map<String, Value>>, block: Map<String, Value>) {
    if let Some(last) = msgs.last_mut() {
        if obj_str(Some(last), "role") == "user" {
            if let Some(arr) = last.get("content").and_then(|v| v.as_array()).cloned() {
                let mut arr = arr;
                let mut insert_at = arr.len();
                for (i, b) in arr.iter().enumerate() {
                    if obj_str(b.as_object(), "type") != "tool_result" {
                        insert_at = i;
                        break;
                    }
                }
                arr.insert(insert_at, Value::Object(block));
                last.insert("content".to_string(), Value::Array(arr));
                return;
            }
        }
    }
    msgs.push(
        json!({"role": "user", "content": [Value::Object(block)]})
            .as_object()
            .unwrap()
            .clone(),
    );
}

pub fn push_assistant_thinking_block(
    msgs: &mut Vec<Map<String, Value>>,
    block: Map<String, Value>,
) {
    if let Some(last) = msgs.last_mut() {
        if obj_str(Some(last), "role") == "assistant" {
            if let Some(arr) = last.get("content").and_then(|v| v.as_array()).cloned() {
                let mut arr = arr;
                let mut idx = 0usize;
                while idx < arr.len() {
                    let t = obj_str(arr[idx].as_object(), "type");
                    if t != "thinking" && t != "redacted_thinking" {
                        break;
                    }
                    idx += 1;
                }
                arr.insert(idx, Value::Object(block));
                last.insert("content".to_string(), Value::Array(arr));
                return;
            }
        }
    }
    push_block(msgs, "assistant", block);
}

pub fn ensure_leading_user_message(msgs: Vec<Map<String, Value>>) -> Vec<Map<String, Value>> {
    if msgs.is_empty() || obj_str(msgs.first(), "role") == "user" {
        return msgs;
    }
    let head: Map<String, Value> = json!({
        "role": "user",
        "content": [{"type": "text", "text": "(continuing the conversation)"}],
    })
    .as_object()
    .unwrap()
    .clone();
    let mut out = Vec::with_capacity(msgs.len() + 1);
    out.push(head);
    out.extend(msgs);
    out
}

pub fn drop_incomplete_tool_turns(msgs: Vec<Map<String, Value>>) -> Vec<Map<String, Value>> {
    let mut out: Vec<Map<String, Value>> = Vec::new();
    let mut i = 0usize;
    while i < msgs.len() {
        let m = msgs[i].clone();
        let tool_use_ids = message_block_ids(&m, "tool_use", "id");
        if obj_str(Some(&m), "role") != "assistant" || tool_use_ids.is_empty() {
            let m2 = if obj_str(Some(&m), "role") == "user" {
                drop_tool_result_blocks(&m)
            } else {
                m
            };
            if message_has_content(&m2) {
                out.push(m2);
            }
            i += 1;
            continue;
        }
        let paired = if i + 1 < msgs.len() && obj_str(Some(&msgs[i + 1]), "role") == "user" {
            Some(msgs[i + 1].clone())
        } else {
            None
        };
        let mut tool_result_ids: BTreeSet<String> = BTreeSet::new();
        if let Some(p) = &paired {
            for id in message_block_ids(p, "tool_result", "tool_use_id") {
                tool_result_ids.insert(id);
            }
        }
        let mut complete = paired.is_some();
        if complete {
            for id in &tool_use_ids {
                if id.is_empty() || !tool_result_ids.contains(id) {
                    complete = false;
                    break;
                }
            }
        }
        if complete {
            out.push(m);
            if let Some(ref p) = paired {
                out.push(p.clone());
            }
        } else if let Some(ref p) = paired {
            let m2 = drop_tool_result_blocks(p);
            if message_has_content(&m2) {
                out.push(m2);
            }
        }
        if paired.is_some() {
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

pub fn message_block_ids(m: &Map<String, Value>, block_type: &str, id_field: &str) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(arr) = m.get("content").and_then(|v| v.as_array()) {
        for b in arr {
            let bm = b.as_object();
            if obj_str(bm, "type") == block_type {
                ids.push(obj_str(bm, id_field).to_string());
            }
        }
    }
    ids
}

pub fn drop_tool_result_blocks(m: &Map<String, Value>) -> Map<String, Value> {
    let Some(arr) = m.get("content").and_then(|v| v.as_array()) else {
        return m.clone();
    };
    let mut kept: Vec<Value> = Vec::new();
    for b in arr {
        if obj_str(b.as_object(), "type") != "tool_result" {
            kept.push(b.clone());
        }
    }
    let mut cp = m.clone();
    cp.insert(
        "content".to_string(),
        if kept.is_empty() {
            Value::Null
        } else {
            Value::Array(kept)
        },
    );
    cp
}

pub fn message_has_content(m: &Map<String, Value>) -> bool {
    match m.get("content").and_then(|v| v.as_array()) {
        Some(arr) => !arr.is_empty(),
        None => true,
    }
}

pub fn drop_empty_messages(msgs: Vec<Map<String, Value>>) -> Vec<Map<String, Value>> {
    msgs.into_iter().filter(message_has_content).collect()
}

pub fn trim_trailing_assistant_text(msgs: &mut [Map<String, Value>]) {
    let Some(last) = msgs.last_mut() else { return };
    if obj_str(Some(last), "role") != "assistant" {
        return;
    }
    let Some(arr) = last.get("content").and_then(|v| v.as_array()).cloned() else {
        return;
    };
    if arr.is_empty() {
        return;
    }
    let mut arr = arr;
    let last_blk = arr.last().and_then(|v| v.as_object()).cloned();
    let Some(blk) = last_blk else { return };
    if obj_str(Some(&blk), "type") != "text" {
        return;
    }
    let text = obj_str(Some(&blk), "text").to_string();
    let trimmed = text.trim_end_matches([' ', '\t', '\r', '\n']).to_string();
    if trimmed.is_empty() {
        arr.pop();
    } else if trimmed != text {
        let mut nb = blk;
        nb.insert("text".to_string(), Value::String(trimmed));
        let idx = arr.len() - 1;
        arr[idx] = Value::Object(nb);
    }
    last.insert("content".to_string(), Value::Array(arr));
}

pub fn effort_to_thinking_budget(effort: &str) -> i64 {
    match effort.trim().to_lowercase().as_str() {
        "minimal" | "low" => 2048,
        "medium" => 8192,
        "high" => 16384,
        "xhigh" | "max" | "ultra" => 24576,
        _ => 0,
    }
}

pub fn normalize_thinking_model_name(model: &str) -> String {
    model.trim().to_lowercase().replace(['.', '_'], "-")
}

pub fn thinking_model_contains(model: &str, needles: &[&str]) -> bool {
    let n = normalize_thinking_model_name(model);
    needles.iter().any(|s| n.contains(s))
}

pub fn uses_adaptive_thinking(model: &str) -> bool {
    thinking_model_contains(
        model,
        &[
            "fable-5",
            "mythos-5",
            "mythos-preview",
            "sonnet-5",
            "opus-4-8",
            "opus-4-7",
            "opus-4-6",
            "sonnet-4-6",
        ],
    )
}

pub fn adaptive_thinking_is_default(model: &str) -> bool {
    thinking_model_contains(
        model,
        &["fable-5", "mythos-5", "mythos-preview", "sonnet-5"],
    )
}

pub fn thinking_cannot_be_disabled(model: &str) -> bool {
    thinking_model_contains(model, &["fable-5", "mythos-5"])
}

pub fn codex_effort_to_anthropic(effort: &str) -> String {
    match effort.trim().to_lowercase().as_str() {
        "minimal" | "low" => "low".to_string(),
        "medium" => "medium".to_string(),
        "high" => "high".to_string(),
        "xhigh" | "max" | "ultra" => "max".to_string(),
        _ => String::new(),
    }
}

pub fn reasoning_explicitly_disabled(effort: &str) -> bool {
    matches!(
        effort.trim().to_lowercase().as_str(),
        "none" | "off" | "disabled"
    )
}

pub fn responses_reasoning_echo(body: &Map<String, Value>) -> Option<Map<String, Value>> {
    let r = body.get("reasoning").and_then(|v| v.as_object())?;
    let mut echo = Map::new();
    let e = obj_str(Some(r), "effort");
    if !e.is_empty() {
        echo.insert("effort".to_string(), Value::String(e.to_string()));
    }
    let s = obj_str(Some(r), "summary");
    if !s.is_empty() {
        echo.insert("summary".to_string(), Value::String(s.to_string()));
    }
    if echo.is_empty() {
        None
    } else {
        Some(echo)
    }
}

pub fn responses_think_mode(body: &Map<String, Value>) -> String {
    let effort = obj_str(body.get("reasoning").and_then(|v| v.as_object()), "effort");
    if effort.is_empty() {
        return String::new();
    }
    if reasoning_explicitly_disabled(effort) {
        return "关".to_string();
    }
    effort.to_string()
}

pub fn trailing_turn_supports_thinking(msgs: &[Map<String, Value>]) -> bool {
    let Some(last) = msgs.last() else {
        return false;
    };
    if obj_str(Some(last), "role") != "user" {
        return false;
    }
    let mut tool_result_ids: Vec<String> = Vec::new();
    if let Some(blocks) = last.get("content").and_then(|v| v.as_array()) {
        for b in blocks {
            let blk = b.as_object();
            if obj_str(blk, "type") != "tool_result" {
                continue;
            }
            let id = obj_str(blk, "tool_use_id");
            if id.is_empty() {
                return false;
            }
            tool_result_ids.push(id.to_string());
        }
    }
    if tool_result_ids.is_empty() {
        return true;
    }
    if msgs.len() < 2 {
        return false;
    }
    let paired = &msgs[msgs.len() - 2];
    if obj_str(Some(paired), "role") != "assistant" {
        return false;
    }
    let Some(blocks) = paired.get("content").and_then(|v| v.as_array()) else {
        return false;
    };
    let mut has_signed_thinking = false;
    let mut tool_use_ids: BTreeSet<String> = BTreeSet::new();
    for b in blocks {
        let blk = b.as_object();
        match obj_str(blk, "type") {
            "thinking" | "redacted_thinking" => has_signed_thinking = true,
            "tool_use" => {
                let id = obj_str(blk, "id");
                if !id.is_empty() {
                    tool_use_ids.insert(id.to_string());
                }
            }
            _ => {}
        }
    }
    if !has_signed_thinking {
        return false;
    }
    tool_result_ids.iter().all(|id| tool_use_ids.contains(id))
}

pub fn map_tool_choice_to_anthropic(tc: &Value, reg: Option<&ToolRegistry>) -> Map<String, Value> {
    match tc {
        Value::String(v) => match v.as_str() {
            "required" => json!({"type": "any"}),
            "none" => json!({"type": "none"}),
            _ => json!({"type": "auto"}),
        }
        .as_object()
        .unwrap()
        .clone(),
        Value::Object(v) => {
            let out = match obj_str(Some(v), "type") {
                "function" => {
                    let name = chat_name_for_function(
                        reg,
                        obj_str(Some(v), "name"),
                        obj_str(Some(v), "namespace"),
                    );
                    json!({"type": "tool", "name": name})
                }
                "custom" => json!({"type": "tool", "name": obj_str(Some(v), "name")}),
                "tool_search" => json!({"type": "tool", "name": TOOL_SEARCH_PROXY_NAME}),
                _ => json!({"type": "auto"}),
            };
            out.as_object().cloned().unwrap_or_default()
        }
        _ => json!({"type": "auto"}).as_object().unwrap().clone(),
    }
}

pub fn encode_thinking_envelope(block: &Map<String, Value>) -> String {
    match obj_str(Some(block), "type") {
        "thinking" => {
            if obj_str(Some(block), "signature").is_empty() {
                return String::new();
            }
        }
        "redacted_thinking" => {
            if obj_str(Some(block), "data").is_empty() {
                return String::new();
            }
        }
        _ => return String::new(),
    }
    let b = to_go_vec(&Value::Object(block.clone()), true);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

pub fn decode_thinking_envelope(s: &str) -> Option<Map<String, Value>> {
    // New envelopes are pure base64url (no proxy-identifying prefix, matching OpenAI's opaque
    // encrypted_content shape). Legacy envelopes with the prefix remain readable for replay.
    let rest = s.strip_prefix(THINKING_ENVELOPE_PREFIX).unwrap_or(s);
    let b = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(rest.as_bytes())
        .ok()?;
    let block = match p429_jsonutil::parse_go_value(&b) {
        Some(Value::Object(m)) => m,
        _ => return None,
    };
    if encode_thinking_envelope(&block).is_empty() {
        return None;
    }
    Some(block)
}

pub fn new_search_triple(url: &str, model: &str, api: &str) -> SearchTriple {
    SearchTriple::new(url, model, api)
}

pub fn search_env_mask(api: &str) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(b"p429-search-mask\x00");
    h.update(api.as_bytes());
    h.finalize().to_vec()
}

pub fn hash_search_key(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))[..16].to_string()
}

pub fn xor_search_mask(mask: &[u8], p: &[u8]) -> Vec<u8> {
    if mask.is_empty() {
        return Vec::new();
    }
    p.iter()
        .enumerate()
        .map(|(i, &b)| b ^ mask[i % mask.len()])
        .collect()
}

/// Builds the exact Go `json.Marshal` payload bytes for a search envelope:
/// outer map keys sorted (`b`, `t`, `ts`), while `t` is a struct marshaled in field order `u`, `m`, `k`.
fn search_envelope_payload_bytes(
    t: &SearchTriple,
    use_blk: &Map<String, Value>,
    res_blk: &Map<String, Value>,
    ts: i64,
    include_ts: bool,
) -> Vec<u8> {
    let b_arr = Value::Array(vec![
        Value::Object(use_blk.clone()),
        Value::Object(res_blk.clone()),
    ]);
    let b_bytes = to_go_json_vec(&b_arr);
    let t_bytes = format!(
        "{{\"u\":{},\"m\":{},\"k\":{}}}",
        p429_pipeline::quote_go_json_str(&t.url, true),
        p429_pipeline::quote_go_json_str(&t.model, true),
        p429_pipeline::quote_go_json_str(&t.key_h, true),
    );
    let mut payload = Vec::new();
    payload.extend_from_slice(b"{\"b\":");
    payload.extend_from_slice(&b_bytes);
    payload.extend_from_slice(b",\"t\":");
    payload.extend_from_slice(t_bytes.as_bytes());
    if include_ts {
        payload.extend_from_slice(format!(",\"ts\":{ts}").as_bytes());
    }
    payload.extend_from_slice(b"}");
    payload
}

fn encode_search_envelope_core(
    t: Option<&SearchTriple>,
    use_blk: Option<&Map<String, Value>>,
    res_blk: Option<&Map<String, Value>>,
    ts: i64,
    include_ts: bool,
) -> String {
    let (Some(t), Some(use_blk), Some(res_blk)) = (t, use_blk, res_blk) else {
        return String::new();
    };
    if obj_str(use_blk.get("input").and_then(|v| v.as_object()), "query").is_empty() {
        return String::new();
    }
    let mut use_blk_eff = use_blk.clone();
    let tid = obj_str(Some(res_blk), "tool_use_id");
    if !tid.is_empty() && obj_str(Some(use_blk), "id") != tid {
        use_blk_eff.insert("id".to_string(), Value::String(tid.to_string()));
    }
    let mask = t.mask();
    if mask.is_empty() {
        return String::new();
    }
    let payload = search_envelope_payload_bytes(t, &use_blk_eff, res_blk, ts, include_ts);
    let xored = xor_search_mask(mask, &payload);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(xored)
}

pub fn encode_search_envelope_at(
    t: &SearchTriple,
    use_blk: &Map<String, Value>,
    res_blk: &Map<String, Value>,
    ts: i64,
) -> String {
    encode_search_envelope_core(Some(t), Some(use_blk), Some(res_blk), ts, true)
}

pub fn encode_search_envelope(
    t: Option<&SearchTriple>,
    use_blk: Option<&Map<String, Value>>,
    res_blk: Option<&Map<String, Value>>,
) -> String {
    encode_search_envelope_core(t, use_blk, res_blk, crate::util::unix_secs_now(), true)
}

pub fn encode_search_envelope_with_ts(
    t: Option<&SearchTriple>,
    use_blk: Option<&Map<String, Value>>,
    res_blk: Option<&Map<String, Value>>,
    ts: i64,
) -> String {
    encode_search_envelope_core(t, use_blk, res_blk, ts, ts > 0)
}

pub(crate) fn decode_search_envelope_inner(
    s: &str,
    mask: &[u8],
) -> Option<(SearchTriple, Vec<Map<String, Value>>, Option<SystemTime>)> {
    let rest = s.strip_prefix(SEARCH_ENVELOPE_PREFIX).unwrap_or(s);
    if mask.is_empty() || rest.is_empty() {
        return None;
    }
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(rest.as_bytes())
        .ok()?;
    let b = xor_search_mask(mask, &raw);
    let root = p429_jsonutil::parse_go_value(&b)?;
    let obj = root.as_object()?;
    let t_map = obj.get("t")?.as_object()?;
    let str_field = |k: &str| -> Option<String> {
        match t_map.get(k) {
            None | Some(Value::Null) => Some(String::new()),
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => None,
        }
    };
    let mut t_clean = Map::new();
    t_clean.insert("u".to_string(), Value::String(str_field("u")?));
    t_clean.insert("m".to_string(), Value::String(str_field("m")?));
    t_clean.insert("k".to_string(), Value::String(str_field("k")?));
    // `pipeline::SearchTriple` deserialization leaves `mask` empty like Go's unexported `mask`.
    let triple: SearchTriple = serde_json::from_value(Value::Object(t_clean)).ok()?;
    let b_arr = obj.get("b").and_then(|v| v.as_array())?;
    if b_arr.len() != 2 {
        return None;
    }
    let b0 = b_arr[0].as_object()?.clone();
    let b1 = b_arr[1].as_object()?.clone();
    if obj_str(Some(&b0), "type") != "server_tool_use"
        || obj_str(Some(&b1), "type") != "web_search_tool_result"
    {
        return None;
    }
    // Go unmarshals `ts` into `int64`, which accepts integer literals only (no fraction or exponent).
    let strict_root: Value = serde_json::from_slice(&b).ok()?;
    let ts_i = match strict_root.get("ts") {
        None | Some(Value::Null) => 0,
        Some(v) => v.as_i64()?,
    };
    let ts_opt = if ts_i > 0 {
        Some(UNIX_EPOCH + Duration::from_secs(ts_i as u64))
    } else {
        None
    };
    Some((triple, vec![b0, b1], ts_opt))
}

pub fn decode_search_envelope(
    s: &str,
    mask: &[u8],
) -> Option<(SearchTriple, Vec<Map<String, Value>>, SystemTime)> {
    let (t, blocks, ts_opt) = decode_search_envelope_inner(s, mask)?;
    Some((t, blocks, ts_opt.unwrap_or_else(go_zero_system_time)))
}

pub fn strip_search_blocks_in_body(body: &[u8]) -> (Vec<u8>, usize, bool) {
    let mut m = match parse_go_map_bytes(body) {
        Ok(Some(m)) => m,
        _ => return (Vec::new(), 0, false),
    };
    let Some(msgs) = m.get("messages").and_then(|v| v.as_array()).cloned() else {
        return (Vec::new(), 0, false);
    };
    let mut stripped = false;
    let mut n = 0usize;
    let mut new_msgs: Vec<Value> = Vec::new();
    for mi in msgs {
        let msg = mi.as_object();
        let content = msg
            .and_then(|m| m.get("content"))
            .and_then(|v| v.as_array());
        if msg.is_none() || content.is_none() {
            new_msgs.push(mi.clone());
            continue;
        }
        let mut nc: Vec<Value> = Vec::new();
        for c in content.unwrap() {
            let t = obj_str(c.as_object(), "type");
            if t == "server_tool_use" || t == "web_search_tool_result" {
                stripped = true;
                n += 1;
                continue;
            }
            nc.push(c.clone());
        }
        if nc.is_empty() {
            stripped = true;
            continue;
        }
        let mut m2 = msg.unwrap().clone();
        m2.insert("content".to_string(), Value::Array(nc));
        new_msgs.push(Value::Object(m2));
    }
    if !stripped {
        return (Vec::new(), 0, false);
    }
    let merged = merge_same_role_messages(new_msgs);
    m.insert(
        "messages".to_string(),
        if merged.is_empty() {
            Value::Null
        } else {
            Value::Array(merged)
        },
    );
    (to_go_json_vec(&Value::Object(m)), n, true)
}

pub fn merge_same_role_messages(msgs: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for mi in msgs {
        let msg = mi.as_object();
        if !out.is_empty() && msg.is_some() {
            let last_idx = out.len() - 1;
            let prev = out[last_idx].as_object().cloned();
            if let Some(prev) = prev {
                let pc = prev.get("content").and_then(|v| v.as_array()).cloned();
                let cc = msg
                    .and_then(|m| m.get("content"))
                    .and_then(|v| v.as_array())
                    .cloned();
                let prole = obj_str(Some(&prev), "role");
                let mrole = obj_str(msg, "role");
                if let (Some(pc), Some(cc)) = (pc, cc) {
                    if !prole.is_empty() && prole == mrole {
                        let mut combined = pc;
                        combined.extend(cc);
                        let mut pm2 = prev;
                        pm2.insert("content".to_string(), Value::Array(combined));
                        out[last_idx] = Value::Object(pm2);
                        continue;
                    }
                }
            }
        }
        out.push(mi);
    }
    out
}

pub(crate) fn is_incomplete_max_output_tokens_map(m: &Map<String, Value>) -> bool {
    m.get("status").and_then(|s| s.as_str()) == Some("incomplete")
        && m.get("incomplete_details")
            .and_then(|d| d.get("reason"))
            .and_then(|r| r.as_str())
            == Some("max_output_tokens")
}

pub fn map_stop_reason_to_status(stop: &str) -> (&'static str, &'static str) {
    match stop {
        "max_tokens" | "model_context_window_exceeded" => ("incomplete", "max_output_tokens"),
        "refusal" => ("incomplete", "content_filter"),
        _ => ("completed", ""),
    }
}

pub fn build_responses_usage(usage: Option<&Map<String, Value>>) -> Map<String, Value> {
    build_responses_usage_with_strip(usage, false)
}

/// Builds Responses usage. `output_tokens` is always the real upstream total (never reduced to
/// visible text length). When thinking blocks were stripped from downstream (`strip_thinking`),
/// omit `output_tokens_details` unless upstream reported a real thinking/reasoning token count,
/// instead of fabricating `reasoning_tokens: 0`.
pub fn build_responses_usage_with_strip(
    usage: Option<&Map<String, Value>>,
    strip_thinking: bool,
) -> Map<String, Value> {
    let fresh = usage
        .map(|u| u.get("input_tokens").map(to_int64).unwrap_or(0))
        .unwrap_or(0);
    let output = usage
        .map(|u| u.get("output_tokens").map(to_int64).unwrap_or(0))
        .unwrap_or(0);
    let cache_read = usage
        .map(|u| u.get("cache_read_input_tokens").map(to_int64).unwrap_or(0))
        .unwrap_or(0);
    let cache_creation = usage
        .map(|u| {
            u.get("cache_creation_input_tokens")
                .map(to_int64)
                .unwrap_or(0)
        })
        .unwrap_or(0);
    let real_reasoning = usage
        .and_then(|u| u.get("output_tokens_details"))
        .and_then(|v| v.as_object())
        .and_then(|d| {
            d.get("thinking_tokens")
                .map(to_int64)
                .or_else(|| d.get("reasoning_tokens").map(to_int64))
        });
    let input = fresh + cache_read + cache_creation;
    let mut details = Map::new();
    details.insert("cached_tokens".to_string(), Value::from(cache_read));
    if cache_creation > 0 {
        details.insert(
            "cache_write_tokens".to_string(),
            Value::from(cache_creation),
        );
    }
    let mut result = Map::new();
    result.insert("input_tokens".to_string(), Value::from(input));
    result.insert("output_tokens".to_string(), Value::from(output));
    result.insert("total_tokens".to_string(), Value::from(input + output));
    if !strip_thinking {
        let reasoning = real_reasoning.unwrap_or(0);
        result.insert(
            "output_tokens_details".to_string(),
            json!({"reasoning_tokens": reasoning}),
        );
    } else if let Some(reasoning) = real_reasoning {
        result.insert(
            "output_tokens_details".to_string(),
            json!({"reasoning_tokens": reasoning}),
        );
    }
    result.insert("input_tokens_details".to_string(), Value::Object(details));
    if cache_creation > 0 {
        result.insert(
            "cache_creation_input_tokens".to_string(),
            Value::from(cache_creation),
        );
    }
    result
}

pub fn anthropic_to_responses_object(
    msg: &Map<String, Value>,
    model: &str,
    reg: &ToolRegistry,
    triple: Option<&SearchTriple>,
    strip_thinking: bool,
) -> Map<String, Value> {
    anthropic_to_responses_object_opt(msg, model, Some(reg), triple, strip_thinking)
}

fn flush_object_text(
    output: &mut Vec<Value>,
    text_parts: &mut Vec<Value>,
    response_id: &str,
    item_status: &str,
) {
    if text_parts.is_empty() {
        return;
    }
    output.push(Value::Object(
        json!({
            "id": crate::util::clean_openai_hex_id("msg_", &format!("{response_id}:{}", output.len())),
            "type": "message",
            "status": item_status,
            "role": "assistant",
            "content": std::mem::take(text_parts),
        })
        .as_object()
        .unwrap()
        .clone(),
    ));
}

pub fn anthropic_to_responses_object_opt(
    msg: &Map<String, Value>,
    model: &str,
    reg: Option<&ToolRegistry>,
    triple: Option<&SearchTriple>,
    strip_thinking: bool,
) -> Map<String, Value> {
    let id = obj_str(Some(msg), "id");
    let response_id = crate::util::clean_response_id(id, Some(msg));
    let (status, incomplete_reason) = map_stop_reason_to_status(obj_str(Some(msg), "stop_reason"));
    let item_status = if status == "incomplete" {
        "incomplete"
    } else {
        "completed"
    };
    let mut output: Vec<Value> = Vec::new();
    let mut text_parts: Vec<Value> = Vec::new();
    let mut last_search_use: Option<Map<String, Value>> = None;
    let mut pending_citations: Vec<WebCitation> = Vec::new();
    let mut dsml_call_seq: i64 = 0;

    if let Some(arr) = msg.get("content").and_then(|v| v.as_array()) {
        for b in arr {
            let blk = b.as_object();
            match obj_str(blk, "type") {
                "text" => {
                    let t = strip_search_query_echo(obj_str(blk, "text"));
                    if t.trim().is_empty() {
                        continue;
                    }
                    if !dsml_recovery_enabled(reg) {
                        text_parts.push(json!({
                            "type": "output_text",
                            "text": t,
                            "annotations": Value::Array(citation_annotations(&pending_citations, &t)),
                        }));
                        pending_citations.clear();
                        continue;
                    }
                    for ev in split_dsml_text(&t) {
                        match ev.kind {
                            DsmlEventKind::Text => {
                                if ev.text.trim().is_empty() {
                                    continue;
                                }
                                text_parts.push(json!({
                                    "type": "output_text",
                                    "text": ev.text,
                                    "annotations": Value::Array(citation_annotations(&pending_citations, &ev.text)),
                                }));
                                pending_citations.clear();
                            }
                            DsmlEventKind::Call => {
                                flush_object_text(
                                    &mut output,
                                    &mut text_parts,
                                    &response_id,
                                    item_status,
                                );
                                dsml_call_seq += 1;
                                let mut tc = crate::dsml::build_dsml_tool_call_item(
                                    reg,
                                    &response_id,
                                    dsml_call_seq,
                                    &ev.call,
                                );
                                if item_status == "incomplete" {
                                    tc.item.insert(
                                        "status".to_string(),
                                        Value::String("incomplete".to_string()),
                                    );
                                }
                                output.push(Value::Object(tc.item));
                            }
                        }
                    }
                }
                "tool_use" => {
                    flush_object_text(&mut output, &mut text_parts, &response_id, item_status);
                    let call_id_str = crate::util::clean_call_id(
                        obj_str(blk, "id"),
                        &format!("{response_id}:call:{}", output.len()),
                    );
                    let call_id = call_id_str.as_str();
                    let name = obj_str(blk, "name");
                    let input = blk
                        .and_then(|b| b.get("input"))
                        .and_then(|v| v.as_object())
                        .cloned()
                        .unwrap_or_default();
                    let clean = sanitize_tool_use_input(name, Some(&input));
                    let args =
                        canonical_json_value(&clean.map(Value::Object).unwrap_or(Value::Null));
                    let item_id = tool_call_item_id(reg, call_id, name);
                    output.push(Value::Object(tool_call_item_from_registry(
                        reg,
                        &item_id,
                        item_status,
                        call_id,
                        name,
                        &args,
                    )));
                }
                "thinking" | "redacted_thinking" => {
                    if strip_thinking {
                        continue;
                    }
                    flush_object_text(&mut output, &mut text_parts, &response_id, item_status);
                    if let Some(blk) = blk {
                        let enc = encode_thinking_envelope(blk);
                        let t = if obj_str(Some(blk), "type") == "thinking" {
                            obj_str(Some(blk), "thinking")
                        } else {
                            ""
                        };
                        let mut summary: Vec<Value> = Vec::new();
                        if obj_str(Some(blk), "type") == "thinking" {
                            summary.push(json!({"type": "summary_text", "text": t}));
                        }
                        let mut item = json!({
                            "id": crate::util::clean_openai_hex_id("rs_", &format!("{response_id}:{}", output.len())),
                            "type": "reasoning",
                            "summary": Value::Array(summary),
                        })
                        .as_object()
                        .unwrap()
                        .clone();
                        if !enc.is_empty() {
                            item.insert("encrypted_content".to_string(), Value::String(enc));
                        }
                        output.push(Value::Object(item));
                    }
                }
                "server_tool_use" | "web_search_tool_result" => {
                    flush_object_text(&mut output, &mut text_parts, &response_id, item_status);
                    let paired_query = last_search_use
                        .as_ref()
                        .and_then(|u| u.get("input"))
                        .and_then(|v| v.as_object())
                        .map(|i| obj_str(Some(i), "query"))
                        .unwrap_or("");
                    if let Some(blk) = blk {
                        if let Some(item) = web_search_call_item(
                            blk,
                            &response_id,
                            output.len() as i64,
                            paired_query,
                        ) {
                            output.push(Value::Object(item));
                        }
                        if obj_str(Some(blk), "type") == "server_tool_use" {
                            last_search_use = Some(blk.clone());
                        } else {
                            pending_citations = merge_citations(
                                pending_citations,
                                citations_from_search_result(blk),
                            );
                            if let Some(use_blk) = last_search_use.take() {
                                let enc = encode_search_envelope(triple, Some(&use_blk), Some(blk));
                                if !enc.is_empty() {
                                    output.push(json!({
                                        "id": crate::util::clean_openai_hex_id("rs_", &format!("{response_id}:env:{}", output.len())),
                                        "type": "reasoning",
                                        "summary": [],
                                        "encrypted_content": enc,
                                    }));
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    flush_object_text(&mut output, &mut text_parts, &response_id, item_status);
    let stripped_thinking_any = msg
        .get("content")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| {
            arr.iter().any(|b| {
                matches!(
                    b.get("type").and_then(|v| v.as_str()),
                    Some("thinking") | Some("redacted_thinking")
                )
            })
        });
    let has_visible_output = output
        .iter()
        .any(|it| it.get("type").and_then(|v| v.as_str()) != Some("reasoning"));
    if strip_thinking && stripped_thinking_any && !has_visible_output {
        let seed = format!("{response_id}_min_text");
        output.push(json!({
            "id": format!("msg_{}", crate::util::deterministic_hex_suffix(seed.as_bytes())),
            "type": "message",
            "status": item_status,
            "role": "assistant",
            "content": [{"type": "output_text", "text": " ", "annotations": []}],
        }));
    }
    let mut result = json!({
        "id": response_id,
        "object": "response",
        "created_at": crate::util::unix_secs_now(),
        "status": status,
        "model": model,
        "output": Value::Array(output),
        "usage": Value::Object(build_responses_usage_with_strip(
            msg.get("usage").and_then(|v| v.as_object()),
            strip_thinking,
        )),
        "error": Value::Null,
    })
    .as_object()
    .unwrap()
    .clone();
    if !incomplete_reason.is_empty() {
        result.insert(
            "incomplete_details".to_string(),
            json!({"reason": incomplete_reason}),
        );
    }
    result
}

pub fn strip_kimi_search_preamble(text: &str) -> String {
    let mut t = text;
    while let Some(rest) = t.strip_prefix(KIMI_SEARCH_PREAMBLE) {
        t = rest;
    }
    t.to_string()
}

pub fn count_preamble_run(text: &str) -> usize {
    let mut n = 0usize;
    let mut t = text;
    while let Some(rest) = t.strip_prefix(KIMI_SEARCH_PREAMBLE) {
        t = rest;
        n += 1;
    }
    n
}

pub fn strip_repeated_preamble(text: &str) -> String {
    if count_preamble_run(text) < 2 {
        return text.to_string();
    }
    strip_kimi_search_preamble(text)
}

pub fn is_preamble_run(accum: &str) -> bool {
    KIMI_SEARCH_PREAMBLE.starts_with(&strip_kimi_search_preamble(accum))
}

pub fn strip_search_query_echo(text: &str) -> String {
    let mut kept: Vec<String> = Vec::new();
    let mut dropped = false;
    for ln in text.split('\n') {
        if ln.starts_with(KIMI_SEARCH_PREAMBLE) {
            if count_preamble_run(ln) >= 2 {
                kept.push(strip_repeated_preamble(ln));
            } else {
                dropped = true;
            }
        } else if ln.trim_end_matches([' ', '\t', '\r']) == KIMI_SEARCH_PREAMBLE.trim() {
            dropped = true;
        } else {
            kept.push(ln.to_string());
        }
    }
    let mut start = 0usize;
    if dropped {
        while start < kept.len() && kept[start].trim().is_empty() {
            start += 1;
        }
    }
    kept[start..].join("\n")
}

pub fn hold_search_query_echo_text(accum: &str) -> bool {
    is_preamble_run(accum) || strip_search_query_echo(accum).trim().is_empty()
}

pub fn web_search_call_item(
    blk: &Map<String, Value>,
    response_id: &str,
    idx: i64,
    paired_query: &str,
) -> Option<Map<String, Value>> {
    match obj_str(Some(blk), "type") {
        "server_tool_use" => {
            if obj_str(Some(blk), "name") != "web_search" {
                return None;
            }
            let q = obj_str(blk.get("input").and_then(|v| v.as_object()), "query");
            if q.is_empty() {
                return None;
            }
            Some(
                json!({
                    "id": crate::util::clean_openai_hex_id("ws_", &format!("{response_id}:{idx}")),
                    "type": "web_search_call",
                    "status": "completed",
                    "action": {"type": "search", "query": q},
                })
                .as_object()
                .unwrap()
                .clone(),
            )
        }
        "web_search_tool_result" => {
            let mut sources: Vec<Value> = Vec::new();
            if let Some(arr) = blk.get("content").and_then(|v| v.as_array()) {
                for r in arr {
                    let u = obj_str(r.as_object(), "url");
                    if !u.is_empty() {
                        sources.push(json!({"type": "url", "url": u}));
                    }
                }
            }
            if sources.is_empty() {
                return None;
            }
            Some(
                json!({
                    "id": crate::util::clean_openai_hex_id("ws_", &format!("{response_id}:{idx}")),
                    "type": "web_search_call",
                    "status": "completed",
                    "action": {"type": "search", "query": paired_query, "sources": Value::Array(sources)},
                })
                .as_object()
                .unwrap()
                .clone(),
            )
        }
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebCitation {
    pub url: String,
    pub title: String,
}

pub fn count_search_source_urls(blk: &Map<String, Value>) -> usize {
    let mut n = 0usize;
    if let Some(arr) = blk.get("content").and_then(|v| v.as_array()) {
        for r in arr {
            if !obj_str(r.as_object(), "url").is_empty() {
                n += 1;
            }
        }
    }
    n
}

pub fn anthropic_search_evidence(msg: &Map<String, Value>) -> (bool, usize) {
    let mut used = false;
    let mut sources = 0usize;
    if let Some(arr) = msg.get("content").and_then(|v| v.as_array()) {
        for b in arr {
            let blk = b.as_object();
            match obj_str(blk, "type") {
                "server_tool_use" => {
                    if obj_str(blk, "name") == "web_search" {
                        used = true;
                    }
                }
                "web_search_tool_result" => {
                    used = true;
                    if let Some(blk) = blk {
                        sources += count_search_source_urls(blk);
                    }
                }
                _ => {}
            }
        }
    }
    (used, sources)
}

pub fn citations_from_search_result(blk: &Map<String, Value>) -> Vec<WebCitation> {
    let mut out = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    if let Some(arr) = blk.get("content").and_then(|v| v.as_array()) {
        for r in arr {
            let rm = r.as_object();
            let u = obj_str(rm, "url");
            if u.is_empty() || !seen.insert(u.to_string()) {
                continue;
            }
            let t = obj_str(rm, "title");
            if !t.is_empty() {
                out.push(WebCitation {
                    url: u.to_string(),
                    title: t.to_string(),
                });
            } else {
                out.push(WebCitation {
                    url: u.to_string(),
                    title: u.to_string(),
                });
            }
        }
    }
    out
}

pub fn merge_citations(mut pending: Vec<WebCitation>, cits: Vec<WebCitation>) -> Vec<WebCitation> {
    for c in cits {
        if !pending.iter().any(|p| p.url == c.url) {
            pending.push(c);
        }
    }
    pending
}

pub fn citation_annotations(cits: &[WebCitation], text: &str) -> Vec<Value> {
    if cits.is_empty() {
        return Vec::new();
    }
    let end = utf16_len(text);
    cits.iter()
        .map(|c| {
            json!({
                "type": "url_citation",
                "url": c.url,
                "title": c.title,
                "start_index": 0,
                "end_index": end,
            })
        })
        .collect()
}

pub fn utf16_len(s: &str) -> i64 {
    s.encode_utf16().count() as i64
}

pub fn search_blocks_from_responses_item(item: &Map<String, Value>) -> Vec<Map<String, Value>> {
    match obj_str(Some(item), "type") {
        "web_search_call" => Vec::new(),
        "server_tool_use" => {
            let inp = item.get("input").and_then(|v| v.as_object());
            if inp.map_or(true, |m| m.is_empty()) {
                return Vec::new();
            }
            vec![json!({
                "type": "server_tool_use",
                "id": obj_str(Some(item), "id"),
                "name": obj_str(Some(item), "name"),
                "input": Value::Object(inp.unwrap().clone()),
            })
            .as_object()
            .unwrap()
            .clone()]
        }
        "web_search_tool_result" => {
            let content = item.get("content").and_then(|v| v.as_array());
            if content.map_or(true, |a| a.is_empty()) {
                return Vec::new();
            }
            let mut tid = obj_str(Some(item), "tool_use_id").to_string();
            if tid.is_empty() {
                tid = obj_str(Some(item), "id").to_string();
            }
            vec![json!({
                "type": "web_search_tool_result",
                "tool_use_id": tid,
                "content": Value::Array(content.unwrap().clone()),
            })
            .as_object()
            .unwrap()
            .clone()]
        }
        _ => Vec::new(),
    }
}
