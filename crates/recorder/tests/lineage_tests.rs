use std::sync::Arc;
use std::time::SystemTime;

use p429_recorder::test_internals::{
    assistant_element_signatures, common_prefix_len, extract_reply_signatures, hash_lineage,
    strip_cache_control, strip_date_stamp_value, strip_git_status_body, strip_volatile_env_blocks,
    ANON_CONV_PREFIX, LINEAGE_HASH_CAP, LINEAGE_TAIL_CAP,
};
use p429_recorder::{compute_anonymous_lineage, compute_lineage, Flight, RecorderState};
use std::sync::atomic::Ordering;

fn anth_body(msgs: &[&str]) -> Vec<u8> {
    let inner: Vec<String> = msgs
        .iter()
        .map(|m| format!("{{\"role\":\"user\",\"content\":\"{m}\"}}"))
        .collect();
    format!("{{\"model\":\"m\",\"messages\":[{}]}}", inner.join(",")).into_bytes()
}

fn anth_raw_body(raw_msgs: &[&str]) -> Vec<u8> {
    format!("{{\"model\":\"m\",\"messages\":[{}]}}", raw_msgs.join(",")).into_bytes()
}

fn resp_body(items: &[&str]) -> Vec<u8> {
    let inner: Vec<String> = items
        .iter()
        .map(|m| format!("{{\"type\":\"message\",\"content\":\"{m}\"}}"))
        .collect();
    format!("{{\"model\":\"m\",\"input\":[{}]}}", inner.join(",")).into_bytes()
}

fn reg_lineage(
    rec: &RecorderState,
    id: u64,
    conv_id: &str,
    body: &[u8],
) -> Arc<p429_recorder::Flight> {
    let f = p429_recorder::Flight::new(id, SystemTime::now());
    f.set_conv_id(conv_id);
    rec.flights.register(f.clone());
    compute_lineage(&rec.finished, &rec.flights, &f, body);
    f
}

fn reg_anon_lineage(rec: &RecorderState, id: u64, body: &[u8]) -> Arc<p429_recorder::Flight> {
    let f = p429_recorder::Flight::new(id, SystemTime::now());
    rec.flights.register(f.clone());
    compute_anonymous_lineage(&rec.finished, &rec.flights, &f, body);
    f
}

#[test]
fn lineage_linear_branch_retry_session_and_registry_rules() {
    // Linear chain via compute_lineage free fn and RecorderState wrapper equivalence.
    let rec = RecorderState::new();
    let f1 = reg_lineage(&rec, 1, "s", &anth_body(&["A"]));
    assert_eq!(f1.last_flight(), 0);
    let f2 = reg_lineage(&rec, 2, "s", &anth_body(&["A", "asst1", "B"]));
    assert_eq!(f2.last_flight(), 1);
    rec.compute_lineage(&f2, &anth_body(&["A", "asst1", "B"]));
    assert_eq!(f2.last_flight(), 1);
    let f3 = reg_lineage(&rec, 3, "s", &anth_body(&["A", "asst1", "B", "asst2", "C"]));
    assert_eq!(f3.last_flight(), 2);

    // Sub-agent branch with disjoint content on same session id.
    let rec = RecorderState::new();
    reg_lineage(&rec, 1, "s", &anth_body(&["A"]));
    let s1 = reg_lineage(&rec, 2, "s", &anth_body(&["P"]));
    assert_eq!(s1.last_flight(), 0);
    let s2 = reg_lineage(&rec, 3, "s", &anth_body(&["P", "sub1"]));
    assert_eq!(s2.last_flight(), 2);
    let main2 = reg_lineage(&rec, 4, "s", &anth_body(&["A", "asst1", "B"]));
    assert_eq!(main2.last_flight(), 1);

    // Retry identical body -> parent = #1, third links to newest #2.
    let rec = RecorderState::new();
    reg_lineage(&rec, 1, "s", &anth_body(&["A", "B"]));
    let r2 = reg_lineage(&rec, 2, "s", &anth_body(&["A", "B"]));
    assert_eq!(r2.last_flight(), 1);
    let r3 = reg_lineage(&rec, 3, "s", &anth_body(&["A", "B", "C"]));
    assert_eq!(r3.last_flight(), 2);

    // No session id stays parentless with ComputeLineage (allowAnonymous=false).
    let rec = RecorderState::new();
    reg_lineage(&rec, 1, "", &anth_body(&["A"]));
    let n2 = reg_lineage(&rec, 2, "", &anth_body(&["A", "B"]));
    assert_eq!(n2.last_flight(), 0);
    assert_eq!(n2.conv_id(), "");

    // Cross session same content does not link.
    let rec = RecorderState::new();
    reg_lineage(&rec, 1, "s1", &anth_body(&["A"]));
    let x = reg_lineage(&rec, 2, "s2", &anth_body(&["A", "B"]));
    assert_eq!(x.last_flight(), 0);

    // Candidates with id >= self id are ignored (future or same ID never parent).
    let rec = RecorderState::new();
    reg_lineage(&rec, 5, "s", &anth_body(&["A"]));
    let earlier_arrival = reg_lineage(&rec, 4, "s", &anth_body(&["A", "B"]));
    assert_eq!(earlier_arrival.last_flight(), 0);
    let after = reg_lineage(&rec, 6, "s", &anth_body(&["A", "B"]));
    assert_eq!(after.last_flight(), 4);
}

