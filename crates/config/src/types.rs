//! Configuration data model mirroring `internal/config/types.go`.

use std::collections::BTreeSet;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::godecode::{self, GoFromMap};

pub type ConfigPresenceInner = BTreeSet<String>;

pub const DEFAULT_MAX_OUTPUT_TOKEN: i64 = 131072;

/// Tracks which JSON object keys were literally present in source JSON.
/// `Untracked` mirrors Go's nil `ConfigPresence` map (`written` falls back to `nonzero`);
/// `Keys(set)` mirrors a non-nil map (empty `Keys` set = real JSON object with no recognized keys).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ConfigPresence {
    #[default]
    Untracked,
    Keys(ConfigPresenceInner),
}

impl ConfigPresence {
    pub fn written(&self, key: &str, nonzero: bool) -> bool {
        match self {
            ConfigPresence::Untracked => nonzero,
            ConfigPresence::Keys(set) => {
                if set.contains(key) {
                    return true;
                }
                set.iter().any(|k| k.eq_ignore_ascii_case(key))
            }
        }
    }

    pub fn is_untracked(&self) -> bool {
        matches!(self, ConfigPresence::Untracked)
    }
}

macro_rules! field_read {
    ($map:ident, $out:ident, $field:ident, str) => {{
        let cur = std::mem::take(&mut $out.$field);
        $out.$field = $crate::godecode::next_str(&mut $map, cur)?;
    }};
    ($map:ident, $out:ident, $field:ident, bool) => {{
        let cur = $out.$field;
        $out.$field = $crate::godecode::next_bool(&mut $map, cur)?;
    }};
    ($map:ident, $out:ident, $field:ident, i64) => {{
        let cur = $out.$field;
        $out.$field = $crate::godecode::next_i64(&mut $map, cur)?;
    }};
    ($map:ident, $out:ident, $field:ident, f64) => {{
        let cur = $out.$field;
        $out.$field = $crate::godecode::next_f64(&mut $map, cur)?;
    }};
    ($map:ident, $out:ident, $field:ident, vec_i64) => {{
        $out.$field = $crate::godecode::next_vec_i64(&mut $map)?;
    }};
    ($map:ident, $out:ident, $field:ident, vec_struct) => {{
        $out.$field = $crate::godecode::next_vec_struct(&mut $map)?;
    }};
    ($map:ident, $out:ident, $field:ident, map_str) => {{
        let cur = std::mem::take(&mut $out.$field);
        $out.$field = $crate::godecode::next_map_str(&mut $map, cur)?;
    }};
    ($map:ident, $out:ident, $field:ident, opt_bool) => {{
        $out.$field = $crate::godecode::next_opt_bool(&mut $map)?;
    }};
    ($map:ident, $out:ident, $field:ident, opt_i64) => {{
        $out.$field = $crate::godecode::next_opt_i64(&mut $map)?;
    }};
    ($map:ident, $out:ident, $field:ident, opt_struct) => {{
        let cur = std::mem::take(&mut $out.$field);
        $out.$field = $crate::godecode::next_opt_struct(&mut $map, cur)?;
    }};
}

