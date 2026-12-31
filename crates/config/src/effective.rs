//! Effective search behavior and search guard resolution (`internal/config/effective.go` and
//! `AllowNoThinkBlock4Anthropic` in `internal/config/types.go`).

use crate::lazy_apply::lazy_apply_for;
use crate::types::{Config, RouteRule, SearchRoute};

pub fn allow_no_think_block4_anthropic(c: Option<&Config>) -> bool {
    match c {
        None => true,
        Some(c) => c.allow_no_think_block4_anthropic.unwrap_or(true),
    }
}

pub fn no_max_token_cap(c: Option<&Config>) -> bool {
    match c {
        None => true,
        Some(c) => c.no_max_token_cap.unwrap_or(true),
    }
}

/// Returns `(inject_level, think_level)`.
pub fn resolve_search_behavior(sf: Option<&SearchRoute>) -> (String, String) {
    let Some(sf) = sf else {
        return (String::new(), String::new());
    };
    let mut inject_level = String::new();
    match sf.claude_search_summary.as_str() {
        "forceLow" => inject_level = "low".to_string(),
        "forceMid" => inject_level = "mid".to_string(),
        "forceHigh" => inject_level = "high".to_string(),
        "noForce" => {}
        _ => {
            if sf.summary_mode {
                inject_level = sf.summary_level.clone();
                if inject_level.is_empty() {
                    inject_level = "low".to_string();
                }
            }
        }
    }
    let think_level = if !sf.claude_search_thinking.is_empty() {
        sf.claude_search_thinking.clone()
    } else if sf.summary_thinking {
        "low".to_string()
    } else {
        String::new()
    };
    (inject_level, think_level)
}

pub fn effective_search_guard(
    c: Option<&Config>,
    route: Option<&RouteRule>,
    fallback: Option<&SearchRoute>,
) -> bool {
    if let Some(route) = route {
        if route.presence.written(
            "noBullshitOnEmptyStandaloneSearch",
            route.no_bullshit_on_empty_standalone_search.is_some(),
        ) {
            return route.no_bullshit_on_empty_standalone_search == Some(true);
        }
        if let Some(la) = lazy_apply_for(c, route.no_lazy_apply) {
            if la.presence.written(
                "noBullshitOnEmptyStandaloneSearch",
                la.no_bullshit_on_empty_standalone_search.is_some(),
            ) {
                return la.no_bullshit_on_empty_standalone_search == Some(true);
            }
        }
    }
    if let Some(fallback) = fallback {
        if fallback.presence.written(
            "noBullshitOnEmptyStandaloneSearch",
            fallback.no_bullshit_on_empty_standalone_search.is_some(),
        ) {
            return fallback.no_bullshit_on_empty_standalone_search == Some(true);
        }
        if let Some(la) = lazy_apply_for(c, fallback.no_lazy_apply) {
            if la.presence.written(
                "noBullshitOnEmptyStandaloneSearch",
                la.no_bullshit_on_empty_standalone_search.is_some(),
            ) {
                return la.no_bullshit_on_empty_standalone_search == Some(true);
            }
        }
    }
    false
}
