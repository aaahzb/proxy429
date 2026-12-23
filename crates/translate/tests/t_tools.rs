//! Stage B integration tests porting:
//! - `internal/translate/additional_tools_test.go` (5 tests)
//! - `internal/translate/dualside_test.go` (1 test + bridge refresh-timing verification)
//! - `internal/translate/responses_seq_test.go` (4 tests)
//! - `internal/translate/responses_tools_test.go` (18 tests)
//!
//! All calls go to production `p429_translate` functions, writers, and stream converters.

mod support;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use http::header::CONTENT_TYPE;
use parking_lot::Mutex;
use serde_json::{json, Map, Value};

use p429_jsonutil::{obj_str, to_go_json_vec};
use p429_translate::test_internals as ti;
use p429_translate::{
    anthropic_to_responses_object, build_responses_usage, build_tool_registry,
    convert_input_to_messages, custom_tool_input_from_arguments, responses_has_web_search,
    responses_to_anthropic, responses_to_anthropic_triple, responses_tools,
    sanitize_tool_use_input, sanitize_tool_use_input_json, t_reg_json,
    tool_call_item_from_registry, FlightTap, ToolKind, TranslatingWriter,
};

// ---------------------------------------------------------------------------
// Local Go test helpers (owned by t_tools per API_SURFACE.md helper table)
// ---------------------------------------------------------------------------

/// Go `additionalToolsBody()` from `additional_tools_test.go:15-50`.
fn additional_tools_body() -> (Map<String, Value>, Vec<Value>) {
    let namespace = json!({
        "type": "namespace", "name": "functions", "description": "",
        "tools": [
            {
                "type": "custom", "name": "exec", "description": "run js",
                "format": {"type": "grammar"},
            },
            {
                "type": "function", "name": "wait",
                "parameters": {
                    "type": "object",
                    "properties": {"ms": {"type": "number"}},
                },
            },
        ],
    });
    let clock = json!({
        "type": "namespace", "name": "clock", "description": "",
        "tools": [
            {
                "type": "function", "name": "sleep",
                "parameters": {"type": "object"},
            },
        ],
    });
    let body = json!({
        "model": "gpt-6.2-sol",
        "input": [
            {"type": "additional_tools", "role": "developer", "tools": [namespace.clone(), clock.clone()]},
            {
                "type": "message", "role": "user",
                "content": [{"type": "input_text", "text": "hi"}],
            },
        ],
    });
    (body.as_object().unwrap().clone(), vec![namespace, clock])
}

/// Go `toolUseSSE(toolID, toolName, delta1, delta2 string)` from `responses_tools_test.go:396-416`.
fn tool_use_sse(tool_id: &str, tool_name: &str, delta1: &str, delta2: &str) -> String {
    let mut b = String::new();
    b.push_str("event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"m\",\"usage\":{\"input_tokens\":1}}}\n\n");
    let cb =
        to_go_json_vec(&json!({"type": "tool_use", "id": tool_id, "name": tool_name, "input": {}}));
    b.push_str("event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":");
    b.push_str(&String::from_utf8(cb).unwrap());
    b.push_str("}\n\n");
    for delta in [delta1, delta2] {
        if !delta.is_empty() {
            let d = to_go_json_vec(&json!({"type": "input_json_delta", "partial_json": delta}));
            b.push_str("event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":");
            b.push_str(&String::from_utf8(d).unwrap());
            b.push_str("}\n\n");
        }
    }
    b.push_str(
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    );
    b.push_str("event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":2}}\n\n");
    b.push_str("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
    b
}

/// Extracts decoded `data: ` JSON objects from emitted SSE event strings, mirroring the Go loop
/// `strings.Split(strings.TrimSpace(raw), "\n")` + `HasPrefix(chunk, "data: ")` + `json.Unmarshal(chunk[6:])`.
fn decode_emitted_data_maps(events: &[String]) -> Vec<Map<String, Value>> {
    let mut out = Vec::new();
    for raw in events {
        for chunk in raw.trim().split('\n') {
            let cb = chunk.as_bytes();
            if !cb.starts_with(b"data: ") {
                continue;
            }
            let payload = &cb[6usize.min(cb.len())..];
            if let Ok(Value::Object(m)) = serde_json::from_slice::<Value>(payload) {
                out.push(m);
            }
        }
    }
    out
}

fn obj_field<'a>(m: &'a Map<String, Value>, key: &str) -> &'a Map<String, Value> {
    m.get(key)
        .and_then(|x| x.as_object())
        .unwrap_or_else(|| panic!("expected object field {key:?} in {m:?}"))
}

fn first_block_of_message<'a>(msgs: &'a [Value], msg_idx: usize) -> &'a Map<String, Value> {
    msgs[msg_idx]["content"]
        .as_array()
        .unwrap_or_else(|| panic!("message[{msg_idx}].content not array: {}", msgs[msg_idx]))
        .first()
        .and_then(|b| b.as_object())
        .unwrap_or_else(|| panic!("message[{msg_idx}].content[0] not object"))
}

// ---------------------------------------------------------------------------
// additional_tools_test.go (5 tests)
// ---------------------------------------------------------------------------

/// Go `TestResponsesToolsMergesAdditionalTools` (`additional_tools_test.go:52-65`).
#[test]
fn test_responses_tools_merges_additional_tools() {
    let (mut body, _) = additional_tools_body();
    let top = json!({"type": "function", "name": "top_level", "parameters": {"type": "object"}});
    body.insert(
        "tools".to_string(),
        json!([top, {"type": "function", "name": "functions"}]),
    );

    let got = responses_tools(&body);
    assert_eq!(
        got.len(),
        3,
        "tools = {}, want 3 (top_level + functions + clock)",
        got.len()
    );
    assert_eq!(
        obj_str(got[0].as_object(), "name"),
        "top_level",
        "tool order = {got:?}"
    );
    assert_eq!(
        obj_str(got[1].as_object(), "name"),
        "functions",
        "tool order = {got:?}"
    );
    assert_eq!(
        obj_str(got[2].as_object(), "name"),
        "clock",
        "tool order = {got:?}"
    );
    // The top-level "functions" function tool wins dedupe over the additional namespace of the same name.
    assert_eq!(got[0]["name"], json!("top_level"));
    assert_eq!(
        got[1]["type"],
        json!("function"),
        "dedupe victim should remain the top-level function tool"
    );
}

/// Go `TestResponsesToolsDedupesAdditionalAgainstTopLevel` (`additional_tools_test.go:67-74`).
#[test]
fn test_responses_tools_dedupes_additional_against_top_level() {
    let (mut body, namespaces) = additional_tools_body();
    body.insert("tools".to_string(), json!([namespaces[0].clone()]));

    let got = responses_tools(&body);
    assert_eq!(
        got.len(),
        2,
        "tools = {}, want 2 (namespace deduped, clock kept)",
        got.len()
    );
    assert_eq!(got[0], namespaces[0]);
    assert_eq!(obj_str(got[1].as_object(), "name"), "clock");
}

