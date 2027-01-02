//! Config loading, variable expansion, pattern-array expansion, legacy key rename, and enum validation
//! (`internal/config/load.go`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::godecode::{self, go_quote, JsonNode};
use crate::lazy_apply::apply_lazy_apply_connections;
use crate::routes::{has_catch_all_route, is_reserved_route_pattern};
use crate::types::{Config, ConfigPresence, LazyApplyConfig};

pub const REMOVED_CONFIG_KEYS: [(&str, &str); 4] = [
    (
        "classifier_thinking_disabled",
        r#"set "classifier_thinking": "off" inside classifier_route instead"#,
    ),
    (
        "classifier_max_tokens",
        r#"max_tokens is no longer modified on classifier requests"#,
    ),
    (
        "translateNone2Low",
        r#"set "convertOff2Low": "translate" or "all" on routes[]/fast_route/multimodal_fallback/search_fallback entries instead"#,
    ),
    (
        "search_debug_dir",
        r#"search-summary two-step mode was removed; search requests are ordinary forwarded streams, fully inspectable in the console"#,
    ),
];

pub const LEGACY_NO_BULLSHIT_KEY: &str = "noBullshitOnEmptyClaudeSearch";
pub const CANONICAL_NO_BULLSHIT_KEY: &str = "noBullshitOnEmptyStandaloneSearch";

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Parse(String),
}

pub fn load_config(path: impl AsRef<Path>) -> Result<(Config, Vec<String>), ConfigError> {
    let data = std::fs::read(path.as_ref())?;
    parse_config(&data)
}

pub fn parse_config(data: &[u8]) -> Result<(Config, Vec<String>), ConfigError> {
    let (renamed_bytes, renamed_legacy) = rename_legacy_config_keys(data);
    let mut top: BTreeMap<String, JsonNode> = match godecode::parse_map_raw(&renamed_bytes) {
        Ok(Some(m)) => m,
        Ok(None) => BTreeMap::new(),
        Err(e) => return Err(ConfigError::Parse(e)),
    };

    let mut warnings: Vec<String> = renamed_legacy;
    for (rk, _) in REMOVED_CONFIG_KEYS.iter() {
        if top.contains_key(*rk) {
            warnings.push((*rk).to_string());
        }
    }

    expand_config_vars(&mut top).map_err(ConfigError::Parse)?;
    expand_route_patterns(&mut top).map_err(ConfigError::Parse)?;

    let mut lazy_apply: Option<LazyApplyConfig> = None;
    let mut lazy_apply_presence = ConfigPresence::Untracked;
    if let Some((_, raw)) = find_top_key(&top, "lazyApply") {
        let raw = raw.clone();
        let (la, pres) = godecode::decode_lazy_apply_strict(&raw).map_err(ConfigError::Parse)?;
        lazy_apply = la;
        lazy_apply_presence = pres;
    }

    let mut c = godecode::decode_config_from_ast(&top).map_err(ConfigError::Parse)?;
    if let Some(la) = lazy_apply.as_mut() {
        la.presence = lazy_apply_presence;
    }
    c.lazy_apply = lazy_apply;
    attach_config_presence(&top, &mut c);
    apply_lazy_apply_connections(&mut c);
    validate_config_enums(&mut c)?;

    if c.upstream_header_timeout_s <= 0.0 {
        c.upstream_header_timeout_s = 70.0;
    }
    if c.ping_interval_s <= 0.0 {
        c.ping_interval_s = 5.0;
    }
    if c.recent_sample_window <= 0 {
        c.recent_sample_window = 20;
    }

    if c.upstream.is_empty() && !has_catch_all_route(&c.routes) {
        log::warn!(
            "[config] warning: upstream is empty and routes has no pattern:\"*\" catch-all; unmatched requests will get 502"
        );
    }
    for (i, rr) in c.routes.iter().enumerate() {
        if is_reserved_route_pattern(&rr.pattern) {
            log::warn!(
                "[config] warning: route #{} pattern exactly matches reserved name {} (Codex menu reserved names: * catch-all=Fallback, fast lane=fast_route); this route is disabled, please rename it",
                i + 1,
                go_quote(&rr.pattern)
            );
        }
    }

    Ok((c, warnings))
}

