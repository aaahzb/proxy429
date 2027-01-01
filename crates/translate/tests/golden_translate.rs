//! Golden suite verification for `p429-translate` against all 10 `golden/translate__*.jsonl` files (9,520 rows).

mod support;

use std::time::UNIX_EPOCH;

use http::header::CONTENT_TYPE;
use http::HeaderValue;
use p429_jsonutil::parse_go_value;
use p429_pipeline::{ByteSink, SearchTriple};
use p429_testkit::{b64_decode, b64_encode, read_golden_jsonl};
use p429_translate::test_internals::{
    dsml_event_json, is_go_zero_time, new_dsml_scanner, system_time_unix_secs,
};
use p429_translate::{
    adaptive_thinking_is_default, alpha_find_snippets, alpha_html_title, alpha_html_to_text,
    alpha_utc_offset_seconds, anthropic_to_responses_object, build_tool_registry, canonical_json,
    canonicalize_tool_arguments, codex_effort_to_anthropic, custom_tool_input_from_arguments,
    decode_search_envelope, effort_to_thinking_budget, encode_search_envelope_at,
    hold_search_query_echo_text, low_thinking_budget, maybe_upgrade_off_to_low,
    normalize_thinking_model_name, reasoning_explicitly_disabled, responses_has_web_search,
    responses_to_anthropic_triple, responses_tools, sanitize_tool_use_input,
    sanitize_tool_use_input_json, split_dsml_text, strip_kimi_search_preamble,
    strip_search_blocks_in_body, strip_search_query_echo, t_reg_json, thinking_cannot_be_disabled,
    uses_adaptive_thinking, ChatTranslatingWriter, DsmlEvent, Map, ThinkingStripper,
    TranslatingWriter,
};
use serde_json::{json, Value};

use support::json_eq_go;

