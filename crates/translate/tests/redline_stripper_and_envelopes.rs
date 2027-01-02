//! Red-line invisibility regressions for thinking stripping, envelopes and model echo.

use serde_json::{json, Map, Value};

use p429_translate::{
    anthropic_to_responses_object_opt, build_tool_registry, clean_call_id, decode_search_envelope,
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

    assert_eq!(
        cw.sink().status,
        429,
        "pre-start stream error before any SSE bytes must return real HTTP 429, got body: {}",
        String::from_utf8_lossy(&cw.sink().body)
    );
    assert_eq!(
        cw.sink()
            .headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/json"),
        "pre-start stream error must carry Content-Type application/json (never text/event-stream)"
    );
    assert_eq!(
        cw.sink().head_writes,
        vec![429],
        "HTTP 200 text/event-stream head must never be committed for pre-start error"
    );
    assert!(!cw.head_written, "tw/cw head_written must remain false");
    let raw = String::from_utf8(cw.sink().body.clone()).expect("utf8 error body");
    assert!(
        !raw.contains("data:") && !raw.contains("event:") && !raw.contains("text/event-stream"),
        "error body must contain zero SSE lines or frames: {raw:?}"
    );
    let v: Value = serde_json::from_str(raw.trim_end_matches('\n')).expect("valid JSON body");
    let top = v.as_object().expect("top-level JSON object");
    assert_eq!(top.len(), 1, "only error key expected at top level: {v}");
    let err = v["error"].as_object().expect("error object");
    let mut keys: Vec<&str> = err.keys().map(|s| s.as_str()).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["code", "message", "param", "type"]);
    assert_eq!(err["code"], json!("rate_limit_exceeded"));
    assert_eq!(err["message"], json!("too fast"));
    assert_eq!(err["param"], Value::Null);
    assert_eq!(err["type"], json!("rate_limit_error"));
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

fn assert_hex_suffix_id(id: &str, prefix: &str) {
    assert!(
        id.starts_with(prefix) && id.len() == prefix.len() + 24,
        "id {id:?} must have prefix {prefix} and 24-hex suffix"
    );
    let suffix = &id[prefix.len()..];
    assert!(
        suffix.bytes().all(|b| b.is_ascii_hexdigit()),
        "id {id:?} suffix must be pure hex (no underscores or upstream fragments)"
    );
}

fn parse_sse_frames(text: &str) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for blk in text.replace("\r\n", "\n").split("\n\n") {
        let mut ev = String::new();
        let mut data = Vec::new();
        for line in blk.lines() {
            if let Some(e) = line.strip_prefix("event:") {
                ev = e.trim().to_string();
            } else if let Some(d) = line.strip_prefix("data:") {
                data.push(d.strip_prefix(' ').unwrap_or(d).to_string());
            }
        }
        if data.is_empty() {
            continue;
        }
        let joined = data.join("\n");
        if joined == "[DONE]" {
            continue;
        }
        let v: Value = serde_json::from_str(&joined)
            .unwrap_or_else(|e| panic!("SSE data must be valid single-event JSON: {joined} ({e})"));
        out.push((ev, v));
    }
    out
}

fn thinking_only_sse(output_tokens: i64) -> String {
    format!(
        concat!(
            "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_think_only_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-secret-model\",\"content\":[],\"usage\":{{\"input_tokens\":11,\"output_tokens\":1}}}}}}\n\n",
            "event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}}}\n\n",
            "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"thinking_delta\",\"thinking\":\"secret reasoning only\"}}}}\n\n",
            "event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":{}}}}}\n\n",
            "event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
        ),
        output_tokens
    )
}

fn thinking_then_text_sse(output_tokens: i64, stop_reason: &str) -> String {
    format!(
        concat!(
            "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_mix_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-secret-model\",\"content\":[],\"usage\":{{\"input_tokens\":11,\"output_tokens\":1}}}}}}\n\n",
            "event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}}}\n\n",
            "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"thinking_delta\",\"thinking\":\"internal plan\"}}}}\n\n",
            "event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":1,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n",
            "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":1,\"delta\":{{\"type\":\"text_delta\",\"text\":\"visible answer\"}}}}\n\n",
            "event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":1}}\n\n",
            "event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{stop_reason}\"}},\"usage\":{{\"output_tokens\":{output_tokens}}}}}\n\n",
            "event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
        ),
        stop_reason = stop_reason,
        output_tokens = output_tokens
    )
}

#[test]
fn redline_clean_openai_lane_ids_and_deterministic_call_ids() {
    let tools = vec![
        json!({"type": "function", "name": "get_weather", "description": "w", "parameters": {"type": "object"}}),
        json!({"type": "function", "name": "get_time", "description": "t", "parameters": {"type": "object"}}),
    ];
    let reg = build_tool_registry(&tools);
    let msg: Map<String, Value> = serde_json::from_value(json!({
        "id": "msg_upstream_secret_9",
        "type": "message",
        "role": "assistant",
        "model": "up-secret-model",
        "stop_reason": "tool_use",
        "content": [
            {"type": "thinking", "thinking": "plan", "signature": "sig1"},
            {"type": "text", "text": "calling tools"},
            {"type": "tool_use", "id": "toolu_secret_1", "name": "get_weather", "input": {"city": "GZ"}},
            {"type": "tool_use", "id": "toolu_second_2", "name": "get_time", "input": {}}
        ],
        "usage": {"input_tokens": 10, "output_tokens": 20}
    }))
    .unwrap();

    let out1 = anthropic_to_responses_object_opt(&msg, "client-resp", Some(&reg), None, false);
    let out2 = anthropic_to_responses_object_opt(&msg, "client-resp", Some(&reg), None, false);
    assert_eq!(
        Value::Object(out1.clone())["output"],
        Value::Object(out2)["output"],
        "translated output IDs must be deterministic across runs"
    );
    assert_hex_suffix_id(obj_str_m(&out1, "id"), "resp_");
    let output = out1["output"].as_array().expect("output array");
    assert_eq!(
        output.len(),
        4,
        "thinking + text + 2 tools = 4 items: {output:?}"
    );
    let mut seen_ids = std::collections::BTreeSet::new();
    for it in output {
        let ty = it["type"].as_str().unwrap_or("");
        let id = it["id"].as_str().unwrap_or("");
        assert!(
            seen_ids.insert(id.to_string()),
            "item IDs must be unique: {id}"
        );
        match ty {
            "reasoning" => assert_hex_suffix_id(id, "rs_"),
            "message" => assert_hex_suffix_id(id, "msg_"),
            "function_call" => {
                assert_hex_suffix_id(id, "fc_");
                let call_id = it["call_id"].as_str().unwrap_or("");
                assert_hex_suffix_id(call_id, "call_");
                assert_eq!(
                    &id[3..],
                    &call_id[5..],
                    "function_call item id hex suffix must derive from its call_id"
                );
            }
            other => panic!("unexpected output item type {other}"),
        }
    }

    // DSML leaked tool markup recovery must also mint clean call_<hex24> and fc_<hex24> IDs.
    let dsml_msg: Map<String, Value> = serde_json::from_value(json!({
        "id": "msg_dsml_1",
        "type": "message",
        "role": "assistant",
        "model": "up-secret-model",
        "stop_reason": "end_turn",
        "content": [{
            "type": "text",
            "text": "<｜｜DSML｜｜ calls>\n<｜｜DSML｜｜ invoke name=\"get_weather\">\n<｜｜DSML｜｜ parameter name=\"city\" string=\"true\">广州</｜｜DSML｜｜ parameter>\n</｜｜DSML｜｜ invoke>\n</｜｜DSML｜｜ calls>"
        }],
        "usage": {"input_tokens": 8, "output_tokens": 30}
    }))
    .unwrap();
    let d1 = anthropic_to_responses_object_opt(&dsml_msg, "client-resp", Some(&reg), None, false);
    let d2 = anthropic_to_responses_object_opt(&dsml_msg, "client-resp", Some(&reg), None, false);
    assert_eq!(
        d1["output"], d2["output"],
        "DSML recovered call IDs must be deterministic"
    );
    let dout = d1["output"].as_array().expect("dsml output array");
    let fc = dout
        .iter()
        .find(|it| it["type"] == json!("function_call"))
        .expect("DSML recovery produced a function_call item");
    let dcid = fc["call_id"].as_str().unwrap_or("");
    assert_hex_suffix_id(dcid, "call_");
    assert_hex_suffix_id(fc["id"].as_str().unwrap_or(""), "fc_");
    assert_eq!(&fc["id"].as_str().unwrap()[3..], &dcid[5..]);

    // Chat lane must emit clean chatcmpl-<hex> and tool_calls[].id call_<hex>, never toolu_*.
    let chat_sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_secret_chat\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-secret\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_chat_99\",\"name\":\"get_weather\",\"input\":{}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"city\\\":\\\"GZ\\\"}\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":12}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let run_chat = || {
        let mut tw = p429_translate::ChatTranslatingWriter::new(false, true, "client-chat");
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.write(chat_sse.as_bytes());
        tw.finish();
        assert_eq!(tw.sink().status, 200);
        let v: Value = serde_json::from_slice(&tw.sink().body).expect("chat completion JSON");
        (v["id"].as_str().unwrap().to_string(), v)
    };
    let (cid1, v1) = run_chat();
    let (cid2, v2) = run_chat();
    assert_eq!(cid1, cid2, "chat completion id must be deterministic");
    assert_eq!(v1["choices"], v2["choices"]);
    assert_hex_suffix_id(&cid1, "chatcmpl-");
    let tc0 = &v1["choices"][0]["message"]["tool_calls"][0];
    assert_hex_suffix_id(tc0["id"].as_str().unwrap_or(""), "call_");
    assert_eq!(tc0["id"], json!(clean_call_id("toolu_chat_99", "fallback")));
}

fn obj_str_m<'a>(m: &'a Map<String, Value>, k: &str) -> &'a str {
    m.get(k).and_then(|v| v.as_str()).unwrap_or("")
}

