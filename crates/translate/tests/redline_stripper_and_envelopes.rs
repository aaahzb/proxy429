//! Red-line invisibility regressions for thinking stripping, envelopes and model echo.

use serde_json::{json, Map, Value};

use p429_translate::{
    anthropic_to_responses_object_opt, build_tool_registry, decode_search_envelope,
    decode_thinking_envelope, encode_search_envelope, encode_thinking_envelope,
    extract_upstream_error, SearchTriple, ThinkingStripper, TranslatingWriter,
};

fn assert_sse_blocks_well_paired(text: &str) {
    for blk in text.split("\n\n") {
        if blk.trim().is_empty() {
            continue;
        }
        let has_event = blk.lines().any(|l| l.starts_with("event:"));
        let data_lines: Vec<&str> = blk.lines().filter(|l| l.starts_with("data:")).collect();
        assert!(
            !has_event || !data_lines.is_empty(),
            "SSE block has event: without data:: {blk}"
        );
        if !data_lines.is_empty() {
            let payload = data_lines
                .iter()
                .map(|l| l[5..].trim_start())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                serde_json::from_str::<Value>(&payload).is_ok(),
                "SSE data payload is not valid JSON: {payload:?} in block {blk:?}"
            );
        }
    }
}

#[test]
fn redline_stripper_never_emits_orphan_event_lines() {
    let input = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"model\":\"up-m\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"private reasoning\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig123\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"visible answer\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":9}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );

    for chunk_size in [1usize, 2, 7, 13, 64, 4096] {
        let mut s = ThinkingStripper::new("text/event-stream; charset=utf-8");
        let mut all = Vec::new();
        for ch in input.as_bytes().chunks(chunk_size) {
            all.extend_from_slice(&s.feed(ch));
        }
        all.extend_from_slice(&s.flush());
        let text = String::from_utf8(all).unwrap();
        assert_sse_blocks_well_paired(&text);
        assert!(
            !text.contains("thinking")
                && !text.contains("signature_delta")
                && !text.contains("sig123"),
            "thinking content leaked for chunk_size {chunk_size}: {text}"
        );
        assert!(text.contains("visible answer"), "text lost: {text}");
        let mut indices: Vec<i64> = Vec::new();
        for line in text.lines() {
            if let Some(d) = line.strip_prefix("data:") {
                let v: Value = serde_json::from_str(d.trim()).unwrap();
                if v.get("type")
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .starts_with("content_block_")
                {
                    indices.push(v["index"].as_i64().unwrap());
                }
            }
        }
        assert_eq!(
            indices,
            vec![0, 0, 0],
            "kept text block events must all have contiguous index 0 for chunk {chunk_size}: {indices:?}"
        );
    }
}

#[test]
fn redline_stripper_all_thinking_emits_minimal_text_block() {
    let input = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m2\",\"model\":\"up-m\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"only thoughts\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":20}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    let mut s = ThinkingStripper::new("text/event-stream");
    let mut all = s.feed(input.as_bytes());
    all.extend_from_slice(&s.flush());
    let text = String::from_utf8(all).unwrap();
    assert_sse_blocks_well_paired(&text);
    assert!(!text.contains("only thoughts") && !text.contains("thinking_delta"));
    assert!(
        text.contains("\"type\":\"text\""),
        "expected synthetic text block: {text}"
    );
    assert!(
        text.contains("\"text\":\" \""),
        "expected minimal non-empty text delta: {text}"
    );
    let md_pos = text.find("event: message_delta").unwrap();
    let ms_pos = text.find("event: message_stop").unwrap();
    let cb_start_pos = text.find("event: content_block_start").unwrap();
    assert!(
        cb_start_pos < md_pos && md_pos < ms_pos,
        "synthetic text block must appear before message_delta/message_stop: {text}"
    );
    assert_eq!(s.stripped, 1);
}

#[test]
fn redline_stripper_nonstream_json_keeps_nonempty_content() {
    let mut s = ThinkingStripper::new("application/json");
    let body = br#"{"id":"msg_x","type":"message","model":"up-m","content":[{"type":"thinking","thinking":"hmm","signature":"s"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":8}}"#;
    assert!(s.feed(body).is_empty());
    let out = s.flush();
    let v: Value = serde_json::from_slice(&out).unwrap();
    let content = v["content"].as_array().expect("content array");
    assert_eq!(
        content.len(),
        1,
        "all-thinking stripped JSON must keep a non-empty content item"
    );
    assert_eq!(content[0]["type"], json!("text"));
    assert_eq!(content[0]["text"], json!(" "));
    assert_eq!(v["stop_reason"], json!("end_turn"));
    assert_eq!(v["usage"]["output_tokens"], json!(8));
}

