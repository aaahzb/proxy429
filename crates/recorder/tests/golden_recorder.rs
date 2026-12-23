use std::collections::BTreeMap;

use p429_recorder::test_internals::{
    common_prefix_len, extract_reply_signatures, hash_lineage, strip_cache_control,
    strip_cache_control_inplace_sim, strip_date_stamp_value, strip_git_status_body,
    strip_volatile_env_blocks,
};
use p429_recorder::{
    cache_hit_rate, compact_result, fmt_cache_age, fmt_first_byte, fmt_ms, fmt_tokens, fmt_tps,
    human_bytes, human_num, is_empty_args_json, parse_non_stream_usage,
    parse_responses_stream_stats, parse_responses_tool_done, parse_responses_tool_name,
    parse_responses_tool_start, parse_sse_stats, parse_tool_args_delta, parse_tool_block_stop,
    parse_tool_call_name, parse_tool_call_start, LiveStats, OpenToolCall, UsageAccumulator,
};
use p429_testkit::{b64_decode, b64_encode, read_golden_jsonl};
use serde_json::{json, Value};

#[test]
fn golden_recorder_sse_stats_sequence() {
    let rows = read_golden_jsonl("recorder__sse_stats_sequence");
    assert_eq!(rows.len(), 2, "sse_stats_sequence must have 2 rows");
    let mut total_steps = 0usize;
    let mut kinds = Vec::new();
    for (ri, row) in rows.iter().enumerate() {
        let kind = row["kind"].as_str().expect("kind string");
        kinds.push(kind.to_string());
        let stats = LiveStats::default();
        let mut acc = UsageAccumulator::default();
        let seq = row["seq"].as_array().expect("seq array");
        for (si, step) in seq.iter().enumerate() {
            let line = step["line"].as_str().expect("line string");
            match kind {
                "anthropic" => parse_sse_stats(&stats, line.as_bytes(), &mut acc),
                "responses" => parse_responses_stream_stats(&stats, line.as_bytes(), &mut acc),
                other => panic!("unexpected sse kind {other}"),
            }
            assert_eq!(
                json!({
                    "last_out": acc.last_output,
                    "last_in": acc.last_input,
                    "last_cr": acc.last_cache_read,
                    "last_cc": acc.last_cache_creation,
                    "saw_delta": acc.saw_delta_usage,
                }),
                json!({
                    "last_out": step["last_out"],
                    "last_in": step["last_in"],
                    "last_cr": step["last_cr"],
                    "last_cc": step["last_cc"],
                    "saw_delta": step["saw_delta"],
                }),
                "sse_stats_sequence mismatch row={ri} ({kind}) seq_idx={si} line={line:?}"
            );
            total_steps += 1;
        }
    }
    assert_eq!(
        kinds,
        vec!["anthropic".to_string(), "responses".to_string()]
    );
    assert_eq!(total_steps, 732, "2 sequences x 366 SSE lines");
}

#[test]
fn golden_recorder_tool_line_parsers() {
    let rows = read_golden_jsonl("recorder__tool_line_parsers");
    assert_eq!(rows.len(), 366, "tool_line_parsers must have 366 rows");
    for (i, row) in rows.iter().enumerate() {
        let line = b64_decode(row["line_b64"].as_str().expect("line_b64"));
        let start = parse_tool_call_start(&line);
        let args_delta = parse_tool_args_delta(&line);
        let block_stop = parse_tool_block_stop(&line);
        let r_start = parse_responses_tool_start(&line);
        let r_done = parse_responses_tool_done(&line);

        let start_val = match &start {
            Some(ts) => json!({
                "index": ts.index,
                "name": ts.name,
                "input_b64": b64_encode(&ts.input),
                "ok": true,
            }),
            None => json!({
                "index": 0,
                "name": "",
                "input_b64": "",
                "ok": false,
            }),
        };
        let args_val = match &args_delta {
            Some((idx, partial)) => json!({"index": idx, "partial": partial, "ok": true}),
            None => json!({"index": 0, "partial": "", "ok": false}),
        };
        let stop_val = match &block_stop {
            Some(idx) => json!({"index": idx, "ok": true}),
            None => json!({"index": 0, "ok": false}),
        };
        let r_start_val = match &r_start {
            Some((id, name)) => json!({"item_id": id, "name": name, "ok": true}),
            None => json!({"item_id": "", "name": "", "ok": false}),
        };
        let r_done_val = match &r_done {
            Some((id, empty)) => json!({"item_id": id, "args_empty": empty, "ok": true}),
            None => json!({"item_id": "", "args_empty": false, "ok": false}),
        };

        let got = json!({
            "start": start_val,
            "name": parse_tool_call_name(&line),
            "args_delta": args_val,
            "block_stop": stop_val,
            "r_start": r_start_val,
            "r_name": parse_responses_tool_name(&line),
            "r_done": r_done_val,
        });
        assert_eq!(
            got,
            row["want"],
            "tool_line_parsers mismatch row={i} line={:?}",
            String::from_utf8_lossy(&line)
        );
    }
}

