//! Golden oracle differential tests for `p429-config` against real Go-generated JSONL suites.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use p429_config::types::SearchRoute;
use p429_config::*;
use serde_json::{json, Value};

fn read_golden(name: &str) -> Vec<Value> {
    let path = format!("{}/../../golden/{name}.jsonl", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read golden {path}: {e}"));
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).expect("golden line valid JSON"))
        .collect()
}

fn decode_b64(s: &str) -> Vec<u8> {
    STANDARD.decode(s.as_bytes()).expect("valid base64 in_b64")
}

fn json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(_), Value::Number(_)) => a.as_f64() == b.as_f64(),
        (Value::Array(aa), Value::Array(bb)) => {
            aa.len() == bb.len() && aa.iter().zip(bb.iter()).all(|(x, y)| json_eq(x, y))
        }
        (Value::Object(ao), Value::Object(bo)) => {
            ao.len() == bo.len()
                && ao
                    .iter()
                    .all(|(k, v)| bo.get(k).map(|bv| json_eq(v, bv)).unwrap_or(false))
        }
        _ => a == b,
    }
}

fn assert_json_eq(actual: &Value, expected: &Value, ctx: &str) {
    assert!(
        json_eq(actual, expected),
        "{ctx}\nactual:   {}\nexpected: {}",
        serde_json::to_string_pretty(actual).unwrap_or_default(),
        serde_json::to_string_pretty(expected).unwrap_or_default()
    );
}

/// Go `nil` slices (`routes`, `retry_status_codes`) marshal to JSON `null`, whereas Rust `Vec`
/// serializes `[]`. Normalize top-level `null` to `[]` on both sides for structural comparison.
fn normalize_config_json(v: &mut Value) {
    if let Some(obj) = v.as_object_mut() {
        for key in ["routes", "retry_status_codes"] {
            if obj.get(key).map(|x| x.is_null()).unwrap_or(false) {
                obj.insert(key.to_string(), json!([]));
            }
        }
    }
}

fn opt_cfg_json(c: &Option<Config>) -> Value {
    match c {
        Some(c) => {
            let mut v = serde_json::to_value(c).expect("serialize Config");
            normalize_config_json(&mut v);
            v
        }
        None => Value::Null,
    }
}

fn normalize_expected_cfg(mut v: Value) -> Value {
    normalize_config_json(&mut v);
    v
}

fn result_parts(
    r: Result<(Config, Vec<String>), ConfigError>,
) -> (Option<Config>, Vec<String>, String) {
    match r {
        Ok((c, warns)) => (Some(c), warns, String::new()),
        Err(e) => (None, Vec::new(), e.to_string()),
    }
}

fn str_vec(v: &Value) -> Vec<String> {
    v.as_array()
        .expect("expected JSON array of strings")
        .iter()
        .map(|x| x.as_str().expect("string element").to_string())
        .collect()
}

#[test]
fn golden_config_match_model() {
    let rows = read_golden("config__match_model");
    assert_eq!(rows.len(), 15222, "config__match_model record count");
    for (i, row) in rows.iter().enumerate() {
        assert!(row.get("__panic__").is_none(), "row {i} generator panicked");
        let pattern = row["pattern"].as_str().unwrap();
        let name = row["name"].as_str().unwrap();
        let want_match = row["match"].as_bool().unwrap();
        let want_reserved = row["reserved"].as_bool().unwrap();
        assert_eq!(
            match_model(pattern, name),
            want_match,
            "row {i} match_model({pattern:?}, {name:?})"
        );
        assert_eq!(
            is_reserved_route_pattern(pattern),
            want_reserved,
            "row {i} is_reserved_route_pattern({pattern:?})"
        );
    }
}

#[test]
fn golden_config_materialize_lazy() {
    let rows = read_golden("config__materialize_lazy");
    assert_eq!(rows.len(), 533, "config__materialize_lazy record count");
    let mut ok_count = 0;
    let mut err_count = 0;
    for (i, row) in rows.iter().enumerate() {
        assert!(row.get("__panic__").is_none(), "row {i} generator panicked");
        let input = decode_b64(row["in_b64"].as_str().unwrap());
        let want = &row["want"];
        let want_err = want["err"].as_str().unwrap();
        let res = materialize_lazy_apply(&input);
        if want_err.is_empty() {
            ok_count += 1;
            let out = res.unwrap_or_else(|e| panic!("row {i} expected Ok, got Err: {e}"));
            let want_out = decode_b64(want["out_b64"].as_str().unwrap());
            assert_eq!(
                out,
                want_out,
                "row {i} byte-exact materialize mismatch\ninput:  {:?}\nactual: {:?}\nwant:   {:?}",
                String::from_utf8_lossy(&input),
                String::from_utf8_lossy(&out),
                String::from_utf8_lossy(&want_out)
            );
            assert_eq!(STANDARD.encode(&out), want["out_b64"].as_str().unwrap());
            let semantic: Value = serde_json::from_slice(&out).expect("materialized output JSON");
            assert_json_eq(
                &semantic,
                &want["semantic"],
                &format!("row {i} semantic JSON"),
            );
        } else {
            err_count += 1;
            let err = res.expect_err(&format!("row {i} expected Err({want_err}), got Ok"));
            assert_eq!(
                err.to_string(),
                want_err,
                "row {i} materialize error text mismatch\ninput: {}",
                String::from_utf8_lossy(&input)
            );
            assert_eq!(want["out_b64"].as_str().unwrap(), "");
            assert!(want["semantic"].is_null());
        }
    }
    assert_eq!(ok_count + err_count, 533);
}

