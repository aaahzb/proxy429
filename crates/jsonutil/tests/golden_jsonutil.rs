use std::path::Path;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use p429_jsonutil::{
    as_arr, as_obj, as_str, locate_top_fields, obj_str, set_top_level_json_value, to_int64, JsonMap,
};
use serde_json::{json, Map, Value};

fn read_jsonl(name: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../golden")
        .join(format!("{}.jsonl", name));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read {}: {}", path.display(), e));
    let rows: Vec<Value> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("valid JSONL row"))
        .collect();
    rows
}

fn decode_b64_field(v: &Value, field: &str) -> Vec<u8> {
    STANDARD
        .decode(
            v[field]
                .as_str()
                .unwrap_or_else(|| panic!("missing {}", field)),
        )
        .expect("valid base64")
}

#[test]
fn golden_jsonutil_locate_top_fields() {
    let rows = read_jsonl("jsonutil__locate_top_fields");
    assert_eq!(rows.len(), 556, "locate_top_fields golden record count");
    let mut ok_count = 0usize;
    for (i, row) in rows.iter().enumerate() {
        let input = decode_b64_field(row, "in_b64");
        let want = &row["want"];
        assert!(
            want.get("__panic__").is_none(),
            "row {} unexpectedly recorded Go panic",
            i
        );
        let want_ok = want["ok"].as_bool().expect("want.ok bool");
        let got = locate_top_fields(&input);
        assert_eq!(
            got.is_some(),
            want_ok,
            "row {} ok mismatch for input {:?}",
            i,
            String::from_utf8_lossy(&input)
        );
        let spans_val = match &got {
            Some(spans) => serde_json::to_value(spans).expect("serialize spans"),
            None => json!([]),
        };
        assert_eq!(
            &spans_val,
            &want["spans"],
            "row {} spans mismatch for input {:?}",
            i,
            String::from_utf8_lossy(&input)
        );
        if want_ok {
            ok_count += 1;
        }
    }
    assert_eq!(ok_count, 530);
}

#[test]
fn golden_jsonutil_set_top_level() {
    let rows = read_jsonl("jsonutil__set_top_level");
    assert_eq!(rows.len(), 13_900, "set_top_level golden record count");
    let mut labels = std::collections::BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        let input = decode_b64_field(row, "in_b64");
        let key = row["key"].as_str().expect("key str");
        let label = row["raw_label"].as_str().expect("raw_label str");
        let has_raw = row["has_raw"].as_bool().expect("has_raw bool");
        labels.insert(label.to_string());
        let raw: Option<Vec<u8>> = match label {
            "nil_delete" => {
                assert!(!has_raw, "nil_delete must have has_raw=false");
                None
            }
            "null" => Some(b"null".to_vec()),
            "str" => Some(b"\"val-x\"".to_vec()),
            "obj" => Some(b"{\"type\":\"disabled\"}".to_vec()),
            "bool" => Some(b"true".to_vec()),
            other => panic!("unexpected raw_label {:?} at row {}", other, i),
        };
        if label != "nil_delete" {
            assert!(has_raw, "{} must have has_raw=true", label);
        }
        let want = &row["want"];
        assert!(
            want.get("__panic__").is_none(),
            "row {} unexpectedly recorded Go panic",
            i
        );
        let want_ok = want["ok"].as_bool().expect("want.ok bool");
        let got = set_top_level_json_value(&input, key, raw.as_deref());
        assert_eq!(
            got.is_some(),
            want_ok,
            "row {} set ok mismatch for key {:?} label {}",
            i,
            key,
            label
        );
        if want_ok {
            let got_bytes = got.unwrap();
            let want_bytes = decode_b64_field(&want, "out_b64");
            assert_eq!(
                got_bytes,
                want_bytes,
                "row {} set output bytes mismatch for key {:?} label {} input {:?}",
                i,
                key,
                label,
                String::from_utf8_lossy(&input)
            );
        }
    }
    assert_eq!(
        labels.into_iter().collect::<Vec<_>>(),
        vec!["bool", "nil_delete", "null", "obj", "str"]
    );
}

#[test]
fn golden_jsonutil_helpers() {
    let rows = read_jsonl("jsonutil__helpers");
    assert_eq!(rows.len(), 18, "helpers golden record count");
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row["idx"].as_u64().unwrap() as usize, i);
        let v = row["v_json"].clone();
        let jd = &row["json_decoded"];

        assert_eq!(
            to_int64(&v),
            jd["to_int64"].as_i64().unwrap(),
            "row {} to_int64 mismatch for {:?}",
            i,
            v
        );

        let got_obj = match as_obj(&v) {
            Some(m) => Value::Object(m.clone()),
            None => Value::Null,
        };
        assert_eq!(
            got_obj, jd["as_obj"],
            "row {} as_obj mismatch for {:?}",
            i, v
        );
        // as_obj/as_arr/as_str also match Go's go_typed assertions on all rows.
        assert_eq!(got_obj, row["go_typed"]["as_obj"]);

        let got_arr = match as_arr(&v) {
            Some(a) => Value::Array(a.clone()),
            None => Value::Null,
        };
        assert_eq!(
            got_arr, jd["as_arr"],
            "row {} as_arr mismatch for {:?}",
            i, v
        );
        assert_eq!(got_arr, row["go_typed"]["as_arr"]);

        assert_eq!(
            as_str(&v),
            jd["as_str"].as_str().unwrap(),
            "row {} as_str mismatch for {:?}",
            i,
            v
        );
        assert_eq!(as_str(&v), row["go_typed"]["as_str"].as_str().unwrap());

        let mut m: JsonMap = Map::new();
        m.insert("x".to_string(), v.clone());
        assert_eq!(
            obj_str(Some(&m), "x"),
            jd["obj_str"].as_str().unwrap(),
            "row {} obj_str mismatch for {:?}",
            i,
            v
        );
        assert_eq!(obj_str(None, "x"), "");
    }
}
