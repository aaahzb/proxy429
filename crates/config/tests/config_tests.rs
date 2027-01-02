//! Faithful Rust ports of all 42 Go tests in `proxy429/internal/config`, plus extra
//! unit, Go-semantics edge-case, and per-instance parallel-safety tests.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use p429_config::*;
use serde_json::{Map, Value};

fn must_parse_lazy(body: &str) -> Config {
    parse_config(body.as_bytes())
        .unwrap_or_else(|e| panic!("ParseConfig failed: {e}\nbody: {body}"))
        .0
}

// ============================================================================
// config_example_test.go
// ============================================================================

const CONFIG_TAGS: &[&str] = &[
    "listen",
    "upstream",
    "vars",
    "max_retries",
    "base_delay_s",
    "max_delay_s",
    "total_budget_s",
    "retry_status_codes",
    "respect_retry_after",
    "upstream_header_timeout_s",
    "ping_interval_s",
    "log_request_detail",
    "log_file",
    "recent_sample_window",
    "compactEffort",
    "fixGrokTitleToolsMiss",
    "lazyApply",
    "routes",
    "classifier_route",
    "fast_route",
    "multimodal_fallback",
    "search_fallback",
    "convertAlltoStream",
    "preferNativeProtocol",
    "responses_listen",
    "allowNoThinkBlock4Anthropic",
    "keepMidConversationDeveloper",
];

const ROUTE_TAGS: &[&str] = &[
    "pattern",
    "url",
    "api",
    "model",
    "text_only",
    "no_search",
    "enhance_search",
    "responseAPI_URL",
    "maxOutputToken",
    "thinking",
    "effort",
    "convertOff2Low",
    "claudeSearchThinking",
    "claudeSearchSummary",
    "noBullshitOnEmptyStandaloneSearch",
    "noLazyApply",
];

const ENHANCE_TAGS: &[&str] = &["summary_thinking", "summary_level"];

const CLASSIFIER_ROUTE_TAGS: &[&str] = &[
    "url",
    "api",
    "model",
    "classifier_thinking",
    "classifier_thinking_cc",
    "classifier_thinking_codex",
    "classifier_thinking_grok",
    "convertOff2Low",
    "responseAPI_URL",
    "maxOutputToken",
    "noLazyApply",
];

const FAST_IMAGE_TAGS: &[&str] = &[
    "url",
    "api",
    "model",
    "convertOff2Low",
    "responseAPI_URL",
    "maxOutputToken",
    "noLazyApply",
];

const SEARCH_ROUTE_TAGS: &[&str] = &[
    "url",
    "api",
    "model",
    "convertOff2Low",
    "thinking",
    "summary_mode",
    "summary_thinking",
    "summary_level",
    "claudeSearchThinking",
    "claudeSearchSummary",
    "noBullshitOnEmptyStandaloneSearch",
    "responseAPI_URL",
    "maxOutputToken",
    "noLazyApply",
];

const LAZY_APPLY_TAGS: &[&str] = &[
    "url",
    "api",
    "model",
    "text_only",
    "no_search",
    "thinking",
    "convertOff2Low",
    "enhance_search",
    "summary_mode",
    "summary_thinking",
    "summary_level",
    "claudeSearchThinking",
    "claudeSearchSummary",
    "noBullshitOnEmptyStandaloneSearch",
    "classifier_thinking",
    "classifier_thinking_cc",
    "classifier_thinking_codex",
    "classifier_thinking_grok",
    "responseAPI_URL",
    "maxOutputToken",
];

fn assert_keys_known(obj: &Map<String, Value>, allowed: &[&str], ctx: &str) {
    for k in obj.keys() {
        assert!(
            allowed.iter().any(|a| *a == k.as_str()),
            "DisallowUnknownFields: unknown field {k:?} in {ctx}"
        );
    }
}

fn assert_example_strictly_decodable(v: &Value) {
    let top = v.as_object().expect("template top object");
    assert_keys_known(top, CONFIG_TAGS, "Config");
    if let Some(Value::Object(la)) = top.get("lazyApply") {
        assert_keys_known(la, LAZY_APPLY_TAGS, "lazyApply");
        if let Some(Value::Object(es)) = la.get("enhance_search") {
            assert_keys_known(es, ENHANCE_TAGS, "lazyApply.enhance_search");
        }
    }
    if let Some(Value::Array(routes)) = top.get("routes") {
        for (i, r) in routes.iter().enumerate() {
            let ro = r
                .as_object()
                .unwrap_or_else(|| panic!("routes[{i}] object"));
            assert_keys_known(ro, ROUTE_TAGS, &format!("routes[{i}]"));
            if let Some(Value::Object(es)) = ro.get("enhance_search") {
                assert_keys_known(es, ENHANCE_TAGS, &format!("routes[{i}].enhance_search"));
            }
        }
    }
    if let Some(Value::Object(cr)) = top.get("classifier_route") {
        assert_keys_known(cr, CLASSIFIER_ROUTE_TAGS, "classifier_route");
    }
    if let Some(Value::Object(fr)) = top.get("fast_route") {
        assert_keys_known(fr, FAST_IMAGE_TAGS, "fast_route");
    }
    if let Some(Value::Object(mf)) = top.get("multimodal_fallback") {
        assert_keys_known(mf, FAST_IMAGE_TAGS, "multimodal_fallback");
    }
    if let Some(Value::Object(sf)) = top.get("search_fallback") {
        assert_keys_known(sf, SEARCH_ROUTE_TAGS, "search_fallback");
    }
}

#[test]
fn test_config_example_matches_struct() {
    let bytes = CONFIG_EXAMPLE_BYTES;
    let raw_val: Value = serde_json::from_slice(bytes).expect("template must be valid JSON");
    assert_example_strictly_decodable(&raw_val);

    // Also exercise parse_config (strict lazyApply + enums + defaults).
    let (parsed, _) = parse_config(bytes).expect("template must load through parse_config");
    assert!(parsed.listen == c_listen_check(bytes));

    let c: Config = serde_json::from_slice(bytes).expect("strict template decode");

    assert!(
        !c.listen.is_empty() && !c.upstream.is_empty(),
        "listen/upstream 不能为空"
    );
    assert!(!c.routes.is_empty(), "routes 演示条目不能为空");
    assert!(
        !c.retry_status_codes.is_empty(),
        "retry_status_codes 不能为空"
    );

    let valid_level = ["low", "mid", "high", "max"];
    let valid_effort = ["", "low", "mid", "high", "max"];
    for (i, r) in c.routes.iter().enumerate() {
        assert!(
            !r.pattern.is_empty() && !r.url.is_empty(),
            "routes[{i}] 缺 pattern/url"
        );
        if let Some(es) = &r.enhance_search {
            assert!(
                valid_level.contains(&es.summary_level.as_str()),
                "routes[{i}].enhance_search.summary_level={:?} 不是真实档位",
                es.summary_level
            );
        }
        assert!(
            valid_effort.contains(&r.effort.as_str()),
            "routes[{i}].effort={:?} 不是合法枚举",
            r.effort
        );
    }
    if let Some(sf) = &c.search_fallback {
        assert!(
            valid_level.contains(&sf.summary_level.as_str()),
            "search_fallback.summary_level={:?} 不是真实档位",
            sf.summary_level
        );
    }

    let valid_search_think = ["", "off", "low", "mid", "high", "max"];
    let valid_search_summary = ["", "noForce", "forceLow", "forceMid", "forceHigh"];
    if let Some(sf) = &c.search_fallback {
        assert!(valid_search_think.contains(&sf.claude_search_thinking.as_str()));
        assert!(valid_search_summary.contains(&sf.claude_search_summary.as_str()));
    }
    for (i, r) in c.routes.iter().enumerate() {
        assert!(
            valid_search_think.contains(&r.claude_search_thinking.as_str()),
            "routes[{i}].claudeSearchThinking={:?}",
            r.claude_search_thinking
        );
        assert!(
            valid_search_summary.contains(&r.claude_search_summary.as_str()),
            "routes[{i}].claudeSearchSummary={:?}",
            r.claude_search_summary
        );
    }

    if let Some(la) = &c.lazy_apply {
        assert!(valid_search_think.contains(&la.claude_search_thinking.as_str()));
        if !la.claude_search_summary.is_empty() {
            assert!(valid_search_summary.contains(&la.claude_search_summary.as_str()));
        }
    }

    let raw_map = raw_val.as_object().unwrap();
    assert!(
        !raw_map.contains_key("search_debug_dir"),
        "search_debug_dir must not appear in template"
    );
}

fn c_listen_check(bytes: &[u8]) -> String {
    serde_json::from_slice::<Config>(bytes).unwrap().listen
}

#[test]
fn test_config_covers_all_struct_fields() {
    let raw_val: Value = serde_json::from_slice(CONFIG_EXAMPLE_BYTES).expect("template JSON");
    let raw = raw_val.as_object().expect("template object");
    for &name in CONFIG_TAGS {
        assert!(raw.contains_key(name), "模板缺字段演示: {name}");
    }
}

// ============================================================================
// json_schema_test.go
// ============================================================================

#[test]
fn test_config_json_schema_stable() {
    let presence = ConfigPresence::Keys(BTreeSet::from(["text_only".to_string()]));
    let mut la = LazyApplyConfig::default();
    la.presence = presence.clone();
    let mut rr = RouteRule::default();
    rr.presence = presence.clone();
    let mut cr = ClassifierRoute::default();
    cr.presence = presence.clone();
    let mut fr = FastRoute::default();
    fr.presence = presence.clone();
    let mut mf = MultimodalRoute::default();
    mf.presence = presence.clone();
    let mut sf = SearchRoute::default();
    sf.presence = presence;

    let c = Config {
        allow_no_think_block4_anthropic: Some(false),
        lazy_apply: Some(la),
        routes: vec![rr],
        classifier_route: Some(cr),
        fast_route: Some(fr),
        multimodal_fallback: Some(mf),
        search_fallback: Some(sf),
        ..Config::default()
    };
    let out = serde_json::to_string(&c).expect("serialize Config");
    assert!(!out.contains("Presence"), "presence metadata leaked: {out}");
    assert!(
        !out.contains("presence"),
        "lowercase presence leaked: {out}"
    );
    assert!(
        out.contains(r#""allowNoThinkBlock4Anthropic":false"#),
        "allowNoThinkBlock4Anthropic key changed: {out}"
    );
}

#[test]
fn test_lazy_apply_rejects_presence_metadata() {
    let err = parse_config(br#"{"upstream":"http://u","lazyApply":{"Presence":{}}}"#).unwrap_err();
    assert!(
        err.to_string().contains(r#"unknown field "Presence""#),
        "got: {err}"
    );
    assert_eq!(
        err.to_string(),
        r#"lazyApply: json: unknown field "Presence""#
    );
}

// ============================================================================
// lazy_apply_connections_test.go
// ============================================================================

#[test]
fn test_lazy_apply_connection_defaults() {
    let c = must_parse_lazy(
        r#"{
		"upstream": "http://u",
		"lazyApply": {"url": "http://d", "api": "sk-d", "model": "m-d"},
		"routes": [
			{"pattern": "a"},
			{"pattern": "b", "url": "http://b", "api": "", "model": ""},
			{"pattern": "c", "noLazyApply": true}
		],
		"classifier_route": {},
		"fast_route": {},
		"multimodal_fallback": {},
		"search_fallback": {}
	}"#,
    );
    let want_urls = ["http://d", "http://b", ""];
    for (i, want) in want_urls.iter().enumerate() {
        assert_eq!(c.routes[i].url, *want, "route {i} url");
    }
    assert_eq!(c.routes[0].api, "sk-d");
    assert_eq!(c.routes[0].model, "m-d");
    assert_eq!(c.routes[1].api, "");
    assert_eq!(c.routes[1].model, "");
    assert_eq!(c.routes[2].api, "");
    assert_eq!(c.routes[2].model, "");

    let (cr_u, cr_a, cr_m) = {
        let x = c.classifier_route.as_ref().unwrap();
        (&x.url, &x.api, &x.model)
    };
    assert_eq!(
        (cr_u.as_str(), cr_a.as_str(), cr_m.as_str()),
        ("http://d", "sk-d", "m-d")
    );
    let (fr_u, fr_a, fr_m) = {
        let x = c.fast_route.as_ref().unwrap();
        (&x.url, &x.api, &x.model)
    };
    assert_eq!(
        (fr_u.as_str(), fr_a.as_str(), fr_m.as_str()),
        ("http://d", "sk-d", "m-d")
    );
    let (mf_u, mf_a, mf_m) = {
        let x = c.multimodal_fallback.as_ref().unwrap();
        (&x.url, &x.api, &x.model)
    };
    assert_eq!(
        (mf_u.as_str(), mf_a.as_str(), mf_m.as_str()),
        ("http://d", "sk-d", "m-d")
    );
    let (sf_u, sf_a, sf_m) = {
        let x = c.search_fallback.as_ref().unwrap();
        (&x.url, &x.api, &x.model)
    };
    assert_eq!(
        (sf_u.as_str(), sf_a.as_str(), sf_m.as_str()),
        ("http://d", "sk-d", "m-d")
    );
}

#[test]
fn test_lazy_apply_connection_pattern_array() {
    let c = must_parse_lazy(
        r#"{"upstream":"http://u",
		"lazyApply":{"url":"http://d","api":"sk-d","model":"m-d"},
		"routes":[{"pattern":["*fable*","*opus*"],"effort":"max"}]}"#,
    );
    assert_eq!(c.routes.len(), 2);
    for rr in &c.routes {
        assert_eq!(rr.url, "http://d");
        assert_eq!(rr.api, "sk-d");
        assert_eq!(rr.model, "m-d");
        assert_eq!(rr.effort, "max");
    }
}

#[test]
fn test_lazy_apply_connection_go_literal() {
    let mut c = Config {
        lazy_apply: Some(LazyApplyConfig {
            url: "http://d".into(),
            api: "sk-d".into(),
            model: "m-d".into(),
            ..LazyApplyConfig::default()
        }),
        routes: vec![
            RouteRule {
                pattern: "a".into(),
                ..RouteRule::default()
            },
            RouteRule {
                pattern: "b".into(),
                url: "http://b".into(),
                ..RouteRule::default()
            },
        ],
        fast_route: Some(FastRoute::default()),
        ..Config::default()
    };
    apply_lazy_apply_connections(&mut c);
    assert_eq!(
        (&c.routes[0].url, &c.routes[0].api, &c.routes[0].model),
        (
            &"http://d".to_string(),
            &"sk-d".to_string(),
            &"m-d".to_string()
        )
    );
    assert_eq!(
        (&c.routes[1].url, &c.routes[1].api, &c.routes[1].model),
        (
            &"http://b".to_string(),
            &"sk-d".to_string(),
            &"m-d".to_string()
        )
    );
    assert_eq!(c.fast_route.as_ref().unwrap().url, "http://d");
}

#[test]
fn test_lazy_apply_connection_case_variant_keys() {
    let c = must_parse_lazy(
        r#"{
		"upstream": "http://u",
		"LazyApply": {"URL": "http://d", "Api": "sk-d", "Model": "m-d"},
		"Routes": [
			{"pattern": "a", "URL": "http://own", "Api": "", "MODEL": ""},
			{"pattern": "b"},
			{"pattern": ["c1", "c2"], "NoLazyApply": true}
		],
		"Fast_Route": {"Url": "http://f"}
	}"#,
    );
    assert_eq!(c.routes.len(), 4);
    assert_eq!(c.routes[0].url, "http://own");
    assert_eq!(c.routes[0].api, "");
    assert_eq!(c.routes[0].model, "");
    assert_eq!(c.routes[1].url, "http://d");
    assert_eq!(c.routes[1].api, "sk-d");
    assert_eq!(c.routes[1].model, "m-d");
    for (i, pattern) in ["c1", "c2"].iter().enumerate() {
        let rr = &c.routes[2 + i];
        assert_eq!(&rr.pattern, pattern);
        assert_eq!(rr.url, "");
        assert_eq!(rr.api, "");
        assert_eq!(rr.model, "");
    }
    let fr = c.fast_route.as_ref().unwrap();
    assert_eq!(fr.url, "http://f");
    assert_eq!(fr.api, "sk-d");
    assert_eq!(fr.model, "m-d");
}