#[test]
fn lineage_finished_parent_responses_input_degenerate_and_whitespace() {
    let rec = RecorderState::new();
    let f1 = reg_lineage(&rec, 1, "s", &anth_body(&["A"]));
    rec.flights.unregister(1);
    // Archive via direct finished row carrying MsgHashes + msg_tail (parent finished before child).
    rec.finished
        .append_row_for_test(p429_recorder::FinishedFlight {
            id: 1,
            conv_id: "s".into(),
            msg_hashes: f1.msg_hashes(),
            msg_tail: f1.msg_tail(),
            ..Default::default()
        });
    let f2 = reg_lineage(&rec, 2, "s", &anth_body(&["A", "B"]));
    assert_eq!(f2.last_flight(), 1);

    // Via real AddFinished archive path too.
    let rec2 = RecorderState::new();
    let g1 = reg_lineage(&rec2, 1, "s", &anth_body(&["A"]));
    rec2.flights.unregister(1);
    rec2.add_finished(&g1);
    let g2 = reg_lineage(&rec2, 2, "s", &anth_body(&["A", "B"]));
    assert_eq!(g2.last_flight(), 1);

    // Responses input array.
    let rec3 = RecorderState::new();
    reg_lineage(&rec3, 1, "conv-1", &resp_body(&["a"]));
    let b2 = reg_lineage(&rec3, 2, "conv-1", &resp_body(&["a", "b", "c"]));
    assert_eq!(b2.last_flight(), 1);

    // Degenerate bodies: non-JSON, missing array, empty array, scalar array field.
    let rec4 = RecorderState::new();
    for body in [
        b"not json".to_vec(),
        br#"{"model":"m"}"#.to_vec(),
        br#"{"messages":[]}"#.to_vec(),
        br#"{"messages":"not-an-array"}"#.to_vec(),
        br#"[1,2,3]"#.to_vec(),
        br#"{"messages":null,"input":[{"role":"user","content":"x"}]}"#.to_vec(),
        br#"{"messages":[],"input":[{"role":"user","content":"x"}]}"#.to_vec(),
    ] {
        let f = reg_lineage(&rec4, 1, "s", &body);
        assert!(
            f.msg_hashes().is_empty(),
            "expected empty hashes for {}",
            String::from_utf8_lossy(&body)
        );
        assert_eq!(f.last_flight(), 0);
    }

    // Raw element whitespace inside messages is preserved in element hash normalization
    // (Go json.RawMessage keeps element's internal whitespace verbatim).
    let compact = br#"{"messages":[{"role":"user","content":"A"}]}"#;
    let spaced = br#"{"messages":[ { "role" : "user" , "content" : "A" } ]}"#;
    let (e1, h1) = hash_lineage(compact);
    let (e2, h2) = hash_lineage(spaced);
    assert_eq!(e1.len(), 1);
    assert_eq!(e2.len(), 1);
    assert_ne!(
        h1, h2,
        "different internal element whitespace hashes differently"
    );
    // Surrounding array whitespace between elements is NOT part of RawMessage.
    let arr_spaced = b"{ \"messages\" : [  {\"role\":\"user\",\"content\":\"A\"}  ] }";
    let (e3, h3) = hash_lineage(arr_spaced);
    assert_eq!(e1, e3);
    assert_eq!(h1, h3);
}

