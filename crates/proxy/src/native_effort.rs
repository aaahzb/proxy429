use serde_json::{Map, Value};

use p429_translate::responses_history_supports_thinking;

use crate::request::set_responses_reasoning_effort_strip_sampling;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeThinkAction {
    Keep,
    StealthLow,
    TryOn,
    DisableForHistory,
}

/// Decides native Responses thinking handling before forwarding, mirroring the translation
/// port's `responses_to_anthropic_triple_cutoff_inner` thinking branches:
/// - Explicit client thinking off (`none`/`off`/`disabled`) with `convertOff2Low` enabled
///   upgrades quietly to `low` and strips returning reasoning (`StealthLow`).
/// - Tool continuation without replayable reasoning items (`!history_valid`):
///   - `allowNoThink == false` disables thinking for this upstream call (`DisableForHistory`),
///     without stripping on return.
///   - `allowNoThink == true` tries thinking once (`TryOn`); on upstream rejection the caller
///     retries with thinking disabled (never strips thinking that succeeded).
pub fn plan_native_think(
    body: &[u8],
    orig_client_reasoning: Option<&[u8]>,
    conv_flag: &str,
    allow_no_think: bool,
) -> NativeThinkAction {
    let orig_off = p429_translate::client_reasoning_is_explicitly_off(orig_client_reasoning);
    if orig_off {
        if forced_tool_choice_present(body) {
            return NativeThinkAction::Keep;
        }
        if conv_flag == "translate" || conv_flag == "all" {
            return NativeThinkAction::StealthLow;
        }
        return NativeThinkAction::Keep;
    }
    let hist_valid = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| match v {
            Value::Object(m) => Some(responses_history_supports_thinking(&m)),
            _ => None,
        })
        .unwrap_or(true);
    if hist_valid {
        return NativeThinkAction::Keep;
    }
    let client_eff = orig_client_reasoning
        .and_then(|r| serde_json::from_slice::<Value>(r).ok())
        .and_then(|v| {
            v.get("effort")
                .and_then(|e| e.as_str())
                .map(|s| s.to_lowercase())
        })
        .unwrap_or_default();
    let client_wants_think =
        !client_eff.is_empty() && !matches!(client_eff.as_str(), "none" | "off" | "disabled");
    if !client_wants_think {
        // Client did not ask for thinking and history is a tool continuation: keep native
        // default (upstream decides). Do not force a pre-read peek on ordinary stream:true.
        return NativeThinkAction::Keep;
    }
    if allow_no_think {
        NativeThinkAction::TryOn
    } else {
        NativeThinkAction::DisableForHistory
    }
}

/// Whether client reasoning in native body carries thinking (non-off effort present).
pub fn client_reasoning_is_on(body: &[u8]) -> bool {
    let Ok(Value::Object(m)) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    reasoning_map_has_thinking(m.get("reasoning"))
}

fn reasoning_map_has_thinking(v: Option<&Value>) -> bool {
    let Some(Value::Object(rm)) = v else {
        return false;
    };
    let eff = rm
        .get("effort")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    !eff.is_empty() && !matches!(eff.as_str(), "none" | "off" | "disabled")
}

pub fn set_native_effort_clean_sampling(body: &[u8], wire: &str) -> (Vec<u8>, bool) {
    set_responses_reasoning_effort_strip_sampling(body, wire, true)
}

/// Sets `reasoning.effort` to `"none"` on the native upstream body (preserving client
/// `reasoning` object fields) so a rejected `TryOn` retry runs with thinking off.
pub fn set_native_reasoning_off(body: &[u8], orig_client_reasoning: Option<&[u8]>) -> Vec<u8> {
    let base_r: &[u8] = match orig_client_reasoning {
        Some(r) if trim_starts_with(r, b'{') => r,
        _ => b"{}",
    };
    let Ok(rval) = serde_json::from_slice::<Value>(base_r) else {
        return body.to_vec();
    };
    let Ok(nb_r) = serde_json::to_vec(&set_effort_on_value(&rval, "none")) else {
        return body.to_vec();
    };
    p429_jsonutil::set_top_level_json_value(body, "reasoning", Some(&nb_r))
        .unwrap_or_else(|| body.to_vec())
}