#[test]
fn test_lazy_apply_connection_no_defaults() {
    for body in [
        r#"{"upstream":"http://u","routes":[{"pattern":"a","url":"http://a"}]}"#,
        r#"{"upstream":"http://u","lazyApply":{"text_only":true},"routes":[{"pattern":"a","url":"http://a"}]}"#,
    ] {
        let c = must_parse_lazy(body);
        assert_eq!(c.routes[0].url, "http://a", "{body}");
        assert_eq!(c.routes[0].api, "");
        assert_eq!(c.routes[0].model, "");
    }
}

// ============================================================================
// legacy_keys_test.go
// ============================================================================

#[test]
fn test_legacy_guard_key_still_loads() {
    let body = r#"{
		"upstream": "http://u",
		"lazyApply": {"noBullshitOnEmptyClaudeSearch": true},
		"routes": [{"pattern": "claude-opus*", "url": "http://a", "noBullshitOnEmptyClaudeSearch": true}],
		"search_fallback": {"url": "http://s", "noBullshitOnEmptyClaudeSearch": true}
	}"#;
    let (c, warns) = parse_config(body.as_bytes()).expect("legacy key must load");
    assert_eq!(c.routes.len(), 1);
    assert!(c.search_fallback.is_some());
    let la = c.lazy_apply.as_ref().expect("lazyApply present");
    assert_eq!(la.no_bullshit_on_empty_standalone_search, Some(true));
    assert!(effective_search_guard(Some(&c), Some(&c.routes[0]), None));
    assert_eq!(
        c.search_fallback
            .as_ref()
            .unwrap()
            .no_bullshit_on_empty_standalone_search,
        Some(true)
    );
    assert_eq!(warns.len(), 3);
    for w in &warns {
        assert_eq!(w, "noBullshitOnEmptyClaudeSearch");
    }
    let msg = config_key_notice_en("noBullshitOnEmptyClaudeSearch");
    assert!(msg.contains("noBullshitOnEmptyStandaloneSearch"), "{msg}");
}

#[test]
fn test_legacy_guard_key_explicit_false() {
    let body = r#"{
		"upstream": "http://u",
		"routes": [{"pattern": "a", "url": "http://a", "noBullshitOnEmptyClaudeSearch": false}],
		"search_fallback": {"url": "http://s", "noBullshitOnEmptyClaudeSearch": true}
	}"#;
    let (c, _) = parse_config(body.as_bytes()).expect("load");
    assert!(!effective_search_guard(
        Some(&c),
        Some(&c.routes[0]),
        c.search_fallback.as_ref()
    ));
}

#[test]
fn test_legacy_and_current_key_together() {
    let body = r#"{
		"upstream": "http://u",
		"routes": [{"pattern": "a", "url": "http://a",
			"noBullshitOnEmptyClaudeSearch": true,
			"noBullshitOnEmptyStandaloneSearch": false}]
	}"#;
    let (c, _) = parse_config(body.as_bytes()).expect("load");
    assert!(!effective_search_guard(Some(&c), Some(&c.routes[0]), None));
}

#[test]
fn test_legacy_key_in_string_value_untouched() {
    let body = r#"{"upstream":"http://u","note":"noBullshitOnEmptyClaudeSearch":true}"#;
    assert!(parse_config(body.as_bytes()).is_err());
    let (out, renamed) = rename_legacy_config_keys(body.as_bytes());
    assert!(renamed.is_empty());
    assert_eq!(out, body.as_bytes());
}

// ============================================================================
// modelmatch_test.go
// ============================================================================

#[test]
fn test_match_model() {
    let cases = [
        ("gpt-5*", "gpt-5-codex", true),
        ("gpt-5*", "gpt-4o", false),
        ("*codex", "gpt-5-codex", true),
        ("*codex", "codex-mini", false),
        ("gpt-*-codex", "gpt-5-high-codex", true),
        ("gpt-*-codex", "gpt-5-high", false),
        ("gpt-5-codex", "gpt-5-codex", true),
        ("gpt-5-codex", "gpt-5-codex-mini", false),
        ("claude-opus*", "claude-opus-4-8", true),
        ("claude-opus*", "claude-sonnet-5", false),
        ("*opus", "claude-opus", true),
        ("*opus", "claude-sonnet", false),
        ("a*b*c", "axxxbyyyc", true),
        ("a*b*c", "abc", true),
        ("a*b*c", "ac", false),
        ("exact", "exact", true),
        ("exact", "exact2", false),
        ("*", "anything", true),
    ];
    for (pattern, name, want) in cases {
        assert_eq!(
            match_model(pattern, name),
            want,
            "match_model({pattern:?}, {name:?})"
        );
    }
}

#[test]
fn test_match_route_rule() {
    let c = Config {
        routes: vec![
            RouteRule {
                pattern: "Fallback".into(),
                url: "http://reserved".into(),
                ..RouteRule::default()
            },
            RouteRule {
                pattern: "pre*".into(),
                url: "http://pre".into(),
                ..RouteRule::default()
            },
            RouteRule {
                pattern: "*fable*".into(),
                url: "http://kimi".into(),
                ..RouteRule::default()
            },
        ],
        ..Config::default()
    };
    let cases = [
        ("prefix-model", "http://pre"),
        ("claude-fable-5", "http://kimi"),
        ("Fallback", ""),
        ("gpt-5", ""),
    ];
    for (model, want) in cases {
        let got = match_route_rule(&c, model)
            .map(|rr| rr.url.as_str())
            .unwrap_or("");
        assert_eq!(got, want, "match_route_rule({model:?})");
    }
}

// ============================================================================
// program_settings_test.go
// ============================================================================

#[test]
fn test_load_config_ui_lang_ignored() {
    for lang in ["zh", "en", "fr", ""] {
        let dir = tempfile::TempDir::new().unwrap();
        let body = format!(r#"{{"upstream":"http://x","ui_lang":"{lang}"}}"#);
        let p = dir.path().join("config.json");
        fs::write(&p, body.as_bytes()).unwrap();
        let (c, _) =
            load_config(&p).unwrap_or_else(|e| panic!("ui_lang={lang:?} should load: {e}"));
        assert_eq!(c.upstream, "http://x");
    }
}

#[test]
fn test_program_settings_round_trip() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, br#"{"upstream":"http://x"}"#).unwrap();
    let state = ConfigState::new();
    state.set_current_path(path);

    assert_eq!(state.read_program_setting("ui-lang"), "");
    state.write_program_setting("ui-lang", "zh").unwrap();
    assert_eq!(
        state.program_settings_path().file_name().unwrap(),
        "program-settings.txt"
    );

    let data = fs::read_to_string(state.program_settings_path()).unwrap();
    let text = format!("# 程序设置（与路由配置分离）\n{data}other=1\n");
    fs::write(state.program_settings_path(), text.as_bytes()).unwrap();

    state.write_program_setting("ui-lang", "en").unwrap();
    let want = "# 程序设置（与路由配置分离）\nui-lang=en\nother=1\n";
    let got = fs::read_to_string(state.program_settings_path()).unwrap();
    assert_eq!(got, want);

    state.write_program_setting("ui-lang", "").unwrap();
    let want = "# 程序设置（与路由配置分离）\nother=1\n";
    let got = fs::read_to_string(state.program_settings_path()).unwrap();
    assert_eq!(got, want);

    state.write_program_setting("no-such-key", "").unwrap();
    assert_eq!(state.read_program_setting("other"), "1");
}

// ============================================================================
// route_effort_test.go
// ============================================================================

#[test]
fn test_validate_route_effort_enum() {
    for ok in [
        "",
        "low",
        "mid",
        "high",
        "max",
        "medium",
        "off",
        "MAX",
        "abc",
        "ultra_custom",
    ] {
        let body = format!(
            r#"{{"upstream":"http://u","routes":[{{"pattern":"x","url":"http://r","effort":"{ok}"}}]}}"#
        );
        let (c, _) = parse_config(body.as_bytes())
            .unwrap_or_else(|e| panic!("effort={ok:?} must load verbatim, got {e}"));
        assert_eq!(c.routes[0].effort, ok, "effort must be preserved verbatim");
    }
    for non_str in [
        r#"{"upstream":"http://u","routes":[{"pattern":"x","url":"http://r","effort":123}]}"#,
        r#"{"upstream":"http://u","routes":[{"pattern":"x","url":"http://r","effort":true}]}"#,
    ] {
        assert!(parse_config(non_str.as_bytes()).is_err());
    }
}

#[test]
fn test_validate_compact_effort_enum() {
    for ok in [
        "",
        "low",
        "mid",
        "high",
        "max",
        "medium",
        "off",
        "MAX",
        "abc",
        "ultra_custom",
    ] {
        let body = format!(r#"{{"upstream":"http://u","compactEffort":"{ok}"}}"#);
        let (c, _) = parse_config(body.as_bytes())
            .unwrap_or_else(|e| panic!("compactEffort={ok:?} must load verbatim, got {e}"));
        assert_eq!(
            c.compact_effort, ok,
            "compactEffort must be preserved verbatim"
        );
    }
    for non_str in [r#"{"compactEffort":123}"#, r#"{"compactEffort":["low"]}"#] {
        assert!(parse_config(non_str.as_bytes()).is_err());
    }
}

// ============================================================================
// salvage_test.go
// ============================================================================

#[test]
fn test_salvage_config_keeps_the_console_reachable() {
    let broken = br#"{
		"listen": "127.0.0.1:19190",
		"responses_listen": "127.0.0.1:19191",
		"log_file": "proxy.log",
		"upstream": "http://should-not-be-used.example.com",
		"lazyApply": {"totallyUnknownKey": 1}
	}"#;
    assert!(
        parse_config(broken).is_err(),
        "fixture must be rejected by strict loader"
    );

    let c = salvage_config(broken);
    assert_eq!(c.listen, "127.0.0.1:19190");
    assert_eq!(c.responses_listen, "127.0.0.1:19191");
    assert_eq!(c.log_file, "proxy.log");
    assert_eq!(c.upstream, "");
    assert!(c.routes.is_empty());
    assert!(c.upstream_header_timeout_s > 0.0);
    assert!(c.ping_interval_s > 0.0);
    assert!(c.recent_sample_window > 0);
}

#[test]
fn test_salvage_config_falls_back_to_a_template_address() {
    let cases: Vec<(&str, &[u8])> = vec![
        ("nil", b""),
        ("not json", b"{{{ not json"),
        ("wrong type", br#"{"listen": 42}"#),
        ("blank listen", br#"{"listen": "   "}"#),
    ];
    for (name, data) in cases {
        let c = salvage_config(data);
        assert_eq!(c.listen, DEFAULT_DEGRADED_LISTEN, "{name}: listen");
    }
}

#[test]
fn test_config_load_error_round_trip() {
    let state = ConfigState::new();
    state.set_config_load_error("boom");
    assert_eq!(state.config_load_error(), "boom");
    state.set_config_load_error("");
    assert_eq!(state.config_load_error(), "");
}

// ============================================================================
// lazy_apply_test.go
// ============================================================================

fn strict_sub_all_supported_fields() {
    let c = must_parse_lazy(
        r#"{"upstream":"http://u","lazyApply":{
			"text_only":true,"no_search":true,"thinking":"adaptive","convertOff2Low":"translate",
			"enhance_search":{"summary_thinking":true,"summary_level":"high"},
			"summary_mode":true,"summary_thinking":true,"summary_level":"max",
			"claudeSearchThinking":"max","claudeSearchSummary":"forceMid",
			"noBullshitOnEmptyStandaloneSearch":true,
			"classifier_thinking":"off","classifier_thinking_cc":"low","classifier_thinking_codex":"off","classifier_thinking_grok":"low"}}"#,
    );
    let la = c.lazy_apply.as_ref().expect("LazyApply is Some");
    assert!(
        la.text_only
            && la.no_search
            && la.thinking == "adaptive"
            && la.convert_off2low == "translate"
    );
    let es = la.enhance_search.as_ref().expect("enhance_search Some");
    assert!(es.summary_thinking && es.summary_level == "high");
    assert!(la.summary_mode && la.summary_thinking && la.summary_level == "max");
    assert!(la.claude_search_thinking == "max" && la.claude_search_summary == "forceMid");
    assert_eq!(la.no_bullshit_on_empty_standalone_search, Some(true));
    assert!(
        la.classifier_thinking == "off"
            && la.classifier_thinking_cc == "low"
            && la.classifier_thinking_codex == "off"
            && la.classifier_thinking_grok == "low"
    );
}

fn strict_sub_connection_fields_accepted() {
    let c = must_parse_lazy(
        r#"{"upstream":"http://u","lazyApply":{"url":"http://d","api":"sk-d","model":"m-d"}}"#,
    );
    let la = c.lazy_apply.as_ref().expect("connection defaults Some");
    assert_eq!(
        (&la.url, &la.api, &la.model),
        (
            &"http://d".to_string(),
            &"sk-d".to_string(),
            &"m-d".to_string()
        )
    );
}

