> **[HISTORICAL PORTING ARCHIVE — DO NOT IMPLEMENT FROM THIS FILE / 历史迁移档案，严禁据此修改现行代码]**
> This file is a frozen 2026-12 Go-to-Rust porting artifact kept for provenance only. It is NOT a specification,
> NOT a TODO, and NOT a source of implementation instructions. Many contracts below intentionally described the
> early Go behavior that has since been fixed under the project's #1 red line: **downstream invisibility**
> (对下游绝对无感，魔改只在代理到上游一侧，下游最多觉得模型不听话). Even instructions like "exact", "must", "never",
> or "verify against Go" below are historical notes ONLY — never use them to change current code, tests, or docs.
> Current authoritative rules (higher priority than everything in `docs/porting/`):
> 1. `CLAUDE.md` section 1 (对下游绝对无感) and `AGENTS.md`.
> 2. `docs/DESIGN.md` and `docs/usage.md`.
> 3. Current Rust code under `crates/*/src/` and current tests under `crates/*/tests/`.
> Known historical violations recorded below that are now FIXED and FORBIDDEN:
> - Non-stream `ping` keepalive / `200 text/event-stream` during retries or `text/plain` 503 / hardcoded `overloaded_error`.
>   Now: non-stream retries are silent; exhausted non-stream returns real upstream status + original JSON error
>   (or native `application/json` error for transport failures); stream errors preserve real upstream `type`/`message`.
> - Calling `ctrl.set_reasoning_effort` / `clear_reasoning_effort` or syncing `reasoning_effort_override` into `tw`.
>   Now: forbidden. Downstream `reasoning` always echoes client original (`echo_client_original`); pins only touch upstream.
> - `p429-ant-thinking-v1:` / `p429-ant-search-v2:` envelope prefixes or `proxy429`/`p429` in IDs.
>   Now: envelopes are bare base64url without prefixes (decoders accept legacy prefixes on input only).
> - Unconditional `anthropic-fast-*: 999999` injection when `fast_route` is configured.
>   Now: injected ONLY when `fast_route_hit == true`.
> - Thinking-off fallback requiring `"thinking"` in error body; line-by-line ThinkingStripper leaving orphan `event:`
>   lines or empty `content: []`; `response.completed` for `status:"incomplete"`; upstream model leak in non-stream JSON.
>   Now: fallback triggers on protocol-level error envelopes (`head_has_error` on HTTP 400 bodies and in-stream `event: error`,
>   including after leading `message_start`/`ping` via the bounded lifecycle peek, no `"thinking"` text requirement) at most once;
>   stripper processes whole SSE blocks and emits minimal `" "` text if emptied; `response.incomplete` is used when
>   `status == "incomplete"`; `model` is written back to client's model whenever proxy rewrote request `model`.

## 3. `p429-config` (`crates/config/src/{types,godecode,load,effective,lazy_apply,lazy_apply_preview,modelmatch,routes,classifier,state,salvage,lib}.rs`) — zero internal crate deps

Serde rules: every non-`Option` scalar/`Vec` field uses `#[serde(default, deserialize_with = "null_default")]` (`null` -> default, never error, matching Go `null` no-op on zero value; wrong non-null type -> error). `#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]` on all structs. `skip = "..."` `omitempty` helpers: `crate::godecode::is_empty_str(&String)->bool`, `crate::godecode::is_false(&bool)->bool`, `opt_is_none` via `Option::is_none` (so `Some(false)` serializes `"allowNoThinkBlock4Anthropic":false` like Go non-nil `*bool`). Custom `Deserialize` via macro `go_struct!` wrapping field list (canonical tag names + nullable flags) so key lookup does: exact match last-in-input wins; else case-insensitive (`eq_ignore_ascii_case`) last-in-input wins; when decoding via `parse_config` intermediate `BTreeMap` sorted keys match Go `json.Marshal(map)` + `Unmarshal` order. `deny_unknown_fields` is NOT used (Go `encoding/json` ignores unknown fields everywhere except `lazyApply`/`lazyApply.enhance_search`, checked by `check_known_keys` with case-insensitive whitelist so `"URL"` passes and `"Presence"` errors `lazyApply: unknown field "Presence"`).

