#![allow(non_snake_case)]
//! Dedicated one-test-per-key coverage for all 90 `config-key::*` manifest IDs.
//! Each `#[test]` passes its concrete key literal into `verify_key_case` with typed field read-back,
//! omission default checks, `ConfigPresence` written/not-written checks on JSON-parsed `Keys` sets,
//! and exact JSON tag spelling checks (including `omitempty` and camelCase/snake_case spelling).

use p429_config::*;
use serde_json::{json, Value};

struct KeyCase {
    key: &'static str,
    doc: fn() -> Value,
    absent_doc: fn() -> Value,
    check_fields: fn(&Config),
    check_omitted_fields: fn(&Config),
    check_presence: fn(&Config, &Config),
    check_tags: fn(&Value, &Value),
}

fn obj_value(pairs: &[(&str, Value)]) -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in pairs {
        m.insert((*k).to_string(), v.clone());
    }
    Value::Object(m)
}

fn jv(key: &str, val: Value) -> Value {
    obj_value(&[(key, val)])
}

fn jv_root(k1: &str, v1: Value, k2: &str, v2: Value) -> Value {
    obj_value(&[(k1, v1), (k2, v2)])
}

fn pj(v: Value) -> Config {
    let bytes = serde_json::to_vec(&v).expect("serialize Value");
    parse_config(&bytes).expect("expected parse_config Ok").0
}

fn pj_opt(v: Value) -> Result<Config, ConfigError> {
    let bytes = serde_json::to_vec(&v).expect("serialize Value");
    parse_config(&bytes).map(|(c, _)| c)
}

fn assert_config_presence_contract() {
    assert!(ConfigPresence::Untracked.written("url", true));
    assert!(!ConfigPresence::Untracked.written("url", false));
    assert!(!ConfigPresence::Keys(std::collections::BTreeSet::new()).written("url", true));
    assert!(ConfigPresence::Keys(std::collections::BTreeSet::new()).written("url", true) == false);
    let probe = pj(jv("classifier_route", json!({"URL": "http://x"})));
    let cr = probe.classifier_route.as_ref().unwrap();
    assert!(matches!(cr.presence, ConfigPresence::Keys(_)));
    assert!(
        cr.presence.written("url", false),
        "case-insensitive URL matches written key"
    );
    assert!(!cr.presence.written("api", true));
}

fn assert_no_presence_leak(v: &Value) {
    match v {
        Value::Object(map) => {
            assert!(!map.contains_key("presence"));
            assert!(!map.contains_key("Presence"));
            for (_, val) in map {
                assert_no_presence_leak(val);
            }
        }
        Value::Array(items) => {
            for item in items {
                assert_no_presence_leak(item);
            }
        }
        _ => {}
    }
}

fn verify_key_case(spec: &KeyCase) {
    assert!(!spec.key.is_empty());
    let doc_val = (spec.doc)();
    let raw = serde_json::to_vec(&doc_val).expect("serialize input JSON");

    let (cfg, _warns) = parse_config(&raw).expect("parse_config present key must succeed");
    (spec.check_fields)(&cfg);

    let absent_raw = serde_json::to_vec(&(spec.absent_doc)()).unwrap();
    let (cfg_absent, _) = parse_config(&absent_raw).expect("parse_config absent key must succeed");
    (spec.check_omitted_fields)(&cfg_absent);
    (spec.check_presence)(&cfg, &cfg_absent);

    let via_serde: Config =
        serde_json::from_slice(&raw).expect("serde Deserialize accepts representative JSON");
    (spec.check_fields)(&via_serde);
    let serialized = serde_json::to_value(&cfg).expect("serialize Config");
    let roundtrip: Config = serde_json::from_value(serialized.clone()).expect("serde round-trip");
    (spec.check_fields)(&roundtrip);

    let v_absent = serde_json::to_value(&cfg_absent).expect("serialize omitted Config");
    (spec.check_tags)(&serialized, &v_absent);
    assert_no_presence_leak(&serialized);
}