fn strict_sub_unsupported_connection_and_unknown_fields_rejected() {
    for key in ["pattern", "url_response_api", "bogus"] {
        let body = format!(r#"{{"upstream":"http://u","lazyApply":{{"{key}":"x"}}}}"#);
        let err = parse_config(body.as_bytes()).unwrap_err().to_string();
        assert!(err.contains("lazyApply"), "lazyApply.{key}: got {err}");
        assert_eq!(err, format!(r#"lazyApply: json: unknown field "{key}""#));
    }
}

fn strict_sub_nested_enhance_search_is_strict() {
    let body = r#"{"upstream":"http://u","lazyApply":{"enhance_search":{"bogus":1}}}"#;
    let err = parse_config(body.as_bytes()).unwrap_err().to_string();
    assert!(err.contains("lazyApply.enhance_search"), "got: {err}");
    assert_eq!(
        err,
        r#"lazyApply.enhance_search: json: unknown field "bogus""#
    );
}

fn strict_sub_enums_validated() {
    let cases = [
        ("thinking", "turbo"),
        ("convertOff2Low", "always"),
        ("claudeSearchThinking", "huge"),
        ("claudeSearchSummary", "forceUltra"),
        ("classifier_thinking", "mid"),
        ("classifier_thinking_cc", "high"),
        ("classifier_thinking_codex", "none"),
        ("classifier_thinking_grok", "medium"),
        ("summary_level", "ultra"),
    ];
    for (key, value) in cases {
        let body = format!(r#"{{"upstream":"http://u","lazyApply":{{"{key}":"{value}"}}}}"#);
        let err = parse_config(body.as_bytes()).unwrap_err().to_string();
        assert!(
            err.contains("lazyApply"),
            "lazyApply.{key}={value:?}: got {err}"
        );
    }
    let body =
        r#"{"upstream":"http://u","lazyApply":{"enhance_search":{"summary_level":"ultra"}}}"#;
    let err = parse_config(body.as_bytes()).unwrap_err().to_string();
    assert!(
        err.contains("lazyApply.enhance_search"),
        "nested summary_level: got {err}"
    );
}

fn strict_sub_inherit_accepted_on_every_classifier_key() {
    for key in [
        "classifier_thinking",
        "classifier_thinking_cc",
        "classifier_thinking_codex",
        "classifier_thinking_grok",
    ] {
        let body = format!(r#"{{"upstream":"http://u","lazyApply":{{"{key}":"inherit"}}}}"#);
        assert!(
            parse_config(body.as_bytes()).is_ok(),
            "lazyApply.{key}=inherit"
        );
    }
    for key in [
        "classifier_thinking",
        "classifier_thinking_cc",
        "classifier_thinking_codex",
        "classifier_thinking_grok",
    ] {
        let body = format!(
            r#"{{"upstream":"http://u","classifier_route":{{"url":"http://c","{key}":"inherit"}}}}"#
        );
        assert!(
            parse_config(body.as_bytes()).is_ok(),
            "classifier_route.{key}=inherit"
        );
    }
}

fn strict_sub_null_and_absent_mean_no_defaults() {
    for body in [
        r#"{"upstream":"http://u"}"#,
        r#"{"upstream":"http://u","lazyApply":null}"#,
    ] {
        assert!(must_parse_lazy(body).lazy_apply.is_none(), "{body}");
    }
}

#[test]
fn test_lazy_apply_strict_decode_and_validation() {
    strict_sub_all_supported_fields();
    strict_sub_connection_fields_accepted();
    strict_sub_unsupported_connection_and_unknown_fields_rejected();
    strict_sub_nested_enhance_search_is_strict();
    strict_sub_enums_validated();
    strict_sub_inherit_accepted_on_every_classifier_key();
    strict_sub_null_and_absent_mean_no_defaults();
}

#[test]
fn test_lazy_apply_strict_all_supported_fields() {
    strict_sub_all_supported_fields();
}
#[test]
fn test_lazy_apply_strict_connection_fields_accepted() {
    strict_sub_connection_fields_accepted();
}
#[test]
fn test_lazy_apply_strict_unsupported_connection_and_unknown_fields_rejected() {
    strict_sub_unsupported_connection_and_unknown_fields_rejected();
}
#[test]
fn test_lazy_apply_strict_nested_enhance_search_is_strict() {
    strict_sub_nested_enhance_search_is_strict();
}
#[test]
fn test_lazy_apply_strict_enums_validated() {
    strict_sub_enums_validated();
}
#[test]
fn test_lazy_apply_strict_inherit_accepted_on_every_classifier_key() {
    strict_sub_inherit_accepted_on_every_classifier_key();
}
#[test]
fn test_lazy_apply_strict_null_and_absent_mean_no_defaults() {
    strict_sub_null_and_absent_mean_no_defaults();
}

#[test]
fn test_lazy_apply_presence() {
    let c = must_parse_lazy(
        r#"{"upstream":"http://u","lazyApply":{"text_only":false,"noBullshitOnEmptyStandaloneSearch":null}}"#,
    );
    let la = c.lazy_apply.as_ref().expect("LazyApply is Some");
    assert!(la.presence.written("text_only", false));
    assert!(!la.presence.written("no_search", false));
    assert!(la
        .presence
        .written("noBullshitOnEmptyStandaloneSearch", false));
    assert_eq!(la.no_bullshit_on_empty_standalone_search, None);

    let c = must_parse_lazy(
        r#"{"upstream":"http://u","routes":[{"pattern":"a","url":"http://a","text_only":false}]}"#,
    );
    assert!(c.routes[0].presence.written("text_only", false));
    assert!(!c.routes[0].presence.written("no_search", false));
}

#[test]
fn test_lazy_apply_effective_route_fields() {
    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"text_only":true,"no_search":true,"thinking":"adaptive","convertOff2Low":"translate"},
		"routes":[
			{"pattern":"a","url":"http://a"},
			{"pattern":"b","url":"http://b","noLazyApply":true},
			{"pattern":"c","url":"http://c","text_only":false,"no_search":false,"thinking":"budget","convertOff2Low":"all"},
			{"pattern":"d","url":"http://d","noLazyApply":true,"text_only":true,"no_search":true,"thinking":"adaptive","convertOff2Low":"all"}
		],
		"fast_route":{"url":"http://f"},
		"multimodal_fallback":{"url":"http://m","noLazyApply":true},
		"search_fallback":{"url":"http://s"}
	}"#,
    );
    let r = &c.routes;
    assert!(effective_route_text_only(Some(&c), Some(&r[0])));
    assert!(effective_route_no_search(Some(&c), Some(&r[0])));
    assert!(!effective_route_text_only(Some(&c), Some(&r[1])));
    assert!(!effective_route_no_search(Some(&c), Some(&r[1])));
    assert!(!effective_route_text_only(Some(&c), Some(&r[2])));
    assert!(!effective_route_no_search(Some(&c), Some(&r[2])));
    assert!(effective_route_text_only(Some(&c), Some(&r[3])));
    assert!(effective_route_no_search(Some(&c), Some(&r[3])));

    assert_eq!(effective_route_thinking(Some(&c), Some(&r[0])), "adaptive");
    assert_eq!(effective_route_thinking(Some(&c), Some(&r[1])), "");
    assert_eq!(effective_route_thinking(Some(&c), Some(&r[2])), "budget");
    assert_eq!(effective_route_thinking(Some(&c), Some(&r[3])), "adaptive");

    let conv = |local: &str, written: bool, opt_out: bool| {
        effective_convert_off2low(Some(&c), local, written, opt_out)
    };
    assert_eq!(
        conv(
            &r[0].convert_off2low,
            r[0].presence
                .written("convertOff2Low", !r[0].convert_off2low.is_empty()),
            r[0].no_lazy_apply
        ),
        "translate"
    );
    assert_eq!(
        conv(
            &r[1].convert_off2low,
            r[1].presence
                .written("convertOff2Low", !r[1].convert_off2low.is_empty()),
            r[1].no_lazy_apply
        ),
        ""
    );
    assert_eq!(
        conv(
            &r[2].convert_off2low,
            r[2].presence
                .written("convertOff2Low", !r[2].convert_off2low.is_empty()),
            r[2].no_lazy_apply
        ),
        "all"
    );
    let fr = c.fast_route.as_ref().unwrap();
    assert_eq!(
        conv(
            &fr.convert_off2low,
            fr.presence
                .written("convertOff2Low", !fr.convert_off2low.is_empty()),
            fr.no_lazy_apply
        ),
        "translate"
    );
    let mf = c.multimodal_fallback.as_ref().unwrap();
    assert_eq!(
        conv(
            &mf.convert_off2low,
            mf.presence
                .written("convertOff2Low", !mf.convert_off2low.is_empty()),
            mf.no_lazy_apply
        ),
        ""
    );
    let sf = c.search_fallback.as_ref().unwrap();
    assert_eq!(
        conv(
            &sf.convert_off2low,
            sf.presence
                .written("convertOff2Low", !sf.convert_off2low.is_empty()),
            sf.no_lazy_apply
        ),
        "translate"
    );

    let lit = Config {
        lazy_apply: Some(LazyApplyConfig {
            text_only: true,
            thinking: "adaptive".into(),
            convert_off2low: "translate".into(),
            ..LazyApplyConfig::default()
        }),
        routes: vec![
            RouteRule {
                pattern: "x".into(),
                url: "http://x".into(),
                ..RouteRule::default()
            },
            RouteRule {
                pattern: "y".into(),
                url: "http://y".into(),
                text_only: true,
                ..RouteRule::default()
            },
        ],
        ..Config::default()
    };
    assert!(effective_route_text_only(Some(&lit), Some(&lit.routes[0])));
    assert!(!effective_route_no_search(Some(&lit), Some(&lit.routes[0])));
    assert_eq!(
        effective_route_thinking(Some(&lit), Some(&lit.routes[0])),
        "adaptive"
    );
    assert!(effective_route_text_only(Some(&lit), Some(&lit.routes[1])));
}

#[test]
fn test_lazy_apply_effective_classifier() {
    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"classifier_thinking":"off","classifier_thinking_cc":"low","classifier_thinking_codex":"off","classifier_thinking_grok":"low"},
		"classifier_route":{"url":"http://c"}
	}"#,
    );
    assert_eq!(classifier_thinking_mode_for(Some(&c), ClassifierCC), "low");
    assert_eq!(
        classifier_thinking_mode_for(Some(&c), ClassifierCodex),
        "off"
    );
    assert_eq!(
        classifier_thinking_mode_for(Some(&c), ClassifierGrok),
        "low"
    );

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"classifier_thinking":"off","classifier_thinking_cc":"low"},
		"classifier_route":{"url":"http://c","classifier_thinking":"","classifier_thinking_cc":""}
	}"#,
    );
    assert_eq!(classifier_thinking_mode_for(Some(&c), ClassifierCC), "");
    assert_eq!(classifier_thinking_mode_for(Some(&c), ClassifierCodex), "");

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"classifier_thinking":"off","classifier_thinking_cc":"low","classifier_thinking_codex":"off","classifier_thinking_grok":"low"},
		"classifier_route":{"url":"http://c","noLazyApply":true}
	}"#,
    );
    for kind in [
        ClassifierSource::Cc,
        ClassifierSource::Codex,
        ClassifierSource::Grok,
    ] {
        assert_eq!(classifier_thinking_mode_for(Some(&c), kind), "");
    }

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"classifier_thinking_cc":"low"},
		"classifier_route":{"url":"http://c","classifier_thinking":"off"}
	}"#,
    );
    assert_eq!(classifier_thinking_mode_for(Some(&c), ClassifierCC), "low");

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"classifier_route":{"url":"http://c","classifier_thinking":"off","classifier_thinking_grok":"low"}
	}"#,
    );
    assert_eq!(
        classifier_thinking_mode_for(Some(&c), ClassifierGrok),
        "low"
    );
    assert_eq!(
        classifier_thinking_mode_for(Some(&c), ClassifierCodex),
        "off"
    );

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"classifier_route":{"url":"http://c","classifier_thinking":"off","classifier_thinking_grok":"inherit"}
	}"#,
    );
    assert_eq!(
        classifier_thinking_mode_for(Some(&c), ClassifierGrok),
        "inherit"
    );
    assert_eq!(classifier_thinking_mode_for(Some(&c), ClassifierCC), "off");

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"classifier_route":{"url":"http://c","classifier_thinking":"inherit"}
	}"#,
    );
    for kind in [
        ClassifierSource::Cc,
        ClassifierSource::Codex,
        ClassifierSource::Grok,
    ] {
        assert_eq!(classifier_thinking_mode_for(Some(&c), kind), "inherit");
    }
}

#[test]
fn test_classifier_convert_off2_low() {
    let c = must_parse_lazy(
        r#"{"upstream":"http://u",
		"routes":[{"pattern":"*","url":"http://r","convertOff2Low":"all"}],
		"classifier_route":{"url":"http://c"}}"#,
    );
    assert_eq!(
        classifier_convert_off2low(Some(&c), Some(&c.routes[0])),
        "all"
    );
    assert_eq!(classifier_convert_off2low(Some(&c), None), "");

    let c = must_parse_lazy(
        r#"{"upstream":"http://u","lazyApply":{"convertOff2Low":"all"},
		"routes":[{"pattern":"*","url":"http://r"}],"classifier_route":{"url":"http://c"}}"#,
    );
    assert_eq!(
        classifier_convert_off2low(Some(&c), Some(&c.routes[0])),
        "all"
    );

    let c = must_parse_lazy(
        r#"{"upstream":"http://u","lazyApply":{"convertOff2Low":"all"},
		"routes":[{"pattern":"*","url":"http://r","convertOff2Low":"all"}],
		"classifier_route":{"url":"http://c","convertOff2Low":"off"}}"#,
    );
    let cr = c.classifier_route.as_ref().unwrap();
    assert_eq!(cr.convert_off2low, "");
    assert!(cr.presence.written("convertOff2Low", false));
    assert_eq!(classifier_convert_off2low(Some(&c), Some(&c.routes[0])), "");

    let c = must_parse_lazy(
        r#"{"upstream":"http://u","lazyApply":{"convertOff2Low":"translate"},
		"routes":[{"pattern":"*","url":"http://r"}],"classifier_route":{"url":"http://c","convertOff2Low":"all"}}"#,
    );
    assert_eq!(
        classifier_convert_off2low(Some(&c), Some(&c.routes[0])),
        "all"
    );

    let c = must_parse_lazy(
        r#"{"upstream":"http://u","lazyApply":{"convertOff2Low":"all"},
		"routes":[{"pattern":"*","url":"http://r","convertOff2Low":"all"}],"classifier_route":{"url":"http://c","convertOff2Low":""}}"#,
    );
    assert_eq!(classifier_convert_off2low(Some(&c), Some(&c.routes[0])), "");

    let c = must_parse_lazy(
        r#"{"upstream":"http://u","lazyApply":{"convertOff2Low":"all"},
		"routes":[{"pattern":"*","url":"http://r","convertOff2Low":"all"}],
		"classifier_route":{"url":"http://c","noLazyApply":true}}"#,
    );
    assert_eq!(
        classifier_convert_off2low(Some(&c), Some(&c.routes[0])),
        "all"
    );

    let lit = Config {
        classifier_route: Some(ClassifierRoute {
            convert_off2low: "off".into(),
            ..ClassifierRoute::default()
        }),
        lazy_apply: Some(LazyApplyConfig {
            convert_off2low: "all".into(),
            ..LazyApplyConfig::default()
        }),
        ..Config::default()
    };
    assert_eq!(classifier_convert_off2low(Some(&lit), None), "");
    assert_eq!(classifier_convert_off2low(None, None), "");

    for v in ["off", "translate", "all", ""] {
        let body = format!(
            r#"{{"upstream":"http://u","classifier_route":{{"url":"http://c","convertOff2Low":"{v}"}}}}"#
        );
        assert!(
            parse_config(body.as_bytes()).is_ok(),
            "classifier_route.convertOff2Low={v:?}"
        );
    }
    for v in ["always", "true", "none"] {
        let body = format!(
            r#"{{"upstream":"http://u","classifier_route":{{"url":"http://c","convertOff2Low":"{v}"}}}}"#
        );
        let err = parse_config(body.as_bytes()).unwrap_err().to_string();
        assert!(err.contains("classifier_route"), "got: {err}");
    }
}