#[test]
fn redline_strip_thinking_usage_omits_zero_reasoning_and_minimal_space_placeholder() {
    let u_no_detail: Map<String, Value> = serde_json::from_value(
        json!({"input_tokens": 10, "cache_read_input_tokens": 2, "output_tokens": 57}),
    )
    .unwrap();
    let stripped = p429_translate::build_responses_usage_with_strip(Some(&u_no_detail), true);
    assert_eq!(stripped["output_tokens"], json!(57));
    assert_eq!(stripped["input_tokens"], json!(12));
    assert_eq!(stripped["total_tokens"], json!(69));
    assert!(
        !stripped.contains_key("output_tokens_details"),
        "stripped usage without real thinking_tokens must omit output_tokens_details, got {stripped:?}"
    );
    let unstripped = p429_translate::build_responses_usage_with_strip(Some(&u_no_detail), false);
    assert_eq!(
        unstripped["output_tokens_details"]["reasoning_tokens"],
        json!(0)
    );

    let u_real: Map<String, Value> = serde_json::from_value(json!({
        "input_tokens": 10, "output_tokens": 57,
        "output_tokens_details": {"thinking_tokens": 40}
    }))
    .unwrap();
    let stripped_real = p429_translate::build_responses_usage_with_strip(Some(&u_real), true);
    assert_eq!(
        stripped_real["output_tokens"],
        json!(57),
        "never reduce output_tokens"
    );
    assert_eq!(
        stripped_real["output_tokens_details"]["reasoning_tokens"],
        json!(40),
        "real upstream thinking_tokens reported when upstream supplies it"
    );

    // Non-stream translated Responses: thinking+text strip keeps real output_tokens (57), omits details.
    for (sse, want_text, want_tokens) in [
        (thinking_then_text_sse(57, "end_turn"), "visible answer", 57),
        (thinking_only_sse(42), " ", 42),
    ] {
        let mut tw = TranslatingWriter::new(false, "client-model", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.set_strip_thinking(true);
        tw.set_conv_strip_thinking(true);
        tw.write(sse.as_bytes());
        tw.finish();
        assert_eq!(tw.sink().status, 200);
        let body = String::from_utf8(tw.sink().body.clone()).unwrap();
        assert!(!body.contains("secret reasoning") && !body.contains("internal plan"));
        let v: Value = serde_json::from_slice(&tw.sink().body).expect("responses JSON");
        assert_eq!(v["status"], json!("completed"));
        assert_eq!(v["usage"]["output_tokens"], json!(want_tokens));
        assert!(
            v["usage"].get("output_tokens_details").is_none(),
            "no fabricated reasoning_tokens:0 in stripped usage: {v}"
        );
        let out = v["output"].as_array().expect("output array");
        assert!(out.iter().all(|it| it["type"] != json!("reasoning")));
        let texts: String = out
            .iter()
            .filter(|it| it["type"] == json!("message"))
            .filter_map(|it| it["content"].as_array())
            .flatten()
            .filter_map(|c| c["text"].as_str())
            .collect();
        assert_eq!(
            texts, want_text,
            "expected minimal placeholder or text: {v}"
        );
    }

    // Live SSE all-thinking stripped -> minimal " " item through full lifecycle + real usage.
    {
        let sse = thinking_only_sse(42);
        let mut tw = TranslatingWriter::new(true, "client-model", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.set_strip_thinking(true);
        tw.set_conv_strip_thinking(true);
        tw.write(sse.as_bytes());
        tw.finish();
        let body = String::from_utf8(tw.sink().body.clone()).unwrap();
        assert_sse_blocks_well_paired(&body);
        let evs = parse_sse_frames(&body);
        let names: Vec<&str> = evs.iter().map(|(e, _)| e.as_str()).collect();
        let pos_of = |name: &str| names.iter().position(|n| *n == name);
        let p_added = pos_of("response.output_item.added").expect("output_item.added");
        let p_cp_added = pos_of("response.content_part.added").expect("content_part.added");
        let p_delta = pos_of("response.output_text.delta").expect("output_text.delta");
        let p_txt_done = pos_of("response.output_text.done").expect("output_text.done");
        let p_cp_done = pos_of("response.content_part.done").expect("content_part.done");
        let p_item_done = pos_of("response.output_item.done").expect("output_item.done");
        let p_comp = pos_of("response.completed").expect("response.completed");
        assert!(
            p_added < p_cp_added
                && p_cp_added < p_delta
                && p_delta < p_txt_done
                && p_txt_done < p_cp_done
                && p_cp_done < p_item_done
                && p_item_done < p_comp,
            "minimal item lifecycle must precede terminal in native order: {names:?}"
        );
        let seqs: Vec<i64> = evs
            .iter()
            .map(|(_, v)| v["sequence_number"].as_i64().unwrap())
            .collect();
        assert_eq!(seqs, (0..seqs.len() as i64).collect::<Vec<_>>());
        let term = &evs[p_comp].1;
        assert_eq!(term["response"]["usage"]["output_tokens"], json!(42));
        assert!(term["response"]["usage"]
            .get("output_tokens_details")
            .is_none());
        assert_eq!(
            term["response"]["output"][0]["content"][0]["text"],
            json!(" ")
        );
    }

    // Chat lane: all-thinking stripped -> non-empty " " content, real completion_tokens, no details.
    {
        let sse = thinking_only_sse(42);
        let mut tw = p429_translate::ChatTranslatingWriter::new(false, true, "client-chat");
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.set_strip_thinking(true);
        tw.set_conv_strip_thinking(true);
        tw.write(sse.as_bytes());
        tw.finish();
        assert_eq!(tw.sink().status, 200);
        let v: Value = serde_json::from_slice(&tw.sink().body).expect("chat JSON");
        assert_eq!(v["choices"][0]["finish_reason"], json!("stop"));
        assert_eq!(
            v["choices"][0]["message"]["content"],
            json!(" "),
            "Chat strip-all placeholder must be non-empty space, never empty string: {v}"
        );
        assert!(v["choices"][0]["message"]
            .get("reasoning_content")
            .is_none());
        assert_eq!(v["usage"]["completion_tokens"], json!(42));
        assert!(
            v["usage"].get("completion_tokens_details").is_none(),
            "stripped Chat usage must omit completion_tokens_details when thinking count unknown: {v}"
        );
    }
    {
        let sse = thinking_only_sse(42);
        let mut tw = p429_translate::ChatTranslatingWriter::new(true, true, "client-chat");
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.set_strip_thinking(true);
        tw.set_conv_strip_thinking(true);
        tw.write(sse.as_bytes());
        tw.finish();
        let text = String::from_utf8(tw.sink().body.clone()).unwrap();
        assert!(text.contains("data: [DONE]"));
        let evs = parse_sse_frames(&text);
        let mut pos_space_delta = None;
        let mut pos_finish = None;
        let mut saw_reasoning = false;
        let mut usage_completion = None;
        let mut usage_has_details = true;
        for (i, (_, v)) in evs.iter().enumerate() {
            if v.get("error").is_some() {
                panic!("unexpected error frame in stripped chat stream: {v}");
            }
            if let Some(choices) = v["choices"].as_array() {
                if let Some(ch) = choices.first() {
                    if ch["delta"]["content"].as_str() == Some(" ") {
                        pos_space_delta = Some(i);
                    }
                    if ch["finish_reason"].as_str() == Some("stop") {
                        pos_finish = Some(i);
                    }
                    if ch["delta"].get("reasoning_content").is_some() {
                        saw_reasoning = true;
                    }
                }
            }
            if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
                usage_completion = u["completion_tokens"].as_i64();
                usage_has_details = u.get("completion_tokens_details").is_some();
            }
        }
        assert!(
            !saw_reasoning,
            "stripped thinking must not leak as reasoning_content"
        );
        let ps = pos_space_delta.expect("minimal space delta emitted in streaming chat");
        let pf = pos_finish.expect("stop finish_reason chunk emitted");
        assert!(ps < pf, "space delta must precede finish_reason chunk");
        assert_eq!(usage_completion, Some(42));
        assert!(!usage_has_details);
    }
}

#[test]
fn redline_max_output_tokens_echo_omitted_on_terminal_incomplete_max() {
    use p429_pipeline::{ResponseControl, WriterKind};

    let make_ctrl = || {
        let ctrl = std::sync::Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
        ctrl.set_max_output_tokens_echo(16);
        ctrl
    };

    // Completed responses keep echoing client max_output_tokens in both stream and non-stream modes.
    for client_stream in [false, true] {
        let sse = thinking_then_text_sse(25, "end_turn");
        let mut tw = TranslatingWriter::new(client_stream, "client-resp", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.set_ctrl(make_ctrl());
        tw.write(sse.as_bytes());
        tw.finish();
        let body = String::from_utf8(tw.sink().body.clone()).unwrap();
        if client_stream {
            let evs = parse_sse_frames(&body);
            let names: Vec<&str> = evs.iter().map(|(e, _)| e.as_str()).collect();
            assert_eq!(
                names.first().copied(),
                Some("response.created"),
                "created must be first: {names:?}"
            );
            assert_eq!(
                names.get(1).copied(),
                Some("response.in_progress"),
                "in_progress must follow created on live stream"
            );
            for (ev, v) in &evs {
                if matches!(
                    ev.as_str(),
                    "response.created" | "response.in_progress" | "response.completed"
                ) {
                    assert_eq!(
                        v["response"]["max_output_tokens"],
                        json!(16),
                        "completed/non-terminal response objects echo client max_output_tokens: {v}"
                    );
                }
            }
        } else {
            let v: Value = serde_json::from_slice(&tw.sink().body).unwrap();
            assert_eq!(v["status"], json!("completed"));
            assert_eq!(v["max_output_tokens"], json!(16));
        }
    }

    // Genuine incomplete(max_output_tokens): status/details truthful, small client override NOT written.
    for client_stream in [false, true] {
        let sse = thinking_then_text_sse(99, "max_tokens");
        let mut tw = TranslatingWriter::new(client_stream, "client-resp", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.set_ctrl(make_ctrl());
        tw.write(sse.as_bytes());
        tw.finish();
        let body = String::from_utf8(tw.sink().body.clone()).unwrap();
        if client_stream {
            let evs = parse_sse_frames(&body);
            let term = evs
                .iter()
                .find(|(e, _)| {
                    e.starts_with("response.")
                        && (e == "response.incomplete" || e == "response.completed")
                })
                .expect("terminal response event");
            assert_eq!(
                term.0, "response.incomplete",
                "must emit response.incomplete event"
            );
            assert_eq!(term.1["type"], json!("response.incomplete"));
            assert_eq!(term.1["response"]["status"], json!("incomplete"));
            assert_eq!(
                term.1["response"]["incomplete_details"]["reason"],
                json!("max_output_tokens")
            );
            assert!(
                term.1["response"]
                    .as_object()
                    .unwrap()
                    .get("max_output_tokens")
                    .is_none(),
                "terminal incomplete(max_output_tokens) must not carry client's small 16 override: {term:?}"
            );
            assert_eq!(term.1["response"]["usage"]["output_tokens"], json!(99));
        } else {
            let v: Value = serde_json::from_slice(&tw.sink().body).unwrap();
            assert_eq!(v["status"], json!("incomplete"));
            assert_eq!(
                v["incomplete_details"]["reason"],
                json!("max_output_tokens")
            );
            assert!(
                v.as_object().unwrap().get("max_output_tokens").is_none(),
                "non-stream incomplete(max_output_tokens) must omit small override: {v}"
            );
            assert_eq!(v["usage"]["output_tokens"], json!(99));
        }
    }
}

fn r1_start_block() -> &'static str {
    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_r1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up\",\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\n"
}

fn r1_sink_ct(sink: &p429_translate::BufferSink) -> String {
    sink.headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

fn r1_assert_four_key_error(body: &[u8], want_typ: &str, want_code: Value, want_msg: &str) {
    let v: Value = serde_json::from_slice(body)
        .unwrap_or_else(|e| panic!("body must be valid JSON (not SSE): {e}, body={body:?}"));
    let top = v.as_object().expect("top-level error JSON object");
    assert_eq!(top.len(), 1, "only error key expected: {v}");
    let err = v["error"].as_object().expect("error object");
    let mut keys: Vec<&str> = err.keys().map(|s| s.as_str()).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["code", "message", "param", "type"]);
    assert_eq!(err["type"], json!(want_typ), "error.type mismatch: {v}");
    assert_eq!(err["code"], want_code, "error.code mismatch: {v}");
    assert_eq!(
        err["message"],
        json!(want_msg),
        "error.message mismatch: {v}"
    );
    assert_eq!(err["param"], Value::Null, "error.param must be null: {v}");
}

fn r1_assert_resp_sse_clean(body: &str) -> Vec<(String, Value)> {
    assert_sse_blocks_well_paired(body);
    for blk in body.replace("\r\n", "\n").split("\n\n") {
        if blk.trim().is_empty() {
            continue;
        }
        let data_lines = blk.lines().filter(|l| l.starts_with("data:")).count();
        assert_eq!(
            data_lines, 1,
            "each SSE block must have one data line: {blk}"
        );
    }
    let evs = parse_sse_frames(body);
    assert!(!evs.is_empty(), "expected non-empty Responses SSE: {body}");
    let mut want_seq = Vec::new();
    for (i, (ev, v)) in evs.iter().enumerate() {
        want_seq.push(i as i64);
        assert_eq!(
            v["type"],
            Value::String(ev.clone()),
            "event: name must match data.type: {v}"
        );
    }
    let got_seq: Vec<i64> = evs
        .iter()
        .map(|(_, v)| v["sequence_number"].as_i64().unwrap_or(-1))
        .collect();
    assert_eq!(got_seq, want_seq, "sequence_number must be 0..N contiguous");
    evs
}

fn r1_chat_json_chunks(body: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for line in body.replace("\r\n", "\n").lines() {
        if let Some(d) = line.strip_prefix("data:") {
            let d = d.trim_start();
            if d == "[DONE]" {
                continue;
            }
            let v: Value = serde_json::from_str(d)
                .unwrap_or_else(|e| panic!("chat data must be single-line JSON: {d} ({e})"));
            out.push(v);
        }
    }
    out
}

fn r1_conv_outbox_events(outbox: &[String]) -> Vec<(String, Value)> {
    let joined = outbox.join("");
    r1_assert_resp_sse_clean(&joined)
}

#[test]
fn redline_r1_translate_error_detail_helpers_and_status_mapping() {
    use p429_translate::{
        error_detail_from_map, extract_upstream_error_detail, http_status_for_inband_error,
        openai_response_failed_code, UpstreamErrorDetail,
    };

    let m = |v: Value| v.as_object().unwrap().clone();

    assert_eq!(
        error_detail_from_map(&m(json!({
            "error": {"type": "error", "code": "rate_limit_exceeded", "message": "m", "param": "p"}
        }))),
        Some(UpstreamErrorDetail {
            raw_type: String::new(),
            code: "rate_limit_exceeded".to_string(),
            message: "m".to_string(),
            param: Some(json!("p")),
        })
    );
    assert_eq!(
        error_detail_from_map(&m(json!({
            "error": {"type": "tokens", "message": "", "param": null},
            "message": "outer msg"
        }))),
        Some(UpstreamErrorDetail {
            raw_type: "tokens".to_string(),
            code: String::new(),
            message: "outer msg".to_string(),
            param: None,
        })
    );
    assert_eq!(
        error_detail_from_map(&m(
            json!({"error": "quota exhausted", "code": "insufficient_quota"})
        )),
        Some(UpstreamErrorDetail {
            raw_type: String::new(),
            code: "insufficient_quota".to_string(),
            message: "quota exhausted".to_string(),
            param: None,
        })
    );
    assert_eq!(
        error_detail_from_map(&m(
            json!({"error": "", "message": "fallback", "error_type": "tokens"})
        )),
        Some(UpstreamErrorDetail {
            raw_type: "tokens".to_string(),
            code: String::new(),
            message: "fallback".to_string(),
            param: None,
        })
    );
    assert_eq!(
        error_detail_from_map(&m(json!({"error": 42, "message": "num err", "code": "c"}))),
        Some(UpstreamErrorDetail {
            raw_type: String::new(),
            code: "c".to_string(),
            message: "num err".to_string(),
            param: None,
        })
    );
    assert_eq!(
        error_detail_from_map(&m(json!({
            "type": "error", "code": "rate_limit_exceeded", "message": "Rate limit flat"
        }))),
        Some(UpstreamErrorDetail {
            raw_type: String::new(),
            code: "rate_limit_exceeded".to_string(),
            message: "Rate limit flat".to_string(),
            param: None,
        })
    );
    assert_eq!(
        error_detail_from_map(&m(json!({
            "response": {"error": {"code": "insufficient_quota", "message": "nested q"}}
        }))),
        Some(UpstreamErrorDetail {
            raw_type: String::new(),
            code: "insufficient_quota".to_string(),
            message: "nested q".to_string(),
            param: None,
        })
    );
    assert_eq!(
        error_detail_from_map(&m(
            json!({"response": {"error": "", "message": "resp fallback"}})
        ))
        .unwrap()
        .message,
        "resp fallback"
    );
    assert_eq!(error_detail_from_map(&m(json!({}))), None);
    assert_eq!(error_detail_from_map(&m(json!({"error": null}))), None);
    assert_eq!(error_detail_from_map(&m(json!({"type": "message"}))), None);

    let sse = b"event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"sse err\"}}\n\ndata: [DONE]\n\n";
    assert_eq!(
        extract_upstream_error_detail(sse).unwrap(),
        UpstreamErrorDetail {
            raw_type: "rate_limit_error".to_string(),
            code: String::new(),
            message: "sse err".to_string(),
            param: None,
        }
    );
    let failed_sse = b"data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"insufficient_quota\",\"message\":\"q\"}}}\n\n";
    assert_eq!(
        extract_upstream_error_detail(failed_sse).unwrap(),
        UpstreamErrorDetail {
            raw_type: String::new(),
            code: "insufficient_quota".to_string(),
            message: "q".to_string(),
            param: None,
        }
    );
    assert_eq!(
        extract_upstream_error_detail(br#"{"error":"plain"}"#)
            .unwrap()
            .message,
        "plain"
    );
    assert!(extract_upstream_error_detail(br#"{"type":"message","content":[]}"#).is_none());

    let official = [
        "server_error",
        "rate_limit_exceeded",
        "invalid_prompt",
        "data_residency_mismatch",
        "bio_policy",
        "misalignment_policy_violation",
        "vector_store_timeout",
        "invalid_image",
        "invalid_image_format",
        "invalid_base64_image",
        "invalid_image_url",
        "image_too_large",
        "image_too_small",
        "image_parse_error",
        "image_content_policy_violation",
        "invalid_image_mode",
        "image_file_too_large",
        "unsupported_image_media_type",
        "empty_image_file",
        "failed_to_download_image",
        "image_file_not_found",
    ];
    assert_eq!(official.len(), 21);
    for c in official {
        assert_eq!(
            openai_response_failed_code(c, "", ""),
            c,
            "official Literal code must pass through verbatim: {c}"
        );
    }
    assert_eq!(
        openai_response_failed_code("", "server_error", "api_error"),
        "server_error"
    );
    assert_eq!(
        openai_response_failed_code("", "rate_limit_exceeded", ""),
        "rate_limit_exceeded"
    );
    assert_eq!(
        openai_response_failed_code("insufficient_quota", "", ""),
        "rate_limit_exceeded"
    );
    assert_eq!(
        openai_response_failed_code("", "tokens", "api_error"),
        "rate_limit_exceeded"
    );
    assert_eq!(
        openai_response_failed_code("unknown", "weird", "rate_limit_error"),
        "rate_limit_exceeded"
    );
    assert_eq!(
        openai_response_failed_code("context_length_exceeded", "", ""),
        "invalid_prompt"
    );
    assert_eq!(
        openai_response_failed_code("", "unsupported_parameter", ""),
        "invalid_prompt"
    );
    assert_eq!(
        openai_response_failed_code("bogus_code", "bogus_type", "api_error"),
        "server_error"
    );

    let det = UpstreamErrorDetail {
        code: "invalid_prompt".to_string(),
        ..Default::default()
    };
    assert_eq!(
        http_status_for_inband_error(Some(&det), "invalid_request_error", 429),
        429
    );
    assert_eq!(
        http_status_for_inband_error(Some(&det), "invalid_request_error", 503),
        503
    );
    for (code, raw_type, want_st) in [
        ("rate_limit_exceeded", "", 429u16),
        ("insufficient_quota", "", 429),
        ("tokens", "", 429),
        ("", "rate_limit_error", 429),
        ("invalid_api_key", "", 401),
        ("", "authentication_error", 401),
        ("unauthorized", "", 401),
        ("permission_denied", "", 403),
        ("forbidden", "", 403),
        ("model_not_found", "", 404),
        ("not_found", "", 404),
        ("request_too_large", "", 413),
        ("context_length_exceeded", "", 400),
        ("string_above_max_length", "", 400),
        ("invalid_value", "", 400),
        ("invalid_image_url", "", 400),
        ("image_parse_error", "", 400),
    ] {
        let d = UpstreamErrorDetail {
            code: code.to_string(),
            raw_type: raw_type.to_string(),
            ..Default::default()
        };
        assert_eq!(
            http_status_for_inband_error(Some(&d), "api_error", 200),
            want_st,
            "code={code} raw_type={raw_type}"
        );
    }
    assert_eq!(
        http_status_for_inband_error(None, "rate_limit_error", 200),
        429
    );
    assert_eq!(
        http_status_for_inband_error(None, "overloaded_error", 200),
        503
    );
    assert_eq!(http_status_for_inband_error(None, "unknown_type", 0), 502);
}

#[test]
fn redline_r1_translate_handle_error_flat_and_response_failed_shapes() {
    let cases = [
        (
            "event: error\ndata: {\"type\":\"error\",\"code\":\"rate_limit_exceeded\",\"message\":\"Rate limit flat\"}\n\n",
            "rate_limit_exceeded",
            "Rate limit flat",
        ),
        (
            "event: error\ndata: {\"type\":\"error\",\"error\":\"quota exhausted\"}\n\n",
            "server_error",
            "quota exhausted",
        ),
        (
            "data: {\"error\":{\"type\":\"rate_limit_error\",\"code\":\"rate_limit_exceeded\",\"message\":\"nested\"}}\n\n",
            "rate_limit_exceeded",
            "nested",
        ),
        (
            "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"insufficient_quota\",\"message\":\"quota exhausted\"}}}\n\n",
            "rate_limit_exceeded",
            "quota exhausted",
        ),
        (
            "event: error\ndata: {\"type\":\"error\",\"code\":\"context_length_exceeded\",\"message\":\"too long\"}\n\n",
            "invalid_prompt",
            "too long",
        ),
        (
            "event: error\ndata: {\"type\":\"error\",\"code\":\"invalid_image_url\",\"message\":\"bad image url\"}\n\n",
            "invalid_image_url",
            "bad image url",
        ),
    ];

    for (err_block, want_code, want_msg) in cases {
        let mut tw = TranslatingWriter::new(true, "client-m", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        let sse = format!("{}{}", r1_start_block(), err_block);
        tw.write(sse.as_bytes());
        tw.finish();

        assert_eq!(
            tw.sink().status,
            200,
            "already-started stream keeps HTTP 200"
        );
        assert_eq!(r1_sink_ct(tw.sink()), "text/event-stream");
        let body = String::from_utf8(tw.sink().body.clone()).unwrap();
        let evs = r1_assert_resp_sse_clean(&body);
        let names: Vec<&str> = evs.iter().map(|(e, _)| e.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "response.created",
                "response.in_progress",
                "response.failed"
            ],
            "expected exact 3-event sequence for {err_block}: {body}"
        );
        assert_eq!(evs[2].0, "response.failed");
        assert_eq!(evs[2].1["response"]["status"], json!("failed"));
        assert_eq!(evs[2].1["response"]["model"], json!("client-m"));
        assert_eq!(
            evs[2].1["response"]["error"],
            json!({"code": want_code, "message": want_msg}),
            "response.error must have EXACTLY code+message with real values for {err_block}"
        );
        assert_eq!(tw.conv.error_msg, want_msg);
    }

    for (err_block, want_st, want_typ, want_code, want_msg) in [
        (
            "event: error\ndata: {\"type\":\"error\",\"code\":\"rate_limit_exceeded\",\"message\":\"Rate limit flat\"}\n\n",
            429u16,
            "rate_limit_error",
            json!("rate_limit_exceeded"),
            "Rate limit flat",
        ),
        (
            "data: {\"error\":{\"type\":\"rate_limit_error\",\"code\":\"rate_limit_exceeded\",\"message\":\"nested\"}}\n\n",
            429,
            "rate_limit_error",
            json!("rate_limit_exceeded"),
            "nested",
        ),
        (
            "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"error\":{\"type\":\"rate_limit_error\",\"code\":\"rate_limit_exceeded\",\"message\":\"nested failed\"}}}\n\n",
            429,
            "rate_limit_error",
            json!("rate_limit_exceeded"),
            "nested failed",
        ),
        (
            "event: error\ndata: {\"type\":\"error\",\"error\":\"quota exhausted\"}\n\n",
            502,
            "api_error",
            json!("server_error"),
            "quota exhausted",
        ),
    ] {
        let mut tw = TranslatingWriter::new(false, "client-m", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        let sse = format!("{}{}", r1_start_block(), err_block);
        tw.write(sse.as_bytes());
        tw.finish();
        assert_eq!(tw.sink().status, want_st, "input {err_block}");
        assert_eq!(r1_sink_ct(tw.sink()), "application/json");
        assert_eq!(tw.sink().head_writes, vec![want_st]);
        r1_assert_four_key_error(&tw.sink().body, want_typ, want_code.clone(), want_msg);
        assert_eq!(tw.conv.error_msg, want_msg);

        let mut cw = p429_translate::ChatTranslatingWriter::new(false, true, "client-m");
        cw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        cw.set_status(200);
        cw.write(sse.as_bytes());
        cw.finish();
        assert_eq!(cw.sink().status, want_st, "chat input {err_block}");
        assert_eq!(r1_sink_ct(cw.sink()), "application/json");
        assert_eq!(cw.sink().head_writes, vec![want_st]);
        let raw_chat = String::from_utf8(cw.sink().body.clone()).unwrap();
        assert!(
            !raw_chat.contains("[DONE]") && !raw_chat.contains("chat.completion"),
            "chat non-stream error must not emit SSE or completion: {raw_chat}"
        );
        r1_assert_four_key_error(&cw.sink().body, want_typ, want_code, want_msg);
    }

    use p429_translate::AnthToRespStream;
    let mut conv = AnthToRespStream::new(None, "m", None);
    conv.record_error_only(
        json!({"type": "error", "code": "rate_limit_exceeded", "message": "quiet"})
            .as_object()
            .unwrap(),
    );
    assert_eq!(conv.error_type, "rate_limit_error");
    assert_eq!(conv.error_msg, "quiet");
    assert!(conv.completed);
    assert!(!conv.terminal_emitted);
    assert_eq!(conv.take_outbox(), Vec::<String>::new());
}

#[test]
fn redline_r1_translate_terminal_dedup_stream_and_late_nonstream_error() {
    use p429_translate::{AnthToChatStream, AnthToRespStream, ChatTranslatingWriter};

    let full_ok_resp_sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_t\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up\",\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );

    {
        let late = concat!(
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"late boom\"}}\n\n",
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"second late\"}}\n\n",
        );
        let mut tw = TranslatingWriter::new(true, "client-m", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.write(format!("{full_ok_resp_sse}{late}").as_bytes());
        tw.finish();
        assert_eq!(tw.sink().status, 200);
        assert_eq!(r1_sink_ct(tw.sink()), "text/event-stream");
        let body = String::from_utf8(tw.sink().body.clone()).unwrap();
        let evs = r1_assert_resp_sse_clean(&body);
        let names: Vec<&str> = evs.iter().map(|(e, _)| e.as_str()).collect();
        assert_eq!(names.last().copied(), Some("response.completed"));
        assert_eq!(
            names.iter().filter(|n| **n == "response.completed").count(),
            1
        );
        assert_eq!(
            names
                .iter()
                .filter(|n| **n == "response.incomplete")
                .count(),
            0
        );
        assert_eq!(names.iter().filter(|n| **n == "response.failed").count(), 0);
        assert!(!body.contains("late boom") && !body.contains("second late"));
    }

    {
        let mut conv = AnthToRespStream::new(None, "m", None);
        let start = json!({"type":"message_start","message":{"id":"msg_d","usage":{}}});
        conv.handle_event("message_start", start.as_object().unwrap());
        conv.handle_error(
            json!({"type":"error","error":{"type":"rate_limit_error","message":"first err"}})
                .as_object()
                .unwrap(),
        );
        conv.handle_error(
            json!({"type":"error","error":{"type":"overloaded_error","message":"second err"}})
                .as_object()
                .unwrap(),
        );
        assert_eq!(conv.error_type, "overloaded_error");
        assert_eq!(conv.error_msg, "second err");
        let evs = r1_conv_outbox_events(&conv.take_outbox());
        let names: Vec<&str> = evs.iter().map(|(e, _)| e.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "response.created",
                "response.in_progress",
                "response.failed"
            ]
        );
        assert_eq!(
            evs[2].1["response"]["error"],
            json!({"code": "rate_limit_exceeded", "message": "first err"})
        );

        let mut conv2 = AnthToRespStream::new(None, "m", None);
        conv2.handle_event("message_start", start.as_object().unwrap());
        conv2.handle_event("message_stop", json!({}).as_object().unwrap());
        conv2.handle_error(
            json!({"type":"error","error":{"type":"rate_limit_error","message":"after stop"}})
                .as_object()
                .unwrap(),
        );
        assert_eq!(conv2.error_type, "rate_limit_error");
        let evs2 = r1_conv_outbox_events(&conv2.take_outbox());
        let names2: Vec<&str> = evs2.iter().map(|(e, _)| e.as_str()).collect();
        assert_eq!(
            names2,
            vec![
                "response.created",
                "response.in_progress",
                "response.completed"
            ]
        );
    }

    {
        let sse = concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_e2\",\"usage\":{}}}\n\n",
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"first err\"}}\n\n",
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"second err\"}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        );
        let mut tw = TranslatingWriter::new(true, "client-m", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.write(sse.as_bytes());
        tw.finish();
        let body = String::from_utf8(tw.sink().body.clone()).unwrap();
        let evs = r1_assert_resp_sse_clean(&body);
        let names: Vec<&str> = evs.iter().map(|(e, _)| e.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "response.created",
                "response.in_progress",
                "response.failed"
            ]
        );
        assert_eq!(evs[2].1["response"]["error"]["message"], json!("first err"));
    }

    for include_usage in [false, true] {
        let sse = concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_c\",\"usage\":{\"input_tokens\":2}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
            "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"late chat error\"}}\n\n",
        );
        let mut cw = ChatTranslatingWriter::new(true, include_usage, "client-m");
        cw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        cw.set_status(200);
        cw.write(sse.as_bytes());
        cw.finish();
        assert_eq!(cw.sink().status, 200);
        let body = String::from_utf8(cw.sink().body.clone()).unwrap();
        assert_eq!(
            body.matches("data: [DONE]").count(),
            1,
            "[DONE] must appear once"
        );
        assert!(
            body.trim_end().ends_with("data: [DONE]"),
            "[DONE] must be last"
        );
        let after_done = body.split_once("data: [DONE]").unwrap().1;
        assert!(
            after_done.trim().is_empty() && !after_done.contains("data:"),
            "zero bytes/data frames allowed after [DONE]: {after_done:?}"
        );
        assert!(!body.contains("late chat error"));
        let chunks = r1_chat_json_chunks(&body);
        let finishes: Vec<Value> = chunks
            .iter()
            .filter_map(|c| c["choices"].as_array()?.first())
            .filter(|ch| !ch["finish_reason"].is_null())
            .map(|ch| ch["finish_reason"].clone())
            .collect();
        assert_eq!(
            finishes,
            vec![json!("stop")],
            "exactly one stop finish_reason"
        );
        assert!(chunks.iter().all(|c| c.get("error").is_none()));
    }

    {
        let sse = concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_ce\",\"usage\":{}}}\n\n",
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"e1\"}}\n\n",
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"e2\"}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        );
        let mut cw = ChatTranslatingWriter::new(true, true, "client-m");
        cw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        cw.set_status(200);
        cw.write(sse.as_bytes());
        cw.finish();
        let body = String::from_utf8(cw.sink().body.clone()).unwrap();
        assert_eq!(body.matches("data: [DONE]").count(), 0);
        let chunks = r1_chat_json_chunks(&body);
        let errs: Vec<&Value> = chunks.iter().filter(|c| c.get("error").is_some()).collect();
        assert_eq!(errs.len(), 1, "exactly one error chunk expected: {body}");
        assert_eq!(errs[0]["error"]["message"], json!("e1"));
        assert_eq!(errs[0]["error"]["type"], json!("rate_limit_error"));
        assert_eq!(errs[0]["error"]["code"], json!("rate_limit_exceeded"));
        assert_eq!(errs[0]["error"].as_object().unwrap().keys().len(), 4);
        let non_null_finish = chunks
            .iter()
            .filter_map(|c| c["choices"].as_array())
            .flatten()
            .filter(|ch| !ch["finish_reason"].is_null())
            .count();
        assert_eq!(non_null_finish, 0);
    }

    // Direct AnthToChatStream terminal_emitted guard independent of writer.
    {
        let mut cconv = AnthToChatStream::new(None, "m", false);
        cconv.handle_event(
            "message_start",
            json!({"type":"message_start","message":{"id":"msg_x"}})
                .as_object()
                .unwrap(),
        );
        cconv.handle_event("message_stop", json!({}).as_object().unwrap());
        assert!(cconv.terminal_emitted);
        let before = cconv.take_outbox();
        assert_eq!(before.last().map(String::as_str), Some("data: [DONE]\n\n"));
        cconv.handle_error(
            json!({"type":"error","error":{"type":"rate_limit_error","message":"late"}})
                .as_object()
                .unwrap(),
        );
        assert_eq!(cconv.error_type, "rate_limit_error");
        assert_eq!(cconv.take_outbox(), Vec::<String>::new());
    }

    {
        let late_err = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"late limit\"}}\n\n";
        let sse = format!("{full_ok_resp_sse}{late_err}");
        let mut tw = TranslatingWriter::new(false, "client-m", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.write(sse.as_bytes());
        tw.finish();
        assert_eq!(tw.sink().status, 429);
        assert_eq!(r1_sink_ct(tw.sink()), "application/json");
        assert_eq!(tw.sink().head_writes, vec![429]);
        r1_assert_four_key_error(
            &tw.sink().body,
            "rate_limit_error",
            json!("rate_limit_exceeded"),
            "late limit",
        );

        let mut cw = ChatTranslatingWriter::new(false, true, "client-m");
        cw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        cw.set_status(200);
        cw.write(sse.as_bytes());
        cw.finish();
        assert_eq!(cw.sink().status, 429);
        assert_eq!(r1_sink_ct(cw.sink()), "application/json");
        assert_eq!(cw.sink().head_writes, vec![429]);
        r1_assert_four_key_error(
            &cw.sink().body,
            "rate_limit_error",
            json!("rate_limit_exceeded"),
            "late limit",
        );
    }
}

#[test]
fn redline_r1_translate_finish_buffered_200_rejects_non_message_bodies() {
    use p429_translate::ChatTranslatingWriter;

    let bodies = [
        (
            "{}",
            502u16,
            "api_error",
            json!("server_error"),
            "upstream returned an invalid non-message response",
        ),
        (
            "null",
            502,
            "api_error",
            json!("server_error"),
            "upstream returned an invalid non-message response",
        ),
        (
            "{\"detail\":\"weird\"}",
            502,
            "api_error",
            json!("server_error"),
            "upstream returned an invalid non-message response",
        ),
        (
            "{\"error\":\"rate limit exceeded\"}",
            502,
            "api_error",
            json!("server_error"),
            "rate limit exceeded",
        ),
        (
            "{\"type\":\"error\",\"code\":\"rate_limit_exceeded\",\"message\":\"Rate limit flat\"}",
            429,
            "rate_limit_error",
            json!("rate_limit_exceeded"),
            "Rate limit flat",
        ),
    ];

    for (body, want_st, want_typ, want_code, want_msg) in bodies {
        for client_stream in [false, true] {
            let mut tw = TranslatingWriter::new(client_stream, "client-m", None);
            tw.headers_mut().insert(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_static("application/json"),
            );
            tw.set_status(200);
            tw.write(body.as_bytes());
            tw.finish();
            assert_eq!(
                tw.sink().status,
                want_st,
                "resp body={body} cs={client_stream}"
            );
            assert_ne!(tw.sink().status, 200);
            assert_eq!(r1_sink_ct(tw.sink()), "application/json");
            assert_eq!(tw.sink().head_writes, vec![want_st]);
            assert!(tw.sink().headers.get("Cache-Control").is_none());
            assert!(!tw.head_written);
            let raw = String::from_utf8(tw.sink().body.clone()).unwrap();
            for bad in [
                "response.completed",
                "response.created",
                "data:",
                "event:",
                "text/event-stream",
                "\"status\":\"completed\"",
            ] {
                assert!(
                    !raw.contains(bad),
                    "forbidden {bad} in {body} output: {raw}"
                );
            }
            r1_assert_four_key_error(&tw.sink().body, want_typ, want_code.clone(), want_msg);

            let mut cw = ChatTranslatingWriter::new(client_stream, true, "client-m");
            cw.headers_mut().insert(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_static("application/json"),
            );
            cw.set_status(200);
            cw.write(body.as_bytes());
            cw.finish();
            assert_eq!(
                cw.sink().status,
                want_st,
                "chat body={body} cs={client_stream}"
            );
            assert_ne!(cw.sink().status, 200);
            assert_eq!(r1_sink_ct(cw.sink()), "application/json");
            assert_eq!(cw.sink().head_writes, vec![want_st]);
            assert!(!cw.head_written);
            let raw_c = String::from_utf8(cw.sink().body.clone()).unwrap();
            for bad in [
                "finish_reason",
                "chat.completion",
                "[DONE]",
                "data:",
                "text/event-stream",
            ] {
                assert!(
                    !raw_c.contains(bad),
                    "forbidden {bad} in chat {body} output: {raw_c}"
                );
            }
            r1_assert_four_key_error(&cw.sink().body, want_typ, want_code.clone(), want_msg);
        }
    }

    let valid = "{\"id\":\"msg_ok\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-secret\",\"content\":[{\"type\":\"text\",\"text\":\"ok\"}],\"stop_reason\":\"end_turn\",\"usage\":{\"input_tokens\":3,\"output_tokens\":2}}";
    for client_stream in [false, true] {
        let mut tw = TranslatingWriter::new(client_stream, "client-m", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        tw.set_status(200);
        tw.write(valid.as_bytes());
        tw.finish();
        assert_eq!(tw.sink().status, 200);
        if client_stream {
            assert!(r1_sink_ct(tw.sink()).contains("text/event-stream"));
            let body = String::from_utf8(tw.sink().body.clone()).unwrap();
            let evs = r1_assert_resp_sse_clean(&body);
            let names: Vec<&str> = evs.iter().map(|(e, _)| e.as_str()).collect();
            assert_eq!(names.first().copied(), Some("response.created"));
            assert_eq!(names.last().copied(), Some("response.completed"));
            assert_eq!(
                evs.last().unwrap().1["response"]["status"],
                json!("completed")
            );
            assert_eq!(
                evs.last().unwrap().1["response"]["output"][0]["content"][0]["text"],
                json!("ok")
            );
        } else {
            assert_eq!(r1_sink_ct(tw.sink()), "application/json");
            let v: Value = serde_json::from_slice(&tw.sink().body).unwrap();
            assert_eq!(v["status"], json!("completed"));
            assert_eq!(v["model"], json!("client-m"));
            assert_eq!(v["output"].as_array().map(|a| a.len()), Some(1));
            assert_eq!(v["output"][0]["type"], json!("message"));
            assert_eq!(v["output"][0]["content"][0]["text"], json!("ok"));
            assert_eq!(v["usage"]["output_tokens"], json!(2));
        }

        let mut cw = ChatTranslatingWriter::new(client_stream, false, "client-m");
        cw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        cw.set_status(200);
        cw.write(valid.as_bytes());
        cw.finish();
        assert_eq!(cw.sink().status, 200);
        let body = String::from_utf8(cw.sink().body.clone()).unwrap();
        if client_stream {
            assert!(r1_sink_ct(cw.sink()).contains("text/event-stream"));
            assert_eq!(body.matches("data: [DONE]").count(), 1);
            assert!(body.trim_end().ends_with("data: [DONE]"));
            let chunks = r1_chat_json_chunks(&body);
            let finishes: Vec<Value> = chunks
                .iter()
                .filter_map(|c| c["choices"].as_array()?.first())
                .filter(|ch| !ch["finish_reason"].is_null())
                .map(|ch| ch["finish_reason"].clone())
                .collect();
            assert_eq!(finishes, vec![json!("stop")]);
            let text: String = chunks
                .iter()
                .filter_map(|c| c["choices"][0]["delta"]["content"].as_str())
                .collect();
            assert_eq!(text, "ok");
        } else {
            assert_eq!(r1_sink_ct(cw.sink()), "application/json");
            let v: Value = serde_json::from_slice(&cw.sink().body).unwrap();
            assert_eq!(v["choices"][0]["message"]["content"], json!("ok"));
            assert_eq!(v["choices"][0]["finish_reason"], json!("stop"));
        }
    }
}

#[test]
fn redline_r1_translate_pre_start_stream_error_returns_http_json() {
    use p429_translate::ChatTranslatingWriter;

    let rate_err = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"too fast\"}}\n\n";
    let ping = "event: ping\ndata: {\"type\":\"ping\"}\n\n";
    let flat_err = "event: error\ndata: {\"type\":\"error\",\"code\":\"rate_limit_exceeded\",\"message\":\"flat pre\"}\n\n";

    for (input, want_msg) in [
        (rate_err.to_string(), "too fast"),
        (format!("{ping}{rate_err}"), "too fast"),
        (format!("{ping}{flat_err}"), "flat pre"),
    ] {
        let mut tw = TranslatingWriter::new(true, "client-m", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.write(input.as_bytes());
        assert!(!tw.head_written);
        assert!(tw.pending_http_error);
        tw.finish();

        assert_eq!(tw.sink().status, 429);
        assert_eq!(r1_sink_ct(tw.sink()), "application/json");
        assert_eq!(tw.sink().head_writes, vec![429]);
        assert!(tw.sink().headers.get("Cache-Control").is_none());
        let raw = String::from_utf8(tw.sink().body.clone()).unwrap();
        assert!(
            !raw.contains("response.failed")
                && !raw.contains("response.created")
                && !raw.contains("event:")
                && !raw.contains("data:"),
            "no SSE frames allowed in pre-start HTTP error body: {raw}"
        );
        r1_assert_four_key_error(
            &tw.sink().body,
            "rate_limit_error",
            json!("rate_limit_exceeded"),
            want_msg,
        );

        let mut tw2 = TranslatingWriter::new(true, "client-m", None);
        tw2.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw2.set_status(200);
        tw2.write(format!("{input}{}", r1_start_block()).as_bytes());
        tw2.finish();
        assert_eq!(tw2.sink().status, 429);
        assert_eq!(r1_sink_ct(tw2.sink()), "application/json");
        assert_eq!(tw2.sink().head_writes, vec![429]);
        assert!(!tw2.head_written);

        let mut cw = ChatTranslatingWriter::new(true, true, "client-m");
        cw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        cw.set_status(200);
        cw.write(input.as_bytes());
        cw.finish();
        assert_eq!(cw.sink().status, 429);
        assert_eq!(r1_sink_ct(cw.sink()), "application/json");
        assert_eq!(cw.sink().head_writes, vec![429]);
        r1_assert_four_key_error(
            &cw.sink().body,
            "rate_limit_error",
            json!("rate_limit_exceeded"),
            want_msg,
        );
    }

    let sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_pre_ok\",\"usage\":{\"input_tokens\":2}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\n",
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"mid-stream fail\"}}\n\n",
    );
    let mut tw = TranslatingWriter::new(true, "client-m", None);
    tw.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    tw.set_status(200);
    tw.write(sse.as_bytes());
    tw.finish();
    assert_eq!(tw.sink().status, 200);
    assert!(tw.head_written && !tw.pending_http_error);
    assert!(r1_sink_ct(tw.sink()).contains("text/event-stream"));
    let body = String::from_utf8(tw.sink().body.clone()).unwrap();
    let evs = r1_assert_resp_sse_clean(&body);
    let names: Vec<&str> = evs.iter().map(|(e, _)| e.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "response.created",
            "response.in_progress",
            "response.output_item.added",
            "response.content_part.added",
            "response.output_text.delta",
            "response.failed",
        ],
        "exact native order for mid-stream error after first text delta: {body}"
    );
    assert_eq!(evs[4].1["delta"], json!("partial"));
    assert!(!names.contains(&"response.completed"));
    assert_eq!(
        evs.last().unwrap().1["response"]["error"],
        json!({"code": "rate_limit_exceeded", "message": "mid-stream fail"})
    );
}

#[test]
fn redline_r1_translate_tool_search_live_and_dsml_no_phantom_arg_events() {
    use p429_translate::{responses_to_anthropic, AnthToRespStream, DsmlCall, ToolKind};

    let body = json!({"model": "m", "input": "找工具", "tools": [{"type": "tool_search"}]});
    let (_out, reg) = responses_to_anthropic(body.as_object().unwrap()).expect("translate req");
    assert_eq!(
        reg.lookup("tool_search").map(|s| s.kind),
        Some(ToolKind::ToolSearch)
    );

    let mut conv = AnthToRespStream::new(None, "client-m", Some(reg.clone()));
    for (ev, data) in [
        (
            "message_start",
            json!({"type":"message_start","message":{"id":"msg_ts","usage":{"input_tokens":4,"output_tokens":1}}}),
        ),
        (
            "content_block_start",
            json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_abc","name":"tool_search","input":{}}}),
        ),
        (
            "content_block_delta",
            json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":"}}),
        ),
        (
            "content_block_delta",
            json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"filesystem\"}"}}),
        ),
        (
            "content_block_stop",
            json!({"type":"content_block_stop","index":0}),
        ),
        (
            "message_delta",
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":9}}),
        ),
        ("message_stop", json!({"type":"message_stop"})),
    ] {
        conv.handle_event(ev, data.as_object().unwrap());
    }
    assert!(conv.completed);
    let evs = r1_conv_outbox_events(&conv.take_outbox());
    let types: Vec<&str> = evs
        .iter()
        .map(|(_, v)| v["type"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        types
            .iter()
            .filter(|t| **t == "response.function_call_arguments.delta")
            .count(),
        0,
        "tool_search must not emit function_call_arguments.delta: {types:?}"
    );
    assert_eq!(
        types
            .iter()
            .filter(|t| **t == "response.function_call_arguments.done")
            .count(),
        0,
        "tool_search must not emit function_call_arguments.done: {types:?}"
    );
    assert_eq!(
        types
            .iter()
            .filter(|t| **t == "response.custom_tool_call_input.done")
            .count(),
        0
    );

    let added: Vec<&Value> = evs
        .iter()
        .filter(|(_, v)| v["type"] == json!("response.output_item.added"))
        .map(|(_, v)| v)
        .collect();
    let done: Vec<&Value> = evs
        .iter()
        .filter(|(_, v)| v["type"] == json!("response.output_item.done"))
        .map(|(_, v)| v)
        .collect();
    assert_eq!(added.len(), 1);
    assert_eq!(done.len(), 1);
    assert_eq!(added[0]["output_index"], json!(0));
    assert_eq!(done[0]["output_index"], json!(0));
    assert_eq!(added[0]["item"]["type"], json!("tool_search_call"));
    assert!(added[0]["item"].get("id").is_none());

    let completed: Vec<&Value> = evs
        .iter()
        .filter(|(e, _)| e == "response.completed")
        .map(|(_, v)| v)
        .collect();
    assert_eq!(completed.len(), 1);
    assert_eq!(
        completed[0]["response"]["output"]
            .as_array()
            .map(|a| a.len()),
        Some(1)
    );
    assert_eq!(&done[0]["item"], &completed[0]["response"]["output"][0]);
    let item = &done[0]["item"];
    assert_eq!(item["type"], json!("tool_search_call"));
    assert_eq!(item["status"], json!("completed"));
    assert_eq!(item["execution"], json!("client"));
    assert_eq!(item["arguments"], json!({"query": "filesystem"}));
    assert!(
        item.get("id").is_none(),
        "tool_search_call item must not gain an id"
    );
    assert_eq!(item["arguments"].as_object().map(|o| o.len()), Some(1));
    assert_eq!(conv.items.len(), 1);
    assert_eq!(conv.build_final_response()["output"][0], *item);

    let mut dconv = AnthToRespStream::new(None, "client-m", Some(reg));
    let mut dargs = Map::new();
    dargs.insert("query".to_string(), json!("filesystem"));
    dconv.emit_dsml_call(
        &DsmlCall {
            name: "tool_search".to_string(),
            args: dargs,
        },
        0,
    );
    assert_eq!(dconv.items.len(), 1);
    // The final item done event is deferred until message_delta reveals the stop reason so a
    // truncated item can truthfully carry status:"incomplete" rather than a fake "completed".
    let mut raw_outbox = dconv.take_outbox();
    assert_eq!(
        r1_conv_outbox_events(&raw_outbox)
            .iter()
            .map(|(_, v)| v["type"].as_str().unwrap_or(""))
            .collect::<Vec<_>>(),
        vec!["response.output_item.added"],
        "DSML tool_search emits added immediately and done once stop reason is known"
    );
    dconv.handle_event(
        "message_delta",
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}})
            .as_object()
            .unwrap(),
    );
    raw_outbox.extend(dconv.take_outbox());
    let devs = r1_conv_outbox_events(&raw_outbox);
    let dtypes: Vec<&str> = devs
        .iter()
        .map(|(_, v)| v["type"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        dtypes,
        vec!["response.output_item.added", "response.output_item.done"],
        "DSML tool_search must emit ONLY added and done: {dtypes:?}"
    );
    assert_eq!(devs[0].1["output_index"], json!(0));
    assert_eq!(devs[1].1["output_index"], json!(0));
    assert_eq!(devs[0].1["item"]["status"], json!("in_progress"));
    assert_eq!(devs[1].1["item"]["type"], json!("tool_search_call"));
    assert_eq!(devs[1].1["item"]["status"], json!("completed"));
    assert_eq!(
        devs[1].1["item"]["arguments"],
        json!({"query": "filesystem"})
    );
    assert_eq!(Value::Object(dconv.items[0].clone()), devs[1].1["item"]);
}

