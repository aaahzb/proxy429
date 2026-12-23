use p429_jsonutil::{
    as_arr, as_obj, as_str, compact_json, from_slice, go_json_quote, obj_str, parse_go_value,
    parse_obj_map, to_go_json_vec, to_go_line, to_go_vec, to_int64,
};
use serde_json::{json, Value};

#[test]
fn jsonutil_to_int64_cases() {
    assert_eq!(to_int64(&json!(0)), 0);
    assert_eq!(to_int64(&json!(42)), 42);
    assert_eq!(to_int64(&json!(-17)), -17);
    assert_eq!(to_int64(&json!(3.99)), 3);
    assert_eq!(to_int64(&json!(-3.99)), -3);
    assert_eq!(to_int64(&json!(1.5)), 1);
    assert_eq!(to_int64(&json!(1e18)), 1_000_000_000_000_000_000);
    assert_eq!(to_int64(&json!(true)), 0);
    assert_eq!(to_int64(&json!(false)), 0);
    assert_eq!(to_int64(&json!("123")), 0);
    assert_eq!(to_int64(&json!("str")), 0);
    assert_eq!(to_int64(&Value::Null), 0);
    assert_eq!(to_int64(&json!([1, 2])), 0);
    assert_eq!(to_int64(&json!({"k": 5})), 0);
}

#[test]
fn jsonutil_map_accessor_edge_cases() {
    assert!(as_obj(&Value::Null).is_none());
    assert!(as_obj(&json!([1])).is_none());
    assert!(as_arr(&Value::Null).is_none());
    assert!(as_arr(&json!({"a":1})).is_none());
    assert_eq!(as_str(&Value::Null), "");
    assert_eq!(as_str(&json!(true)), "");
    assert_eq!(obj_str(None, "anything"), "");

    let mut m = parse_obj_map(b"{\"a\":\"x\",\"b\":null,\"n\":7}").unwrap();
    assert_eq!(obj_str(Some(&m), "a"), "x");
    assert_eq!(obj_str(Some(&m), "b"), "");
    assert_eq!(obj_str(Some(&m), "n"), "");
    assert_eq!(obj_str(Some(&m), "absent"), "");
    m.insert("empty".to_string(), json!(""));
    assert_eq!(obj_str(Some(&m), "empty"), "");
}

#[test]
fn jsonutil_parse_obj_map_cases() {
    assert_eq!(parse_obj_map(b"{}"), Some(serde_json::Map::new()));
    let m = parse_obj_map(b"  {\"b\": 1.5, \"a\": \"x\", \"nested\": {\"k\": true}} \r\n").unwrap();
    assert_eq!(m.get("a"), Some(&json!("x")));
    assert_eq!(m.get("b").unwrap().as_f64(), Some(1.5));
    assert_eq!(m["nested"]["k"], json!(true));
    assert_eq!(parse_obj_map(b"null"), None);
    assert_eq!(parse_obj_map(b"[1,2]"), None);
    assert_eq!(parse_obj_map(b"\"str\""), None);
    assert_eq!(parse_obj_map(b"123"), None);
    assert_eq!(parse_obj_map(b"{\"a\":1"), None);
    assert_eq!(parse_obj_map(b"{\"a\":1} extra"), None);
    assert_eq!(parse_obj_map(b""), None);
}