macro_rules! go_deserialize {
    ($ty:ident, [$(($tag:literal, $field:ident, $kind:ident)),* $(,)?]) => {
        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct GoStructVisitor;
                impl<'de> Visitor<'de> for GoStructVisitor {
                    type Value = $ty;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str(concat!("a JSON object for ", stringify!($ty)))
                    }
                    fn visit_unit<E: serde::de::Error>(self) -> Result<$ty, E> {
                        Ok($ty::default())
                    }
                    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<$ty, A::Error> {
                        <$ty as GoFromMap>::go_from_map(map, $ty::default())
                    }
                }
                d.deserialize_any(GoStructVisitor)
            }
        }

        impl GoFromMap for $ty {
            fn go_from_map<'de, A: MapAccess<'de>>(
                mut map: A,
                mut out: Self,
            ) -> Result<Self, A::Error> {
                const TAGS: &[&str] = &[$($tag),*];
                while let Some(key) = map.next_key::<String>()? {
                    match godecode::lookup_tag(&key, TAGS) {
                        Some(tag) => match tag {
                            $($tag => field_read!(map, out, $field, $kind),)*
                            _ => godecode::ignored_next(&mut map)?,
                        },
                        None => godecode::ignored_next(&mut map)?,
                    }
                }
                Ok(out)
            }
        }
    };
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Config {
    #[serde(
        rename = "listen",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub listen: String,
    #[serde(
        rename = "upstream",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub upstream: String,
    #[serde(
        rename = "vars",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub vars: std::collections::BTreeMap<String, String>,
    #[serde(
        rename = "max_retries",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub max_retries: i64,
    #[serde(
        rename = "base_delay_s",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub base_delay_s: f64,
    #[serde(
        rename = "max_delay_s",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub max_delay_s: f64,
    #[serde(
        rename = "total_budget_s",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub total_budget_s: f64,
    #[serde(
        rename = "retry_status_codes",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub retry_status_codes: Vec<i64>,
    #[serde(
        rename = "respect_retry_after",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub respect_retry_after: bool,
    #[serde(
        rename = "upstream_header_timeout_s",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub upstream_header_timeout_s: f64,
    #[serde(
        rename = "ping_interval_s",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub ping_interval_s: f64,
    #[serde(
        rename = "log_request_detail",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub log_request_detail: bool,
    #[serde(
        rename = "log_file",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub log_file: String,
    #[serde(
        rename = "recent_sample_window",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub recent_sample_window: i64,
    #[serde(
        rename = "compactEffort",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub compact_effort: String,
    #[serde(
        rename = "fixGrokTitleToolsMiss",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub fix_grok_title_tools_miss: bool,
    #[serde(rename = "lazyApply", default, skip_serializing_if = "Option::is_none")]
    pub lazy_apply: Option<LazyApplyConfig>,
    #[serde(
        rename = "routes",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub routes: Vec<RouteRule>,
    #[serde(
        rename = "classifier_route",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub classifier_route: Option<ClassifierRoute>,
    #[serde(
        rename = "fast_route",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub fast_route: Option<FastRoute>,
    #[serde(
        rename = "multimodal_fallback",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub multimodal_fallback: Option<MultimodalRoute>,
    #[serde(
        rename = "search_fallback",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub search_fallback: Option<SearchRoute>,
    #[serde(
        rename = "convertAlltoStream",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub convert_all_to_stream: bool,
    #[serde(
        rename = "preferNativeProtocol",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_false"
    )]
    pub prefer_native_protocol: bool,
    #[serde(
        rename = "responses_listen",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub responses_listen: String,
    #[serde(
        rename = "allowNoThinkBlock4Anthropic",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub allow_no_think_block4_anthropic: Option<bool>,
    #[serde(
        rename = "keepMidConversationDeveloper",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub keep_mid_conversation_developer: bool,
}