#[test]
fn redline_r1_translate_empty_thinking_summary_and_redacted_control() {
    use p429_translate::AnthToRespStream;

    let mut conv = AnthToRespStream::new(None, "client-m", None);
    for (ev, data) in [
        (
            "message_start",
            json!({"type":"message_start","message":{"id":"msg_eth","usage":{"input_tokens":3,"output_tokens":1}}}),
        ),
        (
            "content_block_start",
            json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        ),
        (
            "content_block_delta",
            json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig_empty"}}),
        ),
        (
            "content_block_stop",
            json!({"type":"content_block_stop","index":0}),
        ),
        (
            "content_block_start",
            json!({"type":"content_block_start","index":1,"content_block":{"type":"redacted_thinking","data":"enc-redacted"}}),
        ),
        (
            "content_block_stop",
            json!({"type":"content_block_stop","index":1}),
        ),
        (
            "message_delta",
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":6}}),
        ),
        ("message_stop", json!({"type":"message_stop"})),
    ] {
        conv.handle_event(ev, data.as_object().unwrap());
    }
    let evs = r1_conv_outbox_events(&conv.take_outbox());
    let term = evs
        .iter()
        .find(|(e, _)| e == "response.completed")
        .map(|(_, v)| v)
        .expect("response.completed present");

    let for_idx = |idx: i64| -> Vec<&Value> {
        evs.iter()
            .filter(|(_, v)| v.get("output_index").and_then(|x| x.as_i64()) == Some(idx))
            .map(|(_, v)| v)
            .collect()
    };
    let idx0 = for_idx(0);
    let t0: Vec<&str> = idx0.iter().map(|v| v["type"].as_str().unwrap()).collect();
    assert_eq!(
        t0,
        vec![
            "response.output_item.added",
            "response.reasoning_summary_part.added",
            "response.reasoning_summary_text.done",
            "response.reasoning_summary_part.done",
            "response.output_item.done",
        ],
        "empty thinking must still emit complete part 0 lifecycle without text.delta"
    );
    assert_eq!(idx0[1]["summary_index"], json!(0));
    assert_eq!(idx0[1]["part"], json!({"type": "summary_text", "text": ""}));
    assert_eq!(idx0[2]["summary_index"], json!(0));
    assert_eq!(idx0[2]["text"], json!(""));
    assert_eq!(idx0[3]["summary_index"], json!(0));
    assert_eq!(idx0[3]["part"], json!({"type": "summary_text", "text": ""}));
    let done_item = &idx0[4]["item"];
    assert_eq!(
        done_item["summary"],
        json!([{"type": "summary_text", "text": ""}])
    );
    assert_eq!(done_item["summary"].as_array().map(|a| a.len()), Some(1));
    assert_eq!(done_item, &term["response"]["output"][0]);

    let idx1 = for_idx(1);
    let t1: Vec<&str> = idx1.iter().map(|v| v["type"].as_str().unwrap()).collect();
    assert_eq!(
        t1,
        vec!["response.output_item.added", "response.output_item.done"],
        "redacted_thinking must emit NO summary part events"
    );
    assert_eq!(idx1[1]["item"]["summary"], json!([]));
    assert_eq!(
        idx1[1]["item"]["summary"].as_array().map(|a| a.len()),
        Some(0)
    );
    assert_eq!(idx1[1]["item"], term["response"]["output"][1]);
    assert_eq!(
        term["response"]["output"].as_array().map(|a| a.len()),
        Some(2)
    );
    assert_eq!(term["response"]["status"], json!("completed"));
}

