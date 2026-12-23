use p429_jsonutil::{locate_top_fields, set_top_level_json_value, FieldSpan};
use serde_json::json;

#[test]
fn jsonutil_locate_top_fields_basic_spans() {
    let body = b"{\n  \"model\" : \"claude\",\n  \"thinking\": {\"type\":\"enabled\",\"budget_tokens\":1024},\n  \"stream\": true\n}\n";
    let spans = locate_top_fields(body).unwrap();
    assert_eq!(spans.len(), 3);
    assert_eq!(spans[0].name, "model");
    assert_eq!(&body[spans[0].key_start..spans[0].key_end], b"\"model\"");
    assert_eq!(&body[spans[0].val_start..spans[0].val_end], b"\"claude\"");
    assert_eq!(spans[1].name, "thinking");
    assert_eq!(
        &body[spans[1].val_start..spans[1].val_end],
        b"{\"type\":\"enabled\",\"budget_tokens\":1024}"
    );
    assert_eq!(spans[2].name, "stream");
    assert_eq!(&body[spans[2].val_start..spans[2].val_end], b"true");
    assert!(spans[0].key_end <= spans[0].val_start);
    let expected_val0 = body.windows(8).position(|w| w == b"\"claude\"").unwrap();
    assert_eq!(spans[0].val_start, expected_val0);
    assert_eq!(spans[0].val_end, expected_val0 + 8);
}