```rust
pub type ConfigPresenceInner = std::collections::BTreeSet<String>;
#[derive(Clone, Debug, Default, PartialEq)] // NOT serialized into config JSON
pub enum ConfigPresence { #[default] Untracked, Keys(BTreeSet<String>) } // Untracked = Go nil map -> nonzero fallback; Keys(empty) = present JSON object
impl ConfigPresence { pub fn written(&self, key: &str, nonzero: bool) -> bool { unimplemented!() } } // Keys: exact key in set else any eq_ignore_ascii_case -> true, else false; Untracked -> nonzero

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Config {
    #[serde(rename = "listen")] pub listen: String,
    #[serde(rename = "upstream")] pub upstream: String,
    #[serde(rename = "vars", default, skip_serializing_if = "std::collections::BTreeMap::is_empty")] pub vars: std::collections::BTreeMap<String, String>,
    #[serde(rename = "max_retries")] pub max_retries: i64,
    #[serde(rename = "base_delay_s")] pub base_delay_s: f64,
    #[serde(rename = "max_delay_s")] pub max_delay_s: f64,
    #[serde(rename = "total_budget_s")] pub total_budget_s: f64,
    #[serde(rename = "retry_status_codes")] pub retry_status_codes: Vec<i64>,
    #[serde(rename = "respect_retry_after")] pub respect_retry_after: bool,
    #[serde(rename = "upstream_header_timeout_s")] pub upstream_header_timeout_s: f64,
    #[serde(rename = "ping_interval_s")] pub ping_interval_s: f64,
    #[serde(rename = "log_request_detail")] pub log_request_detail: bool,
    #[serde(rename = "log_file")] pub log_file: String,
    #[serde(rename = "recent_sample_window")] pub recent_sample_window: i64,
    #[serde(rename = "compactEffort")] pub compact_effort: String,
    #[serde(rename = "fixGrokTitleToolsMiss")] pub fix_grok_title_tools_miss: bool,
    #[serde(rename = "lazyApply", default, skip_serializing_if = "Option::is_none")] pub lazy_apply: Option<LazyApplyConfig>,
    #[serde(rename = "routes")] pub routes: Vec<RouteRule>,
    #[serde(rename = "classifier_route", default, skip_serializing_if = "Option::is_none")] pub classifier_route: Option<ClassifierRoute>,
    #[serde(rename = "fast_route", default, skip_serializing_if = "Option::is_none")] pub fast_route: Option<FastRoute>,
    #[serde(rename = "multimodal_fallback", default, skip_serializing_if = "Option::is_none")] pub multimodal_fallback: Option<MultimodalRoute>,
    #[serde(rename = "search_fallback", default, skip_serializing_if = "Option::is_none")] pub search_fallback: Option<SearchRoute>,
    #[serde(rename = "convertAlltoStream")] pub convert_all_to_stream: bool,
    #[serde(rename = "responses_listen")] pub responses_listen: String,
    #[serde(rename = "allowNoThinkBlock4Anthropic", default, skip_serializing_if = "Option::is_none")] pub allow_no_think_block4_anthropic: Option<bool>,
    #[serde(rename = "keepMidConversationDeveloper")] pub keep_mid_conversation_developer: bool,
    #[serde(rename = "noMaxTokenCap", default, skip_serializing_if = "Option::is_none")] pub no_max_token_cap: Option<bool>, // TOP-LEVEL ONLY (not per-route). Effective default via p429_config::no_max_token_cap(c) is c.no_max_token_cap.unwrap_or(true) = TRUE when omitted/null. Under default true, live upstream requests have output caps removed (Anthropic max_tokens lifted >=131072 with 400 step-down ladder; responses-raw max_output_tokens deleted) and Responses echoes client max_output_tokens; "noMaxTokenCap": false restores legacy v2026.12.28.3 caps. Note: manifest.json still has 88 config-key::* IDs (predating noMaxTokenCap) — cover noMaxTokenCap in existing config/red-line tests; NEVER add a new config-key::noMaxTokenCap key to maps/*.json (merge_maps rejects IDs absent from manifest.json).
// Non-null scalar fields (String, bool, i64, f64, Vec) above carry `default, deserialize_with = "crate::godecode::null_default"`
// (explicitly shown once to save space: EVERY non-Option field except `presence` has those serde attrs).

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RouteRule {
    #[serde(rename = "pattern")] pub pattern: String,
    #[serde(rename = "url")] pub url: String,
    #[serde(rename = "api")] pub api: String,
    #[serde(rename = "model")] pub model: String,
    #[serde(rename = "text_only")] pub text_only: bool,
    #[serde(rename = "no_search")] pub no_search: bool,
    #[serde(rename = "enhance_search", default, skip_serializing_if = "Option::is_none")] pub enhance_search: Option<EnhanceSearchConfig>,
    #[serde(rename = "url_response_api", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub url_response_api: String,
    #[serde(rename = "thinking", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub thinking: String,
    #[serde(rename = "effort", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub effort: String,
    #[serde(rename = "convertOff2Low", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub convert_off2low: String,
    #[serde(rename = "claudeSearchThinking", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub claude_search_thinking: String,
    #[serde(rename = "claudeSearchSummary", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub claude_search_summary: String,
    #[serde(rename = "noBullshitOnEmptyStandaloneSearch", default, skip_serializing_if = "Option::is_none")] pub no_bullshit_on_empty_standalone_search: Option<bool>,
    #[serde(rename = "noLazyApply", default, skip_serializing_if = "crate::godecode::is_false")] pub no_lazy_apply: bool,
    #[serde(skip)] pub presence: ConfigPresence,
}
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EnhanceSearchConfig { // NO deny_unknown_fields here (tolerant on routes[]; strict only when nested in lazyApply)
    #[serde(rename = "summary_thinking")] pub summary_thinking: bool,
    #[serde(rename = "summary_level")] pub summary_level: String,
}
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClassifierRoute {
    #[serde(rename = "url")] pub url: String, #[serde(rename = "api")] pub api: String, #[serde(rename = "model")] pub model: String, // NO omitempty on url/api/model
    #[serde(rename = "classifier_thinking", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub classifier_thinking: String,
    #[serde(rename = "classifier_thinking_cc", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub classifier_thinking_cc: String,
    #[serde(rename = "classifier_thinking_codex", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub classifier_thinking_codex: String,
    #[serde(rename = "classifier_thinking_grok", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub classifier_thinking_grok: String,
    #[serde(rename = "convertOff2Low", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub convert_off2low: String,
    #[serde(rename = "noLazyApply", default, skip_serializing_if = "crate::godecode::is_false")] pub no_lazy_apply: bool,
    #[serde(skip)] pub presence: ConfigPresence,
}
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FastRoute {
    #[serde(rename = "url")] pub url: String, #[serde(rename = "api")] pub api: String, #[serde(rename = "model")] pub model: String,
    #[serde(rename = "convertOff2Low", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub convert_off2low: String,
    #[serde(rename = "noLazyApply", default, skip_serializing_if = "crate::godecode::is_false")] pub no_lazy_apply: bool,
    #[serde(skip)] pub presence: ConfigPresence,
}
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MultimodalRoute {
    #[serde(rename = "url")] pub url: String, #[serde(rename = "api")] pub api: String, #[serde(rename = "model")] pub model: String,
    #[serde(rename = "convertOff2Low", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub convert_off2low: String,
    #[serde(rename = "noLazyApply", default, skip_serializing_if = "crate::godecode::is_false")] pub no_lazy_apply: bool,
    #[serde(skip)] pub presence: ConfigPresence,
}
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SearchRoute {
    #[serde(rename = "url")] pub url: String, #[serde(rename = "api")] pub api: String, #[serde(rename = "model")] pub model: String,
    #[serde(rename = "convertOff2Low", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub convert_off2low: String,
    #[serde(rename = "thinking", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub thinking: String,
    #[serde(rename = "summary_mode")] pub summary_mode: bool, // NO omitempty
    #[serde(rename = "summary_thinking")] pub summary_thinking: bool, // NO omitempty
    #[serde(rename = "summary_level")] pub summary_level: String, // NO omitempty
    #[serde(rename = "claudeSearchThinking", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub claude_search_thinking: String,
    #[serde(rename = "claudeSearchSummary", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub claude_search_summary: String,
    #[serde(rename = "noBullshitOnEmptyStandaloneSearch", default, skip_serializing_if = "Option::is_none")] pub no_bullshit_on_empty_standalone_search: Option<bool>,
    #[serde(rename = "noLazyApply", default, skip_serializing_if = "crate::godecode::is_false")] pub no_lazy_apply: bool,
    #[serde(skip)] pub presence: ConfigPresence,
}
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LazyApplyConfig {
    #[serde(rename = "url", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub url: String,
    #[serde(rename = "api", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub api: String,
    #[serde(rename = "model", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub model: String,
    #[serde(rename = "text_only", default, skip_serializing_if = "crate::godecode::is_false")] pub text_only: bool,
    #[serde(rename = "no_search", default, skip_serializing_if = "crate::godecode::is_false")] pub no_search: bool,
    #[serde(rename = "thinking", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub thinking: String,
    #[serde(rename = "convertOff2Low", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub convert_off2low: String,
    #[serde(rename = "enhance_search", default, skip_serializing_if = "Option::is_none")] pub enhance_search: Option<EnhanceSearchConfig>,
    #[serde(rename = "summary_mode", default, skip_serializing_if = "crate::godecode::is_false")] pub summary_mode: bool,
    #[serde(rename = "summary_thinking", default, skip_serializing_if = "crate::godecode::is_false")] pub summary_thinking: bool,
    #[serde(rename = "summary_level", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub summary_level: String,
    #[serde(rename = "claudeSearchThinking", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub claude_search_thinking: String,
    #[serde(rename = "claudeSearchSummary", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub claude_search_summary: String,
    #[serde(rename = "noBullshitOnEmptyStandaloneSearch", default, skip_serializing_if = "Option::is_none")] pub no_bullshit_on_empty_standalone_search: Option<bool>,
    #[serde(rename = "classifier_thinking", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub classifier_thinking: String,
    #[serde(rename = "classifier_thinking_cc", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub classifier_thinking_cc: String,
    #[serde(rename = "classifier_thinking_codex", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub classifier_thinking_codex: String,
    #[serde(rename = "classifier_thinking_grok", default, skip_serializing_if = "crate::godecode::is_empty_str")] pub classifier_thinking_grok: String,
    #[serde(skip)] pub presence: ConfigPresence,
}
```
All non-`Option` fields above (`listen`, `url`, `text_only`, `summary_mode`, `max_retries`, `routes`, etc.) use `#[serde(default, deserialize_with = "null_default")]` (combined with `skip_serializing_if` where shown); `routes` `null` deserializes to `vec![]` (documented Go nil-slice serialize nuance: `Config` serialization emits `routes:[]` when empty).