#[test]
fn redline_r1_translate_unsigned_thinking_nonstream_matches_live_summary() {
    use p429_translate::{anthropic_to_responses_object_opt, AnthToRespStream};

    let msg: Map<String, Value> = json!({
        "id": "msg_unsigned_parity",
        "type": "message",
        "role": "assistant",
        "model": "up-model",
        "stop_reason": "end_turn",
        "content": [
            {"type": "thinking", "thinking": "unsigned plan"},
            {"type": "text", "text": "answer"}
        ],
        "usage": {"input_tokens": 5, "output_tokens": 11}
    })
    .as_object()
    .unwrap()
    .clone();

    let obj = anthropic_to_responses_object_opt(&msg, "client-m", None, None, false);
    assert_eq!(obj["status"], json!("completed"));
    assert_eq!(obj["model"], json!("client-m"));
    assert_eq!(obj["usage"]["output_tokens"], json!(11));
    let out = obj["output"].as_array().unwrap();
    assert_eq!(
        out.len(),
        2,
        "unsigned thinking + text -> reasoning + message: {out:?}"
    );
    assert_eq!(out[0]["type"], json!("reasoning"));
    assert_eq!(
        out[0]["summary"],
        json!([{"type": "summary_text", "text": "unsigned plan"}])
    );
    assert!(out[0].get("encrypted_content").is_none());
    let expected_rs_id =
        p429_translate::clean_openai_hex_id("rs_", &format!("{}:0", obj["id"].as_str().unwrap()));
    assert_eq!(out[0]["id"], json!(expected_rs_id));
    assert_hex_suffix_id(out[0]["id"].as_str().unwrap(), "rs_");
    assert_eq!(out[1]["type"], json!("message"));
    assert_eq!(out[1]["content"][0]["text"], json!("answer"));

    let stripped = anthropic_to_responses_object_opt(&msg, "client-m", None, None, true);
    let s_out = stripped["output"].as_array().unwrap();
    assert_eq!(s_out.len(), 1);
    assert_eq!(s_out[0]["type"], json!("message"));
    assert_eq!(s_out[0]["content"][0]["text"], json!("answer"));

    let redacted_msg: Map<String, Value> = json!({
        "id": "msg_redacted_ctrl",
        "type": "message",
        "stop_reason": "end_turn",
        "content": [{"type": "redacted_thinking", "data": "REDACTED_BLOB"}],
        "usage": {"input_tokens": 1, "output_tokens": 2}
    })
    .as_object()
    .unwrap()
    .clone();
    let r_obj = anthropic_to_responses_object_opt(&redacted_msg, "client-m", None, None, false);
    let r_out = r_obj["output"].as_array().unwrap();
    assert_eq!(r_out.len(), 1);
    assert_eq!(r_out[0]["type"], json!("reasoning"));
    assert_eq!(r_out[0]["summary"], json!([]));
    let rblk = redacted_msg["content"][0].as_object().unwrap();
    assert_eq!(
        r_out[0]["encrypted_content"],
        json!(p429_translate::encode_thinking_envelope(rblk))
    );

    let sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_unsigned_parity\",\"usage\":{\"input_tokens\":5}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"unsigned plan\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"answer\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":11}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    let mut conv = AnthToRespStream::new(None, "client-m", None);
    for block in sse.split("\n\n").filter(|b| !b.trim().is_empty()) {
        let mut ev_name = String::new();
        let mut d = String::new();
        for line in block.lines() {
            if let Some(r) = line.strip_prefix("event: ") {
                ev_name = r.to_string();
            } else if let Some(r) = line.strip_prefix("data: ") {
                d = r.to_string();
            }
        }
        let v: Value = serde_json::from_str(&d).unwrap();
        conv.handle_event(&ev_name, v.as_object().unwrap());
    }
    let outbox = conv.take_outbox();
    let evs = r1_conv_outbox_events(&outbox);
    let term = evs
        .iter()
        .find(|(e, _)| e == "response.completed")
        .map(|(_, v)| &v["response"])
        .expect("live response.completed");
    let live_out = term["output"].as_array().unwrap();
    assert_eq!(live_out.len(), 2);
    assert_eq!(live_out[0]["type"], json!("reasoning"));
    assert_eq!(live_out[0]["summary"], out[0]["summary"]);
    assert!(live_out[0].get("encrypted_content").is_none());
    assert_eq!(live_out[1]["content"][0]["text"], json!("answer"));
}

