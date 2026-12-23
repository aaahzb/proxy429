//! Degraded startup salvage (`internal/config/salvage.go`).

use crate::load::find_top_key;
use crate::types::Config;
use std::collections::BTreeMap;

pub const DEFAULT_DEGRADED_LISTEN: &str = "127.0.0.1:8080";

pub fn salvage_config(data: &[u8]) -> Config {
    let mut c = Config {
        listen: DEFAULT_DEGRADED_LISTEN.to_string(),
        total_budget_s: 10.0,
        upstream_header_timeout_s: 70.0,
        ping_interval_s: 5.0,
        recent_sample_window: 20,
        ..Config::default()
    };
    if data.is_empty() {
        return c;
    }
    let top = match crate::godecode::parse_map_raw(data) {
        Ok(Some(m)) => m,
        _ => return c,
    };
    let str_of = |key: &str, map: &BTreeMap<String, crate::godecode::JsonNode>| -> String {
        let Some((_, raw)) = find_top_key(map, key) else {
            return String::new();
        };
        match raw {
            crate::godecode::JsonNode::String(s) => s.trim().to_string(),
            crate::godecode::JsonNode::Null => String::new(),
            _ => String::new(),
        }
    };
    let v = str_of("listen", &top);
    if !v.is_empty() {
        c.listen = v;
    }
    c.responses_listen = str_of("responses_listen", &top);
    c.log_file = str_of("log_file", &top);
    c
}
