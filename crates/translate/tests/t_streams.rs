//! Faithful port of assigned Go `internal/translate` tests for target `t_streams`:
//! `chat_test.go`, `responses_adaptive_test.go`, `responses_effort_echo_test.go`.

mod support;

use std::sync::Arc;
use std::time::Duration;

use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::HeaderValue;
use p429_jsonutil::{obj_str, to_int64};
use p429_pipeline::{ProxyError, ProxyResponse};
use p429_translate::test_internals as ti;
use p429_translate::{
    ByteSink, ChatTranslatingWriter, ResponseControl, TranslatedKind, TranslatingWriter, WriterKind,
};
use serde_json::{json, Map, Value};
use support::{json_eq_go, MockNextReply, RecordingFlightTap};

fn obj_map(v: Value) -> Map<String, Value> {
    v.as_object().expect("expected JSON object").clone()
}

fn field<'a>(m: &'a Map<String, Value>, k: &str) -> &'a Value {
    m.get(k).unwrap_or(&Value::Null)
}

fn parse_json_obj(b: &[u8]) -> Map<String, Value> {
    p429_jsonutil::parse_go_value(b)
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_else(|| panic!("响应不是 JSON object: {}", String::from_utf8_lossy(b)))
}

fn chat_test_sse_fixture() -> String {
    concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_chat1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"deepseek-v4\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":12,\"cache_read_input_tokens\":3,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"先看看\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"get_weather\",\"input\":{}}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"city\\\":\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"北京\\\"}\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"text_delta\",\"text\":\"答案是\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"text_delta\",\"text\":\"晴天\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":9}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    )
    .to_string()
}

fn effort_echo_sse() -> String {
    concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_e1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"deepseek-v4-flash\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    )
    .to_string()
}

fn tool_turn_body(model: &str) -> Map<String, Value> {
    obj_map(json!({
        "model": model,
        "input": [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "查一下"}]},
            {"type": "function_call", "call_id": "c1", "name": "t", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "c1", "output": "结果"}
        ]
    }))
}

fn as_map_vec(items: &[Value]) -> Vec<Map<String, Value>> {
    items
        .iter()
        .map(|v| v.as_object().expect("array element object").clone())
        .collect()
}

fn map_array<'a>(m: &'a Map<String, Value>, k: &str) -> &'a [Value] {
    m.get(k)
        .and_then(|v| v.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[])
}

fn fn_m_ref<'a>(tcm: Option<&'a Map<String, Value>>) -> Option<&'a Map<String, Value>> {
    tcm.and_then(|m| m.get("function"))
        .and_then(|v| v.as_object())
}

// Port of chat_test.go:46-68 parseChatChunks, keeping Go's fatal error on non-JSON data lines.
fn parse_chat_chunks_strict(body: &str) -> (Vec<Map<String, Value>>, bool) {
    let mut chunks = Vec::new();
    let mut done = false;
    for block in body.split("\n\n") {
        for line in block.split('\n') {
            let Some(payload) = line.strip_prefix("data: ") else {
                continue;
            };
            if payload == "[DONE]" {
                done = true;
                continue;
            }
            let m = p429_jsonutil::parse_go_value(payload.as_bytes())
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_else(|| panic!("chunk 不是 JSON: {payload}"));
            chunks.push(m);
        }
    }
    (chunks, done)
}

fn new_chat_writer_with_head(
    client_stream: bool,
    include_usage: bool,
    model: &str,
    content_type: &str,
    status: u16,
) -> ChatTranslatingWriter {
    let mut tw = ChatTranslatingWriter::new(client_stream, include_usage, model);
    tw.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_str(content_type).expect("valid content-type"),
    );
    tw.set_status(status);
    tw
}

fn new_resp_writer_with_head(
    client_stream: bool,
    model: &str,
    content_type: &str,
    status: u16,
) -> TranslatingWriter {
    let mut tw = TranslatingWriter::new(client_stream, model, None);
    tw.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_str(content_type).expect("valid content-type"),
    );
    tw.set_status(status);
    tw
}

fn event_block<'a>(body: &'a str, ev: &str) -> &'a str {
    let needle = format!("event: {ev}");
    let i = body
        .find(&needle)
        .unwrap_or_else(|| panic!("缺 {ev} 事件 in:\n{body}"));
    let rest = &body[i..];
    let j = rest.find("\n\n").unwrap_or(rest.len());
    &rest[..j]
}

// Go responseSkeleton carries reasoning on response.created and response.in_progress
// (responses_stream.go:152-161, 217-222), and buildFinalResponse carries it on response.completed.
fn assert_events_reasoning(body: &str, expected: Option<&Value>) {
    let (names, datas) = support::resp_stream_events(body);
    support::assert_seq_numbers_named(&names, &datas);
    assert_eq!(
        names.first().map(|s| s.as_str()),
        Some("response.created"),
        "first event"
    );
    assert_eq!(
        names.get(1).map(|s| s.as_str()),
        Some("response.in_progress"),
        "second event"
    );
    assert_eq!(
        names.last().map(|s| s.as_str()),
        Some("response.completed"),
        "last event"
    );
    for ev in [
        "response.created",
        "response.in_progress",
        "response.completed",
    ] {
        let idx = names
            .iter()
            .position(|n| n == ev)
            .unwrap_or_else(|| panic!("missing {ev}"));
        let got = datas[idx].get("response").and_then(|v| v.get("reasoning"));
        match expected {
            Some(w) => assert!(
                json_eq_go(got.unwrap_or(&Value::Null), w),
                "{ev} reasoning={got:?}, want {w}"
            ),
            None => assert!(got.is_none(), "{ev} 不应有 reasoning: {got:?}"),
        }
    }
}

async fn collect_resp(resp: ProxyResponse) -> (u16, http::HeaderMap, Vec<u8>) {
    let (st, h, b) = tokio::time::timeout(Duration::from_secs(15), resp.collect(64 << 20))
        .await
        .expect("collect response body timeout")
        .expect("collect response body");
    (st.as_u16(), h, b)
}

// ===== chat_test.go =====

#[test]
fn test_chat_to_anthropic_tool_loop() {
    assert_eq!(support::chat_test_sse(), chat_test_sse_fixture());
    let body = obj_map(json!({
        "model": "grok-4.6",
        "messages": [
            {"role": "system", "content": "You are Grok."},
            {"role": "user", "content": "天气?"},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "call_1", "type": "function", "function": {
                    "name": "get_weather", "arguments": "{\"city\":\"北京\"}"
                }}
            ]},
            {"role": "tool", "tool_call_id": "call_1", "content": "晴 25C"}
        ],
        "tools": [{"type": "function", "function": {
            "name": "get_weather",
            "description": "weather",
            "parameters": {"type": "object", "properties": {"city": {"type": "string"}}}
        }}],
        "tool_choice": {"type": "function", "function": {"name": "get_weather"}},
        "max_tokens": 4096
    }));
    let (out, _reg) =
        p429_translate::responses_to_anthropic(&p429_translate::chat_to_responses(&body))
            .expect("responsesToAnthropic(chatToResponses(body)) failed");

    assert_eq!(
        out.get("system").and_then(|v| v.as_str()),
        Some("You are Grok."),
        "system={:?}",
        out.get("system")
    );
    assert_eq!(
        to_int64(field(&out, "max_tokens")),
        4096,
        "max_tokens={:?}",
        out.get("max_tokens")
    );
    let tools = map_array(&out, "tools");
    assert_eq!(tools.len(), 1, "tools={tools:?}");
    assert_eq!(
        obj_str(tools[0].as_object(), "name"),
        "get_weather",
        "tool name mismatch"
    );
    let tc = out.get("tool_choice").and_then(|v| v.as_object());
    assert_eq!(obj_str(tc, "type"), "tool", "tool_choice={tc:?}");
    assert_eq!(obj_str(tc, "name"), "get_weather", "tool_choice={tc:?}");

    let msgs = out
        .get("messages")
        .and_then(|v| v.as_array())
        .expect("out[messages] array");
    assert_eq!(
        msgs.len(),
        3,
        "messages 数={}, want 3: {msgs:?}",
        msgs.len()
    );
    let asst = msgs[1]
        .get("content")
        .and_then(|v| v.as_array())
        .expect("assistant content array");
    assert_eq!(asst.len(), 1, "assistant 内容={asst:?}");
    assert_eq!(
        obj_str(asst[0].as_object(), "type"),
        "tool_use",
        "assistant 内容={asst:?}"
    );
    let tu = asst[0].as_object();
    assert_eq!(obj_str(tu, "id"), "call_1", "tool_use={tu:?}");
    assert_eq!(obj_str(tu, "name"), "get_weather", "tool_use={tu:?}");
    assert!(json_eq_go(
        field(tu.unwrap(), "input"),
        &json!({"city": "北京"})
    ));

    let m2 = msgs[2].as_object().expect("msgs[2] object");
    let results = ti::message_block_ids(m2, "tool_result", "tool_use_id");
    assert_eq!(
        results,
        vec!["call_1".to_string()],
        "tool_result ids={results:?}"
    );
}

#[test]
fn test_chat_tool_choice_keywords() {
    for (input, want) in [("auto", "auto"), ("none", "none"), ("required", "any")] {
        let body = obj_map(json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{"type": "function", "function": {
                "name": "f", "parameters": {"type": "object"}
            }}],
            "tool_choice": input
        }));
        let (out, _reg) =
            p429_translate::responses_to_anthropic(&p429_translate::chat_to_responses(&body))
                .unwrap_or_else(|e| panic!("{input}: {e}"));
        let got = obj_str(out.get("tool_choice").and_then(|v| v.as_object()), "type");
        assert_eq!(got, want, "tool_choice {input} → {got}, want {want}");
    }
}

#[test]
fn test_chat_image_content() {
    let body = obj_map(json!({
        "model": "grok-4.6",
        "messages": [{"role": "user", "content": [
            {"type": "text", "text": "看图"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}
        ]}]
    }));
    let (out, _reg) =
        p429_translate::responses_to_anthropic(&p429_translate::chat_to_responses(&body))
            .expect("responsesToAnthropic failed");
    let msgs = out
        .get("messages")
        .and_then(|v| v.as_array())
        .expect("messages array");
    let blocks = msgs[0]
        .get("content")
        .and_then(|v| v.as_array())
        .expect("content blocks");
    assert_eq!(blocks.len(), 2, "blocks={blocks:?}");
    assert_eq!(
        obj_str(blocks[0].as_object(), "type"),
        "text",
        "blocks[0]={:?}",
        blocks[0]
    );
    assert_eq!(obj_str(blocks[0].as_object(), "text"), "看图");
    let img = blocks[1].as_object();
    let src = blocks[1].get("source").and_then(|v| v.as_object());
    assert_eq!(obj_str(img, "type"), "image");
    assert_eq!(obj_str(src, "type"), "base64");
    assert_eq!(obj_str(src, "media_type"), "image/png");
    assert_eq!(obj_str(src, "data"), "AAAA");
    let img_ok = obj_str(img, "type") == "image"
        && obj_str(src, "type") == "base64"
        && obj_str(src, "media_type") == "image/png"
        && obj_str(src, "data") == "AAAA";
    assert!(img_ok, "image block={img:?}");
}