#[test]
fn redline_r1_translate_strip_thinking_ctrl_sync_both_writers() {
    use p429_pipeline::{ResponseControl, WriterKind};
    use std::sync::Arc;

    let sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_sb1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up\",\"content\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"secret plan\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\" \"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":12}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );

    for client_stream in [false, true] {
        let ctrl = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
        let mut tw = TranslatingWriter::new(client_stream, "client-m", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.set_ctrl(ctrl.clone());
        assert!(!tw.conv.strip_thinking);
        ctrl.set_strip_thinking(true);
        tw.write(sse.as_bytes());
        tw.finish();

        assert!(tw.strip_thinking && tw.conv.strip_thinking);
        assert_eq!(tw.sink().status, 200);
        let body = String::from_utf8(tw.sink().body.clone()).unwrap();
        assert!(
            !body.contains("secret plan"),
            "thinking content leaked: {body}"
        );
        if client_stream {
            assert!(r1_sink_ct(tw.sink()).contains("text/event-stream"));
            let evs = r1_assert_resp_sse_clean(&body);
            for (_, v) in &evs {
                let ty = v["type"].as_str().unwrap_or("");
                assert!(
                    !ty.starts_with("response.reasoning_summary"),
                    "reasoning event leaked: {v}"
                );
                if ty == "response.output_item.added" || ty == "response.output_item.done" {
                    assert_ne!(v["item"]["type"], json!("reasoning"));
                }
            }
            let term = &evs.last().unwrap().1["response"];
            assert_eq!(term["status"], json!("completed"));
            let out = term["output"].as_array().unwrap();
            assert_eq!(out.len(), 1);
            assert_eq!(out[0]["type"], json!("message"));
            assert_eq!(out[0]["content"][0]["text"], json!(" "));
            assert_eq!(term["usage"]["output_tokens"], json!(12));
            assert!(term["usage"].get("output_tokens_details").is_none());
        } else {
            assert_eq!(r1_sink_ct(tw.sink()), "application/json");
            let v: Value = serde_json::from_slice(&tw.sink().body).unwrap();
            assert_eq!(v["status"], json!("completed"));
            let out = v["output"].as_array().unwrap();
            assert_eq!(out.len(), 1);
            assert_eq!(out[0]["type"], json!("message"));
            assert_eq!(out[0]["content"][0]["text"], json!(" "));
            assert_eq!(v["usage"]["output_tokens"], json!(12));
            assert!(v["usage"].get("output_tokens_details").is_none());
        }

        let sse_real = sse.replace(
            "\"usage\":{\"output_tokens\":12}",
            "\"usage\":{\"output_tokens\":12,\"output_tokens_details\":{\"thinking_tokens\":7}}",
        );
        assert_ne!(sse_real, sse, "usage replacement must match");
        let ctrl2 = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
        let mut tw2 = TranslatingWriter::new(client_stream, "client-m", None);
        tw2.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw2.set_status(200);
        tw2.set_ctrl(ctrl2.clone());
        ctrl2.set_strip_thinking(true);
        tw2.write(sse_real.as_bytes());
        tw2.finish();
        if client_stream {
            let body2 = String::from_utf8(tw2.sink().body.clone()).unwrap();
            let evs2 = r1_assert_resp_sse_clean(&body2);
            let u = &evs2.last().unwrap().1["response"]["usage"];
            assert_eq!(u["output_tokens_details"]["reasoning_tokens"], json!(7));
            assert_eq!(u["output_tokens"], json!(12));
        } else {
            let v2: Value = serde_json::from_slice(&tw2.sink().body).unwrap();
            assert_eq!(
                v2["usage"]["output_tokens_details"]["reasoning_tokens"],
                json!(7)
            );
            assert_eq!(v2["usage"]["output_tokens"], json!(12));
        }

        let cctrl = Arc::new(ResponseControl::new(WriterKind::ChatTranslate));
        let mut cw = p429_translate::ChatTranslatingWriter::new(client_stream, true, "client-m");
        cw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        cw.set_status(200);
        cw.set_ctrl(cctrl.clone());
        cctrl.set_strip_thinking(true);
        cw.write(sse.as_bytes());
        cw.finish();
        assert!(cw.strip_thinking && cw.conv.strip_thinking);
        assert_eq!(cw.sink().status, 200);
        let cbody = String::from_utf8(cw.sink().body.clone()).unwrap();
        assert!(
            !cbody.contains("secret plan"),
            "chat thinking leaked: {cbody}"
        );
        assert!(
            !cbody.contains("reasoning_content"),
            "chat reasoning_content leaked: {cbody}"
        );
        if client_stream {
            assert_eq!(cbody.matches("data: [DONE]").count(), 1);
            assert!(cbody.trim_end().ends_with("data: [DONE]"));
            let chunks = r1_chat_json_chunks(&cbody);
            let space_deltas = chunks
                .iter()
                .filter(|c| c["choices"][0]["delta"]["content"] == json!(" "))
                .count();
            assert_eq!(space_deltas, 1, "minimal space placeholder emitted once");
            let usage_chunks: Vec<&Value> = chunks
                .iter()
                .filter(|c| c.get("usage").is_some_and(|u| u.is_object()))
                .collect();
            assert_eq!(usage_chunks.len(), 1);
            assert_eq!(usage_chunks[0]["usage"]["completion_tokens"], json!(12));
            assert!(usage_chunks[0]["usage"]
                .get("completion_tokens_details")
                .is_none());
            let stops = chunks
                .iter()
                .filter_map(|c| c["choices"].as_array())
                .flatten()
                .filter(|ch| ch["finish_reason"] == json!("stop"))
                .count();
            assert_eq!(stops, 1);
        } else {
            assert_eq!(r1_sink_ct(cw.sink()), "application/json");
            let cv: Value = serde_json::from_slice(&cw.sink().body).unwrap();
            assert_eq!(cv["choices"][0]["message"]["content"], json!(" "));
            assert_eq!(cv["choices"][0]["finish_reason"], json!("stop"));
            assert!(cv["choices"][0]["message"]
                .get("reasoning_content")
                .is_none());
            assert_eq!(cv["usage"]["completion_tokens"], json!(12));
            assert!(cv["usage"].get("completion_tokens_details").is_none());
        }
    }

    let ctrl = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
    let mut tw = TranslatingWriter::new(false, "client-m", None);
    tw.set_ctrl(ctrl.clone());
    assert!(
        !tw.strip_thinking && !tw.conv.strip_thinking,
        "unset override must not touch writer strip flag"
    );
    ctrl.set_strip_thinking(true);
    tw.sync_from_ctrl();
    assert!(tw.strip_thinking && tw.conv.strip_thinking);
    ctrl.set_strip_thinking(false);
    tw.sync_from_ctrl();
    assert!(
        !tw.strip_thinking && !tw.conv.strip_thinking,
        "n2l fallback set_strip_thinking(false) must clear writer strip flag"
    );

    let cctrl2 = Arc::new(ResponseControl::new(WriterKind::ChatTranslate));
    let mut cw2 = p429_translate::ChatTranslatingWriter::new(false, true, "client-m");
    cw2.set_ctrl(cctrl2.clone());
    cctrl2.set_strip_thinking(true);
    cw2.sync_from_ctrl();
    assert!(cw2.strip_thinking && cw2.conv.strip_thinking);
    cctrl2.set_strip_thinking(false);
    cw2.sync_from_ctrl();
    assert!(
        !cw2.strip_thinking && !cw2.conv.strip_thinking,
        "chat writer must clear strip flag on fallback override"
    );
}