go_deserialize!(
    Config,
    [
        ("listen", listen, str),
        ("upstream", upstream, str),
        ("vars", vars, map_str),
        ("max_retries", max_retries, i64),
        ("base_delay_s", base_delay_s, f64),
        ("max_delay_s", max_delay_s, f64),
        ("total_budget_s", total_budget_s, f64),
        ("retry_status_codes", retry_status_codes, vec_i64),
        ("respect_retry_after", respect_retry_after, bool),
        ("upstream_header_timeout_s", upstream_header_timeout_s, f64),
        ("ping_interval_s", ping_interval_s, f64),
        ("log_request_detail", log_request_detail, bool),
        ("log_file", log_file, str),
        ("recent_sample_window", recent_sample_window, i64),
        ("compactEffort", compact_effort, str),
        ("fixGrokTitleToolsMiss", fix_grok_title_tools_miss, bool),
        ("lazyApply", lazy_apply, opt_struct),
        ("routes", routes, vec_struct),
        ("classifier_route", classifier_route, opt_struct),
        ("fast_route", fast_route, opt_struct),
        ("multimodal_fallback", multimodal_fallback, opt_struct),
        ("search_fallback", search_fallback, opt_struct),
        ("convertAlltoStream", convert_all_to_stream, bool),
        ("preferNativeProtocol", prefer_native_protocol, bool),
        ("responses_listen", responses_listen, str),
        (
            "allowNoThinkBlock4Anthropic",
            allow_no_think_block4_anthropic,
            opt_bool
        ),
        (
            "keepMidConversationDeveloper",
            keep_mid_conversation_developer,
            bool
        ),
    ]
);

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct RouteRule {
    #[serde(
        rename = "pattern",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub pattern: String,
    #[serde(
        rename = "url",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub url: String,
    #[serde(
        rename = "api",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub api: String,
    #[serde(
        rename = "model",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub model: String,
    #[serde(
        rename = "text_only",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub text_only: bool,
    #[serde(
        rename = "no_search",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub no_search: bool,
    #[serde(
        rename = "enhance_search",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub enhance_search: Option<EnhanceSearchConfig>,
    #[serde(
        rename = "responseAPI_URL",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub response_api_url: String,
    #[serde(
        rename = "maxOutputToken",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub max_output_token: Option<i64>,
    #[serde(
        rename = "thinking",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub thinking: String,
    #[serde(
        rename = "effort",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub effort: String,
    #[serde(
        rename = "convertOff2Low",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub convert_off2low: String,
    #[serde(
        rename = "claudeSearchThinking",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub claude_search_thinking: String,
    #[serde(
        rename = "claudeSearchSummary",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub claude_search_summary: String,
    #[serde(
        rename = "noBullshitOnEmptyStandaloneSearch",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub no_bullshit_on_empty_standalone_search: Option<bool>,
    #[serde(
        rename = "noLazyApply",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_false"
    )]
    pub no_lazy_apply: bool,
    #[serde(skip)]
    pub presence: ConfigPresence,
}

go_deserialize!(
    RouteRule,
    [
        ("pattern", pattern, str),
        ("url", url, str),
        ("api", api, str),
        ("model", model, str),
        ("text_only", text_only, bool),
        ("no_search", no_search, bool),
        ("enhance_search", enhance_search, opt_struct),
        ("responseAPI_URL", response_api_url, str),
        ("maxOutputToken", max_output_token, opt_i64),
        ("thinking", thinking, str),
        ("effort", effort, str),
        ("convertOff2Low", convert_off2low, str),
        ("claudeSearchThinking", claude_search_thinking, str),
        ("claudeSearchSummary", claude_search_summary, str),
        (
            "noBullshitOnEmptyStandaloneSearch",
            no_bullshit_on_empty_standalone_search,
            opt_bool
        ),
        ("noLazyApply", no_lazy_apply, bool),
    ]
);

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct EnhanceSearchConfig {
    #[serde(
        rename = "summary_thinking",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub summary_thinking: bool,
    #[serde(
        rename = "summary_level",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub summary_level: String,
}

go_deserialize!(
    EnhanceSearchConfig,
    [
        ("summary_thinking", summary_thinking, bool),
        ("summary_level", summary_level, str),
    ]
);

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ClassifierRoute {
    #[serde(
        rename = "url",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub url: String,
    #[serde(
        rename = "api",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub api: String,
    #[serde(
        rename = "model",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub model: String,
    #[serde(
        rename = "responseAPI_URL",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub response_api_url: String,
    #[serde(
        rename = "maxOutputToken",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub max_output_token: Option<i64>,
    #[serde(
        rename = "classifier_thinking",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub classifier_thinking: String,
    #[serde(
        rename = "classifier_thinking_cc",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub classifier_thinking_cc: String,
    #[serde(
        rename = "classifier_thinking_codex",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub classifier_thinking_codex: String,
    #[serde(
        rename = "classifier_thinking_grok",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub classifier_thinking_grok: String,
    #[serde(
        rename = "convertOff2Low",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub convert_off2low: String,
    #[serde(
        rename = "noLazyApply",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_false"
    )]
    pub no_lazy_apply: bool,
    #[serde(skip)]
    pub presence: ConfigPresence,
}