#[test]
fn jsonutil_from_slice_unbounded_depth_and_full_input() {
    let v = from_slice(b"{\"n\": 42, \"f\": 1.5}").unwrap();
    assert!(v["n"].is_number());
    assert_eq!(v["n"].as_u64(), Some(42));
    assert_eq!(v["f"].as_f64(), Some(1.5));

    // Deep nesting well beyond serde_json's default 128 limit and well beyond 128/200.
    let depth = 200;
    let mut bytes = Vec::new();
    for _ in 0..depth {
        bytes.push(b'[');
    }
    bytes.extend_from_slice(b"1");
    for _ in 0..depth {
        bytes.push(b']');
    }
    let parsed = from_slice(&bytes).expect("200-deep array parses with recursion limit disabled");
    let mut cur = &parsed;
    for _ in 0..depth {
        cur = &cur.as_array().unwrap()[0];
    }
    assert_eq!(cur.as_i64(), Some(1));

    // Object deep nesting and trailing-garbage rejection via de.end().
    let mut obj_bytes = Vec::new();
    for _ in 0..depth {
        obj_bytes.extend_from_slice(b"{\"a\":");
    }
    obj_bytes.push(b'1');
    for _ in 0..depth {
        obj_bytes.push(b'}');
    }
    assert!(from_slice(&obj_bytes).is_ok());
    let mut trailing = obj_bytes.clone();
    trailing.extend_from_slice(b" {}");
    assert!(from_slice(&trailing).is_err());
    assert!(from_slice(b"").is_err());
    assert!(from_slice(b"   ").is_err());
    assert!(from_slice(b"{\"a\":1,}").is_err());
}