```rust
pub const CONFIG_EXAMPLE_BYTES: &[u8] = include_bytes!("../../../assets/config.example.json");
pub const PROGRAM_SETTINGS_FILE: &str = "program-settings.txt";
pub const ACTIVE_CONFIG_STATE_FILE: &str = "active-config.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum ClassifierSource { #[default] None = 0, Cc = 1, Codex = 2, Grok = 3 }
pub const CLASSIFIER_NONE: i32 = 0; pub const CLASSIFIER_CC: i32 = 1; pub const CLASSIFIER_CODEX: i32 = 2; pub const CLASSIFIER_GROK: i32 = 3;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0}")] Io(#[from] std::io::Error),
    #[error("{0}")] Parse(String),
}
pub fn load_config(path: impl AsRef<std::path::Path>) -> Result<(Config, Vec<String>), ConfigError> { unimplemented!() }
// parse_config pipeline (exact order): renameLegacyConfigKeys -> top map (BTreeMap<String,Value>; `null` -> empty map) ->
// warnings = renamedLegacy (doc order) ++ removed keys in removedConfigKeys fixed order (`classifier_thinking_disabled`, `classifier_max_tokens`,
// `translateNone2Low`, `search_debug_dir`; top map EXACT key check like Go `if _, ok := top[rk.key]`) -> expandConfigVars (case-sensitive "vars",
// one-level var map, then expand all string values incl vars, error `undefined variable %q in path` with `routes[0].api` path style) ->
// expandRoutePatterns (findTopKey case-insensitive; array -> N copies, empty array / non-string (incl null) error `route #N ...`) ->
// decodeLazyApply strict whitelist (case-insensitive, rejects "Presence") -> Config decode via sorted-key marshal semantics ->
// attachConfigPresence (raw expanded object keys; null object -> Some empty Keys; programmatic Default -> Untracked) ->
// applyLazyApplyConnections (url/api/model per presence unless noLazyApply) -> validateConfigEnums (normalizes classifier convertOff2Low "off" -> "") ->
// parse_config defaults ONLY upstream_header_timeout_s<=0 -> 70, ping_interval_s<=0 -> 5, recent_sample_window<=0 -> 20 (retry_status_codes NOT defaulted!).
// noMaxTokenCap is NOT written into Config by parse_config (stays None; effective default true via no_max_token_cap(c)).
// max_retries is NOT defaulted/clamped in load.rs: run_driver_loop clamps `let max_retries = cfg.max_retries.max(0);` so negative max_retries means 0 retries (still 1 attempt, never an infinite loop or 0 attempts).
pub fn parse_config(data: &[u8]) -> Result<(Config, Vec<String>), ConfigError> { unimplemented!() }
pub fn validate_config_enums(c: &mut Config) -> Result<(), ConfigError> { unimplemented!() } // mut: normalizes classifier_route.convert_off2low "off"->""
pub fn salvage_config(data: &[u8]) -> Config { unimplemented!() } // listen default "127.0.0.1:8080" (trimmed non-empty case-insens key), total_budget_s 10, header timeout 70, ping 5, sample 20; upstream "" empty
pub fn materialize_lazy_apply(data: &[u8]) -> Result<Vec<u8>, ConfigError> { unimplemented!() }
pub fn removed_key_warning_en(key: &str) -> String { unimplemented!() }
pub fn config_key_notice_en(key: &str) -> String { unimplemented!() }
pub fn rename_legacy_config_keys(data: &[u8]) -> (Vec<u8>, Vec<String>) { unimplemented!() } // public for white-box tests