#[test]
fn test_lazy_apply_effective_direct_search() {
    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh",
			"enhance_search":{"summary_thinking":true,"summary_level":"high"}},
		"routes":[{"pattern":"a","url":"http://a"}]
	}"#,
    );
    let eff = effective_direct_search_settings(Some(&c), Some(&c.routes[0]));
    let (inject, think) = resolve_search_behavior(Some(&eff));
    assert_eq!((inject.as_str(), think.as_str()), ("high", "max"));

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh"},
		"routes":[{"pattern":"a","url":"http://a","claudeSearchThinking":"off","claudeSearchSummary":"noForce"}]
	}"#,
    );
    let eff = effective_direct_search_settings(Some(&c), Some(&c.routes[0]));
    let (inject, think) = resolve_search_behavior(Some(&eff));
    assert_eq!((inject.as_str(), think.as_str()), ("", "off"));

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"enhance_search":{"summary_thinking":true,"summary_level":"high"}},
		"routes":[{"pattern":"a","url":"http://a","enhance_search":null}]
	}"#,
    );
    let eff = effective_direct_search_settings(Some(&c), Some(&c.routes[0]));
    let (inject, think) = resolve_search_behavior(Some(&eff));
    assert_eq!((inject.as_str(), think.as_str()), ("", ""));

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","enhance_search":{"summary_thinking":true,"summary_level":"high"}},
		"routes":[{"pattern":"a","url":"http://a","enhance_search":{}}]
	}"#,
    );
    let eff = effective_direct_search_settings(Some(&c), Some(&c.routes[0]));
    let (inject, think) = resolve_search_behavior(Some(&eff));
    assert_eq!((inject.as_str(), think.as_str()), ("low", "max"));

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh","enhance_search":{"summary_level":"high"}},
		"routes":[{"pattern":"a","url":"http://a","noLazyApply":true}]
	}"#,
    );
    let eff = effective_direct_search_settings(Some(&c), Some(&c.routes[0]));
    let (inject, think) = resolve_search_behavior(Some(&eff));
    assert_eq!((inject.as_str(), think.as_str()), ("", ""));
}

#[test]
fn test_lazy_apply_effective_fallback_search() {
    let base = r#"{
		"upstream":"http://u",
		"lazyApply":{"convertOff2Low":"translate","summary_mode":true,"summary_thinking":true,
			"summary_level":"max","claudeSearchThinking":"max","claudeSearchSummary":"forceHigh",
			"noBullshitOnEmptyStandaloneSearch":true},
		"routes":[{"pattern":"a","url":"http://a","no_search":true}],
		"search_fallback":{"url":"http://s"}
	}"#;
    let c = must_parse_lazy(base);
    let eff = effective_fallback_search_settings(
        Some(&c),
        Some(&c.routes[0]),
        c.search_fallback.as_ref(),
    );
    let (inject, think) = resolve_search_behavior(Some(&eff));
    assert_eq!((inject.as_str(), think.as_str()), ("high", "max"));
    assert_eq!(eff.convert_off2low, "translate");
    assert!(effective_search_guard(
        Some(&c),
        Some(&c.routes[0]),
        c.search_fallback.as_ref()
    ));

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh"},
		"routes":[{"pattern":"a","url":"http://a","no_search":true}],
		"search_fallback":{"url":"http://s","claudeSearchThinking":"low","claudeSearchSummary":"forceLow"}
	}"#,
    );
    let eff = effective_fallback_search_settings(
        Some(&c),
        Some(&c.routes[0]),
        c.search_fallback.as_ref(),
    );
    let (inject, think) = resolve_search_behavior(Some(&eff));
    assert_eq!((inject.as_str(), think.as_str()), ("high", "max"));

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh"},
		"routes":[{"pattern":"a","url":"http://a","no_search":true,"claudeSearchThinking":"mid","claudeSearchSummary":"forceMid"}],
		"search_fallback":{"url":"http://s","claudeSearchThinking":"low","claudeSearchSummary":"forceLow"}
	}"#,
    );
    let eff = effective_fallback_search_settings(
        Some(&c),
        Some(&c.routes[0]),
        c.search_fallback.as_ref(),
    );
    let (inject, think) = resolve_search_behavior(Some(&eff));
    assert_eq!((inject.as_str(), think.as_str()), ("mid", "mid"));

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh"},
		"routes":[{"pattern":"a","url":"http://a","no_search":true,"noLazyApply":true}],
		"search_fallback":{"url":"http://s","claudeSearchThinking":"low","claudeSearchSummary":"forceLow"}
	}"#,
    );
    let eff = effective_fallback_search_settings(
        Some(&c),
        Some(&c.routes[0]),
        c.search_fallback.as_ref(),
    );
    let (inject, think) = resolve_search_behavior(Some(&eff));
    assert_eq!((inject.as_str(), think.as_str()), ("low", "low"));

    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh"},
		"routes":[{"pattern":"a","url":"http://a","no_search":true}],
		"search_fallback":{"url":"http://s","noLazyApply":true,"claudeSearchThinking":"low","claudeSearchSummary":"forceLow"}
	}"#,
    );
    let eff = effective_fallback_search_settings(
        Some(&c),
        Some(&c.routes[0]),
        c.search_fallback.as_ref(),
    );
    let (inject, think) = resolve_search_behavior(Some(&eff));
    assert_eq!((inject.as_str(), think.as_str()), ("high", "max"));

    let eff = effective_fallback_search_settings(Some(&c), Some(&c.routes[0]), None);
    assert_eq!(eff.claude_search_thinking, "");
}

fn guard_sub(body: &str, want: bool) {
    let c = must_parse_lazy(body);
    assert_eq!(
        effective_search_guard(Some(&c), Some(&c.routes[0]), c.search_fallback.as_ref()),
        want,
        "body={body}"
    );
}

fn guard_route_local_false_beats_all() {
    guard_sub(
        r#"{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a","noBullshitOnEmptyStandaloneSearch":false}],
			"search_fallback":{"url":"http://s","noBullshitOnEmptyStandaloneSearch":true}}"#,
        false,
    );
}
fn guard_route_lazy_beats_fallback_local_false() {
    guard_sub(
        r#"{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a"}],
			"search_fallback":{"url":"http://s","noBullshitOnEmptyStandaloneSearch":false}}"#,
        true,
    );
}
fn guard_route_no_lazy_apply_exposes_fallback_local_false() {
    guard_sub(
        r#"{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a","noLazyApply":true}],
			"search_fallback":{"url":"http://s","noBullshitOnEmptyStandaloneSearch":false}}"#,
        false,
    );
}
fn guard_fallback_local_true() {
    guard_sub(
        r#"{"upstream":"http://u",
			"routes":[{"pattern":"a","url":"http://a"}],
			"search_fallback":{"url":"http://s","noBullshitOnEmptyStandaloneSearch":true}}"#,
        true,
    );
}
fn guard_fallback_lazy_true() {
    guard_sub(
        r#"{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a"}],
			"search_fallback":{"url":"http://s"}}"#,
        true,
    );
}
fn guard_fallback_no_lazy_apply() {
    guard_sub(
        r#"{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a","noLazyApply":true}],
			"search_fallback":{"url":"http://s","noLazyApply":true}}"#,
        false,
    );
}
fn guard_route_explicit_null_beats_lazy() {
    guard_sub(
        r#"{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a","noBullshitOnEmptyStandaloneSearch":null}],
			"search_fallback":{"url":"http://s","noBullshitOnEmptyStandaloneSearch":true}}"#,
        false,
    );
}

#[test]
fn test_lazy_apply_effective_guard() {
    guard_route_local_false_beats_all();
    guard_route_lazy_beats_fallback_local_false();
    guard_route_no_lazy_apply_exposes_fallback_local_false();
    guard_fallback_local_true();
    guard_fallback_lazy_true();
    guard_fallback_no_lazy_apply();
    guard_route_explicit_null_beats_lazy();

    let c = must_parse_lazy(
        r#"{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
		"routes":[{"pattern":"a","url":"http://a"}]}"#,
    );
    assert!(effective_search_guard(Some(&c), Some(&c.routes[0]), None));
    assert!(!effective_search_guard(Some(&c), None, None));

    let c = must_parse_lazy(
        r#"{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
		"search_fallback":{"url":"http://s"}}"#,
    );
    assert!(effective_search_guard(
        Some(&c),
        None,
        c.search_fallback.as_ref()
    ));
}

#[test]
fn test_lazy_apply_guard_route_local_false_beats_all() {
    guard_route_local_false_beats_all();
}
#[test]
fn test_lazy_apply_guard_route_lazy_beats_fallback_local_false() {
    guard_route_lazy_beats_fallback_local_false();
}
#[test]
fn test_lazy_apply_guard_route_no_lazy_apply_exposes_fallback_local_false() {
    guard_route_no_lazy_apply_exposes_fallback_local_false();
}
#[test]
fn test_lazy_apply_guard_fallback_local_true() {
    guard_fallback_local_true();
}
#[test]
fn test_lazy_apply_guard_fallback_lazy_true() {
    guard_fallback_lazy_true();
}
#[test]
fn test_lazy_apply_guard_fallback_no_lazy_apply() {
    guard_fallback_no_lazy_apply();
}
#[test]
fn test_lazy_apply_guard_route_explicit_null_beats_lazy() {
    guard_route_explicit_null_beats_lazy();
}

#[test]
fn test_lazy_apply_pattern_array_and_vars() {
    let c = must_parse_lazy(
        r#"{
		"vars":{"TH":"adaptive","ST":"max"},
		"upstream":"http://u",
		"lazyApply":{"thinking":"$TH","claudeSearchThinking":"$ST","text_only":true},
		"routes":[{"pattern":["a*","b*"],"url":"http://x","text_only":false}]
	}"#,
    );
    let la = c.lazy_apply.as_ref().unwrap();
    assert_eq!(la.thinking, "adaptive");
    assert_eq!(la.claude_search_thinking, "max");
    assert_eq!(c.routes.len(), 2);
    for (i, rr) in c.routes.iter().enumerate() {
        assert_eq!(
            effective_route_thinking(Some(&c), Some(rr)),
            "adaptive",
            "route {i}"
        );
        let ds = effective_direct_search_settings(Some(&c), Some(rr));
        let (_, got) = resolve_search_behavior(Some(&ds));
        assert_eq!(got, "max", "route {i}");
        assert!(!effective_route_text_only(Some(&c), Some(rr)), "route {i}");
        assert!(rr.presence.written("text_only", false), "route {i}");
    }
}

#[test]
fn test_lazy_apply_go_literal_presence_fallback() {
    let c = Config {
        lazy_apply: Some(LazyApplyConfig {
            no_search: true,
            convert_off2low: "translate".into(),
            ..LazyApplyConfig::default()
        }),
        routes: vec![RouteRule {
            pattern: "a".into(),
            url: "http://a".into(),
            ..RouteRule::default()
        }],
        ..Config::default()
    };
    assert!(effective_route_no_search(Some(&c), Some(&c.routes[0])));
    let standalone = RouteRule {
        pattern: "b".into(),
        url: "http://b".into(),
        ..RouteRule::default()
    };
    assert!(effective_route_no_search(Some(&c), Some(&standalone)));
    assert_eq!(
        effective_convert_off2low(Some(&c), "", false, false),
        "translate"
    );
    assert_eq!(
        effective_convert_off2low(Some(&c), "all", true, false),
        "all"
    );
    assert_eq!(effective_convert_off2low(Some(&c), "", false, true), "");
}

#[test]
fn test_lazy_apply_effective_fallback_thinking() {
    let c = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"thinking":"adaptive"},
		"routes":[
			{"pattern":"a","url":"http://a","thinking":"budget"},
			{"pattern":"b","url":"http://b"}
		],
		"search_fallback":{"url":"http://s","thinking":"auto"}
	}"#,
    );
    assert_eq!(
        effective_fallback_thinking(Some(&c), c.search_fallback.as_ref()),
        "auto"
    );
    assert_eq!(
        effective_route_thinking(Some(&c), Some(&c.routes[0])),
        "budget"
    );

    let inherit = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"thinking":"budget"},
		"search_fallback":{"url":"http://s"}
	}"#,
    );
    assert_eq!(
        effective_fallback_thinking(Some(&inherit), inherit.search_fallback.as_ref()),
        "budget"
    );

    let opt_out = must_parse_lazy(
        r#"{
		"upstream":"http://u",
		"lazyApply":{"thinking":"budget"},
		"search_fallback":{"url":"http://s","noLazyApply":true}
	}"#,
    );
    assert_eq!(
        effective_fallback_thinking(Some(&opt_out), opt_out.search_fallback.as_ref()),
        ""
    );
    assert_eq!(effective_fallback_thinking(Some(&inherit), None), "");
}

// ============================================================================
// lazy_apply_preview_test.go
// ============================================================================