#[test]
fn redline_envelopes_are_plain_base64url_and_decode_legacy() {
    let think_blk: Map<String, Value> =
        json!({"type":"thinking","thinking":"hello <world>","signature":"sig-abc"})
            .as_object()
            .unwrap()
            .clone();
    let enc = encode_thinking_envelope(&think_blk);
    assert!(!enc.contains("p429") && !enc.contains("proxy429") && !enc.contains(':'));
    let decoded = decode_thinking_envelope(&enc).expect("bare envelope decodes");
    assert_eq!(decoded["thinking"], json!("hello <world>"));
    let legacy_enc = format!("p429-ant-thinking-v1:{enc}");
    let legacy_dec =
        decode_thinking_envelope(&legacy_enc).expect("legacy prefixed envelope still decodes");
    assert_eq!(legacy_dec["signature"], json!("sig-abc"));

    let tri = SearchTriple::new(
        "https://api.example.com/coding/",
        "up-search-m",
        "sk-test-key",
    );
    let use_b: Map<String, Value> = json!({"type":"server_tool_use","id":"srvtoolu_9","name":"web_search","input":{"query":"weather"}})
        .as_object()
        .unwrap()
        .clone();
    let res_b: Map<String, Value> = json!({"type":"web_search_tool_result","tool_use_id":"srvtoolu_9","content":[{"type":"web_search_result","title":"W","url":"https://example.com/w","page_age":null}]})
        .as_object()
        .unwrap()
        .clone();
    let senc = encode_search_envelope(Some(&tri), Some(&use_b), Some(&res_b));
    assert!(!senc.contains("p429") && !senc.contains("proxy429") && !senc.contains(':'));
    let (_, blocks, _) =
        decode_search_envelope(&senc, tri.mask()).expect("bare search envelope decodes");
    assert_eq!(blocks.len(), 2);
    let legacy_senc = format!("p429-ant-search-v2:{senc}");
    let (_, lblocks, _) =
        decode_search_envelope(&legacy_senc, tri.mask()).expect("legacy search envelope decodes");
    assert_eq!(lblocks.len(), 2);
}

#[test]
fn redline_anthropic_to_responses_object_uses_client_model_and_nonempty_strip_output() {
    let reg = build_tool_registry(&[]);
    let msg: Map<String, Value> = json!({
        "id":"msg_m",
        "type":"message",
        "model":"upstream-secret-deployment-name",
        "stop_reason":"end_turn",
        "content":[{"type":"thinking","thinking":"hidden","signature":"sig"}],
        "usage":{"input_tokens":5,"output_tokens":12}
    })
    .as_object()
    .unwrap()
    .clone();
    let out = anthropic_to_responses_object_opt(&msg, "client-model-alias", Some(&reg), None, true);
    assert_eq!(out["model"], json!("client-model-alias"));
    assert_eq!(out["status"], json!("completed"));
    assert!(out["created_at"].as_i64().unwrap_or(0) > 1_700_000_000);
    let output = out["output"].as_array().unwrap();
    assert_eq!(
        output.len(),
        1,
        "strip_thinking on all-thinking message must still emit a message item"
    );
    assert_eq!(output[0]["type"], json!("message"));
    assert_eq!(output[0]["content"][0]["type"], json!("output_text"));
    assert_eq!(output[0]["content"][0]["text"], json!(" "));
}