#[test]
fn redline_f2_no_placeholder_when_zero_thinking_blocks_stripped() {
    use p429_translate::anthropic_to_responses_object_opt;
    let msg: Value = serde_json::from_str(
        r#"{"id":"msg_empty1","type":"message","role":"assistant","model":"up-m","content":[],"stop_reason":"refusal","usage":{"input_tokens":5,"output_tokens":2}}"#,
    )
    .unwrap();
    let m = msg.as_object().unwrap();
    let obj = anthropic_to_responses_object_opt(m, "client-m", None, None, true);
    assert_eq!(obj["status"], json!("incomplete"));
    assert_eq!(obj["incomplete_details"]["reason"], json!("content_filter"));
    assert_eq!(
        obj["output"],
        json!([]),
        "non-stream Responses must not inject space when stripped == 0"
    );

    let sse_empty = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_empty2\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-m\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\"},\"usage\":{\"output_tokens\":2}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    for client_stream in [false, true] {
        let mut tw = TranslatingWriter::new(client_stream, "client-m", None);
        tw.set_strip_thinking(true);
        tw.set_status(200);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.write(sse_empty.as_bytes());
        tw.finish();
        assert_eq!(tw.sink().status, 200);
        let body = String::from_utf8(tw.sink().body.clone()).unwrap();
        assert!(
            !body.contains("\"text\":\" \""),
            "stream Responses must not inject space when stripped == 0: {body}"
        );

        let mut cw = p429_translate::ChatTranslatingWriter::new(client_stream, true, "client-m");
        cw.set_strip_thinking(true);
        cw.set_status(200);
        cw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        cw.write(sse_empty.as_bytes());
        cw.finish();
        assert_eq!(cw.sink().status, 200);
        let cbody = String::from_utf8(cw.sink().body.clone()).unwrap();
        assert!(
            !cbody.contains("\"content\":\" \""),
            "Chat must not inject space when stripped == 0: {cbody}"
        );
    }

    let msg_json = serde_json::to_vec(&msg).unwrap();
    let mut twb = TranslatingWriter::new(false, "client-m", None);
    twb.set_strip_thinking(true);
    twb.set_status(200);
    twb.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
    );
    twb.write(&msg_json);
    twb.finish();
    let bv: Value = serde_json::from_slice(&twb.sink().body).unwrap();
    assert_eq!(bv["output"], json!([]));

    let mut cwb = p429_translate::ChatTranslatingWriter::new(false, true, "client-m");
    cwb.set_strip_thinking(true);
    cwb.set_status(200);
    cwb.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
    );
    cwb.write(&msg_json);
    cwb.finish();
    let cbv: Value = serde_json::from_slice(&cwb.sink().body).unwrap();
    assert_eq!(
        cbv["choices"][0]["message"]["content"],
        json!(""),
        "got {cbv}"
    );
}