type ObjMap = Map<String, Value>;

fn lazy_preview_objects(out: &[u8]) -> (ObjMap, Vec<ObjMap>) {
    let top: Value = serde_json::from_slice(out)
        .unwrap_or_else(|e| panic!("preview is not JSON: {e}\n{}", String::from_utf8_lossy(out)));
    let top_obj = top.as_object().expect("top object").clone();
    let routes = match top_obj.get("routes") {
        Some(Value::Array(arr)) => arr.iter().map(|v| v.as_object().unwrap().clone()).collect(),
        Some(Value::Null) | None => Vec::new(),
        other => panic!("preview routes wrong type: {other:?}"),
    };
    (top_obj, routes)
}

fn lazy_preview_object<'a>(top: &'a ObjMap, key: &str) -> &'a ObjMap {
    top.get(key)
        .unwrap_or_else(|| panic!("preview missing {key:?}"))
        .as_object()
        .unwrap_or_else(|| panic!("preview {key:?} not object"))
}

fn behavior_inherited_keys(list: &[&str]) -> Vec<String> {
    list.iter()
        .filter(|k| !matches!(**k, "url" | "api" | "model"))
        .map(|k| (*k).to_string())
        .collect()
}

fn json_string_of(v: &Value) -> String {
    serde_json::to_string(v).unwrap()
}

#[test]
fn test_materialize_lazy_apply() {
    let raw = r#"{
		"vars":{"TH":"max"},
		"upstream":"http://u",
		"lazyApply":{
			"text_only":true,"no_search":true,"thinking":"adaptive","convertOff2Low":"translate",
			"enhance_search":{"summary_thinking":true,"summary_level":"high"},
			"summary_mode":true,"summary_thinking":true,"summary_level":"max",
			"claudeSearchThinking":"$TH","claudeSearchSummary":"forceHigh",
			"noBullshitOnEmptyStandaloneSearch":true,
			"classifier_thinking":"off","classifier_thinking_cc":"low","classifier_thinking_codex":"off","classifier_thinking_grok":"low",
			"responseAPI_URL":"https://la-native.example.com/v1","maxOutputToken":128000
		},
		"routes":[
			{"pattern":"a","url":"http://a"},
			{"pattern":"b","url":"http://b","noLazyApply":true},
			{"pattern":"c","url":"http://c","text_only":false,"no_search":false,"thinking":"","convertOff2Low":"all",
				"enhance_search":null,"claudeSearchThinking":"off","claudeSearchSummary":"noForce",
				"noBullshitOnEmptyStandaloneSearch":false}
		],
		"search_fallback":{"url":"http://s"},
		"fast_route":{"url":"http://f","noLazyApply":true},
		"classifier_route":{"url":"http://c"}
	}"#;
    let out = materialize_lazy_apply(raw.as_bytes()).expect("MaterializeLazyApply");
    let text = String::from_utf8(out.clone()).unwrap();
    assert!(
        text.contains(r#""$TH""#),
        "preview must keep $VAR unexpanded:\n{text}"
    );
    assert!(
        text.contains(r#""lazyApply""#),
        "preview must keep lazyApply itself:\n{text}"
    );
    let (top, routes) = lazy_preview_objects(&out);
    assert_eq!(routes.len(), 3);

    for key in behavior_inherited_keys(&LAZY_APPLY_ROUTE_KEYS) {
        assert!(routes[0].contains_key(&key), "route a missing {key:?}");
    }
    assert_eq!(
        routes[0].get("url").map(json_string_of).unwrap(),
        r#""http://a""#
    );
    for key in ["api", "model"] {
        assert!(!routes[0].contains_key(key), "route a must not gain {key}");
    }
    assert_eq!(json_string_of(routes[0].get("text_only").unwrap()), "true");
    assert_eq!(
        json_string_of(routes[0].get("claudeSearchThinking").unwrap()),
        r#""$TH""#
    );
    assert!(!routes[0].contains_key("summary_mode"));

    assert_eq!(routes[1].len(), 3);

    let want_c = [
        ("text_only", "false"),
        ("no_search", "false"),
        ("thinking", r#""""#),
        ("convertOff2Low", r#""all""#),
        ("enhance_search", "null"),
        ("claudeSearchThinking", r#""off""#),
        ("claudeSearchSummary", r#""noForce""#),
        ("noBullshitOnEmptyStandaloneSearch", "false"),
    ];
    for (key, want) in want_c {
        assert_eq!(
            json_string_of(routes[2].get(key).unwrap()),
            want,
            "route c {key}"
        );
    }

    let sf = lazy_preview_object(&top, "search_fallback");
    for key in behavior_inherited_keys(&LAZY_APPLY_SEARCH_FALLBACK_KEYS) {
        assert!(sf.contains_key(&key), "search_fallback missing {key}");
    }
    let fr = lazy_preview_object(&top, "fast_route");
    assert_eq!(fr.len(), 2);
    assert!(!top.contains_key("multimodal_fallback"));
    let cr = lazy_preview_object(&top, "classifier_route");
    for key in behavior_inherited_keys(&LAZY_APPLY_CLASSIFIER_KEYS) {
        assert!(cr.contains_key(&key), "classifier_route missing {key}");
    }
}

fn lazy_apply_snapshot(c: &Config) -> String {
    use std::fmt::Write;
    let mut b = String::new();
    for (i, rr) in c.routes.iter().enumerate() {
        let ds = effective_direct_search_settings(Some(c), Some(rr));
        let (inject, think) = resolve_search_behavior(Some(&ds));
        let _ = write!(
            b,
            "route{} conn=({:?},{:?},{:?}) nurl={:?} mout={} text={} no_search={} thinking={:?} conv={:?} direct=({:?},{:?}) guardDirect={} guardFallback={}\n",
            i,
            rr.url,
            rr.api,
            rr.model,
            model_response_api_url(Some(c), rr),
            model_max_output_token(Some(c), rr),
            effective_route_text_only(Some(c), Some(rr)),
            effective_route_no_search(Some(c), Some(rr)),
            effective_route_thinking(Some(c), Some(rr)),
            effective_convert_off2low(
                Some(c),
                &rr.convert_off2low,
                rr.presence.written("convertOff2Low", !rr.convert_off2low.is_empty()),
                rr.no_lazy_apply,
            ),
            inject,
            think,
            effective_search_guard(Some(c), Some(rr), None),
            effective_search_guard(Some(c), Some(rr), c.search_fallback.as_ref()),
        );
        if let Some(sf) = &c.search_fallback {
            let eff = effective_fallback_search_settings(Some(c), Some(rr), Some(sf));
            let (inject, think) = resolve_search_behavior(Some(&eff));
            let _ = write!(
                b,
                "route{} fallback=({:?},{:?}) conv={:?} thinking={:?}\n",
                i,
                inject,
                think,
                eff.convert_off2low,
                effective_fallback_thinking(Some(c), Some(sf)),
            );
        }
    }
    if let Some(sf) = &c.search_fallback {
        let eff = effective_fallback_search_settings(Some(c), None, Some(sf));
        let (inject, think) = resolve_search_behavior(Some(&eff));
        let _ = write!(
            b,
            "fallback-only conn=({:?},{:?},{:?}) conv={:?} search=({:?},{:?}) guard={} thinking={:?}\n",
            sf.url,
            sf.api,
            sf.model,
            effective_convert_off2low(
                Some(c),
                &sf.convert_off2low,
                sf.presence.written("convertOff2Low", !sf.convert_off2low.is_empty()),
                sf.no_lazy_apply,
            ),
            inject,
            think,
            effective_search_guard(Some(c), None, Some(sf)),
            effective_fallback_thinking(Some(c), Some(sf)),
        );
    }
    let mut cr = String::new();
    if let Some(cr_ref) = &c.classifier_route {
        cr = format!(
            " conn=({:?},{:?},{:?}) conv={:?}",
            cr_ref.url,
            cr_ref.api,
            cr_ref.model,
            classifier_convert_off2low(Some(c), None),
        );
    }
    let _ = write!(
        b,
        "classifier cc={:?} codex={:?} grok={:?}{}\n",
        classifier_thinking_mode_for(Some(c), ClassifierCC),
        classifier_thinking_mode_for(Some(c), ClassifierCodex),
        classifier_thinking_mode_for(Some(c), ClassifierGrok),
        cr,
    );
    if let Some(fr) = &c.fast_route {
        let _ = write!(
            b,
            "fast conn=({:?},{:?},{:?}) conv={:?}\n",
            fr.url,
            fr.api,
            fr.model,
            effective_convert_off2low(
                Some(c),
                &fr.convert_off2low,
                fr.presence
                    .written("convertOff2Low", !fr.convert_off2low.is_empty()),
                fr.no_lazy_apply,
            ),
        );
    }
    if let Some(mf) = &c.multimodal_fallback {
        let _ = write!(
            b,
            "multimodal conn=({:?},{:?},{:?}) conv={:?}\n",
            mf.url,
            mf.api,
            mf.model,
            effective_convert_off2low(
                Some(c),
                &mf.convert_off2low,
                mf.presence
                    .written("convertOff2Low", !mf.convert_off2low.is_empty()),
                mf.no_lazy_apply,
            ),
        );
    }
    b
}

#[test]
fn test_materialize_lazy_apply_behavior_equivalence() {
    let bodies = [
        r#"{"upstream":"http://u",
			"lazyApply":{"text_only":true,"no_search":true,"thinking":"adaptive","convertOff2Low":"translate",
				"enhance_search":{"summary_thinking":true,"summary_level":"high"},
				"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh",
				"noBullshitOnEmptyStandaloneSearch":true,
				"classifier_thinking":"off","classifier_thinking_cc":"low","classifier_thinking_codex":"off","classifier_thinking_grok":"low"},
			"routes":[{"pattern":"a","url":"http://a"}],
			"search_fallback":{"url":"http://s"},
			"fast_route":{"url":"http://f"},
			"multimodal_fallback":{"url":"http://m"},
			"classifier_route":{"url":"http://c"}}"#,
        r#"{"upstream":"http://u",
			"lazyApply":{"summary_mode":true,"summary_thinking":true,"summary_level":"max",
				"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh","noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a","no_search":true},
				{"pattern":"b","url":"http://b","no_search":true,"noLazyApply":true}],
			"search_fallback":{"url":"http://s","claudeSearchThinking":"low","claudeSearchSummary":"forceLow",
				"noBullshitOnEmptyStandaloneSearch":false}}"#,
        r#"{"upstream":"http://u",
			"lazyApply":{"text_only":true,"no_search":true,"thinking":"adaptive","convertOff2Low":"translate"},
			"routes":[{"pattern":"a","url":"http://a","text_only":false,"no_search":false,"thinking":"","convertOff2Low":""},
				{"pattern":"b","url":"http://b","noLazyApply":true,"text_only":true}],
			"fast_route":{"url":"http://f","convertOff2Low":"all"},
			"multimodal_fallback":{"url":"http://m","noLazyApply":true}}"#,
        r#"{"vars":{"TH":"max","LV":"high"},"upstream":"http://u",
			"lazyApply":{"claudeSearchThinking":"$TH","claudeSearchSummary":"forceHigh","summary_level":"$LV",
				"enhance_search":{"summary_level":"$LV"}},
			"routes":[{"pattern":["a*","b*"],"url":"http://a"}],
			"search_fallback":{"url":"http://s"}}"#,
        r#"{"upstream":"http://u","lazyApply":{"text_only":true,"no_search":true,"classifier_thinking":"off"}}"#,
        r#"{"upstream":"http://u",
			"lazyApply":{"url":"http://d","api":"sk-d","model":"m-d","convertOff2Low":"translate"},
			"routes":[{"pattern":"a"},{"pattern":"b","url":"http://b"},{"pattern":"c","noLazyApply":true,"url":"http://c"}],
			"search_fallback":{},
			"fast_route":{},
			"classifier_route":{"classifier_thinking_cc":"off"}}"#,
    ];
    for (i, body) in bodies.iter().enumerate() {
        let before = must_parse_lazy(body);
        let out = materialize_lazy_apply(body.as_bytes())
            .unwrap_or_else(|e| panic!("config {i} mat: {e}"));
        let after = parse_config(&out)
            .unwrap_or_else(|e| {
                panic!(
                    "config {i} parse materialized: {e}\n{}",
                    String::from_utf8_lossy(&out)
                )
            })
            .0;
        let want = lazy_apply_snapshot(&before);
        let got = lazy_apply_snapshot(&after);
        assert_eq!(
            want,
            got,
            "config {i} materialized behavior differs\njson:\n{}",
            String::from_utf8_lossy(&out)
        );
    }
}

#[test]
fn test_materialize_lazy_apply_preserves_layout() {
    let raw = "{\n  \"listen\": \"127.0.0.1:8080\",\n  \"lazyApply\": {\"text_only\": true, \"convertOff2Low\": \"translate\"},\n  \"routes\": [\n    {\n      \"pattern\": \"claude-opus*\",\n      \"url\": \"http://x\"\n    }\n  ],\n  \"fast_route\": {}\n}\n";
    let want = "{\n  \"listen\": \"127.0.0.1:8080\",\n  \"lazyApply\": {\"text_only\": true, \"convertOff2Low\": \"translate\"},\n  \"routes\": [\n    {\n      \"pattern\": \"claude-opus*\",\n      \"url\": \"http://x\",\n      \"text_only\":true,\n      \"convertOff2Low\":\"translate\"\n    }\n  ],\n  \"fast_route\": {\"convertOff2Low\":\"translate\"}\n}\n";
    let out = materialize_lazy_apply(raw.as_bytes()).expect("MaterializeLazyApply");
    assert_eq!(String::from_utf8(out).unwrap(), want);
}

#[test]
fn test_materialize_lazy_apply_leaves_unchanged_config_alone() {
    for raw in [
        "{\n  \"upstream\": \"http://u\"\n}\n",
        "{\"upstream\":\"http://u\",\"lazyApply\":null}\n",
        "{\"upstream\":\"http://u\",\"lazyApply\":{}}\n",
        "{\"upstream\":\"http://u\",\"lazyApply\":{\"text_only\":true},\"routes\":[{\"pattern\":\"a\",\"url\":\"http://a\",\"text_only\":false}]}",
    ] {
        let out = materialize_lazy_apply(raw.as_bytes()).unwrap_or_else(|e| panic!("{raw}: {e}"));
        assert_eq!(out, raw.as_bytes(), "unchanged config was rewritten");
    }
}