pub fn find_top_key<'a>(
    top: &'a BTreeMap<String, JsonNode>,
    key: &str,
) -> Option<(String, &'a JsonNode)> {
    if let Some(v) = top.get(key) {
        return Some((key.to_string(), v));
    }
    for (k, v) in top {
        if k.eq_ignore_ascii_case(key) {
            return Some((k.clone(), v));
        }
    }
    None
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

pub fn rename_legacy_config_keys(data: &[u8]) -> (Vec<u8>, Vec<String>) {
    if !contains_subslice(data, LEGACY_NO_BULLSHIT_KEY.as_bytes()) {
        return (data.to_vec(), Vec::new());
    }
    let Ok((start, _)) = godecode::scan_first_value(data) else {
        return (data.to_vec(), Vec::new());
    };
    let mut doc = godecode::parse_node(&data[start..]);
    let mut renamed: Vec<String> = Vec::new();
    walk_rename_legacy(&mut doc, &mut renamed);
    if renamed.is_empty() {
        return (data.to_vec(), Vec::new());
    }
    (godecode::to_go_json_vec(&doc, true), renamed)
}

fn walk_rename_legacy(node: &mut JsonNode, renamed: &mut Vec<String>) {
    match node {
        JsonNode::Object(m) => {
            let keys: Vec<String> = m.keys().cloned().collect();
            for key in keys {
                if key == LEGACY_NO_BULLSHIT_KEY {
                    let val = m.remove(&key);
                    renamed.push(key);
                    if let Some(val) = val {
                        if !m.contains_key(CANONICAL_NO_BULLSHIT_KEY) {
                            m.insert(CANONICAL_NO_BULLSHIT_KEY.to_string(), val);
                        }
                    }
                    continue;
                }
                if let Some(v) = m.get_mut(&key) {
                    walk_rename_legacy(v, renamed);
                }
            }
        }
        JsonNode::Array(items) => {
            for item in items {
                walk_rename_legacy(item, renamed);
            }
        }
        _ => {}
    }
}

pub fn removed_key_warning_en(key: &str) -> String {
    for (rk_key, hint) in REMOVED_CONFIG_KEYS.iter() {
        if *rk_key == key {
            return format!("config key {} was removed: {}", go_quote(key), hint);
        }
    }
    format!("config key {} was removed", go_quote(key))
}

pub fn config_key_notice_en(key: &str) -> String {
    if key == LEGACY_NO_BULLSHIT_KEY {
        return format!(
            "config key {} was renamed to {}; the old spelling still works, but update the file",
            go_quote(key),
            go_quote(CANONICAL_NO_BULLSHIT_KEY)
        );
    }
    format!(
        "{} (the key is inert; the proxy runs without its old behavior)",
        removed_key_warning_en(key)
    )
}

pub fn expand_config_vars(top: &mut BTreeMap<String, JsonNode>) -> Result<(), String> {
    let mut final_vars: BTreeMap<String, String> = BTreeMap::new();
    if let Some(raw) = top.get("vars").cloned() {
        let base = var_string_map(&raw)?;
        if let Some(base) = base {
            let expanded =
                expand_vars_in_json(&raw, "vars", &|name: &str| base.get(name).cloned())?;
            final_vars = var_string_map(&expanded)?.unwrap_or_default();
        }
    }
    expand_vars_in_map(top, "", &|name: &str| final_vars.get(name).cloned())
}

fn var_string_map(raw: &JsonNode) -> Result<Option<BTreeMap<String, String>>, String> {
    match raw {
        JsonNode::Null => Ok(None),
        JsonNode::Object(m) => {
            let mut out = BTreeMap::new();
            for (k, v) in m {
                match v {
                    JsonNode::String(s) => {
                        out.insert(k.clone(), s.clone());
                    }
                    JsonNode::Null => {
                        // Go json.Unmarshal("null", &stringVar) is a no-op leaving "".
                        out.insert(k.clone(), String::new());
                    }
                    _ => return Err(format!("vars.{k} must be a string")),
                }
            }
            Ok(Some(out))
        }
        other => Err(format!(
            "vars must be an object of string values: json: cannot unmarshal {} into Go value of type map[string]json.RawMessage",
            other.json_type()
        )),
    }
}

fn expand_vars_in_map(
    m: &mut BTreeMap<String, JsonNode>,
    path: &str,
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<(), String> {
    let keys: Vec<String> = m.keys().cloned().collect();
    for k in keys {
        let child_path = join_config_path(path, &k);
        if let Some(v) = m.get(&k) {
            let ev = expand_vars_in_json(v, &child_path, lookup)?;
            m.insert(k, ev);
        }
    }
    Ok(())
}

fn join_config_path(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn expand_vars_in_json(
    node: &JsonNode,
    path: &str,
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<JsonNode, String> {
    match node {
        JsonNode::String(s) => Ok(JsonNode::String(expand_var_refs(s, path, lookup)?)),
        JsonNode::Object(m) => {
            let mut out = BTreeMap::new();
            for (k, v) in m {
                let child_path = join_config_path(path, k);
                out.insert(k.clone(), expand_vars_in_json(v, &child_path, lookup)?);
            }
            Ok(JsonNode::Object(out))
        }
        JsonNode::Array(a) => {
            let mut out = Vec::with_capacity(a.len());
            for (i, v) in a.iter().enumerate() {
                let child_path = format!("{path}[{i}]");
                out.push(expand_vars_in_json(v, &child_path, lookup)?);
            }
            Ok(JsonNode::Array(out))
        }
        JsonNode::Null | JsonNode::Bool(_) | JsonNode::Number(_) => Ok(node.clone()),
    }
}

fn is_var_name_start(c: u8) -> bool {
    c == b'_' || c.is_ascii_alphabetic()
}

fn is_var_name_char(c: u8) -> bool {
    is_var_name_start(c) || c.is_ascii_digit()
}

fn is_var_name(s: &[u8]) -> bool {
    if s.is_empty() || !is_var_name_start(s[0]) {
        return false;
    }
    s[1..].iter().all(|&c| is_var_name_char(c))
}

fn expand_var_refs(
    s: &str,
    path: &str,
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'$' || i + 1 >= bytes.len() {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let (name_bytes, n) = if bytes[i + 1] == b'{' {
            let rest = &bytes[i + 2..];
            let end = rest.iter().position(|&b| b == b'}');
            let Some(end) = end else {
                out.push(bytes[i]);
                i += 1;
                continue;
            };
            if !is_var_name(&rest[..end]) {
                out.push(bytes[i]);
                i += 1;
                continue;
            }
            (&rest[..end], end + 3)
        } else {
            let mut j = i + 1;
            while j < bytes.len() && is_var_name_char(bytes[j]) {
                j += 1;
            }
            if j == i + 1 || !is_var_name_start(bytes[i + 1]) {
                out.push(bytes[i]);
                i += 1;
                continue;
            }
            (&bytes[i + 1..j], j - i)
        };
        let name = String::from_utf8_lossy(name_bytes).into_owned();
        let Some(val) = lookup(&name) else {
            return Err(format!(
                "undefined variable {} in {}",
                go_quote(&name),
                path
            ));
        };
        out.extend_from_slice(val.as_bytes());
        i += n;
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

pub fn expand_route_patterns(top: &mut BTreeMap<String, JsonNode>) -> Result<(), String> {
    let Some((key, raw)) = find_top_key(top, "routes") else {
        return Ok(());
    };
    let raw = raw.clone();
    let entries: Vec<JsonNode> = match &raw {
        JsonNode::Null => Vec::new(),
        JsonNode::Array(a) => a.clone(),
        _ => return Ok(()), // Not an array: leave for final struct decode to report.
    };
    let mut out: Vec<JsonNode> = Vec::with_capacity(entries.len());
    for (i, entry) in entries.iter().enumerate() {
        let JsonNode::Object(m) = entry else {
            out.push(entry.clone());
            continue;
        };
        let Some(pr) = m.get("pattern") else {
            out.push(entry.clone());
            continue;
        };
        let JsonNode::Array(pats) = pr else {
            out.push(entry.clone());
            continue;
        };
        if pats.is_empty() {
            return Err(format!("route #{} pattern array is empty", i + 1));
        }
        for p in pats {
            if !matches!(p, JsonNode::String(_)) {
                return Err(format!(
                    "route #{} pattern must be a string or an array of strings",
                    i + 1
                ));
            }
            let mut cp = m.clone();
            cp.insert("pattern".to_string(), p.clone());
            out.push(JsonNode::Object(cp));
        }
    }
    top.insert(key, JsonNode::Array(out));
    Ok(())
}

fn keys_presence(m: &BTreeMap<String, JsonNode>) -> ConfigPresence {
    ConfigPresence::Keys(m.keys().cloned().collect())
}

fn attach_config_presence(top: &BTreeMap<String, JsonNode>, c: &mut Config) {
    let attach = |key: &str, dst: &mut ConfigPresence| {
        if let Some((_, raw)) = find_top_key(top, key) {
            match raw {
                JsonNode::Object(m) => *dst = keys_presence(m),
                JsonNode::Null => *dst = ConfigPresence::Keys(BTreeSet::new()),
                _ => {}
            }
        }
    };
    if let Some((_, raw)) = find_top_key(top, "routes") {
        if let JsonNode::Array(entries) = raw {
            for (i, rr) in c.routes.iter_mut().enumerate() {
                if i >= entries.len() {
                    break;
                }
                match &entries[i] {
                    JsonNode::Object(m) => rr.presence = keys_presence(m),
                    _ => rr.presence = ConfigPresence::Keys(BTreeSet::new()),
                }
            }
        }
    }
    if let Some(cr) = c.classifier_route.as_mut() {
        attach("classifier_route", &mut cr.presence);
    }
    if let Some(fr) = c.fast_route.as_mut() {
        attach("fast_route", &mut fr.presence);
    }
    if let Some(mf) = c.multimodal_fallback.as_mut() {
        attach("multimodal_fallback", &mut mf.presence);
    }
    if let Some(sf) = c.search_fallback.as_mut() {
        attach("search_fallback", &mut sf.presence);
    }
}

pub fn validate_config_enums(c: &mut Config) -> Result<(), ConfigError> {
    match c.compact_effort.as_str() {
        "" | "low" | "mid" | "high" | "max" => {}
        v => {
            return Err(ConfigError::Parse(format!(
                "compactEffort has invalid value {}: only low / mid / high / max are supported (unset = leave compaction requests' effort untouched)",
                go_quote(v)
            )))
        }
    }
    if let Some(la) = c.lazy_apply.as_ref() {
        validate_lazy_apply_enums(la).map_err(ConfigError::Parse)?;
        check_max_output_token("lazyApply", la.max_output_token)?;
    }
    if let Some(cr) = c.classifier_route.as_mut() {
        check_max_output_token("classifier_route", cr.max_output_token)?;
        if cr.convert_off2low == "off" {
            cr.convert_off2low = String::new();
        }
        match cr.classifier_thinking.as_str() {
            "" | "off" | "low" | "inherit" => {}
            v => {
                return Err(ConfigError::Parse(format!(
                    "classifier_route has invalid classifier_thinking value {}: only \"off\", \"low\" and \"inherit\" are supported (unset = leave the request's thinking untouched)",
                    go_quote(v)
                )))
            }
        }
        match cr.classifier_thinking_cc.as_str() {
            "" | "off" | "low" | "inherit" => {}
            v => {
                return Err(ConfigError::Parse(format!(
                    "classifier_route has invalid classifier_thinking_cc value {}: only \"off\", \"low\" and \"inherit\" are supported (unset = fall back to classifier_thinking)",
                    go_quote(v)
                )))
            }
        }
        match cr.classifier_thinking_codex.as_str() {
            "" | "off" | "low" | "inherit" => {}
            v => {
                return Err(ConfigError::Parse(format!(
                    "classifier_route has invalid classifier_thinking_codex value {}: only \"off\", \"low\" and \"inherit\" are supported (unset = fall back to classifier_thinking)",
                    go_quote(v)
                )))
            }
        }
        match cr.classifier_thinking_grok.as_str() {
            "" | "off" | "low" | "inherit" => {}
            v => {
                return Err(ConfigError::Parse(format!(
                    "classifier_route has invalid classifier_thinking_grok value {}: only \"off\", \"low\" and \"inherit\" are supported (unset = fall back to classifier_thinking)",
                    go_quote(v)
                )))
            }
        }
        match cr.convert_off2low.as_str() {
            "" | "translate" | "all" => {}
            v => {
                return Err(ConfigError::Parse(format!(
                    "classifier_route has invalid convertOff2Low value {}: only \"off\" / \"translate\" / \"all\" are supported (unset = lazyApply, then the matched route's value)",
                    go_quote(v)
                )))
            }
        }
    }

    fn check_off2low(owner: &str, v: &str) -> Result<(), ConfigError> {
        match v {
            "" | "translate" | "all" => Ok(()),
            _ => Err(ConfigError::Parse(format!(
                "{owner} has invalid convertOff2Low value {}: only \"translate\" / \"all\" are supported (unset = off)",
                go_quote(v)
            ))),
        }
    }

    for (i, rr) in c.routes.iter().enumerate() {
        let n = i + 1;
        let owner = format!("route #{n} (pattern {})", go_quote(&rr.pattern));
        check_max_output_token(&owner, rr.max_output_token)?;
        match rr.thinking.as_str() {
            "" | "auto" | "adaptive" | "budget" => {}
            v => {
                return Err(ConfigError::Parse(format!(
                    "{owner} has invalid thinking value {}: only auto / adaptive / budget are supported",
                    go_quote(v)
                )))
            }
        }
        match rr.effort.as_str() {
            "" | "low" | "mid" | "high" | "max" => {}
            v => {
                return Err(ConfigError::Parse(format!(
                    "{owner} has invalid effort value {}: only low / mid / high / max are supported (unset = leave the request's effort untouched)",
                    go_quote(v)
                )))
            }
        }
        match rr.claude_search_thinking.as_str() {
            "" | "off" | "low" | "mid" | "high" | "max" => {}
            v => {
                return Err(ConfigError::Parse(format!(
                    "{owner} has invalid claudeSearchThinking value {}: only off / low / mid / high / max are supported (unset = leave the request's thinking untouched)",
                    go_quote(v)
                )))
            }
        }
        match rr.claude_search_summary.as_str() {
            "" | "noForce" | "forceLow" | "forceMid" | "forceHigh" => {}
            v => {
                return Err(ConfigError::Parse(format!(
                    "{owner} has invalid claudeSearchSummary value {}: only noForce / forceLow / forceMid / forceHigh are supported (unset = no summary-prompt injection)",
                    go_quote(v)
                )))
            }
        }
        check_off2low(&owner, &rr.convert_off2low)?;
    }

    if let Some(fr) = c.fast_route.as_ref() {
        check_off2low("fast_route", &fr.convert_off2low)?;
        check_max_output_token("fast_route", fr.max_output_token)?;
    }
    if let Some(mf) = c.multimodal_fallback.as_ref() {
        check_off2low("multimodal_fallback", &mf.convert_off2low)?;
        check_max_output_token("multimodal_fallback", mf.max_output_token)?;
    }
    if let Some(sf) = c.search_fallback.as_ref() {
        check_off2low("search_fallback", &sf.convert_off2low)?;
        check_max_output_token("search_fallback", sf.max_output_token)?;
        match sf.thinking.as_str() {
            "" | "auto" | "adaptive" | "budget" => {}
            v => {
                return Err(ConfigError::Parse(format!(
                    "search_fallback has invalid thinking value {}: only auto / adaptive / budget are supported",
                    go_quote(v)
                )))
            }
        }
        match sf.claude_search_thinking.as_str() {
            "" | "off" | "low" | "mid" | "high" | "max" => {}
            v => {
                return Err(ConfigError::Parse(format!(
                    "search_fallback has invalid claudeSearchThinking value {}: only off / low / mid / high / max are supported (unset = leave the request's thinking untouched)",
                    go_quote(v)
                )))
            }
        }
        match sf.claude_search_summary.as_str() {
            "" | "noForce" | "forceLow" | "forceMid" | "forceHigh" => {}
            v => {
                return Err(ConfigError::Parse(format!(
                    "search_fallback has invalid claudeSearchSummary value {}: only noForce / forceLow / forceMid / forceHigh are supported (unset = no summary-prompt injection)",
                    go_quote(v)
                )))
            }
        }
    }
    Ok(())
}

fn check_max_output_token(owner: &str, v: Option<i64>) -> Result<(), ConfigError> {
    if let Some(n) = v {
        if n <= 0 {
            return Err(ConfigError::Parse(format!(
                "{owner} maxOutputToken must be a positive integer (got {n}; omit it or set null to inherit)"
            )));
        }
    }
    Ok(())
}

fn validate_default_summary_level(owner: &str, level: &str) -> Result<(), String> {
    match level {
        "" | "low" | "mid" | "medium" | "high" | "max" | "full" => Ok(()),
        _ => Err(format!(
            "{owner} has invalid summary_level value {}: only low / mid / medium / high / max / full are supported",
            go_quote(level)
        )),
    }
}

fn validate_lazy_apply_enums(la: &LazyApplyConfig) -> Result<(), String> {
    match la.thinking.as_str() {
        "" | "auto" | "adaptive" | "budget" => {}
        v => {
            return Err(format!(
            "lazyApply has invalid thinking value {}: only auto / adaptive / budget are supported",
            go_quote(v)
        ))
        }
    }
    match la.convert_off2low.as_str() {
        "" | "translate" | "all" => {}
        v => {
            return Err(format!(
                "lazyApply has invalid convertOff2Low value {}: only \"translate\" / \"all\" are supported (unset = off)",
                go_quote(v)
            ))
        }
    }
    match la.claude_search_thinking.as_str() {
        "" | "off" | "low" | "mid" | "high" | "max" => {}
        v => {
            return Err(format!(
                "lazyApply has invalid claudeSearchThinking value {}: only off / low / mid / high / max are supported",
                go_quote(v)
            ))
        }
    }
    match la.claude_search_summary.as_str() {
        "" | "noForce" | "forceLow" | "forceMid" | "forceHigh" => {}
        v => {
            return Err(format!(
                "lazyApply has invalid claudeSearchSummary value {}: only noForce / forceLow / forceMid / forceHigh are supported",
                go_quote(v)
            ))
        }
    }
    for (name, value) in [
        ("classifier_thinking", la.classifier_thinking.as_str()),
        ("classifier_thinking_cc", la.classifier_thinking_cc.as_str()),
        (
            "classifier_thinking_codex",
            la.classifier_thinking_codex.as_str(),
        ),
        (
            "classifier_thinking_grok",
            la.classifier_thinking_grok.as_str(),
        ),
    ] {
        match value {
            "" | "off" | "low" | "inherit" => {}
            v => {
                return Err(format!(
                    "lazyApply has invalid {name} value {}: only \"off\", \"low\" and \"inherit\" are supported",
                    go_quote(v)
                ))
            }
        }
    }
    validate_default_summary_level("lazyApply.summary_level", &la.summary_level)?;
    if let Some(es) = la.enhance_search.as_ref() {
        validate_default_summary_level(
            "lazyApply.enhance_search.summary_level",
            &es.summary_level,
        )?;
    }
    Ok(())
}