#[test]
fn jsonutil_locate_top_fields_duplicates_and_nested() {
    let body = b"{\"a\":1,\"nested\":{\"a\":9},\"a\":2}";
    let spans = locate_top_fields(body).unwrap();
    assert_eq!(spans.len(), 3);
    assert_eq!(spans[0].name, "a");
    assert_eq!(spans[1].name, "nested");
    assert_eq!(spans[2].name, "a");
    assert_eq!(&body[spans[0].val_start..spans[0].val_end], b"1");
    assert_eq!(&body[spans[2].val_start..spans[2].val_end], b"2");
    assert_eq!(&body[spans[1].val_start..spans[1].val_end], b"{\"a\":9}");

    // Literal plain key works; escaped spelling of the same decoded key fails findKeySpan.
    let plain = br#"{"aA":1}"#;
    assert_eq!(
        locate_top_fields(plain).unwrap(),
        vec![FieldSpan {
            name: "aA".into(),
            key_start: 1,
            key_end: 5,
            val_start: 6,
            val_end: 7
        }]
    );
    assert!(locate_top_fields(br#"{"\u0061A":1}"#).is_none());
    assert!(locate_top_fields(br#"{"\ud83d\ude00":1}"#).is_none());
    assert!(locate_top_fields(r#"{"😀":1}"#.as_bytes()).is_some());
    assert!(locate_top_fields(br#"{"a\"b":1}"#).is_none());

    // Non-ASCII literal UTF-8 key matches verbatim.
    let cn = "{\"中文\": [1, 2]}".as_bytes();
    let cs = locate_top_fields(cn).unwrap();
    assert_eq!(cs[0].name, "中文");
    assert_eq!(&cn[cs[0].key_start..cs[0].key_end], "\"中文\"".as_bytes());
    assert_eq!(&cn[cs[0].val_start..cs[0].val_end], b"[1, 2]");
}

#[test]
fn jsonutil_locate_top_fields_stream_decoder_quirks() {
    // Port matches Go json.Decoder token loop (does not consume final '}' token).
    for s in [
        br#"{"a":1"#.as_slice(),
        br#"{"a":1]"#,
        br#"{"a":1} trailing"#,
        br#"{"a":1}"#,
    ] {
        let sp = locate_top_fields(s).unwrap_or_else(|| panic!("expected Some for {:?}", s));
        assert_eq!(sp.len(), 1);
        assert_eq!(&s[sp[0].val_start..sp[0].val_end], b"1");
    }
    assert_eq!(locate_top_fields(b"{"), Some(Vec::new()));
    assert_eq!(locate_top_fields(b"{ }"), Some(Vec::new()));
    assert_eq!(locate_top_fields(b"{}"), Some(Vec::new()));

    for bad in [
        br#"{"a":1,}"#.as_slice(),
        br#"{"a":1, "#,
        br#"{1:2}"#,
        br#"{"a" 1}"#,
        br#"{"a":}"#,
        br#"{"a":tru}"#,
        br#"[1,2]"#,
        br#""just a string""#,
        br#"null"#,
        br#"true"#,
        br#""#,
        br#"   "#,
        br#"{"a":"\q"}"#,
    ] {
        assert!(
            locate_top_fields(bad).is_none(),
            "expected None for {:?}",
            String::from_utf8_lossy(bad)
        );
    }

    // Value types including 1e1000 (RawMessage does not convert to float64) and spaces.
    let b = b"{\"big\":  1e1000  , \"s\":   \"hello\"  }";
    let sp = locate_top_fields(b).unwrap();
    assert_eq!(&b[sp[0].val_start..sp[0].val_end], b"1e1000");
    assert_eq!(&b[sp[1].val_start..sp[1].val_end], b"\"hello\"");

    // FieldSpan serde tags match Go json.Marshal struct field names.
    let s = FieldSpan {
        name: "k".into(),
        key_start: 1,
        key_end: 4,
        val_start: 6,
        val_end: 7,
    };
    assert_eq!(
        serde_json::to_value(&s).unwrap(),
        json!({"Name":"k","KeyStart":1,"KeyEnd":4,"ValStart":6,"ValEnd":7})
    );
}

#[test]
fn jsonutil_locate_top_fields_key_collision_cases() {
    // Quoted phrase inside a prior string value must not steal findKeySpan's backward search.
    let body = br#"{"note":"\"ui_lang\": \"fake\"","ui_lang":"zh"}"#;
    let sp = locate_top_fields(body).unwrap();
    assert_eq!(sp.len(), 2);
    assert_eq!(sp[1].name, "ui_lang");
    assert_eq!(&body[sp[1].key_start..sp[1].key_end], b"\"ui_lang\"");
    assert_eq!(&body[sp[1].val_start..sp[1].val_end], b"\"zh\"");

    // findKeySpan skips an earlier occurrence of "ui_lang" NOT followed by ':'.
    // (A quoted array element ["ui_lang", 1] before the real key.)
    let body2 = br#"{"arr":["ui_lang",1],"ui_lang":"real"}"#;
    let sp2 = locate_top_fields(body2).unwrap();
    assert_eq!(sp2.len(), 2);
    assert_eq!(&body2[sp2[1].key_start..sp2[1].key_end], b"\"ui_lang\"");
    let expected_ks = body2.windows(9).rposition(|w| w == b"\"ui_lang\"").unwrap();
    assert_eq!(sp2[1].key_start, expected_ks);
}

#[test]
fn jsonutil_set_top_level_edge_semantics_verified_against_go() {
    // Missing key + None raw returns unchanged copy (json.go:173-175).
    let src = b"  { \"a\" : 1 } \n";
    let got = set_top_level_json_value(src, "missing", None).unwrap();
    assert_eq!(got, src);

    // Some(empty slice) is non-nil raw in Go: replaces value with empty bytes (json.go:131).
    assert_eq!(
        set_top_level_json_value(b"{\"a\":1}", "a", Some(b"")).unwrap(),
        b"{\"a\":}".to_vec()
    );
    // Some(empty slice) on absent key appends empty raw value text.
    assert_eq!(
        set_top_level_json_value(b"{\"a\":1}", "b", Some(b"")).unwrap(),
        b"{\"a\":1,\n  \"b\": \n}".to_vec()
    );

    // Duplicate top-level keys: edits/deletes FIRST match only (json.go:122-129).
    assert_eq!(
        set_top_level_json_value(b"{\"a\":1,\"a\":2}", "a", None).unwrap(),
        b"{\"a\":2}".to_vec()
    );
    assert_eq!(
        set_top_level_json_value(b"{\"a\":1,\"a\":2}", "a", Some(b"9")).unwrap(),
        b"{\"a\":9,\"a\":2}".to_vec()
    );

    // Go LocateTopFields accepts {"a":1] and deletion splices byte spans -> "{]".
    assert_eq!(
        set_top_level_json_value(b"{\"a\":1]", "a", None).unwrap(),
        b"{]".to_vec()
    );

    // Indent, newline, and close_pos preservation verified from Go probe.
    assert_eq!(
        set_top_level_json_value(b"{\n\t\"a\": 1\n}", "x", Some(b"\"2\"")).unwrap(),
        b"{\n\t\"a\": 1,\n\t\"x\": \"2\"\n}".to_vec()
    );
    assert_eq!(
        set_top_level_json_value(b"{\"a\":1}\n", "x", Some(b"2")).unwrap(),
        b"{\"a\":1,\n  \"x\": 2\n}\n".to_vec()
    );
    assert_eq!(
        set_top_level_json_value(b"{ \"a\": 1 }", "x", Some(b"2")).unwrap(),
        b"{ \"a\": 1,\n  \"x\": 2\n}".to_vec()
    );
    assert_eq!(
        set_top_level_json_value(b"{\"a\":1}\r\n", "x", Some(b"2")).unwrap(),
        b"{\"a\":1,\r\n  \"x\": 2\r\n}\r\n".to_vec()
    );
    assert_eq!(
        set_top_level_json_value(b"{\"\":1}", "a", Some(b"2")).unwrap(),
        b"{\"\":1,\n  \"a\": 2\n}".to_vec()
    );

    // Key text is appended verbatim inside quotes without JSON escaping (json.go:207-208).
    assert_eq!(
        set_top_level_json_value(b"{\"a\":1}", "a\"b", Some(b"2")).unwrap(),
        b"{\"a\":1,\n  \"a\"b\": 2\n}".to_vec()
    );
    assert_eq!(
        set_top_level_json_value(b"{\"a\":1}", "", Some(b"2")).unwrap(),
        b"{\"a\":1,\n  \"\": 2\n}".to_vec()
    );

    // Non-object top levels always return None.
    for bad in [
        b"[1,2]".as_slice(),
        b"123",
        b"null",
        b"\"s\"",
        b"",
        b"{\"a\":",
    ] {
        assert_eq!(set_top_level_json_value(bad, "a", Some(b"1")), None);
        assert_eq!(set_top_level_json_value(bad, "a", None), None);
    }

    // Deletion whitespace and comma rules: idx==0 with spaces/tabs vs idx>0.
    assert_eq!(
        set_top_level_json_value(b"{  \"a\" : 1  ,  \"b\":2 }", "a", None).unwrap(),
        b"{\"b\":2 }".to_vec()
    );
    assert_eq!(
        set_top_level_json_value(b"{ \"a\":1 , \"b\":2 }", "b", None).unwrap(),
        b"{ \"a\":1  }".to_vec()
    );
    assert_eq!(
        set_top_level_json_value(b"{\"a\":1,\"b\":2,\"c\":3}", "b", None).unwrap(),
        b"{\"a\":1,\"c\":3}".to_vec()
    );
    // Nested same-named key untouched when deleting top-level key of same name.
    assert_eq!(
        set_top_level_json_value(b"{\"x\":{\"a\":1},\"a\":2}", "a", None).unwrap(),
        b"{\"x\":{\"a\":1}}".to_vec()
    );
}