go_deserialize!(
    ClassifierRoute,
    [
        ("url", url, str),
        ("responseAPI_URL", response_api_url, str),
        ("maxOutputToken", max_output_token, opt_i64),
        ("api", api, str),
        ("model", model, str),
        ("classifier_thinking", classifier_thinking, str),
        ("classifier_thinking_cc", classifier_thinking_cc, str),
        ("classifier_thinking_codex", classifier_thinking_codex, str),
        ("classifier_thinking_grok", classifier_thinking_grok, str),
        ("convertOff2Low", convert_off2low, str),
        ("noLazyApply", no_lazy_apply, bool),
    ]
);

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct FastRoute {
    #[serde(
        rename = "url",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub url: String,
    #[serde(
        rename = "api",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub api: String,
    #[serde(
        rename = "model",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub model: String,
    #[serde(
        rename = "responseAPI_URL",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub response_api_url: String,
    #[serde(
        rename = "maxOutputToken",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub max_output_token: Option<i64>,
    #[serde(
        rename = "convertOff2Low",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub convert_off2low: String,
    #[serde(
        rename = "noLazyApply",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_false"
    )]
    pub no_lazy_apply: bool,
    #[serde(skip)]
    pub presence: ConfigPresence,
}

go_deserialize!(
    FastRoute,
    [
        ("url", url, str),
        ("responseAPI_URL", response_api_url, str),
        ("maxOutputToken", max_output_token, opt_i64),
        ("api", api, str),
        ("model", model, str),
        ("convertOff2Low", convert_off2low, str),
        ("noLazyApply", no_lazy_apply, bool),
    ]
);

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct MultimodalRoute {
    #[serde(
        rename = "url",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub url: String,
    #[serde(
        rename = "api",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub api: String,
    #[serde(
        rename = "model",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub model: String,
    #[serde(
        rename = "responseAPI_URL",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub response_api_url: String,
    #[serde(
        rename = "maxOutputToken",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub max_output_token: Option<i64>,
    #[serde(
        rename = "convertOff2Low",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub convert_off2low: String,
    #[serde(
        rename = "noLazyApply",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_false"
    )]
    pub no_lazy_apply: bool,
    #[serde(skip)]
    pub presence: ConfigPresence,
}

go_deserialize!(
    MultimodalRoute,
    [
        ("url", url, str),
        ("responseAPI_URL", response_api_url, str),
        ("maxOutputToken", max_output_token, opt_i64),
        ("api", api, str),
        ("model", model, str),
        ("convertOff2Low", convert_off2low, str),
        ("noLazyApply", no_lazy_apply, bool),
    ]
);

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SearchRoute {
    #[serde(
        rename = "url",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub url: String,
    #[serde(
        rename = "api",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub api: String,
    #[serde(
        rename = "model",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub model: String,
    #[serde(
        rename = "responseAPI_URL",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub response_api_url: String,
    #[serde(
        rename = "maxOutputToken",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub max_output_token: Option<i64>,
    #[serde(
        rename = "convertOff2Low",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub convert_off2low: String,
    #[serde(
        rename = "thinking",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub thinking: String,
    #[serde(
        rename = "summary_mode",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub summary_mode: bool,
    #[serde(
        rename = "summary_thinking",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub summary_thinking: bool,
    #[serde(
        rename = "summary_level",
        default,
        deserialize_with = "crate::godecode::null_default"
    )]
    pub summary_level: String,
    #[serde(
        rename = "claudeSearchThinking",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub claude_search_thinking: String,
    #[serde(
        rename = "claudeSearchSummary",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub claude_search_summary: String,
    #[serde(
        rename = "noBullshitOnEmptyStandaloneSearch",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub no_bullshit_on_empty_standalone_search: Option<bool>,
    #[serde(
        rename = "noLazyApply",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_false"
    )]
    pub no_lazy_apply: bool,
    #[serde(skip)]
    pub presence: ConfigPresence,
}