#[test]
fn lineage_cache_control_date_and_git_normalization() {
    // Cache breakpoint migration.
    let rec = RecorderState::new();
    reg_lineage(
        &rec,
        1,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"type":"text","text":"A","cache_control":{"type":"ephemeral"}}]}"#,
        ]),
    );
    let f2 = reg_lineage(
        &rec,
        2,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"type":"text","text":"A"}]}"#,
            r#"{"role":"assistant","content":[{"type":"text","text":"a1"}]}"#,
        ]),
    );
    assert_eq!(f2.last_flight(), 1);

    // Marker in first position with ttl.
    reg_lineage(
        &rec,
        3,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"cache_control":{"type":"ephemeral","ttl":"1h"},"type":"text","text":"B"}]}"#,
        ]),
    );
    let f4 = reg_lineage(
        &rec,
        4,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"type":"text","text":"B"}]}"#,
            r#"{"role":"assistant","content":[{"type":"text","text":"b1"}]}"#,
        ]),
    );
    assert_eq!(f4.last_flight(), 3);

    // Midnight date stamp rollover (escaped \u003c spelling).
    let env = |date: &str| {
        format!(
            r#"{{"role":"user","content":[{{"type":"text","text":"\u003cuser_info\u003e\nOS Version: win32\n\nToday's date: {date}\n\nTerminals folder: C:\\\\x\n\u003c/user_info\u003e"}}]}}"#
        )
    };
    let rec = RecorderState::new();
    reg_lineage(&rec, 1, "s", &anth_raw_body(&[&env("Monday Dec 21, 2026")]));
    let d2 = reg_lineage(
        &rec,
        2,
        "s",
        &anth_raw_body(&[
            &env("Tuesday Dec 22, 2026"),
            r#"{"role":"assistant","content":"a1"}"#,
            r#"{"role":"user","content":"B"}"#,
        ]),
    );
    assert_eq!(d2.last_flight(), 1);
    let d3 = reg_lineage(
        &rec,
        3,
        "s",
        &anth_raw_body(&[
            &env("Wednesday Dec 23, 2026"),
            r#"{"role":"assistant","content":"a1"}"#,
            r#"{"role":"user","content":"B"}"#,
            r#"{"role":"assistant","content":"a2"}"#,
            r#"{"role":"user","content":"C"}"#,
        ]),
    );
    assert_eq!(d3.last_flight(), 2);
    let d4 = reg_lineage(
        &rec,
        4,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"type":"text","text":"\u003cuser_info\u003e\nOS Version: linux\n\nToday's date: Tuesday Dec 22, 2026\n\nTerminals folder: C:\\\\x\n\u003c/user_info\u003e"}]}"#,
        ]),
    );
    assert_eq!(
        d4.last_flight(),
        0,
        "OS change outside date value breaks chain"
    );

    // Git status rollover: escaped spelling links across snapshots; literal spelling links
    // across snapshots of its own form but does NOT link to escaped form (bytes differ).
    let esc = |status: &str| {
        format!(
            r#"{{"role":"user","content":[{{"type":"text","text":"\u003cuser_info\u003e\nOS Version: win32\n\u003c/user_info\u003e\n\n\u003cgit_status\u003e\n{status}\n\u003c/git_status\u003e\n\n\u003cagent_transcripts\u003e\nstable tail\n\u003c/agent_transcripts\u003e"}}]}}"#
        )
    };
    let raw = |status: &str| {
        format!(
            r#"{{"role":"user","content":[{{"type":"text","text":"<user_info>\nOS Version: win32\n</user_info>\n\n<git_status>\n{status}\n</git_status>\n\n<agent_transcripts>\nstable tail\n</agent_transcripts>"}}]}}"#
        )
    };
    let rec = RecorderState::new();
    reg_lineage(
        &rec,
        1,
        "s",
        &anth_raw_body(&[&esc(r"## main...origin/main\n?? tmp/")]),
    );
    let g2 = reg_lineage(
        &rec,
        2,
        "s",
        &anth_raw_body(&[
            &esc(r"## main...origin/main\n M internal/logview/page.go\n?? tmp/"),
            r#"{"role":"assistant","content":"a1"}"#,
            r#"{"role":"user","content":"B"}"#,
        ]),
    );
    assert_eq!(g2.last_flight(), 1);
    let g3 = reg_lineage(
        &rec,
        3,
        "s",
        &anth_raw_body(&[
            &raw(r"## main...origin/main\n M another.go\n?? tmp/"),
            r#"{"role":"assistant","content":"a1"}"#,
            r#"{"role":"user","content":"B"}"#,
        ]),
    );
    assert_eq!(g3.last_flight(), 0);
    let g4 = reg_lineage(
        &rec,
        4,
        "s",
        &anth_raw_body(&[
            &raw(r"## main...origin/main\n M another.go\n?? tmp/"),
            r#"{"role":"assistant","content":"a1"}"#,
            r#"{"role":"user","content":"B"}"#,
            r#"{"role":"assistant","content":"a2"}"#,
            r#"{"role":"user","content":"C"}"#,
        ]),
    );
    assert_eq!(g4.last_flight(), 3);
}