#[test]
fn test_chat_translating_writer_stream() {
    let mut tw = new_chat_writer_with_head(true, true, "grok-4.6", "text/event-stream", 200);
    tw.write(chat_test_sse_fixture().as_bytes());
    tw.finish();

    assert_eq!(tw.sink().status, 200);
    assert_eq!(
        tw.sink().header("Content-Type").as_deref(),
        Some("text/event-stream")
    );
    let body = tw.sink().body_str();
    assert!(
        body.ends_with("data: [DONE]\n\n"),
        "流末尾缺 data: [DONE]: {body}"
    );
    assert_eq!(
        body.matches("data: [DONE]\n\n").count(),
        1,
        "exactly one [DONE] marker"
    );

    let (chunks, done) = parse_chat_chunks_strict(&body);
    let (support_chunks, support_done) = support::parse_chat_chunks(&body);
    assert_eq!(chunks, support_chunks);
    assert_eq!(done, support_done);
    assert!(done, "流末尾缺 data: [DONE]");
    assert!(!chunks.is_empty(), "没有任何 chunk");

    let mut content = String::new();
    let mut reasoning = String::new();
    let mut args = String::new();
    let mut saw_role = false;
    let mut saw_tool_start = false;
    let mut saw_finish = false;
    let mut saw_usage = false;
    let mut finish_reason = String::new();

    for c in &chunks {
        assert_eq!(
            c.get("object").and_then(|v| v.as_str()),
            Some("chat.completion.chunk"),
            "object={:?}",
            c.get("object")
        );
        let choices = c.get("choices").and_then(|v| v.as_array());
        if choices.map(|a| a.is_empty()).unwrap_or(false) {
            let Some(u) = c.get("usage").and_then(|v| v.as_object()) else {
                panic!("空 choices 的 chunk 缺 usage: {c:?}");
            };
            saw_usage = true;
            assert_eq!(
                (
                    to_int64(field(u, "prompt_tokens")),
                    to_int64(field(u, "completion_tokens")),
                    to_int64(field(u, "total_tokens"))
                ),
                (15, 9, 24),
                "usage={u:?}, want prompt 15 / completion 9 / total 24"
            );
            let cd = u.get("prompt_tokens_details").and_then(|v| v.as_object());
            assert_eq!(
                cd.map(|m| to_int64(field(m, "cached_tokens"))),
                Some(3),
                "cached_tokens={cd:?}"
            );
            continue;
        }
        let ch = choices
            .and_then(|a| a.first())
            .and_then(|v| v.as_object())
            .expect("choice[0] object");
        let delta = ch.get("delta").and_then(|v| v.as_object());
        if obj_str(delta, "role") == "assistant" {
            saw_role = true;
        }
        content.push_str(obj_str(delta, "content"));
        reasoning.push_str(obj_str(delta, "reasoning_content"));
        if let Some(tcs) = delta
            .and_then(|d| d.get("tool_calls"))
            .and_then(|v| v.as_array())
        {
            for tcs_item in tcs {
                let tcm = tcs_item.as_object();
                assert_eq!(
                    tcm.and_then(|m| m.get("index")).map(to_int64).unwrap_or(0),
                    0,
                    "tool_calls index={:?}, want 0",
                    tcm.and_then(|m| m.get("index"))
                );
                if obj_str(tcm, "id") == "call_36ecaf6f45555cc89a73f2c3"
                    && obj_str(tcm, "type") == "function"
                {
                    let fn_m = tcm
                        .and_then(|m| m.get("function"))
                        .and_then(|v| v.as_object());
                    if obj_str(fn_m, "name") == "get_weather" {
                        saw_tool_start = true;
                    }
                }
                if let Some(fn_m) = fn_m_ref(tcm) {
                    args.push_str(obj_str(Some(fn_m), "arguments"));
                }
            }
        }
        if let Some(fr) = ch.get("finish_reason").and_then(|v| v.as_str()) {
            if !fr.is_empty() {
                saw_finish = true;
                finish_reason = fr.to_string();
            }
        }
    }

    assert!(saw_role, "缺首个 role=assistant chunk");
    assert_eq!(content, "答案是晴天", "content={content:?}");
    assert_eq!(reasoning, "先看看", "reasoning_content={reasoning:?}");
    assert!(saw_tool_start, "缺 tool_calls 起始 chunk（id/type/name）");
    assert_eq!(args, r#"{"city":"北京"}"#, "arguments={args:?}");
    assert!(
        saw_finish && finish_reason == "tool_calls",
        "finish_reason={finish_reason:?}, want tool_calls"
    );
    assert!(saw_usage, "include_usage=true 时缺 usage chunk");

    // Positive control: canonical empty-choices usage chunk is the final data chunk before [DONE].
    let last = chunks.last().expect("non-empty chunks");
    assert_eq!(
        last.get("choices")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(0)
    );
    assert_eq!(
        chunks[chunks.len() - 2]
            .get("choices")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("finish_reason"))
            .and_then(|v| v.as_str()),
        Some("tool_calls")
    );

    // Negative control for include_usage=false: same completion stream and [DONE], zero usage chunks.
    let mut tw_off = new_chat_writer_with_head(true, false, "grok-4.6", "text/event-stream", 200);
    tw_off.write(chat_test_sse_fixture().as_bytes());
    tw_off.finish();
    assert_eq!(
        tw_off.sink().header("Content-Type").as_deref(),
        Some("text/event-stream")
    );
    let body_off = tw_off.sink().body_str();
    assert!(body_off.ends_with("data: [DONE]\n\n"));
    let (chunks_off, done_off) = parse_chat_chunks_strict(&body_off);
    assert!(done_off);
    assert!(!chunks_off.is_empty());
    for c in &chunks_off {
        let choices = c
            .get("choices")
            .and_then(|v| v.as_array())
            .expect("choices array");
        assert!(
            !choices.is_empty(),
            "include_usage=false 不应发 usage-only chunk: {c:?}"
        );
        assert!(
            c.get("usage").is_none(),
            "include_usage=false 常规 chunk 不带 usage: {c:?}"
        );
    }
}

#[test]
fn test_chat_translating_writer_non_stream_client() {
    let mut tw = new_chat_writer_with_head(false, false, "grok-4.6", "text/event-stream", 200);
    tw.write(chat_test_sse_fixture().as_bytes());
    tw.finish();

    assert_eq!(
        tw.sink().header("Content-Type").as_deref(),
        Some("application/json")
    );
    assert_eq!(tw.sink().status, 200);
    let m = parse_json_obj(&tw.sink().body);
    assert_eq!(
        m.get("object").and_then(|v| v.as_str()),
        Some("chat.completion"),
        "object={:?}",
        m.get("object")
    );
    let choices = map_array(&m, "choices");
    assert!(!choices.is_empty());
    let choice = choices[0].as_object();
    let msg = choices[0].get("message").and_then(|v| v.as_object());
    assert_eq!(obj_str(msg, "role"), "assistant");
    assert_eq!(
        obj_str(msg, "content"),
        "答案是晴天",
        "content={:?}",
        msg.and_then(|x| x.get("content"))
    );
    assert_eq!(
        obj_str(msg, "reasoning_content"),
        "先看看",
        "reasoning_content={:?}",
        msg.and_then(|x| x.get("reasoning_content"))
    );
    let tcs = msg.map(|x| map_array(x, "tool_calls")).unwrap_or(&[]);
    assert_eq!(tcs.len(), 1, "tool_calls={tcs:?}");
    let tc = tcs[0].as_object();
    let fn_m = fn_m_ref(tc);
    assert_eq!(
        obj_str(tc, "id"),
        "call_36ecaf6f45555cc89a73f2c3",
        "tool_call={tc:?}"
    );
    assert_eq!(obj_str(tc, "type"), "function");
    assert_eq!(obj_str(fn_m, "name"), "get_weather", "tool_call={tc:?}");
    assert_eq!(
        obj_str(fn_m, "arguments"),
        r#"{"city":"北京"}"#,
        "tool_call={tc:?}"
    );
    assert_eq!(
        obj_str(choice, "finish_reason"),
        "tool_calls",
        "finish_reason={:?}",
        choice.and_then(|c| c.get("finish_reason"))
    );
    let u = m.get("usage").and_then(|v| v.as_object());
    assert_eq!(
        (
            u.map(|x| to_int64(field(x, "prompt_tokens"))),
            u.map(|x| to_int64(field(x, "completion_tokens")))
        ),
        (Some(15), Some(9)),
        "usage={u:?}"
    );
    assert_eq!(u.map(|x| to_int64(field(x, "total_tokens"))), Some(24));
    assert_eq!(
        u.and_then(|x| x.get("prompt_tokens_details"))
            .and_then(|v| v.as_object())
            .map(|d| to_int64(field(d, "cached_tokens"))),
        Some(3)
    );
}