#[test]
fn redline_translated_writers_accept_crlf_sse_in_all_chunk_sizes() {
    use http::header::CONTENT_TYPE;
    use http::HeaderValue;
    use p429_translate::{ChatTranslatingWriter, TranslatingWriter};

    let sse_lf = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_crlf\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-model\",\"content\":[],\"usage\":{\"input_tokens\":4,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello CRLF\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    let sse_crlf = sse_lf.replace("\n", "\r\n");

    for chunk_size in [1usize, 7, 4096] {
        // Responses writer (stream + non-stream)
        for client_stream in [true, false] {
            let mut tw = TranslatingWriter::new(client_stream, "client-resp-model", None);
            tw.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
            tw.set_status(200);
            let bytes = sse_crlf.as_bytes();
            for c in bytes.chunks(chunk_size) {
                tw.write(c);
            }
            tw.finish();
            let out = String::from_utf8(tw.take_pending_bytes()).expect("utf8");
            if client_stream {
                assert!(
                    out.contains("event: response.completed"),
                    "chunk={chunk_size} crlf stream missing response.completed: {out}"
                );
                assert!(
                    !out.contains("response.failed"),
                    "chunk={chunk_size} crlf stream failed: {out}"
                );
                assert!(out.contains("Hello CRLF"), "crlf text missing: {out}");
            } else {
                let v: Value = serde_json::from_str(&out).expect("non-stream JSON");
                assert_eq!(
                    v["status"],
                    json!("completed"),
                    "chunk={chunk_size} crlf non-stream: {v}"
                );
                assert_eq!(v["model"], json!("client-resp-model"));
                assert_eq!(v["output"][0]["content"][0]["text"], json!("Hello CRLF"));
            }
        }

        // Chat writer (stream + non-stream)
        for client_stream in [true, false] {
            let mut cw = ChatTranslatingWriter::new(client_stream, true, "client-chat-model");
            cw.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
            cw.set_status(200);
            let bytes = sse_crlf.as_bytes();
            for c in bytes.chunks(chunk_size) {
                cw.write(c);
            }
            cw.finish();
            let out = String::from_utf8(cw.take_pending_bytes()).expect("utf8");
            if client_stream {
                assert!(
                    out.contains("Hello CRLF"),
                    "chat crlf stream missing text: {out}"
                );
                assert!(
                    out.contains("data: [DONE]"),
                    "chat crlf stream missing [DONE]: {out}"
                );
                assert!(
                    !out.contains("\"error\":{"),
                    "chat crlf stream emitted error: {out}"
                );
            } else {
                let v: Value = serde_json::from_str(&out).expect("chat non-stream JSON");
                assert_eq!(
                    v["choices"][0]["message"]["content"],
                    json!("Hello CRLF"),
                    "chunk={chunk_size}: {v}"
                );
                assert_eq!(v["choices"][0]["finish_reason"], json!("stop"));
            }
        }
    }
}

#[test]
fn redline_chat_stream_error_is_openai_four_key_json() {
    use http::header::CONTENT_TYPE;
    use http::HeaderValue;
    use p429_translate::ChatTranslatingWriter;

    let mut cw = ChatTranslatingWriter::new(true, false, "client-m");
    cw.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    cw.set_status(200);
    let ev = "event: error\r\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"too fast\"}}\r\n\r\n";
    for c in ev.as_bytes().chunks(3) {
        cw.write(c);
    }
    cw.finish();
    let out = String::from_utf8(cw.take_pending_bytes()).unwrap();
    let mut found = false;
    for line in out.lines() {
        if let Some(d) = line.strip_prefix("data: ") {
            if let Ok(v) = serde_json::from_str::<Value>(d) {
                if let Some(err) = v.get("error") {
                    found = true;
                    let keys: std::collections::BTreeSet<&str> = err
                        .as_object()
                        .unwrap()
                        .keys()
                        .map(|s| s.as_str())
                        .collect();
                    assert_eq!(
                        keys.into_iter().collect::<Vec<_>>(),
                        vec!["code", "message", "param", "type"]
                    );
                    assert_eq!(err["code"], json!("rate_limit_exceeded"));
                    assert_eq!(err["message"], json!("too fast"));
                    assert_eq!(err["param"], Value::Null);
                    assert_eq!(err["type"], json!("rate_limit_error"));
                }
            }
        }
    }
    assert!(found, "no error JSON found in chat stream output: {out}");
}

#[test]
fn redline_guard_replacement_id_has_no_guard_marker() {
    use p429_translate::TranslatingWriter;

    let mut tw = TranslatingWriter::new(false, "client-model", None);
    tw.arm_search_guard("fixed fallback text", |_n| {});
    let resp = json!({
        "id": "resp_test123",
        "object": "response",
        "status": "incomplete",
        "model": "client-model",
        "output": [],
    });
    let out = tw.guard_body(resp.as_object().unwrap().clone(), b"{}");
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["status"], json!("completed"));
    let id = v["output"][0]["id"].as_str().unwrap_or("");
    assert!(id.starts_with("msg_"), "unexpected id prefix: {id}");
    assert!(
        !id.contains("_guard") && !id.contains("p429") && !id.contains("proxy"),
        "guard marker leaked in item id: {id}"
    );
}