#[test]
fn lineage_tail_growth_rewind_and_shape_prefix() {
    // Tail element interior growth outranks fully contained shorter ancestor via tail byte prefix.
    let rec = RecorderState::new();
    reg_lineage(
        &rec,
        1,
        "s",
        &anth_raw_body(&[r#"{"role":"user","content":[{"type":"text","text":"root"}]}"#]),
    );
    reg_lineage(
        &rec,
        2,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"type":"text","text":"root"}]}"#,
            r#"{"role":"user","content":[{"type":"text","text":"X"},{"type":"text","text":"TAILBLOCK"}]}"#,
        ]),
    );
    let f3 = reg_lineage(
        &rec,
        3,
        "s",
        &anth_raw_body(&[
            r#"{"role":"user","content":[{"type":"text","text":"root"}]}"#,
            r#"{"role":"user","content":[{"type":"text","text":"X"},{"type":"text","text":"NEWBLOCK"},{"type":"text","text":"TAILBLOCK"}]}"#,
        ]),
    );
    assert_eq!(f3.last_flight(), 2);

    // Rewind prefers fully contained ancestor [A,B] over branch tip [A,B,C,D] at equal full=2.
    let rec = RecorderState::new();
    reg_lineage(&rec, 1, "s", &anth_body(&["A", "B", "C", "D"]));
    reg_lineage(&rec, 2, "s", &anth_body(&["A", "B"]));
    let f3 = reg_lineage(&rec, 3, "s", &anth_body(&["A", "B", "X"]));
    assert_eq!(f3.last_flight(), 2);

    // Shape prefix only (zero whole identical elements) never links.
    let rec = RecorderState::new();
    reg_lineage(&rec, 1, "s", &anth_body(&["A"]));
    let f2 = reg_lineage(&rec, 2, "s", &anth_body(&["B"]));
    assert_eq!(f2.last_flight(), 0);

    // Equal full, equal tail, both contained -> newest id wins even when older registered later in map.
    let rec = RecorderState::new();
    reg_lineage(&rec, 10, "s", &anth_body(&["A", "B"]));
    reg_lineage(&rec, 20, "s", &anth_body(&["A", "B"]));
    let child = reg_lineage(&rec, 30, "s", &anth_body(&["A", "B", "C"]));
    assert_eq!(child.last_flight(), 20);
}