go_deserialize!(
    SearchRoute,
    [
        ("url", url, str),
        ("responseAPI_URL", response_api_url, str),
        ("maxOutputToken", max_output_token, opt_i64),
        ("api", api, str),
        ("model", model, str),
        ("convertOff2Low", convert_off2low, str),
        ("thinking", thinking, str),
        ("summary_mode", summary_mode, bool),
        ("summary_thinking", summary_thinking, bool),
        ("summary_level", summary_level, str),
        ("claudeSearchThinking", claude_search_thinking, str),
        ("claudeSearchSummary", claude_search_summary, str),
        (
            "noBullshitOnEmptyStandaloneSearch",
            no_bullshit_on_empty_standalone_search,
            opt_bool
        ),
        ("noLazyApply", no_lazy_apply, bool),
    ]
);

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct LazyApplyConfig {
    #[serde(
        rename = "url",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub url: String,
    #[serde(
        rename = "api",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub api: String,
    #[serde(
        rename = "model",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub model: String,
    #[serde(
        rename = "responseAPI_URL",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub response_api_url: String,
    #[serde(
        rename = "maxOutputToken",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub max_output_token: Option<i64>,
    #[serde(
        rename = "text_only",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_false"
    )]
    pub text_only: bool,
    #[serde(
        rename = "no_search",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_false"
    )]
    pub no_search: bool,
    #[serde(
        rename = "thinking",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub thinking: String,
    #[serde(
        rename = "convertOff2Low",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub convert_off2low: String,
    #[serde(
        rename = "enhance_search",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub enhance_search: Option<EnhanceSearchConfig>,
    #[serde(
        rename = "summary_mode",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_false"
    )]
    pub summary_mode: bool,
    #[serde(
        rename = "summary_thinking",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_false"
    )]
    pub summary_thinking: bool,
    #[serde(
        rename = "summary_level",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub summary_level: String,
    #[serde(
        rename = "claudeSearchThinking",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub claude_search_thinking: String,
    #[serde(
        rename = "claudeSearchSummary",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub claude_search_summary: String,
    #[serde(
        rename = "noBullshitOnEmptyStandaloneSearch",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub no_bullshit_on_empty_standalone_search: Option<bool>,
    #[serde(
        rename = "classifier_thinking",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub classifier_thinking: String,
    #[serde(
        rename = "classifier_thinking_cc",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub classifier_thinking_cc: String,
    #[serde(
        rename = "classifier_thinking_codex",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub classifier_thinking_codex: String,
    #[serde(
        rename = "classifier_thinking_grok",
        default,
        deserialize_with = "crate::godecode::null_default",
        skip_serializing_if = "crate::godecode::is_empty_str"
    )]
    pub classifier_thinking_grok: String,
    #[serde(skip)]
    pub presence: ConfigPresence,
}

go_deserialize!(
    LazyApplyConfig,
    [
        ("url", url, str),
        ("responseAPI_URL", response_api_url, str),
        ("maxOutputToken", max_output_token, opt_i64),
        ("api", api, str),
        ("model", model, str),
        ("text_only", text_only, bool),
        ("no_search", no_search, bool),
        ("thinking", thinking, str),
        ("convertOff2Low", convert_off2low, str),
        ("enhance_search", enhance_search, opt_struct),
        ("summary_mode", summary_mode, bool),
        ("summary_thinking", summary_thinking, bool),
        ("summary_level", summary_level, str),
        ("claudeSearchThinking", claude_search_thinking, str),
        ("claudeSearchSummary", claude_search_summary, str),
        (
            "noBullshitOnEmptyStandaloneSearch",
            no_bullshit_on_empty_standalone_search,
            opt_bool
        ),
        ("classifier_thinking", classifier_thinking, str),
        ("classifier_thinking_cc", classifier_thinking_cc, str),
        ("classifier_thinking_codex", classifier_thinking_codex, str),
        ("classifier_thinking_grok", classifier_thinking_grok, str),
    ]
);