fn set_effort_on_value(rval: &Value, wire: &str) -> Value {
    let mut m = match rval {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    m.insert("effort".to_string(), Value::String(wire.to_string()));
    Value::Object(m)
}

fn trim_starts_with(b: &[u8], ch: u8) -> bool {
    b.iter().copied().find(|c| !c.is_ascii_whitespace()) == Some(ch)
}

fn forced_tool_choice_present(body: &[u8]) -> bool {
    let Ok(Value::Object(m)) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    match m.get("tool_choice") {
        Some(Value::String(s)) => matches!(s.as_str(), "required" | "any"),
        Some(Value::Object(o)) => {
            let t = o.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let mode = o.get("mode").and_then(|v| v.as_str()).unwrap_or("");
            matches!(t, "function" | "custom" | "tool") || mode == "required"
        }
        _ => false,
    }
}

/// Reverts `reasoning` to its exact client original value (or removes it when absent).
pub fn restore_orig_reasoning(body: &[u8], orig_client_reasoning: Option<&[u8]>) -> Vec<u8> {
    p429_jsonutil::set_top_level_json_value(body, "reasoning", orig_client_reasoning)
        .unwrap_or_else(|| body.to_vec())
}

pub fn native_search_effort_wire(level: &str) -> &'static str {
    match level {
        "off" => "none",
        "low" => "low",
        "mid" | "medium" => "medium",
        "high" => "high",
        "max" => "xhigh",
        _ => "",
    }
}

pub fn body_json_has_web_search_tool(body: &[u8]) -> bool {
    let Ok(Value::Object(m)) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    let mut tools: Vec<&Value> = Vec::new();
    if let Some(Value::Array(arr)) = m.get("tools") {
        tools.extend(arr.iter());
    }
    if let Some(Value::Array(items)) = m.get("input") {
        for it in items {
            if let Some(Value::Array(ts)) = it.get("tools") {
                tools.extend(ts.iter());
            }
        }
    }
    tools.iter().any(|t| {
        t.get("type")
            .and_then(|v| v.as_str())
            .map(|s| s == "web_search" || s.starts_with("web_search"))
            .unwrap_or(false)
    })
}

pub fn body_json_has_input_image(body: &[u8]) -> bool {
    let Ok(Value::Object(m)) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    fn content_has_image(c: &Value) -> bool {
        match c {
            Value::Object(o) => o.get("type").and_then(|v| v.as_str()) == Some("input_image"),
            Value::Array(arr) => arr.iter().any(content_has_image),
            _ => false,
        }
    }
    if let Some(Value::Array(items)) = m.get("input") {
        for it in items {
            if content_has_image(it) {
                if let Some(o) = it.as_object() {
                    if o.get("type").and_then(|v| v.as_str()) == Some("input_image") {
                        return true;
                    }
                    if o.get("content").map(content_has_image).unwrap_or(false) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

pub fn reasoning_effort_of_bytes(raw: &[u8]) -> String {
    serde_json::from_slice::<Value>(raw)
        .ok()
        .and_then(|v| {
            v.get("effort")
                .and_then(|e| e.as_str())
                .map(|s| s.trim().to_lowercase())
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_plan_mirrors_off2low_and_history() {
        let off = br#"{"model":"m","reasoning":{"effort":"none"},"input":[{"type":"function_call_output","call_id":"c1","output":"ok"}]}"#;
        assert_eq!(
            plan_native_think(off, Some(br#"{"effort":"none"}"#), "translate", true),
            NativeThinkAction::StealthLow
        );
        assert_eq!(
            plan_native_think(off, Some(br#"{"effort":"none"}"#), "", true),
            NativeThinkAction::Keep
        );

        let cont = br#"{"model":"m","reasoning":{"effort":"high"},"input":[{"type":"function_call","call_id":"c1","name":"f","arguments":"{}"},{"type":"function_call_output","call_id":"c1","output":"ok"}]}"#;
        assert_eq!(
            plan_native_think(cont, Some(br#"{"effort":"high"}"#), "", true),
            NativeThinkAction::TryOn
        );
        assert_eq!(
            plan_native_think(cont, Some(br#"{"effort":"high"}"#), "", false),
            NativeThinkAction::DisableForHistory
        );

        let with_r = br#"{"model":"m","input":[{"type":"reasoning","summary":[],"encrypted_content":"abc"},{"type":"function_call","call_id":"c1","name":"f","arguments":"{}"},{"type":"function_call_output","call_id":"c1","output":"ok"}]}"#;
        assert_eq!(
            plan_native_think(with_r, None, "", true),
            NativeThinkAction::Keep
        );
        assert_eq!(
            plan_native_think(with_r, None, "", false),
            NativeThinkAction::Keep
        );

        let plain = br#"{"model":"m","input":"hi"}"#;
        assert_eq!(
            plan_native_think(plain, None, "", true),
            NativeThinkAction::Keep
        );
    }
}
