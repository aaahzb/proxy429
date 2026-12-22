//! `p429-config`: faithful Rust port of Go `proxy429/internal/config`.
//!
//! Public API follows `docs/contracts/03-config.md`. Contract notes for downstream crates:
//!
//! - `parse_config` / `load_config` return `Result<(Config, Vec<String>), ConfigError>`. Error
//!   `Display` strings match Go `encoding/json` / `ParseConfig` messages verbatim.
//! - `parse_config` is hermetic: `$NAME` / `${NAME}` references expand ONLY against top-level `vars`
//!   (never host process environment variables), and no mutable static globals exist. Runtime
//!   state lives on per-instance [`ConfigState`].
//! - `serde::Deserialize` is implemented for all config structs with Go `encoding/json` semantics:
//!   keys matched in input order (exact tag first, else case-insensitive), later duplicate keys win,
//!   `null` on non-`Option` scalars is a no-op, `null` on slices/maps/`Option` clears them, and
//!   `Option<Struct>` objects merge into an already-present struct. Strict unknown-field checks for
//!   `lazyApply` and `lazyApply.enhance_search` run in `parse_config` (as in Go `decodeLazyApply`).
//! - `routes` and `retry_status_codes` are `Vec` fields and serialize as `[]` when empty (Go nil
//!   `[]RouteRule` / `[]int` marshal to `null` only when the key was absent from input; `Vec` cannot
//!   represent nil vs empty-slice, and `routes` is normalized to `vec![]` on null input).
//! - `effective_direct_search_settings` and `effective_fallback_search_settings` return `SearchRoute`
//!   by value (`SearchRoute::default()` corresponds to Go non-nil `&SearchRoute{}`).
//! - `ClassifierSource` has variants `None`/`Cc`/`Codex`/`Grok` (`0..3`). `CLASSIFIER_NONE`,
//!   `CLASSIFIER_CC`, `CLASSIFIER_CODEX`, `CLASSIFIER_GROK` are `i32` constants per `03-config.md`,
//!   and typed `ClassifierNone`, `ClassifierCC`, `ClassifierCodex`, `ClassifierGrok` constants are
//!   also provided for convenience.
//! - `CONFIG_EXAMPLE_BYTES` (alias `ConfigExampleBytes`) embeds `assets/config.example.json`
//!   (`crates/config/../../assets/config.example.json`), which is content-identical (line endings
//!   aside) to Go `internal/config/config.example.json`.

pub mod classifier;
pub mod effective;
pub mod godecode;
pub mod lazy_apply;
pub mod lazy_apply_preview;
pub mod load;
pub mod modelmatch;
pub mod routes;
pub mod salvage;
pub mod state;
pub mod types;

pub use classifier::{
    classifier_convert_off2low, classifier_thinking_mode_for, ClassifierSource, CLASSIFIER_CC,
    CLASSIFIER_CODEX, CLASSIFIER_GROK, CLASSIFIER_NONE,
};
#[allow(non_upper_case_globals)]
pub use classifier::{ClassifierCC, ClassifierCodex, ClassifierGrok, ClassifierNone};
pub use effective::{
    allow_no_think_block4_anthropic, effective_search_guard, resolve_search_behavior,
};
pub use lazy_apply::{
    apply_lazy_apply_connections, effective_convert_off2low, effective_direct_search_settings,
    effective_fallback_search_settings, effective_fallback_thinking, effective_route_no_search,
    effective_route_text_only, effective_route_thinking, lazy_apply_for,
};
pub use lazy_apply_preview::{
    materialize_lazy_apply, LAZY_APPLY_CLASSIFIER_KEYS, LAZY_APPLY_FAST_IMAGE_KEYS,
    LAZY_APPLY_ROUTE_KEYS, LAZY_APPLY_SEARCH_FALLBACK_KEYS,
};
pub use load::{
    config_key_notice_en, load_config, parse_config, removed_key_warning_en,
    rename_legacy_config_keys, validate_config_enums, ConfigError,
};
pub use modelmatch::{match_model, match_route_rule};
pub use routes::{has_catch_all_route, is_reserved_route_pattern};
pub use salvage::{salvage_config, DEFAULT_DEGRADED_LISTEN};
pub use state::{
    config_example_bytes, list_config_files_in, read_active_config_state_in, read_program_setting_in,
    resolve_config_path, resolve_config_path_in, write_active_config_state_in,
    write_program_setting_in, ConfigState, ACTIVE_CONFIG_STATE_FILE, CONFIG_EXAMPLE_BYTES,
    PROGRAM_SETTINGS_FILE,
};
#[allow(non_upper_case_globals)]
pub use state::{ConfigExampleBytes, ProgramSettingsFile};
pub use types::{
    ClassifierRoute, Config, ConfigPresence, ConfigPresenceInner, EnhanceSearchConfig, FastRoute,
    LazyApplyConfig, MultimodalRoute, RouteRule, SearchRoute,
};