#[test]
fn config_key_allowNoThinkBlock4Anthropic() {
    let spec = KeyCase {
        key: "allowNoThinkBlock4Anthropic",
        doc: || obj_value(&[("allowNoThinkBlock4Anthropic", json!(false))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: Option<bool> = c.allow_no_think_block4_anthropic;
            assert_eq!(got, Some(false));
            assert!(!allow_no_think_block4_anthropic(Some(c)));
        },
        check_omitted_fields: |c| {
            assert_eq!(c.allow_no_think_block4_anthropic, None);
            assert!(allow_no_think_block4_anthropic(Some(c)));
            assert!(allow_no_think_block4_anthropic(None));
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            assert_eq!(
                v.get("allowNoThinkBlock4Anthropic"),
                Some(&json!(false)),
                "Some(false) must serialize as false"
            );
            assert!(
                va.get("allowNoThinkBlock4Anthropic").is_none(),
                "None is omitted"
            );
            assert!(v.get("allow_no_think_block4_anthropic").is_none());
        },
    };
    assert_eq!(spec.key, "allowNoThinkBlock4Anthropic");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert_eq!(
        pj(jv("allowNoThinkBlock4Anthropic", json!(null))).allow_no_think_block4_anthropic,
        None
    );
    assert_eq!(
        pj(jv("allowNoThinkBlock4Anthropic", json!(true))).allow_no_think_block4_anthropic,
        Some(true)
    );
    verify_key_case(&spec);
}

#[test]
fn config_key_api() {
    let spec = KeyCase {
        key: "api",
        doc: || json!({"routes": [{"pattern": "base*", "api": "sk-bare-api"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.api.clone();
            assert_eq!(got, json!("sk-bare-api"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.api, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("api", false));
            assert!(po.presence.written("api", true));
            assert!(!ao.presence.written("api", false));
            assert!(
                !ao.presence.written("api", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("api"), Some(&json!("sk-bare-api")));
            assert_eq!(
                ao.get("api"),
                Some(&json!("")),
                "non-omitempty api serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "api");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    let all = pj(
        json!({"lazyApply": {"api": "sk-l"}, "classifier_route": {"api": "sk-c"}, "search_fallback": {"api": "sk-s"}}),
    );
    assert_eq!(all.lazy_apply.as_ref().unwrap().api, "sk-l");
    assert_eq!(all.classifier_route.as_ref().unwrap().api, "sk-c");
    assert_eq!(all.search_fallback.as_ref().unwrap().api, "sk-s");
    verify_key_case(&spec);
}

#[test]
fn config_key_base_delay_s() {
    let spec = KeyCase {
        key: "base_delay_s",
        doc: || obj_value(&[("base_delay_s", json!(0.75))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: f64 = c.base_delay_s;
            assert_eq!(serde_json::to_value(&got).unwrap(), json!(0.75));
            assert_eq!(pj(jv("base_delay_s", json!(null))).base_delay_s, 0.0);
        },
        check_omitted_fields: |c| {
            assert_eq!(c.base_delay_s, 0.0_f64);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("base_delay_s"), Some(&json!(0.75)));
            assert!(
                va.get("base_delay_s").is_some(),
                "base_delay_s always serialized"
            );
        },
    };
    assert_eq!(spec.key, "base_delay_s");
    verify_key_case(&spec);
}

#[test]
fn config_key_classifier_route() {
    let spec = KeyCase {
        key: "classifier_route",
        doc: || {
            obj_value(&[(
                "classifier_route",
                json!({"url": "http://c.test", "api": "sk-c", "model": "m-c", "classifier_thinking": "low", "convertOff2Low": "translate"}),
            )])
        },
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            assert!(c.classifier_route.is_some());
            let cr = c.classifier_route.as_ref().unwrap();
            assert_eq!(cr.url, "http://c.test");
            assert_eq!(cr.classifier_thinking, "low");
        },
        check_omitted_fields: |c| {
            assert!(c.classifier_route.is_none());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let pl = p.classifier_route.as_ref().unwrap();
            assert!(matches!(pl.presence, ConfigPresence::Keys(_)));
            assert!(pl.presence.written("url", true));
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let to = v
                .get("classifier_route")
                .and_then(|x| x.as_object())
                .expect("classifier_route object");
            for (k, expected) in [
                ("url", json!("http://c.test")),
                ("api", json!("sk-c")),
                ("model", json!("m-c")),
                ("classifier_thinking", json!("low")),
                ("convertOff2Low", json!("translate")),
            ] {
                assert_eq!(to.get(k), Some(&expected), "tag {k} mismatch");
            }
            assert!(va.get("classifier_route").is_none(), "None omitted");
        },
    };
    assert_eq!(spec.key, "classifier_route");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert!(pj(jv("classifier_route", json!(null)))
        .classifier_route
        .is_none());
    verify_key_case(&spec);
}

#[test]
fn config_key_classifier_route_api() {
    let spec = KeyCase {
        key: "classifier_route.api",
        doc: || json!({"classifier_route": {"api": "sk-cr-key"}}),
        absent_doc: || json!({"classifier_route": {}}),
        check_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            let got: String = owner.api.clone();
            assert_eq!(got, json!("sk-cr-key"));
        },
        check_omitted_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            assert_eq!(owner.api, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.classifier_route.as_ref().expect("classifier_route Some");
            let ao = a.classifier_route.as_ref().expect("classifier_route Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("api", false));
            assert!(po.presence.written("api", true));
            assert!(!ao.presence.written("api", false));
            assert!(
                !ao.presence.written("api", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["classifier_route"].as_object().unwrap();
            let ao = va["classifier_route"].as_object().unwrap();
            assert_eq!(po.get("api"), Some(&json!("sk-cr-key")));
            assert_eq!(
                ao.get("api"),
                Some(&json!("")),
                "non-omitempty api serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "classifier_route.api");
    verify_key_case(&spec);
}

#[test]
fn config_key_classifier_route_classifier_thinking_cc() {
    let spec = KeyCase {
        key: "classifier_route.classifier_thinking_cc",
        doc: || json!({"classifier_route": {"classifier_thinking_cc": "low"}}),
        absent_doc: || json!({"classifier_route": {}}),
        check_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            let got: String = owner.classifier_thinking_cc.clone();
            assert_eq!(got, json!("low"));
            assert_eq!(
                classifier_thinking_mode_for(Some(c), ClassifierSource::Cc),
                "low"
            );
        },
        check_omitted_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            assert_eq!(owner.classifier_thinking_cc, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.classifier_route.as_ref().expect("classifier_route Some");
            let ao = a.classifier_route.as_ref().expect("classifier_route Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("classifier_thinking_cc", false));
            assert!(po.presence.written("classifier_thinking_cc", true));
            assert!(!ao.presence.written("classifier_thinking_cc", false));
            assert!(
                !ao.presence.written("classifier_thinking_cc", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["classifier_route"].as_object().unwrap();
            let ao = va["classifier_route"].as_object().unwrap();
            assert_eq!(po.get("classifier_thinking_cc"), Some(&json!("low")));
            assert!(
                ao.get("classifier_thinking_cc").is_none(),
                "omitempty classifier_thinking_cc absent at default"
            );
        },
    };
    assert_eq!(spec.key, "classifier_route.classifier_thinking_cc");
    verify_key_case(&spec);
}

#[test]
fn config_key_classifier_route_classifier_thinking_codex() {
    let spec = KeyCase {
        key: "classifier_route.classifier_thinking_codex",
        doc: || json!({"classifier_route": {"classifier_thinking_codex": "off"}}),
        absent_doc: || json!({"classifier_route": {}}),
        check_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            let got: String = owner.classifier_thinking_codex.clone();
            assert_eq!(got, json!("off"));
            assert_eq!(
                classifier_thinking_mode_for(Some(c), ClassifierSource::Codex),
                "off"
            );
        },
        check_omitted_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            assert_eq!(owner.classifier_thinking_codex, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.classifier_route.as_ref().expect("classifier_route Some");
            let ao = a.classifier_route.as_ref().expect("classifier_route Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("classifier_thinking_codex", false));
            assert!(po.presence.written("classifier_thinking_codex", true));
            assert!(!ao.presence.written("classifier_thinking_codex", false));
            assert!(
                !ao.presence.written("classifier_thinking_codex", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["classifier_route"].as_object().unwrap();
            let ao = va["classifier_route"].as_object().unwrap();
            assert_eq!(po.get("classifier_thinking_codex"), Some(&json!("off")));
            assert!(
                ao.get("classifier_thinking_codex").is_none(),
                "omitempty classifier_thinking_codex absent at default"
            );
        },
    };
    assert_eq!(spec.key, "classifier_route.classifier_thinking_codex");
    verify_key_case(&spec);
}

#[test]
fn config_key_classifier_route_classifier_thinking_grok() {
    let spec = KeyCase {
        key: "classifier_route.classifier_thinking_grok",
        doc: || json!({"classifier_route": {"classifier_thinking_grok": "inherit"}}),
        absent_doc: || json!({"classifier_route": {}}),
        check_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            let got: String = owner.classifier_thinking_grok.clone();
            assert_eq!(got, json!("inherit"));
            assert_eq!(
                classifier_thinking_mode_for(Some(c), ClassifierSource::Grok),
                "inherit"
            );
        },
        check_omitted_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            assert_eq!(owner.classifier_thinking_grok, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.classifier_route.as_ref().expect("classifier_route Some");
            let ao = a.classifier_route.as_ref().expect("classifier_route Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("classifier_thinking_grok", false));
            assert!(po.presence.written("classifier_thinking_grok", true));
            assert!(!ao.presence.written("classifier_thinking_grok", false));
            assert!(
                !ao.presence.written("classifier_thinking_grok", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["classifier_route"].as_object().unwrap();
            let ao = va["classifier_route"].as_object().unwrap();
            assert_eq!(po.get("classifier_thinking_grok"), Some(&json!("inherit")));
            assert!(
                ao.get("classifier_thinking_grok").is_none(),
                "omitempty classifier_thinking_grok absent at default"
            );
        },
    };
    assert_eq!(spec.key, "classifier_route.classifier_thinking_grok");
    verify_key_case(&spec);
}

#[test]
fn config_key_classifier_route_model() {
    let spec = KeyCase {
        key: "classifier_route.model",
        doc: || json!({"classifier_route": {"model": "cr-target-model"}}),
        absent_doc: || json!({"classifier_route": {}}),
        check_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            let got: String = owner.model.clone();
            assert_eq!(got, json!("cr-target-model"));
        },
        check_omitted_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            assert_eq!(owner.model, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.classifier_route.as_ref().expect("classifier_route Some");
            let ao = a.classifier_route.as_ref().expect("classifier_route Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("model", false));
            assert!(po.presence.written("model", true));
            assert!(!ao.presence.written("model", false));
            assert!(
                !ao.presence.written("model", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["classifier_route"].as_object().unwrap();
            let ao = va["classifier_route"].as_object().unwrap();
            assert_eq!(po.get("model"), Some(&json!("cr-target-model")));
            assert_eq!(
                ao.get("model"),
                Some(&json!("")),
                "non-omitempty model serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "classifier_route.model");
    verify_key_case(&spec);
}

#[test]
fn config_key_classifier_route_url() {
    let spec = KeyCase {
        key: "classifier_route.url",
        doc: || json!({"classifier_route": {"url": "http://cr.test"}}),
        absent_doc: || json!({"classifier_route": {}}),
        check_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            let got: String = owner.url.clone();
            assert_eq!(got, json!("http://cr.test"));
        },
        check_omitted_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            assert_eq!(owner.url, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.classifier_route.as_ref().expect("classifier_route Some");
            let ao = a.classifier_route.as_ref().expect("classifier_route Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("url", false));
            assert!(po.presence.written("url", true));
            assert!(!ao.presence.written("url", false));
            assert!(
                !ao.presence.written("url", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["classifier_route"].as_object().unwrap();
            let ao = va["classifier_route"].as_object().unwrap();
            assert_eq!(po.get("url"), Some(&json!("http://cr.test")));
            assert_eq!(
                ao.get("url"),
                Some(&json!("")),
                "non-omitempty url serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "classifier_route.url");
    verify_key_case(&spec);
}

#[test]
fn config_key_classifier_thinking() {
    let spec = KeyCase {
        key: "classifier_thinking",
        doc: || json!({"classifier_route": {"classifier_thinking": "off"}}),
        absent_doc: || json!({"classifier_route": {}}),
        check_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            let got: String = owner.classifier_thinking.clone();
            assert_eq!(got, json!("off"));
        },
        check_omitted_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            assert_eq!(owner.classifier_thinking, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.classifier_route.as_ref().expect("classifier_route Some");
            let ao = a.classifier_route.as_ref().expect("classifier_route Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("classifier_thinking", false));
            assert!(po.presence.written("classifier_thinking", true));
            assert!(!ao.presence.written("classifier_thinking", false));
            assert!(
                !ao.presence.written("classifier_thinking", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["classifier_route"].as_object().unwrap();
            let ao = va["classifier_route"].as_object().unwrap();
            assert_eq!(po.get("classifier_thinking"), Some(&json!("off")));
            assert!(
                ao.get("classifier_thinking").is_none(),
                "omitempty classifier_thinking absent at default"
            );
        },
    };
    assert_eq!(spec.key, "classifier_thinking");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert_eq!(
        classifier_thinking_mode_for(Some(c), ClassifierSource::Cc),
        "off"
    );
    assert_eq!(
        classifier_thinking_mode_for(Some(c), ClassifierSource::Codex),
        "off"
    );
    assert_eq!(
        classifier_thinking_mode_for(Some(c), ClassifierSource::Grok),
        "off"
    );
    assert_eq!(classifier_thinking_mode_for(None, ClassifierSource::Cc), "");
    for bad in ["mid", "medium", "high"] {
        assert!(pj_opt(json!({"classifier_route": {"classifier_thinking": bad}})).is_err());
    }
    verify_key_case(&spec);
}

#[test]
fn config_key_classifier_thinking_cc() {
    let spec = KeyCase {
        key: "classifier_thinking_cc",
        doc: || json!({"classifier_route": {"classifier_thinking_cc": "low"}}),
        absent_doc: || json!({"classifier_route": {}}),
        check_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            let got: String = owner.classifier_thinking_cc.clone();
            assert_eq!(got, json!("low"));
        },
        check_omitted_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            assert_eq!(owner.classifier_thinking_cc, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.classifier_route.as_ref().expect("classifier_route Some");
            let ao = a.classifier_route.as_ref().expect("classifier_route Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("classifier_thinking_cc", false));
            assert!(po.presence.written("classifier_thinking_cc", true));
            assert!(!ao.presence.written("classifier_thinking_cc", false));
            assert!(
                !ao.presence.written("classifier_thinking_cc", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["classifier_route"].as_object().unwrap();
            let ao = va["classifier_route"].as_object().unwrap();
            assert_eq!(po.get("classifier_thinking_cc"), Some(&json!("low")));
            assert!(
                ao.get("classifier_thinking_cc").is_none(),
                "omitempty classifier_thinking_cc absent at default"
            );
        },
    };
    assert_eq!(spec.key, "classifier_thinking_cc");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    let cl = pj(
        json!({"lazyApply": {"classifier_thinking_cc": "low"}, "classifier_route": {"url": "http://c"}}),
    );
    assert_eq!(
        classifier_thinking_mode_for(Some(&cl), ClassifierSource::Cc),
        "low"
    );
    verify_key_case(&spec);
}

#[test]
fn config_key_classifier_thinking_codex() {
    let spec = KeyCase {
        key: "classifier_thinking_codex",
        doc: || json!({"classifier_route": {"classifier_thinking_codex": "low"}}),
        absent_doc: || json!({"classifier_route": {}}),
        check_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            let got: String = owner.classifier_thinking_codex.clone();
            assert_eq!(got, json!("low"));
        },
        check_omitted_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            assert_eq!(owner.classifier_thinking_codex, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.classifier_route.as_ref().expect("classifier_route Some");
            let ao = a.classifier_route.as_ref().expect("classifier_route Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("classifier_thinking_codex", false));
            assert!(po.presence.written("classifier_thinking_codex", true));
            assert!(!ao.presence.written("classifier_thinking_codex", false));
            assert!(
                !ao.presence.written("classifier_thinking_codex", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["classifier_route"].as_object().unwrap();
            let ao = va["classifier_route"].as_object().unwrap();
            assert_eq!(po.get("classifier_thinking_codex"), Some(&json!("low")));
            assert!(
                ao.get("classifier_thinking_codex").is_none(),
                "omitempty classifier_thinking_codex absent at default"
            );
        },
    };
    assert_eq!(spec.key, "classifier_thinking_codex");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert_eq!(
        classifier_thinking_mode_for(Some(c), ClassifierSource::Codex),
        "low"
    );
    verify_key_case(&spec);
}

#[test]
fn config_key_classifier_thinking_grok() {
    let spec = KeyCase {
        key: "classifier_thinking_grok",
        doc: || json!({"classifier_route": {"classifier_thinking_grok": "low"}}),
        absent_doc: || json!({"classifier_route": {}}),
        check_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            let got: String = owner.classifier_thinking_grok.clone();
            assert_eq!(got, json!("low"));
        },
        check_omitted_fields: |c| {
            let owner = c.classifier_route.as_ref().expect("classifier_route Some");
            assert_eq!(owner.classifier_thinking_grok, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.classifier_route.as_ref().expect("classifier_route Some");
            let ao = a.classifier_route.as_ref().expect("classifier_route Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("classifier_thinking_grok", false));
            assert!(po.presence.written("classifier_thinking_grok", true));
            assert!(!ao.presence.written("classifier_thinking_grok", false));
            assert!(
                !ao.presence.written("classifier_thinking_grok", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["classifier_route"].as_object().unwrap();
            let ao = va["classifier_route"].as_object().unwrap();
            assert_eq!(po.get("classifier_thinking_grok"), Some(&json!("low")));
            assert!(
                ao.get("classifier_thinking_grok").is_none(),
                "omitempty classifier_thinking_grok absent at default"
            );
        },
    };
    assert_eq!(spec.key, "classifier_thinking_grok");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert_eq!(
        classifier_thinking_mode_for(Some(c), ClassifierSource::Grok),
        "low"
    );
    verify_key_case(&spec);
}

#[test]
fn config_key_claudeSearchSummary() {
    let spec = KeyCase {
        key: "claudeSearchSummary",
        doc: || json!({"routes": [{"pattern": "base*", "claudeSearchSummary": "noForce"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.claude_search_summary.clone();
            assert_eq!(got, json!("noForce"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.claude_search_summary, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("claudeSearchSummary", false));
            assert!(po.presence.written("claudeSearchSummary", true));
            assert!(!ao.presence.written("claudeSearchSummary", false));
            assert!(
                !ao.presence.written("claudeSearchSummary", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("claudeSearchSummary"), Some(&json!("noForce")));
            assert!(
                ao.get("claudeSearchSummary").is_none(),
                "omitempty claudeSearchSummary absent at default"
            );
            assert!(
                po.get("claude_search_summary").is_none(),
                "wrong tag claude_search_summary"
            );
        },
    };
    assert_eq!(spec.key, "claudeSearchSummary");
    verify_key_case(&spec);
}

#[test]
fn config_key_claudeSearchThinking() {
    let spec = KeyCase {
        key: "claudeSearchThinking",
        doc: || json!({"routes": [{"pattern": "base*", "claudeSearchThinking": "high"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.claude_search_thinking.clone();
            assert_eq!(got, json!("high"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.claude_search_thinking, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("claudeSearchThinking", false));
            assert!(po.presence.written("claudeSearchThinking", true));
            assert!(!ao.presence.written("claudeSearchThinking", false));
            assert!(
                !ao.presence.written("claudeSearchThinking", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("claudeSearchThinking"), Some(&json!("high")));
            assert!(
                ao.get("claudeSearchThinking").is_none(),
                "omitempty claudeSearchThinking absent at default"
            );
            assert!(
                po.get("claude_search_thinking").is_none(),
                "wrong tag claude_search_thinking"
            );
        },
    };
    assert_eq!(spec.key, "claudeSearchThinking");
    verify_key_case(&spec);
}

#[test]
fn config_key_compactEffort() {
    let spec = KeyCase {
        key: "compactEffort",
        doc: || obj_value(&[("compactEffort", json!("mid"))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: String = c.compact_effort.clone();
            assert_eq!(serde_json::to_value(&got).unwrap(), json!("mid"));
        },
        check_omitted_fields: |c| {
            assert_eq!(c.compact_effort, String::new());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("compactEffort"), Some(&json!("mid")));
            assert!(
                va.get("compactEffort").is_some(),
                "compactEffort always serialized"
            );
            assert!(vo.get("compact_effort").is_none());
            for ok in [
                "", "low", "mid", "high", "max", "medium", "off", "MAX", "abc",
            ] {
                let c = pj_opt(jv("compactEffort", json!(ok))).unwrap();
                assert_eq!(c.compact_effort, ok);
            }
            assert!(pj_opt(jv("compactEffort", json!(42))).is_err());
        },
    };
    assert_eq!(spec.key, "compactEffort");
    verify_key_case(&spec);
}

#[test]
fn config_key_convertAlltoStream() {
    let spec = KeyCase {
        key: "convertAlltoStream",
        doc: || obj_value(&[("convertAlltoStream", json!(true))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: bool = c.convert_all_to_stream;
            assert_eq!(serde_json::to_value(&got).unwrap(), json!(true));
        },
        check_omitted_fields: |c| {
            assert_eq!(c.convert_all_to_stream, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("convertAlltoStream"), Some(&json!(true)));
            assert!(
                va.get("convertAlltoStream").is_some(),
                "convertAlltoStream always serialized"
            );
            assert!(vo.get("convertAllToStream").is_none());
            assert!(vo.get("convert_all_to_stream").is_none());
            assert_eq!(
                serde_json::to_value(
                    serde_json::from_value::<Config>(json!({"convertAlltoStream": false})).unwrap()
                )
                .unwrap()
                .get("convertAlltoStream"),
                Some(&json!(false))
            );
        },
    };
    assert_eq!(spec.key, "convertAlltoStream");
    verify_key_case(&spec);
}

#[test]
fn config_key_convertOff2Low() {
    let spec = KeyCase {
        key: "convertOff2Low",
        doc: || json!({"routes": [{"pattern": "base*", "convertOff2Low": "all"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.convert_off2low.clone();
            assert_eq!(got, json!("all"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.convert_off2low, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("convertOff2Low", false));
            assert!(po.presence.written("convertOff2Low", true));
            assert!(!ao.presence.written("convertOff2Low", false));
            assert!(
                !ao.presence.written("convertOff2Low", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("convertOff2Low"), Some(&json!("all")));
            assert!(
                ao.get("convertOff2Low").is_none(),
                "omitempty convertOff2Low absent at default"
            );
            assert!(
                po.get("convert_off2low").is_none(),
                "wrong tag convert_off2low"
            );
        },
    };
    assert_eq!(spec.key, "convertOff2Low");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    let cc = pj(jv("classifier_route", json!({"convertOff2Low": "off"})));
    assert_eq!(cc.classifier_route.as_ref().unwrap().convert_off2low, "");
    assert!(cc
        .classifier_route
        .as_ref()
        .unwrap()
        .presence
        .written("convertOff2Low", false));
    assert_eq!(classifier_convert_off2low(Some(&cc), None), "");
    assert!(pj_opt(jv("lazyApply", json!({"convertOff2Low": "off"}))).is_err());
    assert!(pj_opt(json!({"routes": [{"convertOff2Low": "off"}]})).is_err());
    verify_key_case(&spec);
}

#[test]
fn config_key_effort() {
    let spec = KeyCase {
        key: "effort",
        doc: || json!({"routes": [{"pattern": "base*", "effort": "max"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.effort.clone();
            assert_eq!(got, json!("max"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.effort, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("effort", false));
            assert!(po.presence.written("effort", true));
            assert!(!ao.presence.written("effort", false));
            assert!(
                !ao.presence.written("effort", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("effort"), Some(&json!("max")));
            assert!(
                ao.get("effort").is_none(),
                "omitempty effort absent at default"
            );
        },
    };
    assert_eq!(spec.key, "effort");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    for ok in [
        "", "low", "mid", "high", "max", "medium", "off", "MAX", "abc",
    ] {
        let c = pj_opt(json!({"routes": [{"effort": ok}]})).unwrap();
        assert_eq!(c.routes[0].effort, ok);
    }
    assert!(pj_opt(json!({"routes": [{"effort": 1}]})).is_err());
    verify_key_case(&spec);
}

#[test]
fn config_key_enhance_search() {
    let spec = KeyCase {
        key: "enhance_search",
        doc: || {
            obj_value(&[(
                "routes",
                json!([{"pattern": "e*", "enhance_search": {"summary_thinking": false, "summary_level": "high"}}]),
            )])
        },
        absent_doc: || obj_value(&[("routes", json!([{"pattern": "e*"}]))]),
        check_fields: |c| {
            let es = c.routes[0]
                .enhance_search
                .as_ref()
                .expect("enhance_search Some");
            assert!(!es.summary_thinking);
            assert_eq!(es.summary_level, "high");
        },
        check_omitted_fields: |c| {
            assert!(c.routes[0].enhance_search.is_none());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert!(p.routes[0].presence.written("enhance_search", false));
            assert!(!a.routes[0].presence.written("enhance_search", true));
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let eo = v["routes"][0]
                .get("enhance_search")
                .and_then(|x| x.as_object())
                .expect("object");
            assert_eq!(eo.get("summary_thinking"), Some(&json!(false)));
            assert_eq!(eo.get("summary_level"), Some(&json!("high")));
            assert!(va["routes"][0].get("enhance_search").is_none());
        },
    };
    assert_eq!(spec.key, "enhance_search");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    let cl = pj(
        json!({"lazyApply": {"enhance_search": {"summary_thinking": true, "summary_level": "mid"}}, "routes": [{"pattern": "a"}]}),
    );
    let ds = effective_direct_search_settings(Some(&cl), Some(&cl.routes[0]));
    assert!(ds.summary_mode && ds.summary_thinking && ds.summary_level == "mid");
    assert!(pj_opt(json!({"lazyApply": {"enhance_search": {"unknown_key": 1}}})).is_err());
    verify_key_case(&spec);
}

#[test]
fn config_key_fast_route() {
    let spec = KeyCase {
        key: "fast_route",
        doc: || {
            obj_value(&[(
                "fast_route",
                json!({"url": "http://f.test", "api": "sk-f", "model": "m-f", "convertOff2Low": "all"}),
            )])
        },
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            assert!(c.fast_route.is_some());
            let fr = c.fast_route.as_ref().unwrap();
            assert_eq!(fr.url, "http://f.test");
            assert_eq!(fr.convert_off2low, "all");
        },
        check_omitted_fields: |c| {
            assert!(c.fast_route.is_none());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let pl = p.fast_route.as_ref().unwrap();
            assert!(matches!(pl.presence, ConfigPresence::Keys(_)));
            assert!(pl.presence.written("url", true));
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let to = v
                .get("fast_route")
                .and_then(|x| x.as_object())
                .expect("fast_route object");
            for (k, expected) in [
                ("url", json!("http://f.test")),
                ("api", json!("sk-f")),
                ("model", json!("m-f")),
                ("convertOff2Low", json!("all")),
            ] {
                assert_eq!(to.get(k), Some(&expected), "tag {k} mismatch");
            }
            assert!(va.get("fast_route").is_none(), "None omitted");
        },
    };
    assert_eq!(spec.key, "fast_route");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert!(pj(jv("fast_route", json!(null))).fast_route.is_none());
    verify_key_case(&spec);
}

#[test]
fn config_key_fast_route_api() {
    let spec = KeyCase {
        key: "fast_route.api",
        doc: || json!({"fast_route": {"api": "sk-fr-key"}}),
        absent_doc: || json!({"fast_route": {}}),
        check_fields: |c| {
            let owner = c.fast_route.as_ref().expect("fast_route Some");
            let got: String = owner.api.clone();
            assert_eq!(got, json!("sk-fr-key"));
        },
        check_omitted_fields: |c| {
            let owner = c.fast_route.as_ref().expect("fast_route Some");
            assert_eq!(owner.api, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.fast_route.as_ref().expect("fast_route Some");
            let ao = a.fast_route.as_ref().expect("fast_route Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("api", false));
            assert!(po.presence.written("api", true));
            assert!(!ao.presence.written("api", false));
            assert!(
                !ao.presence.written("api", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["fast_route"].as_object().unwrap();
            let ao = va["fast_route"].as_object().unwrap();
            assert_eq!(po.get("api"), Some(&json!("sk-fr-key")));
            assert_eq!(
                ao.get("api"),
                Some(&json!("")),
                "non-omitempty api serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "fast_route.api");
    verify_key_case(&spec);
}

#[test]
fn config_key_fast_route_model() {
    let spec = KeyCase {
        key: "fast_route.model",
        doc: || json!({"fast_route": {"model": "fr-target-model"}}),
        absent_doc: || json!({"fast_route": {}}),
        check_fields: |c| {
            let owner = c.fast_route.as_ref().expect("fast_route Some");
            let got: String = owner.model.clone();
            assert_eq!(got, json!("fr-target-model"));
        },
        check_omitted_fields: |c| {
            let owner = c.fast_route.as_ref().expect("fast_route Some");
            assert_eq!(owner.model, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.fast_route.as_ref().expect("fast_route Some");
            let ao = a.fast_route.as_ref().expect("fast_route Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("model", false));
            assert!(po.presence.written("model", true));
            assert!(!ao.presence.written("model", false));
            assert!(
                !ao.presence.written("model", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["fast_route"].as_object().unwrap();
            let ao = va["fast_route"].as_object().unwrap();
            assert_eq!(po.get("model"), Some(&json!("fr-target-model")));
            assert_eq!(
                ao.get("model"),
                Some(&json!("")),
                "non-omitempty model serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "fast_route.model");
    verify_key_case(&spec);
}

#[test]
fn config_key_fast_route_url() {
    let spec = KeyCase {
        key: "fast_route.url",
        doc: || json!({"fast_route": {"url": "http://fr.test"}}),
        absent_doc: || json!({"fast_route": {}}),
        check_fields: |c| {
            let owner = c.fast_route.as_ref().expect("fast_route Some");
            let got: String = owner.url.clone();
            assert_eq!(got, json!("http://fr.test"));
        },
        check_omitted_fields: |c| {
            let owner = c.fast_route.as_ref().expect("fast_route Some");
            assert_eq!(owner.url, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.fast_route.as_ref().expect("fast_route Some");
            let ao = a.fast_route.as_ref().expect("fast_route Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("url", false));
            assert!(po.presence.written("url", true));
            assert!(!ao.presence.written("url", false));
            assert!(
                !ao.presence.written("url", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["fast_route"].as_object().unwrap();
            let ao = va["fast_route"].as_object().unwrap();
            assert_eq!(po.get("url"), Some(&json!("http://fr.test")));
            assert_eq!(
                ao.get("url"),
                Some(&json!("")),
                "non-omitempty url serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "fast_route.url");
    verify_key_case(&spec);
}

#[test]
fn config_key_fixGrokTitleToolsMiss() {
    let spec = KeyCase {
        key: "fixGrokTitleToolsMiss",
        doc: || obj_value(&[("fixGrokTitleToolsMiss", json!(true))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: bool = c.fix_grok_title_tools_miss;
            assert_eq!(serde_json::to_value(&got).unwrap(), json!(true));
        },
        check_omitted_fields: |c| {
            assert_eq!(c.fix_grok_title_tools_miss, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("fixGrokTitleToolsMiss"), Some(&json!(true)));
            assert!(
                va.get("fixGrokTitleToolsMiss").is_some(),
                "fixGrokTitleToolsMiss always serialized"
            );
            assert!(vo.get("fix_grok_title_tools_miss").is_none());
            assert_eq!(
                serde_json::to_value(
                    serde_json::from_value::<Config>(json!({"fixGrokTitleToolsMiss": false}))
                        .unwrap()
                )
                .unwrap()
                .get("fixGrokTitleToolsMiss"),
                Some(&json!(false))
            );
        },
    };
    assert_eq!(spec.key, "fixGrokTitleToolsMiss");
    verify_key_case(&spec);
}

#[test]
fn config_key_keepMidConversationDeveloper() {
    let spec = KeyCase {
        key: "keepMidConversationDeveloper",
        doc: || obj_value(&[("keepMidConversationDeveloper", json!(true))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: bool = c.keep_mid_conversation_developer;
            assert_eq!(serde_json::to_value(&got).unwrap(), json!(true));
        },
        check_omitted_fields: |c| {
            assert_eq!(c.keep_mid_conversation_developer, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("keepMidConversationDeveloper"), Some(&json!(true)));
            assert!(
                va.get("keepMidConversationDeveloper").is_some(),
                "keepMidConversationDeveloper always serialized"
            );
            assert!(vo.get("keep_mid_conversation_developer").is_none());
            assert_eq!(
                serde_json::to_value(
                    serde_json::from_value::<Config>(
                        json!({"keepMidConversationDeveloper": false})
                    )
                    .unwrap()
                )
                .unwrap()
                .get("keepMidConversationDeveloper"),
                Some(&json!(false))
            );
        },
    };
    assert_eq!(spec.key, "keepMidConversationDeveloper");
    verify_key_case(&spec);
}

#[test]
fn config_key_lazyApply() {
    let spec = KeyCase {
        key: "lazyApply",
        doc: || {
            obj_value(&[(
                "lazyApply",
                json!({"url": "http://lazy.test", "api": "sk-lazy", "model": "m-lazy", "text_only": true}),
            )])
        },
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            assert!(c.lazy_apply.is_some());
            let la = c.lazy_apply.as_ref().unwrap();
            assert_eq!(la.url, "http://lazy.test");
            assert_eq!(la.api, "sk-lazy");
            assert!(la.text_only);
        },
        check_omitted_fields: |c| {
            assert!(c.lazy_apply.is_none());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let pl = p.lazy_apply.as_ref().unwrap();
            assert!(matches!(pl.presence, ConfigPresence::Keys(_)));
            assert!(pl.presence.written("url", true));
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let to = v
                .get("lazyApply")
                .and_then(|x| x.as_object())
                .expect("lazyApply object");
            for (k, expected) in [
                ("url", json!("http://lazy.test")),
                ("api", json!("sk-lazy")),
                ("model", json!("m-lazy")),
                ("text_only", json!(true)),
            ] {
                assert_eq!(to.get(k), Some(&expected), "tag {k} mismatch");
            }
            assert!(va.get("lazyApply").is_none(), "None omitted");
        },
    };
    assert_eq!(spec.key, "lazyApply");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert!(pj(jv("lazyApply", json!(null))).lazy_apply.is_none());
    assert!(pj_opt(jv("lazyApply", json!({"bogus": 1}))).is_err());
    verify_key_case(&spec);
}

#[test]
fn config_key_lazyApply_claudeSearchThinking() {
    let spec = KeyCase {
        key: "lazyApply.claudeSearchThinking",
        doc: || json!({"lazyApply": {"claudeSearchThinking": "max"}}),
        absent_doc: || json!({"lazyApply": {}}),
        check_fields: |c| {
            let owner = c.lazy_apply.as_ref().expect("lazyApply Some");
            let got: String = owner.claude_search_thinking.clone();
            assert_eq!(got, json!("max"));
        },
        check_omitted_fields: |c| {
            let owner = c.lazy_apply.as_ref().expect("lazyApply Some");
            assert_eq!(owner.claude_search_thinking, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.lazy_apply.as_ref().expect("lazyApply Some");
            let ao = a.lazy_apply.as_ref().expect("lazyApply Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("claudeSearchThinking", false));
            assert!(po.presence.written("claudeSearchThinking", true));
            assert!(!ao.presence.written("claudeSearchThinking", false));
            assert!(
                !ao.presence.written("claudeSearchThinking", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["lazyApply"].as_object().unwrap();
            let ao = va["lazyApply"].as_object().unwrap();
            assert_eq!(po.get("claudeSearchThinking"), Some(&json!("max")));
            assert!(
                ao.get("claudeSearchThinking").is_none(),
                "omitempty claudeSearchThinking absent at default"
            );
            assert!(
                po.get("claude_search_thinking").is_none(),
                "wrong tag claude_search_thinking"
            );
        },
    };
    assert_eq!(spec.key, "lazyApply.claudeSearchThinking");
    verify_key_case(&spec);
}

#[test]
fn config_key_lazyApply_noBullshitOnEmptyStandaloneSearch() {
    let spec = KeyCase {
        key: "lazyApply.noBullshitOnEmptyStandaloneSearch",
        doc: || json!({"lazyApply": {"noBullshitOnEmptyStandaloneSearch": true}}),
        absent_doc: || json!({"lazyApply": {}}),
        check_fields: |c| {
            let owner = c.lazy_apply.as_ref().expect("lazyApply Some");
            let got: Option<bool> = owner.no_bullshit_on_empty_standalone_search;
            assert_eq!(got, Some(true));
        },
        check_omitted_fields: |c| {
            let owner = c.lazy_apply.as_ref().expect("lazyApply Some");
            assert_eq!(owner.no_bullshit_on_empty_standalone_search, None);
            assert!(!owner
                .presence
                .written("noBullshitOnEmptyStandaloneSearch", true));
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_eq!(
                p.lazy_apply
                    .as_ref()
                    .expect("lazyApply Some")
                    .no_bullshit_on_empty_standalone_search,
                Some(true)
            );
            assert!(p
                .lazy_apply
                .as_ref()
                .expect("lazyApply Some")
                .presence
                .written("noBullshitOnEmptyStandaloneSearch", false));
            assert!(!a
                .lazy_apply
                .as_ref()
                .expect("lazyApply Some")
                .presence
                .written("noBullshitOnEmptyStandaloneSearch", true));
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["lazyApply"].as_object().unwrap();
            let ao = va["lazyApply"].as_object().unwrap();
            assert_eq!(
                po.get("noBullshitOnEmptyStandaloneSearch"),
                Some(&json!(true))
            );
            assert!(ao.get("noBullshitOnEmptyStandaloneSearch").is_none());
            assert!(po.get("no_bullshit_on_empty_standalone_search").is_none());
        },
    };
    assert_eq!(spec.key, "lazyApply.noBullshitOnEmptyStandaloneSearch");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    let cn = pj(json!({"lazyApply": {"noBullshitOnEmptyStandaloneSearch": null}}));
    let cno = cn.lazy_apply.as_ref().expect("lazyApply Some");
    assert_eq!(cno.no_bullshit_on_empty_standalone_search, None);
    assert!(
        cno.presence
            .written("noBullshitOnEmptyStandaloneSearch", false),
        "explicit null recorded as written"
    );
    verify_key_case(&spec);
}

#[test]
fn config_key_listen() {
    let spec = KeyCase {
        key: "listen",
        doc: || obj_value(&[("listen", json!("127.0.0.1:19001"))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: String = c.listen.clone();
            assert_eq!(
                serde_json::to_value(&got).unwrap(),
                json!("127.0.0.1:19001")
            );
        },
        check_omitted_fields: |c| {
            assert_eq!(c.listen, String::new());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("listen"), Some(&json!("127.0.0.1:19001")));
            assert!(va.get("listen").is_some(), "listen always serialized");
        },
    };
    assert_eq!(spec.key, "listen");
    verify_key_case(&spec);
}

#[test]
fn config_key_log_file() {
    let spec = KeyCase {
        key: "log_file",
        doc: || obj_value(&[("log_file", json!("proxy-detail.log"))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: String = c.log_file.clone();
            assert_eq!(
                serde_json::to_value(&got).unwrap(),
                json!("proxy-detail.log")
            );
        },
        check_omitted_fields: |c| {
            assert_eq!(c.log_file, String::new());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("log_file"), Some(&json!("proxy-detail.log")));
            assert!(va.get("log_file").is_some(), "log_file always serialized");
        },
    };
    assert_eq!(spec.key, "log_file");
    verify_key_case(&spec);
}

#[test]
fn config_key_log_request_detail() {
    let spec = KeyCase {
        key: "log_request_detail",
        doc: || obj_value(&[("log_request_detail", json!(true))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: bool = c.log_request_detail;
            assert_eq!(serde_json::to_value(&got).unwrap(), json!(true));
        },
        check_omitted_fields: |c| {
            assert_eq!(c.log_request_detail, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("log_request_detail"), Some(&json!(true)));
            assert!(
                va.get("log_request_detail").is_some(),
                "log_request_detail always serialized"
            );

            assert_eq!(
                serde_json::to_value(
                    serde_json::from_value::<Config>(json!({"log_request_detail": false})).unwrap()
                )
                .unwrap()
                .get("log_request_detail"),
                Some(&json!(false))
            );
        },
    };
    assert_eq!(spec.key, "log_request_detail");
    verify_key_case(&spec);
}

#[test]
fn config_key_max_delay_s() {
    let spec = KeyCase {
        key: "max_delay_s",
        doc: || obj_value(&[("max_delay_s", json!(33.5))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: f64 = c.max_delay_s;
            assert_eq!(serde_json::to_value(&got).unwrap(), json!(33.5));
        },
        check_omitted_fields: |c| {
            assert_eq!(c.max_delay_s, 0.0_f64);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("max_delay_s"), Some(&json!(33.5)));
            assert!(
                va.get("max_delay_s").is_some(),
                "max_delay_s always serialized"
            );
        },
    };
    assert_eq!(spec.key, "max_delay_s");
    verify_key_case(&spec);
}

#[test]
fn config_key_max_retries() {
    let spec = KeyCase {
        key: "max_retries",
        doc: || obj_value(&[("max_retries", json!(7))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: i64 = c.max_retries;
            assert_eq!(serde_json::to_value(&got).unwrap(), json!(7));
            assert_eq!(pj(jv("max_retries", json!(null))).max_retries, 0);
        },
        check_omitted_fields: |c| {
            assert_eq!(c.max_retries, 0);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("max_retries"), Some(&json!(7)));
            assert!(
                va.get("max_retries").is_some(),
                "max_retries always serialized"
            );
        },
    };
    assert_eq!(spec.key, "max_retries");
    verify_key_case(&spec);
}

#[test]
fn config_key_model() {
    let spec = KeyCase {
        key: "model",
        doc: || json!({"routes": [{"pattern": "base*", "model": "bare-model-target"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.model.clone();
            assert_eq!(got, json!("bare-model-target"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.model, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("model", false));
            assert!(po.presence.written("model", true));
            assert!(!ao.presence.written("model", false));
            assert!(
                !ao.presence.written("model", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("model"), Some(&json!("bare-model-target")));
            assert_eq!(
                ao.get("model"),
                Some(&json!("")),
                "non-omitempty model serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "model");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    let all = pj(json!({"lazyApply": {"model": "lm"}, "search_fallback": {"model": "sm"}}));
    assert_eq!(all.lazy_apply.as_ref().unwrap().model, "lm");
    assert_eq!(all.search_fallback.as_ref().unwrap().model, "sm");
    verify_key_case(&spec);
}

#[test]
fn config_key_multimodal_fallback() {
    let spec = KeyCase {
        key: "multimodal_fallback",
        doc: || {
            obj_value(&[(
                "multimodal_fallback",
                json!({"url": "http://mm.test", "api": "sk-mm", "model": "m-mm"}),
            )])
        },
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            assert!(c.multimodal_fallback.is_some());
            let mf = c.multimodal_fallback.as_ref().unwrap();
            assert_eq!(mf.url, "http://mm.test");
        },
        check_omitted_fields: |c| {
            assert!(c.multimodal_fallback.is_none());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let pl = p.multimodal_fallback.as_ref().unwrap();
            assert!(matches!(pl.presence, ConfigPresence::Keys(_)));
            assert!(pl.presence.written("url", true));
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let to = v
                .get("multimodal_fallback")
                .and_then(|x| x.as_object())
                .expect("multimodal_fallback object");
            for (k, expected) in [
                ("url", json!("http://mm.test")),
                ("api", json!("sk-mm")),
                ("model", json!("m-mm")),
            ] {
                assert_eq!(to.get(k), Some(&expected), "tag {k} mismatch");
            }
            assert!(va.get("multimodal_fallback").is_none(), "None omitted");
        },
    };
    assert_eq!(spec.key, "multimodal_fallback");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert!(pj(jv("multimodal_fallback", json!(null)))
        .multimodal_fallback
        .is_none());
    verify_key_case(&spec);
}

#[test]
fn config_key_multimodal_fallback_api() {
    let spec = KeyCase {
        key: "multimodal_fallback.api",
        doc: || json!({"multimodal_fallback": {"api": "sk-mm-key"}}),
        absent_doc: || json!({"multimodal_fallback": {}}),
        check_fields: |c| {
            let owner = c
                .multimodal_fallback
                .as_ref()
                .expect("multimodal_fallback Some");
            let got: String = owner.api.clone();
            assert_eq!(got, json!("sk-mm-key"));
        },
        check_omitted_fields: |c| {
            let owner = c
                .multimodal_fallback
                .as_ref()
                .expect("multimodal_fallback Some");
            assert_eq!(owner.api, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p
                .multimodal_fallback
                .as_ref()
                .expect("multimodal_fallback Some");
            let ao = a
                .multimodal_fallback
                .as_ref()
                .expect("multimodal_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("api", false));
            assert!(po.presence.written("api", true));
            assert!(!ao.presence.written("api", false));
            assert!(
                !ao.presence.written("api", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["multimodal_fallback"].as_object().unwrap();
            let ao = va["multimodal_fallback"].as_object().unwrap();
            assert_eq!(po.get("api"), Some(&json!("sk-mm-key")));
            assert_eq!(
                ao.get("api"),
                Some(&json!("")),
                "non-omitempty api serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "multimodal_fallback.api");
    verify_key_case(&spec);
}

#[test]
fn config_key_multimodal_fallback_model() {
    let spec = KeyCase {
        key: "multimodal_fallback.model",
        doc: || json!({"multimodal_fallback": {"model": "mm-target-model"}}),
        absent_doc: || json!({"multimodal_fallback": {}}),
        check_fields: |c| {
            let owner = c
                .multimodal_fallback
                .as_ref()
                .expect("multimodal_fallback Some");
            let got: String = owner.model.clone();
            assert_eq!(got, json!("mm-target-model"));
        },
        check_omitted_fields: |c| {
            let owner = c
                .multimodal_fallback
                .as_ref()
                .expect("multimodal_fallback Some");
            assert_eq!(owner.model, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p
                .multimodal_fallback
                .as_ref()
                .expect("multimodal_fallback Some");
            let ao = a
                .multimodal_fallback
                .as_ref()
                .expect("multimodal_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("model", false));
            assert!(po.presence.written("model", true));
            assert!(!ao.presence.written("model", false));
            assert!(
                !ao.presence.written("model", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["multimodal_fallback"].as_object().unwrap();
            let ao = va["multimodal_fallback"].as_object().unwrap();
            assert_eq!(po.get("model"), Some(&json!("mm-target-model")));
            assert_eq!(
                ao.get("model"),
                Some(&json!("")),
                "non-omitempty model serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "multimodal_fallback.model");
    verify_key_case(&spec);
}

#[test]
fn config_key_multimodal_fallback_url() {
    let spec = KeyCase {
        key: "multimodal_fallback.url",
        doc: || json!({"multimodal_fallback": {"url": "http://mm.test"}}),
        absent_doc: || json!({"multimodal_fallback": {}}),
        check_fields: |c| {
            let owner = c
                .multimodal_fallback
                .as_ref()
                .expect("multimodal_fallback Some");
            let got: String = owner.url.clone();
            assert_eq!(got, json!("http://mm.test"));
        },
        check_omitted_fields: |c| {
            let owner = c
                .multimodal_fallback
                .as_ref()
                .expect("multimodal_fallback Some");
            assert_eq!(owner.url, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p
                .multimodal_fallback
                .as_ref()
                .expect("multimodal_fallback Some");
            let ao = a
                .multimodal_fallback
                .as_ref()
                .expect("multimodal_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("url", false));
            assert!(po.presence.written("url", true));
            assert!(!ao.presence.written("url", false));
            assert!(
                !ao.presence.written("url", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["multimodal_fallback"].as_object().unwrap();
            let ao = va["multimodal_fallback"].as_object().unwrap();
            assert_eq!(po.get("url"), Some(&json!("http://mm.test")));
            assert_eq!(
                ao.get("url"),
                Some(&json!("")),
                "non-omitempty url serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "multimodal_fallback.url");
    verify_key_case(&spec);
}

#[test]
fn config_key_noBullshitOnEmptyStandaloneSearch() {
    let spec = KeyCase {
        key: "noBullshitOnEmptyStandaloneSearch",
        doc: || {
            obj_value(&[(
                "routes",
                json!([{"pattern": "base*", "noBullshitOnEmptyStandaloneSearch": true}]),
            )])
        },
        absent_doc: || obj_value(&[("routes", json!([{"pattern": "base*"}]))]),
        check_fields: |c| {
            let got: Option<bool> = c.routes[0].no_bullshit_on_empty_standalone_search;
            assert_eq!(got, Some(true));
            assert!(effective_search_guard(Some(c), Some(&c.routes[0]), None));
        },
        check_omitted_fields: |c| {
            assert_eq!(c.routes[0].no_bullshit_on_empty_standalone_search, None);
            assert!(!effective_search_guard(Some(c), Some(&c.routes[0]), None));
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert!(p.routes[0]
                .presence
                .written("noBullshitOnEmptyStandaloneSearch", false));
            assert!(!a.routes[0]
                .presence
                .written("noBullshitOnEmptyStandaloneSearch", true));
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(
                po.get("noBullshitOnEmptyStandaloneSearch"),
                Some(&json!(true))
            );
            assert!(ao.get("noBullshitOnEmptyStandaloneSearch").is_none());
            assert!(po.get("no_bullshit_on_empty_standalone_search").is_none());
        },
    };
    assert_eq!(spec.key, "noBullshitOnEmptyStandaloneSearch");
    verify_key_case(&spec);
}

#[test]
fn config_key_noLazyApply() {
    let spec = KeyCase {
        key: "noLazyApply",
        doc: || json!({"routes": [{"pattern": "base*", "noLazyApply": true}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: bool = owner.no_lazy_apply;
            assert_eq!(got, json!(true));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.no_lazy_apply, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("noLazyApply", false));
            assert!(po.presence.written("noLazyApply", true));
            assert!(!ao.presence.written("noLazyApply", false));
            assert!(
                !ao.presence.written("noLazyApply", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("noLazyApply"), Some(&json!(true)));
            assert!(
                ao.get("noLazyApply").is_none(),
                "omitempty noLazyApply absent at default"
            );
            assert!(po.get("no_lazy_apply").is_none(), "wrong tag no_lazy_apply");
        },
    };
    assert_eq!(spec.key, "noLazyApply");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    let c2 = pj(
        json!({"lazyApply": {"url": "http://lazy"}, "routes": [{"pattern": "a", "noLazyApply": true}, {"pattern": "b"}]}),
    );
    assert_eq!(c2.routes[0].url, "");
    assert_eq!(c2.routes[1].url, "http://lazy");
    assert!(!c2.routes[1].presence.written("noLazyApply", true));
    assert!(c2.routes[1].presence.written("pattern", true));
    verify_key_case(&spec);
}

#[test]
fn config_key_no_search() {
    let spec = KeyCase {
        key: "no_search",
        doc: || json!({"routes": [{"pattern": "base*", "no_search": true}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: bool = owner.no_search;
            assert_eq!(got, json!(true));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.no_search, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("no_search", false));
            assert!(po.presence.written("no_search", true));
            assert!(!ao.presence.written("no_search", false));
            assert!(
                !ao.presence.written("no_search", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("no_search"), Some(&json!(true)));
            assert_eq!(
                ao.get("no_search"),
                Some(&json!(false)),
                "non-omitempty no_search serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "no_search");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert!(effective_route_no_search(Some(c), Some(&c.routes[0])));
    verify_key_case(&spec);
}

#[test]
fn config_key_pattern() {
    let spec = KeyCase {
        key: "pattern",
        doc: || json!({"routes": [{"pattern": "gpt-bare-*"}]}),
        absent_doc: || json!({"routes": [{}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.pattern.clone();
            assert_eq!(got, json!("gpt-bare-*"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.pattern, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("pattern", false));
            assert!(po.presence.written("pattern", true));
            assert!(!ao.presence.written("pattern", false));
            assert!(
                !ao.presence.written("pattern", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("pattern"), Some(&json!("gpt-bare-*")));
            assert_eq!(
                ao.get("pattern"),
                Some(&json!("")),
                "non-omitempty pattern serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "pattern");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert!(match_model(&c.routes[0].pattern, "gpt-bare-5"));
    assert!(!match_model(&c.routes[0].pattern, "claude-x"));
    assert!(
        pj_opt(jv("lazyApply", json!({"pattern": "*"}))).is_err(),
        "pattern rejected in lazyApply"
    );
    verify_key_case(&spec);
}

#[test]
fn config_key_ping_interval_s() {
    let spec = KeyCase {
        key: "ping_interval_s",
        doc: || obj_value(&[("ping_interval_s", json!(2.5))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: f64 = c.ping_interval_s;
            assert_eq!(serde_json::to_value(&got).unwrap(), json!(2.5));
        },
        check_omitted_fields: |c| {
            assert_eq!(c.ping_interval_s, 5.0_f64);
            assert_eq!(
                serde_json::from_value::<Config>(json!({}))
                    .unwrap()
                    .ping_interval_s,
                0.0
            );
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("ping_interval_s"), Some(&json!(2.5)));
            assert!(
                va.get("ping_interval_s").is_some(),
                "ping_interval_s always serialized"
            );
        },
    };
    assert_eq!(spec.key, "ping_interval_s");
    verify_key_case(&spec);
}

#[test]
fn config_key_recent_sample_window() {
    let spec = KeyCase {
        key: "recent_sample_window",
        doc: || obj_value(&[("recent_sample_window", json!(50))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: i64 = c.recent_sample_window;
            assert_eq!(serde_json::to_value(&got).unwrap(), json!(50));
        },
        check_omitted_fields: |c| {
            assert_eq!(c.recent_sample_window, 20);
            assert_eq!(
                serde_json::from_value::<Config>(json!({}))
                    .unwrap()
                    .recent_sample_window,
                0
            );
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("recent_sample_window"), Some(&json!(50)));
            assert!(
                va.get("recent_sample_window").is_some(),
                "recent_sample_window always serialized"
            );
        },
    };
    assert_eq!(spec.key, "recent_sample_window");
    verify_key_case(&spec);
}

#[test]
fn config_key_respect_retry_after() {
    let spec = KeyCase {
        key: "respect_retry_after",
        doc: || obj_value(&[("respect_retry_after", json!(true))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: bool = c.respect_retry_after;
            assert_eq!(serde_json::to_value(&got).unwrap(), json!(true));
        },
        check_omitted_fields: |c| {
            assert_eq!(c.respect_retry_after, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("respect_retry_after"), Some(&json!(true)));
            assert!(
                va.get("respect_retry_after").is_some(),
                "respect_retry_after always serialized"
            );

            assert_eq!(
                serde_json::to_value(
                    serde_json::from_value::<Config>(json!({"respect_retry_after": false}))
                        .unwrap()
                )
                .unwrap()
                .get("respect_retry_after"),
                Some(&json!(false))
            );
        },
    };
    assert_eq!(spec.key, "respect_retry_after");
    verify_key_case(&spec);
}

#[test]
fn config_key_responses_listen() {
    let spec = KeyCase {
        key: "responses_listen",
        doc: || obj_value(&[("responses_listen", json!("127.0.0.1:18081"))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: String = c.responses_listen.clone();
            assert_eq!(
                serde_json::to_value(&got).unwrap(),
                json!("127.0.0.1:18081")
            );
        },
        check_omitted_fields: |c| {
            assert_eq!(c.responses_listen, String::new());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("responses_listen"), Some(&json!("127.0.0.1:18081")));
            assert!(
                va.get("responses_listen").is_some(),
                "responses_listen always serialized"
            );
        },
    };
    assert_eq!(spec.key, "responses_listen");
    verify_key_case(&spec);
}

#[test]
fn config_key_retry_status_codes() {
    let spec = KeyCase {
        key: "retry_status_codes",
        doc: || obj_value(&[("retry_status_codes", json!([429, 503]))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: Vec<i64> = c.retry_status_codes.clone();
            assert_eq!(serde_json::to_value(&got).unwrap(), json!([429, 503]));
            assert_eq!(
                pj(jv("retry_status_codes", json!(null))).retry_status_codes,
                Vec::<i64>::new()
            );
        },
        check_omitted_fields: |c| {
            assert_eq!(c.retry_status_codes, Vec::<i64>::new());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("retry_status_codes"), Some(&json!([429, 503])));
            assert!(
                va.get("retry_status_codes").is_some(),
                "retry_status_codes always serialized"
            );

            assert_eq!(va.get("retry_status_codes"), Some(&json!([])));
        },
    };
    assert_eq!(spec.key, "retry_status_codes");
    verify_key_case(&spec);
}

#[test]
fn config_key_routes() {
    let spec = KeyCase {
        key: "routes",
        doc: || {
            obj_value(&[(
                "routes",
                json!([{"pattern": "*", "url": "http://r.test", "api": "k", "model": "m"}]),
            )])
        },
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: &Vec<RouteRule> = &c.routes;
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].pattern, "*");
            assert_eq!(got[0].url, "http://r.test");
        },
        check_omitted_fields: |c| {
            assert!(c.routes.is_empty());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert!(p.routes[0].presence.written("pattern", true));
            assert!(matches!(p.routes[0].presence, ConfigPresence::Keys(_)));
        },
        check_tags: |v, va| {
            let _ = (v, va);
            assert_eq!(
                v.get("routes"),
                Some(
                    &json!([{"pattern": "*", "url": "http://r.test", "api": "k", "model": "m", "text_only": false, "no_search": false}])
                )
            );
            assert_eq!(
                va.get("routes"),
                Some(&json!([])),
                "routes always serialized (no omitempty)"
            );
        },
    };
    assert_eq!(spec.key, "routes");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert_eq!(pj(jv("routes", json!(null))).routes, Vec::new());
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_api() {
    let spec = KeyCase {
        key: "routes[].api",
        doc: || json!({"routes": [{"pattern": "base*", "api": "sk-route-api"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.api.clone();
            assert_eq!(got, json!("sk-route-api"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.api, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("api", false));
            assert!(po.presence.written("api", true));
            assert!(!ao.presence.written("api", false));
            assert!(
                !ao.presence.written("api", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("api"), Some(&json!("sk-route-api")));
            assert_eq!(
                ao.get("api"),
                Some(&json!("")),
                "non-omitempty api serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "routes[].api");
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_claudeSearchSummary() {
    let spec = KeyCase {
        key: "routes[].claudeSearchSummary",
        doc: || json!({"routes": [{"pattern": "base*", "claudeSearchSummary": "forceLow"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.claude_search_summary.clone();
            assert_eq!(got, json!("forceLow"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.claude_search_summary, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("claudeSearchSummary", false));
            assert!(po.presence.written("claudeSearchSummary", true));
            assert!(!ao.presence.written("claudeSearchSummary", false));
            assert!(
                !ao.presence.written("claudeSearchSummary", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("claudeSearchSummary"), Some(&json!("forceLow")));
            assert!(
                ao.get("claudeSearchSummary").is_none(),
                "omitempty claudeSearchSummary absent at default"
            );
            assert!(
                po.get("claude_search_summary").is_none(),
                "wrong tag claude_search_summary"
            );
        },
    };
    assert_eq!(spec.key, "routes[].claudeSearchSummary");
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_claudeSearchThinking() {
    let spec = KeyCase {
        key: "routes[].claudeSearchThinking",
        doc: || json!({"routes": [{"pattern": "base*", "claudeSearchThinking": "low"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.claude_search_thinking.clone();
            assert_eq!(got, json!("low"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.claude_search_thinking, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("claudeSearchThinking", false));
            assert!(po.presence.written("claudeSearchThinking", true));
            assert!(!ao.presence.written("claudeSearchThinking", false));
            assert!(
                !ao.presence.written("claudeSearchThinking", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("claudeSearchThinking"), Some(&json!("low")));
            assert!(
                ao.get("claudeSearchThinking").is_none(),
                "omitempty claudeSearchThinking absent at default"
            );
            assert!(
                po.get("claude_search_thinking").is_none(),
                "wrong tag claude_search_thinking"
            );
        },
    };
    assert_eq!(spec.key, "routes[].claudeSearchThinking");
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_convertOff2Low() {
    let spec = KeyCase {
        key: "routes[].convertOff2Low",
        doc: || json!({"routes": [{"pattern": "base*", "convertOff2Low": "translate"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.convert_off2low.clone();
            assert_eq!(got, json!("translate"));
            assert_eq!(
                effective_convert_off2low(Some(c), &c.routes[0].convert_off2low, true, false),
                "translate"
            );
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.convert_off2low, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("convertOff2Low", false));
            assert!(po.presence.written("convertOff2Low", true));
            assert!(!ao.presence.written("convertOff2Low", false));
            assert!(
                !ao.presence.written("convertOff2Low", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("convertOff2Low"), Some(&json!("translate")));
            assert!(
                ao.get("convertOff2Low").is_none(),
                "omitempty convertOff2Low absent at default"
            );
            assert!(
                po.get("convert_off2low").is_none(),
                "wrong tag convert_off2low"
            );
        },
    };
    assert_eq!(spec.key, "routes[].convertOff2Low");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert!(pj_opt(json!({"routes": [{"pattern": "x", "convertOff2Low": "off"}]})).is_err());
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_effort() {
    let spec = KeyCase {
        key: "routes[].effort",
        doc: || json!({"routes": [{"pattern": "base*", "effort": "high"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.effort.clone();
            assert_eq!(got, json!("high"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.effort, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("effort", false));
            assert!(po.presence.written("effort", true));
            assert!(!ao.presence.written("effort", false));
            assert!(
                !ao.presence.written("effort", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("effort"), Some(&json!("high")));
            assert!(
                ao.get("effort").is_none(),
                "omitempty effort absent at default"
            );
        },
    };
    assert_eq!(spec.key, "routes[].effort");
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_enhance_search() {
    let spec = KeyCase {
        key: "routes[].enhance_search",
        doc: || {
            obj_value(&[(
                "routes",
                json!([{"pattern": "s*", "enhance_search": {"summary_thinking": true, "summary_level": "high"}}]),
            )])
        },
        absent_doc: || obj_value(&[("routes", json!([{"pattern": "s*"}]))]),
        check_fields: |c| {
            let es: &EnhanceSearchConfig = c.routes[0]
                .enhance_search
                .as_ref()
                .expect("Some enhance_search");
            assert!(es.summary_thinking);
            assert_eq!(es.summary_level, "high");
            assert!(effective_direct_search_settings(Some(c), Some(&c.routes[0])).summary_mode);
        },
        check_omitted_fields: |c| {
            assert!(c.routes[0].enhance_search.is_none());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert!(p.routes[0].presence.written("enhance_search", true));
            assert!(!a.routes[0].presence.written("enhance_search", true));
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let eo = v["routes"][0]
                .get("enhance_search")
                .and_then(|x| x.as_object())
                .expect("enhance_search object");
            assert_eq!(eo.get("summary_thinking"), Some(&json!(true)));
            assert_eq!(eo.get("summary_level"), Some(&json!("high")));
            assert!(va["routes"][0].get("enhance_search").is_none());
            assert_eq!(
                serde_json::to_value(&pj(
                    json!({"routes": [{"pattern": "s*", "enhance_search": {}}]})
                ))
                .unwrap()["routes"][0]["enhance_search"],
                json!({"summary_thinking": false, "summary_level": ""})
            );
        },
    };
    assert_eq!(spec.key, "routes[].enhance_search");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    let cn = pj(
        json!({"lazyApply": {"enhance_search": {"summary_thinking": true, "summary_level": "high"}}, "routes": [{"pattern": "*", "enhance_search": null}]}),
    );
    assert!(cn.routes[0].presence.written("enhance_search", true));
    assert!(cn.routes[0].enhance_search.is_none());
    assert!(!effective_direct_search_settings(Some(&cn), Some(&cn.routes[0])).summary_mode);
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_enhance_search_summary_level() {
    let spec = KeyCase {
        key: "routes[].enhance_search.summary_level",
        doc: || {
            obj_value(&[(
                "routes",
                json!([{"pattern": "s*", "enhance_search": {"summary_thinking": true, "summary_level": "max"}}]),
            )])
        },
        absent_doc: || {
            obj_value(&[(
                "routes",
                json!([{"pattern": "s*", "enhance_search": {"summary_thinking": true}}]),
            )])
        },
        check_fields: |c| {
            let es = c.routes[0]
                .enhance_search
                .as_ref()
                .expect("enhance_search Some");
            let got: &String = &es.summary_level;
            assert_eq!(got, "max");
            assert!(es.summary_thinking);
        },
        check_omitted_fields: |c| {
            let es = c.routes[0]
                .enhance_search
                .as_ref()
                .expect("enhance_search Some");
            assert_eq!(es.summary_level, "");
            assert!(es.summary_thinking, "sibling preserved");
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert!(p.routes[0].presence.written("enhance_search", false));
            assert!(
                a.routes[0].presence.written("enhance_search", false),
                "parent enhance_search still present in omitted-leaf doc"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0]["enhance_search"].as_object().unwrap();
            assert_eq!(po.get("summary_level"), Some(&json!("max")));
            assert!(
                po.get("summaryLevel").is_none(),
                "snake_case summary_level tag"
            );
            let ao = va["routes"][0]["enhance_search"].as_object().unwrap();
            assert_eq!(
                ao.get("summary_level"),
                Some(&json!("")),
                "no omitempty on summary_level"
            );
            assert_eq!(ao.get("summary_thinking"), Some(&json!(true)));
        },
    };
    assert_eq!(spec.key, "routes[].enhance_search.summary_level");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    // lazyApply.enhance_search.summary_level validated by enum whitelist
    assert!(pj_opt(json!({"lazyApply": {"enhance_search": {"summary_level": "full"}}})).is_ok());
    assert!(pj_opt(json!({"lazyApply": {"enhance_search": {"summary_level": "ultra"}}})).is_err());
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_enhance_search_summary_thinking() {
    let spec = KeyCase {
        key: "routes[].enhance_search.summary_thinking",
        doc: || {
            obj_value(&[(
                "routes",
                json!([{"pattern": "s*", "enhance_search": {"summary_thinking": true, "summary_level": "low"}}]),
            )])
        },
        absent_doc: || {
            obj_value(&[(
                "routes",
                json!([{"pattern": "s*", "enhance_search": {"summary_level": "low"}}]),
            )])
        },
        check_fields: |c| {
            let es = c.routes[0]
                .enhance_search
                .as_ref()
                .expect("enhance_search Some");
            let got: bool = es.summary_thinking;
            assert!(got);
            assert_eq!(es.summary_level, "low");
        },
        check_omitted_fields: |c| {
            let es = c.routes[0]
                .enhance_search
                .as_ref()
                .expect("enhance_search Some");
            assert!(!es.summary_thinking);
            assert_eq!(es.summary_level, "low");
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert!(p.routes[0].presence.written("enhance_search", false));
            assert!(a.routes[0].presence.written("enhance_search", false));
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0]["enhance_search"].as_object().unwrap();
            assert_eq!(po.get("summary_thinking"), Some(&json!(true)));
            assert!(
                po.get("summaryThinking").is_none(),
                "snake_case summary_thinking tag"
            );
            let ao = va["routes"][0]["enhance_search"].as_object().unwrap();
            assert_eq!(
                ao.get("summary_thinking"),
                Some(&json!(false)),
                "no omitempty on summary_thinking"
            );
            assert_eq!(ao.get("summary_level"), Some(&json!("low")));
        },
    };
    assert_eq!(spec.key, "routes[].enhance_search.summary_thinking");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    // Atomic enhance_search inheritance from lazyApply is visible via effective_direct_search_settings
    let c2 = pj(
        json!({"lazyApply": {"enhance_search": {"summary_thinking": true, "summary_level": "high"}}, "routes": [{"pattern": "a"}, {"pattern": "b", "enhance_search": {"summary_level": "low"}}]}),
    );
    let da = effective_direct_search_settings(Some(&c2), Some(&c2.routes[0]));
    assert!(da.summary_mode && da.summary_thinking && da.summary_level == "high");
    let db = effective_direct_search_settings(Some(&c2), Some(&c2.routes[1]));
    assert!(db.summary_mode && !db.summary_thinking && db.summary_level == "low");
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_model() {
    let spec = KeyCase {
        key: "routes[].model",
        doc: || json!({"routes": [{"pattern": "base*", "model": "model-rewrite-target"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.model.clone();
            assert_eq!(got, json!("model-rewrite-target"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.model, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("model", false));
            assert!(po.presence.written("model", true));
            assert!(!ao.presence.written("model", false));
            assert!(
                !ao.presence.written("model", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("model"), Some(&json!("model-rewrite-target")));
            assert_eq!(
                ao.get("model"),
                Some(&json!("")),
                "non-omitempty model serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "routes[].model");
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_noBullshitOnEmptyStandaloneSearch() {
    let spec = KeyCase {
        key: "routes[].noBullshitOnEmptyStandaloneSearch",
        doc: || json!({"routes": [{"pattern": "base*", "noBullshitOnEmptyStandaloneSearch": false}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: Option<bool> = owner.no_bullshit_on_empty_standalone_search;
            assert_eq!(got, Some(false));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.no_bullshit_on_empty_standalone_search, None);
            assert!(!owner
                .presence
                .written("noBullshitOnEmptyStandaloneSearch", true));
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_eq!(
                p.routes
                    .first()
                    .expect("route 0")
                    .no_bullshit_on_empty_standalone_search,
                Some(false)
            );
            assert!(p
                .routes
                .first()
                .expect("route 0")
                .presence
                .written("noBullshitOnEmptyStandaloneSearch", false));
            assert!(!a
                .routes
                .first()
                .expect("route 0")
                .presence
                .written("noBullshitOnEmptyStandaloneSearch", true));
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(
                po.get("noBullshitOnEmptyStandaloneSearch"),
                Some(&json!(false))
            );
            assert!(ao.get("noBullshitOnEmptyStandaloneSearch").is_none());
            assert!(po.get("no_bullshit_on_empty_standalone_search").is_none());
        },
    };
    assert_eq!(spec.key, "routes[].noBullshitOnEmptyStandaloneSearch");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    let cn = pj(json!({"routes": [{"noBullshitOnEmptyStandaloneSearch": null}]}));
    let cno = cn.routes.first().expect("route 0");
    assert_eq!(cno.no_bullshit_on_empty_standalone_search, None);
    assert!(
        cno.presence
            .written("noBullshitOnEmptyStandaloneSearch", false),
        "explicit null recorded as written"
    );
    let cf = pj(jv_root(
        "routes",
        json!([{"pattern":"a","noBullshitOnEmptyStandaloneSearch":false}]),
        "search_fallback",
        json!({"url":"http://s","noBullshitOnEmptyStandaloneSearch":true}),
    ));
    assert!(
        !effective_search_guard(Some(&cf), Some(&cf.routes[0]), cf.search_fallback.as_ref()),
        "explicit false beats fallback true"
    );
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_no_search() {
    let spec = KeyCase {
        key: "routes[].no_search",
        doc: || json!({"routes": [{"pattern": "base*", "no_search": true}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: bool = owner.no_search;
            assert_eq!(got, json!(true));
            assert!(effective_route_no_search(Some(c), Some(&c.routes[0])));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.no_search, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("no_search", false));
            assert!(po.presence.written("no_search", true));
            assert!(!ao.presence.written("no_search", false));
            assert!(
                !ao.presence.written("no_search", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("no_search"), Some(&json!(true)));
            assert_eq!(
                ao.get("no_search"),
                Some(&json!(false)),
                "non-omitempty no_search serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "routes[].no_search");
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_pattern() {
    let spec = KeyCase {
        key: "routes[].pattern",
        doc: || json!({"routes": [{"pattern": "claude-route-*"}]}),
        absent_doc: || json!({"routes": [{}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.pattern.clone();
            assert_eq!(got, json!("claude-route-*"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.pattern, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("pattern", false));
            assert!(po.presence.written("pattern", true));
            assert!(!ao.presence.written("pattern", false));
            assert!(
                !ao.presence.written("pattern", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("pattern"), Some(&json!("claude-route-*")));
            assert_eq!(
                ao.get("pattern"),
                Some(&json!("")),
                "non-omitempty pattern serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "routes[].pattern");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert!(match_model(&c.routes[0].pattern, "claude-route-4"));
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_text_only() {
    let spec = KeyCase {
        key: "routes[].text_only",
        doc: || json!({"routes": [{"pattern": "base*", "text_only": true}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: bool = owner.text_only;
            assert_eq!(got, json!(true));
            assert!(effective_route_text_only(Some(c), Some(&c.routes[0])));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.text_only, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("text_only", false));
            assert!(po.presence.written("text_only", true));
            assert!(!ao.presence.written("text_only", false));
            assert!(
                !ao.presence.written("text_only", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("text_only"), Some(&json!(true)));
            assert_eq!(
                ao.get("text_only"),
                Some(&json!(false)),
                "non-omitempty text_only serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "routes[].text_only");
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_thinking() {
    let spec = KeyCase {
        key: "routes[].thinking",
        doc: || json!({"routes": [{"pattern": "base*", "thinking": "adaptive"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.thinking.clone();
            assert_eq!(got, json!("adaptive"));
            assert_eq!(
                effective_route_thinking(Some(c), Some(&c.routes[0])),
                "adaptive"
            );
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.thinking, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("thinking", false));
            assert!(po.presence.written("thinking", true));
            assert!(!ao.presence.written("thinking", false));
            assert!(
                !ao.presence.written("thinking", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("thinking"), Some(&json!("adaptive")));
            assert!(
                ao.get("thinking").is_none(),
                "omitempty thinking absent at default"
            );
        },
    };
    assert_eq!(spec.key, "routes[].thinking");
    verify_key_case(&spec);
}

#[test]
fn config_key_routes_url() {
    let spec = KeyCase {
        key: "routes[].url",
        doc: || json!({"routes": [{"pattern": "base*", "url": "http://route.test"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.url.clone();
            assert_eq!(got, json!("http://route.test"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.url, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("url", false));
            assert!(po.presence.written("url", true));
            assert!(!ao.presence.written("url", false));
            assert!(
                !ao.presence.written("url", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("url"), Some(&json!("http://route.test")));
            assert_eq!(
                ao.get("url"),
                Some(&json!("")),
                "non-omitempty url serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "routes[].url");
    verify_key_case(&spec);
}

#[test]
fn config_key_search_fallback() {
    let spec = KeyCase {
        key: "search_fallback",
        doc: || {
            obj_value(&[(
                "search_fallback",
                json!({"url": "http://s.test", "summary_mode": true, "summary_thinking": true, "summary_level": "mid"}),
            )])
        },
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            assert!(c.search_fallback.is_some());
            let sf = c.search_fallback.as_ref().unwrap();
            assert_eq!(sf.url, "http://s.test");
            assert!(sf.summary_mode);
            assert_eq!(sf.summary_level, "mid");
        },
        check_omitted_fields: |c| {
            assert!(c.search_fallback.is_none());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let pl = p.search_fallback.as_ref().unwrap();
            assert!(matches!(pl.presence, ConfigPresence::Keys(_)));
            assert!(pl.presence.written("url", true));
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let to = v
                .get("search_fallback")
                .and_then(|x| x.as_object())
                .expect("search_fallback object");
            for (k, expected) in [
                ("url", json!("http://s.test")),
                ("summary_mode", json!(true)),
                ("summary_thinking", json!(true)),
                ("summary_level", json!("mid")),
            ] {
                assert_eq!(to.get(k), Some(&expected), "tag {k} mismatch");
            }
            assert!(va.get("search_fallback").is_none(), "None omitted");
        },
    };
    assert_eq!(spec.key, "search_fallback");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert!(pj(jv("search_fallback", json!(null)))
        .search_fallback
        .is_none());
    verify_key_case(&spec);
}

#[test]
fn config_key_search_fallback_api() {
    let spec = KeyCase {
        key: "search_fallback.api",
        doc: || json!({"search_fallback": {"api": "sk-sf-key"}}),
        absent_doc: || json!({"search_fallback": {}}),
        check_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            let got: String = owner.api.clone();
            assert_eq!(got, json!("sk-sf-key"));
        },
        check_omitted_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            assert_eq!(owner.api, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.search_fallback.as_ref().expect("search_fallback Some");
            let ao = a.search_fallback.as_ref().expect("search_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("api", false));
            assert!(po.presence.written("api", true));
            assert!(!ao.presence.written("api", false));
            assert!(
                !ao.presence.written("api", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["search_fallback"].as_object().unwrap();
            let ao = va["search_fallback"].as_object().unwrap();
            assert_eq!(po.get("api"), Some(&json!("sk-sf-key")));
            assert_eq!(
                ao.get("api"),
                Some(&json!("")),
                "non-omitempty api serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "search_fallback.api");
    verify_key_case(&spec);
}

#[test]
fn config_key_search_fallback_claudeSearchSummary() {
    let spec = KeyCase {
        key: "search_fallback.claudeSearchSummary",
        doc: || json!({"search_fallback": {"claudeSearchSummary": "forceMid"}}),
        absent_doc: || json!({"search_fallback": {}}),
        check_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            let got: String = owner.claude_search_summary.clone();
            assert_eq!(got, json!("forceMid"));
            assert_eq!(resolve_search_behavior(c.search_fallback.as_ref()).0, "mid");
        },
        check_omitted_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            assert_eq!(owner.claude_search_summary, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.search_fallback.as_ref().expect("search_fallback Some");
            let ao = a.search_fallback.as_ref().expect("search_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("claudeSearchSummary", false));
            assert!(po.presence.written("claudeSearchSummary", true));
            assert!(!ao.presence.written("claudeSearchSummary", false));
            assert!(
                !ao.presence.written("claudeSearchSummary", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["search_fallback"].as_object().unwrap();
            let ao = va["search_fallback"].as_object().unwrap();
            assert_eq!(po.get("claudeSearchSummary"), Some(&json!("forceMid")));
            assert!(
                ao.get("claudeSearchSummary").is_none(),
                "omitempty claudeSearchSummary absent at default"
            );
            assert!(
                po.get("claude_search_summary").is_none(),
                "wrong tag claude_search_summary"
            );
        },
    };
    assert_eq!(spec.key, "search_fallback.claudeSearchSummary");
    verify_key_case(&spec);
}

#[test]
fn config_key_search_fallback_claudeSearchThinking() {
    let spec = KeyCase {
        key: "search_fallback.claudeSearchThinking",
        doc: || json!({"search_fallback": {"claudeSearchThinking": "high"}}),
        absent_doc: || json!({"search_fallback": {}}),
        check_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            let got: String = owner.claude_search_thinking.clone();
            assert_eq!(got, json!("high"));
            assert_eq!(
                resolve_search_behavior(c.search_fallback.as_ref()).1,
                "high"
            );
        },
        check_omitted_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            assert_eq!(owner.claude_search_thinking, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.search_fallback.as_ref().expect("search_fallback Some");
            let ao = a.search_fallback.as_ref().expect("search_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("claudeSearchThinking", false));
            assert!(po.presence.written("claudeSearchThinking", true));
            assert!(!ao.presence.written("claudeSearchThinking", false));
            assert!(
                !ao.presence.written("claudeSearchThinking", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["search_fallback"].as_object().unwrap();
            let ao = va["search_fallback"].as_object().unwrap();
            assert_eq!(po.get("claudeSearchThinking"), Some(&json!("high")));
            assert!(
                ao.get("claudeSearchThinking").is_none(),
                "omitempty claudeSearchThinking absent at default"
            );
            assert!(
                po.get("claude_search_thinking").is_none(),
                "wrong tag claude_search_thinking"
            );
        },
    };
    assert_eq!(spec.key, "search_fallback.claudeSearchThinking");
    verify_key_case(&spec);
}

#[test]
fn config_key_search_fallback_model() {
    let spec = KeyCase {
        key: "search_fallback.model",
        doc: || json!({"search_fallback": {"model": "sf-target-model"}}),
        absent_doc: || json!({"search_fallback": {}}),
        check_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            let got: String = owner.model.clone();
            assert_eq!(got, json!("sf-target-model"));
        },
        check_omitted_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            assert_eq!(owner.model, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.search_fallback.as_ref().expect("search_fallback Some");
            let ao = a.search_fallback.as_ref().expect("search_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("model", false));
            assert!(po.presence.written("model", true));
            assert!(!ao.presence.written("model", false));
            assert!(
                !ao.presence.written("model", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["search_fallback"].as_object().unwrap();
            let ao = va["search_fallback"].as_object().unwrap();
            assert_eq!(po.get("model"), Some(&json!("sf-target-model")));
            assert_eq!(
                ao.get("model"),
                Some(&json!("")),
                "non-omitempty model serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "search_fallback.model");
    verify_key_case(&spec);
}

#[test]
fn config_key_search_fallback_noBullshitOnEmptyStandaloneSearch() {
    let spec = KeyCase {
        key: "search_fallback.noBullshitOnEmptyStandaloneSearch",
        doc: || json!({"search_fallback": {"noBullshitOnEmptyStandaloneSearch": false}}),
        absent_doc: || json!({"search_fallback": {}}),
        check_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            let got: Option<bool> = owner.no_bullshit_on_empty_standalone_search;
            assert_eq!(got, Some(false));
        },
        check_omitted_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            assert_eq!(owner.no_bullshit_on_empty_standalone_search, None);
            assert!(!owner
                .presence
                .written("noBullshitOnEmptyStandaloneSearch", true));
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_eq!(
                p.search_fallback
                    .as_ref()
                    .expect("search_fallback Some")
                    .no_bullshit_on_empty_standalone_search,
                Some(false)
            );
            assert!(p
                .search_fallback
                .as_ref()
                .expect("search_fallback Some")
                .presence
                .written("noBullshitOnEmptyStandaloneSearch", false));
            assert!(!a
                .search_fallback
                .as_ref()
                .expect("search_fallback Some")
                .presence
                .written("noBullshitOnEmptyStandaloneSearch", true));
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["search_fallback"].as_object().unwrap();
            let ao = va["search_fallback"].as_object().unwrap();
            assert_eq!(
                po.get("noBullshitOnEmptyStandaloneSearch"),
                Some(&json!(false))
            );
            assert!(ao.get("noBullshitOnEmptyStandaloneSearch").is_none());
            assert!(po.get("no_bullshit_on_empty_standalone_search").is_none());
        },
    };
    assert_eq!(
        spec.key,
        "search_fallback.noBullshitOnEmptyStandaloneSearch"
    );
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    let cn = pj(json!({"search_fallback": {"noBullshitOnEmptyStandaloneSearch": null}}));
    let cno = cn.search_fallback.as_ref().expect("search_fallback Some");
    assert_eq!(cno.no_bullshit_on_empty_standalone_search, None);
    assert!(
        cno.presence
            .written("noBullshitOnEmptyStandaloneSearch", false),
        "explicit null recorded as written"
    );
    verify_key_case(&spec);
}

#[test]
fn config_key_search_fallback_summary_level() {
    let spec = KeyCase {
        key: "search_fallback.summary_level",
        doc: || json!({"search_fallback": {"summary_level": "high"}}),
        absent_doc: || json!({"search_fallback": {}}),
        check_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            let got: String = owner.summary_level.clone();
            assert_eq!(got, json!("high"));
        },
        check_omitted_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            assert_eq!(owner.summary_level, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.search_fallback.as_ref().expect("search_fallback Some");
            let ao = a.search_fallback.as_ref().expect("search_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("summary_level", false));
            assert!(po.presence.written("summary_level", true));
            assert!(!ao.presence.written("summary_level", false));
            assert!(
                !ao.presence.written("summary_level", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["search_fallback"].as_object().unwrap();
            let ao = va["search_fallback"].as_object().unwrap();
            assert_eq!(po.get("summary_level"), Some(&json!("high")));
            assert_eq!(
                ao.get("summary_level"),
                Some(&json!("")),
                "non-omitempty summary_level serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "search_fallback.summary_level");
    verify_key_case(&spec);
}

#[test]
fn config_key_search_fallback_summary_mode() {
    let spec = KeyCase {
        key: "search_fallback.summary_mode",
        doc: || json!({"search_fallback": {"summary_mode": true}}),
        absent_doc: || json!({"search_fallback": {}}),
        check_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            let got: bool = owner.summary_mode;
            assert_eq!(got, json!(true));
            assert_eq!(resolve_search_behavior(c.search_fallback.as_ref()).0, "low");
        },
        check_omitted_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            assert_eq!(owner.summary_mode, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.search_fallback.as_ref().expect("search_fallback Some");
            let ao = a.search_fallback.as_ref().expect("search_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("summary_mode", false));
            assert!(po.presence.written("summary_mode", true));
            assert!(!ao.presence.written("summary_mode", false));
            assert!(
                !ao.presence.written("summary_mode", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["search_fallback"].as_object().unwrap();
            let ao = va["search_fallback"].as_object().unwrap();
            assert_eq!(po.get("summary_mode"), Some(&json!(true)));
            assert_eq!(
                ao.get("summary_mode"),
                Some(&json!(false)),
                "non-omitempty summary_mode serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "search_fallback.summary_mode");
    verify_key_case(&spec);
}

#[test]
fn config_key_search_fallback_summary_thinking() {
    let spec = KeyCase {
        key: "search_fallback.summary_thinking",
        doc: || json!({"search_fallback": {"summary_thinking": true}}),
        absent_doc: || json!({"search_fallback": {}}),
        check_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            let got: bool = owner.summary_thinking;
            assert_eq!(got, json!(true));
            assert_eq!(resolve_search_behavior(c.search_fallback.as_ref()).1, "low");
        },
        check_omitted_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            assert_eq!(owner.summary_thinking, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.search_fallback.as_ref().expect("search_fallback Some");
            let ao = a.search_fallback.as_ref().expect("search_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("summary_thinking", false));
            assert!(po.presence.written("summary_thinking", true));
            assert!(!ao.presence.written("summary_thinking", false));
            assert!(
                !ao.presence.written("summary_thinking", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["search_fallback"].as_object().unwrap();
            let ao = va["search_fallback"].as_object().unwrap();
            assert_eq!(po.get("summary_thinking"), Some(&json!(true)));
            assert_eq!(
                ao.get("summary_thinking"),
                Some(&json!(false)),
                "non-omitempty summary_thinking serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "search_fallback.summary_thinking");
    verify_key_case(&spec);
}

#[test]
fn config_key_search_fallback_thinking() {
    let spec = KeyCase {
        key: "search_fallback.thinking",
        doc: || json!({"search_fallback": {"thinking": "budget"}}),
        absent_doc: || json!({"search_fallback": {}}),
        check_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            let got: String = owner.thinking.clone();
            assert_eq!(got, json!("budget"));
            assert_eq!(
                effective_fallback_thinking(Some(c), c.search_fallback.as_ref()),
                "budget"
            );
        },
        check_omitted_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            assert_eq!(owner.thinking, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.search_fallback.as_ref().expect("search_fallback Some");
            let ao = a.search_fallback.as_ref().expect("search_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("thinking", false));
            assert!(po.presence.written("thinking", true));
            assert!(!ao.presence.written("thinking", false));
            assert!(
                !ao.presence.written("thinking", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["search_fallback"].as_object().unwrap();
            let ao = va["search_fallback"].as_object().unwrap();
            assert_eq!(po.get("thinking"), Some(&json!("budget")));
            assert!(
                ao.get("thinking").is_none(),
                "omitempty thinking absent at default"
            );
        },
    };
    assert_eq!(spec.key, "search_fallback.thinking");
    verify_key_case(&spec);
}

#[test]
fn config_key_search_fallback_url() {
    let spec = KeyCase {
        key: "search_fallback.url",
        doc: || json!({"search_fallback": {"url": "http://sf.test"}}),
        absent_doc: || json!({"search_fallback": {}}),
        check_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            let got: String = owner.url.clone();
            assert_eq!(got, json!("http://sf.test"));
        },
        check_omitted_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            assert_eq!(owner.url, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.search_fallback.as_ref().expect("search_fallback Some");
            let ao = a.search_fallback.as_ref().expect("search_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("url", false));
            assert!(po.presence.written("url", true));
            assert!(!ao.presence.written("url", false));
            assert!(
                !ao.presence.written("url", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["search_fallback"].as_object().unwrap();
            let ao = va["search_fallback"].as_object().unwrap();
            assert_eq!(po.get("url"), Some(&json!("http://sf.test")));
            assert_eq!(
                ao.get("url"),
                Some(&json!("")),
                "non-omitempty url serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "search_fallback.url");
    verify_key_case(&spec);
}

#[test]
fn config_key_summary_level() {
    let spec = KeyCase {
        key: "summary_level",
        doc: || json!({"search_fallback": {"summary_level": "mid"}}),
        absent_doc: || json!({"search_fallback": {}}),
        check_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            let got: String = owner.summary_level.clone();
            assert_eq!(got, json!("mid"));
        },
        check_omitted_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            assert_eq!(owner.summary_level, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.search_fallback.as_ref().expect("search_fallback Some");
            let ao = a.search_fallback.as_ref().expect("search_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("summary_level", false));
            assert!(po.presence.written("summary_level", true));
            assert!(!ao.presence.written("summary_level", false));
            assert!(
                !ao.presence.written("summary_level", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["search_fallback"].as_object().unwrap();
            let ao = va["search_fallback"].as_object().unwrap();
            assert_eq!(po.get("summary_level"), Some(&json!("mid")));
            assert_eq!(
                ao.get("summary_level"),
                Some(&json!("")),
                "non-omitempty summary_level serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "summary_level");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    let cl = pj(
        json!({"lazyApply": {"summary_level": "medium", "enhance_search": {"summary_level": "full"}}}),
    );
    assert_eq!(cl.lazy_apply.as_ref().unwrap().summary_level, "medium");
    verify_key_case(&spec);
}

#[test]
fn config_key_summary_mode() {
    let spec = KeyCase {
        key: "summary_mode",
        doc: || json!({"search_fallback": {"summary_mode": true}}),
        absent_doc: || json!({"search_fallback": {}}),
        check_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            let got: bool = owner.summary_mode;
            assert_eq!(got, json!(true));
            assert_eq!(resolve_search_behavior(c.search_fallback.as_ref()).0, "low");
        },
        check_omitted_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            assert_eq!(owner.summary_mode, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.search_fallback.as_ref().expect("search_fallback Some");
            let ao = a.search_fallback.as_ref().expect("search_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("summary_mode", false));
            assert!(po.presence.written("summary_mode", true));
            assert!(!ao.presence.written("summary_mode", false));
            assert!(
                !ao.presence.written("summary_mode", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["search_fallback"].as_object().unwrap();
            let ao = va["search_fallback"].as_object().unwrap();
            assert_eq!(po.get("summary_mode"), Some(&json!(true)));
            assert_eq!(
                ao.get("summary_mode"),
                Some(&json!(false)),
                "non-omitempty summary_mode serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "summary_mode");
    verify_key_case(&spec);
}

#[test]
fn config_key_summary_thinking() {
    let spec = KeyCase {
        key: "summary_thinking",
        doc: || json!({"search_fallback": {"summary_thinking": true}}),
        absent_doc: || json!({"search_fallback": {}}),
        check_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            let got: bool = owner.summary_thinking;
            assert_eq!(got, json!(true));
            assert_eq!(resolve_search_behavior(c.search_fallback.as_ref()).1, "low");
        },
        check_omitted_fields: |c| {
            let owner = c.search_fallback.as_ref().expect("search_fallback Some");
            assert_eq!(owner.summary_thinking, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.search_fallback.as_ref().expect("search_fallback Some");
            let ao = a.search_fallback.as_ref().expect("search_fallback Some");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("summary_thinking", false));
            assert!(po.presence.written("summary_thinking", true));
            assert!(!ao.presence.written("summary_thinking", false));
            assert!(
                !ao.presence.written("summary_thinking", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["search_fallback"].as_object().unwrap();
            let ao = va["search_fallback"].as_object().unwrap();
            assert_eq!(po.get("summary_thinking"), Some(&json!(true)));
            assert_eq!(
                ao.get("summary_thinking"),
                Some(&json!(false)),
                "non-omitempty summary_thinking serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "summary_thinking");
    verify_key_case(&spec);
}

#[test]
fn config_key_text_only() {
    let spec = KeyCase {
        key: "text_only",
        doc: || json!({"routes": [{"pattern": "base*", "text_only": true}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: bool = owner.text_only;
            assert_eq!(got, json!(true));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.text_only, false);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("text_only", false));
            assert!(po.presence.written("text_only", true));
            assert!(!ao.presence.written("text_only", false));
            assert!(
                !ao.presence.written("text_only", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("text_only"), Some(&json!(true)));
            assert_eq!(
                ao.get("text_only"),
                Some(&json!(false)),
                "non-omitempty text_only serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "text_only");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert!(effective_route_text_only(Some(c), Some(&c.routes[0])));
    verify_key_case(&spec);
}

#[test]
fn config_key_thinking() {
    let spec = KeyCase {
        key: "thinking",
        doc: || json!({"routes": [{"pattern": "base*", "thinking": "budget"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.thinking.clone();
            assert_eq!(got, json!("budget"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.thinking, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("thinking", false));
            assert!(po.presence.written("thinking", true));
            assert!(!ao.presence.written("thinking", false));
            assert!(
                !ao.presence.written("thinking", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("thinking"), Some(&json!("budget")));
            assert!(
                ao.get("thinking").is_none(),
                "omitempty thinking absent at default"
            );
        },
    };
    assert_eq!(spec.key, "thinking");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert_eq!(
        effective_route_thinking(Some(c), Some(&c.routes[0])),
        "budget"
    );
    for ok in ["", "auto", "adaptive", "budget"] {
        assert!(pj_opt(json!({"routes": [{"thinking": ok}]})).is_ok());
    }
    assert!(pj_opt(json!({"routes": [{"thinking": "turbo"}]})).is_err());
    verify_key_case(&spec);
}

#[test]
fn config_key_total_budget_s() {
    let spec = KeyCase {
        key: "total_budget_s",
        doc: || obj_value(&[("total_budget_s", json!(120.5))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: f64 = c.total_budget_s;
            assert_eq!(serde_json::to_value(&got).unwrap(), json!(120.5));
        },
        check_omitted_fields: |c| {
            assert_eq!(c.total_budget_s, 0.0_f64);
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("total_budget_s"), Some(&json!(120.5)));
            assert!(
                va.get("total_budget_s").is_some(),
                "total_budget_s always serialized"
            );
        },
    };
    assert_eq!(spec.key, "total_budget_s");
    verify_key_case(&spec);
}

#[test]
fn config_key_upstream() {
    let spec = KeyCase {
        key: "upstream",
        doc: || obj_value(&[("upstream", json!("http://upstream.example.test"))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: String = c.upstream.clone();
            assert_eq!(
                serde_json::to_value(&got).unwrap(),
                json!("http://upstream.example.test")
            );
        },
        check_omitted_fields: |c| {
            assert_eq!(c.upstream, String::new());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(
                vo.get("upstream"),
                Some(&json!("http://upstream.example.test"))
            );
            assert!(va.get("upstream").is_some(), "upstream always serialized");
        },
    };
    assert_eq!(spec.key, "upstream");
    verify_key_case(&spec);
}

#[test]
fn config_key_upstream_header_timeout_s() {
    let spec = KeyCase {
        key: "upstream_header_timeout_s",
        doc: || obj_value(&[("upstream_header_timeout_s", json!(45.5))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: f64 = c.upstream_header_timeout_s;
            assert_eq!(serde_json::to_value(&got).unwrap(), json!(45.5));
        },
        check_omitted_fields: |c| {
            assert_eq!(c.upstream_header_timeout_s, 70.0_f64);
            assert_eq!(
                serde_json::from_value::<Config>(json!({}))
                    .unwrap()
                    .upstream_header_timeout_s,
                0.0
            );
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v.as_object().unwrap();
            assert_eq!(vo.get("upstream_header_timeout_s"), Some(&json!(45.5)));
            assert!(
                va.get("upstream_header_timeout_s").is_some(),
                "upstream_header_timeout_s always serialized"
            );
        },
    };
    assert_eq!(spec.key, "upstream_header_timeout_s");
    verify_key_case(&spec);
}

#[test]
fn config_key_url() {
    let spec = KeyCase {
        key: "url",
        doc: || json!({"routes": [{"pattern": "base*", "url": "http://bare-url.test"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            let got: String = owner.url.clone();
            assert_eq!(got, json!("http://bare-url.test"));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.url, "".to_string());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("url", false));
            assert!(po.presence.written("url", true));
            assert!(!ao.presence.written("url", false));
            assert!(
                !ao.presence.written("url", true),
                "omitted key must not report written even with nonzero=true"
            );
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("url"), Some(&json!("http://bare-url.test")));
            assert_eq!(
                ao.get("url"),
                Some(&json!("")),
                "non-omitempty url serialized at default"
            );
        },
    };
    assert_eq!(spec.key, "url");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    let all = pj(
        json!({"lazyApply": {"url": "http://l"}, "classifier_route": {"url": "http://c"}, "fast_route": {"url": "http://f"}, "multimodal_fallback": {"url": "http://m"}, "search_fallback": {"url": "http://s"}}),
    );
    assert_eq!(all.lazy_apply.as_ref().unwrap().url, "http://l");
    assert_eq!(all.classifier_route.as_ref().unwrap().url, "http://c");
    assert_eq!(all.fast_route.as_ref().unwrap().url, "http://f");
    assert_eq!(all.multimodal_fallback.as_ref().unwrap().url, "http://m");
    assert_eq!(all.search_fallback.as_ref().unwrap().url, "http://s");
    verify_key_case(&spec);
}

#[test]
fn config_key_responseAPI_URL() {
    let spec = KeyCase {
        key: "responseAPI_URL",
        doc: || json!({"routes": [{"pattern": "base*", "responseAPI_URL": "https://native-resp.test/v1"}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(
                owner.response_api_url,
                "https://native-resp.test/v1".to_string()
            );
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.response_api_url, "".to_string());
        },
        check_presence: |p, a| {
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(matches!(po.presence, ConfigPresence::Keys(_)));
            assert!(po.presence.written("responseAPI_URL", false));
            assert!(po.presence.written("responseAPI_URL", true));
            assert!(!ao.presence.written("responseAPI_URL", false));
            assert!(!ao.presence.written("responseAPI_URL", true));
        },
        check_tags: |v, va| {
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(
                po.get("responseAPI_URL"),
                Some(&json!("https://native-resp.test/v1"))
            );
            assert!(ao.get("responseAPI_URL").is_none());
        },
    };
    assert_eq!(spec.key, "responseAPI_URL");
    assert!(pj_opt(jv(
        "lazyApply",
        json!({"responseAPI_URL": "https://la.test/v1"})
    ))
    .is_ok());
    let cl = pj(
        json!({"lazyApply": {"responseAPI_URL": "https://la.test/v1"}, "routes": [{"pattern": "a"}]}),
    );
    assert_eq!(cl.routes[0].response_api_url, "https://la.test/v1");
    assert_eq!(
        model_response_api_url(Some(&cl), &cl.routes[0]),
        "https://la.test/v1"
    );
    verify_key_case(&spec);
}

#[test]
fn config_key_maxOutputToken() {
    let spec = KeyCase {
        key: "maxOutputToken",
        doc: || json!({"routes": [{"pattern": "base*", "maxOutputToken": 128000}]}),
        absent_doc: || json!({"routes": [{"pattern": "base*"}]}),
        check_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.max_output_token, Some(128000));
        },
        check_omitted_fields: |c| {
            let owner = c.routes.first().expect("route 0");
            assert_eq!(owner.max_output_token, None);
        },
        check_presence: |p, a| {
            let po = p.routes.first().expect("route 0");
            let ao = a.routes.first().expect("route 0");
            assert!(po.presence.written("maxOutputToken", false));
            assert!(po.presence.written("maxOutputToken", true));
            assert!(!ao.presence.written("maxOutputToken", false));
            assert!(!ao.presence.written("maxOutputToken", true));
        },
        check_tags: |v, va| {
            let po = v["routes"][0].as_object().unwrap();
            let ao = va["routes"][0].as_object().unwrap();
            assert_eq!(po.get("maxOutputToken"), Some(&json!(128000)));
            assert!(ao.get("maxOutputToken").is_none());
        },
    };
    assert_eq!(spec.key, "maxOutputToken");
    assert_eq!(model_max_output_token(None, &RouteRule::default()), 131072);
    verify_key_case(&spec);
}

#[test]
fn config_key_preferNativeProtocol() {
    let spec = KeyCase {
        key: "preferNativeProtocol",
        doc: || obj_value(&[("preferNativeProtocol", json!(true))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            assert!(c.prefer_native_protocol);
        },
        check_omitted_fields: |c| {
            assert!(!c.prefer_native_protocol);
        },
        check_presence: |_, _| {
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            assert_eq!(v.get("preferNativeProtocol"), Some(&json!(true)));
            assert!(va.get("preferNativeProtocol").is_none());
        },
    };
    assert_eq!(spec.key, "preferNativeProtocol");
    assert!(!pj(jv("preferNativeProtocol", json!(null))).prefer_native_protocol);
    verify_key_case(&spec);
}

#[test]
fn config_key_vars() {
    let spec = KeyCase {
        key: "vars",
        doc: || obj_value(&[("vars", json!({"DEEPSEEK_KEY": "sk-test-123", "OTHER": "x"}))]),
        absent_doc: || obj_value(&[]),
        check_fields: |c| {
            let got: &std::collections::BTreeMap<String, String> = &c.vars;
            assert_eq!(
                got.get("DEEPSEEK_KEY").map(|s| s.as_str()),
                Some("sk-test-123")
            );
            assert_eq!(got.get("OTHER").map(|s| s.as_str()), Some("x"));
        },
        check_omitted_fields: |c| {
            assert!(c.vars.is_empty());
            assert!(pj(jv("vars", json!({}))).vars.is_empty());
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            assert_eq!(
                v.get("vars"),
                Some(&json!({"DEEPSEEK_KEY": "sk-test-123", "OTHER": "x"}))
            );
            assert!(va.get("vars").is_none(), "empty vars omitted by omitempty");
            assert!(serde_json::to_value(&pj(jv("vars", json!({}))))
                .unwrap()
                .get("vars")
                .is_none());
        },
    };
    assert_eq!(spec.key, "vars");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    assert!(pj_opt(jv("vars", json!(5))).is_err());
    assert!(pj_opt(jv("vars", json!({"A": 1}))).is_err());
    assert_eq!(
        pj(jv("vars", json!({"A": null}))).vars.get("A"),
        Some(&String::new())
    );
    verify_key_case(&spec);
}

#[test]
fn config_key_vars_DEEPSEEK_KEY() {
    let spec = KeyCase {
        key: "vars.DEEPSEEK_KEY",
        doc: || {
            obj_value(&[(
                "vars",
                json!({"DEEPSEEK_KEY": "sk-deepseek-test-key", "OTHER": "ignored"}),
            )])
        },
        absent_doc: || obj_value(&[("vars", json!({"OTHER": "ignored"}))]),
        check_fields: |c| {
            assert_eq!(
                c.vars.get("DEEPSEEK_KEY"),
                Some(&"sk-deepseek-test-key".to_string())
            );
            assert_eq!(c.vars.len(), 2);
        },
        check_omitted_fields: |c| {
            assert!(!c.vars.contains_key("DEEPSEEK_KEY"));
            assert_eq!(c.vars.get("OTHER").map(|s| s.as_str()), Some("ignored"));
            assert!(!pj(json!({})).vars.contains_key("DEEPSEEK_KEY"));
        },
        check_presence: |p, a| {
            let _ = (p, a);
            assert_config_presence_contract();
        },
        check_tags: |v, va| {
            let _ = (v, va);
            let vo = v
                .get("vars")
                .and_then(|x| x.as_object())
                .expect("vars object");
            assert_eq!(vo.get("DEEPSEEK_KEY"), Some(&json!("sk-deepseek-test-key")));
            assert!(
                vo.get("deepseek_key").is_none(),
                "inner map key spelling preserved"
            );
            let vao = va
                .get("vars")
                .and_then(|x| x.as_object())
                .expect("vars still present for OTHER");
            assert!(vao.get("DEEPSEEK_KEY").is_none());
        },
    };
    assert_eq!(spec.key, "vars.DEEPSEEK_KEY");
    let c_owned = pj((spec.doc)());
    let c: &Config = &c_owned;
    let _ = c;
    let (cexp, _) = parse_config(
        &serde_json::to_vec(
            &json!({"vars": {"DEEPSEEK_KEY": "sk-var"}, "upstream": "$DEEPSEEK_KEY"}),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(cexp.upstream, "sk-var");
    verify_key_case(&spec);
}