#[test]
fn golden_config_parse_load_salvage() {
    let rows = read_golden("config__parse_load_salvage");
    assert_eq!(rows.len(), 533, "config__parse_load_salvage record count");
    for (i, row) in rows.iter().enumerate() {
        assert!(row.get("__panic__").is_none(), "row {i} generator panicked");
        let input = decode_b64(row["in_b64"].as_str().unwrap());
        let want = &row["want"];

        let (pc, pwarns, perr) = result_parts(parse_config(&input));

        let tmp = tempfile::TempDir::new().expect("tempdir");
        let cfg_path = tmp.path().join("config.json");
        std::fs::write(&cfg_path, &input).expect("write temp config");
        let (lc, lwarns, lerr) = result_parts(load_config(&cfg_path));

        let salv = salvage_config(&input);

        assert_eq!(
            perr,
            want["err"].as_str().unwrap(),
            "row {i} parse err\ninput: {}",
            String::from_utf8_lossy(&input)
        );
        assert_eq!(
            lerr,
            want["load_err"].as_str().unwrap(),
            "row {i} load_err\ninput: {}",
            String::from_utf8_lossy(&input)
        );

        assert_json_eq(
            &opt_cfg_json(&pc),
            &normalize_expected_cfg(want["c"].clone()),
            &format!("row {i} c"),
        );
        assert_json_eq(
            &opt_cfg_json(&lc),
            &normalize_expected_cfg(want["load_c"].clone()),
            &format!("row {i} load_c"),
        );
        assert_eq!(pwarns, str_vec(&want["warns"]), "row {i} warns");
        assert_eq!(lwarns, str_vec(&want["load_warns"]), "row {i} load_warns");

        let mut salv_v = serde_json::to_value(&salv).expect("serialize salvage");
        normalize_config_json(&mut salv_v);
        assert_json_eq(
            &salv_v,
            &normalize_expected_cfg(want["salvage"].clone()),
            &format!("row {i} salvage"),
        );
    }
}