#[test]
fn test_chat_translating_writer_buffered_json() {
    let mut tw = new_chat_writer_with_head(false, false, "grok-4.6", "application/json", 200);
    let msg = concat!(
        r#"{"id":"msg_x","type":"message","role":"assistant","model":"deepseek-v4","content":["#,
        r#"{"type":"text","text":"hi"},"#,
        r#"{"type":"tool_use","id":"t1","name":"f","input":{"a":1}}],"stop_reason":"tool_use","#,
        r#""usage":{"input_tokens":5,"output_tokens":2}}"#
    );
    tw.write(msg.as_bytes());
    tw.finish();

    assert_eq!(tw.sink().status, 200);
    assert_eq!(
        tw.sink().header("Content-Type").as_deref(),
        Some("application/json")
    );
    let m = parse_json_obj(&tw.sink().body);
    let choice = m
        .get("choices")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_object());
    let cm = choice
        .and_then(|c| c.get("message"))
        .and_then(|v| v.as_object());
    assert_eq!(
        obj_str(cm, "content"),
        "hi",
        "content={:?}",
        cm.and_then(|x| x.get("content"))
    );
    assert_eq!(obj_str(cm, "role"), "assistant");
    let tcs = cm.map(|x| map_array(x, "tool_calls")).unwrap_or(&[]);
    assert_eq!(tcs.len(), 1, "tool_calls={tcs:?}");
    let tc0 = tcs[0].as_object();
    assert_eq!(
        obj_str(fn_m_ref(tc0), "arguments"),
        r#"{"a":1}"#,
        "arguments mismatch"
    );
    assert_eq!(obj_str(tc0, "id"), "call_424c5413a6191748e3fdc0f5");
    assert_eq!(obj_str(fn_m_ref(tc0), "name"), "f");
    assert_eq!(obj_str(choice, "finish_reason"), "tool_calls");

    // Exercise every finishReason branch through observable non-stream chat.completion JSON.
    for (stop_reason, want_fr) in [
        ("end_turn", "stop"),
        ("max_tokens", "length"),
        ("model_context_window_exceeded", "length"),
        ("refusal", "content_filter"),
        ("tool_use", "tool_calls"),
        ("unexpected_stop", "stop"),
    ] {
        let mut w = new_chat_writer_with_head(false, false, "m", "application/json", 200);
        let raw = json!({
            "id": "msg_sr", "type": "message", "role": "assistant", "model": "m",
            "content": [{"type": "text", "text": "x"}], "stop_reason": stop_reason,
            "usage": {"input_tokens": 2, "output_tokens": 1}
        })
        .to_string();
        w.write(raw.as_bytes());
        w.finish();
        let mm = parse_json_obj(&w.sink().body);
        let fr = mm
            .get("choices")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("finish_reason"))
            .and_then(|v| v.as_str());
        assert_eq!(
            fr,
            Some(want_fr),
            "stop_reason {stop_reason} -> finish_reason {fr:?}"
        );
        assert_eq!(
            mm.get("usage")
                .and_then(|v| v.get("prompt_tokens"))
                .map(to_int64),
            Some(2)
        );
    }
}

#[test]
fn test_chat_translating_writer_buffered_error() {
    let mut tw = new_chat_writer_with_head(true, false, "grok-4.6", "application/json", 400);
    tw.write(br#"{"error":{"type":"invalid_request_error","message":"nope"}}"#);
    tw.finish();

    assert_eq!(
        tw.sink().status,
        400,
        "status={}, want 400",
        tw.sink().status
    );
    assert_eq!(
        tw.sink().header("Content-Type").as_deref(),
        Some("application/json")
    );
    assert_eq!(
        String::from_utf8_lossy(&tw.sink().body),
        "{\"error\":{\"code\":null,\"message\":\"nope\",\"param\":null,\"type\":\"invalid_request_error\"}}\n"
    );
    let m = parse_json_obj(&tw.sink().body);
    let err_obj = m.get("error").and_then(|v| v.as_object());
    assert_eq!(obj_str(err_obj, "message"), "nope", "error={err_obj:?}");
    assert_eq!(
        obj_str(err_obj, "type"),
        "invalid_request_error",
        "error={err_obj:?}"
    );
}

#[test]
fn test_chat_translating_writer_interrupted() {
    let partial = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_p\",\"model\":\"m\",\"usage\":{\"input_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"半\"}}\n\n"
    );
    assert_eq!(support::interrupted_sse(), partial);

    let mut tw = new_chat_writer_with_head(true, false, "m", "text/event-stream", 200);
    tw.write(partial.as_bytes());
    tw.finish();
    let body = tw.sink().body_str();
    assert!(
        body.contains("\"error\""),
        "流式中断应发 error chunk, got {body}"
    );
    assert_eq!(tw.sink().status, 200);
    assert!(body.contains("upstream stream interrupted"), "got {body}");
    assert!(body.contains("半"), "已发出的增量保留: {body}");

    let mut tw2 = new_chat_writer_with_head(false, false, "m", "text/event-stream", 200);
    tw2.write(partial.as_bytes());
    tw2.finish();
    assert_eq!(
        tw2.sink().status,
        502,
        "非流式中断 status={}, want 502",
        tw2.sink().status
    );
    assert_eq!(
        tw2.sink().header("Content-Type").as_deref(),
        Some("application/json")
    );
    let body2 = tw2.sink().body_str();
    assert!(
        body2.contains("\"error\""),
        "502 响应缺 error 对象: {body2}"
    );
    assert!(
        !body2.contains("chat.completion"),
        "非流式中断绝不发部分 chat.completion: {body2}"
    );
    let m2 = parse_json_obj(&tw2.sink().body);
    let e2 = m2.get("error").and_then(|v| v.as_object());
    assert_eq!(obj_str(e2, "type"), "api_error");
    assert_eq!(obj_str(e2, "message"), "upstream stream interrupted");

    // Positive control: complete stream for non-streaming client produces 200 chat.completion.
    let mut ok = new_chat_writer_with_head(false, false, "m", "text/event-stream", 200);
    ok.write(chat_test_sse_fixture().as_bytes());
    ok.finish();
    assert_eq!(ok.sink().status, 200);
    let okm = parse_json_obj(&ok.sink().body);
    assert_eq!(
        okm.get("object").and_then(|v| v.as_str()),
        Some("chat.completion")
    );
}