/// Go `TestNamespaceCustomToolRegistryAndReplay` (`additional_tools_test.go:75-109`).
#[test]
fn test_namespace_custom_tool_registry_and_replay() {
    let (body, _) = additional_tools_body();
    let reg = build_tool_registry(&responses_tools(&body));

    let mut anth_names = BTreeSet::new();
    for raw in &reg.tools {
        anth_names.insert(obj_str(raw.as_object(), "name").to_string());
    }
    for want in ["functions__exec", "functions__wait", "clock__sleep"] {
        assert!(
            anth_names.contains(want),
            "upstream tools missing {want:?}: {anth_names:?}"
        );
    }

    // Golden `tReg` JSON shape and real iota discriminants (`tkFunction=0, tkNamespace=1, tkCustom=2, tkToolSearch=3`).
    let tr = t_reg_json(&reg);
    assert_eq!(tr["specs"]["functions__exec"]["kind"], json!(2));
    assert_eq!(tr["specs"]["functions__exec"]["name"], json!("exec"));
    assert_eq!(
        tr["specs"]["functions__exec"]["namespace"],
        json!("functions")
    );
    assert_eq!(
        tr["specs"]["functions__wait"]["kind"],
        json!(1),
        "namespace function child has tkNamespace=1"
    );
    assert_eq!(tr["specs"]["functions__wait"]["name"], json!("wait"));
    assert_eq!(
        tr["specs"]["functions__wait"]["namespace"],
        json!("functions")
    );
    assert_eq!(tr["specs"]["clock__sleep"]["namespace"], json!("clock"));

    // Top-level function tool (namespace == "") has tkFunction = 0.
    let top_reg = build_tool_registry(&[
        json!({"type": "function", "name": "top_fn", "parameters": {"type": "object"}}),
    ]);
    assert_eq!(t_reg_json(&top_reg)["specs"]["top_fn"]["kind"], json!(0));
    assert_eq!(
        top_reg.lookup("top_fn").map(|s| s.kind),
        Some(ToolKind::Function)
    );

    let spec = reg.lookup("functions__exec");
    assert!(
        matches!(spec, Some(s) if s.kind == ToolKind::Custom && s.kind as i32 == 2 && s.name == "exec" && s.namespace == "functions"),
        "functions__exec spec = {spec:?}"
    );
    assert!(reg.is_custom_tool("functions__exec"));
    assert!(
        !reg.is_custom_tool("functions__wait"),
        "function child must not be custom"
    );

    let item = tool_call_item_from_registry(
        Some(&reg),
        "ctc_1",
        "completed",
        "call_1",
        "functions__exec",
        r#"{"input":"text(1)"}"#,
    );
    assert_eq!(
        item.get("type"),
        Some(&json!("custom_tool_call")),
        "custom call item = {item:?}"
    );
    assert_eq!(
        item.get("name"),
        Some(&json!("exec")),
        "custom call item = {item:?}"
    );
    assert_eq!(
        item.get("namespace"),
        Some(&json!("functions")),
        "custom call item = {item:?}"
    );
    assert_eq!(
        item.get("input"),
        Some(&json!("text(1)")),
        "custom call item = {item:?}"
    );
    assert_eq!(item.get("call_id"), Some(&json!("call_1")));

    let items = vec![json!({
        "type": "custom_tool_call", "call_id": "call_1", "name": "exec",
        "namespace": "functions", "input": "text(1)",
    })];
    let msgs = convert_input_to_messages(&items, &reg, None, None).expect("convert");
    assert_eq!(msgs.len(), 1, "msgs = {msgs:?}");
    let msg0 = Value::Object(msgs[0].clone());
    let content = msg0["content"].as_array().expect("content array");
    let blk = content[0].as_object().expect("content[0] object");
    assert_eq!(
        obj_str(Some(blk), "name"),
        "functions__exec",
        "replayed tool_use name = {:?}",
        obj_str(Some(blk), "name")
    );
    assert_eq!(blk.get("type"), Some(&json!("tool_use")));
    assert_eq!(blk.get("input"), Some(&json!({"input": "text(1)"})));
}

/// Go `TestResponsesTranslationSendsAdditionalTools` (`additional_tools_test.go:110-137`).
#[test]
fn test_responses_translation_sends_additional_tools() {
    let (body, _) = additional_tools_body();
    let (out, reg, _n2l) = responses_to_anthropic_triple(&body, None, None, "", false, true, false)
        .expect("translate");

    let tools = out
        .get("tools")
        .and_then(|v| v.as_array())
        .expect("tools array");
    assert_eq!(tools.len(), 3, "upstream tools = {}, want 3", tools.len());
    let tool_names: BTreeSet<&str> = tools
        .iter()
        .map(|t| obj_str(t.as_object(), "name"))
        .collect();
    assert!(
        tool_names.contains("functions__exec")
            && tool_names.contains("functions__wait")
            && tool_names.contains("clock__sleep"),
        "upstream tool names = {tool_names:?}"
    );

    assert!(
        reg.lookup("functions__exec").is_some(),
        "registry lost functions__exec"
    );
    assert!(
        ti::dsml_recovery_enabled(Some(&reg)),
        "DSML recovery stayed disabled after additional_tools registration"
    );
    // Paired controls for Go `dsmlRecoveryEnabled` (`reg == nil || len(reg.specs) > 0`).
    assert!(
        ti::dsml_recovery_enabled(None),
        "Go nil reg has DSML recovery enabled"
    );
    let empty_non_nil_reg = build_tool_registry(&[]);
    assert!(
        !ti::dsml_recovery_enabled(Some(&empty_non_nil_reg)),
        "non-nil empty registry disables DSML recovery"
    );

    let msgs = out
        .get("messages")
        .and_then(|v| v.as_array())
        .expect("messages array");
    assert_eq!(msgs.len(), 1, "messages = {msgs:?}");
    assert_eq!(obj_str(msgs[0].as_object(), "role"), "user");

    let sys = obj_str(Some(&out), "system");
    assert_eq!(sys, "", "additional_tools item leaked into system: {sys:?}");
}

/// Go `TestResponsesHasWebSearchFromAdditionalTools` (`additional_tools_test.go:138-152`).
#[test]
fn test_responses_has_web_search_from_additional_tools() {
    let body = json!({
        "input": [
            {
                "type": "additional_tools",
                "tools": [
                    {"type": "web_search_preview", "name": "web_search"},
                ],
            },
        ],
    });
    assert!(
        responses_has_web_search(body.as_object().unwrap()),
        "web_search inside additional_tools was not detected"
    );

    // Negative controls: other tool types inside additional_tools and empty body do not trigger web search.
    let no_ws = json!({
        "input": [
            {"type": "additional_tools", "tools": [{"type": "function", "name": "web_search"}]},
        ],
    });
    assert!(!responses_has_web_search(no_ws.as_object().unwrap()));
    assert!(!responses_has_web_search(&Map::new()));
}

// ---------------------------------------------------------------------------
// dualside_test.go (1 Go test + bridge refresh_archived_down timing verification)
// ---------------------------------------------------------------------------

