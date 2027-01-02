use serde_json::{json, Value};

use p429_translate::{strip_reasoning_in_responses_json, ResponsesReasoningStripper};

fn sse_block(ev: &str, payload: Value) -> String {
    format!(
        "event: {ev}\ndata: {}\n\n",
        serde_json::to_string(&payload).unwrap()
    )
}

fn parse_sse_events(raw: &[u8], expect_crlf: bool) -> Vec<(String, Value)> {
    let text = String::from_utf8(raw.to_vec()).expect("utf8 sse output");
    if expect_crlf {
        assert!(
            !text.contains("\n\n"),
            "CRLF stream must not contain bare LF LF: {text:?}"
        );
    } else {
        assert!(
            !text.contains('\r'),
            "LF stream must not contain CR: {text:?}"
        );
    }
    let sep = if expect_crlf { "\r\n\r\n" } else { "\n\n" };
    let mut events = Vec::new();
    for chunk in text.split(sep) {
        if chunk.trim().is_empty() {
            continue;
        }
        let mut ev_name = None;
        let mut data_lines = Vec::new();
        for line in chunk.split(if expect_crlf { "\r\n" } else { "\n" }) {
            if line.is_empty() || line.starts_with(':') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("event:") {
                assert!(
                    ev_name.is_none(),
                    "duplicate event line in block: {chunk:?}"
                );
                ev_name = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("data:") {
                data_lines.push(rest.trim_start_matches(' ').to_string());
            } else {
                panic!("unexpected SSE line {line:?} in block {chunk:?}");
            }
        }
        assert!(data_lines.len() <= 1, "multi-line data leaked: {chunk:?}");
        if data_lines.is_empty() {
            assert!(
                ev_name.is_none(),
                "orphan event without data leaked: {chunk:?}"
            );
            continue;
        }
        let data_str = data_lines.into_iter().next().unwrap();
        if data_str == "[DONE]" {
            continue;
        }
        let v: Value = serde_json::from_str(&data_str)
            .unwrap_or_else(|e| panic!("data must be single-line compact JSON ({e}): {data_str}"));
        let en = ev_name.unwrap_or_else(|| v["type"].as_str().unwrap_or("").to_string());
        assert_eq!(
            v["type"].as_str().unwrap_or(""),
            en,
            "event/data type mismatch"
        );
        events.push((en, v));
    }
    events
}

fn run_chunked(input: &[u8], step: usize, content_type: &str) -> Vec<u8> {
    let mut s = ResponsesReasoningStripper::new(content_type);
    let mut out = Vec::new();
    for chunk in input.chunks(step.max(1)) {
        out.extend_from_slice(&s.feed(chunk));
    }
    out.extend_from_slice(&s.flush());
    out
}

fn reasoning_item(id: &str) -> Value {
    json!({"id": id, "type": "reasoning", "summary": [{"type": "summary_text", "text": "secret reasoning"}], "encrypted_content": "ciphertext"})
}

fn message_item(id: &str, text: &str) -> Value {
    json!({"id": id, "type": "message", "status": "completed", "role": "assistant", "content": [{"type": "output_text", "text": text, "annotations": []}]})
}

fn assert_sequence_contiguous(events: &[(String, Value)]) {
    for (i, (_, ev)) in events.iter().enumerate() {
        assert_eq!(
            ev["sequence_number"].as_i64(),
            Some(i as i64),
            "sequence_number not contiguous at {i}: {events:?}"
        );
    }
}

#[test]
fn stripper_sse_interleaved_reasoning_and_items_renumbers_everything() {
    let rs0 = reasoning_item("rs_0");
    let m1 = message_item("msg_1", "Hello world");
    let fc3 = json!({"id": "fc_3", "type": "function_call", "call_id": "call_abc", "name": "do_thing", "arguments": "{}", "status": "completed"});

    let mut raw = String::new();
    raw.push_str(&sse_block("response.created", json!({"type": "response.created", "sequence_number": 0, "response": {"id": "resp_1", "object": "response", "created_at": 1700000000, "status": "in_progress", "model": "upstream-model", "output": []}})));
    // Reasoning at output_index 0
    raw.push_str(&sse_block("response.output_item.added", json!({"type": "response.output_item.added", "sequence_number": 1, "output_index": 0, "item": rs0})));
    raw.push_str(&sse_block("response.reasoning_text.delta", json!({"type": "response.reasoning_text.delta", "sequence_number": 2, "output_index": 0, "item_id": "rs_0", "content_index": 0, "delta": "secret"})));
    raw.push_str(&sse_block("response.reasoning_summary_text.delta", json!({"type": "response.reasoning_summary_text.delta", "sequence_number": 3, "output_index": 0, "item_id": "rs_0", "summary_index": 0, "delta": "sum"})));
    raw.push_str(&sse_block("response.output_item.done", json!({"type": "response.output_item.done", "sequence_number": 4, "output_index": 0, "item": rs0})));
    // Message at output_index 1
    raw.push_str(&sse_block("response.output_item.added", json!({"type": "response.output_item.added", "sequence_number": 5, "output_index": 1, "item": {"id": "msg_1", "type": "message", "status": "in_progress", "role": "assistant", "content": []}})));
    raw.push_str(&sse_block("response.content_part.added", json!({"type": "response.content_part.added", "sequence_number": 6, "output_index": 1, "item_id": "msg_1", "content_index": 0, "part": {"type": "output_text", "text": "", "annotations": []}})));
    raw.push_str(&sse_block("response.output_text.delta", json!({"type": "response.output_text.delta", "sequence_number": 7, "output_index": 1, "item_id": "msg_1", "content_index": 0, "delta": "Hello "})));
    raw.push_str(&sse_block("response.output_text.delta", json!({"type": "response.output_text.delta", "sequence_number": 8, "output_index": 1, "item_id": "msg_1", "content_index": 0, "delta": "world"})));
    raw.push_str(&sse_block("response.output_text.done", json!({"type": "response.output_text.done", "sequence_number": 9, "output_index": 1, "item_id": "msg_1", "content_index": 0, "text": "Hello world"})));
    raw.push_str(&sse_block("response.content_part.done", json!({"type": "response.content_part.done", "sequence_number": 10, "output_index": 1, "item_id": "msg_1", "content_index": 0, "part": {"type": "output_text", "text": "Hello world", "annotations": []}})));
    raw.push_str(&sse_block("response.output_item.done", json!({"type": "response.output_item.done", "sequence_number": 11, "output_index": 1, "item": m1})));
    // Reasoning at output_index 2
    raw.push_str(&sse_block("response.output_item.added", json!({"type": "response.output_item.added", "sequence_number": 12, "output_index": 2, "item": reasoning_item("rs_2")})));
    raw.push_str(&sse_block("response.output_item.done", json!({"type": "response.output_item.done", "sequence_number": 13, "output_index": 2, "item": reasoning_item("rs_2")})));
    // function_call at output_index 3 (no extra placeholder text item allowed after tool calls!)
    raw.push_str(&sse_block("response.output_item.added", json!({"type": "response.output_item.added", "sequence_number": 14, "output_index": 3, "item": fc3})));
    raw.push_str(&sse_block("response.output_item.done", json!({"type": "response.output_item.done", "sequence_number": 15, "output_index": 3, "item": fc3})));
    raw.push_str(&sse_block("response.completed", json!({"type": "response.completed", "sequence_number": 16, "response": {"id": "resp_1", "object": "response", "created_at": 1700000000, "status": "completed", "model": "upstream-model", "output": [rs0, m1, reasoning_item("rs_2"), fc3], "usage": {"input_tokens": 10, "output_tokens": 500, "total_tokens": 510, "output_tokens_details": {"reasoning_tokens": 450}}}})));

    for step in [1usize, 7, 64, 100000] {
        let out = run_chunked(raw.as_bytes(), step, "text/event-stream; charset=utf-8");
        let out_str = String::from_utf8(out.clone()).unwrap();
        assert!(
            !out_str.contains("\"reasoning\""),
            "reasoning item leaked: {out_str}"
        );
        assert!(
            !out_str.contains("rs_0") && !out_str.contains("rs_2"),
            "reasoning id leaked: {out_str}"
        );
        assert!(
            !out_str.contains("response.reasoning"),
            "reasoning event leaked: {out_str}"
        );
        assert!(
            !out_str.contains("secret"),
            "reasoning text leaked: {out_str}"
        );

        let events = parse_sse_events(&out, false);
        assert_sequence_contiguous(&events);

        // Find surviving output_item.added indices
        let added: Vec<&Value> = events
            .iter()
            .filter(|(t, _)| t == "response.output_item.added")
            .map(|(_, v)| v)
            .collect();
        assert_eq!(
            added.len(),
            2,
            "only message and function_call survive: {added:?}"
        );
        assert_eq!(added[0]["item"]["id"], json!("msg_1"));
        assert_eq!(added[0]["output_index"], json!(0));
        assert_eq!(added[1]["item"]["id"], json!("fc_3"));
        assert_eq!(added[1]["output_index"], json!(1));

        for (_, ev) in events.iter().filter(|(_, e)| e.get("item_id").is_some()) {
            match ev["item_id"].as_str().unwrap() {
                "msg_1" => assert_eq!(ev["output_index"], json!(0)),
                "fc_3" => assert_eq!(ev["output_index"], json!(1)),
                other => panic!("unexpected item_id {other}"),
            }
        }

        let last = &events.last().unwrap().1;
        assert_eq!(events.last().unwrap().0, "response.completed");
        assert_eq!(last["response"]["status"], json!("completed"));
        let out_arr = last["response"]["output"].as_array().unwrap();
        assert_eq!(
            out_arr.len(),
            2,
            "no minimal placeholder after function_call"
        );
        assert_eq!(out_arr[0]["id"], json!("msg_1"));
        assert_eq!(out_arr[1]["id"], json!("fc_3"));
        assert_eq!(last["response"]["usage"]["output_tokens"], json!(500));
        assert_eq!(last["response"]["usage"]["total_tokens"], json!(510));
        assert_eq!(
            last["response"]["usage"]["output_tokens_details"]["reasoning_tokens"],
            json!(450)
        );
    }
}

#[test]
fn stripper_sse_all_reasoning_completed_emits_6_step_minimal_lifecycle() {
    let r = reasoning_item("rs_only");
    let raw = format!(
        "{}{}{}{}{}",
        sse_block(
            "response.created",
            json!({"type": "response.created", "sequence_number": 0, "response": {"id": "resp_all", "object": "response", "created_at": 1700000123, "status": "in_progress", "output": []}})
        ),
        sse_block(
            "response.output_item.added",
            json!({"type": "response.output_item.added", "sequence_number": 1, "output_index": 0, "item": r})
        ),
        sse_block(
            "response.reasoning_text.delta",
            json!({"type": "response.reasoning_text.delta", "sequence_number": 2, "output_index": 0, "item_id": "rs_only", "content_index": 0, "delta": "hmm"})
        ),
        sse_block(
            "response.output_item.done",
            json!({"type": "response.output_item.done", "sequence_number": 3, "output_index": 0, "item": r})
        ),
        sse_block(
            "response.completed",
            json!({"type": "response.completed", "sequence_number": 4, "response": {"id": "resp_all", "object": "response", "created_at": 1700000123, "status": "completed", "output": [r], "usage": {"input_tokens": 5, "output_tokens": 42, "total_tokens": 47}}})
        )
    );

    for step in [3usize, 100000] {
        let out = run_chunked(raw.as_bytes(), step, "text/event-stream");
        let s = String::from_utf8(out.clone()).unwrap();
        assert!(!s.contains("reasoning"), "no reasoning trace: {s}");
        let events = parse_sse_events(&out, false);
        assert_sequence_contiguous(&events);

        let types: Vec<&str> = events.iter().map(|(t, _)| t.as_str()).collect();
        let expected_types = [
            "response.created",
            "response.output_item.added",
            "response.content_part.added",
            "response.output_text.delta",
            "response.output_text.done",
            "response.content_part.done",
            "response.output_item.done",
            "response.completed",
        ];
        assert_eq!(
            types, expected_types,
            "exact 6-step minimal lifecycle before terminal"
        );

        let item_id = events[1].1["item"]["id"].as_str().unwrap().to_string();
        assert!(
            item_id.starts_with("msg_")
                && !item_id.contains("p429")
                && !item_id.contains("proxy429")
        );
        for ev in &events[1..7] {
            assert_eq!(ev.1["output_index"], json!(0));
        }
        assert_eq!(events[1].1["item"]["status"], json!("in_progress"));
        assert_eq!(events[3].1["delta"], json!(" "));
        assert_eq!(events[4].1["text"], json!(" "));
        assert_eq!(events[6].1["item"]["status"], json!("completed"));
        assert_eq!(events[6].1["item"]["content"][0]["text"], json!(" "));

        let final_resp = &events[7].1["response"];
        assert_eq!(final_resp["status"], json!("completed"));
        let out_arr = final_resp["output"].as_array().unwrap();
        assert_eq!(out_arr.len(), 1);
        assert_eq!(out_arr[0]["id"].as_str().unwrap(), item_id);
        assert_eq!(out_arr[0]["status"], json!("completed"));
        assert_eq!(out_arr[0]["content"][0]["text"], json!(" "));
        assert_eq!(final_resp["usage"]["output_tokens"], json!(42));
        assert!(
            final_resp["usage"].get("output_tokens_details").is_none(),
            "omit output_tokens_details when no real reasoning count reported"
        );
    }
}

#[test]
fn stripper_sse_incomplete_terminal_keeps_status_and_item_status() {
    let r = reasoning_item("rs_inc");
    let raw = format!(
        "{}{}{}",
        sse_block(
            "response.output_item.added",
            json!({"type": "response.output_item.added", "sequence_number": 0, "output_index": 0, "item": r})
        ),
        sse_block(
            "response.output_item.done",
            json!({"type": "response.output_item.done", "sequence_number": 1, "output_index": 0, "item": r})
        ),
        sse_block(
            "response.incomplete",
            json!({"type": "response.incomplete", "sequence_number": 2, "response": {"id": "resp_inc", "object": "response", "created_at": 1700000000, "status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}, "output": [r], "usage": {"input_tokens": 8, "output_tokens": 100, "total_tokens": 108}}})
        )
    );
    let out = run_chunked(raw.as_bytes(), 5, "text/event-stream");
    let events = parse_sse_events(&out, false);
    assert_sequence_contiguous(&events);
    assert_eq!(events.last().unwrap().0, "response.incomplete");
    let last = &events.last().unwrap().1;
    assert_eq!(last["response"]["status"], json!("incomplete"));
    assert_eq!(
        last["response"]["incomplete_details"]["reason"],
        json!("max_output_tokens")
    );
    assert_eq!(last["response"]["output"][0]["status"], json!("incomplete"));
    assert_eq!(last["response"]["usage"]["output_tokens"], json!(100));
    let done_ev = events
        .iter()
        .find(|(t, _)| t == "response.output_item.done")
        .unwrap();
    assert_eq!(done_ev.1["item"]["status"], json!("incomplete"));
}

#[test]
fn stripper_sse_failed_error_and_eof_never_fabricate_placeholder() {
    // Case A: response.failed with partial reasoning stripped earlier
    let r = reasoning_item("rs_f");
    let failed_stream = format!(
        "{}{}{}",
        sse_block(
            "response.output_item.added",
            json!({"type": "response.output_item.added", "sequence_number": 0, "output_index": 0, "item": r})
        ),
        sse_block(
            "response.output_item.done",
            json!({"type": "response.output_item.done", "sequence_number": 1, "output_index": 0, "item": r})
        ),
        sse_block(
            "response.failed",
            json!({"type": "response.failed", "sequence_number": 2, "response": {"id": "resp_f", "status": "failed", "output": [r], "error": {"code": "server_error", "message": "upstream exploded"}}})
        )
    );
    let out = run_chunked(failed_stream.as_bytes(), 11, "text/event-stream");
    let events = parse_sse_events(&out, false);
    assert_sequence_contiguous(&events);
    assert_eq!(events.len(), 1, "only response.failed survives: {events:?}");
    assert_eq!(events[0].0, "response.failed");
    assert_eq!(events[0].1["response"]["status"], json!("failed"));
    assert_eq!(
        events[0].1["response"]["error"]["code"],
        json!("server_error")
    );
    assert_eq!(
        events[0].1["response"]["error"]["message"],
        json!("upstream exploded")
    );
    assert!(
        events[0].1["response"]["output"]
            .as_array()
            .unwrap()
            .is_empty(),
        "no fabricated placeholder on failed response"
    );

    // Case B: bare in-band error frame after stripped reasoning
    let err_stream = format!(
        "{}{}",
        sse_block(
            "response.output_item.added",
            json!({"type": "response.output_item.added", "sequence_number": 0, "output_index": 0, "item": r})
        ),
        sse_block(
            "error",
            json!({"type": "error", "sequence_number": 1, "code": "rate_limit_exceeded", "message": "slow down"})
        )
    );
    let out = run_chunked(err_stream.as_bytes(), 7, "text/event-stream");
    let events = parse_sse_events(&out, false);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].1["code"], json!("rate_limit_exceeded"));

    // Case C: bare EOF without terminal event after reasoning
    let eof_stream = format!(
        "{}{}",
        sse_block(
            "response.output_item.added",
            json!({"type": "response.output_item.added", "sequence_number": 0, "output_index": 0, "item": r})
        ),
        sse_block(
            "response.output_item.done",
            json!({"type": "response.output_item.done", "sequence_number": 1, "output_index": 0, "item": r})
        )
    );
    let out = run_chunked(eof_stream.as_bytes(), 13, "text/event-stream");
    let events = parse_sse_events(&out, false);
    assert!(
        events.is_empty(),
        "bare EOF with only stripped reasoning must emit no placeholder: {events:?}"
    );
}

#[test]
fn stripper_sse_stripped_zero_never_adds_placeholder() {
    let m = message_item("msg_only", "ok");
    let raw = format!(
        "{}{}{}",
        sse_block(
            "response.output_item.added",
            json!({"type": "response.output_item.added", "sequence_number": 0, "output_index": 0, "item": m})
        ),
        sse_block(
            "response.output_item.done",
            json!({"type": "response.output_item.done", "sequence_number": 1, "output_index": 0, "item": m})
        ),
        sse_block(
            "response.completed",
            json!({"type": "response.completed", "sequence_number": 2, "response": {"id": "r0", "status": "completed", "output": [m]}})
        )
    );
    let out = run_chunked(raw.as_bytes(), 1, "text/event-stream");
    let events = parse_sse_events(&out, false);
    assert_eq!(events.len(), 3);
    assert_eq!(events[0].1["item"]["id"], json!("msg_only"));
    assert_eq!(
        events[2].1["response"]["output"][0]["id"],
        json!("msg_only")
    );
}

#[test]
fn stripper_sse_crlf_multiline_data_and_orphan_event_handling() {
    let m = message_item("msg_c", "hi");
    let mut raw = String::from("event: response.reasoning_summary_part.done\r\n\r\n");
    raw.push_str(": ping keepalive\r\n\r\n");
    // Multi-line data split mid-JSON for a kept message added event
    let msg_json = serde_json::to_string(&json!({"type": "response.output_item.added", "sequence_number": 0, "output_index": 0, "item": m})).unwrap();
    let half = msg_json.len() / 2;
    raw.push_str(&format!(
        "event: response.output_item.added\r\ndata: {}\r\ndata: {}\r\n\r\n",
        &msg_json[..half],
        &msg_json[half..]
    ));
    raw.push_str(&sse_block("response.output_item.done", json!({"type": "response.output_item.done", "sequence_number": 1, "output_index": 0, "item": m})).replace('\n', "\r\n"));
    raw.push_str(&sse_block("response.completed", json!({"type": "response.completed", "sequence_number": 2, "response": {"id": "rc", "status": "completed", "output": [m]}})).replace('\n', "\r\n"));

    let out = run_chunked(raw.as_bytes(), 9, "text/event-stream");
    let text = String::from_utf8(out.clone()).unwrap();
    assert!(
        text.contains(": ping keepalive\r\n\r\n"),
        "pure comment keepalive preserved: {text:?}"
    );
    assert!(
        !text.contains("response.reasoning_summary_part.done"),
        "orphan event dropped: {text}"
    );
    let events = parse_sse_events(&out, true);
    assert_sequence_contiguous(&events);
    assert_eq!(events.len(), 3);
    assert_eq!(events[0].1["item"]["id"], json!("msg_c"));
}

#[test]
fn stripper_crlf_all_reasoning_placeholder_preserves_crlf() {
    let r = reasoning_item("rs_crlf");
    let raw = format!(
        "{}{}",
        sse_block("response.output_item.added", json!({"type": "response.output_item.added", "sequence_number": 0, "output_index": 0, "item": r})),
        sse_block("response.completed", json!({"type": "response.completed", "sequence_number": 1, "response": {"id": "rc2", "status": "completed", "output": [r]}}))
    ).replace('\n', "\r\n");
    let out = run_chunked(raw.as_bytes(), 17, "text/event-stream");
    let events = parse_sse_events(&out, true);
    assert_sequence_contiguous(&events);
    assert_eq!(events.len(), 7);
}

#[test]
fn nonstream_json_strips_reasoning_preserves_truth_and_writes_placeholder() {
    let input = json!({
        "id": "resp_ns_1",
        "object": "response",
        "created_at": 1700000999,
        "status": "completed",
        "model": "upstream-real-model",
        "output": [
            reasoning_item("rs_n1"),
            message_item("msg_n1", "visible answer"),
            reasoning_item("rs_n2")
        ],
        "usage": {"input_tokens": 20, "output_tokens": 77, "total_tokens": 97}
    });
    let out = strip_reasoning_in_responses_json(&serde_json::to_vec(&input).unwrap());
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["status"], json!("completed"));
    assert_eq!(v["model"], json!("upstream-real-model"));
    assert_eq!(v["output"].as_array().unwrap().len(), 1);
    assert_eq!(v["output"][0]["id"], json!("msg_n1"));
    assert_eq!(v["usage"]["output_tokens"], json!(77));
    assert!(v["usage"].get("output_tokens_details").is_none());

    // All reasoning + completed -> minimal " " message item
    let all_r = json!({
        "id": "resp_ns_2", "object": "response", "created_at": 1700000999,
        "status": "completed", "output": [reasoning_item("rs_only1")],
        "usage": {"input_tokens": 3, "output_tokens": 99, "total_tokens": 102}
    });
    let out = strip_reasoning_in_responses_json(&serde_json::to_vec(&all_r).unwrap());
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["status"], json!("completed"));
    assert_eq!(v["output"].as_array().unwrap().len(), 1);
    assert_eq!(v["output"][0]["type"], json!("message"));
    assert_eq!(v["output"][0]["status"], json!("completed"));
    assert_eq!(v["output"][0]["content"][0]["text"], json!(" "));
    assert_eq!(v["usage"]["output_tokens"], json!(99));

    // All reasoning + incomplete -> status/incomplete_details unchanged, item status incomplete
    let inc_r = json!({
        "id": "resp_ns_3", "object": "response", "created_at": 1700000999,
        "status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"},
        "output": [reasoning_item("rs_inc1")],
        "usage": {"input_tokens": 3, "output_tokens": 50, "total_tokens": 53, "output_tokens_details": {"reasoning_tokens": 45}}
    });
    let out = strip_reasoning_in_responses_json(&serde_json::to_vec(&inc_r).unwrap());
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["status"], json!("incomplete"));
    assert_eq!(
        v["incomplete_details"]["reason"],
        json!("max_output_tokens")
    );
    assert_eq!(v["output"][0]["status"], json!("incomplete"));
    assert_eq!(v["output"][0]["content"][0]["text"], json!(" "));
    assert_eq!(
        v["usage"]["output_tokens_details"]["reasoning_tokens"],
        json!(45)
    );

    // Failed response with error -> never fake placeholder or clear error
    let failed = json!({
        "id": "resp_ns_f", "object": "response", "status": "failed",
        "error": {"code": "rate_limit_exceeded", "message": "quota exceeded"},
        "output": [reasoning_item("rs_f1")]
    });
    let failed_bytes = serde_json::to_vec(&failed).unwrap();
    let out = strip_reasoning_in_responses_json(&failed_bytes);
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["status"], json!("failed"));
    assert_eq!(v["error"]["code"], json!("rate_limit_exceeded"));
    assert_eq!(v["error"]["message"], json!("quota exceeded"));
    assert!(
        v["output"].as_array().unwrap().is_empty(),
        "failed response never gets placeholder"
    );

    // No reasoning -> byte-identical passthrough
    let clean = json!({
        "id": "resp_clean", "status": "completed",
        "output": [message_item("msg_c1", "clean")]
    });
    let clean_bytes = serde_json::to_vec(&clean).unwrap();
    assert_eq!(strip_reasoning_in_responses_json(&clean_bytes), clean_bytes);

    // Non-SSE ResponsesReasoningStripper mode agrees
    let mut s = ResponsesReasoningStripper::new("application/json");
    assert!(s.feed(&serde_json::to_vec(&input).unwrap()).is_empty());
    let out = s.flush();
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["output"].as_array().unwrap().len(), 1);
    assert_eq!(v["output"][0]["id"], json!("msg_n1"));
}

#[test]
fn nonstream_json_failed_status_strips_reasoning_without_placeholder_or_status_change() {
    let raw = serde_json::json!({
        "id": "resp_failed_ns",
        "object": "response",
        "status": "failed",
        "model": "up-model",
        "output": [{"type": "reasoning", "id": "rs_1", "summary": []}],
        "error": {"code": "rate_limit_exceeded", "message": "real rate limit"},
        "usage": {"input_tokens": 5, "output_tokens": 7, "total_tokens": 12}
    })
    .to_string();
    let out: serde_json::Value =
        serde_json::from_slice(&strip_reasoning_in_responses_json(raw.as_bytes())).unwrap();
    assert_eq!(out["status"], serde_json::json!("failed"));
    assert_eq!(
        out["error"]["code"],
        serde_json::json!("rate_limit_exceeded")
    );
    assert_eq!(
        out["error"]["message"],
        serde_json::json!("real rate limit")
    );
    assert_eq!(out["output"], serde_json::json!([]));
    assert_eq!(out["usage"]["output_tokens"], serde_json::json!(7));
}