#[test]
fn golden_recorder_formatters() {
    let rows = read_golden_jsonl("recorder__formatters");
    assert_eq!(rows.len(), 408, "formatters must have 408 rows");
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (i, row) in rows.iter().enumerate() {
        let kind = row["kind"].as_str().expect("kind");
        *counts.entry(kind.to_string()).or_insert(0) += 1;
        match kind {
            "num" => {
                let n = row["n"].as_i64().expect("n i64");
                assert_eq!(human_num(n), row["human_num"], "row {i} human_num n={n}");
                assert_eq!(
                    human_bytes(n),
                    row["human_bytes"],
                    "row {i} human_bytes n={n}"
                );
                assert_eq!(fmt_ms(n), row["fmt_ms"], "row {i} fmt_ms n={n}");
                assert_eq!(fmt_first_byte(n), row["fmt_fb"], "row {i} fmt_fb n={n}");
            }
            "tps" => {
                let tps = row["tps"].as_f64().expect("tps f64");
                assert_eq!(fmt_tps(tps), row["v"], "row {i} fmt_tps tps={tps}");
            }
            "compact" => {
                let input = row["in"].as_i64().unwrap();
                let cr = row["cr"].as_i64().unwrap();
                let cc = row["cc"].as_i64().unwrap();
                let out = row["out"].as_i64().unwrap();
                let (pct, detail) = compact_result(input, cr, cc, out);
                assert_eq!(pct, row["pct"], "row {i} compact pct");
                assert_eq!(detail, row["detail"], "row {i} compact detail");
                assert_eq!(
                    cache_hit_rate(cr, input, cc),
                    row["hit_rate"],
                    "row {i} hit_rate"
                );
            }
            "fmt_tokens" => {
                let input = row["in"].as_i64().unwrap();
                let out = row["out"].as_i64().unwrap();
                let is = row["in_seen"].as_bool().unwrap();
                let os = row["out_seen"].as_bool().unwrap();
                assert_eq!(
                    fmt_tokens(input, is, out, os),
                    row["v"],
                    "row {i} fmt_tokens"
                );
            }
            "nonstream_usage" => {
                let body = b64_decode(row["in_b64"].as_str().unwrap());
                let got = match parse_non_stream_usage(&body) {
                    Some((input, cr, cc, out)) => {
                        json!({"in": input, "cr": cr, "cc": cc, "out": out, "ok": true})
                    }
                    None => json!({"in": 0, "cr": 0, "cc": 0, "out": 0, "ok": false}),
                };
                assert_eq!(
                    got,
                    row["want"],
                    "row {i} nonstream_usage body={:?}",
                    String::from_utf8_lossy(&body)
                );
            }
            "empty_args" => {
                let s = row["s"].as_str().unwrap();
                assert_eq!(
                    is_empty_args_json(s),
                    row["v"],
                    "row {i} empty_args s={s:?}"
                );
            }
            "open_tool" => {
                let mut t = OpenToolCall::new("fn", false);
                let parts = row["parts"].as_array().unwrap();
                for p in parts {
                    t.note_partial(p.as_str().unwrap());
                }
                assert_eq!(
                    t.args_empty(),
                    row["args_empty"],
                    "row {i} open_tool args_empty"
                );
                assert_eq!(t.has_args, row["has_args"], "row {i} open_tool has_args");
            }
            other => panic!("unknown formatter kind {other}"),
        }
    }
    let expected: BTreeMap<String, usize> = [
        ("compact".to_string(), 144),
        ("empty_args".to_string(), 9),
        ("fmt_tokens".to_string(), 16),
        ("nonstream_usage".to_string(), 203),
        ("num".to_string(), 19),
        ("open_tool".to_string(), 6),
        ("tps".to_string(), 11),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        counts, expected,
        "per-kind formatter counts must match generator"
    );
}