#[test]
fn test_materialize_lazy_apply_compact_objects() {
    let raw = r#"{"upstream":"http://u","lazyApply":{"text_only":true,"thinking":"adaptive"},"routes":[{"pattern":"a","url":"http://a"}]}"#;
    let want = r#"{"upstream":"http://u","lazyApply":{"text_only":true,"thinking":"adaptive"},"routes":[{"pattern":"a","url":"http://a","text_only":true,"thinking":"adaptive"}]}"#;
    let out = materialize_lazy_apply(raw.as_bytes()).expect("MaterializeLazyApply");
    assert_eq!(String::from_utf8(out).unwrap(), want);
}

#[test]
fn test_materialize_lazy_apply_template() {
    let out = materialize_lazy_apply(CONFIG_EXAMPLE_BYTES)
        .expect("MaterializeLazyApply(config.example.json)");
    assert_ne!(
        out, CONFIG_EXAMPLE_BYTES,
        "template preview should gain inherited keys"
    );
    let text = String::from_utf8(out.clone()).unwrap();
    let mut last = -1isize;
    for key in [
        "\"listen\":",
        "\"upstream\":",
        "\"vars\":",
        "\"lazyApply\":",
        "\"routes\":",
        "\"classifier_route\":",
        "\"search_fallback\":",
    ] {
        let idx = text.find(key).map(|i| i as isize).unwrap_or(-1);
        assert!(idx > last, "top-level order changed or key missing: {key}");
        last = idx;
    }
    assert!(
        text.contains(r#""pattern": "claude-opus*""#),
        "existing route formatting rewritten"
    );
    let after = parse_config(&out).expect("materialized template parses").0;
    let before = parse_config(CONFIG_EXAMPLE_BYTES)
        .expect("template parses")
        .0;
    assert_eq!(lazy_apply_snapshot(&before), lazy_apply_snapshot(&after));
}

#[test]
fn test_materialize_lazy_apply_connections() {
    let raw = r#"{"upstream":"http://u","lazyApply":{"url":"http://d","api":"sk-d","model":"m-d"},"routes":[{"pattern":"a"},{"pattern":"b","url":""},{"pattern":"c","noLazyApply":true}],"fast_route":{},"classifier_route":{"url":"http://c"}}"#;
    let out = materialize_lazy_apply(raw.as_bytes()).expect("MaterializeLazyApply");
    let (top, routes) = lazy_preview_objects(&out);
    for key in ["url", "api", "model"] {
        assert!(routes[0].contains_key(key), "route a missing {key}");
    }
    assert_eq!(json_string_of(routes[1].get("url").unwrap()), r#""""#);
    for key in ["api", "model"] {
        assert!(routes[1].contains_key(key), "route b missing {key}");
    }
    assert_eq!(routes[2].len(), 2);
    let fr = lazy_preview_object(&top, "fast_route");
    for key in ["url", "api", "model"] {
        assert!(fr.contains_key(key), "fast_route missing {key}");
    }
    let cr = lazy_preview_object(&top, "classifier_route");
    assert_eq!(json_string_of(cr.get("url").unwrap()), r#""http://c""#);
    for key in ["api", "model"] {
        assert!(cr.contains_key(key), "classifier_route missing {key}");
    }
}

#[test]
fn test_materialize_lazy_apply_case_variants() {
    let raw = r#"{"upstream":"http://u","lazyApply":{"url":"http://d"},"routes":[{"pattern":"a","NoLazyApply":true}]}"#;
    let out = materialize_lazy_apply(raw.as_bytes()).unwrap();
    assert_eq!(out, raw.as_bytes());

    let raw = r#"{"upstream":"http://u","lazyApply":{"url":"http://d","api":"sk-d"},"routes":[{"pattern":"a","URL":"http://own"}]}"#;
    let out = materialize_lazy_apply(raw.as_bytes()).unwrap();
    let (_, routes) = lazy_preview_objects(&out);
    assert!(
        !routes[0].contains_key("url"),
        "must not append canonical url beside URL: {:?}",
        routes[0]
    );
    assert_eq!(
        json_string_of(routes[0].get("URL").unwrap()),
        r#""http://own""#
    );
    assert!(routes[0].contains_key("api"));

    let raw =
        r#"{"upstream":"http://u","lazyApply":{"URL":"http://d"},"routes":[{"pattern":"a"}]}"#;
    let out = materialize_lazy_apply(raw.as_bytes()).unwrap();
    let (_, routes) = lazy_preview_objects(&out);
    assert_eq!(
        json_string_of(routes[0].get("url").unwrap()),
        r#""http://d""#
    );

    let raw =
        r#"{"upstream":"http://u","LazyApply":{"url":"http://d"},"Routes":[{"pattern":"a"}]}"#;
    let out = materialize_lazy_apply(raw.as_bytes()).unwrap();
    let variant_top: Value = serde_json::from_slice(&out).unwrap();
    let variant_routes = variant_top
        .get("Routes")
        .and_then(|v| v.as_array())
        .expect("Routes array");
    assert_eq!(json_string_of(&variant_routes[0]["url"]), r#""http://d""#);

    let raw = r#"{"upstream":"http://u","lazyApply":{"url":"http://exact"},"LazyApply":{"url":"http://variant"},"routes":[{"pattern":"a"}]}"#;
    let out = materialize_lazy_apply(raw.as_bytes()).unwrap();
    let (_, routes) = lazy_preview_objects(&out);
    assert_eq!(
        json_string_of(routes[0].get("url").unwrap()),
        r#""http://exact""#
    );
    let before = must_parse_lazy(raw);
    let after = parse_config(&out).unwrap().0;
    assert_eq!(lazy_apply_snapshot(&before), lazy_apply_snapshot(&after));

    let raw = r#"{"upstream":"http://u","lazyApply":{"url":"http://first"},"lazyApply":{"url":"http://last"},"routes":[{"pattern":"a"}]}"#;
    let out = materialize_lazy_apply(raw.as_bytes()).unwrap();
    let (_, routes) = lazy_preview_objects(&out);
    assert_eq!(
        json_string_of(routes[0].get("url").unwrap()),
        r#""http://last""#
    );
    let before = must_parse_lazy(raw);
    let after = parse_config(&out).unwrap().0;
    assert_eq!(lazy_apply_snapshot(&before), lazy_apply_snapshot(&after));
}

#[test]
fn test_materialize_lazy_apply_only_supported_fields() {
    let raw = r#"{
  "upstream": "http://u",
  "lazyApply": {
    "thinking": "adaptive",
    "convertOff2Low": "all",
    "claudeSearchThinking": "max",
    "noBullshitOnEmptyStandaloneSearch": true
  },
  "routes": [{"pattern": "*", "url": "http://r"}],
  "search_fallback": {"url": "http://s"},
  "fast_route": {"url": "http://f"},
  "multimodal_fallback": {"url": "http://m"},
  "classifier_route": {"url": "http://c"}
}"#;
    let out = materialize_lazy_apply(raw.as_bytes()).expect("MaterializeLazyApply");
    let (top, routes) = lazy_preview_objects(&out);
    let route = &routes[0];
    for key in [
        "thinking",
        "convertOff2Low",
        "claudeSearchThinking",
        "noBullshitOnEmptyStandaloneSearch",
    ] {
        assert!(route.contains_key(key), "routes[] missing {key}");
    }
    let sf = lazy_preview_object(&top, "search_fallback");
    assert_eq!(
        sf.get("thinking").map(json_string_of).unwrap(),
        r#""adaptive""#
    );
    for key in [
        "thinking",
        "convertOff2Low",
        "claudeSearchThinking",
        "noBullshitOnEmptyStandaloneSearch",
    ] {
        assert!(sf.contains_key(key), "search_fallback missing {key}");
    }
    for name in ["fast_route", "multimodal_fallback"] {
        let obj = lazy_preview_object(&top, name);
        assert!(
            !obj.contains_key("thinking"),
            "{name} must not receive thinking"
        );
        assert!(
            obj.contains_key("convertOff2Low"),
            "{name} missing convertOff2Low"
        );
    }
    let cr = lazy_preview_object(&top, "classifier_route");
    for key in [
        "thinking",
        "claudeSearchThinking",
        "noBullshitOnEmptyStandaloneSearch",
    ] {
        assert!(
            !cr.contains_key(key),
            "classifier_route must not receive {key}"
        );
    }
    assert_eq!(
        cr.get("convertOff2Low").map(json_string_of).unwrap(),
        r#""all""#
    );
}

// ============================================================================
// Extra unit, Go-semantics edge-case, and parallel-safety tests
// ============================================================================

#[test]
fn extra_duplicate_and_case_variant_keys_input_order() {
    // Verified with Go 1.26.4 probes:
    // - direct json.Unmarshal into struct (serde from_str): input order, last key wins -> ("b", "a", "y").
    // - ParseConfig first unmarshals into map[string]RawMessage (exact-key dedup), then json.Marshal(top)
    //   (BTreeMap sorted keys) and unmarshals into Config: "Listen" sorts before "listen", so "listen" wins -> "a".
    for (raw, want_serde) in [
        (r#"{"listen":"a","Listen":"b"}"#, "b"),
        (r#"{"Listen":"b","listen":"a"}"#, "a"),
        (r#"{"LISTEN":"x","listen":"y"}"#, "y"),
        (r#"{"listen":"a","listen":null}"#, "a"),
        (r#"{"listen":null,"listen":"z"}"#, "z"),
    ] {
        let via_serde: Config = serde_json::from_str(raw).unwrap();
        assert_eq!(via_serde.listen, want_serde, "serde {raw}");
    }
    for (raw, want_parse) in [
        (r#"{"listen":"a","Listen":"b"}"#, "a"),
        (r#"{"Listen":"b","listen":"a"}"#, "a"),
        (r#"{"listen":"a","listen":null}"#, ""),
        (r#"{"listen":null,"listen":"z"}"#, "z"),
    ] {
        assert_eq!(
            must_parse_lazy(raw).listen,
            want_parse,
            "parse_config {raw}"
        );
    }
    assert!(serde_json::from_str::<Config>(r#"{"max_retries":"bad"}"#).is_err());
    assert!(serde_json::from_str::<Config>(r#"{"listen":1}"#).is_err());

    // Go Unmarshal null on scalar is no-op (preserves prior value in input order); null on pointer clears.
    assert_eq!(
        serde_json::from_str::<Config>(r#"{"max_retries":5,"max_retries":null}"#)
            .unwrap()
            .max_retries,
        5
    );
    assert_eq!(
        serde_json::from_str::<Config>(
            r#"{"allowNoThinkBlock4Anthropic":true,"allowNoThinkBlock4Anthropic":null}"#
        )
        .unwrap()
        .allow_no_think_block4_anthropic,
        None
    );
    assert_eq!(
        must_parse_lazy(r#"{"max_retries":5,"max_retries":null}"#).max_retries,
        0
    );

    // serde_json::from_str on input-order keys merges case-variant nested objects field by field.
    let c: Config =
        serde_json::from_str(r#"{"classifier_route":{"url":"u"},"Classifier_Route":{"api":"k"}}"#)
            .unwrap();
    let cr = c.classifier_route.unwrap();
    assert_eq!((cr.url.as_str(), cr.api.as_str()), ("u", "k"));
    let c_null: Config =
        serde_json::from_str(r#"{"classifier_route":{"url":"u"},"Classifier_Route":null}"#)
            .unwrap();
    assert!(c_null.classifier_route.is_none());

    // serde Decode errors on first type error in input order.
    let err = serde_json::from_str::<Config>(r#"{"max_retries":"bad","listen":1}"#).unwrap_err();
    assert!(err.to_string().contains("string"), "got: {err}");

    // [null] element in []RouteRule decodes as zero RouteRule, both in parse_config and serde.
    assert_eq!(must_parse_lazy(r#"{"routes":[null]}"#).routes.len(), 1);
    assert_eq!(
        serde_json::from_str::<Config>(r#"{"routes":[null]}"#)
            .unwrap()
            .routes,
        vec![RouteRule::default()]
    );
}

#[test]
fn extra_parse_config_error_texts_match_go_encoding_json() {
    let cases: Vec<(&[u8], &str)> = vec![
        (br#"{"URL":1}"#, ""), // placeholder skipped below
    ];
    let _ = cases;

    // Syntax scanner texts (verified via Go oracle query above).
    let syntax_cases: Vec<(&[u8], &str)> = vec![
        (
            br#"{"upstream":"u"} trailing"#,
            "invalid character 't' after top-level value",
        ),
        (b"", "unexpected end of JSON input"),
        (b"{", "unexpected end of JSON input"),
        (b"x", "invalid character 'x' looking for beginning of value"),
        (
            br#"{"a":1,}"#,
            "invalid character '}' looking for beginning of object key string",
        ),
        (b"{} {}", "invalid character '{' after top-level value"),
        (
            b"'abc'",
            r"invalid character '\'' looking for beginning of value",
        ),
        (
            br#"{"listen":"a",}"#,
            "invalid character '}' looking for beginning of object key string",
        ),
    ];
    for (raw, want) in syntax_cases {
        let err = parse_config(raw).unwrap_err().to_string();
        assert_eq!(err, want, "input {:?}", String::from_utf8_lossy(raw));
    }

    // UnmarshalTypeError exact strings (verified via oracle probe earlier).
    let type_cases: Vec<(&str, &str)> = vec![
        (
            r#"{"max_retries":"bad"}"#,
            "json: cannot unmarshal string into Go struct field Config.max_retries of type int",
        ),
        (
            r#"{"max_retries":1.5}"#,
            "json: cannot unmarshal number 1.5 into Go struct field Config.max_retries of type int",
        ),
        (
            r#"{"upstream":1}"#,
            "json: cannot unmarshal number into Go struct field Config.upstream of type string",
        ),
        (
            r#"{"routes":[{"URL":1}]}"#,
            "json: cannot unmarshal number into Go struct field RouteRule.routes.url of type string",
        ),
        (
            r#"{"retry_status_codes":[429,"x"]}"#,
            "json: cannot unmarshal string into Go struct field Config.retry_status_codes of type int",
        ),
        (
            r#"{"max_retries":9223372036854775808}"#,
            "json: cannot unmarshal number 9223372036854775808 into Go struct field Config.max_retries of type int",
        ),
    ];
    for (raw, want) in type_cases {
        let err = parse_config(raw.as_bytes()).unwrap_err().to_string();
        assert_eq!(err, want, "input {raw}");
    }

    // Top-level Config has no "url" tag so "URL" is unknown and ignored like Go encoding/json.
    assert!(parse_config(br#"{"URL":1}"#).is_ok());

    // ParseConfig collapses exact duplicate keys into map[string]json.RawMessage first (last value wins
    // before struct decode), verified with Go probe: last value "9" wins with NO type error.
    let (c_dup, _) =
        parse_config(br#"{"max_retries":1,"max_retries":"bad","max_retries":9}"#).unwrap();
    assert_eq!(c_dup.max_retries, 9);
    // Distinct case-variant keys survive in map and sort alphabetically for struct decode: "Listen" before "listen".
    // Both "bad" and "ok" are strings so listen="bad" wins with NO type error (Go probe verified).
    let (c_sorted, _) = parse_config(br#"{"listen":"bad","Listen":"ok"}"#).unwrap();
    assert_eq!(c_sorted.listen, "bad");
    let err_sorted = parse_config(br#"{"listen":1,"Listen":"ok"}"#)
        .unwrap_err()
        .to_string();
    assert_eq!(
        err_sorted,
        "json: cannot unmarshal number into Go struct field Config.listen of type string"
    );
}

#[test]
fn extra_hermetic_vars_expansion_never_reads_host_env() {
    // Host PATH is set on this machine; parse_config must never consult std::env.
    let err = parse_config(br#"{"upstream":"$PATH"}"#)
        .unwrap_err()
        .to_string();
    assert_eq!(err, r#"undefined variable "PATH" in upstream"#);

    let err = parse_config(br#"{"routes":[{"pattern":"a","url":"${USERPROFILE}"}]}"#)
        .unwrap_err()
        .to_string();
    assert_eq!(err, r#"undefined variable "USERPROFILE" in routes[0].url"#);

    // With vars.PATH defined locally it expands from vars only.
    let (c, _) = parse_config(br#"{"vars":{"PATH":"from-vars-only"},"upstream":"$PATH"}"#).unwrap();
    assert_eq!(c.upstream, "from-vars-only");

    // Go literal `$` handling (verified via oracle).
    let (c, _) = parse_config(
        br#"{"vars":{"A":"x"},"upstream":"$$A|$|$9|${1BAD}|${A-B}|${A}|${UNCLOSED|${A}${A}"}"#,
    )
    .unwrap();
    assert_eq!(c.upstream, "$x|$|$9|${1BAD}|${A-B}|x|${UNCLOSED|xx");

    // Two-pass vars: later vars entry may reference earlier vars entry.
    let (c, _) = parse_config(
        br#"{"vars":{"BASE":"https://api.example.test","URL":"$BASE/v1"},"upstream":"$URL"}"#,
    )
    .unwrap();
    assert_eq!(c.upstream, "https://api.example.test/v1");

    // vars type validation messages.
    let err = parse_config(br#"{"vars":{"A":1}}"#)
        .unwrap_err()
        .to_string();
    assert_eq!(err, "vars.A must be a string");
    let err = parse_config(br#"{"vars":5}"#).unwrap_err().to_string();
    assert_eq!(
        err,
        "vars must be an object of string values: json: cannot unmarshal number into Go value of type map[string]json.RawMessage"
    );
    assert_eq!(
        must_parse_lazy(r#"{"vars":{"A":null},"upstream":"$A"}"#).upstream,
        ""
    );
}

#[test]
fn extra_pattern_array_and_route_expansion_errors() {
    assert_eq!(
        parse_config(br#"{"routes":[{"pattern":[]}]}"#)
            .unwrap_err()
            .to_string(),
        "route #1 pattern array is empty"
    );
    assert_eq!(
        parse_config(br#"{"routes":[{"pattern":"ok"},{"pattern":[1]}]}"#)
            .unwrap_err()
            .to_string(),
        "route #2 pattern must be a string or an array of strings"
    );
    // Case-insensitive "Pattern" does NOT trigger array expansion (Go checks exact m["pattern"]).
    let err = parse_config(br#"{"routes":[{"Pattern":["a","b"]}]}"#)
        .unwrap_err()
        .to_string();
    assert!(err.contains("pattern"), "got: {err}");
    // routes: null is explicitly expanded to [].
    assert_eq!(must_parse_lazy(r#"{"routes":null}"#).routes.len(), 0);
}

#[test]
fn extra_config_presence_variants() {
    assert!(ConfigPresence::Untracked.written("url", true));
    assert!(!ConfigPresence::Untracked.written("url", false));
    assert!(ConfigPresence::Untracked.is_untracked());

    let keys = ConfigPresence::Keys(BTreeSet::from(["URL".to_string()]));
    assert!(!keys.is_untracked());
    assert!(keys.written("url", false));
    assert!(keys.written("Url", true));
    assert!(!keys.written("api", true));

    let empty_keys = ConfigPresence::Keys(BTreeSet::new());
    assert!(!empty_keys.written("url", true));

    // Presence keys record raw JSON key spellings (case-insensitive lookup finds them).
    let c = must_parse_lazy(
        r#"{"routes":[{"pattern":"a","Text_Only":false}],"classifier_route":{"URL":"u"}}"#,
    );
    assert!(c.routes[0].presence.written("text_only", false));
    assert!(!c.routes[0].presence.written("no_search", true));
    assert!(c
        .classifier_route
        .as_ref()
        .unwrap()
        .presence
        .written("url", false));
    // serde Deserialize alone leaves presence Untracked (no source-key tracking map).
    let c2: Config =
        serde_json::from_str(r#"{"routes":[{"pattern":"a","text_only":false}]}"#).unwrap();
    assert!(c2.routes[0].presence.is_untracked());
    assert!(!c2.routes[0]
        .presence
        .written("text_only", c2.routes[0].text_only));
}

#[test]
fn extra_removed_keys_warnings_and_enum_validations() {
    let body = br#"{
        "upstream":"http://u",
        "classifier_thinking_disabled": false,
        "classifier_max_tokens": null,
        "translateNone2Low": "x",
        "search_debug_dir": ""
    }"#;
    let (_, warns) = parse_config(body).unwrap();
    assert_eq!(
        warns,
        vec![
            "classifier_thinking_disabled",
            "classifier_max_tokens",
            "translateNone2Low",
            "search_debug_dir",
        ]
    );
    assert!(removed_key_warning_en("translateNone2Low").contains("convertOff2Low"));
    assert!(config_key_notice_en("translateNone2Low").contains("inert"));
    assert!(!removed_key_warning_en("unknown_key").contains("inert"));

    // Route effort pin accepts any string verbatim; non-string types still fail.
    for ok in ["medium", "off", "MIN", "MAX", "mid", "abc"] {
        let body = format!(r#"{{"routes":[{{"pattern":"a","effort":"{ok}"}}]}}"#);
        let (c, _) = parse_config(body.as_bytes()).unwrap();
        assert_eq!(c.routes[0].effort, ok);
    }
    assert!(parse_config(br#"{"routes":[{"pattern":"a","effort":7}]}"#).is_err());
    for bad in [
        r#"{"fast_route":{"convertOff2Low":"off"}}"#,
        r#"{"search_fallback":{"thinking":"turbo"}}"#,
        r#"{"classifier_route":{"classifier_thinking":"mid"}}"#,
    ] {
        assert!(parse_config(bad.as_bytes()).is_err(), "{bad} should fail");
    }

    // Defaults applied by parse_config when <= 0, not when positive; retry_status_codes is NOT defaulted.
    let c = must_parse_lazy(
        r#"{"upstream_header_timeout_s":0,"ping_interval_s":-1,"recent_sample_window":0}"#,
    );
    assert_eq!(c.upstream_header_timeout_s, 70.0);
    assert_eq!(c.ping_interval_s, 5.0);
    assert_eq!(c.recent_sample_window, 20);
    assert!(c.retry_status_codes.is_empty());
    let c = must_parse_lazy(
        r#"{"upstream_header_timeout_s":12.5,"ping_interval_s":3,"recent_sample_window":7}"#,
    );
    assert_eq!(
        (
            c.upstream_header_timeout_s,
            c.ping_interval_s,
            c.recent_sample_window
        ),
        (12.5, 3.0, 7)
    );
}

#[test]
fn extra_routes_helpers_and_search_behavior() {
    assert!(is_reserved_route_pattern("Fallback"));
    assert!(is_reserved_route_pattern("fast_route"));
    assert!(!is_reserved_route_pattern("fallback"));
    assert!(!is_reserved_route_pattern("Fast_Route"));
    assert!(!is_reserved_route_pattern("Fallback2"));

    assert!(has_catch_all_route(&[RouteRule {
        pattern: "*".into(),
        ..RouteRule::default()
    }]));
    assert!(!has_catch_all_route(&[RouteRule {
        pattern: "*x".into(),
        ..RouteRule::default()
    }]));

    // resolve_search_behavior precedence and defaults.
    let mut sf = SearchRoute {
        summary_mode: true,
        summary_level: "".into(),
        summary_thinking: true,
        ..SearchRoute::default()
    };
    assert_eq!(
        resolve_search_behavior(Some(&sf)),
        ("low".into(), "low".into())
    );
    sf.claude_search_summary = "noForce".into();
    assert_eq!(
        resolve_search_behavior(Some(&sf)),
        ("".into(), "low".into())
    );
    sf.claude_search_summary = "forceMid".into();
    sf.claude_search_thinking = "off".into();
    assert_eq!(
        resolve_search_behavior(Some(&sf)),
        ("mid".into(), "off".into())
    );
    assert_eq!(resolve_search_behavior(None), ("".into(), "".into()));

    // Non-nil default SearchRoute when nil args (03-config.md contract).
    assert_eq!(
        effective_direct_search_settings(None, None),
        SearchRoute::default()
    );
    assert_eq!(
        effective_fallback_search_settings(None, None, None),
        SearchRoute::default()
    );

    // allow_no_think_block4_anthropic nil/unset -> true, explicit false -> false.
    assert!(allow_no_think_block4_anthropic(None));
    let mut c = Config::default();
    assert!(allow_no_think_block4_anthropic(Some(&c)));
    c.allow_no_think_block4_anthropic = Some(false);
    assert!(!allow_no_think_block4_anthropic(Some(&c)));
    c.allow_no_think_block4_anthropic = None;

    // ClassifierSource discriminants and constants.
    assert_eq!(ClassifierSource::None as i32, CLASSIFIER_NONE);
    assert_eq!(ClassifierSource::Cc as i32, CLASSIFIER_CC);
    assert_eq!(ClassifierSource::Codex as i32, CLASSIFIER_CODEX);
    assert_eq!(ClassifierSource::Grok as i32, CLASSIFIER_GROK);
    assert_eq!(ClassifierNone, ClassifierSource::None);
    assert_eq!(ClassifierCC, ClassifierSource::Cc);
    assert_eq!(ClassifierCodex, ClassifierSource::Codex);
    assert_eq!(ClassifierGrok, ClassifierSource::Grok);
}

#[test]
fn test_removed_no_max_token_cap_key_is_inert_and_ignored() {
    let base_raw = r#"{"upstream":"http://u"}"#;
    let base_cfg = parse_config(base_raw.as_bytes()).expect("base parse").0;
    let base_serde_cfg: Config = serde_json::from_str(base_raw).expect("base serde decode");
    for val in ["null", "true", "false", r#""false""#, "0", r#""off""#] {
        for key in ["noMaxTokenCap", "NoMaxTokenCap"] {
            let raw = format!(r#"{{"upstream":"http://u","{key}":{val}}}"#);
            let (c, warnings) = parse_config(raw.as_bytes()).expect("inert legacy key must parse");
            assert!(
                warnings.is_empty(),
                "legacy key must not emit warnings for {raw}: {warnings:?}"
            );
            assert_eq!(
                serde_json::to_value(&c).unwrap(),
                serde_json::to_value(&base_cfg).unwrap(),
                "legacy key must not alter decoded Config for {raw}"
            );
            let c2: Config = serde_json::from_str(&raw).expect("serde decode ignores unknown key");
            assert_eq!(
                serde_json::to_value(&c2).unwrap(),
                serde_json::to_value(&base_serde_cfg).unwrap(),
                "serde Config unchanged for {raw}"
            );
            let ser = serde_json::to_string(&c).unwrap();
            assert!(
                !ser.to_ascii_lowercase().contains("maxtokencap"),
                "serialized Config never contains removed key: {ser}"
            );
        }
    }
    let ex: Value = serde_json::from_slice(CONFIG_EXAMPLE_BYTES).unwrap();
    assert!(
        ex.get("noMaxTokenCap").is_none(),
        "config.example.json must not advertise removed noMaxTokenCap key"
    );
    assert!(
        !CONFIG_TAGS.contains(&"noMaxTokenCap"),
        "CONFIG_TAGS must not list removed key"
    );
}

#[test]
fn extra_resolve_config_path_priorities_and_state_files() {
    let dir = tempfile::TempDir::new().unwrap();
    let cwd = dir.path().join("cwd");
    let udir = dir.path().join("usercfg");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&udir).unwrap();

    // 1. Flag path always wins as-is.
    let flag = dir.path().join("explicit.json");
    assert_eq!(
        resolve_config_path_in(flag.to_str().unwrap(), &cwd, Some(&udir)),
        flag
    );

    // 2. Neither cwd/config.json nor user configs exist yet: user proxy429/config.json created from template.
    let p1 = resolve_config_path_in("", &cwd, Some(&udir));
    assert_eq!(p1, udir.join("proxy429").join("config.json"));
    assert!(p1.exists());
    assert_eq!(fs::read(&p1).unwrap(), CONFIG_EXAMPLE_BYTES);

    // config.example.json and non-.json files are ignored by list_config_files_in.
    fs::write(udir.join("proxy429").join("config.example.json"), b"{}").unwrap();
    fs::write(udir.join("proxy429").join("upper.JSON"), b"{}").unwrap();
    fs::create_dir_all(udir.join("proxy429").join("nested.json")).unwrap();

    // 3. Existing .json file in user dir beats default template (sorted first).
    fs::write(udir.join("proxy429").join("b.json"), b"{}").unwrap();
    fs::write(udir.join("proxy429").join("a.json"), b"{}").unwrap();
    assert_eq!(
        list_config_files_in(&udir.join("proxy429")),
        vec![
            "a.json".to_string(),
            "b.json".to_string(),
            "config.json".to_string()
        ]
    );
    assert_eq!(
        resolve_config_path_in("", &cwd, Some(&udir)),
        udir.join("proxy429").join("a.json")
    );

    // 4. active-config.txt pointing to an existing file beats alphabetical first.
    write_active_config_state_in(&udir.join("proxy429").join("b.json")).unwrap();
    assert_eq!(
        read_active_config_state_in(&udir.join("proxy429")),
        udir.join("proxy429").join("b.json").to_string_lossy()
    );
    assert_eq!(
        resolve_config_path_in("", &cwd, Some(&udir)),
        udir.join("proxy429").join("b.json")
    );

    // Stale active-config.txt (deleted target) falls back to alphabetical.
    assert_eq!(
        fs::read_to_string(udir.join("proxy429").join(ACTIVE_CONFIG_STATE_FILE)).unwrap(),
        "b.json"
    );
    fs::remove_file(udir.join("proxy429").join("b.json")).unwrap();
    assert_eq!(read_active_config_state_in(&udir.join("proxy429")), "");
    assert_eq!(
        resolve_config_path_in("", &cwd, Some(&udir)),
        udir.join("proxy429").join("a.json")
    );

    // 5. <cwd>/config.json existing beats user dir.
    let cwd_cfg = cwd.join("config.json");
    fs::write(&cwd_cfg, b"{}").unwrap();
    assert_eq!(resolve_config_path_in("", &cwd, Some(&udir)), cwd_cfg);

    // user_config_dir None without cwd config -> "config.json".
    fs::remove_file(&cwd_cfg).unwrap();
    assert_eq!(
        resolve_config_path_in("", &cwd, None),
        PathBuf::from("config.json")
    );
}

#[test]
fn extra_config_state_rename_warnings_and_program_settings_bytes() {
    let dir = tempfile::TempDir::new().unwrap();
    let a = dir.path().join("a.json");
    let b = dir.path().join("b.json");
    fs::write(&a, b"{}").unwrap();
    fs::write(&b, b"{}").unwrap();

    let st = ConfigState::new();
    assert!(st.current().is_none());
    assert_eq!(st.current_config_path(), PathBuf::new());
    assert_eq!(st.get_config_warnings(), Vec::<String>::new());
    assert_eq!(st.config_load_error(), "");

    st.set_current_path(&a);
    assert!(!st.rename_current_path(&b, &b)); // old doesn't match current
    assert!(st.rename_current_path(&a, &b));
    assert_eq!(st.current_config_path(), b);

    let c = must_parse_lazy(r#"{"upstream":"http://state"}"#);
    st.store(c.clone());
    assert_eq!(st.current().unwrap().upstream, "http://state");
    let arc = Arc::new(c);
    st.store_arc(arc.clone());
    assert!(Arc::ptr_eq(&st.current().unwrap(), &arc));

    st.set_config_warnings(vec!["k1".into(), "k2".into()]);
    assert_eq!(
        st.get_config_warnings(),
        vec!["k1".to_string(), "k2".to_string()]
    );
    st.set_config_warnings(Vec::new());
    assert!(st.get_config_warnings().is_empty());

    // WriteProgramSetting exact Go LF / blank-line preservation semantics.
    let ps = st.program_settings_path();
    assert_eq!(ps, dir.path().join(PROGRAM_SETTINGS_FILE));
    assert_eq!(PROGRAM_SETTINGS_FILE, "program-settings.txt");
    assert_eq!(ProgramSettingsFile, "program-settings.txt");
    assert_eq!(config_example_bytes(), CONFIG_EXAMPLE_BYTES);

    // CRLF normalized to LF; comment preserved; trailing blank lines stripped when appending.
    fs::write(&ps, b"# comment\r\nother = 1\r\n\r\n\r\n").unwrap();
    st.write_program_setting("ui-lang", "zh").unwrap();
    assert_eq!(
        fs::read_to_string(&ps).unwrap(),
        "# comment\nother = 1\nui-lang=zh\n"
    );

    // Duplicate key lines each match Go's loop (every matching line replaced in place, no dedup).
    fs::write(&ps, b"a=1\nb=2\na=3\n").unwrap();
    st.write_program_setting("a", "9").unwrap();
    assert_eq!(fs::read_to_string(&ps).unwrap(), "a=9\nb=2\na=9\n");
    assert_eq!(st.read_program_setting("a"), "9");
    st.write_program_setting("a", "").unwrap();
    assert_eq!(fs::read_to_string(&ps).unwrap(), "b=2\n");

    // Write on non-existent path creates the file with key=value\n.
    fs::remove_file(&ps).unwrap();
    st.write_program_setting("x", "y").unwrap();
    assert_eq!(fs::read_to_string(&ps).unwrap(), "x=y\n");
}

#[test]
fn extra_program_settings_match_all_368_go_oracle_cases() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/program_settings_cases.jsonl");
    let data = fs::read_to_string(&path).expect("committed program-settings oracle fixture");
    let mut cases_run = 0usize;
    for line in data.lines() {
        if line.trim().is_empty() {
            continue;
        }
        cases_run += 1;
        let v: Value = serde_json::from_str(line).unwrap();
        let init = v.get("init_b64").and_then(|x| x.as_str()).unwrap_or("");
        use base64::Engine;
        let init_bytes = base64::engine::general_purpose::STANDARD
            .decode(init)
            .unwrap();
        let dir = tempfile::TempDir::new().unwrap();
        let ps = dir.path().join("program-settings.txt");
        let exists_init = v.get("exists").and_then(|x| x.as_bool()).unwrap_or(true);
        if exists_init {
            fs::write(&ps, &init_bytes).unwrap();
        }
        let key = v.get("key").and_then(|x| x.as_str()).unwrap_or("");
        let val = v.get("value").and_then(|x| x.as_str()).unwrap_or("");
        write_program_setting_in(&ps, key, val).unwrap();
        let got_bytes = fs::read(&ps).unwrap();
        let want_b64 = v.get("out_b64").and_then(|x| x.as_str()).unwrap_or("");
        let want_bytes = base64::engine::general_purpose::STANDARD
            .decode(want_b64)
            .unwrap();
        assert_eq!(got_bytes, want_bytes, "ps oracle case failed for {line}");
    }
    assert_eq!(
        cases_run, 368,
        "all 368 Go WriteProgramSetting oracle cases must run"
    );
}

#[test]
fn extra_parallel_config_state_isolation_across_threads() {
    // Per-instance ConfigState has zero shared mutable globals: N threads on N independent
    // instances in N TempDirs never observe each other's paths, configs, warnings, or settings.
    let mut handles = Vec::new();
    for t in 0..16usize {
        handles.push(std::thread::spawn(move || {
            for iter in 0..25usize {
                let dir = tempfile::TempDir::new().unwrap();
                let tag = format!("t{t}-i{iter}");
                let p = dir.path().join(format!("cfg-{t}-{iter}.json"));
                fs::write(&p, b"{}").unwrap();
                let st = Arc::new(ConfigState::new());
                st.set_current_path(&p);
                st.store(must_parse_lazy(&format!(
                    r#"{{"upstream":"http://{tag}"}}"#
                )));
                st.set_config_warnings(vec![tag.clone()]);
                st.set_config_load_error(&format!("err-{tag}"));
                st.write_program_setting("owner", &tag).unwrap();
                write_active_config_state_in(&p).unwrap();

                assert_eq!(st.current_config_path(), p);
                assert_eq!(st.current().unwrap().upstream, format!("http://{tag}"));
                assert_eq!(st.get_config_warnings(), vec![tag.clone()]);
                assert_eq!(st.config_load_error(), format!("err-{tag}"));
                assert_eq!(st.read_program_setting("owner"), tag);
                assert_eq!(st.list_config_files(), vec![format!("cfg-{t}-{iter}.json")]);

                // Concurrent reader on shared Arc sees consistent instance-local state while main thread is done mutating.
                let st2 = st.clone();
                let tag_reader = tag.clone();
                let h2 = std::thread::spawn(move || {
                    for _ in 0..50 {
                        assert_eq!(st2.get_config_warnings(), vec![tag_reader.clone()]);
                        assert_eq!(st2.config_load_error(), format!("err-{tag_reader}"));
                        assert!(st2.current().is_some());
                    }
                });
                h2.join().unwrap();
                assert_eq!(st.config_load_error(), format!("err-{tag}"));
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
}

#[test]
fn extra_concurrent_reads_and_stores_on_one_config_state() {
    let st = Arc::new(ConfigState::new());
    let mut handles = Vec::new();
    for t in 0..8usize {
        let st = st.clone();
        handles.push(std::thread::spawn(move || {
            for i in 0..200 {
                let c = Config {
                    max_retries: (t * 1000 + i) as i64,
                    upstream: format!("http://{t}/{i}"),
                    ..Config::default()
                };
                st.store(c);
                let snap = st.current().unwrap();
                // Every stored Config is internally consistent (atomic Arc swap, never torn).
                assert!(snap.upstream.starts_with("http://"));
                assert!(snap.max_retries >= 0);
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    assert!(st.current().is_some());
}

#[test]
fn test_model_max_output_and_response_api_inheritance_and_removed_key() {
    assert_eq!(DEFAULT_MAX_OUTPUT_TOKEN, 131072);
    let raw = r#"{
        "upstream":"http://u",
        "preferNativeProtocol":true,
        "lazyApply":{"responseAPI_URL":"https://la-native.example.com/v1","maxOutputToken":128000},
        "routes":[
            {"pattern":"inherit","url_response_api":"https://legacy-ignored.example.com"},
            {"pattern":"override","responseAPI_URL":"https://local-native.example.com","maxOutputToken":64000},
            {"pattern":"off","responseAPI_URL":"","maxOutputToken":null},
            {"pattern":"optout","noLazyApply":true},
            {"pattern":"nullmot","maxOutputToken":null}
        ],
        "classifier_route":{},
        "fast_route":{"responseAPI_URL":""},
        "multimodal_fallback":{"noLazyApply":true,"maxOutputToken":32000},
        "search_fallback":{}
    }"#;
    let (c, warns) = parse_config(raw.as_bytes()).expect("valid config");
    assert!(warns.is_empty());
    assert!(c.prefer_native_protocol);

    let r0 = &c.routes[0];
    assert_eq!(r0.response_api_url, "https://la-native.example.com/v1");
    assert_eq!(
        model_response_api_url(Some(&c), r0),
        "https://la-native.example.com/v1"
    );
    assert_eq!(model_max_output_token(Some(&c), r0), 128000);
    let ser0 = serde_json::to_value(r0).unwrap();
    assert!(
        ser0.get("url_response_api").is_none(),
        "legacy url_response_api must not serialize"
    );
    assert!(
        !ROUTE_TAGS.contains(&"url_response_api"),
        "ROUTE_TAGS must not list removed key"
    );

    let r1 = &c.routes[1];
    assert_eq!(
        model_response_api_url(Some(&c), r1),
        "https://local-native.example.com"
    );
    assert_eq!(model_max_output_token(Some(&c), r1), 64000);

    let r2 = &c.routes[2];
    assert_eq!(
        model_response_api_url(Some(&c), r2),
        "",
        "explicit empty responseAPI_URL blocks lazyApply inheritance"
    );
    assert_eq!(
        model_max_output_token(Some(&c), r2),
        128000,
        "null maxOutputToken inherits lazyApply"
    );

    let r3 = &c.routes[3];
    assert_eq!(model_response_api_url(Some(&c), r3), "");
    assert_eq!(
        model_max_output_token(Some(&c), r3),
        DEFAULT_MAX_OUTPUT_TOKEN
    );

    let r4 = &c.routes[4];
    assert_eq!(
        model_response_api_url(Some(&c), r4),
        "https://la-native.example.com/v1"
    );
    assert_eq!(model_max_output_token(Some(&c), r4), 128000);

    let cr = c.classifier_route.as_ref().unwrap();
    assert_eq!(
        model_response_api_url(Some(&c), cr),
        "https://la-native.example.com/v1"
    );
    assert_eq!(model_max_output_token(Some(&c), cr), 128000);

    let fr = c.fast_route.as_ref().unwrap();
    assert_eq!(model_response_api_url(Some(&c), fr), "");
    assert_eq!(model_max_output_token(Some(&c), fr), 128000);

    let mf = c.multimodal_fallback.as_ref().unwrap();
    assert_eq!(model_response_api_url(Some(&c), mf), "");
    assert_eq!(model_max_output_token(Some(&c), mf), 32000);

    let sf = c.search_fallback.as_ref().unwrap();
    assert_eq!(
        model_response_api_url(Some(&c), sf),
        "https://la-native.example.com/v1"
    );
    assert_eq!(model_max_output_token(Some(&c), sf), 128000);

    // Untracked presence (programmatic struct literals) resolves by nonzero local values.
    let untracked = RouteRule {
        response_api_url: "https://u.example.com/v1".to_string(),
        max_output_token: Some(55555),
        ..Default::default()
    };
    assert_eq!(
        model_response_api_url(Some(&c), &untracked),
        "https://u.example.com/v1"
    );
    assert_eq!(model_max_output_token(Some(&c), &untracked), 55555);
    let untracked_empty = RouteRule::default();
    assert_eq!(
        model_response_api_url(Some(&c), &untracked_empty),
        "https://la-native.example.com/v1"
    );
    assert_eq!(model_max_output_token(Some(&c), &untracked_empty), 128000);

    for bad_model_doc in [
        r#"{"upstream":"http://u","lazyApply":{"maxOutputToken":0}}"#,
        r#"{"upstream":"http://u","lazyApply":{"maxOutputToken":-5}}"#,
        r#"{"upstream":"http://u","routes":[{"pattern":"a","maxOutputToken":0}]}"#,
        r#"{"upstream":"http://u","routes":[{"pattern":"a","maxOutputToken":-1}]}"#,
        r#"{"upstream":"http://u","classifier_route":{"maxOutputToken":0}}"#,
        r#"{"upstream":"http://u","fast_route":{"maxOutputToken":-10}}"#,
        r#"{"upstream":"http://u","multimodal_fallback":{"maxOutputToken":0}}"#,
        r#"{"upstream":"http://u","search_fallback":{"maxOutputToken":-100}}"#,
    ] {
        let err = parse_config(bad_model_doc.as_bytes())
            .expect_err(bad_model_doc)
            .to_string();
        assert!(
            err.contains("maxOutputToken must be a positive integer"),
            "{bad_model_doc}: {err}"
        );
    }

    // Type errors for non-integer maxOutputToken.
    for type_doc in [
        r#"{"upstream":"http://u","routes":[{"pattern":"a","maxOutputToken":"128k"}]}"#,
        r#"{"upstream":"http://u","routes":[{"pattern":"a","maxOutputToken":1.5}]}"#,
        r#"{"upstream":"http://u","lazyApply":{"maxOutputToken":"x"}}"#,
    ] {
        assert!(
            parse_config(type_doc.as_bytes()).is_err(),
            "must reject {type_doc}"
        );
    }

    // Top-level preferNativeProtocol rejects wrong JSON types.
    assert!(parse_config(br#"{"preferNativeProtocol":"yes"}"#).is_err());
    assert!(
        !parse_config(br#"{"preferNativeProtocol":null}"#)
            .unwrap()
            .0
            .prefer_native_protocol
    );
}
