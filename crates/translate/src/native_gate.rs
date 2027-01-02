use p429_config::{
    classifier_thinking_mode_for, effective_route_no_search, effective_route_text_only,
    effective_search_guard, match_route_rule, model_response_api_url, ClassifierSource, Config,
};
use p429_jsonutil::obj_str;
use serde_json::{Map, Value};

use crate::responses::{
    decode_search_envelope_inner, decode_thinking_envelope, effective_key,
    match_search_triple_for_request, reasoning_explicitly_disabled, responses_fast_route_takes,
    responses_has_web_search, search_env_mask,
};

pub const CLASSIFIER_PREFIX_CC: &str = "You are a security monitor";
pub const CLASSIFIER_PREFIX_CODEX_GUARDIAN: &str =
    "You are judging one planned coding-agent action.";
pub const CLASSIFIER_PREFIX_CODEX_ASYNC: &str =
    "You are acting as a first-step asynchronous security reviewer.";
pub const CLASSIFIER_PREFIX_GROK: &str =
    "You review a command that a coding agent wants to run on its user's machine.";

pub const SEARCH_SUBAGENT_MARKER_TEXT: &str = "Perform a web search for the query";

fn content_text_segments(content: &Value) -> Vec<String> {
    match content {
        Value::String(s) => vec![s.clone()],
        Value::Array(parts) => {
            let mut out = Vec::new();
            for p in parts {
                if let Some(m) = p.as_object() {
                    if let Some(txt) = m.get("text").and_then(|v| v.as_str()) {
                        out.push(txt.to_string());
                    }
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

fn item_text_segments(item: &Map<String, Value>) -> Vec<String> {
    item.get("content")
        .map(content_text_segments)
        .unwrap_or_default()
}

fn detect_classifier_on_responses(body: &Map<String, Value>) -> ClassifierSource {
    let mut segments: Vec<String> = Vec::new();
    if let Some(ins) = body.get("instructions").and_then(|v| v.as_str()) {
        segments.push(ins.to_string());
    }
    if let Some(Value::Array(items)) = body.get("input") {
        for it in items {
            if let Some(m) = it.as_object() {
                let role = obj_str(Some(m), "role");
                if role == "system" || role == "developer" {
                    segments.extend(item_text_segments(m));
                }
            }
        }
    }

    let has_prefix = |prefix: &str| segments.iter().any(|s| s.starts_with(prefix));
    if has_prefix(CLASSIFIER_PREFIX_CC) {
        return ClassifierSource::Cc;
    }
    if has_prefix(CLASSIFIER_PREFIX_CODEX_GUARDIAN) || has_prefix(CLASSIFIER_PREFIX_CODEX_ASYNC) {
        return ClassifierSource::Codex;
    }
    if has_prefix(CLASSIFIER_PREFIX_GROK) {
        return ClassifierSource::Grok;
    }
    ClassifierSource::None
}

fn classifier_takes_on_responses(cfg: &Config, body: &Map<String, Value>) -> bool {
    let cls = detect_classifier_on_responses(body);
    if cls == ClassifierSource::None {
        return false;
    }
    let cr_url_nonempty = cfg
        .classifier_route
        .as_ref()
        .is_some_and(|cr| !cr.url.is_empty());
    let cls_thinking_nonempty = !classifier_thinking_mode_for(Some(cfg), cls).is_empty()
        || cfg.classifier_route.as_ref().is_some_and(|cr| {
            !cr.classifier_thinking.is_empty()
                || !cr.classifier_thinking_cc.is_empty()
                || !cr.classifier_thinking_codex.is_empty()
                || !cr.classifier_thinking_grok.is_empty()
        });
    cr_url_nonempty || cls_thinking_nonempty
}

fn fast_takes_on_responses(cfg: &Config, orig_model: &str, _body: &Map<String, Value>) -> bool {
    responses_fast_route_takes(cfg, orig_model)
}

pub fn has_responses_input_image(body: &Map<String, Value>) -> bool {
    let Some(Value::Array(items)) = body.get("input") else {
        return false;
    };
    for it in items {
        if let Some(m) = it.as_object() {
            if obj_str(Some(m), "type") == "input_image" {
                return true;
            }
            if let Some(Value::Array(parts)) = m.get("content") {
                for p in parts {
                    if p.as_object()
                        .map(|pm| obj_str(Some(pm), "type") == "input_image")
                        .unwrap_or(false)
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn fallback_takes_on_responses(cfg: &Config, orig_model: &str, body: &Map<String, Value>) -> bool {
    let Some(rr) = match_route_rule(cfg, orig_model) else {
        return false;
    };
    let need_image =
        effective_route_text_only(Some(cfg), Some(rr)) && has_responses_input_image(body);
    let need_search =
        effective_route_no_search(Some(cfg), Some(rr)) && responses_has_web_search(body);
    if need_image || need_search {
        if need_search
            && cfg
                .search_fallback
                .as_ref()
                .is_some_and(|s| !s.url.is_empty())
        {
            return true;
        }
        if need_image
            && !need_search
            && cfg
                .multimodal_fallback
                .as_ref()
                .is_some_and(|m| !m.url.is_empty())
        {
            return true;
        }
    }
    false
}

fn marker_text_starts(content: &Value) -> bool {
    match content {
        Value::String(s) => s.trim().starts_with(SEARCH_SUBAGENT_MARKER_TEXT),
        Value::Array(parts) => {
            for p in parts {
                if p.is_null() {
                    continue;
                }
                let Some(m) = p.as_object() else {
                    return false;
                };
                if let Some(tv) = m.get("text") {
                    if !tv.is_null() && !tv.is_string() {
                        return false;
                    }
                }
            }
            for p in parts {
                let Some(tv) = p
                    .as_object()
                    .and_then(|m| m.get("text"))
                    .and_then(|v| v.as_str())
                else {
                    continue;
                };
                if tv.trim().is_empty() {
                    continue;
                }
                return tv.trim().starts_with(SEARCH_SUBAGENT_MARKER_TEXT);
            }
            false
        }
        _ => false,
    }
}

fn has_responses_search_subagent_marker(body: &Map<String, Value>) -> bool {
    match body.get("input") {
        Some(Value::String(s)) => s.trim().starts_with(SEARCH_SUBAGENT_MARKER_TEXT),
        Some(Value::Array(items)) => {
            for it in items.iter().rev() {
                if let Some(m) = it.as_object() {
                    if obj_str(Some(m), "role") == "user" {
                        return m.get("content").map(marker_text_starts).unwrap_or(false);
                    }
                }
            }
            false
        }
        _ => false,
    }
}

fn responses_message_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            for p in parts {
                if p.is_null() {
                    continue;
                }
                let Some(m) = p.as_object() else {
                    return String::new();
                };
                if let Some(tv) = m.get("text") {
                    if !tv.is_null() && !tv.is_string() {
                        return String::new();
                    }
                }
            }
            let mut texts = Vec::new();
            for p in parts {
                let t = p
                    .as_object()
                    .and_then(|m| m.get("text"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                texts.push(t);
            }
            texts.join("\n")
        }
        _ => String::new(),
    }
}

fn is_responses_standalone_search(body: &Map<String, Value>) -> bool {
    let Some(Value::Array(tools)) = body.get("tools") else {
        return false;
    };
    if tools.is_empty() {
        return false;
    }
    for t in tools {
        let Some(m) = t.as_object() else {
            return false;
        };
        let typ = obj_str(Some(m), "type");
        if typ != "web_search" && typ != "web_search_preview" {
            return false;
        }
    }
    if body
        .get("previous_response_id")
        .is_some_and(|v| !v.is_null())
        || body.get("conversation").is_some_and(|v| !v.is_null())
    {
        return false;
    }
    match body.get("input") {
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Array(arr)) => {
            if arr.len() != 1 {
                return false;
            }
            let Some(m) = arr[0].as_object() else {
                return false;
            };
            if obj_str(Some(m), "role") != "user" {
                return false;
            }
            if let Some(tv) = m.get("type") {
                if !tv.is_null() {
                    let Some(ts) = tv.as_str() else {
                        return false;
                    };
                    if !ts.is_empty() && ts != "message" {
                        return false;
                    }
                }
            }
            m.get("content")
                .map(responses_message_text)
                .map(|t| !t.trim().is_empty())
                .unwrap_or(false)
        }
        _ => false,
    }
}

/// Decides whether an incoming `/v1/responses` (or `/responses`) client request should bypass
/// translation and use native Responses (`responses-raw`) upstream.
///
/// Returns `true` iff all are satisfied:
/// - Global `preferNativeProtocol` is enabled, this is not an `/alpha/search` internal round;
/// - The matched `routes[]` entry (after `lazyApply` inheritance, honoring `noLazyApply` and
///   local `responseAPI_URL: ""` opt-out) has a non-empty effective `responseAPI_URL`;
/// - Conversation `input` contains no proxy-minted envelopes (self-made thinking or search
///   envelopes fall back to translation where they decode losslessly);
/// - None of the must-translate features applies: classifier route/thinking takeover,
///   `fast_route` takeover, `search_fallback` / `multimodal_fallback` takeover, or standalone
///   search with `noBullshitOnEmptyStandaloneSearch` enabled.
pub fn should_prefer_native_responses(
    cfg: &Config,
    orig_model: &str,
    body: &Map<String, Value>,
    authorization: &str,
    alpha_search: bool,
) -> bool {
    if alpha_search || !cfg.prefer_native_protocol || orig_model.is_empty() {
        return false;
    }
    let Some(rr) = match_route_rule(cfg, orig_model) else {
        return false;
    };
    let native_url = model_response_api_url(Some(cfg), rr);
    if native_url.trim().is_empty() {
        return false;
    }
    if input_has_proxy_minted_envelopes(cfg, orig_model, authorization, &rr.api, body) {
        return false;
    }

    if classifier_takes_on_responses(cfg, body) {
        return false;
    }
    if fast_takes_on_responses(cfg, orig_model, body) {
        return false;
    }
    if fallback_takes_on_responses(cfg, orig_model, body) {
        return false;
    }

    let standalone_search =
        has_responses_search_subagent_marker(body) || is_responses_standalone_search(body);
    !(standalone_search
        && effective_search_guard(Some(cfg), Some(rr), cfg.search_fallback.as_ref()))
}

fn is_proxy_minted_envelope(enc: &str, masks: &[Vec<u8>]) -> bool {
    if enc.is_empty() {
        return false;
    }
    if enc.starts_with("p429-ant-thinking-v1:") || enc.starts_with("p429-ant-search-v2:") {
        return true;
    }
    if decode_thinking_envelope(enc).is_some() {
        return true;
    }
    masks
        .iter()
        .any(|m| decode_search_envelope_inner(enc, m).is_some())
}

/// Returns `true` iff the Responses `input` history contains at least one proxy-minted
/// `type == "reasoning"` item (thinking envelope or search envelope, with or without legacy
/// `p429-ant-*` prefixes). Used for the clean session cut between native and translation lanes:
/// pure/new histories go native byte-for-byte (zero history mutation, full native reasoning
/// continuity), while histories carrying proxy-minted envelopes fall back to translation where
/// those envelopes are decoded and replayed losslessly without ever hitting an upstream 400.
pub fn input_has_proxy_minted_envelopes(
    cfg: &Config,
    orig_model: &str,
    authorization: &str,
    route_api: &str,
    body: &Map<String, Value>,
) -> bool {
    let Some(Value::Array(items)) = body.get("input") else {
        return false;
    };

    let quick_possible = items.iter().any(|it| {
        it.as_object()
            .map(|m| obj_str(Some(m), "type") == "reasoning")
            .unwrap_or(false)
    });
    if !quick_possible {
        return false;
    }

    let mut masks: Vec<Vec<u8>> = Vec::new();
    if let Some(t) = match_search_triple_for_request(cfg, orig_model, authorization, "") {
        if t.has_mask() {
            masks.push(t.mask().to_vec());
        }
    }
    let mut api_sources: Vec<String> = vec![route_api.to_string(), authorization.to_string()];
    if let Some(la) = cfg.lazy_apply.as_ref() {
        api_sources.push(la.api.clone());
    }
    for rr in &cfg.routes {
        api_sources.push(rr.api.clone());
    }
    if let Some(cr) = cfg.classifier_route.as_ref() {
        api_sources.push(cr.api.clone());
    }
    if let Some(fr) = cfg.fast_route.as_ref() {
        api_sources.push(fr.api.clone());
    }
    if let Some(mf) = cfg.multimodal_fallback.as_ref() {
        api_sources.push(mf.api.clone());
    }
    if let Some(sf) = cfg.search_fallback.as_ref() {
        api_sources.push(sf.api.clone());
    }
    for src in api_sources {
        let resolved = effective_key(&src, authorization);
        masks.push(search_env_mask(&resolved));
        if let Some(tok) = resolved.strip_prefix("Bearer ") {
            masks.push(search_env_mask(tok.trim()));
        }
    }
    if let Some(tok) = authorization.strip_prefix("Bearer ") {
        masks.push(search_env_mask(tok.trim()));
    }

    items_contain_self_envelope(items, &masks)
}

fn items_contain_self_envelope(items: &[Value], masks: &[Vec<u8>]) -> bool {
    items.iter().any(|it| {
        let Some(m) = it.as_object() else {
            return false;
        };
        if obj_str(Some(m), "type") != "reasoning" {
            return false;
        }
        m.get("encrypted_content")
            .and_then(|v| v.as_str())
            .is_some_and(|enc| is_proxy_minted_envelope(enc, masks))
    })
}

/// Extracts the client's `reasoning.effort` word (lowercase) from an optional raw `reasoning` JSON
/// value, for native `off->low` detection.
pub fn client_reasoning_is_explicitly_off(orig_reasoning: Option<&[u8]>) -> bool {
    let Some(raw) = orig_reasoning else {
        return false;
    };
    let Ok(val) = serde_json::from_slice::<Value>(raw) else {
        return false;
    };
    match val {
        Value::String(s) => reasoning_explicitly_disabled(&s),
        Value::Object(m) => reasoning_explicitly_disabled(obj_str(Some(&m), "effort")),
        _ => false,
    }
}
