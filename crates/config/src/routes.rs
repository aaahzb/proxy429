//! Route pattern helpers (`internal/config/routes.go`).

use crate::types::RouteRule;

pub fn is_reserved_route_pattern(p: &str) -> bool {
    p == "Fallback" || p == "fast_route"
}

pub fn has_catch_all_route(routes: &[RouteRule]) -> bool {
    routes.iter().any(|r| r.pattern == "*")
}