/// Go `TestTranslatingWriterDownTap` (`dualside_test.go:22-58`).
/// Uses `support::RecordingFlightTap` (Go `fakeTap` equivalent: records `down` bytes via `append_content_down`).
#[test]
fn test_translating_writer_down_tap() {
    use support::RecordingFlightTap;

    // Streaming client: SSE events pass through the tap one by one.
    let mut tw = TranslatingWriter::new(true, "gpt-5-codex", None);
    let tap = Arc::new(RecordingFlightTap::new());
    tw.set_down_tap(tap.clone());
    tw.headers_mut().insert(
        CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    tw.set_status(200);
    tw.write(support::test_sse_all_blocks().as_bytes());
    tw.finish();

    assert!(!tw.sink().body.is_empty(), "client body must be non-empty");
    assert_eq!(
        tap.down_bytes(),
        tw.sink().body,
        "流式 tap 与客户端实收不一致：tap={} 字节, 客户端={} 字节",
        tap.down_bytes().len(),
        tw.sink().body.len()
    );
    assert_eq!(tap.down_string(), tw.sink().body_str());
    assert!(
        tap.down_string().contains("response.completed"),
        "流式 contentDown 应含 response.completed 事件"
    );
    assert_eq!(
        tap.refresh_count(),
        0,
        "direct writer calls do not call refresh_archived_down themselves"
    );

    // Non-streaming client: the one-shot Responses JSON produced by finish also passes through the tap.
    let mut tw2 = TranslatingWriter::new(false, "gpt-5-codex", None);
    let tap2 = Arc::new(RecordingFlightTap::new());
    tw2.set_down_tap(tap2.clone());
    tw2.headers_mut().insert(
        CONTENT_TYPE,
        http::HeaderValue::from_static("text/event-stream"),
    );
    tw2.set_status(200);
    tw2.write(support::test_sse_all_blocks().as_bytes());
    tw2.finish();

    assert!(
        !tw2.sink().body.is_empty(),
        "non-stream client body must be non-empty"
    );
    assert_eq!(
        tap2.down_bytes(),
        tw2.sink().body,
        "非流式 tap 与客户端实收不一致：tap={} 字节, 客户端={} 字节",
        tap2.down_bytes().len(),
        tw2.sink().body.len()
    );
    assert_eq!(tap2.down_string(), tw2.sink().body_str());
    assert!(
        tap2.down_string().contains(r#""object":"response""#),
        "非流式 contentDown 应含一次性 Responses JSON"
    );
    assert_eq!(tap2.refresh_count(), 0);
}

/// Tap that snapshots `down` bytes at the instant `refresh_archived_down` fires.
#[derive(Default, Debug)]
struct RefreshSnapshotTap {
    down: Mutex<Vec<u8>>,
    refreshes: AtomicUsize,
    down_at_refresh: Mutex<Vec<Vec<u8>>>,
}

impl RefreshSnapshotTap {
    fn down_bytes(&self) -> Vec<u8> {
        self.down.lock().clone()
    }

    fn snapshots(&self) -> Vec<Vec<u8>> {
        self.down_at_refresh.lock().clone()
    }
}

impl FlightTap for RefreshSnapshotTap {
    fn append_content_down(&self, data: &[u8]) {
        self.down.lock().extend_from_slice(data);
    }

    fn refresh_archived_down(&self) {
        self.down_at_refresh.lock().push(self.down.lock().clone());
        self.refreshes.fetch_add(1, Ordering::SeqCst);
    }
}

/// End-to-end `serve_responses` bridge verification of down-tap teeing and `refresh_archived_down` timing:
/// `next` attaches a `FlightTap` via `req.meta.ctrl` (matching Go `handler.go` `SetDownTap`), and the bridge
/// must call `refresh_archived_down` exactly once after all client-bound bytes have been teed.
#[tokio::test]
async fn test_translating_writer_down_tap_bridge_refresh_timing() {
    use support::{call_next_body, mock_next_async, proxy_req};

    for client_stream in [true, false] {
        let taps = Arc::new(Mutex::new(Vec::<Arc<RefreshSnapshotTap>>::new()));
        let taps_in = taps.clone();
        let next = mock_next_async(move |req: p429_pipeline::ProxyRequest| {
            let ctrl = req.meta.ctrl.clone().expect("translation sets meta.ctrl");
            assert!(
                ctrl.supports_down_tap(),
                "ResponsesTranslate ctrl supports down_tap"
            );
            let tap = Arc::new(RefreshSnapshotTap::default());
            ctrl.set_down_tap(tap.clone());
            taps_in.lock().push(tap);
            async move {
                Ok(p429_pipeline::ProxyResponse::from_parts(
                    200,
                    {
                        let mut h = http::HeaderMap::new();
                        h.insert(
                            CONTENT_TYPE,
                            http::HeaderValue::from_static("text/event-stream"),
                        );
                        h
                    },
                    support::test_sse_all_blocks().into_bytes(),
                ))
            }
        });

        let state = support::test_translate_state();
        let handler = p429_translate::responses_handler(state, next);
        let req_body = if client_stream {
            r#"{"model":"gpt-5-codex","input":"hi","stream":true}"#
        } else {
            r#"{"model":"gpt-5-codex","input":"hi","stream":false}"#
        };
        let (status, _headers, body) =
            call_next_body(&handler, proxy_req("POST", "/v1/responses", req_body)).await;
        assert_eq!(status, 200, "status for client_stream={client_stream}");
        assert!(!body.is_empty(), "client received bytes");

        let taps = taps.lock();
        assert_eq!(taps.len(), 1, "inner next called once");
        let tap = &taps[0];
        // Byte-for-byte equality between tap bytes and client-received bytes proves each byte is teed once.
        assert_eq!(
            tap.down_bytes(),
            body,
            "tap bytes equal client body (client_stream={client_stream})"
        );
        // refresh_archived_down must have fired exactly once, after all downstream bytes were appended.
        assert_eq!(
            tap.refreshes.load(Ordering::SeqCst),
            1,
            "refresh called once after finish"
        );
        assert_eq!(
            tap.snapshots(),
            vec![body.clone()],
            "at refresh_archived_down time, archived down snapshot already equals final client bytes"
        );
        let text = String::from_utf8_lossy(&body);
        if client_stream {
            assert!(
                text.contains("response.completed"),
                "streaming client got SSE completed event"
            );
        } else {
            assert!(
                text.contains(r#""object":"response""#),
                "non-streaming client got one-shot JSON"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// responses_seq_test.go (4 tests)
// ---------------------------------------------------------------------------

fn new_sse_writer(client_stream: bool, content_type: &str) -> TranslatingWriter {
    let mut tw = TranslatingWriter::new(client_stream, "gpt-5-codex", None);
    tw.headers_mut().insert(
        CONTENT_TYPE,
        http::HeaderValue::from_str(content_type).unwrap(),
    );
    tw.set_status(200);
    tw
}

/// Go `TestResponsesStreamSequenceNumbers` (`responses_seq_test.go:68-86`).
#[test]
fn test_responses_stream_sequence_numbers() {
    let mut tw = new_sse_writer(true, "text/event-stream");
    tw.write(support::test_sse_all_blocks().as_bytes());
    tw.finish();

    let (names, datas) = support::resp_stream_events(&tw.sink().body_str());
    support::assert_seq_numbers_named(&names, &datas);
    assert!(!names.is_empty(), "names non-empty");
    assert_eq!(
        names.first().map(String::as_str),
        Some("response.created"),
        "first event"
    );
    assert_eq!(
        names.last().map(String::as_str),
        Some("response.completed"),
        "last event"
    );
}

/// Go `TestResponsesStreamSequenceNumbersInterrupted` (`responses_seq_test.go:87-107`).
#[test]
fn test_responses_stream_sequence_numbers_interrupted() {
    let mut tw = new_sse_writer(true, "text/event-stream");
    tw.write(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"m\",\"usage\":{}}}\n\n");
    tw.finish();

    let (names, datas) = support::resp_stream_events(&tw.sink().body_str());
    support::assert_seq_numbers_named(&names, &datas);
    assert_eq!(
        names.last().map(String::as_str),
        Some("response.failed"),
        "末事件={:?}, want response.failed",
        names.last()
    );
}

/// Go `TestResponsesStreamFailedErrorObject` (`responses_seq_test.go:108-143`).
#[test]
fn test_responses_stream_failed_error_object() {
    let mut tw = new_sse_writer(true, "text/event-stream");
    let sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"m\",\"usage\":{}}}\n\n",
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n"
    );
    tw.write(sse.as_bytes());
    tw.finish();

    let (names, datas) = support::resp_stream_events(&tw.sink().body_str());
    support::assert_seq_numbers_named(&names, &datas);
    assert_eq!(
        names.last().map(String::as_str),
        Some("response.failed"),
        "末事件={:?}, want response.failed",
        names.last()
    );

    let last = datas.last().expect("last data exists");
    let resp_val = last.get("response").cloned().unwrap_or(Value::Null);
    let resp = p429_jsonutil::as_obj(&resp_val);
    assert_eq!(
        obj_str(resp, "status"),
        "failed",
        "failed response.status={:?}, want failed",
        obj_str(resp, "status")
    );

    let err_val = resp
        .and_then(|r| r.get("error"))
        .cloned()
        .unwrap_or(Value::Null);
    let err_obj = p429_jsonutil::as_obj(&err_val);
    assert!(err_obj.is_some(), "response.error 缺失");
    assert_eq!(
        obj_str(err_obj, "code"),
        "overloaded_error",
        "error.code={:?}, want overloaded_error",
        obj_str(err_obj, "code")
    );
    assert_eq!(
        obj_str(err_obj, "message"),
        "Overloaded",
        "error.message={:?}, want Overloaded",
        obj_str(err_obj, "message")
    );
}

/// Go `TestResponsesStreamSequenceNumbersBackfill` (`responses_seq_test.go:144-168`).
#[test]
fn test_responses_stream_sequence_numbers_backfill() {
    let mut tw = new_sse_writer(true, "application/json");
    let one_shot = r#"{"id":"msg_1","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"hi"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":2}}"#;
    tw.write(one_shot.as_bytes());
    tw.finish();

    let (names, datas) = support::resp_stream_events(&tw.sink().body_str());
    support::assert_seq_numbers_named(&names, &datas);
    for want in [
        "response.created",
        "response.output_item.added",
        "response.output_item.done",
        "response.completed",
    ] {
        let found = names.iter().any(|n| n == want);
        assert!(found, "回填事件流缺 {want:?}: {names:?}");
    }
}

// ---------------------------------------------------------------------------
// responses_tools_test.go (18 tests)
// ---------------------------------------------------------------------------

/// Go `TestCustomToolWrappedAndChoicePreserved` (`responses_tools_test.go:18-68`).
#[test]
fn test_custom_tool_wrapped_and_choice_preserved() {
    let body = json!({
        "model": "gpt-5-codex",
        "input": "hi",
        "tools": [
            {
                "type": "custom",
                "name": "apply_patch",
                "description": "Apply a patch",
                "format": {"type": "grammar", "syntax": "lark", "definition": "start: ..."},
            },
        ],
        "tool_choice": "required",
    });
    let (out, reg) = responses_to_anthropic(body.as_object().unwrap()).expect("err");

    let tools = out
        .get("tools")
        .and_then(|v| v.as_array())
        .expect("tools array");
    assert_eq!(tools.len(), 1, "tools 数={}, 应=1", tools.len());
    let tool = tools[0].as_object().expect("tool object");
    assert_eq!(
        tool.get("name"),
        Some(&json!("apply_patch")),
        "工具名={:?}",
        tool.get("name")
    );

    let schema = obj_field(tool, "input_schema").clone();
    let props = schema
        .get("properties")
        .and_then(|v| v.as_object())
        .expect("schema properties");
    assert!(
        props.contains_key("input"),
        "包装 schema 缺 input 字段: {schema:?}"
    );
    let required = schema
        .get("required")
        .and_then(|v| v.as_array())
        .expect("schema required array");
    assert_eq!(
        required.first(),
        Some(&json!("input")),
        "required={required:?}"
    );

    let desc = tool
        .get("description")
        .and_then(|v| v.as_str())
        .expect("description string");
    assert!(
        desc.contains("Original tool definition:") && desc.contains("lark"),
        "description 未内嵌原始定义: {desc}"
    );

    let tc = obj_field(&out, "tool_choice");
    assert_eq!(obj_str(Some(tc), "type"), "any", "tool_choice={tc:?}");

    assert!(reg.is_custom_tool("apply_patch"), "注册表未标记 custom");
    assert_eq!(
        reg.lookup("apply_patch").map(|s| s.kind),
        Some(ToolKind::Custom)
    );
}

/// Go `TestStringToolBecomesCustom` (`responses_tools_test.go:69-79`).
#[test]
fn test_string_tool_becomes_custom() {
    let reg = build_tool_registry(&[json!("apply_patch")]);
    assert!(
        reg.is_custom_tool("apply_patch"),
        "字符串工具应注册为 custom"
    );
    assert_eq!(reg.tools.len(), 1, "tools 数={}", reg.tools.len());
    assert_eq!(
        reg.lookup("apply_patch").map(|s| s.kind),
        Some(ToolKind::Custom)
    );
    assert_eq!(t_reg_json(&reg)["specs"]["apply_patch"]["kind"], json!(2));
}

/// Go `TestCustomToolCallReplay` (`responses_tools_test.go:80-118`).
#[test]
fn test_custom_tool_call_replay() {
    let body = json!({
        "model": "m",
        "tools": [{"type": "custom", "name": "apply_patch"}],
        "input": [
            {"type": "message", "role": "user", "content": "改个文件"},
            {
                "type": "custom_tool_call", "call_id": "c1", "name": "apply_patch",
                "input": "*** Begin Patch\n*** End Patch",
            },
            {
                "type": "custom_tool_call_output", "call_id": "c1", "output": "ok",
            },
        ],
    });
    let (out, _reg) = responses_to_anthropic(body.as_object().unwrap()).expect("err");
    let msgs: Vec<Value> = out
        .get("messages")
        .and_then(|v| v.as_array())
        .expect("messages array")
        .clone();
    assert_eq!(msgs.len(), 3, "messages 数={}: {msgs:?}", msgs.len());

    let tu = first_block_of_message(&msgs, 1);
    assert_eq!(tu.get("type"), Some(&json!("tool_use")), "tool_use={tu:?}");
    assert_eq!(
        tu.get("name"),
        Some(&json!("apply_patch")),
        "tool_use={tu:?}"
    );
    let input = tu
        .get("input")
        .and_then(|v| v.as_object())
        .expect("tool_use input object");
    assert_eq!(
        input.get("input"),
        Some(&json!("*** Begin Patch\n*** End Patch")),
        "包装 input={input:?}"
    );

    let tr = first_block_of_message(&msgs, 2);
    assert_eq!(
        tr.get("type"),
        Some(&json!("tool_result")),
        "tool_result={tr:?}"
    );
    assert_eq!(
        tr.get("tool_use_id"),
        Some(&json!("c1")),
        "tool_result={tr:?}"
    );
}

/// Go `TestIncompleteCustomToolCallDropped` (`responses_tools_test.go:119-140`).
#[test]
fn test_incomplete_custom_tool_call_dropped() {
    let body = json!({
        "model": "m",
        "input": [
            {"type": "message", "role": "user", "content": "hi"},
            {
                "type": "custom_tool_call", "call_id": "c1", "name": "apply_patch",
                "status": "incomplete", "input": "*** Begin",
            },
        ],
    });
    let (out, _reg) = responses_to_anthropic(body.as_object().unwrap()).expect("err");
    let msgs = out
        .get("messages")
        .and_then(|v| v.as_array())
        .expect("messages array");
    assert_eq!(msgs.len(), 1, "incomplete 调用应被丢弃，messages={msgs:?}");
    assert_eq!(obj_str(msgs[0].as_object(), "role"), "user");
}

/// Go `TestCustomToolInputUnwrap` (`responses_tools_test.go:141-159`).
#[test]
fn test_custom_tool_input_unwrap() {
    let cases = [
        (r#"{"input":"raw text"}"#, "raw text"),
        (r#"{"other":1}"#, r#"{"other":1}"#),
        ("not json", "not json"),
        ("", ""),
    ];
    assert_eq!(cases.len(), 4);
    for (input, want) in cases {
        let got = custom_tool_input_from_arguments(input);
        assert_eq!(
            got, want,
            "customToolInputFromArguments({input:?}) = {got:?}, want {want:?}"
        );
    }
    // Also exercise the crate-root alias `custom_tool_input` on the same table.
    for (input, want) in cases {
        assert_eq!(p429_translate::custom_tool_input(input), want);
    }
}

/// Go `TestNamespaceToolRoundTrip` (`responses_tools_test.go:160-232`).
#[test]
fn test_namespace_tool_round_trip() {
    let body = json!({
        "model": "m",
        "input": "读个文件",
        "tools": [
            {
                "type": "namespace", "name": "mcp_files",
                "tools": [
                    {
                        "type": "function", "name": "read",
                        "description": "Read a file",
                        "parameters": {"type": "object"},
                    },
                ],
            },
        ],
    });
    let (out, reg) = responses_to_anthropic(body.as_object().unwrap()).expect("err");
    let tools = out
        .get("tools")
        .and_then(|v| v.as_array())
        .expect("tools array");
    assert_eq!(tools.len(), 1, "tools 数={}", tools.len());
    assert_eq!(
        tools[0].get("name"),
        Some(&json!("mcp_files__read")),
        "拍平名={}",
        tools[0]
    );

    let spec = reg
        .lookup("mcp_files__read")
        .expect("namespace child registered");
    assert_eq!(spec.kind, ToolKind::Namespace);
    assert_eq!(spec.kind as i32, 1);
    assert_eq!(spec.name, "read");
    assert_eq!(spec.namespace, "mcp_files");

    // Response side: tool_use mcp_files__read -> function_call with name+namespace restored.
    let msg = json!({
        "id": "msg_1",
        "type": "message",
        "content": [
            {
                "type": "tool_use", "id": "call_1", "name": "mcp_files__read",
                "input": {},
            },
        ],
    });
    let resp = anthropic_to_responses_object(msg.as_object().unwrap(), "m", &reg, None, false);
    let output = resp
        .get("output")
        .and_then(|v| v.as_array())
        .expect("output array");
    let item = output[0].as_object().expect("output[0] object");
    assert_eq!(
        item.get("type"),
        Some(&json!("function_call")),
        "输出项={item:?}"
    );
    assert_eq!(item.get("name"), Some(&json!("read")), "输出项={item:?}");
    assert_eq!(
        item.get("namespace"),
        Some(&json!("mcp_files")),
        "输出项={item:?}"
    );

    // Replay side: function_call with namespace -> tool_use flattened name.
    let replay = json!({
        "model": "m",
        "tools": body.get("tools").unwrap().clone(),
        "input": [
            {"type": "message", "role": "user", "content": "读"},
            {
                "type": "function_call", "call_id": "call_1", "name": "read",
                "namespace": "mcp_files", "arguments": "{}",
            },
            {
                "type": "function_call_output", "call_id": "call_1", "output": "内容",
            },
        ],
    });
    let (out2, _reg2) = responses_to_anthropic(replay.as_object().unwrap()).expect("err");
    let msgs: Vec<Value> = out2
        .get("messages")
        .and_then(|v| v.as_array())
        .expect("messages array")
        .clone();
    let tu = first_block_of_message(&msgs, 1);
    assert_eq!(
        tu.get("name"),
        Some(&json!("mcp_files__read")),
        "回放 tool_use 名={:?}",
        tu.get("name")
    );
}

/// Go `TestFlattenNamespaceToolNameTruncation` (`responses_tools_test.go:233-256`).
#[test]
fn test_flatten_namespace_tool_name_truncation() {
    let ns = "n".repeat(40);
    let name = "t".repeat(40);
    let flat = ti::flatten_namespace_tool_name(&ns, &name);
    assert_eq!(
        flat.len(),
        ti::CHAT_TOOL_NAME_MAX_LEN,
        "长度={}，应={}",
        flat.len(),
        ti::CHAT_TOOL_NAME_MAX_LEN
    );
    assert_eq!(ti::CHAT_TOOL_NAME_MAX_LEN, 64);

    let b = flat.as_bytes();
    let prefix = &b[..b.len().saturating_sub(18).min(b.len())];
    assert!(
        prefix.ends_with(b"__") || flat.contains("__"),
        "形状={flat:?}"
    );
    // Exact shape: 40 'n's + "__" + 4 't's = 46-byte prefix, then "__" + 16 lowercase hex chars.
    let expected_head = format!("{}__{}__", "n".repeat(40), "t".repeat(4));
    assert!(
        flat.starts_with(&expected_head),
        "prefix shape: {flat}, expected head {expected_head}"
    );
    assert!(
        prefix.ends_with(b"tttt") && prefix.len() == 46,
        "prefix={:?}",
        String::from_utf8_lossy(prefix)
    );
    assert_eq!(b[46], b'_');
    assert_eq!(b[47], b'_');
    let hex_part = &b[48.min(b.len())..];
    assert_eq!(hex_part.len(), 16);
    assert!(hex_part
        .iter()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));

    // Same input necessarily same output (deterministic); different inputs get different suffixes.
    assert_eq!(flat, ti::flatten_namespace_tool_name(&ns, &name), "不确定");
    assert_ne!(
        flat,
        ti::flatten_namespace_tool_name(&ns, &format!("{name}x")),
        "不同输入撞后缀"
    );

    // Short names not truncated.
    assert_eq!(
        ti::flatten_namespace_tool_name("mcp_files", "read"),
        "mcp_files__read",
        "短名"
    );

    // Multibyte UTF-8 boundary control (never panics, never splits a rune, never exceeds 64 bytes).
    let uni_ns = "名".repeat(30);
    let uni_name = "动".repeat(30);
    let uni_flat = ti::flatten_namespace_tool_name(&uni_ns, &uni_name);
    assert!(uni_flat.len() <= ti::CHAT_TOOL_NAME_MAX_LEN);
    assert!(uni_flat.is_char_boundary(uni_flat.len()));
    assert_eq!(
        uni_flat,
        ti::flatten_namespace_tool_name(&uni_ns, &uni_name)
    );
}

/// Go `TestToolChoiceNamespaceAndUnknown` (`responses_tools_test.go:257-285`).
#[test]
fn test_tool_choice_namespace_and_unknown() {
    let reg = build_tool_registry(&[json!({
        "type": "namespace", "name": "mcp_files",
        "tools": [
            {"type": "function", "name": "read", "parameters": {"type": "object"}},
        ],
    })]);

    let tc = ti::map_tool_choice_to_anthropic(
        &json!({"type": "function", "name": "read", "namespace": "mcp_files"}),
        Some(&reg),
    );
    assert_eq!(
        tc.get("type"),
        Some(&json!("tool")),
        "namespace choice={tc:?}"
    );
    assert_eq!(
        tc.get("name"),
        Some(&json!("mcp_files__read")),
        "namespace choice={tc:?}"
    );

    let tc = ti::map_tool_choice_to_anthropic(
        &json!({"type": "allowed_tools", "tools": []}),
        Some(&reg),
    );
    assert_eq!(
        tc.get("type"),
        Some(&json!("auto")),
        "未知形状应降级 auto，={tc:?}"
    );

    let tc = ti::map_tool_choice_to_anthropic(
        &json!({"type": "custom", "name": "apply_patch"}),
        Some(&reg),
    );
    assert_eq!(tc.get("type"), Some(&json!("tool")), "custom choice={tc:?}");
    assert_eq!(
        tc.get("name"),
        Some(&json!("apply_patch")),
        "custom choice={tc:?}"
    );
}

/// Go `TestToolSearchRoundTrip` (`responses_tools_test.go:286-349`).
#[test]
fn test_tool_search_round_trip() {
    let body = json!({
        "model": "m",
        "input": "找工具",
        "tools": [{"type": "tool_search"}],
    });
    let (out, reg) = responses_to_anthropic(body.as_object().unwrap()).expect("err");
    let tools = out
        .get("tools")
        .and_then(|v| v.as_array())
        .expect("tools array");
    assert!(
        tools.len() == 1 && tools[0].get("name") == Some(&json!("tool_search")),
        "tools={tools:?}"
    );
    let ts_spec = reg.lookup("tool_search").expect("tool_search in registry");
    assert_eq!(ts_spec.kind, ToolKind::ToolSearch);
    assert_eq!(ts_spec.kind as i32, 3);

    // Response side: tool_use tool_search -> tool_search_call item (arguments parsed into an object).
    let msg = json!({
        "id": "msg_1", "type": "message",
        "content": [
            {
                "type": "tool_use", "id": "c1", "name": "tool_search",
                "input": {"query": "filesystem"},
            },
        ],
    });
    let resp = anthropic_to_responses_object(msg.as_object().unwrap(), "m", &reg, None, false);
    let output = resp
        .get("output")
        .and_then(|v| v.as_array())
        .expect("output array");
    let item = output[0].as_object().expect("output[0] object");
    assert_eq!(
        item.get("type"),
        Some(&json!("tool_search_call")),
        "输出项={item:?}"
    );
    assert_eq!(
        item.get("execution"),
        Some(&json!("client")),
        "输出项={item:?}"
    );
    let args = item
        .get("arguments")
        .and_then(|v| v.as_object())
        .expect("arguments object");
    assert_eq!(
        args.get("query"),
        Some(&json!("filesystem")),
        "arguments={args:?}"
    );

    // Replay side: tool_search_call -> tool_use proxy tool name.
    let replay = json!({
        "model": "m",
        "tools": body.get("tools").unwrap().clone(),
        "input": [
            {"type": "message", "role": "user", "content": "找"},
            {
                "type": "tool_search_call", "call_id": "c1",
                "arguments": {"query": "filesystem"},
            },
            {"type": "tool_search_output", "call_id": "c1", "output": "找到 read"},
        ],
    });
    let (out2, _reg2) = responses_to_anthropic(replay.as_object().unwrap()).expect("err");
    let msgs: Vec<Value> = out2
        .get("messages")
        .and_then(|v| v.as_array())
        .expect("messages array")
        .clone();
    let tu = first_block_of_message(&msgs, 1);
    assert_eq!(
        tu.get("name"),
        Some(&json!("tool_search")),
        "回放 tool_use 名={:?}",
        tu.get("name")
    );
    let tr = first_block_of_message(&msgs, 2);
    assert_eq!(
        tr.get("type"),
        Some(&json!("tool_result")),
        "tool_result={tr:?}"
    );
    assert_eq!(
        tr.get("tool_use_id"),
        Some(&json!("c1")),
        "tool_result={tr:?}"
    );
}

/// Go `TestReadToolPagesSanitize` (`responses_tools_test.go:350-418`).
#[test]
fn test_read_tool_pages_sanitize() {
    let in1 = json!({"file_path": "/a", "pages": ""})
        .as_object()
        .unwrap()
        .clone();
    let out1 = sanitize_tool_use_input("Read", Some(&in1));
    let out1_map = out1.as_ref().expect("Read input map non-nil");
    assert!(
        !out1_map.contains_key("pages"),
        "pages 未剔除: {out1_map:?}"
    );
    assert_eq!(out1_map.get("file_path"), Some(&json!("/a")));

    let in2 = json!({"file_path": "/a", "pages": "1-3"})
        .as_object()
        .unwrap()
        .clone();
    let out2 = sanitize_tool_use_input("Read", Some(&in2)).expect("non-nil");
    assert_eq!(
        out2.get("pages"),
        Some(&json!("1-3")),
        "非空 pages 应保留: {out2:?}"
    );

    let in3 = json!({"pages": ""}).as_object().unwrap().clone();
    let out3 = sanitize_tool_use_input("Bash", Some(&in3));
    assert!(in3.contains_key("pages"), "非 Read 工具不应动 (in3)");
    assert!(
        out3.as_ref().is_some_and(|m| m.contains_key("pages")),
        "非 Read 工具不应动 (out3)"
    );

    // Nil map passthrough (Go `input == nil`).
    assert!(sanitize_tool_use_input("Read", None).is_none());

    // JSON-string version (for streaming close-out).
    let got = sanitize_tool_use_input_json("Read", r#"{"file_path":"/a","pages":""}"#);
    assert!(!got.contains("pages"), "JSON 版未剔除: {got}");
    assert!(got.contains("file_path"), "JSON 版应保留 file_path: {got}");
    assert_eq!(
        sanitize_tool_use_input_json("Read", "not json"),
        "not json",
        "坏 JSON 应原样"
    );

    // Replay path: arguments of function_call name=Read should also be cleaned.
    let body = json!({
        "model": "m",
        "input": [
            {"type": "message", "role": "user", "content": "读"},
            {
                "type": "function_call", "call_id": "c1", "name": "Read",
                "arguments": r#"{"file_path":"/a","pages":""}"#,
            },
            {"type": "function_call_output", "call_id": "c1", "output": "x"},
        ],
    });
    let (anth, _reg) = responses_to_anthropic(body.as_object().unwrap()).expect("err");
    let msgs: Vec<Value> = anth
        .get("messages")
        .and_then(|v| v.as_array())
        .expect("messages array")
        .clone();
    let tu = first_block_of_message(&msgs, 1);
    let tu_input = tu
        .get("input")
        .and_then(|v| v.as_object())
        .expect("tu.input object");
    assert!(
        !tu_input.contains_key("pages"),
        "回放 input 未 sanitize: {tu_input:?}"
    );
    assert_eq!(tu_input.get("file_path"), Some(&json!("/a")));
}

/// Go `TestStreamCustomToolCall` (`responses_tools_test.go:419-463`).
#[test]
fn test_stream_custom_tool_call() {
    let reg = build_tool_registry(&[json!({"type": "custom", "name": "apply_patch"})]);
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut conv =
        ti::new_anth_to_resp_stream(Some(ti::vec_emit_cb(events.clone())), "m", Some(reg));
    ti::feed_sse_to_conv(
        &mut conv,
        &tool_use_sse(
            "call_1",
            "apply_patch",
            "{\"input\":\"*** Begin",
            " Patch\"}",
        ),
    );

    let ev_strings = events.lock().clone();
    assert!(!ev_strings.is_empty(), "stream converter emitted events");
    let maps = decode_emitted_data_maps(&ev_strings);
    let mut names = Vec::new();
    let mut done_input = String::new();
    let mut done_item: Option<Map<String, Value>> = None;
    for m in &maps {
        let typ = obj_str(Some(m), "type").to_string();
        names.push(typ.clone());
        if typ == "response.custom_tool_call_input.done" {
            done_input = obj_str(Some(m), "input").to_string();
        }
        if typ == "response.output_item.done" {
            done_item = m.get("item").and_then(|v| v.as_object()).cloned();
        }
    }

    for n in &names {
        assert!(
            n != "response.function_call_arguments.delta"
                && n != "response.function_call_arguments.done",
            "custom 工具不应发 function_call_arguments 事件: {names:?}"
        );
    }
    assert_eq!(
        done_input, "*** Begin Patch",
        "custom_tool_call_input.done input={done_input:?}"
    );
    let di = done_item.expect("done 项 non-nil");
    assert_eq!(
        di.get("type"),
        Some(&json!("custom_tool_call")),
        "done 项={di:?}"
    );
    assert!(
        obj_str(Some(&di), "id").starts_with("ctc_"),
        "custom 项 id 应 ctc_ 前缀: {:?}",
        di.get("id")
    );
}

/// Go `TestStreamNamespaceToolCall` (`responses_tools_test.go:464-504`).
#[test]
fn test_stream_namespace_tool_call() {
    let reg = build_tool_registry(&[json!({
        "type": "namespace", "name": "mcp_files",
        "tools": [
            {"type": "function", "name": "read", "parameters": {"type": "object"}},
        ],
    })]);
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut conv =
        ti::new_anth_to_resp_stream(Some(ti::vec_emit_cb(events.clone())), "m", Some(reg));
    ti::feed_sse_to_conv(
        &mut conv,
        &tool_use_sse("call_1", "mcp_files__read", "{\"path\":", "\"/a\"}"),
    );

    let ev_strings = events.lock().clone();
    assert!(!ev_strings.is_empty());
    let maps = decode_emitted_data_maps(&ev_strings);
    let mut saw_delta = false;
    let mut done_item: Option<Map<String, Value>> = None;
    for m in &maps {
        match obj_str(Some(m), "type") {
            "response.function_call_arguments.delta" => saw_delta = true,
            "response.output_item.done" => {
                done_item = m.get("item").and_then(|v| v.as_object()).cloned();
            }
            _ => {}
        }
    }

    assert!(saw_delta, "namespace（普通函数）应透传 arguments delta");
    let di = done_item.expect("done 项 non-nil");
    assert_eq!(
        di.get("type"),
        Some(&json!("function_call")),
        "done 项={di:?}"
    );
    assert_eq!(di.get("name"), Some(&json!("read")), "done 项={di:?}");
    assert_eq!(
        di.get("namespace"),
        Some(&json!("mcp_files")),
        "done 项={di:?}"
    );
}

/// Go `TestStreamReadToolSanitize` (`responses_tools_test.go:505-543`).
#[test]
fn test_stream_read_tool_sanitize() {
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut conv = ti::new_anth_to_resp_stream(Some(ti::vec_emit_cb(events.clone())), "m", None);
    ti::feed_sse_to_conv(
        &mut conv,
        &tool_use_sse(
            "call_1",
            "Read",
            "{\"file_path\":\"/a\",\"pages\":\"\"}",
            "",
        ),
    );

    let ev_strings = events.lock().clone();
    assert!(!ev_strings.is_empty());
    let maps = decode_emitted_data_maps(&ev_strings);
    let mut saw_delta = false;
    let mut done_args = String::new();
    for m in &maps {
        match obj_str(Some(m), "type") {
            "response.function_call_arguments.delta" => saw_delta = true,
            "response.function_call_arguments.done" => {
                done_args = obj_str(Some(m), "arguments").to_string();
            }
            _ => {}
        }
    }

    assert!(!saw_delta, "Read 不应中途发 delta");
    assert!(
        !done_args.contains("pages"),
        "收拢 arguments 未 sanitize: {done_args}"
    );
    assert!(
        done_args.contains("file_path"),
        "收拢 arguments 丢字段: {done_args}"
    );
    let parsed: Value = serde_json::from_str(&done_args).expect("done arguments valid JSON");
    assert_eq!(parsed.get("file_path"), Some(&json!("/a")));
}

/// Go `TestMCPToolImageNotStringified` (`responses_tools_test.go:544-583`).
#[test]
fn test_mcp_tool_image_not_stringified() {
    let body = json!({
        "model": "m",
        "input": [
            {"type": "message", "role": "user", "content": "看下"},
            {"type": "function_call", "call_id": "c1", "name": "inspect", "arguments": "{}"},
            {
                "type": "function_call_output", "call_id": "c1",
                "output": [
                    {"type": "image", "mimeType": "image/webp", "data": "MCP_SENTINEL"},
                ],
            },
        ],
    });
    let (out, _reg) = responses_to_anthropic(body.as_object().unwrap()).expect("err");
    let msgs: Vec<Value> = out
        .get("messages")
        .and_then(|v| v.as_array())
        .expect("messages array")
        .clone();
    let tr = first_block_of_message(&msgs, 2);
    let content = tr
        .get("content")
        .and_then(|v| v.as_array())
        .expect("tr.content array");
    assert_eq!(content.len(), 2, "content={content:?}");

    let first = content[0].as_object().expect("content[0] object");
    assert_eq!(
        obj_str(Some(first), "type"),
        "text",
        "首块应是 text: {first:?}"
    );
    assert!(
        !obj_str(Some(first), "text").contains("MCP_SENTINEL"),
        "首块应是不含 base64 的文本: {first:?}"
    );

    let img = content[1].as_object().expect("content[1] object");
    assert_eq!(
        img.get("type"),
        Some(&json!("image")),
        "次块应是 image: {img:?}"
    );
    let src = img
        .get("source")
        .and_then(|v| v.as_object())
        .expect("img.source object");
    assert_eq!(
        src.get("media_type"),
        Some(&json!("image/webp")),
        "source={src:?}"
    );
    assert_eq!(
        src.get("data"),
        Some(&json!("MCP_SENTINEL")),
        "source={src:?}"
    );
}

/// Go `TestJSONStringNestedToolImage` (`responses_tools_test.go:584-632`).
#[test]
fn test_json_string_nested_tool_image() {
    let residual = "A".repeat(20000);
    let encoded = to_go_json_vec(&json!({
        "content": [
            {"type": "input_text", "text": "caption"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,STRING_SENTINEL"}},
            {"type": "video", "data": residual.clone()},
        ],
    }));
    let encoded_str = String::from_utf8(encoded).expect("utf8 json");
    let body = json!({
        "model": "m",
        "input": [
            {"type": "message", "role": "user", "content": "看下"},
            {"type": "function_call", "call_id": "c1", "name": "inspect", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "c1", "output": encoded_str},
        ],
    });
    let (out, _reg) = responses_to_anthropic(body.as_object().unwrap()).expect("err");
    let msgs: Vec<Value> = out
        .get("messages")
        .and_then(|v| v.as_array())
        .expect("messages array")
        .clone();
    let tr = first_block_of_message(&msgs, 2);
    let content = tr
        .get("content")
        .and_then(|v| v.as_array())
        .expect("tr.content array");

    let mut found_image = false;
    for c in content {
        let cm = c.as_object().expect("content block object");
        match obj_str(Some(cm), "type") {
            "image" => {
                let src = cm.get("source").and_then(|v| v.as_object());
                if obj_str(src, "data") == "STRING_SENTINEL" {
                    found_image = true;
                }
            }
            "text" => {
                let txt = obj_str(Some(cm), "text");
                if txt.contains("STRING_SENTINEL") {
                    let b = txt.as_bytes();
                    let snippet = String::from_utf8_lossy(&b[..100.min(b.len())]);
                    panic!("文本块不应残留图片 base64: {snippet}");
                }
                if txt.contains(&residual) {
                    let b = txt.as_bytes();
                    let snippet = String::from_utf8_lossy(&b[..100.min(b.len())]);
                    panic!("大 base64 残留应被 clamp: {snippet}");
                }
            }
            _ => {}
        }
    }
    assert!(found_image, "字符串里的图片应被提成 image 块: {content:?}");
}

/// Go `TestToolResultErrorMarker` (`responses_tools_test.go:633-656`).
#[test]
fn test_tool_result_error_marker() {
    assert_eq!(
        ti::TOOL_RESULT_ERROR_MARKER,
        "[cc-switch:tool-result-error]"
    );
    let item = json!({
        "type": "function_call_output", "call_id": "c1",
        "output": [
            {"type": "input_text", "text": ti::TOOL_RESULT_ERROR_MARKER},
            {"type": "input_text", "text": "boom"},
        ],
    });
    let (content, is_error) =
        ti::tool_result_content_from_responses_item(item.as_object().unwrap());
    assert!(is_error, "error marker 应置 is_error");
    let blocks = content.as_array().expect("content blocks array");
    assert_eq!(blocks.len(), 1, "blocks={blocks:?}");
    assert_eq!(
        obj_str(blocks[0].as_object(), "text"),
        "boom",
        "marker 本身不进内容: {blocks:?}"
    );

    // Plain string output unaffected.
    let plain = json!({"output": "正常结果"});
    let (c2, e2) = ti::tool_result_content_from_responses_item(plain.as_object().unwrap());
    assert!(!e2 && c2 == json!("正常结果"), "普通字符串={c2:?} err={e2}");
}

/// Go `TestInputFileToDocument` (`responses_tools_test.go:657-704`).
#[test]
fn test_input_file_to_document() {
    let p1 = json!({
        "type": "input_file", "filename": "a.pdf",
        "file_data": "data:application/pdf;base64,AAA=",
    });
    let blk = ti::document_block_from_input_file(Some(p1.as_object().unwrap()))
        .expect("document non-nil");
    assert_eq!(
        blk.get("type"),
        Some(&json!("document")),
        "document={blk:?}"
    );
    assert_eq!(blk.get("title"), Some(&json!("a.pdf")), "document={blk:?}");
    let src = blk
        .get("source")
        .and_then(|v| v.as_object())
        .expect("source object");
    assert_eq!(src.get("type"), Some(&json!("base64")), "source={src:?}");
    assert_eq!(
        src.get("media_type"),
        Some(&json!("application/pdf")),
        "source={src:?}"
    );
    assert_eq!(src.get("data"), Some(&json!("AAA=")), "source={src:?}");

    // file_url form.
    let p2 = json!({"type": "input_file", "file_url": "https://x.com/a.pdf"});
    let blk2 = ti::document_block_from_input_file(Some(p2.as_object().unwrap()))
        .expect("document url non-nil");
    let src2 = blk2
        .get("source")
        .and_then(|v| v.as_object())
        .expect("source2 object");
    assert_eq!(
        src2.get("url"),
        Some(&json!("https://x.com/a.pdf")),
        "url 形式={blk2:?}"
    );

    // Message-content path.
    let body = json!({
        "model": "m",
        "input": [
            {
                "type": "message", "role": "user",
                "content": [
                    {
                        "type": "input_file", "filename": "a.pdf",
                        "file_data": "data:application/pdf;base64,AAA=",
                    },
                ],
            },
        ],
    });
    let (out, _reg) = responses_to_anthropic(body.as_object().unwrap()).expect("err");
    let msgs: Vec<Value> = out
        .get("messages")
        .and_then(|v| v.as_array())
        .expect("messages array")
        .clone();
    let first = first_block_of_message(&msgs, 0);
    assert_eq!(
        first.get("type"),
        Some(&json!("document")),
        "消息里的 input_file={first:?}"
    );
}

/// Go `TestUsageCacheWriteTokens` (`responses_tools_test.go:705-722`).
#[test]
fn test_usage_cache_write_tokens() {
    let usage = json!({
        "input_tokens": 10.0,
        "output_tokens": 5.0,
        "cache_read_input_tokens": 100.0,
        "cache_creation_input_tokens": 20.0,
    });
    let u = Value::Object(build_responses_usage(Some(usage.as_object().unwrap())));
    assert_eq!(
        u["input_tokens"],
        json!(130),
        "input_tokens={}",
        u["input_tokens"]
    );
    assert_eq!(
        u["output_tokens"],
        json!(5),
        "output_tokens={}",
        u["output_tokens"]
    );
    assert_eq!(
        u["total_tokens"],
        json!(135),
        "total_tokens={}",
        u["total_tokens"]
    );

    let details = u["input_tokens_details"]
        .as_object()
        .expect("input_tokens_details object");
    assert_eq!(
        details.get("cached_tokens"),
        Some(&json!(100)),
        "details={details:?}"
    );
    assert_eq!(
        details.get("cache_write_tokens"),
        Some(&json!(20)),
        "details={details:?}"
    );

    assert_eq!(
        u["cache_creation_input_tokens"],
        json!(20),
        "顶层别名={}",
        u["cache_creation_input_tokens"]
    );
}