#[test]
fn redline_f1_f3_placeholder_status_and_fallback_nonstrip_shape() {
    use p429_pipeline::{ResponseControl, WriterKind};
    use p429_translate::anthropic_to_responses_object_opt;
    use std::sync::Arc;
    // F1: stripped thinking-only max_tokens non-SSE JSON -> placeholder item status == incomplete
    let msg = json!({
        "id": "msg_thinkonly",
        "type": "message",
        "role": "assistant",
        "model": "up-m",
        "content": [{"type": "thinking", "thinking": "secret", "signature": "sig"}],
        "stop_reason": "max_tokens",
        "usage": {"input_tokens": 13, "output_tokens": 42}
    });
    let m = msg.as_object().unwrap();
    let obj = anthropic_to_responses_object_opt(m, "client-m", None, None, true);
    assert_eq!(obj["status"], json!("incomplete"));
    assert_eq!(obj["output"][0]["content"][0]["text"], json!(" "));
    assert_eq!(obj["output"][0]["status"], json!("incomplete"));

    // F3/F4: ctrl.set_strip_thinking(false) before attempt-2 SSE restores non-strip usage & no space
    let sse_attempt2 = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_a2\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-m\",\"content\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Recovered clean text\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":19}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    let ctrl = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
    ctrl.set_strip_thinking(true);
    let mut tw = TranslatingWriter::new(false, "client-m", None);
    tw.set_strip_thinking(true);
    tw.set_ctrl(ctrl.clone());
    tw.set_status(200);
    tw.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    ctrl.set_strip_thinking(false);
    tw.sync_from_ctrl();
    tw.write(sse_attempt2.as_bytes());
    tw.finish();
    assert_eq!(tw.sink().status, 200);
    let v: Value = serde_json::from_slice(&tw.sink().body).unwrap();
    assert_eq!(
        v["output"][0]["content"][0]["text"],
        json!("Recovered clean text")
    );
    assert_eq!(
        v["usage"]["output_tokens_details"],
        json!({"reasoning_tokens": 0}),
        "post-fallback non-strip reply must carry non-strip usage details: {v}"
    );
}

#[test]
fn redline_r1_translate_completed_item_events_contiguous_indices() {
    use p429_translate::AnthToRespStream;

    let item = json!({
        "id": "msg_clean123",
        "type": "message",
        "status": "completed",
        "role": "assistant",
        "content": [
            {"type": "refusal", "refusal": "no"},
            {"type": "output_text", "text": "first", "annotations": []},
            {"type": "refusal", "refusal": "no2"},
            {"type": "output_text", "text": "second", "annotations": []}
        ]
    });
    let mut conv = AnthToRespStream::new(None, "m", None);
    let strings = conv.completed_item_events(0, item.as_object().unwrap());
    let evs = r1_conv_outbox_events(&strings);
    assert_eq!(
        evs.len(),
        10,
        "1 added + 2*4 part events + 1 done = 10 events"
    );
    let types: Vec<&str> = evs
        .iter()
        .map(|(_, v)| v["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        types,
        vec![
            "response.output_item.added",
            "response.content_part.added",
            "response.output_text.delta",
            "response.output_text.done",
            "response.content_part.done",
            "response.content_part.added",
            "response.output_text.delta",
            "response.output_text.done",
            "response.content_part.done",
            "response.output_item.done",
        ]
    );
    for (_, v) in &evs {
        assert_eq!(v["output_index"], json!(0));
    }
    let cis: Vec<i64> = evs
        .iter()
        .filter_map(|(_, v)| v.get("content_index").and_then(|c| c.as_i64()))
        .collect();
    assert_eq!(
        cis,
        vec![0, 0, 0, 0, 1, 1, 1, 1],
        "content_index must be contiguous 0..M"
    );
    assert_eq!(evs[0].1["item"]["content"], json!([]));
    assert_eq!(evs[0].1["item"]["status"], json!("in_progress"));
    assert_eq!(evs[2].1["delta"], json!("first"));
    assert_eq!(evs[6].1["delta"], json!("second"));
    assert_eq!(evs[3].1["text"], json!("first"));
    assert_eq!(evs[7].1["text"], json!("second"));
    assert_eq!(evs[4].1["part"], item["content"][1]);
    assert_eq!(evs[8].1["part"], item["content"][3]);
    assert_eq!(
        evs[9].1["item"]["content"],
        json!([item["content"][1].clone(), item["content"][3].clone()])
    );

    let ritem = json!({
        "id": "rs_clean1",
        "type": "reasoning",
        "summary": [
            {"type": "other_summary", "text": "skip"},
            {"type": "summary_text", "text": "sum"}
        ]
    });
    let mut conv2 = AnthToRespStream::new(None, "m", None);
    let rstrings = conv2.completed_item_events(2, ritem.as_object().unwrap());
    let revs = r1_conv_outbox_events(&rstrings);
    let rtypes: Vec<&str> = revs
        .iter()
        .map(|(_, v)| v["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        rtypes,
        vec![
            "response.output_item.added",
            "response.reasoning_summary_part.added",
            "response.reasoning_summary_text.delta",
            "response.reasoning_summary_text.done",
            "response.reasoning_summary_part.done",
            "response.output_item.done",
        ]
    );
    for (_, v) in &revs {
        assert_eq!(v["output_index"], json!(2));
    }
    let sis: Vec<i64> = revs
        .iter()
        .filter_map(|(_, v)| v.get("summary_index").and_then(|c| c.as_i64()))
        .collect();
    assert_eq!(
        sis,
        vec![0, 0, 0, 0],
        "summary_index must be contiguous 0..K"
    );
    assert_eq!(revs[0].1["item"]["summary"], json!([]));
    assert_eq!(
        revs.last().unwrap().1["item"]["summary"],
        json!([{"type": "summary_text", "text": "sum"}])
    );
}

#[test]
fn redline_cc2_translate_code_aware_error_status_and_string_messages() {
    use p429_translate::{ChatTranslatingWriter, TranslatingWriter};

    // String-`error` payloads keep the real upstream reason text.
    let cases = [
        (
            r#"{"type":"error","error":"upstream exploded string detail"}"#,
            "api_error",
            "upstream exploded string detail",
        ),
        (
            "event: error\ndata: {\"type\":\"error\",\"error\":\"sse string detail\"}\n\n",
            "api_error",
            "sse string detail",
        ),
        (
            r#"{"error":"plain quota detail","code":"insufficient_quota"}"#,
            "rate_limit_error",
            "plain quota detail",
        ),
    ];
    for (input, wt, wm) in cases {
        let got = extract_upstream_error(input.as_bytes()).expect("extractable");
        assert_eq!(got, (wt.to_string(), wm.to_string()), "input={input}");
    }

    // Pre-start stream:true error frames: code-aware status and type on both translated lanes.
    let pre_cases = [
        (
            "event: error\ndata: {\"type\":\"error\",\"code\":\"insufficient_quota\",\"message\":\"quota gone\"}\n\n",
            429u16,
            "rate_limit_error",
        ),
        (
            "event: error\ndata: {\"type\":\"error\",\"code\":\"invalid_api_key\",\"message\":\"bad key\"}\n\n",
            401,
            "authentication_error",
        ),
        (
            "event: error\ndata: {\"type\":\"error\",\"code\":\"context_length_exceeded\",\"message\":\"too long\"}\n\n",
            400,
            "invalid_request_error",
        ),
        (
            "event: error\ndata: {\"error\":{\"type\":\"overloaded_error\",\"code\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n",
            503,
            "overloaded_error",
        ),
    ];
    for (err_block, want_st, want_typ) in pre_cases {
        let mut tw = TranslatingWriter::new(true, "client-m", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.write(err_block.as_bytes());
        tw.finish();
        assert_eq!(tw.sink().status, want_st, "resp pre {err_block}");
        let raw = String::from_utf8(tw.sink().body.clone()).unwrap();
        let v: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["error"]["type"], json!(want_typ), "{raw}");
        assert!(!raw.contains("data:") && !raw.contains("event:"), "{raw}");

        let mut cw = ChatTranslatingWriter::new(true, true, "client-m");
        cw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        cw.set_status(200);
        cw.write(err_block.as_bytes());
        cw.finish();
        assert_eq!(cw.sink().status, want_st, "chat pre {err_block}");
        let raw_c = String::from_utf8(cw.sink().body.clone()).unwrap();
        let vc: Value = serde_json::from_str(&raw_c).unwrap();
        assert_eq!(vc["error"]["type"], json!(want_typ), "{raw_c}");
    }

    // Non-stream (client_stream=false): same code-aware status/type after message_start.
    for (err_block, want_st, want_typ) in &pre_cases[..3] {
        let sse = format!("{}{}", r1_start_block(), err_block);
        let mut tw = TranslatingWriter::new(false, "client-m", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.write(sse.as_bytes());
        tw.finish();
        assert_eq!(tw.sink().status, *want_st, "resp ns {err_block}");
        let raw = String::from_utf8(tw.sink().body.clone()).unwrap();
        let v: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["error"]["type"], json!(*want_typ), "{raw}");

        let mut cw = ChatTranslatingWriter::new(false, true, "client-m");
        cw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        cw.set_status(200);
        cw.write(sse.as_bytes());
        cw.finish();
        assert_eq!(cw.sink().status, *want_st, "chat ns {err_block}");
        let raw_c = String::from_utf8(cw.sink().body.clone()).unwrap();
        let vc: Value = serde_json::from_str(&raw_c).unwrap();
        assert_eq!(vc["error"]["type"], json!(*want_typ), "{raw_c}");
    }

    // finish_buffered 200 non-message error bodies use code-aware type/status.
    for (body, want_st, want_typ) in [
        (
            r#"{"type":"error","code":"overloaded_error","message":"Overloaded"}"#,
            503u16,
            "overloaded_error",
        ),
        (
            r#"{"type":"error","code":"invalid_api_key","message":"bad key"}"#,
            401,
            "authentication_error",
        ),
    ] {
        let mut tw = TranslatingWriter::new(false, "client-m", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        tw.set_status(200);
        tw.write(body.as_bytes());
        tw.finish();
        assert_eq!(tw.sink().status, want_st, "resp fb {body}");
        let raw = String::from_utf8(tw.sink().body.clone()).unwrap();
        let v: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["error"]["type"], json!(want_typ), "{raw}");

        let mut cw = ChatTranslatingWriter::new(false, true, "client-m");
        cw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        cw.set_status(200);
        cw.write(body.as_bytes());
        cw.finish();
        assert_eq!(cw.sink().status, want_st, "chat fb {body}");
        let raw_c = String::from_utf8(cw.sink().body.clone()).unwrap();
        let vc: Value = serde_json::from_str(&raw_c).unwrap();
        assert_eq!(vc["error"]["type"], json!(want_typ), "{raw_c}");
    }

    // finish_buffered non-200 string-error keeps the real upstream message.
    for status in [503u16, 429] {
        let body = r#"{"type":"error","error":"upstream exploded string detail"}"#;
        let mut tw = TranslatingWriter::new(false, "client-m", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        tw.set_status(status);
        tw.write(body.as_bytes());
        tw.finish();
        assert_eq!(tw.sink().status, status);
        let raw = String::from_utf8(tw.sink().body.clone()).unwrap();
        assert!(raw.contains("upstream exploded string detail"), "{raw}");

        let mut cw = ChatTranslatingWriter::new(false, true, "client-m");
        cw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        cw.set_status(status);
        cw.write(body.as_bytes());
        cw.finish();
        let raw_c = String::from_utf8(cw.sink().body.clone()).unwrap();
        assert!(raw_c.contains("upstream exploded string detail"), "{raw_c}");
    }
}

#[test]
fn redline_cc2_translate_thinking_stripper_no_placeholder_after_error_or_bare_eof() {
    let think_blocks = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_cc2\",\"model\":\"up\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"private\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    );
    let err_after = format!(
        "{think_blocks}event: error\ndata: {{\"type\":\"error\",\"error\":{{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}}}\n\n"
    );
    let terminal_tail = "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":20}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    for tail in ["", terminal_tail] {
        let mut s = ThinkingStripper::new("text/event-stream");
        let mut out = s.feed(format!("{err_after}{tail}").as_bytes());
        out.extend_from_slice(&s.flush());
        let text = String::from_utf8(out).unwrap();
        assert!(
            !text.contains("\"text\":\" \"") && !text.contains("\"type\":\"text\""),
            "must never fabricate a placeholder after an upstream error: {text}"
        );
        assert!(text.contains("event: error"), "{text}");
    }

    // Bare EOF with no upstream terminal and no error: no fabricated placeholder either.
    let mut s = ThinkingStripper::new("text/event-stream");
    let mut out = s.feed(think_blocks.as_bytes());
    out.extend_from_slice(&s.flush());
    let text = String::from_utf8(out).unwrap();
    assert!(
        !text.contains("\"text\":\" \"") && !text.contains("\"type\":\"text\""),
        "bare EOF without terminal must not get a synthetic text block: {text}"
    );

    // Genuine normal terminal still gets the minimal placeholder.
    let mut s = ThinkingStripper::new("text/event-stream");
    let good = format!("{think_blocks}{terminal_tail}");
    let mut out = s.feed(good.as_bytes());
    out.extend_from_slice(&s.flush());
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("\"text\":\" \""), "{text}");
}