#[tokio::test]
async fn test_serve_chat_completions_translates_body() {
    let state = support::test_translate_state();
    let captured: support::CapturedRequests = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let next = support::mock_next_recording(
        MockNextReply::sse(chat_test_sse_fixture()),
        captured.clone(),
    );
    let handler = p429_translate::chat_completions_handler(state, next);
    let req = support::proxy_req(
        "POST",
        "/v1/chat/completions",
        r#"{"model":"grok-4.6","stream":true,"stream_options":{"include_usage":true},"messages":[{"role":"user","content":"hi"}]}"#,
    );
    let (st, hmap, out) = tokio::time::timeout(
        Duration::from_secs(15),
        support::call_next_string(&handler, req),
    )
    .await
    .expect("chat handler timeout");

    assert_eq!(st, 200);
    assert_eq!(
        hmap.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("text/event-stream")
    );
    assert!(
        out.contains("\"chat.completion.chunk\"") && out.contains("data: [DONE]"),
        "响应流不是 chat chunks: {out}"
    );
    assert!(out.ends_with("data: [DONE]\n\n"), "stream tail: {out}");
    {
        let caps = captured.lock();
        assert_eq!(caps.len(), 1);
        assert_eq!(
            caps[0].path(),
            "/v1/messages",
            "内部转发路径={}",
            caps[0].path()
        );
        let seen_body = p429_jsonutil::parse_go_value(&caps[0].body).expect("inner JSON");
        assert_eq!(
            seen_body.get("stream").and_then(|v| v.as_bool()),
            Some(true),
            "转译体缺 stream:true: {seen_body}"
        );
    }

    // Remote peer on direct async entry gets local-only 403 without calling inner next.
    let st_state = support::test_translate_state();
    let remote_captured: support::CapturedRequests = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let remote_next = support::mock_next_recording(
        MockNextReply::sse(chat_test_sse_fixture()),
        remote_captured.clone(),
    );
    let remote_req = support::proxy_req_with_remote(
        "POST",
        "/v1/chat/completions",
        "192.0.2.9:1234",
        r#"{"model":"grok-4.6","messages":[{"role":"user","content":"hi"}]}"#,
    );
    let resp = tokio::time::timeout(
        Duration::from_secs(10),
        p429_translate::serve_chat_completions(st_state, remote_next, remote_req),
    )
    .await
    .expect("serve_chat_completions timeout")
    .expect("serve_chat_completions result");
    let (rst, rh, rb) = collect_resp(resp).await;
    assert_eq!(rst, 403);
    assert_eq!(
        rh.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(String::from_utf8_lossy(&rb), "forbidden (local only)\n");
    assert!(
        remote_captured.lock().is_empty(),
        "remote 403 must not reach inner next"
    );
}

#[tokio::test]
async fn chat_lane_client_headers_meta_ctrl_and_errors() {
    let state = support::test_translate_state();
    let captured: support::CapturedRequests = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let tap = Arc::new(RecordingFlightTap::new());
    let next: p429_translate::NextHandler = {
        let captured = captured.clone();
        let tap = tap.clone();
        Arc::new(move |req: p429_translate::ProxyRequest| {
            captured.lock().push(req.clone());
            let tap = tap.clone();
            Box::pin(async move {
                if let Some(ctrl) = &req.meta.ctrl {
                    ctrl.set_down_tap(tap);
                }
                Ok(ProxyResponse::from_bytes(
                    200,
                    "text/event-stream",
                    chat_test_sse_fixture(),
                ))
            })
        })
    };
    let handler = p429_translate::chat_completions_handler(state.clone(), next.clone());

    let raw1 = r#"{"model":"grok-4.6","stream":true,"stream_options":{"include_usage":true},"prompt_cache_key":"conv-must-drop","messages":[{"role":"user","content":"hi"}]}"#;
    let mut req1 = support::proxy_req("POST", "/v1/chat/completions", raw1);
    req1.headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=client"),
    );
    req1.headers
        .insert(AUTHORIZATION, HeaderValue::from_static("Bearer tok-123"));
    req1.headers
        .insert("x-api-key", HeaderValue::from_static("xak-456"));
    req1.headers
        .insert("chatgpt-account-id", HeaderValue::from_static("acct-999"));
    req1.headers
        .insert("openai-organization", HeaderValue::from_static("org-1"));
    req1.headers
        .insert("openai-project", HeaderValue::from_static("proj-1"));
    req1.headers
        .insert("openai-beta", HeaderValue::from_static("assistants=v2"));
    req1.meta.conv_id = "incoming-conv".to_string();

    let resp1 = tokio::time::timeout(
        Duration::from_secs(15),
        p429_translate::serve_chat_completions(state.clone(), next.clone(), req1),
    )
    .await
    .expect("serve_chat_completions timeout")
    .expect("serve_chat_completions ok");
    let (st1, h1, b1) = collect_resp(resp1).await;
    assert_eq!(st1, 200);
    assert_eq!(
        h1.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("text/event-stream")
    );
    let text1 = String::from_utf8_lossy(&b1);
    assert!(text1.contains("\"chat.completion.chunk\"") && text1.ends_with("data: [DONE]\n\n"));
    assert_eq!(
        tap.down_bytes(),
        b1,
        "ChatTranslate down_tap tees exact client bytes"
    );
    assert_eq!(
        tap.refresh_count(),
        1,
        "bridge refreshes down_tap once after finish"
    );

    {
        let caps = captured.lock();
        assert_eq!(caps.len(), 1);
        let r2 = &caps[0];
        assert_eq!(r2.method.as_str(), "POST");
        assert_eq!(r2.path(), "/v1/messages");
        let mut keys: Vec<&str> = r2.headers.keys().map(|k| k.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "anthropic-version",
                "authorization",
                "content-type",
                "x-api-key"
            ]
        );
        assert_eq!(r2.header("content-type"), "application/json");
        assert_eq!(r2.header("anthropic-version"), "2023-06-01");
        assert_eq!(r2.header("authorization"), "Bearer tok-123");
        assert_eq!(r2.header("x-api-key"), "xak-456");
        assert!(r2.headers.get("chatgpt-account-id").is_none());
        assert!(r2.headers.get("openai-organization").is_none());
        assert!(r2.headers.get("openai-project").is_none());
        assert!(r2.headers.get("openai-beta").is_none());
        for k in r2.headers.keys() {
            assert!(
                !k.as_str().starts_with("openai-"),
                "leaked OpenAI header {k}"
            );
        }

        assert_eq!(r2.meta.translated, TranslatedKind::Chat);
        assert_eq!(r2.meta.conv_id, "");
        assert_eq!(r2.meta.think, "");
        assert_eq!(r2.meta.req_down.as_deref(), Some(raw1.as_bytes()));
        let ctrl = r2.meta.ctrl.as_ref().expect("chat meta.ctrl present");
        assert_eq!(ctrl.kind, WriterKind::ChatTranslate);
        assert!(ctrl.supports_down_tap());
        assert!(!ctrl.supports_resp_hooks());
        ctrl.set_search_triple("https://u.example/", "api-key", "model-x");
        ctrl.set_reasoning_effort("high");
        ctrl.clear_reasoning_effort();
        ctrl.arm_search_guard("fixed", |_| {});
        assert!(ctrl.peek_triple().is_none());
        assert!(ctrl.peek_reasoning_effort().is_none());
        assert!(ctrl.peek_guard().is_none());
        assert!(
            ctrl.down_tap().is_some(),
            "ChatTranslate down_tap is supported"
        );

        let inner = parse_json_obj(&r2.body);
        assert_eq!(inner.get("stream").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            inner.get("model").and_then(|v| v.as_str()),
            Some("grok-4.6")
        );
        assert!(inner.get("stream_options").is_none());
    }

    // Negative control: missing or empty auth headers are NOT copied, only the 2 Anthropic headers go out.
    for (label, auth_val, xak_val) in [("absent", None, None), ("empty", Some(""), Some(""))] {
        let inner_captured: support::CapturedRequests =
            Arc::new(parking_lot::Mutex::new(Vec::new()));
        let inner_next = support::mock_next_recording(
            MockNextReply::sse(chat_test_sse_fixture()),
            inner_captured.clone(),
        );
        let mut r = support::proxy_req(
            "POST",
            "/v1/chat/completions",
            r#"{"model":"grok-4.6","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
        );
        if let Some(v) = auth_val {
            r.headers.insert(
                AUTHORIZATION,
                HeaderValue::from_str(v).expect("auth header value"),
            );
        }
        if let Some(v) = xak_val {
            r.headers.insert(
                "x-api-key",
                HeaderValue::from_str(v).expect("x-api-key header value"),
            );
        }
        let resp = tokio::time::timeout(
            Duration::from_secs(15),
            p429_translate::serve_chat_completions(state.clone(), inner_next, r),
        )
        .await
        .expect("auth negative control timeout")
        .expect("auth negative control ok");
        let (cst, _, cb) = collect_resp(resp).await;
        assert_eq!(cst, 200, "auth {label} control status");
        assert!(String::from_utf8_lossy(&cb).contains("\"chat.completion.chunk\""));

        let caps = inner_captured.lock();
        assert_eq!(caps.len(), 1, "auth {label} control inner call count");
        let r2 = &caps[0];
        let mut keys: Vec<&str> = r2.headers.keys().map(|k| k.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec!["anthropic-version", "content-type"],
            "auth {label}: no auth headers forwarded"
        );
        assert!(r2.headers.get(AUTHORIZATION).is_none());
        assert!(r2.headers.get("x-api-key").is_none());
        assert_eq!(r2.header("content-type"), "application/json");
        assert_eq!(r2.header("anthropic-version"), "2023-06-01");
    }

    // include_usage omitted with stream:true -> SSE chunks without usage-only chunk, still [DONE].
    let req_no_usage = support::proxy_req(
        "POST",
        "/v1/chat/completions",
        r#"{"model":"grok-4.6","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    );
    let (st_nu, _, body_nu) = tokio::time::timeout(
        Duration::from_secs(15),
        support::call_next_string(&handler, req_no_usage),
    )
    .await
    .expect("chat no-usage timeout");
    assert_eq!(st_nu, 200);
    assert!(body_nu.ends_with("data: [DONE]\n\n"));
    let (chunks_nu, done_nu) = parse_chat_chunks_strict(&body_nu);
    assert!(done_nu && !chunks_nu.is_empty());
    assert!(
        chunks_nu
            .iter()
            .all(|c| !map_array(c, "choices").is_empty()),
        "unexpected usage chunk: {chunks_nu:?}"
    );

    // Non-stream client: upstream still gets stream:true, client gets chat.completion JSON with usage.
    let req_nonstream = support::proxy_req(
        "POST",
        "/v1/chat/completions",
        r#"{"model":"grok-4.6","stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    );
    let (st_ns, h_ns, body_ns) = tokio::time::timeout(
        Duration::from_secs(15),
        support::call_next_string(&handler, req_nonstream),
    )
    .await
    .expect("chat non-stream timeout");
    assert_eq!(st_ns, 200);
    assert_eq!(
        h_ns.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("application/json")
    );
    let ns_json: Value = serde_json::from_str(&body_ns).expect("non-stream chat JSON");
    assert_eq!(ns_json["object"], "chat.completion");
    assert_eq!(ns_json["choices"][0]["message"]["content"], "答案是晴天");
    assert_eq!(to_int64(&ns_json["usage"]["prompt_tokens"]), 15);

    // Non-200 upstream errors become write_chat_error responses with exact status/type/message.
    for (up_status, up_ct, up_body, want_status, want_typ, want_msg, want_raw) in [
        (
            429u16,
            "application/json",
            r#"{"error":{"type":"rate_limit_error","message":"slow down"}}"#,
            429u16,
            "rate_limit_error",
            "slow down",
            "{\"error\":{\"code\":\"rate_limit_exceeded\",\"message\":\"slow down\",\"param\":null,\"type\":\"rate_limit_error\"}}\n",
        ),
        (
            400,
            "application/json",
            r#"{"error":{"type":"invalid_request_error","message":"bad field"}}"#,
            400,
            "invalid_request_error",
            "bad field",
            "{\"error\":{\"code\":null,\"message\":\"bad field\",\"param\":null,\"type\":\"invalid_request_error\"}}\n",
        ),
        (
            502,
            "text/plain",
            "upstream exploded",
            502,
            "api_error",
            "upstream exploded",
            "{\"error\":{\"code\":\"server_error\",\"message\":\"upstream exploded\",\"param\":null,\"type\":\"api_error\"}}\n",
        ),
    ] {
        let next_err = support::mock_next(MockNextReply::bytes(
            up_status,
            up_ct,
            up_body.as_bytes().to_vec(),
        ));
        let req_e = support::proxy_req(
            "POST",
            "/v1/chat/completions",
            r#"{"model":"grok-4.6","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
        );
        let r = tokio::time::timeout(
            Duration::from_secs(10),
            p429_translate::serve_chat_completions(state.clone(), next_err, req_e),
        )
        .await
        .expect("error upstream timeout")
        .expect("serve_chat_completions returns Ok");
        let (est, eh, eb) = collect_resp(r).await;
        assert_eq!(est, want_status, "non-200 status preserved");
        assert_eq!(
            eh.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
            Some("application/json")
        );
        assert_eq!(
            String::from_utf8_lossy(&eb),
            want_raw,
            "exact write_chat_error body"
        );
        let em = parse_json_obj(&eb);
        assert_eq!(
            obj_str(em.get("error").and_then(|v| v.as_object()), "type"),
            want_typ
        );
        assert_eq!(
            obj_str(em.get("error").and_then(|v| v.as_object()), "message"),
            want_msg
        );

        let expected_wce = p429_translate::write_chat_error(want_status, want_typ, want_msg);
        let (wst, wh, wb) = collect_resp(expected_wce).await;
        assert_eq!((est, eb.clone()), (wst, wb));
        assert_eq!(eh.get(CONTENT_TYPE), wh.get(CONTENT_TYPE));
    }

    // Transport error from next -> 502 api_error JSON.
    let next_transport_err = support::mock_next(MockNextReply::error("dial upstream failed"));
    let req_te = support::proxy_req(
        "POST",
        "/v1/chat/completions",
        r#"{"model":"grok-4.6","messages":[{"role":"user","content":"hi"}]}"#,
    );
    let r_te = tokio::time::timeout(
        Duration::from_secs(10),
        p429_translate::serve_chat_completions(state.clone(), next_transport_err, req_te),
    )
    .await
    .expect("transport error timeout")
    .expect("transport error mapped to HTTP response");
    let (test_, teh, teb) = collect_resp(r_te).await;
    assert_eq!(test_, 502);
    assert_eq!(
        teh.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("application/json")
    );
    let tem = parse_json_obj(&teb);
    assert_eq!(
        obj_str(tem.get("error").and_then(|v| v.as_object()), "message"),
        "Internal server error"
    );
    assert!(
        !String::from_utf8_lossy(&teb).contains("dial upstream failed"),
        "proxy-generated transport error message must not leak internal error strings downstream: {}",
        String::from_utf8_lossy(&teb)
    );
    assert_eq!(
        obj_str(tem.get("error").and_then(|v| v.as_object()), "type"),
        "api_error"
    );

    // Responses lane: inner next transport error -> 502 api_error JSON with neutral message (no internal string leak).
    let next_resp_err = support::mock_next(MockNextReply::error(
        "dial tcp 10.1.2.3:443 failed for url (http://secret-up/v1/messages)",
    ));
    let req_rte = support::proxy_req(
        "POST",
        "/v1/responses",
        r#"{"model":"grok-4.6","input":"hi","stream":false}"#,
    );
    let r_rte = tokio::time::timeout(
        Duration::from_secs(10),
        p429_translate::serve_responses(state.clone(), next_resp_err, req_rte),
    )
    .await
    .expect("responses transport error timeout")
    .expect("responses transport error mapped to HTTP response");
    let (rst, rch, rbb) = collect_resp(r_rte).await;
    assert_eq!(rst, 502);
    assert_eq!(
        rch.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("application/json")
    );
    let rj = parse_json_obj(&rbb);
    assert_eq!(
        obj_str(rj.get("error").and_then(|v| v.as_object()), "message"),
        "Internal server error"
    );
    assert!(!String::from_utf8_lossy(&rbb).contains("secret-up"));

    // chat_completions_handler local-only 403 for remote peer (positive local control already above).
    let r403 = handler(support::proxy_req_with_remote(
        "POST",
        "/v1/chat/completions",
        "192.0.2.9:1234",
        r#"{"model":"grok-4.6","messages":[{"role":"user","content":"hi"}]}"#,
    ));
    let (s403, _, b403) = collect_resp(
        tokio::time::timeout(Duration::from_secs(10), r403)
            .await
            .expect("403 timeout")
            .expect("403 result"),
    )
    .await;
    assert_eq!(s403, 403);
    assert_eq!(String::from_utf8_lossy(&b403), "forbidden (local only)\n");
}

#[test]
fn chat_writer_ctrl_down_tap_and_pending_bytes() {
    let mut tw = ChatTranslatingWriter::new(true, true, "grok-4.6");
    let ctrl = Arc::new(ResponseControl::new(WriterKind::ChatTranslate));
    assert!(ctrl.supports_down_tap());
    assert!(!ctrl.supports_resp_hooks());
    assert_eq!(ctrl.kind, WriterKind::ChatTranslate);

    ctrl.set_search_triple("https://u.example/", "api-key", "m");
    ctrl.set_reasoning_effort("max");
    ctrl.clear_reasoning_effort();
    ctrl.arm_search_guard("guard text", |_| {});
    assert!(ctrl.peek_triple().is_none());
    assert!(ctrl.peek_reasoning_effort().is_none());
    assert!(ctrl.peek_guard().is_none());

    let tap = Arc::new(RecordingFlightTap::new());
    ctrl.set_down_tap(tap.clone());
    assert!(ctrl.down_tap().is_some());

    tw.set_ctrl(ctrl.clone());
    tw.sync_from_ctrl();
    tw.sync_from_ctrl();
    assert!(tw.down_tap_handle().is_some());

    tw.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    tw.set_status(200);
    for chunk in chat_test_sse_fixture().as_bytes().chunks(37) {
        tw.write(chunk);
    }
    tw.finish();

    let sink_body = tw.sink().body.clone();
    assert!(!sink_body.is_empty());
    assert_eq!(tap.down_bytes(), sink_body, "tap bytes equal client bytes");
    assert_eq!(
        tap.refresh_count(),
        0,
        "writer itself never refreshes archive"
    );
    assert!(tap.down_string().contains("data: [DONE]\n\n"));

    let pending = tw.take_pending_bytes();
    assert_eq!(
        pending, sink_body,
        "take_pending_bytes drains and returns sink.body"
    );
    assert!(tw.sink().body.is_empty(), "sink.body empty after drain");
    assert!(tw.take_pending_bytes().is_empty(), "second drain empty");
}

// ===== responses_adaptive_test.go =====

#[test]
fn test_thinking_model_classification() {
    let adaptive = [
        "claude-fable-5",
        "anthropic/claude-fable-5",
        "claude-mythos-5",
        "claude-mythos-preview",
        "claude-sonnet-5",
        "anthropic/claude-opus-4.8",
        "claude-opus-4-8-20250514",
        "claude_opus_4_7",
        "claude-opus-4-6",
        "claude-sonnet-4-6",
    ];
    for m in adaptive {
        assert!(
            p429_translate::uses_adaptive_thinking(m),
            "usesAdaptiveThinking({m:?})=false, want true"
        );
    }
    for m in [
        "gpt-5-codex",
        "deepseek-v4-flash",
        "claude-sonnet-4-5",
        "claude-haiku-4-5",
        "kimi-k3",
    ] {
        assert!(
            !p429_translate::uses_adaptive_thinking(m),
            "usesAdaptiveThinking({m:?})=true, want false"
        );
    }
    assert!(
        p429_translate::adaptive_thinking_is_default("claude-fable-5")
            && p429_translate::adaptive_thinking_is_default("claude-sonnet-5"),
        "fable-5/sonnet-5 应默认开 adaptive"
    );
    assert!(
        !p429_translate::adaptive_thinking_is_default("claude-opus-4-8"),
        "opus-4-8 不应默认开 adaptive"
    );
    assert!(
        p429_translate::thinking_cannot_be_disabled("claude-fable-5")
            && p429_translate::thinking_cannot_be_disabled("claude-mythos-5"),
        "fable-5/mythos-5 应关不掉 thinking"
    );
    assert!(
        !p429_translate::thinking_cannot_be_disabled("claude-sonnet-5")
            && !p429_translate::thinking_cannot_be_disabled("claude-opus-4-8"),
        "sonnet-5/opus-4-8 应能关 thinking"
    );
}

#[test]
fn test_codex_effort_to_anthropic() {
    for (effort, want) in [
        ("minimal", "low"),
        ("low", "low"),
        ("medium", "medium"),
        ("high", "high"),
        ("xhigh", "max"),
        ("max", "max"),
        ("ultra", "max"),
    ] {
        assert_eq!(
            p429_translate::codex_effort_to_anthropic(effort),
            want,
            "effort={effort} got mismatch, want {want}"
        );
    }
    for effort in ["", "none", "off", "disabled", "weird"] {
        assert_eq!(
            p429_translate::codex_effort_to_anthropic(effort),
            "",
            "effort={effort:?}, want 空"
        );
    }
    for effort in ["none", "off", "disabled", "NONE", " Off "] {
        assert!(
            p429_translate::reasoning_explicitly_disabled(effort),
            "reasoningExplicitlyDisabled({effort:?})=false, want true"
        );
    }
    assert!(
        !p429_translate::reasoning_explicitly_disabled("low")
            && !p429_translate::reasoning_explicitly_disabled(""),
        "low/空 不算显式关闭"
    );
}

#[test]
fn test_adaptive_thinking_default_model() {
    let body = obj_map(json!({"model": "claude-fable-5", "input": "hi"}));
    let (out, _reg) =
        p429_translate::responses_to_anthropic(&body).expect("responsesToAnthropic failed");
    assert_eq!(
        obj_str(out.get("thinking").and_then(|v| v.as_object()), "type"),
        "adaptive",
        "thinking={:?}, want adaptive",
        out.get("thinking")
    );
    assert!(
        out.get("output_config").is_none(),
        "无 effort 不应有 output_config: {:?}",
        out.get("output_config")
    );
    assert!(
        out.get("temperature").is_none(),
        "thinking 开启不应透传 temperature"
    );

    // Non-vacuous temperature branch: explicit temperature on request is suppressed when thinking is on.
    let body_temp = obj_map(json!({"model": "claude-fable-5", "input": "hi", "temperature": 0.7}));
    let (out_t, _reg) = p429_translate::responses_to_anthropic(&body_temp)
        .expect("responsesToAnthropic temp failed");
    assert_eq!(
        obj_str(out_t.get("thinking").and_then(|v| v.as_object()), "type"),
        "adaptive"
    );
    assert!(
        out_t.get("temperature").is_none(),
        "temperature=0.7 被 thinking 抑制: {out_t:?}"
    );
}

#[test]
fn test_adaptive_thinking_effort_mapping() {
    let body = obj_map(json!({
        "model": "claude-opus-4-8",
        "input": "hi",
        "reasoning": {"effort": "high"}
    }));
    let (out, _reg) =
        p429_translate::responses_to_anthropic(&body).expect("responsesToAnthropic failed");
    assert_eq!(
        obj_str(out.get("thinking").and_then(|v| v.as_object()), "type"),
        "adaptive",
        "thinking={:?}, want adaptive",
        out.get("thinking")
    );
    assert_eq!(
        obj_str(
            out.get("output_config").and_then(|v| v.as_object()),
            "effort"
        ),
        "high",
        "output_config={:?}, want effort=high",
        out.get("output_config")
    );

    let out2_body = obj_map(json!({"model": "claude-opus-4-8", "input": "hi"}));
    let (out2, _reg) =
        p429_translate::responses_to_anthropic(&out2_body).expect("responsesToAnthropic failed");
    assert!(
        out2.get("thinking").is_none(),
        "无 effort 的 opus-4-8 不应开 thinking: {:?}",
        out2.get("thinking")
    );
    assert!(out2.get("output_config").is_none());
}

#[test]
fn test_adaptive_thinking_explicit_none() {
    let mut body = obj_map(json!({
        "model": "claude-fable-5", "input": "hi", "temperature": 0.5,
        "reasoning": {"effort": "none"}
    }));
    let (out, _reg) =
        p429_translate::responses_to_anthropic(&body).expect("responsesToAnthropic fable failed");
    assert_eq!(
        obj_str(out.get("thinking").and_then(|v| v.as_object()), "type"),
        "adaptive",
        "thinking={:?}, want adaptive（关不掉）",
        out.get("thinking")
    );
    assert_eq!(
        obj_str(
            out.get("output_config").and_then(|v| v.as_object()),
            "effort"
        ),
        "low",
        "output_config={:?}, want effort=low",
        out.get("output_config")
    );
    assert!(
        out.get("temperature").is_none(),
        "thinking 开启不应透传 temperature"
    );

    body.insert("model".to_string(), json!("claude-opus-4-8"));
    let (out2, _reg) =
        p429_translate::responses_to_anthropic(&body).expect("responsesToAnthropic opus failed");
    assert_eq!(
        obj_str(out2.get("thinking").and_then(|v| v.as_object()), "type"),
        "disabled",
        "thinking={:?}, want disabled",
        out2.get("thinking")
    );
    assert!(
        out2.get("output_config").is_none(),
        "disabled 不应有 output_config: {:?}",
        out2.get("output_config")
    );
    assert_eq!(
        out2.get("temperature").and_then(|v| v.as_f64()),
        Some(0.5),
        "temperature={:?}, want 0.5 透传",
        out2.get("temperature")
    );
    assert!(json_eq_go(field(&out2, "temperature"), &json!(0.5)));
}

#[test]
fn test_thinking_history_invalid() {
    assert!(
        p429_translate::responses_to_anthropic(&tool_turn_body("claude-fable-5")).is_err(),
        "fable-5 历史无效应报错"
    );

    let (out, _reg) = p429_translate::responses_to_anthropic(&tool_turn_body("claude-sonnet-5"))
        .expect("sonnet-5 try-first should succeed");
    assert_eq!(
        obj_str(out.get("thinking").and_then(|v| v.as_object()), "type"),
        "adaptive",
        "thinking={:?}, want adaptive（默认先试所请思考模式）",
        out.get("thinking")
    );
    assert!(
        out.get("output_config").is_none(),
        "sonnet-5 未给档位不应有 output_config: {:?}",
        out.get("output_config")
    );

    let mut body = tool_turn_body("gpt-5-codex");
    body.insert("reasoning".to_string(), json!({"effort": "high"}));
    let (out2, _reg) = p429_translate::responses_to_anthropic(&body)
        .expect("gpt-5-codex try-first should succeed");
    let th = out2.get("thinking").and_then(|v| v.as_object());
    assert_eq!(
        obj_str(th, "type"),
        "enabled",
        "thinking={th:?}, want enabled/16000"
    );
    assert_eq!(
        th.map(|m| to_int64(field(m, "budget_tokens"))),
        Some(16000),
        "thinking={th:?}, want enabled/16000（默认先试所请 budget）"
    );
}

#[test]
fn test_thinking_history_valid_with_envelope() {
    let enc_block = obj_map(json!({"type": "thinking", "thinking": "想", "signature": "sig_abc"}));
    let enc = p429_translate::encode_thinking_envelope(&enc_block);
    assert!(
        !enc.is_empty(),
        "thinking envelope must encode with signature"
    );

    let mut body = tool_turn_body("claude-sonnet-5");
    let input_arr = body
        .get_mut("input")
        .and_then(|v| v.as_array_mut())
        .expect("input array");
    assert_eq!(input_arr.len(), 3);
    input_arr.extend([
        json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "x"}]}),
        json!({"type": "reasoning", "encrypted_content": enc}),
        json!({"type": "function_call", "call_id": "c2", "name": "t", "arguments": "{}"}),
        json!({"type": "function_call_output", "call_id": "c2", "output": "y"}),
    ]);
    assert_eq!(input_arr.len(), 7);

    let (out, _reg) = p429_translate::responses_to_anthropic(&body)
        .expect("valid envelope continuation should succeed");
    assert_eq!(
        obj_str(out.get("thinking").and_then(|v| v.as_object()), "type"),
        "adaptive",
        "thinking={:?}, want adaptive（历史有效）",
        out.get("thinking")
    );
}

