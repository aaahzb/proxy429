use p429_jsonutil::{as_arr, as_obj, as_str, from_slice, obj_str, set_top_level_json_value};
use serde_json::json;

struct SetCase {
    src: &'static str,
    key: &'static str,
    raw: Option<&'static [u8]>,
    want: &'static str,
}

const CASES: &[SetCase] = &[
    SetCase {
        src: "{\n  \"a\": 1,\n  \"ui_lang\": \"zh\",\n  \"b\": 2\n}\n",
        key: "ui_lang",
        raw: Some(b"\"en\""),
        want: "{\n  \"a\": 1,\n  \"ui_lang\": \"en\",\n  \"b\": 2\n}\n",
    },
    SetCase {
        src: "{\"a\":1,\"ui_lang\":\"zh\"}",
        key: "ui_lang",
        raw: Some(b"\"en\""),
        want: "{\"a\":1,\"ui_lang\":\"en\"}",
    },
    SetCase {
        src: "{\n  \"a\": 1,\n  \"ui_lang\": \"zh\",\n  \"b\": 2\n}\n",
        key: "ui_lang",
        raw: None,
        want: "{\n  \"a\": 1,\n  \"b\": 2\n}\n",
    },
    SetCase {
        src: "{\n  \"ui_lang\": \"zh\",\n  \"a\": 1\n}\n",
        key: "ui_lang",
        raw: None,
        want: "{\n  \"a\": 1\n}\n",
    },
    SetCase {
        src: "{\"a\":1,\"ui_lang\":\"zh\"}",
        key: "ui_lang",
        raw: None,
        want: "{\"a\":1}",
    },
    SetCase {
        src: "{\"ui_lang\":\"zh\"}",
        key: "ui_lang",
        raw: None,
        want: "{}",
    },
    SetCase {
        src: "{\"a\":1}",
        key: "ui_lang",
        raw: None,
        want: "{\"a\":1}",
    },
    SetCase {
        src: "{\n  \"a\": 1\n}\n",
        key: "ui_lang",
        raw: Some(b"\"en\""),
        want: "{\n  \"a\": 1,\n  \"ui_lang\": \"en\"\n}\n",
    },
    SetCase {
        src: "{}",
        key: "ui_lang",
        raw: Some(b"\"en\""),
        want: "{\n  \"ui_lang\": \"en\"\n}",
    },
    SetCase {
        src: "{\r\n  \"a\": 1\r\n}\r\n",
        key: "ui_lang",
        raw: Some(b"\"en\""),
        want: "{\r\n  \"a\": 1,\r\n  \"ui_lang\": \"en\"\r\n}\r\n",
    },
    SetCase {
        src: "{\"a\":1,\"thinking\":{\"type\":\"enabled\"}}",
        key: "thinking",
        raw: Some(b"{\"type\":\"disabled\"}"),
        want: "{\"a\":1,\"thinking\":{\"type\":\"disabled\"}}",
    },
    SetCase {
        src: "{\"ui_lang\":\"zh\",\"nested\":{\"ui_lang\":\"fr\"}}",
        key: "ui_lang",
        raw: Some(b"\"en\""),
        want: "{\"ui_lang\":\"en\",\"nested\":{\"ui_lang\":\"fr\"}}",
    },
];

fn run_case(tc: &SetCase) {
    let src = tc.src.as_bytes().to_vec();
    let before = src.clone();
    let got = set_top_level_json_value(&src, tc.key, tc.raw);
    assert!(got.is_some(), "ok=false for {:?}", tc.src);
    let got = got.unwrap();
    assert_eq!(
        String::from_utf8(got.clone()).unwrap(),
        tc.want,
        "got {:?} want {:?}",
        String::from_utf8_lossy(&got),
        tc.want
    );
    assert!(
        from_slice(&got).is_ok(),
        "output is not valid JSON: {:?}",
        String::from_utf8_lossy(&got)
    );
    assert_eq!(src, before, "input slice modified in place");
}

