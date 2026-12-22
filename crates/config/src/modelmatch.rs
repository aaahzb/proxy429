//! Model pattern matching and route selection (`internal/config/modelmatch.go`).

use crate::routes::is_reserved_route_pattern;
use crate::types::{Config, RouteRule};

/// Reports whether `name` matches `pattern`, where `*` matches any run of characters.
pub fn match_model(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == name;
    }
    if !name.starts_with(parts[0]) {
        return false;
    }
    let mut rest = &name[parts[0].len()..];
    for part in &parts[1..parts.len() - 1] {
        match rest.find(part) {
            Some(idx) => rest = &rest[idx + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(parts[parts.len() - 1])
}

/// Returns the first route matching `model` (skipping reserved-name patterns), or `None`.
pub fn match_route_rule<'a>(c: &'a Config, model: &str) -> Option<&'a RouteRule> {
    for rr in &c.routes {
        if is_reserved_route_pattern(&rr.pattern) {
            continue;
        }
        if match_model(&rr.pattern, model) {
            return Some(rr);
        }
    }
    None
}