#[test]
fn redline_stripper_flattens_multiline_data_and_drops_orphan_event() {
    let sse = concat!(
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\ndata: \"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"secret\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\ndata: \"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":3}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    let mut s = ThinkingStripper::new("text/event-stream");
    let mut out = Vec::new();
    for chunk in sse.as_bytes().chunks(3) {
        out.extend_from_slice(&s.feed(chunk));
    }
    out.extend_from_slice(&s.flush());
    let text = String::from_utf8(out).unwrap();
    assert_sse_blocks_well_paired(&text);
    for blk in text.split("\n\n").filter(|b| !b.trim().is_empty()) {
        let datas: Vec<&str> = blk.lines().filter(|l| l.starts_with("data:")).collect();
        assert!(datas.len() <= 1, "multi-line data block emitted: {blk}");
        if let Some(d) = datas.first() {
            let v: Value =
                serde_json::from_str(d[5..].trim()).expect("data must be single-line JSON");
            if v.get("type").and_then(|t| t.as_str()) == Some("content_block_start") {
                let bt = v["content_block"]["type"].as_str().unwrap_or("");
                assert_ne!(bt, "thinking");
            }
            if let Some(idx) = v.get("index").and_then(|i| i.as_u64()) {
                assert_eq!(idx, 0, "kept block index must be renumbered to 0: {blk}");
            }
        }
    }
    assert!(
        !text.contains("secret") && !text.contains("thinking_delta"),
        "{text}"
    );
    assert!(
        text.contains("\"text\":\"hi\""),
        "visible text must survive: {text}"
    );
}

#[test]
fn redline_translated_live_stream_minimal_item_lifecycle_complete() {
    let sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_th\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up\",\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"only thoughts\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    let mut tw = TranslatingWriter::new(true, "client-m", None);
    tw.set_strip_thinking(true);
    tw.set_conv_strip_thinking(true);
    tw.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    tw.set_status(200);
    for chunk in sse.as_bytes().chunks(17) {
        tw.write(chunk);
    }
    tw.finish();

    let body = String::from_utf8(tw.sink().body.clone()).unwrap();
    let mut seqs = Vec::new();
    let mut added: Vec<Value> = Vec::new();
    let mut done: Vec<Value> = Vec::new();
    let mut completed: Vec<Value> = Vec::new();
    for blk in body.replace("\r\n", "\n").split("\n\n") {
        if blk.trim().is_empty() {
            continue;
        }
        for line in blk.lines() {
            if let Some(d) = line.strip_prefix("data: ") {
                let v: Value = serde_json::from_str(d).unwrap();
                seqs.push(v["sequence_number"].as_u64().unwrap());
                match v["type"].as_str().unwrap_or("") {
                    "response.output_item.added" => added.push(v),
                    "response.output_item.done" => done.push(v),
                    "response.completed" => completed.push(v),
                    _ => {}
                }
            }
        }
    }
    let expected_seq: Vec<u64> = (0..seqs.len() as u64).collect();
    assert_eq!(
        seqs, expected_seq,
        "sequence_number must be contiguous: {body}"
    );
    assert_eq!(
        added.len(),
        1,
        "minimal item must emit output_item.added: {body}"
    );
    assert_eq!(
        done.len(),
        1,
        "minimal item must emit output_item.done: {body}"
    );
    assert_eq!(
        completed.len(),
        1,
        "expected one response.completed: {body}"
    );
    assert_eq!(added[0]["output_index"], json!(0));
    let out = &completed[0]["response"]["output"];
    assert_eq!(out.as_array().map(|a| a.len()), Some(1), "{body}");
    assert_eq!(out[0]["id"], added[0]["item"]["id"]);
    assert_eq!(out[0]["status"], json!("completed"));
    assert_eq!(out[0]["content"][0]["text"], json!(" "));
}

#[test]
fn redline_error_pair_normalizes_openai_types_and_codes() {
    let cases = [
        (
            r#"{"error":{"type":"tokens","code":"rate_limit_exceeded","message":"Rate limit"}}"#,
            "rate_limit_error",
            "Rate limit",
        ),
        (
            r#"{"type":"error","code":"rate_limit_exceeded","message":"Rate limit flat"}"#,
            "rate_limit_error",
            "Rate limit flat",
        ),
        (
            r#"{"error":{"type":"invalid_request_error","message":"bad"}}"#,
            "invalid_request_error",
            "bad",
        ),
        (
            r#"{"error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            "overloaded_error",
            "Overloaded",
        ),
        (
            r#"{"error":{"type":"server_error","message":"boom"}}"#,
            "api_error",
            "boom",
        ),
    ];
    for (input, want_type, want_msg) in cases {
        let got = extract_upstream_error(input.as_bytes()).expect("extractable error");
        assert_eq!(got.0, want_type, "input={input}");
        assert_eq!(got.1, want_msg, "input={input}");
    }
}