#[test]
fn anonymous_lineage_chain_separate_and_namespace_isolation() {
    let rec = RecorderState::new();
    let f1 = reg_anon_lineage(&rec, 1, &anth_body(&["A"]));
    assert_eq!(f1.last_flight(), 0);
    assert_eq!(f1.conv_id(), format!("{ANON_CONV_PREFIX}1"));
    let f2 = reg_anon_lineage(&rec, 2, &anth_body(&["A", "asst1", "B"]));
    assert_eq!(f2.last_flight(), 1);
    assert_eq!(f2.conv_id(), f1.conv_id());
    assert_eq!(f2.conv_key(), format!("{}|", f1.conv_id()));
    let f3 = reg_anon_lineage(&rec, 3, &anth_body(&["A", "asst1", "B", "asst2", "C"]));
    assert_eq!(f3.last_flight(), 2);
    assert_eq!(f3.conv_id(), f1.conv_id());

    // Unrelated opening mints separate anon id, later A turn links back to A root across B.
    let rec = RecorderState::new();
    let a1 = reg_anon_lineage(&rec, 1, &anth_body(&["A"]));
    let b1 = reg_anon_lineage(&rec, 2, &anth_body(&["P"]));
    assert_eq!(b1.last_flight(), 0);
    assert_ne!(b1.conv_id(), a1.conv_id());
    let b2 = reg_anon_lineage(&rec, 3, &anth_body(&["P", "sub1"]));
    assert_eq!(b2.last_flight(), 2);
    assert_eq!(b2.conv_id(), b1.conv_id());
    let a2 = reg_anon_lineage(&rec, 4, &anth_body(&["A", "asst1", "B"]));
    assert_eq!(a2.last_flight(), 1);
    assert_eq!(a2.conv_id(), a1.conv_id());

    // Explicit session candidates never chosen for anonymous and vice versa.
    let rec = RecorderState::new();
    reg_lineage(&rec, 1, "claude-sess", &anth_body(&["A"]));
    let f2 = reg_anon_lineage(&rec, 2, &anth_body(&["A", "B"]));
    assert_eq!(f2.last_flight(), 0);
    assert_eq!(f2.conv_id(), "anon:2");
    let f3 = reg_lineage(&rec, 3, "other-sess", &anth_body(&["A", "B"]));
    assert_eq!(f3.last_flight(), 0);

    // Strict extension: shorter/diverged opening sharing first element does NOT attach.
    let rec = RecorderState::new();
    let old = reg_anon_lineage(
        &rec,
        1,
        &anth_raw_body(&[
            r#"{"role":"user","content":"hello"}"#,
            r#"{"role":"user","content":"<system-reminder>time T1</system-reminder>"}"#,
            r#"{"role":"assistant","content":"reply"}"#,
        ]),
    );
    let f2 = reg_anon_lineage(
        &rec,
        2,
        &anth_raw_body(&[
            r#"{"role":"user","content":"hello"}"#,
            r#"{"role":"user","content":"<system-reminder>time T2</system-reminder>"}"#,
        ]),
    );
    assert_eq!(f2.last_flight(), 0);
    assert_ne!(f2.conv_id(), old.conv_id());
    let f3 = reg_anon_lineage(
        &rec,
        3,
        &anth_raw_body(&[
            r#"{"role":"user","content":"hello"}"#,
            r#"{"role":"user","content":"<system-reminder>time T1</system-reminder>"}"#,
            r#"{"role":"assistant","content":"other"}"#,
            r#"{"role":"user","content":"more"}"#,
        ]),
    );
    assert_eq!(f3.last_flight(), 0);
    assert_ne!(f3.conv_id(), old.conv_id());
    assert_ne!(f3.conv_id(), f2.conv_id());
    let f4 = reg_anon_lineage(
        &rec,
        4,
        &anth_raw_body(&[
            r#"{"role":"user","content":"hello"}"#,
            r#"{"role":"user","content":"<system-reminder>time T1</system-reminder>"}"#,
            r#"{"role":"assistant","content":"reply"}"#,
            r#"{"role":"user","content":"next"}"#,
        ]),
    );
    assert_eq!(f4.last_flight(), 1);
    assert_eq!(f4.conv_id(), old.conv_id());

    // Identical body -> separate anon roots.
    let rec = RecorderState::new();
    let b1 = reg_anon_lineage(&rec, 1, &anth_body(&["same"]));
    let b2 = reg_anon_lineage(&rec, 2, &anth_body(&["same"]));
    assert_eq!((b1.last_flight(), b2.last_flight()), (0, 0));
    assert_ne!(b1.conv_id(), b2.conv_id());
}