#[test]
fn golden_recorder_cache_obs() {
    let rows = read_golden_jsonl("recorder__cache_obs");
    assert_eq!(rows.len(), 1350, "cache_obs must have 1350 rows");
    for (i, row) in rows.iter().enumerate() {
        let prev_cr = row["prev_cr"].as_i64().unwrap();
        let cur_cr = row["cur_cr"].as_i64().unwrap();
        let cur_in = row["cur_in"].as_i64().unwrap();
        let cur_cc = row["cur_cc"].as_i64().unwrap();
        let interval_ns = row["interval_ns"].as_i64().unwrap();
        let (kind, out_ns) =
            p429_recorder::classify_cache_observation(prev_cr, cur_cr, cur_in, cur_cc, interval_ns);
        assert_eq!(kind as i64, row["kind"].as_i64().unwrap(), "row {i} kind");
        assert_eq!(
            out_ns,
            row["out_dur_ns"].as_i64().unwrap(),
            "row {i} out_dur_ns"
        );
        assert_eq!(fmt_cache_age(out_ns), row["fmt_age"], "row {i} fmt_age");
    }
}

#[test]
fn golden_recorder_lineage_pure() {
    let rows = read_golden_jsonl("recorder__lineage_pure");
    assert_eq!(rows.len(), 564, "lineage_pure must have 564 rows");
    let mut in_count = 0usize;
    let mut sig_count = 0usize;
    let mut pair_count = 0usize;
    for (i, row) in rows.iter().enumerate() {
        if let Some(in_b64) = row.get("in_b64").and_then(|v| v.as_str()) {
            in_count += 1;
            let in_bytes = b64_decode(in_b64);
            let (elems, hashes) = hash_lineage(&in_bytes);
            let got_elems: Vec<Value> =
                elems.iter().map(|e| Value::String(b64_encode(e))).collect();
            assert_eq!(
                Value::Array(got_elems),
                row["want"]["hash_elems_b64"],
                "lineage_pure row {i} hash_elems_b64"
            );
            let got_hashes: Value = if hashes.is_empty() {
                Value::Null
            } else {
                Value::Array(hashes.iter().map(|h| json!(h)).collect())
            };
            assert_eq!(
                got_hashes, row["want"]["hashes"],
                "lineage_pure row {i} hashes"
            );

            // Go's stripCacheControl shifts bytes left inside the caller's backing array and
            // returns a shorter slice header; the generator then passes the ORIGINAL `bb`
            // slice header (original length, mutated backing bytes) to strip_vol/git/date.
            let mut bb = in_bytes.clone();
            let n_cc = strip_cache_control_inplace_sim(&mut bb);
            assert_eq!(bb.len(), in_bytes.len());
            assert_eq!(strip_cache_control(&in_bytes), bb[..n_cc].to_vec());
            let w = &row["want"];
            assert_eq!(
                b64_encode(&bb[..n_cc]),
                w["strip_cc_b64"],
                "row {i} strip_cc_b64"
            );
            assert_eq!(
                b64_encode(&strip_volatile_env_blocks(&bb)),
                w["strip_vol_b64"],
                "row {i} strip_vol_b64"
            );
            assert_eq!(
                b64_encode(&strip_git_status_body(&bb)),
                w["strip_git_b64"],
                "row {i} strip_git_b64"
            );
            assert_eq!(
                b64_encode(&strip_date_stamp_value(&bb)),
                w["strip_date_b64"],
                "row {i} strip_date_b64"
            );
        } else if row.get("content_json").is_some() {
            sig_count += 1;
            let cb = p429_jsonutil::to_go_json_vec(&row["content_json"]);
            let sigs: Vec<Value> = extract_reply_signatures(&cb)
                .into_iter()
                .map(Value::String)
                .collect();
            assert_eq!(
                Value::Array(sigs),
                row["sig_want"]["reply_sigs"],
                "lineage_pure row {i} reply_sigs"
            );
        } else if row.get("common_a").is_some() {
            pair_count += 1;
            let a = row["common_a"].as_str().unwrap().as_bytes();
            let b = row["common_b"].as_str().unwrap().as_bytes();
            assert_eq!(
                common_prefix_len(a, b) as u64,
                row["prefix_len"].as_u64().unwrap(),
                "row {i} common_prefix_len"
            );
        } else {
            panic!("unrecognized lineage_pure row {i}: {row}");
        }
    }
    assert_eq!(in_count, 559, "lineage_pure in_b64 row count");
    assert_eq!(pair_count, 5, "lineage_pure common_prefix_len pair count");
    assert_eq!(in_count + sig_count + pair_count, 564);
}