#[test]
fn test_forced_tool_choice_thinking_conflict() {
    let tool = json!({
        "type": "function", "name": "get_weather",
        "parameters": {"type": "object", "properties": {}}
    });
    let mut body = obj_map(json!({
        "model": "claude-fable-5", "input": "hi",
        "tools": [tool.clone()],
        "tool_choice": {"type": "function", "name": "get_weather"}
    }));
    assert!(
        p429_translate::responses_to_anthropic(&body).is_err(),
        "fable-5 强制 tool_choice 应报错"
    );

    body.insert("model".to_string(), json!("claude-opus-4-8"));
    body.insert("reasoning".to_string(), json!({"effort": "high"}));
    body.insert("temperature".to_string(), json!(0.7));
    let (out, _reg) = p429_translate::responses_to_anthropic(&body)
        .expect("opus-4-8 forced tool should succeed with thinking disabled");
    assert_eq!(
        obj_str(out.get("thinking").and_then(|v| v.as_object()), "type"),
        "disabled",
        "thinking={:?}, want disabled",
        out.get("thinking")
    );
    assert!(
        out.get("output_config").is_none(),
        "output_config 应删除: {:?}",
        out.get("output_config")
    );
    assert_eq!(
        out.get("temperature").and_then(|v| v.as_f64()),
        Some(0.7),
        "temperature={:?}, want 0.7 恢复",
        out.get("temperature")
    );
    assert_eq!(
        obj_str(out.get("tool_choice").and_then(|v| v.as_object()), "type"),
        "tool",
        "tool_choice={:?}, want tool 保留",
        out.get("tool_choice")
    );
    assert_eq!(
        obj_str(out.get("tool_choice").and_then(|v| v.as_object()), "name"),
        "get_weather"
    );
}