#[test]
fn jsonutil_public_api_signatures_match_contract() {
    use p429_jsonutil::*;
    use serde_json::Value;
    let _: fn(&Value) -> i64 = to_int64;
    let _: fn(&[u8]) -> Option<Vec<FieldSpan>> = locate_top_fields;
    let _: fn(&[u8], &str, Option<&[u8]>) -> Option<Vec<u8>> = set_top_level_json_value;
    let _: for<'a> fn(&'a Value) -> Option<&'a JsonMap> = as_obj;
    let _: for<'a> fn(&'a Value) -> Option<&'a Vec<Value>> = as_arr;
    let _: for<'a> fn(&'a Value) -> &'a str = as_str;
    let _: for<'a> fn(Option<&'a JsonMap>, &str) -> &'a str = obj_str;
    let _: fn(&[u8]) -> Option<JsonMap> = parse_obj_map;
    let _: fn(&Value, bool) -> Vec<u8> = to_go_vec;
    let _: fn(&Value) -> Vec<u8> = to_go_json_vec;
    let _: fn(&Value) -> Vec<u8> = to_go_line;
    let _: fn(&[u8]) -> Result<Value, serde_json::Error> = from_slice;
    let _: fn(&[u8]) -> Option<Value> = parse_go_value;
    let _: fn(&str) -> Vec<u8> = go_json_quote;
    let _: fn(&[u8]) -> Result<Vec<u8>, serde_json::Error> = compact_json;

    // FieldSpan serde rename tags and empty-span JSON array form.
    let span = FieldSpan {
        name: "n".to_string(),
        key_start: 1,
        key_end: 4,
        val_start: 5,
        val_end: 6,
    };
    let cloned = span.clone();
    assert_eq!(cloned, span);
    let v = serde_json::to_value(&[span]).unwrap();
    assert_eq!(
        v,
        serde_json::json!([{"Name":"n","KeyStart":1,"KeyEnd":4,"ValStart":5,"ValEnd":6}])
    );
}

#[test]
fn jsonutil_test_map_accessors() {
    // Port of internal/jsonutil/maps_test.go TestMapAccessors (lines 5-38).
    let obj = json!({"text": "hello", "count": 2.0});
    let got_obj = as_obj(&obj);
    assert!(got_obj.is_some() && got_obj.unwrap().get("text") == Some(&json!("hello")));

    let not_map = json!("not a map");
    assert!(as_obj(&not_map).is_none());

    let arr = json!(["a", "b"]);
    let got_arr = as_arr(&arr);
    assert!(got_arr.map(|a| a.len() == 2).unwrap_or(false));

    assert!(as_arr(&obj).is_none());

    assert_eq!(as_str(&json!("value")), "value");
    assert_eq!(as_str(&json!(42)), "");

    assert_eq!(obj_str(as_obj(&obj), "text"), "hello");
    assert_eq!(obj_str(as_obj(&obj), "count"), "");
    assert_eq!(obj_str(as_obj(&obj), "missing"), "");
}

#[test]
fn jsonutil_test_set_top_level_json_value() {
    // Port of internal/jsonutil/json_test.go TestSetTopLevelJSONValue (lines 10-54).
    for tc in CASES {
        run_case(tc);
    }
    assert!(
        set_top_level_json_value(b"[1,2]", "ui_lang", Some(b"\"en\"")).is_none(),
        "top-level array should return ok=false"
    );
}

#[test]
fn jsonutil_set_top_level_change_value_multiline() {
    run_case(&CASES[0]);
}

#[test]
fn jsonutil_set_top_level_change_value_compact() {
    run_case(&CASES[1]);
}

#[test]
fn jsonutil_set_top_level_delete_middle_key() {
    run_case(&CASES[2]);
}

#[test]
fn jsonutil_set_top_level_delete_first_key() {
    run_case(&CASES[3]);
}

#[test]
fn jsonutil_set_top_level_delete_last_key_compact() {
    run_case(&CASES[4]);
}

#[test]
fn jsonutil_set_top_level_delete_only_key() {
    run_case(&CASES[5]);
}

#[test]
fn jsonutil_set_top_level_delete_absent_key() {
    run_case(&CASES[6]);
}

#[test]
fn jsonutil_set_top_level_append_multiline() {
    run_case(&CASES[7]);
}

#[test]
fn jsonutil_set_top_level_append_empty_object() {
    run_case(&CASES[8]);
}

#[test]
fn jsonutil_set_top_level_append_crlf() {
    run_case(&CASES[9]);
}

#[test]
fn jsonutil_set_top_level_value_can_be_object() {
    run_case(&CASES[10]);
}

#[test]
fn jsonutil_set_top_level_leaves_nested_same_name_untouched() {
    run_case(&CASES[11]);
}