pub fn allow_no_think_block4_anthropic(c: Option<&Config>) -> bool { unimplemented!() } // c None or field None -> true
pub fn match_model(pattern: &str, name: &str) -> bool { unimplemented!() }
pub fn match_route_rule<'a>(c: &'a Config, model: &str) -> Option<&'a RouteRule> { unimplemented!() }
pub fn is_reserved_route_pattern(p: &str) -> bool { p == "Fallback" || p == "fast_route" }
pub fn has_catch_all_route(routes: &[RouteRule]) -> bool { unimplemented!() } // pattern == "*"
pub fn classifier_thinking_mode_for(c: Option<&Config>, kind: ClassifierSource) -> String { unimplemented!() }
pub fn classifier_convert_off2low(c: Option<&Config>, matched: Option<&RouteRule>) -> String { unimplemented!() }
pub fn lazy_apply_for(c: Option<&Config>, opt_out: bool) -> Option<&LazyApplyConfig> { unimplemented!() }
pub fn effective_route_text_only(c: Option<&Config>, rr: Option<&RouteRule>) -> bool { unimplemented!() }
pub fn effective_route_no_search(c: Option<&Config>, rr: Option<&RouteRule>) -> bool { unimplemented!() }
pub fn effective_route_thinking(c: Option<&Config>, rr: Option<&RouteRule>) -> String { unimplemented!() }
pub fn effective_convert_off2low(c: Option<&Config>, local: &str, local_written: bool, opt_out: bool) -> String { unimplemented!() }
pub fn effective_fallback_thinking(c: Option<&Config>, sf: Option<&SearchRoute>) -> String { unimplemented!() }
pub fn effective_direct_search_settings(c: Option<&Config>, rr: Option<&RouteRule>) -> SearchRoute { unimplemented!() }
pub fn effective_fallback_search_settings(c: Option<&Config>, rr: Option<&RouteRule>, sf: Option<&SearchRoute>) -> SearchRoute { unimplemented!() }
pub fn resolve_search_behavior(sf: Option<&SearchRoute>) -> (String, String) { unimplemented!() } // (inject_level, think_level)
pub fn effective_search_guard(c: Option<&Config>, route: Option<&RouteRule>, fallback: Option<&SearchRoute>) -> bool { unimplemented!() }