#[test]
fn jsonutil_parse_go_value_float64_semantics() {
    let v = parse_go_value(b"{\"a\":1,\"b\":1.0,\"c\":-0,\"d\":100,\"e\":1e21}").unwrap();
    assert_eq!(
        to_go_json_vec(&v),
        b"{\"a\":1,\"b\":1,\"c\":-0,\"d\":100,\"e\":1e+21}"
    );
    let v2 = parse_go_value(b"[1, 1.0, 1e20, 1e-6, 1e-7, -0.0]").unwrap();
    assert_eq!(
        to_go_json_vec(&v2),
        b"[1,1,100000000000000000000,0.000001,1e-7,-0]"
    );

    // Big integers round to float64 like Go json.Unmarshal into interface{}.
    let big = parse_go_value(b"[18446744073709551615, 9007199254740993]").unwrap();
    assert_eq!(
        to_go_json_vec(&big),
        b"[18446744073709552000,9007199254740992]"
    );

    // Exactly rounded float parsing (serde_json default parser is 1 ULP off on 93e284).
    let r = parse_go_value(b"93e284").unwrap();
    assert_eq!(to_go_json_vec(&r), b"9.3e+285");

    // Duplicate keys: last wins like Go map[string]interface{}.
    let dup = parse_go_value(b"{\"a\":1,\"a\":2}").unwrap();
    assert_eq!(to_go_json_vec(&dup), b"{\"a\":2}");

    // Non-finite overflow and malformed or trailing input return None.
    assert_eq!(parse_go_value(b"1e1000"), None);
    assert_eq!(parse_go_value(b"-1e1000"), None);
    assert_eq!(parse_go_value(b"[1e1000]"), None);
    assert_eq!(parse_go_value(b"{\"a\":1} {\"b\":2}"), None);
    assert_eq!(parse_go_value(b"NaN"), None);
    assert_eq!(parse_go_value(b"Infinity"), None);
    assert_eq!(parse_go_value(b""), None);

    // Go unquotes invalid surrogates to U+FFFD like json.Unmarshal.
    let sur = parse_go_value(br#"{"s":"\ud800","p":"\ud83d\ude00"}"#).unwrap();
    assert_eq!(as_str(&sur["s"]), "\u{FFFD}");
    assert_eq!(as_str(&sur["p"]), "😀");

    // Top-level scalars and null.
    assert_eq!(parse_go_value(b"null").unwrap(), Value::Null);
    assert_eq!(parse_go_value(b" true ").unwrap(), json!(true));
    assert_eq!(parse_go_value(br#""hi""#).unwrap(), json!("hi"));
    assert_eq!(parse_go_value(b"1e-1000").unwrap(), json!(0.0));

    // Deep nesting (200) works and converts numbers at depth.
    let deep = format!("{}1{}", "[".repeat(200), "]".repeat(200));
    let pv = parse_go_value(deep.as_bytes()).unwrap();
    assert_eq!(to_go_json_vec(&pv), deep.as_bytes());
}

#[test]
fn jsonutil_to_go_vec_exact_strings() {
    // Keys sort by raw string bytes before escaping: "<k>" (0x3c) precedes "a" (0x61).
    let v = json!({"b": 1, "a": "<>&\u{2028}\u{2029}", "<k>": "v", "list": [true, null, 1.5]});
    assert_eq!(
        String::from_utf8(to_go_json_vec(&v)).unwrap(),
        "{\"\\u003ck\\u003e\":\"v\",\"a\":\"\\u003c\\u003e\\u0026\\u2028\\u2029\",\"b\":1,\"list\":[true,null,1.5]}"
    );
    // With escape_html = false, <, >, & stay literal but U+2028/U+2029 still escape (Go appendString).
    assert_eq!(
        String::from_utf8(to_go_vec(&v, false)).unwrap(),
        "{\"<k>\":\"v\",\"a\":\"<>&\\u2028\\u2029\",\"b\":1,\"list\":[true,null,1.5]}"
    );
    assert_eq!(to_go_json_vec(&json!({})), b"{}".to_vec());
    assert_eq!(to_go_json_vec(&json!([])), b"[]".to_vec());
    assert_eq!(to_go_json_vec(&Value::Null), b"null".to_vec());

    // to_go_line = Go json.Encoder.Encode (sorted keys, HTML escaping, trailing newline).
    let err_body = json!({"error": {"type": "invalid_request_error", "message": "bad <input>"}});
    assert_eq!(
        to_go_line(&err_body),
        b"{\"error\":{\"message\":\"bad \\u003cinput\\u003e\",\"type\":\"invalid_request_error\"}}\n".to_vec()
    );
}

#[test]
fn jsonutil_float_formatting_boundaries() {
    let cases: Vec<(f64, &str)> = vec![
        (0.0, "0"),
        (-0.0, "-0"),
        (1.0, "1"),
        (-1.0, "-1"),
        (100.0, "100"),
        (1.5, "1.5"),
        (1e3, "1000"),
        (1e20, "100000000000000000000"),
        (1e21, "1e+21"),
        (1e-6, "0.000001"),
        (1e-7, "1e-7"),
        (1e-9, "1e-9"),
        (1.23e-9, "1.23e-9"),
        (1e-5, "0.00001"),
        (1e22, "1e+22"),
        (1e100, "1e+100"),
        (-1e-7, "-1e-7"),
        (-1e21, "-1e+21"),
        (f64::from_bits(1), "5e-324"),
        (f64::MAX, "1.7976931348623157e+308"),
        (0.30000000000000004, "0.30000000000000004"),
        (1e-308, "1e-308"),
        (9.999999999999999e20, "999999999999999900000"),
        (1.2345678901234568e17, "123456789012345680"),
        // Round-to-even tie case (Go Dragonbox and ryu both tie to even).
        (f64::from_bits(0x4313107cc8737205), "1341538170625153.2"),
    ];
    for (f, want) in cases {
        assert_eq!(
            String::from_utf8(to_go_vec(&json!(f), true)).unwrap(),
            want,
            "float {} mismatch",
            f
        );
        assert_eq!(
            String::from_utf8(to_go_vec(&parse_go_value(want.as_bytes()).unwrap(), true)).unwrap(),
            want,
            "parse+marshal roundtrip {} mismatch",
            want
        );
    }
}

#[test]
fn jsonutil_go_json_quote_cases() {
    let cases: Vec<(&str, &str)> = vec![
        ("", "\"\""),
        ("<>&", "\"\\u003c\\u003e\\u0026\""),
        ("\u{2028}\u{2029}", "\"\\u2028\\u2029\""),
        ("\x7f", "\"\x7f\""),
        ("\x00\x1f", "\"\\u0000\\u001f\""),
        ("'", "\"'\""),
        ("/", "\"/\""),
        ("\x08\x0c\n\r\t", "\"\\b\\f\\n\\r\\t\""),
        ("\\\"", "\"\\\\\\\"\""),
        ("中文", "\"中文\""),
        ("<>&\"\\", "\"\\u003c\\u003e\\u0026\\\"\\\\\""),
    ];
    for (s, want) in cases {
        assert_eq!(
            String::from_utf8(go_json_quote(s)).unwrap(),
            want,
            "quote {:?}",
            s
        );
    }
}

#[test]
fn jsonutil_compact_json_behavior() {
    // Preserves key order, number lexemes, escapes, and spaces inside strings verbatim.
    assert_eq!(
        compact_json(
            b"  {\n  \"z\" : 1e2 , \"a\" : \"x  y\\/\\u0041<>&\\u2028\" , \"n\" : 1.00 }\r\n"
        )
        .unwrap(),
        b"{\"z\":1e2,\"a\":\"x  y\\/\\u0041<>&\\u2028\",\"n\":1.00}".to_vec()
    );
    assert_eq!(compact_json(b" \t\r\n123 \r\n ").unwrap(), b"123".to_vec());
    assert_eq!(compact_json(b" true ").unwrap(), b"true".to_vec());
    assert_eq!(compact_json(b"\"a b\"").unwrap(), b"\"a b\"".to_vec());
    assert_eq!(compact_json(b"{ }").unwrap(), b"{}".to_vec());
    assert_eq!(compact_json(b"[ ]").unwrap(), b"[]".to_vec());
    assert_eq!(
        compact_json(b"{\"a\":1,\"a\":2}").unwrap(),
        b"{\"a\":1,\"a\":2}".to_vec()
    );

    // Like Go json.Compact, syntax-valid values that overflow float64 or have lone
    // surrogate escapes are preserved byte-for-byte without parse-and-remarshal.
    assert_eq!(
        compact_json(b"{\"a\": 1e1000}").unwrap(),
        b"{\"a\":1e1000}".to_vec()
    );
    assert_eq!(
        compact_json(b"{\"a\": \"\\ud800\"}").unwrap(),
        b"{\"a\":\"\\ud800\"}".to_vec()
    );

    let bad: Vec<&[u8]> = vec![
        b"",
        b"   \n",
        b"{",
        b"{\"a\":1",
        b"{\"a\":1,}",
        b"{\"a\":1}x",
        b"[1,]",
        b"[1 2]",
        b"{1:2}",
        b"{'a':1}",
        b"tru",
        b"nul",
        b"01",
        b"1e",
        b"1.",
        b"-",
        b"\"unclosed",
        b"\"bad\\x41\"",
        b"\"line\nbreak\"",
        b"{} {}",
        b"null null",
        b"[1,2",
        b"{\"a\" 1}",
        b"{\"a\":1,,\"b\":2}",
    ];
    for input in bad {
        assert!(
            compact_json(input).is_err(),
            "compact_json should reject {:?}",
            String::from_utf8_lossy(input)
        );
    }

    // Go scanner maxNestingDepth = 10,000 for Compact over the whole input.
    let ok_arr = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
    assert!(compact_json(ok_arr.as_bytes()).is_ok());
    let too_deep_arr = format!("{}{}", "[".repeat(10_001), "]".repeat(10_001));
    assert!(compact_json(too_deep_arr.as_bytes()).is_err());

    // Verified Go behavior: value inside outer { counts outer { toward Compact depth,
    // so 9,999 nested arrays inside {"a":...} is ok and 10,000 fails Compact (but
    // LocateTopFields uses a fresh scanner per value and allows 10,000).
    let nested_9999 = format!("{{\"a\":{}{}}}", "[".repeat(9_999), "]".repeat(9_999));
    assert!(compact_json(nested_9999.as_bytes()).is_ok());
    assert!(p429_jsonutil::locate_top_fields(nested_9999.as_bytes()).is_some());
    let nested_10000 = format!("{{\"a\":{}{}}}", "[".repeat(10_000), "]".repeat(10_000));
    assert!(compact_json(nested_10000.as_bytes()).is_err());
    assert!(p429_jsonutil::locate_top_fields(nested_10000.as_bytes()).is_some());
    let nested_10001 = format!("{{\"a\":{}{}}}", "[".repeat(10_001), "]".repeat(10_001));
    assert!(p429_jsonutil::locate_top_fields(nested_10001.as_bytes()).is_none());
}