fn sse_sig(sig: &str) -> Vec<u8> {
    format!(
        "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"signature_delta\",\"signature\":\"{sig}\"}}}}\n\n"
    )
    .into_bytes()
}

#[test]
fn anonymous_identical_openings_separated_by_signatures_active_and_archived() {
    // Case A: both roots still active in registry -> lazy active reply_signatures() tie-break.
    let rec = RecorderState::new();
    let hello = anth_body(&["hello"]);
    let f1 = reg_anon_lineage(&rec, 1, &hello);
    let f2 = reg_anon_lineage(&rec, 2, &hello);
    assert_eq!(f2.last_flight(), 0);
    assert_ne!(f2.conv_id(), f1.conv_id());
    f1.append_content(&sse_sig("sig-A"));
    f2.append_content(&sse_sig("sig-B"));

    let follow = |sig: &str, next: &str| {
        anth_raw_body(&[
            r#"{"role":"user","content":"hello"}"#,
            &format!(
                r#"{{"role":"assistant","content":[{{"type":"thinking","thinking":"t","signature":"{sig}"}},{{"type":"text","text":"reply"}}]}}"#
            ),
            &format!(r#"{{"role":"user","content":"{next}"}}"#),
        ])
    };
    let c_a = reg_anon_lineage(&rec, 3, &follow("sig-A", "A2"));
    assert_eq!(c_a.last_flight(), 1);
    assert_eq!(c_a.conv_id(), f1.conv_id());
    let c_b = reg_anon_lineage(&rec, 4, &follow("sig-B", "B2"));
    assert_eq!(c_b.last_flight(), 2);
    assert_eq!(c_b.conv_id(), f2.conv_id());

    // Case B: roots archived via AddFinished -> FinishedFlight.reply_sigs from full_content (or content when full off).
    let rec = RecorderState::new();
    let r1 = reg_anon_lineage(&rec, 1, &hello);
    let r2 = reg_anon_lineage(&rec, 2, &hello);
    r1.set_full_store(false); // full off -> full_content None -> falls back to capped content
    r1.append_content(&sse_sig("sig-A"));
    r2.append_content(&sse_sig("sig-B"));
    r1.set_status(200);
    r2.set_status(200);
    rec.flights.unregister(1);
    rec.add_finished(&r1);
    rec.flights.unregister(2);
    rec.add_finished(&r2);
    let fin = rec.finished.snapshot();
    assert_eq!(fin[0].reply_sigs, vec!["sig-A".to_string()]);
    assert_eq!(fin[1].reply_sigs, vec!["sig-B".to_string()]);

    let f3 = reg_anon_lineage(&rec, 3, &follow("sig-A", "A2"));
    assert_eq!((f3.last_flight(), f3.conv_id()), (1, r1.conv_id()));
    let f4 = reg_anon_lineage(&rec, 4, &follow("sig-B", "B2"));
    assert_eq!((f4.last_flight(), f4.conv_id()), (2, r2.conv_id()));

    // When follow-up assistant message has NO signatures (or unknown sig), tie falls back to newest id.
    let fallback = reg_anon_lineage(&rec, 5, &follow("unknown-sig", "B3"));
    assert_eq!(
        fallback.last_flight(),
        2,
        "no signature match falls back to newest id among tied roots [#1, #2]"
    );
}

#[test]
fn lineage_hash_and_tail_caps_enforced() {
    assert_eq!(LINEAGE_HASH_CAP, 4096);
    assert_eq!(LINEAGE_TAIL_CAP, 32768);

    // 4,100 messages -> hashes capped at 4,096 and msg_tail is element index 4095 (4096th).
    let msgs: Vec<String> = (0..4100)
        .map(|i| format!("{{\"role\":\"user\",\"content\":\"m{i}\"}}"))
        .collect();
    let body = format!("{{\"messages\":[{}]}}", msgs.join(",")).into_bytes();
    let rec = RecorderState::new();
    let f = Flight::new(1, SystemTime::now());
    f.set_conv_id("s");
    rec.compute_lineage(&f, &body);
    assert_eq!(f.msg_hashes().len(), LINEAGE_HASH_CAP);
    let expected_last = format!("{{\"role\":\"user\",\"content\":\"m4095\"}}");
    assert_eq!(f.msg_tail(), expected_last.into_bytes());

    // Long last element capped to 32 KiB bytes (multibyte safe byte cut, no panic).
    let long_txt = "汉".repeat(40_000); // 120,000 UTF-8 bytes
    let body2 = format!(
        "{{\"messages\":[{{\"role\":\"user\",\"content\":\"{}\"}}]}}",
        long_txt
    )
    .into_bytes();
    let g = Flight::new(2, SystemTime::now());
    rec.compute_lineage(&g, &body2);
    assert_eq!(g.msg_tail().len(), LINEAGE_TAIL_CAP);
    // Tail starts with element's opening bytes.
    assert!(g.msg_tail().starts_with(br#"{"role":"user","content":"#));

    // Pure helper edge cases on unbalanced / unkeyed / literal-shaped inputs.
    assert_eq!(
        strip_cache_control(b"{\"a\":1,\"cache_control\":{\"type\":\"ephemeral\"},\"b\":2}"),
        br#"{"a":1,"b":2}"#.to_vec()
    );
    assert_eq!(
        strip_cache_control(br#"{"cache_control":{"x":"}"},"b":1}"#),
        br#"{"b":1}"#.to_vec(),
        "string-aware balanced scan ignores brace inside string"
    );
    assert_eq!(
        strip_git_status_body(b"pre <git_status> never closed"),
        b"pre <git_status> never closed".to_vec()
    );
    // Escaped open tag does not match literal close tag.
    let mixed = br"\u003cgit_status\u003eBODY</git_status>";
    assert_eq!(strip_git_status_body(mixed), mixed.to_vec());
    // Both blocks blanked in one buffer.
    assert_eq!(
        strip_git_status_body(b"<git_status>a</git_status>mid<git_status>b</git_status>"),
        b"<git_status></git_status>mid<git_status></git_status>".to_vec()
    );
    assert_eq!(
        strip_date_stamp_value(br#"{"text":"Today's date:   Monday Jan 1\nkeep"}"#),
        br#"{"text":"Today's date:\nkeep"}"#.to_vec()
    );
    assert_eq!(
        strip_volatile_env_blocks(b"no volatile content at all"),
        b"no volatile content at all".to_vec()
    );
    assert_eq!(
        common_prefix_len("中文测试".as_bytes(), "中文测试2".as_bytes()),
        "中文测试".len()
    );
}

#[test]
fn extract_reply_signatures_and_assistant_signatures_semantics() {
    let content = concat!(
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"thinking\",\"signature\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"signature_delta\",\"signature\":\"s1\"}}\n",
        "data: {\"type\":\"content_block_delta\",\"delta\":{\"signature\":\"s1\"},\"content_block\":{\"signature\":\"s2\"}}\n",
        "data: {\"content_block\":{\"signature\":\"cb-first\"},\"delta\":{\"signature\":\"d-second\"}}\n",
        "data: {\"delta\":{\"signature\":\"BAD\"},\"content_block\":{\"signature\":\"cb-bad\"}}\n",
        "data: {\"delta\":{\"signature\":123},\"content_block\":{\"signature\":\"cb-skip\"}}\n",
        "data: {\"delta\":\"wrong-type\"}\n",
        "data: {not json}\n",
        "  data:   {\"content_block\":{\"signature\":\"s-end\"}}   \n",
    );
    let got = extract_reply_signatures(content.as_bytes());
    assert_eq!(
        got,
        vec!["s1", "s2", "d-second", "cb-first", "BAD", "cb-bad", "s-end"],
        "dedup, delta-before-content_block order, type-error line skipped entirely"
    );
    assert!(extract_reply_signatures(b"").is_empty());
    assert!(extract_reply_signatures(b"event: ping\ndata: {\"foo\":1}").is_empty());

    // assistant_element_signatures
    assert_eq!(
        assistant_element_signatures(br#"{"role":"assistant","content":[{"type":"thinking","signature":"a"},{"type":"thinking","signature":"a"},{"signature":""}]}"#),
        vec!["a".to_string(), "a".to_string()]
    );
    assert!(
        assistant_element_signatures(br#"{"role":"user","content":[{"signature":"a"}]}"#)
            .is_empty()
    );
    assert!(assistant_element_signatures(br#"{"role":"assistant","content":"text"}"#).is_empty());
    assert!(assistant_element_signatures(br#"{"role":"assistant"}"#).is_empty());
    assert!(assistant_element_signatures(
        br#"{"role":"assistant","content":[{"signature":"a"},1]}"#
    )
    .is_empty());
    assert_eq!(
        assistant_element_signatures(br#"{"role":"assistant","content":[null,{"signature":"z"}]}"#),
        vec!["z".to_string()],
        "null element leaves zero Signature without error in Go []struct decode"
    );
    assert!(assistant_element_signatures(b"null").is_empty());
    assert!(assistant_element_signatures(b"{bad").is_empty());

    // duplicate keys merging in assistant struct: content object merge vs replace
    // content is RawMessage so second occurrence REPLACES first raw slice:
    assert_eq!(
        assistant_element_signatures(
            br#"{"role":"user","role":"assistant","content":[{"signature":"k"}]}"#
        ),
        vec!["k".to_string()],
        "duplicate role string last wins -> assistant"
    );

    // Verify id>=id and msg_tail cleared? Go does NOT clear msg_tail on non-array body:
    let rec = RecorderState::new();
    let f = p429_recorder::Flight::new(1, SystemTime::now());
    f.set_conv_id("s");
    compute_lineage(&rec.finished, &rec.flights, &f, &anth_body(&["A"]));
    assert!(!f.msg_tail().is_empty());
    compute_lineage(&rec.finished, &rec.flights, &f, b"not json");
    assert!(f.msg_hashes().is_empty());
    assert!(
        !f.msg_tail().is_empty(),
        "Go computeLineage only sets msgTail when len(elems)>0"
    );
    let _ = Ordering::SeqCst;
}