#[test]
fn redline_cc2_translate_sse_error_predicate_and_empty_thinking_parity() {
    use p429_translate::{AnthToRespStream, ChatTranslatingWriter};

    let ping_err = "event: ping\ndata: {\"error\":{\"type\":\"rate_limit_error\",\"message\":\"limit from ping frame\"}}\n\n";

    let mut tw = TranslatingWriter::new(true, "client-m", None);
    tw.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    tw.set_status(200);
    tw.write(ping_err.as_bytes());
    tw.finish();
    assert_eq!(tw.sink().status, 429);
    let raw = String::from_utf8(tw.sink().body.clone()).unwrap();
    assert!(raw.contains("limit from ping frame"), "{raw}");

    let mut cw = ChatTranslatingWriter::new(true, true, "client-m");
    cw.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    cw.set_status(200);
    cw.write(ping_err.as_bytes());
    cw.finish();
    assert_eq!(cw.sink().status, 429);

    let sse = format!("{}{}", r1_start_block(), ping_err);
    let mut tw2 = TranslatingWriter::new(false, "client-m", None);
    tw2.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    tw2.set_status(200);
    tw2.write(sse.as_bytes());
    tw2.finish();
    assert_eq!(tw2.sink().status, 429);
    let raw2 = String::from_utf8(tw2.sink().body.clone()).unwrap();
    assert!(!raw2.contains("\"status\":\"completed\""), "{raw2}");

    // Buffered JSON vs live SSE parity for an unsigned empty thinking block.
    let msg: Map<String, Value> = json!({
        "id": "msg_cc2_empty",
        "type": "message",
        "role": "assistant",
        "model": "up",
        "stop_reason": "end_turn",
        "content": [{"type": "thinking", "thinking": ""}],
        "usage": {"input_tokens": 3, "output_tokens": 5}
    })
    .as_object()
    .unwrap()
    .clone();
    let obj = anthropic_to_responses_object_opt(&msg, "client-m", None, None, false);
    let out = obj["output"].as_array().unwrap();
    assert_eq!(
        out.len(),
        1,
        "empty unsigned thinking must still produce a reasoning item: {obj:?}"
    );
    assert_eq!(out[0]["type"], json!("reasoning"));
    assert_eq!(
        out[0]["summary"],
        json!([{"type": "summary_text", "text": ""}])
    );
    assert!(out[0].get("encrypted_content").is_none());

    let mut conv = AnthToRespStream::new(None, "client-m", None);
    for (ev, data) in [
        (
            "message_start",
            json!({"type":"message_start","message":{"id":"msg_cc2_live","usage":{"input_tokens":3,"output_tokens":1}}}),
        ),
        (
            "content_block_start",
            json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        ),
        (
            "content_block_stop",
            json!({"type":"content_block_stop","index":0}),
        ),
        (
            "message_delta",
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}),
        ),
        ("message_stop", json!({"type":"message_stop"})),
    ] {
        conv.handle_event(ev, data.as_object().unwrap());
    }
    let live = conv.take_outbox();
    let term = live
        .iter()
        .rev()
        .find(|s| s.contains("event: response.completed"))
        .expect("completed");
    let payload = term.split("data: ").nth(1).unwrap().trim();
    let v: Value = serde_json::from_str(payload).unwrap();
    let lout = v["response"]["output"].as_array().unwrap();
    assert_eq!(lout.len(), 1);
    assert_eq!(lout[0]["type"], json!("reasoning"));
    assert_eq!(
        lout[0]["summary"],
        json!([{"type": "summary_text", "text": ""}])
    );
}

#[test]
fn redline_cc2_anthropic_error_type_raw_type_alias_matches_status() {
    use p429_translate::anthropic_error_type_for_detail;
    for (raw_type, code, want) in [
        ("invalid_api_key", "", "authentication_error"),
        ("invalid_authentication", "", "authentication_error"),
        ("insufficient_quota", "", "rate_limit_error"),
        ("tokens", "", "rate_limit_error"),
        ("requests", "", "rate_limit_error"),
        ("context_length_exceeded", "", "invalid_request_error"),
        ("string_above_max_length", "", "invalid_request_error"),
        ("permission_denied", "", "permission_error"),
        ("forbidden", "", "permission_error"),
        ("model_not_found", "", "not_found_error"),
        ("not_found", "", "not_found_error"),
        ("request_too_large", "", "request_too_large"),
        ("overloaded", "", "overloaded_error"),
        ("INVALID_API_KEY", "", "authentication_error"),
        ("unauthorized", "", "authentication_error"),
        ("invalid_image_url", "", "invalid_request_error"),
        ("image_parse_error", "", "invalid_request_error"),
        ("rate_limit_error", "", "rate_limit_error"),
        ("api_error", "", "api_error"),
        ("error", "", "api_error"),
        ("bogus", "bogus", "api_error"),
    ] {
        assert_eq!(
            anthropic_error_type_for_detail(raw_type, code, ""),
            want,
            "raw_type={raw_type:?} code={code:?}"
        );
    }
}

#[test]
fn redline_cc2_responses_placeholder_ignores_reasoning_envelope_only_output() {
    let mut conv = p429_translate::AnthToRespStream::new(None, "client-m", None);
    conv.response_started = true;
    conv.strip_thinking = true;
    conv.stripped_thinking_any = true;
    conv.stop_reason = "end_turn".to_string();
    conv.items.push(
        json!({
            "id": "rs_env_only",
            "type": "reasoning",
            "summary": [],
            "encrypted_content": "ZW52",
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    conv.handle_message_stop();
    let events = conv.take_outbox();
    let terminal = events
        .iter()
        .find(|s| s.contains("event: response.completed"))
        .expect("completed event");
    let payload = terminal.split("data: ").nth(1).unwrap().trim();
    let v: Value = serde_json::from_str(payload).unwrap();
    let out = v["response"]["output"].as_array().unwrap();
    assert_eq!(
        out.len(),
        2,
        "placeholder must be added beside reasoning-only envelope: {v}"
    );
    assert_eq!(out[0]["type"], json!("reasoning"));
    assert_eq!(out[1]["type"], json!("message"));
    assert_eq!(out[1]["status"], json!("completed"));
    assert_eq!(out[1]["content"][0]["text"], json!(" "));
    let joined: String = events.concat();
    assert_eq!(
        joined.matches("event: response.output_item.added").count(),
        1,
        "{joined}"
    );
    for name in [
        "response.output_item.added",
        "response.content_part.added",
        "response.output_text.delta",
        "response.output_text.done",
        "response.content_part.done",
        "response.output_item.done",
    ] {
        assert!(
            joined.contains(&format!("event: {name}")),
            "missing {name}: {joined}"
        );
    }
}

#[test]
fn redline_cc2_responses_nonstream_placeholder_ignores_reasoning_envelope_only_output() {
    let tri = SearchTriple::new("https://u.example/v1", "up-search", "key-search");
    let msg = json!({
        "id": "msg_env_only",
        "type": "message",
        "role": "assistant",
        "content": [
            {"type": "thinking", "thinking": "hidden plan", "signature": "sig"},
            {"type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search_alt", "input": {"query": "secret query"}},
            {"type": "web_search_tool_result", "tool_use_id": "srvtoolu_1", "content": []}
        ],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 5, "output_tokens": 9}
    });
    let resp = anthropic_to_responses_object_opt(
        msg.as_object().unwrap(),
        "client-m",
        None,
        Some(&tri),
        true,
    );
    let out = resp["output"].as_array().unwrap();
    assert!(
        out.iter().any(|it| it["type"] == json!("reasoning")),
        "expected search envelope reasoning item: {resp:?}"
    );
    let msg_item = out
        .iter()
        .find(|it| it["type"] == json!("message"))
        .expect("visible placeholder message must be added when only reasoning envelope is output");
    assert_eq!(msg_item["content"][0]["text"], json!(" "));
    assert_eq!(msg_item["status"], json!("completed"));
}

#[test]
fn redline_cc3_stripper_preserves_unparseable_multiline_data_block() {
    let sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_ml\",\"model\":\"up\",\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"secret\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_delta\ndata: not-json\ndata: still-not-json\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":3}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    let mut s = ThinkingStripper::new("text/event-stream");
    let mut out = Vec::new();
    for chunk in sse.as_bytes().chunks(5) {
        out.extend_from_slice(&s.feed(chunk));
    }
    out.extend_from_slice(&s.flush());
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains("event: content_block_delta\ndata: not-json\ndata: still-not-json\n\n"),
        "unparseable multi-line data block must be preserved byte-for-byte:\n{text}"
    );
    assert!(
        !text.contains("secret") && !text.contains("thinking"),
        "{text}"
    );
}

#[test]
fn redline_cc10_truncated_items_carry_incomplete_status_not_fake_completed() {
    use p429_translate::{anthropic_to_responses_object_opt, TranslatingWriter};
    use serde_json::json;

    // Non-stream blocked-response object: truncated max_tokens must not mark the message item completed.
    let msg = json!({
        "id": "msg_trunc_obj",
        "type": "message",
        "role": "assistant",
        "model": "up-m",
        "content": [{"type": "text", "text": "partial answer"}],
        "stop_reason": "max_tokens",
        "usage": {"input_tokens": 5, "output_tokens": 7}
    });
    let obj =
        anthropic_to_responses_object_opt(msg.as_object().unwrap(), "client-m", None, None, false);
    assert_eq!(obj["status"], json!("incomplete"));
    assert_eq!(obj["output"][0]["type"], json!("message"));
    assert_eq!(obj["output"][0]["status"], json!("incomplete"));
    assert_eq!(
        obj["output"][0]["content"][0]["text"],
        json!("partial answer")
    );

    let tool_msg = json!({
        "id": "msg_trunc_tool",
        "type": "message",
        "role": "assistant",
        "model": "up-m",
        "content": [{"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {"city": "GZ"}}],
        "stop_reason": "max_tokens",
        "usage": {"input_tokens": 5, "output_tokens": 7}
    });
    let tool_obj = anthropic_to_responses_object_opt(
        tool_msg.as_object().unwrap(),
        "client-m",
        None,
        None,
        false,
    );
    assert_eq!(tool_obj["status"], json!("incomplete"));
    assert_eq!(tool_obj["output"][0]["status"], json!("incomplete"));

    let done_msg = json!({
        "id": "msg_done_obj",
        "type": "message",
        "role": "assistant",
        "model": "up-m",
        "content": [{"type": "text", "text": "complete"}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 5, "output_tokens": 7}
    });
    let done_obj = anthropic_to_responses_object_opt(
        done_msg.as_object().unwrap(),
        "client-m",
        None,
        None,
        false,
    );
    assert_eq!(done_obj["status"], json!("completed"));
    assert_eq!(done_obj["output"][0]["status"], json!("completed"));

    // Live translated SSE stream: content_block_stop happens before message_delta gives stop_reason,
    // so the item done event must be deferred until the truthful final item status is known.
    let sse = thinking_then_text_sse(99, "max_tokens");
    for client_stream in [true, false] {
        let mut tw = TranslatingWriter::new(client_stream, "client-resp", None);
        tw.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/event-stream"),
        );
        tw.set_status(200);
        tw.write(sse.as_bytes());
        tw.finish();
        let body = String::from_utf8(tw.sink().body.clone()).unwrap();
        if client_stream {
            let evs = parse_sse_frames(&body);
            let msg_done = evs
                .iter()
                .find(|(e, v)| e == "response.output_item.done" && v["item"]["type"] == "message")
                .expect("message output_item.done event");
            assert_eq!(
                msg_done.1["item"]["status"],
                json!("incomplete"),
                "truncated message item done event must be incomplete: {body}"
            );
            assert_eq!(
                msg_done.1["item"]["content"][0]["text"],
                json!("visible answer"),
                "truncated item must keep its partial content: {body}"
            );
            let term = evs
                .iter()
                .find(|(e, _)| e == "response.incomplete" || e == "response.completed")
                .expect("terminal response event");
            assert_eq!(term.0, "response.incomplete");
            let items = term.1["response"]["output"].as_array().unwrap();
            let msg_item = items
                .iter()
                .find(|it| it["type"] == "message")
                .expect("message item in terminal response");
            assert_eq!(msg_item["status"], json!("incomplete"));
            assert_eq!(msg_item["content"][0]["text"], json!("visible answer"));
            assert_eq!(
                term.1["response"]["status"],
                json!("incomplete"),
                "top-level status stays truthful"
            );
        } else {
            let v: Value = serde_json::from_slice(&tw.sink().body).unwrap();
            assert_eq!(v["status"], json!("incomplete"));
            let items = v["output"].as_array().unwrap();
            let msg_item = items
                .iter()
                .find(|it| it["type"] == "message")
                .expect("message item in non-stream body");
            assert_eq!(msg_item["status"], json!("incomplete"));
            assert_eq!(msg_item["content"][0]["text"], json!("visible answer"));
        }
    }

    // Completed streams keep status completed on the message item done event and terminal output.
    let sse_done = thinking_then_text_sse(5, "end_turn");
    let mut tw = TranslatingWriter::new(true, "client-resp", None);
    tw.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    tw.set_status(200);
    tw.write(sse_done.as_bytes());
    tw.finish();
    let body = String::from_utf8(tw.sink().body.clone()).unwrap();
    let evs = parse_sse_frames(&body);
    let msg_done = evs
        .iter()
        .find(|(e, v)| e == "response.output_item.done" && v["item"]["type"] == "message")
        .expect("message output_item.done event");
    assert_eq!(msg_done.1["item"]["status"], json!("completed"));
    let term = evs
        .iter()
        .find(|(e, _)| e == "response.incomplete" || e == "response.completed")
        .expect("terminal response event");
    assert_eq!(term.0, "response.completed");
    let msg_item = term.1["response"]["output"]
        .as_array()
        .unwrap()
        .iter()
        .find(|it| it["type"] == "message")
        .unwrap();
    assert_eq!(msg_item["status"], json!("completed"));
}