fn normalize_live_created_fields(input: &[u8], check_live: bool) -> Vec<u8> {
    let now = system_time_unix_secs(std::time::SystemTime::now());
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        let rest = &input[i..];
        let matched = [b"\"created_at\":".as_slice(), b"\"created\":".as_slice()]
            .into_iter()
            .find(|pat| rest.starts_with(pat));
        if let Some(pat) = matched {
            let mut j = i + pat.len();
            if j < input.len() && input[j] == b'-' {
                j += 1;
            }
            let digit_start = j;
            while j < input.len() && input[j].is_ascii_digit() {
                j += 1;
            }
            assert!(j > digit_start, "non-numeric created field at {i}");
            let n: i64 = std::str::from_utf8(&input[digit_start..j])
                .unwrap()
                .parse()
                .expect("created field integer");
            if check_live {
                assert!(
                    (now - 600..=now + 600).contains(&n),
                    "created_at/created must be a real current Unix timestamp (now={now}), got {n}"
                );
            }
            out.extend_from_slice(pat);
            out.push(b'0');
            i = j;
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    out
}

fn row_map(row: &Value, key: &str) -> Map {
    row.get(key)
        .and_then(|v| v.as_object())
        .unwrap_or_else(|| panic!("row key {key} expected object: {row}"))
        .clone()
}

fn assert_no_panic(row: &Value) {
    assert!(
        row.get("__panic__").is_none(),
        "row itself recorded __panic__: {row}"
    );
    if let Some(w) = row.get("want").and_then(|w| w.as_object()) {
        assert!(
            w.get("__panic__").is_none(),
            "want recorded __panic__: {w:?}"
        );
    }
}

fn b64_str(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or_else(|| panic!("expected string at {key}"))
        .to_string()
}

fn dsml_events_json(evs: &[DsmlEvent]) -> Value {
    Value::Array(evs.iter().map(dsml_event_json).collect())
}

#[test]
fn golden_translate_tool_registry() {
    let rows = read_golden_jsonl("translate__tool_registry");
    assert_eq!(rows.len(), 92, "tool_registry row count");
    for (i, r) in rows.iter().enumerate() {
        assert_no_panic(r);
        let raw = b64_decode(&b64_str(r, "in_b64"));
        let body = parse_go_value(&raw)
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_else(|| panic!("tool_registry row {i} input not an object"));
        let tools = responses_tools(&body);
        let reg = build_tool_registry(&tools);
        let want = &r["want"];

        // Go `responsesTools` starts `var out []interface{}`, which marshals to `null` when empty.
        let got_collected = if tools.is_empty() {
            Value::Null
        } else {
            Value::Array(tools)
        };
        assert!(
            json_eq_go(&got_collected, &want["collected_tools"]),
            "tool_registry row {i} collected_tools mismatch\n got: {}\nwant: {}",
            got_collected,
            want["collected_tools"]
        );
        let got_reg = t_reg_json(&reg);
        assert!(
            json_eq_go(&got_reg, &want["reg"]),
            "tool_registry row {i} reg mismatch\n got: {}\nwant: {}",
            got_reg,
            want["reg"]
        );
        let got_ws = responses_has_web_search(&body);
        assert_eq!(
            got_ws,
            want["has_web_search"].as_bool().unwrap(),
            "tool_registry row {i} has_web_search mismatch"
        );
    }
}

#[test]
fn golden_translate_responses_to_anthropic() {
    let rows = read_golden_jsonl("translate__responses_to_anthropic");
    assert_eq!(rows.len(), 4248, "responses_to_anthropic row count");
    // Exact `combos` table from `translate_golden_test.go:133-142`.
    let combos: [(&str, bool, bool, bool); 8] = [
        ("", false, true, false),
        ("", false, true, true),
        ("", true, true, false),
        ("", true, false, false),
        ("adaptive", false, true, false),
        ("adaptive", true, true, true),
        ("budget", false, true, false),
        ("budget", true, false, true),
    ];
    for (i, r) in rows.iter().enumerate() {
        assert_no_panic(r);
        let raw = b64_decode(&b64_str(r, "in_b64"));
        let body = parse_go_value(&raw)
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_else(|| panic!("responses_to_anthropic row {i} input not an object"));
        let ci = r["combo"].as_u64().expect("combo int") as usize;
        assert!(ci < combos.len(), "combo out of range: {ci}");
        let (think_style, none2low, allow_no_think, keep_mid_dev) = combos[ci];
        let want = &r["want"];
        let got_err = match responses_to_anthropic_triple(
            &body,
            None,
            None,
            think_style,
            none2low,
            allow_no_think,
            keep_mid_dev,
        ) {
            Ok((out, reg, n2l)) => {
                let out_v = Value::Object(out);
                assert!(
                    json_eq_go(&out_v, &want["out"]),
                    "responses_to_anthropic row {i} (combo {ci}) out mismatch\n got: {}\nwant: {}",
                    out_v,
                    want["out"]
                );
                let got_reg = t_reg_json(&reg);
                assert!(
                    json_eq_go(&got_reg, &want["reg"]),
                    "responses_to_anthropic row {i} (combo {ci}) reg mismatch\n got: {}\nwant: {}",
                    got_reg,
                    want["reg"]
                );
                assert_eq!(
                    n2l.to_i32() as i64,
                    want["n2l"].as_i64().unwrap(),
                    "responses_to_anthropic row {i} (combo {ci}) n2l mismatch"
                );
                String::new()
            }
            Err(e) => {
                assert_eq!(
                    want["out"],
                    Value::Null,
                    "responses_to_anthropic row {i} expected null out on error"
                );
                assert_eq!(
                    want["reg"],
                    Value::Null,
                    "responses_to_anthropic row {i} expected null reg on error"
                );
                assert_eq!(
                    want["n2l"].as_i64(),
                    Some(0),
                    "responses_to_anthropic row {i} expected n2l 0 on error"
                );
                e.to_string()
            }
        };
        assert_eq!(
            got_err,
            want["err"].as_str().unwrap(),
            "responses_to_anthropic row {i} (combo {ci}) err mismatch"
        );
    }
}

#[test]
fn golden_translate_anthropic_to_responses_object() {
    let rows = read_golden_jsonl("translate__anthropic_to_responses_object");
    assert_eq!(rows.len(), 132, "anthropic_to_responses_object row count");
    // Go generator calls `buildToolRegistry(nil)` (non-nil empty registry -> DSML recovery off).
    let reg = build_tool_registry(&[]);
    for (i, r) in rows.iter().enumerate() {
        assert_no_panic(r);
        let raw = b64_decode(&b64_str(r, "msg_b64"));
        let msg = parse_go_value(&raw)
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_else(|| panic!("anthropic_to_responses_object row {i} msg not an object"));
        let model = r["model"].as_str().unwrap();
        let strip = r["strip_thinking"].as_bool().unwrap();
        let out = anthropic_to_responses_object(&msg, model, &reg, None, strip);
        let got_norm = normalize_live_created_fields(canonical_json(Some(&out)).as_bytes(), true);
        let want_map = r["want"].as_object().unwrap();
        let want_norm =
            normalize_live_created_fields(canonical_json(Some(want_map)).as_bytes(), false);
        assert_eq!(
            got_norm,
            want_norm,
            "anthropic_to_responses_object row {i} mismatch\n got: {}\nwant: {}",
            Value::Object(out),
            r["want"]
        );
    }
}

#[test]
fn golden_translate_off_to_low() {
    let rows = read_golden_jsonl("translate__off_to_low");
    assert_eq!(rows.len(), 3648, "off_to_low row count");
    for (i, r) in rows.iter().enumerate() {
        assert_no_panic(r);
        let raw = b64_decode(&b64_str(r, "in_b64"));
        let em = r["eff_model"].as_str().unwrap();
        let ts = r["think_style"].as_str().unwrap();
        let (out, up, ab) = maybe_upgrade_off_to_low(&raw, em, ts);
        let want = &r["want"];
        assert_eq!(
            b64_encode(&out),
            want["out_b64"].as_str().unwrap(),
            "off_to_low row {i} out_b64 mismatch"
        );
        assert_eq!(
            up,
            want["upgraded"].as_bool().unwrap(),
            "off_to_low row {i} upgraded mismatch"
        );
        assert_eq!(
            ab,
            want["abandoned"].as_bool().unwrap(),
            "off_to_low row {i} abandoned mismatch"
        );
    }
}

#[test]
fn golden_translate_thinking_stripper() {
    let rows = read_golden_jsonl("translate__thinking_stripper");
    assert_eq!(rows.len(), 303, "thinking_stripper row count");
    let mut shape_a = 0usize;
    let mut shape_b = 0usize;
    for (i, r) in rows.iter().enumerate() {
        assert_no_panic(r);
        let ct = r["ct"].as_str().unwrap();
        let chunk_size = r["chunk_size"].as_u64().unwrap() as usize;
        assert!(chunk_size > 0);
        let mut s = ThinkingStripper::new(ct);
        if r.get("body_b64").is_some() {
            shape_a += 1;
            let b = b64_decode(&b64_str(r, "body_b64"));
            let mut all: Vec<u8> = Vec::new();
            let mut emitted: Vec<Vec<u8>> = Vec::new();
            for chunk in b.chunks(chunk_size) {
                let e = s.feed(chunk);
                all.extend_from_slice(&e);
                emitted.push(e);
            }
            let fl = s.flush();
            all.extend_from_slice(&fl);
            let want = &r["want"];
            let want_emitted: Vec<Vec<u8>> = want
                .get("emitted_b64")
                .and_then(|v| v.as_array())
                .expect("emitted_b64 array")
                .iter()
                .map(|v| b64_decode(v.as_str().unwrap()))
                .collect();
            assert_eq!(
                emitted, want_emitted,
                "thinking_stripper row {i} emitted_b64 per-chunk mismatch"
            );
            assert_eq!(
                b64_encode(&fl),
                want["flush_b64"].as_str().unwrap(),
                "thinking_stripper row {i} flush_b64 mismatch"
            );
            assert_eq!(
                b64_encode(&all),
                want["all_out_b64"].as_str().unwrap(),
                "thinking_stripper row {i} all_out_b64 mismatch"
            );
            if ct.contains("text/event-stream") {
                assert_clean_stripper_sse(&all, i, "Shape A");
            }
        } else {
            shape_b += 1;
            let sample = r["corpus_sample"].as_str().unwrap();
            let b = format!("{sample}\n\n").into_bytes();
            let mut all: Vec<u8> = Vec::new();
            for chunk in b.chunks(chunk_size) {
                all.extend_from_slice(&s.feed(chunk));
            }
            all.extend_from_slice(&s.flush());
            assert_eq!(
                b64_encode(&all),
                r["want"]["all_out_b64"].as_str().unwrap(),
                "thinking_stripper row {i} Shape B all_out_b64 mismatch"
            );
            if ct.contains("text/event-stream") {
                assert_clean_stripper_sse(&all, i, "Shape B");
            }
        }
    }
    assert_eq!(shape_a, 30, "thinking_stripper Shape A rows");
    assert_eq!(shape_b, 273, "thinking_stripper Shape B rows");
    assert_eq!(shape_a + shape_b, 303);
}

fn assert_clean_stripper_sse(all: &[u8], row: usize, shape: &str) {
    let text = String::from_utf8_lossy(all).replace("\r\n", "\n");
    for blk in text.split("\n\n").filter(|b| !b.trim().is_empty()) {
        let has_event = blk.lines().any(|l| l.starts_with("event:"));
        let data_lines = blk.lines().filter(|l| l.starts_with("data:")).count();
        assert!(
            !has_event || data_lines > 0,
            "thinking_stripper {shape} row {row} emitted an orphan event without data: {blk:?}"
        );
        assert!(
            data_lines <= 1,
            "thinking_stripper {shape} row {row} emitted multi-line data: {blk:?}"
        );
        assert!(
            !blk.contains("\"type\":\"thinking\"")
                && !blk.contains("\"type\":\"redacted_thinking\""),
            "thinking_stripper {shape} row {row} leaked a thinking block: {blk:?}"
        );
    }
}

#[test]
fn golden_translate_dsml() {
    let rows = read_golden_jsonl("translate__dsml");
    assert_eq!(rows.len(), 149, "dsml row count");
    for (i, r) in rows.iter().enumerate() {
        assert_no_panic(r);
        let text = String::from_utf8(b64_decode(&b64_str(r, "in_b64"))).expect("dsml input utf8");
        let want = &r["want"];
        let split = split_dsml_text(&text);
        let got_split = dsml_events_json(&split);
        assert!(
            json_eq_go(&got_split, &want["split"]),
            "dsml row {i} split mismatch\n got: {}\nwant: {}",
            got_split,
            want["split"]
        );
        for step in [1usize, 4, 32] {
            let mut sc = new_dsml_scanner();
            let mut all: Vec<DsmlEvent> = Vec::new();
            // Go slices `[]rune(text)` into rune chunks (never byte slices).
            let runes: Vec<char> = text.chars().collect();
            let mut j = 0usize;
            while j < runes.len() {
                let end = (j + step).min(runes.len());
                let piece: String = runes[j..end].iter().collect();
                all.extend(sc.feed(&piece));
                j += step;
            }
            all.extend(sc.flush());
            let got = dsml_events_json(&all);
            let key = step.to_string();
            assert!(
                json_eq_go(&got, &want["stream"][key.as_str()]),
                "dsml row {i} stream step {step} mismatch\n got: {}\nwant: {}",
                got,
                want["stream"][key.as_str()]
            );
        }
    }
}

#[test]
fn golden_translate_search_envelope() {
    let rows = read_golden_jsonl("translate__search_envelope");
    assert_eq!(rows.len(), 160, "search_envelope row count");
    let triples = [
        SearchTriple::new("https://api.kimi.com/coding/v1", "kimi-k2", "sk-key-alpha"),
        SearchTriple::new(
            "https://ark.cn-beijing.volces.com/api/v3",
            "glm-4.7",
            "ark-key-2",
        ),
    ];
    let mut shape_a = 0usize;
    let mut shape_b = 0usize;

    let check_strip = |body: &[u8], sw: &Value, label: &str| {
        let (nb, n, ok) = strip_search_blocks_in_body(body);
        assert_eq!(
            b64_encode(&nb),
            sw["nb_b64"].as_str().unwrap(),
            "{label} strip nb_b64 mismatch"
        );
        assert!(
            json_eq_go(&Value::from(n), &sw["n"]),
            "{label} strip n mismatch: got {n}, want {}",
            sw["n"]
        );
        assert_eq!(ok, sw["ok"].as_bool().unwrap(), "{label} strip ok mismatch");
    };

    for (i, r) in rows.iter().enumerate() {
        assert_no_panic(r);
        if r.get("triple_idx").is_some() {
            // Generator: 2 triples x 3 block pairs = 6 Shape A rows (contract prose's "12" was an arithmetic slip).
            shape_a += 1;
            let ti = r["triple_idx"].as_u64().unwrap() as usize;
            let triple = &triples[ti];
            let use_map = row_map(r, "use");
            let res_blk = row_map(r, "res_blk");
            let ts = r["ts"].as_i64().unwrap();
            let env = encode_search_envelope_at(triple, &use_map, &res_blk, ts);
            let want = &r["want"];
            assert_eq!(
                env,
                want["env"].as_str().unwrap(),
                "search_envelope row {i} env mismatch"
            );

            let dec = decode_search_envelope(&env, triple.mask());
            if want["dec_ok"].as_bool().unwrap() {
                let (dt, blocks, dts) = dec.unwrap_or_else(|| {
                    panic!("search_envelope row {i} expected decode ok, got None (env={env})")
                });
                let t_info = json!({"u": dt.url, "m": dt.model, "k": dt.key_h});
                assert!(
                    json_eq_go(&t_info, &want["dec_t"]),
                    "search_envelope row {i} dec_t mismatch: got {t_info}, want {}",
                    want["dec_t"]
                );
                let blocks_v = Value::Array(blocks.into_iter().map(Value::Object).collect());
                assert!(
                    json_eq_go(&blocks_v, &want["dec_blocks"]),
                    "search_envelope row {i} dec_blocks mismatch\n got: {}\nwant: {}",
                    blocks_v,
                    want["dec_blocks"]
                );
                assert!(
                    !is_go_zero_time(dts),
                    "decoded ts should be non-zero on ts>0"
                );
                assert_eq!(
                    dts.duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or_else(|e| -(e.duration().as_secs() as i64)),
                    want["dec_ts"].as_i64().unwrap(),
                    "search_envelope row {i} dec_ts mismatch"
                );
                assert_eq!(
                    system_time_unix_secs(dts),
                    1_700_000_000,
                    "search_envelope row {i} explicit ts"
                );
            } else {
                assert!(
                    dec.is_none(),
                    "search_envelope row {i} expected decode failure, got Some"
                );
                assert_eq!(want["dec_t"], Value::Null);
                assert_eq!(want["dec_blocks"], Value::Null);
                assert_eq!(want["dec_ts"].as_i64(), Some(-62_135_596_800));
            }

            let wrong_mask_ok =
                decode_search_envelope(&env, b"wrong-mask-wrong-mask-123456").is_some();
            assert_eq!(
                wrong_mask_ok,
                want["wrong_mask_ok"].as_bool().unwrap(),
                "search_envelope row {i} wrong_mask_ok mismatch"
            );

            let sb = b64_decode(&b64_str(r, "strip_body_b64"));
            check_strip(&sb, &r["strip_want"], &format!("search_envelope row {i}"));
        } else {
            // Generator: 148 corpus docs without `"messages"` were skipped; actual Shape B count is 154.
            shape_b += 1;
            let sb = b64_decode(&b64_str(r, "strip_only_body_b64"));
            check_strip(
                &sb,
                &r["strip_want"],
                &format!("search_envelope Shape B row {i}"),
            );
        }
    }
    assert_eq!(shape_a, 6, "search_envelope Shape A rows");
    assert_eq!(shape_b, 154, "search_envelope Shape B rows");
    assert_eq!(shape_a + shape_b, 160);
}

#[test]
fn golden_translate_model_thinking() {
    let rows = read_golden_jsonl("translate__model_thinking");
    assert_eq!(rows.len(), 134, "model_thinking row count");
    let (mut n_model, mut n_effort, mut n_low) = (0usize, 0usize, 0usize);
    for (i, r) in rows.iter().enumerate() {
        assert_no_panic(r);
        match r["kind"].as_str().unwrap() {
            "model" => {
                n_model += 1;
                let m = r["model"].as_str().unwrap();
                assert_eq!(
                    normalize_thinking_model_name(m),
                    r["norm"].as_str().unwrap(),
                    "model {i} norm"
                );
                assert_eq!(
                    uses_adaptive_thinking(m),
                    r["adaptive"].as_bool().unwrap(),
                    "model {i} adaptive"
                );
                assert_eq!(
                    adaptive_thinking_is_default(m),
                    r["adaptive_default"].as_bool().unwrap(),
                    "model {i} adaptive_default"
                );
                assert_eq!(
                    thinking_cannot_be_disabled(m),
                    r["cannot_disable"].as_bool().unwrap(),
                    "model {i} cannot_disable"
                );
            }
            "effort" => {
                n_effort += 1;
                let e = r["effort"].as_str().unwrap();
                assert!(
                    json_eq_go(&Value::from(effort_to_thinking_budget(e)), &r["budget"]),
                    "effort {i} budget"
                );
                assert_eq!(
                    codex_effort_to_anthropic(e),
                    r["codex_to_anth"].as_str().unwrap(),
                    "effort {i} codex_to_anth"
                );
                assert_eq!(
                    reasoning_explicitly_disabled(e),
                    r["explicitly_disabled"].as_bool().unwrap(),
                    "effort {i} explicitly_disabled"
                );
            }
            "low_budget" => {
                n_low += 1;
                let mt = r["max_tokens"].as_i64().unwrap();
                let (b, ok) = low_thinking_budget(mt);
                assert!(
                    json_eq_go(&Value::from(b), &r["budget"]),
                    "low_budget {i} budget"
                );
                assert_eq!(ok, r["ok"].as_bool().unwrap(), "low_budget {i} ok");
            }
            other => panic!("unknown model_thinking kind {other}"),
        }
    }
    assert_eq!((n_model, n_effort, n_low), (112, 11, 11));
    assert_eq!(n_model + n_effort + n_low, 134);
}

#[test]
fn golden_translate_misc_pure() {
    let rows = read_golden_jsonl("translate__misc_pure");
    assert_eq!(rows.len(), 218, "misc_pure row count");
    let mut offsets = 0usize;
    let mut strings = 0usize;
    for (i, r) in rows.iter().enumerate() {
        assert_no_panic(r);
        if r.get("offset").is_some() {
            offsets += 1;
            let off = r["offset"].as_str().unwrap();
            let got = alpha_utc_offset_seconds(off);
            let ok = r["ok"].as_bool().unwrap();
            assert_eq!(got.is_some(), ok, "misc_pure offset {off} ok mismatch");
            if let Some(v) = got {
                assert_eq!(
                    v,
                    r["sec"].as_i64().unwrap(),
                    "misc_pure offset {off} sec mismatch"
                );
            } else {
                assert_eq!(
                    r["sec"].as_i64(),
                    Some(0),
                    "misc_pure offset {off} None sec should be 0"
                );
            }
            continue;
        }
        strings += 1;
        let s = String::from_utf8(b64_decode(&b64_str(r, "in_b64"))).expect("misc utf8");
        let m: Option<Map> = parse_go_value(s.as_bytes()).and_then(|v| v.as_object().cloned());
        let want = &r["want"];

        let got_san = sanitize_tool_use_input("fn", m.as_ref())
            .map(Value::Object)
            .unwrap_or(Value::Null);
        assert!(
            json_eq_go(&got_san, &want["sanitize_tool_input"]),
            "misc_pure row {i} sanitize_tool_input\n got: {got_san}\nwant: {}",
            want["sanitize_tool_input"]
        );
        assert_eq!(
            sanitize_tool_use_input_json("fn", &s),
            want["sanitize_tool_input_json"].as_str().unwrap(),
            "misc_pure row {i} sanitize_tool_input_json"
        );
        assert_eq!(
            canonicalize_tool_arguments(&s),
            want["canonicalize_args"].as_str().unwrap(),
            "misc_pure row {i} canonicalize_args"
        );
        assert_eq!(
            custom_tool_input_from_arguments(&s),
            want["custom_tool_input"].as_str().unwrap(),
            "misc_pure row {i} custom_tool_input"
        );
        assert_eq!(
            strip_kimi_search_preamble(&s),
            want["strip_kimi_preamble"].as_str().unwrap(),
            "misc_pure row {i} strip_kimi_preamble"
        );
        assert_eq!(
            strip_search_query_echo(&s),
            want["strip_search_echo"].as_str().unwrap(),
            "misc_pure row {i} strip_search_echo"
        );
        assert_eq!(
            hold_search_query_echo_text(&s),
            want["hold_search_echo"].as_bool().unwrap(),
            "misc_pure row {i} hold_search_echo"
        );
        assert_eq!(
            alpha_html_title(&s),
            want["alpha_html_title"].as_str().unwrap(),
            "misc_pure row {i} alpha_html_title"
        );
        assert_eq!(
            alpha_html_to_text(&s),
            want["alpha_html_text"].as_str().unwrap(),
            "misc_pure row {i} alpha_html_text"
        );
        assert_eq!(
            alpha_find_snippets(&s, "rust"),
            want["alpha_snip"].as_str().unwrap(),
            "misc_pure row {i} alpha_snip"
        );
        assert_eq!(
            alpha_find_snippets(&s, "(?i)rust"),
            want["alpha_snip_ci"].as_str().unwrap(),
            "misc_pure row {i} alpha_snip_ci"
        );
        assert_eq!(
            canonical_json(m.as_ref()),
            want["canonical_json"].as_str().unwrap(),
            "misc_pure row {i} canonical_json"
        );
    }
    assert_eq!(offsets, 13, "misc_pure offset rows");
    assert_eq!(strings, 205, "misc_pure string rows");
    assert_eq!(offsets + strings, 218);
}

fn check_writer_want(sink: &p429_pipeline::BufferSink, want: &Value, label: &str) {
    assert_eq!(
        sink.status as u64,
        want["status"].as_u64().unwrap(),
        "{label} status mismatch"
    );
    let want_headers = want["headers"].as_object().expect("want headers object");
    assert_eq!(
        sink.headers.len(),
        want_headers.len(),
        "{label} header count mismatch: got {:?}, want {:?}",
        sink.headers,
        want_headers
    );
    for (k, vals) in want_headers {
        let expected: Vec<&str> = vals
            .as_array()
            .expect("header values array")
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let got: Vec<String> = sink
            .headers
            .get_all(k.as_str())
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect();
        let got_refs: Vec<&str> = got.iter().map(|s| s.as_str()).collect();
        assert_eq!(got_refs, expected, "{label} header {k} values mismatch");
        assert_eq!(
            sink.header(k).as_deref(),
            expected.first().copied(),
            "{label} ByteSink::header({k}) mismatch"
        );
    }
    let want_body = b64_decode(want["body_b64"].as_str().unwrap());
    assert_output_index_matches_final_output(&sink.body, label);
    assert_eq!(
        normalize_live_created_fields(&sink.body, true),
        normalize_live_created_fields(&want_body, false),
        "{label} body mismatch"
    );
}

fn assert_output_index_matches_final_output(body: &[u8], label: &str) {
    use std::collections::BTreeMap;
    let text = String::from_utf8_lossy(body).replace("\r\n", "\n");
    let mut events: Vec<(String, Value)> = Vec::new();
    for blk in text.split("\n\n").filter(|b| !b.trim().is_empty()) {
        for line in blk.lines() {
            if let Some(rest) = line.strip_prefix("data:") {
                if let Some(v) = parse_go_value(rest.trim().as_bytes()) {
                    let t = v
                        .get("type")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                        .to_string();
                    events.push((t, v));
                }
            }
        }
    }
    let final_out: Option<Vec<Value>> = events
        .iter()
        .find(|(t, _)| t == "response.completed" || t == "response.incomplete")
        .and_then(|(_, v)| v.get("response"))
        .and_then(|r| r.get("output"))
        .and_then(|o| o.as_array())
        .cloned();
    let Some(final_out) = final_out else { return };

    let mut added_items: BTreeMap<i64, String> = BTreeMap::new();
    for (t, v) in &events {
        if let Some(x) = v.get("output_index") {
            let oi = p429_jsonutil::to_int64(x);
            assert!(
                oi >= 0 && (oi as usize) < final_out.len(),
                "{label} event {t} output_index {oi} out of bounds for final response.output len {}",
                final_out.len()
            );
        }
        if t == "response.output_item.added" {
            let oi = v
                .get("output_index")
                .map(p429_jsonutil::to_int64)
                .unwrap_or(-1);
            let id = v
                .get("item")
                .and_then(|it| it.get("id"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            assert!(
                added_items.insert(oi, id).is_none(),
                "{label} duplicate response.output_item.added for output_index {oi}"
            );
        }
    }
    let indices: Vec<i64> = added_items.keys().copied().collect();
    let expected: Vec<i64> = (0..final_out.len() as i64).collect();
    assert_eq!(
        indices, expected,
        "{label} output_item.added output_index sequence must be 0..len(response.output)"
    );
    for (oi, id) in &added_items {
        let final_id = final_out[*oi as usize]
            .get("id")
            .and_then(|x| x.as_str())
            .unwrap_or("");
        assert_eq!(
            id, final_id,
            "{label} item added at output_index {oi} differs from response.output[{oi}]"
        );
    }
}

#[test]
fn golden_translate_stream_traces() {
    let rows = read_golden_jsonl("translate__stream_traces");
    assert_eq!(rows.len(), 436, "stream_traces total row count");
    let fixtures = support::stream_traces_fixtures();
    let buf_cases = support::stream_trace_buf_cases();
    let reg = support::stream_traces_registry();
    let mut stream_rows = 0usize;
    let mut buf_rows = 0usize;

    for (i, r) in rows.iter().enumerate() {
        assert_no_panic(r);
        let writer = r["writer"].as_str().unwrap();
        let client_stream = r["client_stream"].as_bool().unwrap();
        let want = &r["want"];
        let label = format!("stream_traces row {i} ({writer})");

        if r.get("buf_case").is_some() {
            buf_rows += 1;
            let bi = r["buf_case"].as_u64().unwrap() as usize;
            let ct = r["ct"].as_str().unwrap();
            let code = r["upstream_status"].as_u64().unwrap() as u16;
            assert_eq!((ct, code), (buf_cases[bi].0.as_str(), buf_cases[bi].1));
            let body_in = b64_decode(&b64_str(r, "body_in_b64"));
            assert_eq!(body_in, buf_cases[bi].2.as_bytes());

            match writer {
                "responses" => {
                    let mut tw =
                        TranslatingWriter::new(client_stream, "gpt-5-codex", Some(reg.clone()));
                    tw.headers_mut()
                        .insert(CONTENT_TYPE, HeaderValue::from_str(ct).unwrap());
                    tw.set_status(code);
                    tw.write(&body_in);
                    tw.finish();
                    check_writer_want(tw.sink(), want, &label);
                }
                "chat" => {
                    let mut tw = ChatTranslatingWriter::new(client_stream, true, "grok-4.6");
                    tw.headers_mut()
                        .insert(CONTENT_TYPE, HeaderValue::from_str(ct).unwrap());
                    tw.set_status(code);
                    tw.write(&body_in);
                    tw.finish();
                    check_writer_want(tw.sink(), want, &label);
                }
                other => panic!("unknown writer {other}"),
            }
            continue;
        }

        stream_rows += 1;
        let sname = r["stream"].as_str().unwrap();
        let sbody = &fixtures[sname];
        let model = r["model"].as_str().unwrap();
        let cs = r["chunk_size"].as_i64().unwrap();
        let strip_thinking = r["strip_thinking"].as_bool().unwrap();
        let b = sbody.as_bytes();

        match writer {
            "responses" => {
                let mut tw = TranslatingWriter::new(client_stream, model, Some(reg.clone()));
                // Go sets `tw.stripThinking` and `tw.conv.stripThinking` separately.
                tw.set_strip_thinking(strip_thinking);
                tw.set_conv_strip_thinking(strip_thinking);
                tw.headers_mut()
                    .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
                tw.set_status(200);
                if cs <= 0 {
                    tw.write(b);
                } else {
                    let step = cs as usize;
                    for chunk in b.chunks(step) {
                        tw.write(chunk);
                    }
                }
                tw.finish();
                check_writer_want(tw.sink(), want, &label);
            }
            "chat" => {
                let include_usage = r["include_usage"].as_bool().unwrap();
                let mut tw = ChatTranslatingWriter::new(client_stream, include_usage, model);
                // Go sets only `tw.conv.stripThinking` for chat writer.
                tw.set_conv_strip_thinking(strip_thinking);
                tw.headers_mut()
                    .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
                tw.set_status(200);
                if cs <= 0 {
                    tw.write(b);
                } else {
                    let step = cs as usize;
                    for chunk in b.chunks(step) {
                        tw.write(chunk);
                    }
                }
                tw.finish();
                check_writer_want(tw.sink(), want, &label);
            }
            other => panic!("unknown writer {other}"),
        }
    }

    assert_eq!(stream_rows, 420, "stream_traces stream row count");
    assert_eq!(buf_rows, 16, "stream_traces buf_case row count");
    assert_eq!(stream_rows + buf_rows, 436);
}