#[test]
fn test_trailing_turn_supports_thinking() {
    let user_text = obj_map(json!({"role": "user", "content": [{"type": "text", "text": "hi"}]}));
    let assistant_with_thinking = obj_map(json!({
        "role": "assistant",
        "content": [
            {"type": "thinking", "thinking": "想", "signature": "s"},
            {"type": "tool_use", "id": "c1", "name": "t", "input": {}}
        ]
    }));
    let tool_result = obj_map(json!({
        "role": "user",
        "content": [{"type": "tool_result", "tool_use_id": "c1", "content": "结果"}]
    }));

    assert!(
        ti::trailing_turn_supports_thinking(&as_map_vec(&[Value::Object(user_text.clone())])),
        "纯 user 应支持 thinking"
    );
    assert!(
        ti::trailing_turn_supports_thinking(&as_map_vec(&[
            Value::Object(user_text.clone()),
            Value::Object(assistant_with_thinking.clone()),
            Value::Object(tool_result.clone()),
        ])),
        "签名 thinking 配对应支持"
    );

    let assistant_no_thinking = obj_map(json!({
        "role": "assistant",
        "content": [{"type": "tool_use", "id": "c1", "name": "t", "input": {}}]
    }));
    assert!(
        !ti::trailing_turn_supports_thinking(&as_map_vec(&[
            Value::Object(user_text.clone()),
            Value::Object(assistant_no_thinking),
            Value::Object(tool_result.clone()),
        ])),
        "缺签名 thinking 不应支持"
    );

    let bad_result = obj_map(json!({
        "role": "user",
        "content": [{"type": "tool_result", "tool_use_id": "c9", "content": "结果"}]
    }));
    assert!(
        !ti::trailing_turn_supports_thinking(&as_map_vec(&[
            Value::Object(user_text.clone()),
            Value::Object(assistant_with_thinking.clone()),
            Value::Object(bad_result),
        ])),
        "id 不配对不应支持"
    );

    assert!(
        !ti::trailing_turn_supports_thinking(&as_map_vec(&[
            Value::Object(user_text),
            Value::Object(assistant_with_thinking),
        ])),
        "末条 assistant 不应支持"
    );

    // Remaining branch guards from responses.go:1544-1582.
    assert!(
        !ti::trailing_turn_supports_thinking(&[]),
        "空 messages 不支持"
    );
    assert!(
        !ti::trailing_turn_supports_thinking(&[obj_map(json!({
            "role": "user",
            "content": [{"type": "tool_result", "tool_use_id": "", "content": "x"}]
        }))]),
        "空 tool_use_id 不支持"
    );
    assert!(
        !ti::trailing_turn_supports_thinking(&[tool_result.clone()]),
        "仅有 tool_result 单条消息（前无 assistant）不支持"
    );
    assert!(
        !ti::trailing_turn_supports_thinking(&as_map_vec(&[
            Value::Object(obj_map(
                json!({"role": "assistant", "content": "plain string"})
            )),
            Value::Object(tool_result.clone()),
        ])),
        "paired content 非数组不支持"
    );
    assert!(
        !ti::trailing_turn_supports_thinking(&as_map_vec(&[
            Value::Object(obj_map(
                json!({"role": "user", "content": [{"type": "text", "text": "u"}]})
            )),
            Value::Object(tool_result),
        ])),
        "前一条非 assistant 不支持"
    );
}

// ===== responses_effort_echo_test.go =====

#[test]
fn test_reasoning_echo_streaming() {
    let mut tw = new_resp_writer_with_head(true, "fable", "text/event-stream", 200);
    tw.set_reasoning_echo(Some(obj_map(
        json!({"effort": "xhigh", "summary": "concise"}),
    )));
    tw.write(effort_echo_sse().as_bytes());
    tw.finish();

    assert_eq!(
        tw.sink().header("Content-Type").as_deref(),
        Some("text/event-stream")
    );
    let body = tw.sink().body_str();
    let want = r#""reasoning":{"effort":"xhigh","summary":"concise"}"#;
    let n = body.matches(want).count();
    assert!(
        n >= 2,
        "response.created/completed 都应回传 reasoning（命中 {n} 次）:\n{body}"
    );
    for ev in ["response.created", "response.completed"] {
        let block = event_block(&body, ev);
        assert!(
            block.contains("\"reasoning\""),
            "{ev} 未携带 reasoning: {block}"
        );
    }

    // Structured verification: decoded event sequence, sequence numbers, and reasoning objects.
    let (names, datas) = support::resp_stream_events(&body);
    support::assert_seq_numbers_named(&names, &datas);
    let c_idx = names
        .iter()
        .position(|n| n == "response.created")
        .expect("response.created in names");
    let done_idx = names
        .iter()
        .position(|n| n == "response.completed")
        .expect("response.completed in names");
    assert!(
        c_idx < done_idx,
        "response.created must precede response.completed: {names:?}"
    );
    assert_eq!(names.first().map(|s| s.as_str()), Some("response.created"));
    assert_eq!(names.last().map(|s| s.as_str()), Some("response.completed"));
    for idx in [c_idx, done_idx] {
        let r = datas[idx].get("response").and_then(|v| v.get("reasoning"));
        assert!(
            json_eq_go(
                r.unwrap_or(&Value::Null),
                &json!({"effort": "xhigh", "summary": "concise"})
            ),
            "event {} reasoning={r:?}",
            names[idx]
        );
    }
}