#[test]
fn golden_config_effective() {
    let rows = read_golden("config__effective");
    assert_eq!(rows.len(), 5, "config__effective record count");
    for (ri, row) in rows.iter().enumerate() {
        assert!(
            row.get("__panic__").is_none(),
            "row {ri} generator panicked"
        );
        let raw = decode_b64(row["in_b64"].as_str().unwrap());
        let (c, _) = parse_config(&raw).expect("effective base config parses");
        let want = &row["want"];

        assert_eq!(
            allow_no_think_block4_anthropic(Some(&c)),
            want["allow_no_think"].as_bool().unwrap(),
            "row {ri} allow_no_think"
        );

        let cls_modes = json!({
            "cc": classifier_thinking_mode_for(Some(&c), ClassifierSource::Cc),
            "codex": classifier_thinking_mode_for(Some(&c), ClassifierSource::Codex),
            "grok": classifier_thinking_mode_for(Some(&c), ClassifierSource::Grok),
        });
        assert_json_eq(
            &cls_modes,
            &want["cls_modes"],
            &format!("row {ri} cls_modes"),
        );

        let mut cls_off2low: Vec<String> = Vec::new();
        cls_off2low.push(classifier_convert_off2low(Some(&c), None));
        for rr in &c.routes {
            cls_off2low.push(classifier_convert_off2low(Some(&c), Some(rr)));
        }
        assert_json_eq(
            &serde_json::to_value(&cls_off2low).unwrap(),
            &want["cls_off2low"],
            &format!("row {ri} cls_off2low"),
        );

        assert_json_eq(
            &serde_json::to_value(lazy_apply_for(Some(&c), false)).unwrap(),
            &want["lazy_opt_false"],
            &format!("row {ri} lazy_opt_false"),
        );
        assert_json_eq(
            &serde_json::to_value(lazy_apply_for(Some(&c), true)).unwrap(),
            &want["lazy_opt_true"],
            &format!("row {ri} lazy_opt_true"),
        );

        let (si, st) = resolve_search_behavior(c.search_fallback.as_ref());
        assert_json_eq(
            &json!([si, st]),
            &want["search_resolve"],
            &format!("row {ri} search_resolve"),
        );
        let (si_nil, st_nil) = resolve_search_behavior(None);
        assert_json_eq(
            &json!([si_nil, st_nil]),
            &want["search_resolve_nil"],
            &format!("row {ri} search_resolve_nil"),
        );

        let mut rrs: Vec<Option<&RouteRule>> = vec![None];
        for rr in &c.routes {
            rrs.push(Some(rr));
        }
        let mut got_per_rr: Vec<Value> = Vec::new();
        for rr in &rrs {
            for sf in [None, c.search_fallback.as_ref()] {
                let direct: SearchRoute = effective_direct_search_settings(Some(&c), *rr);
                let fb: SearchRoute = effective_fallback_search_settings(Some(&c), *rr, sf);
                got_per_rr.push(json!({
                    "rr_ptr": rr.is_some(),
                    "sf_nil": sf.is_none(),
                    "text_only": effective_route_text_only(Some(&c), *rr),
                    "no_search": effective_route_no_search(Some(&c), *rr),
                    "thinking": effective_route_thinking(Some(&c), *rr),
                    "direct_search": serde_json::to_value(&direct).unwrap(),
                    "fallback_search": serde_json::to_value(&fb).unwrap(),
                    "guard": effective_search_guard(Some(&c), *rr, sf),
                    "fb_think": effective_fallback_thinking(Some(&c), sf),
                }));
            }
        }
        assert_eq!(got_per_rr.len(), want["per_rr"].as_array().unwrap().len());
        for (i, (got, exp)) in got_per_rr
            .iter()
            .zip(want["per_rr"].as_array().unwrap())
            .enumerate()
        {
            assert_json_eq(got, exp, &format!("row {ri} per_rr[{i}]"));
        }

        assert_eq!(want["c2l"].as_array().unwrap().len(), 20);
        for (i, entry) in want["c2l"].as_array().unwrap().iter().enumerate() {
            let local = entry["local"].as_str().unwrap();
            let lw = entry["lw"].as_bool().unwrap();
            let opt = entry["opt"].as_bool().unwrap();
            let got = json!({
                "local": local,
                "lw": lw,
                "opt": opt,
                "v": effective_convert_off2low(Some(&c), local, lw, opt),
            });
            assert_json_eq(&got, entry, &format!("row {ri} c2l[{i}]"));
        }

        for (i, entry) in want["match_routes"].as_array().unwrap().iter().enumerate() {
            let model = entry["model"].as_str().unwrap();
            let route = match_route_rule(&c, model);
            assert_json_eq(
                &serde_json::to_value(route).unwrap(),
                &entry["route"],
                &format!("row {ri} match_routes[{i}] ({model})"),
            );
        }

        assert_eq!(
            has_catch_all_route(&c.routes),
            want["has_catch_all"].as_bool().unwrap(),
            "row {ri} has_catch_all"
        );
    }
}

#[test]
fn golden_config_key_notices() {
    let rows = read_golden("config__key_notices");
    assert_eq!(rows.len(), 12, "config__key_notices record count");
    let mut key_rows = 0;
    let mut legacy_rows = 0;
    for row in &rows {
        if let Some(key) = row.get("key").and_then(|v| v.as_str()) {
            key_rows += 1;
            assert_eq!(
                removed_key_warning_en(key),
                row["removed_en"].as_str().unwrap(),
                "removed_en({key})"
            );
            assert_eq!(
                config_key_notice_en(key),
                row["notice_en"].as_str().unwrap(),
                "notice_en({key})"
            );
        }
        if let Some(doc) = row.get("legacy_doc").and_then(|v| v.as_str()) {
            legacy_rows += 1;
            // Generator: json.Unmarshal(d, &top map[string]json.RawMessage); renameLegacyConfigKeys(json.Marshal(top))
            let top = p429_config::godecode::parse_map_raw(doc.as_bytes())
                .unwrap()
                .expect("legacy doc is an object");
            let marshaled = p429_config::godecode::to_go_json_vec(
                &p429_config::godecode::JsonNode::Object(top),
                true,
            );
            let (b, w) = rename_legacy_config_keys(&marshaled);
            let trimmed = trim_ascii_ws(&b);
            let want = &row["rename"];
            assert_eq!(
                STANDARD.encode(trimmed),
                want["out_b64"].as_str().unwrap(),
                "rename out_b64 for {doc}: got {:?}",
                String::from_utf8_lossy(trimmed)
            );
            assert_eq!(w, str_vec(&want["warns"]), "rename warns for {doc}");
        }
    }
    assert_eq!(key_rows, 10);
    assert_eq!(legacy_rows, 2);
}

fn trim_ascii_ws(mut b: &[u8]) -> &[u8] {
    while let Some((first, rest)) = b.split_first() {
        if first.is_ascii_whitespace() {
            b = rest;
        } else {
            break;
        }
    }
    while let Some((last, rest)) = b.split_last() {
        if last.is_ascii_whitespace() {
            b = rest;
        } else {
            break;
        }
    }
    b
}