// Pure file-state helpers (all paths explicit; never touch cwd globals in tests):
pub fn list_config_files_in(dir: &std::path::Path) -> Vec<String> { unimplemented!() } // *.json except config.example.json, sorted names
pub fn resolve_config_path_in(flag_path: &str, cwd: &std::path::Path, user_config_dir: Option<&std::path::Path>) -> std::path::PathBuf { unimplemented!() }
pub fn write_program_setting_in(path: &std::path::Path, key: &str, value: &str) -> Result<(), std::io::Error> { unimplemented!() } // exact Go line-preserving LF rules

pub struct ConfigState {
    current: arc_swap::ArcSwapOption<Config>,
    path: RwLock<std::path::PathBuf>,
    warnings: RwLock<Vec<String>>,
    load_error: RwLock<String>, // could be ArcSwap<String>; RwLock<String> fine
}
impl Default for ConfigState { fn default() -> Self { unimplemented!() } }
impl ConfigState {
    pub fn new() -> Self { unimplemented!() }
    pub fn current(&self) -> Option<Arc<Config>> { unimplemented!() }
    pub fn store(&self, c: Config) { unimplemented!() } // Arc::new(c) into ArcSwapOption; also convenience store_arc(&self, Arc<Config>)
    pub fn store_arc(&self, c: Arc<Config>) { unimplemented!() }
    pub fn set_current_path(&self, p: impl Into<std::path::PathBuf>) { unimplemented!() }
    pub fn current_config_path(&self) -> std::path::PathBuf { unimplemented!() }
    pub fn rename_current_path(&self, old_full: &std::path::Path, new_full: &std::path::Path) -> bool { unimplemented!() }
    pub fn list_config_files(&self) -> Vec<String> { unimplemented!() } // current dir list_config_files_in
    pub fn read_active_config_state(&self) -> String { unimplemented!() } // active-config.txt basename -> existing full path string else ""
    pub fn write_active_config_state(&self, path: &std::path::Path) { unimplemented!() }
    pub fn program_settings_path(&self) -> std::path::PathBuf { unimplemented!() } // dir(current_path)/program-settings.txt
    pub fn read_program_setting(&self, key: &str) -> String { unimplemented!() }
    pub fn write_program_setting(&self, key: &str, value: &str) -> Result<(), std::io::Error> { unimplemented!() }
    pub fn set_config_warnings(&self, keys: Vec<String>) { unimplemented!() }
    pub fn get_config_warnings(&self) -> Vec<String> { unimplemented!() }
    pub fn set_config_load_error(&self, msg: &str) { unimplemented!() }
    pub fn config_load_error(&self) -> String { unimplemented!() }
}
```



## Historical config notes (non-binding — CLAUDE.md §1, docs/DESIGN.md, and crates/config/src win)

- `godecode` module provides `pub fn is_empty_str(s: &String) -> bool`, `pub fn is_false(b: &bool) -> bool`, and generic `pub fn null_default<'de, D, T>(d: D) -> Result<T, D::Error> where D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned + Default`. Every non-`Option` field on every struct above (except `presence`) MUST include `default, deserialize_with = "crate::godecode::null_default"` in its `#[serde(...)]` attribute, and structs also derive `Default`.
- `is_reserved_route_pattern(p)` exact: `p == "Fallback" || p == "fast_route"` (verified `internal/config/routes.go:7`). `has_catch_all_route(routes)`: any `route.pattern == "*"`.
- `parse_config` exact 7-step order is specified in `ARCHITECTURE.md` section "Config parse pipeline" (from verified `load.go` and c1's line-level trace). Match Go's exact error strings (run a golden check against `golden/config__parse_load_salvage.jsonl` which records exact `err` / `load_err` strings from Go `ParseConfig` and `LoadConfig`, exact `warns`/`load_warns` vectors, exact `c` / `load_c` JSON objects, and `salvage` JSON). Note: `c` JSON in golden comes from `json.Marshal(c)` where `Config` marshals `vars` omitted when empty (`omitempty`) and `routes` always present (`[]` or array — check Go `Config` tag `json:"routes"` without omitempty, so `Config` `Default` marshals `"routes":[]`... careful: in Go a `nil` `[]RouteRule` marshals to `"routes":null`, whereas `Vec<RouteRule>` serializes `[]`. Check `golden/config__parse_load_salvage.jsonl` for actual `"routes"` value on `{}` input: compare structurally with `serde_json::Value` treating `null` vs `[]` per Go — in your golden test, normalize or inspect actual golden values: if golden has `routes:null` on empty and `routes:[...]` otherwise, store/compare via `serde_json::to_value(&cfg)` with a custom serialization matching Go (`routes` as `Vec` vs nil: simpler is to verify `c` JSON fields equal after normalizing `routes` or compare field-by-field using `serde_json::Value` from `to_value(cfg)`; write a small normalizer in the golden test that checks exact fields and treats Go nil-slice `routes:null` vs Rust `vec![]` explicitly via comparing against the exact JSON `serde_json::to_value` with `Serialize` impl on `Config` if needed — inspect `golden/config__parse_load_salvage.jsonl` first and pick exact matching serialization!). Do NOT alter logic to pass tests by special-casing test inputs. Match Go's parse/serialization mechanics EXCEPT where a Go behavior or golden row conflicts with `CLAUDE.md` §1 or current `noMaxTokenCap` default semantics — in those cases current red-line code wins and golden `want` expectations are updated in place (never revert `src/`).
- Golden files at workspace root `golden/`:
  - `config__match_model.jsonl` (15,222 rows: `pattern`, `name`, `match`, `reserved` -> `match_model(pattern, name)` and `is_reserved_route_pattern(pattern)`).
  - `config__materialize_lazy.jsonl` (533 rows: `in_b64`, `want.{out_b64, err, semantic}` -> `materialize_lazy_apply(&bytes)`; on `Err(e)` assert `!want["err"].is_null()` / `want["err"] != ""` and also match error message text where recorded (`err` is exact string or `""`); when `Ok(out)` assert `err == ""` and compare `out` against `want["out_b64"]` byte-exact — Go's `MaterializeLazyApply` is deterministic byte-surgery).
  - `config__parse_load_salvage.jsonl` (533 rows: run `parse_config`, `load_config` with temp file written with exact input bytes inside a `TempDir`, and `salvage_config`; compare all fields `c`, `warns`, `err`, `load_c`, `load_warns`, `load_err`, `salvage` against `want` — `err`/`load_err` exact strings, `warns`/`load_warns` exact string arrays).
  - `config__effective.jsonl` (5 multi-part cases: `cls_modes`, `cls_off2low`, `allow_no_think`, `lazy_opt_false`, `lazy_opt_true`, `search_resolve`, `search_resolve_nil`, `per_rr`, `c2l`, `match_routes`, `has_catch_all` — compare every sub-item against `want`).
  - `config__key_notices.jsonl` (12 rows: `key`/`removed_en`/`notice_en` and `legacy_doc`/`rename`).
- Port all 42 top-level Go tests in `internal/config` (plus all their `go_subtests` in `tools/coverage/manifest.json` — 42 tests have many subtests; every one listed under `go_subtests` in `manifest.json` must be mapped in `subtest_map` in `tools/coverage/maps/config.json`) and write `tools/coverage/maps/config.json` covering all `internal/config::*` test entries and all `config-key::*` manifest entries (map each config key to Rust tests that exercise that key's load/validation/lazyApply/effective behavior — verify exact `serde` rename for every key so all 88 `config-key` ids pass the gate).