#[test]
// Name retained for manifest ID compatibility; assertions were intentionally INVERTED for the downstream-invisibility
// red line (echo_client_original): pin effort must NOT override downstream client reasoning. Do not 'fix' back to pin override.
fn test_reasoning_effort_override() {
    let mut tw = new_resp_writer_with_head(true, "fable", "text/event-stream", 200);
    tw.set_reasoning_echo(Some(obj_map(
        json!({"effort": "low", "summary": "concise"}),
    )));
    let ctrl = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
    ctrl.set_reasoning_effort("max");
    tw.set_ctrl(ctrl);
    tw.write(effort_echo_sse().as_bytes());
    tw.finish();

    let body = tw.sink().body_str();
    assert!(
        !body.contains(r#""effort":"max""#),
        "下游 reasoning.effort 不得被 pin 覆盖:\n{body}"
    );
    let n = body
        .matches(r#""reasoning":{"effort":"low","summary":"concise"}"#)
        .count();
    assert!(
        n >= 2,
        "created/completed 都应原样回显客户端 effort=low（命中 {n} 次）:\n{body}"
    );

    let (names, datas) = support::resp_stream_events(&body);
    support::assert_seq_numbers_named(&names, &datas);
    for ev in ["response.created", "response.completed"] {
        let idx = names
            .iter()
            .position(|n| n == ev)
            .unwrap_or_else(|| panic!("missing {ev}"));
        assert!(json_eq_go(
            datas[idx]
                .get("response")
                .and_then(|v| v.get("reasoning"))
                .unwrap_or(&Value::Null),
            &json!({"effort": "low", "summary": "concise"})
        ));
    }
}

// Maps historical Go ID TestReasoningEffortOverrideCreatesEcho; Rust name states the red-line rule:
// pin must NEVER fabricate reasoning echo when client sent none. Do not 'fix' back to pin-generated echo.
#[test]
fn test_reasoning_effort_override_does_not_create_echo() {
    let mut tw = new_resp_writer_with_head(true, "fable", "text/event-stream", 200);
    let ctrl = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
    ctrl.set_reasoning_effort("max");
    tw.set_ctrl(ctrl);
    tw.write(effort_echo_sse().as_bytes());
    tw.finish();
    let body = tw.sink().body_str();
    assert!(
        !body.contains(r#""reasoning""#),
        "客户端未发 reasoning 时，pin 不得凭空捏造 reasoning 回显:\n{body}"
    );

    // Negative controls: no client reasoning -> no reasoning field even with pin.
    for with_pin in [false, true] {
        let mut w = new_resp_writer_with_head(true, "fable", "text/event-stream", 200);
        if with_pin {
            let c = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
            c.set_reasoning_effort("max");
            w.set_ctrl(c);
        }
        assert!(
            w.conv.reasoning.is_none(),
            "conv.reasoning must stay None without client reasoning"
        );
        w.write(effort_echo_sse().as_bytes());
        w.finish();
        let (names, datas) = support::resp_stream_events(&w.sink().body_str());
        for ev in ["response.created", "response.completed"] {
            let idx = names
                .iter()
                .position(|n| n == ev)
                .unwrap_or_else(|| panic!("missing {ev}"));
            assert!(
                datas[idx]
                    .get("response")
                    .and_then(|v| v.get("reasoning"))
                    .is_none(),
                "无客户端 reasoning 时不应有 reasoning echo: {:?}",
                datas[idx].get("response")
            );
        }
    }
}

#[test]
fn test_reasoning_echo_non_stream() {
    let mut tw = new_resp_writer_with_head(false, "fable", "text/event-stream", 200);
    tw.set_reasoning_echo(Some(obj_map(json!({"effort": "high", "summary": "auto"}))));
    tw.write(effort_echo_sse().as_bytes());
    tw.finish();

    assert_eq!(tw.sink().status, 200);
    assert_eq!(
        tw.sink().header("Content-Type").as_deref(),
        Some("application/json")
    );
    let m = parse_json_obj(&tw.sink().body);
    let r = m.get("reasoning").and_then(|v| v.as_object());
    assert_eq!(
        obj_str(r, "effort"),
        "high",
        "非流式响应缺 reasoning echo: {:?}",
        m.get("reasoning")
    );
    assert_eq!(
        obj_str(r, "summary"),
        "auto",
        "非流式响应缺 reasoning echo: {:?}",
        m.get("reasoning")
    );
    assert!(json_eq_go(
        field(&m, "reasoning"),
        &json!({"effort": "high", "summary": "auto"})
    ));
}

#[test]
fn test_reasoning_echo_buffered_json() {
    let anth_json = r#"{"id":"msg_b1","type":"message","role":"assistant","model":"deepseek-v4-flash","stop_reason":"end_turn","content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":3,"output_tokens":1}}"#;
    let mut tw = new_resp_writer_with_head(true, "fable", "application/json", 200);
    tw.set_reasoning_echo(Some(obj_map(json!({"effort": "medium"}))));
    tw.write(anth_json.as_bytes());
    tw.finish();

    let body = tw.sink().body_str();
    let n = body.matches(r#""reasoning":{"effort":"medium"}"#).count();
    assert!(
        n >= 2,
        "缓冲回填的 created/completed 都应携带 reasoning（命中 {n} 次）:\n{body}"
    );
    for ev in ["response.created", "response.completed"] {
        assert!(
            event_block(&body, ev).contains(r#""reasoning":{"effort":"medium"}"#),
            "缓冲回填 {ev} 缺 reasoning: {}",
            event_block(&body, ev)
        );
    }
    let (names, datas) = support::resp_stream_events(&body);
    support::assert_seq_numbers_named(&names, &datas);
    assert_eq!(names.first().map(|s| s.as_str()), Some("response.created"));
    assert_eq!(names.last().map(|s| s.as_str()), Some("response.completed"));
    for ev in ["response.created", "response.completed"] {
        let idx = names.iter().position(|n| n == ev).unwrap();
        assert!(json_eq_go(
            datas[idx]
                .get("response")
                .and_then(|v| v.get("reasoning"))
                .unwrap_or(&Value::Null),
            &json!({"effort": "medium"})
        ));
    }
}

fn reasoning_echo_filter_cases(
) -> Vec<(&'static str, Map<String, Value>, Option<Map<String, Value>>)> {
    vec![
        ("absent", obj_map(json!({})), None),
        ("null", obj_map(json!({"reasoning": null})), None),
        ("empty object", obj_map(json!({"reasoning": {}})), None),
        (
            "non-string effort",
            obj_map(json!({"reasoning": {"effort": 3}})),
            None,
        ),
        (
            "effort only",
            obj_map(json!({"reasoning": {"effort": "max"}})),
            Some(obj_map(json!({"effort": "max"}))),
        ),
        (
            "both fields",
            obj_map(
                json!({"reasoning": {"effort": "xhigh", "summary": "concise", "unknown": "dropped"}}),
            ),
            Some(obj_map(json!({"effort": "xhigh", "summary": "concise"}))),
        ),
    ]
}

fn assert_reasoning_echo_case(
    name: &str,
    body: &Map<String, Value>,
    want: Option<&Map<String, Value>>,
) {
    let got = ti::responses_reasoning_echo(body);
    let Some(want) = want else {
        assert!(got.is_none(), "subtest {name}: want nil, got {got:?}");
        return;
    };
    let got = got.unwrap_or_else(|| panic!("subtest {name}: got nil, want {want:?}"));
    assert_eq!(
        got.len(),
        want.len(),
        "subtest {name}: got {got:?}, want {want:?}"
    );
    for (k, v) in want {
        assert_eq!(
            got.get(k),
            Some(v),
            "subtest {name}: {k}={:?}, want {v:?}",
            got.get(k)
        );
    }
}

#[test]
fn test_responses_reasoning_echo_filtering() {
    let cases = reasoning_echo_filter_cases();
    assert_eq!(cases.len(), 6, "Go table has 6 rows");
    for (name, body, want) in &cases {
        assert_reasoning_echo_case(name, body, want.as_ref());
    }
}

#[test]
fn test_responses_reasoning_echo_filtering_absent() {
    let cases = reasoning_echo_filter_cases();
    assert_eq!(cases[0].0, "absent");
    assert_reasoning_echo_case(cases[0].0, &cases[0].1, cases[0].2.as_ref());
}

#[test]
fn test_responses_reasoning_echo_filtering_null() {
    let cases = reasoning_echo_filter_cases();
    assert_eq!(cases[1].0, "null");
    assert_reasoning_echo_case(cases[1].0, &cases[1].1, cases[1].2.as_ref());
}

#[test]
fn test_responses_reasoning_echo_filtering_empty_object() {
    let cases = reasoning_echo_filter_cases();
    assert_eq!(cases[2].0, "empty object");
    assert_reasoning_echo_case(cases[2].0, &cases[2].1, cases[2].2.as_ref());
}

#[test]
fn test_responses_reasoning_echo_filtering_non_string_effort() {
    let cases = reasoning_echo_filter_cases();
    assert_eq!(cases[3].0, "non-string effort");
    assert_reasoning_echo_case(cases[3].0, &cases[3].1, cases[3].2.as_ref());
}

#[test]
fn test_responses_reasoning_echo_filtering_effort_only() {
    let cases = reasoning_echo_filter_cases();
    assert_eq!(cases[4].0, "effort only");
    assert_reasoning_echo_case(cases[4].0, &cases[4].1, cases[4].2.as_ref());
}

#[test]
fn test_responses_reasoning_echo_filtering_both_fields() {
    let cases = reasoning_echo_filter_cases();
    assert_eq!(cases[5].0, "both fields");
    assert_reasoning_echo_case(cases[5].0, &cases[5].1, cases[5].2.as_ref());
}

// ===== ResponseControl override, sync_from_ctrl idempotency, and handler-lane checks =====

#[test]
fn reasoning_effort_ctrl_sync_and_idempotency() {
    let mut tw = new_resp_writer_with_head(true, "fable", "text/event-stream", 200);
    tw.set_reasoning_echo(Some(obj_map(
        json!({"effort": "low", "summary": "concise"}),
    )));
    let ctrl = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
    assert!(ctrl.supports_resp_hooks() && ctrl.supports_down_tap());
    assert_eq!(ctrl.peek_reasoning_effort(), None);

    tw.set_ctrl(ctrl.clone());
    for _ in 0..3 {
        tw.sync_from_ctrl();
    }
    assert!(
        json_eq_go(
            &Value::Object(tw.conv.reasoning.clone().unwrap()),
            &json!({"effort": "low", "summary": "concise"})
        ),
        "ctrl 无 override 时不得覆盖初始 reasoning_echo: {:?}",
        tw.conv.reasoning
    );

    ctrl.set_reasoning_effort("high");
    assert_eq!(ctrl.peek_reasoning_effort(), Some(Some("high".to_string())));
    tw.sync_from_ctrl();
    tw.sync_from_ctrl();
    assert_eq!(
        tw.conv
            .reasoning
            .as_ref()
            .map(|r| obj_str(Some(r), "effort")),
        Some("low"),
        "下游 reasoning.effort 必须保持客户端原值 low，不受 ctrl override 影响"
    );
    assert_eq!(
        tw.conv
            .reasoning
            .as_ref()
            .map(|r| obj_str(Some(r), "summary")),
        Some("concise")
    );

    // Explicit local echo setter is the only writer of conv.reasoning after initialization.
    tw.set_reasoning_echo(Some(obj_map(
        json!({"effort": "medium", "summary": "concise"}),
    )));
    tw.sync_from_ctrl();
    tw.sync_from_ctrl();
    assert_eq!(
        tw.conv
            .reasoning
            .as_ref()
            .map(|r| obj_str(Some(r), "effort")),
        Some("medium")
    );

    ctrl.set_reasoning_effort("");

    ctrl.set_reasoning_effort("max");
    tw.sync_from_ctrl();
    assert_eq!(
        tw.conv
            .reasoning
            .as_ref()
            .map(|r| obj_str(Some(r), "effort")),
        Some("medium"),
        "ctrl pin 不得改写下游回显"
    );

    ctrl.clear_reasoning_effort();
    assert_eq!(ctrl.peek_reasoning_effort(), Some(None));
    tw.sync_from_ctrl();
    tw.sync_from_ctrl();
    assert_eq!(
        tw.conv.reasoning.as_ref().map(|r| r.len()),
        Some(2),
        "下游 reasoning 不得被 ctrl clear 抹掉: {:?}",
        tw.conv.reasoning
    );
    assert_eq!(
        tw.conv
            .reasoning
            .as_ref()
            .map(|r| obj_str(Some(r), "summary")),
        Some("concise")
    );
    assert_eq!(
        tw.conv
            .reasoning
            .as_ref()
            .map(|r| obj_str(Some(r), "effort")),
        Some("medium")
    );

    let mut tw2 = new_resp_writer_with_head(true, "fable", "text/event-stream", 200);
    tw2.set_reasoning_echo(Some(obj_map(json!({"effort": "max"}))));
    let ctrl2 = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
    ctrl2.clear_reasoning_effort();
    tw2.set_ctrl(ctrl2);
    assert!(
        tw2.conv.reasoning.is_some(),
        "client reasoning must survive ctrl clear"
    );

    // Observable SSE output checks for each ctrl configuration on fresh writers.
    let run_with_ctrl = |initial: Option<Value>, configure: &dyn Fn(&ResponseControl)| -> String {
        let mut w = new_resp_writer_with_head(true, "fable", "text/event-stream", 200);
        if let Some(iv) = initial {
            w.set_reasoning_echo(Some(obj_map(iv)));
        }
        let c = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
        configure(&c);
        w.set_ctrl(c);
        for _ in 0..2 {
            w.sync_from_ctrl();
        }
        w.write(effort_echo_sse().as_bytes());
        w.finish();
        w.sink().body_str()
    };

    let b_keep = run_with_ctrl(
        Some(json!({"effort": "low", "summary": "concise"})),
        &|_| {},
    );
    assert!(
        b_keep
            .matches(r#""reasoning":{"effort":"low","summary":"concise"}"#)
            .count()
            >= 2
    );
    assert_events_reasoning(
        &b_keep,
        Some(&json!({"effort": "low", "summary": "concise"})),
    );

    let b_pin = run_with_ctrl(Some(json!({"effort": "low", "summary": "concise"})), &|c| {
        c.set_reasoning_effort("max")
    });
    assert!(!b_pin.contains(r#""effort":"max""#));
    assert!(
        b_pin
            .matches(r#""reasoning":{"effort":"low","summary":"concise"}"#)
            .count()
            >= 2
    );
    assert_events_reasoning(
        &b_pin,
        Some(&json!({"effort": "low", "summary": "concise"})),
    );

    let b_cleared = run_with_ctrl(Some(json!({"effort": "max"})), &|c| {
        c.set_reasoning_effort("high");
        c.clear_reasoning_effort();
    });
    assert!(
        b_cleared.contains(r#""reasoning":{"effort":"max"}"#),
        "client effort must not be cleared from echo: {b_cleared}"
    );
    assert_events_reasoning(&b_cleared, Some(&json!({"effort": "max"})));

    let b_create = run_with_ctrl(None, &|c| c.set_reasoning_effort("high"));
    assert!(!b_create.contains(r#""reasoning""#));
    assert_events_reasoning(&b_create, None);
}

#[tokio::test]
async fn responses_handler_reasoning_echo_and_local_guards() {
    let state = support::test_translate_state();

    // 1. Route pin set inside next via meta.ctrl changes upstream effort only; created and completed
    //    must keep echoing the client's original `low` (never `max`).
    let captured_a: support::CapturedRequests = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let next_a = {
        let captured = captured_a.clone();
        support::mock_next_async(move |req: p429_translate::ProxyRequest| {
            let captured = captured.clone();
            async move {
                captured.lock().push(req.clone());
                if let Some(ctrl) = &req.meta.ctrl {
                    ctrl.set_reasoning_effort("max");
                }
                let out: Result<ProxyResponse, ProxyError> = Ok(ProxyResponse::from_bytes(
                    200,
                    "text/event-stream",
                    effort_echo_sse().into_bytes(),
                ));
                out
            }
        })
    };
    let req_a = support::proxy_req(
        "POST",
        "/v1/responses",
        r#"{"model":"claude-sonnet-4-5","input":"hi","stream":true,"reasoning":{"effort":"low","summary":"concise"}}"#,
    );
    let resp_a = tokio::time::timeout(
        Duration::from_secs(15),
        p429_translate::serve_responses(state.clone(), next_a, req_a),
    )
    .await
    .expect("serve_responses A timeout")
    .expect("serve_responses A ok");
    let (st_a, h_a, b_a) = collect_resp(resp_a).await;
    assert_eq!(st_a, 200);
    assert_eq!(
        h_a.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("text/event-stream")
    );
    let body_a = String::from_utf8_lossy(&b_a);
    assert!(
        !body_a.contains(r#""effort":"max""#) && body_a.contains(r#""effort":"low""#),
        "pin inside next must not change client echo low: {body_a}"
    );
    assert!(
        body_a
            .matches(r#""reasoning":{"effort":"low","summary":"concise"}"#)
            .count()
            >= 2
    );
    assert_events_reasoning(
        &body_a,
        Some(&json!({"effort": "low", "summary": "concise"})),
    );
    {
        let caps = captured_a.lock();
        assert_eq!(caps.len(), 1);
        assert_eq!(caps[0].meta.translated, TranslatedKind::Responses);
        let ctrl = caps[0].meta.ctrl.as_ref().expect("responses meta.ctrl");
        assert_eq!(ctrl.kind, WriterKind::ResponsesTranslate);
        assert!(ctrl.supports_down_tap() && ctrl.supports_resp_hooks());
        assert_eq!(caps[0].path(), "/v1/messages");
        assert_eq!(caps[0].header("content-type"), "application/json");
        assert_eq!(caps[0].header("anthropic-version"), "2023-06-01");
    }

    // 2. One-shot thinking-off fallback clear inside next affects upstream thinking only; client
    //    reasoning echo keeps both `effort: "high"` and `summary` unchanged.
    let next_b = support::mock_next_async(|req: p429_translate::ProxyRequest| async move {
        if let Some(ctrl) = &req.meta.ctrl {
            ctrl.clear_reasoning_effort();
        }
        let out: Result<ProxyResponse, ProxyError> = Ok(ProxyResponse::from_bytes(
            200,
            "text/event-stream",
            effort_echo_sse().into_bytes(),
        ));
        out
    });
    let req_b = support::proxy_req(
        "POST",
        "/v1/responses",
        r#"{"model":"claude-sonnet-4-5","input":"hi","stream":true,"reasoning":{"effort":"high","summary":"auto"}}"#,
    );
    let resp_b = tokio::time::timeout(
        Duration::from_secs(15),
        p429_translate::serve_responses(state.clone(), next_b, req_b),
    )
    .await
    .expect("serve_responses B timeout")
    .expect("serve_responses B ok");
    let (_, _, b_b) = collect_resp(resp_b).await;
    let body_b = String::from_utf8_lossy(&b_b);
    assert!(
        body_b.contains(r#""effort":"high""#),
        "cleared ctrl effort must not remove client's own effort: {body_b}"
    );
    assert!(
        body_b
            .matches(r#""reasoning":{"effort":"high","summary":"auto"}"#)
            .count()
            >= 2,
        "client reasoning echo kept after ctrl clear: {body_b}"
    );
    assert_events_reasoning(&body_b, Some(&json!({"effort": "high", "summary": "auto"})));

    // 3. Non-stream lane pin inside next applies to upstream effort only; JSON `reasoning` field
    //    still echoes the client's original `{"effort":"high","summary":"auto"}`.
    let next_c = support::mock_next_async(|req: p429_translate::ProxyRequest| async move {
        if let Some(ctrl) = &req.meta.ctrl {
            ctrl.set_reasoning_effort("xhigh");
        }
        let out: Result<ProxyResponse, ProxyError> = Ok(ProxyResponse::from_bytes(
            200,
            "text/event-stream",
            effort_echo_sse().into_bytes(),
        ));
        out
    });
    let rh = p429_translate::responses_handler(state.clone(), next_c);
    let req_c = support::proxy_req(
        "POST",
        "/v1/responses",
        r#"{"model":"claude-sonnet-4-5","input":"hi","stream":false,"reasoning":{"effort":"high","summary":"auto"}}"#,
    );
    let (st_c, h_c, body_c) = tokio::time::timeout(
        Duration::from_secs(15),
        support::call_next_string(&rh, req_c),
    )
    .await
    .expect("responses_handler C timeout");
    assert_eq!(st_c, 200);
    assert_eq!(
        h_c.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("application/json")
    );
    let mc: Value = serde_json::from_str(&body_c).expect("non-stream response JSON");
    assert_eq!(mc["object"], "response");
    assert!(json_eq_go(
        &mc["reasoning"],
        &json!({"effort": "high", "summary": "auto"})
    ));

    // 4. Negative control: absent reasoning with no pin produces no reasoning config in response objects.
    let next_d = support::mock_next(MockNextReply::sse(effort_echo_sse()));
    let req_d = support::proxy_req(
        "POST",
        "/v1/responses",
        r#"{"model":"claude-sonnet-4-5","input":"hi","stream":true}"#,
    );
    let (st_d, _, body_d) = tokio::time::timeout(
        Duration::from_secs(15),
        support::call_next_string(
            &p429_translate::responses_handler(state.clone(), next_d),
            req_d,
        ),
    )
    .await
    .expect("serve responses D timeout");
    assert_eq!(st_d, 200);
    let (names_d, datas_d) = support::resp_stream_events(&body_d);
    for ev in ["response.created", "response.completed"] {
        let idx = names_d
            .iter()
            .position(|n| n == ev)
            .expect("event in stream D");
        assert!(datas_d[idx]
            .get("response")
            .and_then(|v| v.get("reasoning"))
            .is_none());
    }

    // 5. Local-only 403 on both serve_responses and responses_handler; next is never called.
    let cap_remote: support::CapturedRequests = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let next_remote =
        support::mock_next_recording(MockNextReply::sse(effort_echo_sse()), cap_remote.clone());
    let req_rem = support::proxy_req_with_remote(
        "POST",
        "/v1/responses",
        "192.0.2.9:1234",
        r#"{"model":"m","input":"hi","stream":true}"#,
    );
    let resp_rem = tokio::time::timeout(
        Duration::from_secs(10),
        p429_translate::serve_responses(state.clone(), next_remote.clone(), req_rem),
    )
    .await
    .expect("remote serve_responses timeout")
    .expect("remote serve_responses ok");
    let (s_rem, h_rem, b_rem) = collect_resp(resp_rem).await;
    assert_eq!(s_rem, 403);
    assert_eq!(
        h_rem.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(String::from_utf8_lossy(&b_rem), "forbidden (local only)\n");

    let rh_rem = p429_translate::responses_handler(state, next_remote);
    let (s_hr, _, b_hr) = tokio::time::timeout(
        Duration::from_secs(10),
        support::call_next_string(
            &rh_rem,
            support::proxy_req_with_remote(
                "POST",
                "/v1/responses",
                "192.0.2.9:1234",
                r#"{"model":"m","input":"hi","stream":true}"#,
            ),
        ),
    )
    .await
    .expect("remote responses_handler timeout");
    assert_eq!(s_hr, 403);
    assert_eq!(b_hr, "forbidden (local only)\n");
    assert!(
        cap_remote.lock().is_empty(),
        "remote 403 must not call inner next"
    );
}
