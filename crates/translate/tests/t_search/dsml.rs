//! Ports of `.baseline/go-src/internal/translate/dsml_test.go` (9 tests).

use http::header::CONTENT_TYPE;
use http::HeaderValue;
use p429_translate::test_internals as ti;
use p429_translate::{
    anthropic_to_responses_object_opt, split_dsml_text, DsmlCall, DsmlEvent, DsmlEventKind,
    TranslatingWriter,
};
use serde_json::{json, Map, Value};

const DSML_LEAKED_TEXT: &str = "我先查询广州的实时天气和今天的预报。\n\n\
<｜｜DSML｜｜ calls>\n\
<｜｜DSML｜｜ invoke name=\"exec_command\">\n\
<｜｜DSML｜｜ parameter name=\"cmd\" string=\"true\">echo hi</｜｜DSML｜｜ parameter>\n\
<｜｜DSML｜｜ parameter name=\"workdir\" string=\"true\">C:\\Users\\aaahzb</｜｜DSML｜｜ parameter>\n\
<｜｜DSML｜｜ parameter name=\"yield_time_ms\" string=\"false\">30000</｜｜DSML｜｜ parameter>\n\
<｜｜DSML｜｜ parameter name=\"max_output_tokens\" string=\"false\">5000</｜｜DSML｜｜ parameter>\n\
</｜｜DSML｜｜ invoke>\n\
</｜｜DSML｜｜ calls>";

fn collect_dsml_events(evs: &[DsmlEvent]) -> (String, Vec<DsmlCall>) {
    let mut text = String::new();
    let mut calls = Vec::new();
    for ev in evs {
        if ev.kind == DsmlEventKind::Text {
            text.push_str(&ev.text);
        } else {
            calls.push(ev.call.clone());
        }
    }
    (text, calls)
}

fn assert_exec_command_call(call: &DsmlCall) {
    assert_eq!(call.name, "exec_command", "call name = {:?}", call.name);
    assert_eq!(
        call.args.get("cmd"),
        Some(&json!("echo hi")),
        "cmd = {:?}, want \"echo hi\"",
        call.args.get("cmd")
    );
    assert_eq!(
        call.args.get("workdir"),
        Some(&json!(r"C:\Users\aaahzb")),
        "workdir = {:?}",
        call.args.get("workdir")
    );
    assert_eq!(
        call.args.get("yield_time_ms").and_then(|v| v.as_f64()),
        Some(30000.0),
        "yield_time_ms = {:?}, want float64(30000)",
        call.args.get("yield_time_ms")
    );
    assert_eq!(
        call.args.get("max_output_tokens").and_then(|v| v.as_f64()),
        Some(5000.0),
        "max_output_tokens = {:?}, want float64(5000)",
        call.args.get("max_output_tokens")
    );
}

// Go TestDSMLRecoversLeakedEnvelope (dsml_test.go:56-68)
#[test]
fn test_dsml_recovers_leaked_envelope() {
    let (text, calls) = collect_dsml_events(&split_dsml_text(DSML_LEAKED_TEXT));
    assert_eq!(
        text, "我先查询广州的实时天气和今天的预报。\n\n",
        "text = {text:?}"
    );
    assert_eq!(calls.len(), 1, "calls = {}, want 1", calls.len());
    assert_exec_command_call(&calls[0]);
}

// Go TestDSMLScannerChunkBoundaries (dsml_test.go:69-101)
#[test]
fn test_dsml_scanner_chunk_boundaries() {
    let mut sc = ti::new_dsml_scanner();
    let mut all_evs: Vec<DsmlEvent> = Vec::new();
    for r in DSML_LEAKED_TEXT.chars() {
        all_evs.extend(sc.feed(&r.to_string()));
    }
    all_evs.extend(sc.flush());
    let (text, calls) = collect_dsml_events(&all_evs);
    assert!(
        !text.contains("DSML") && !text.contains("exec_command"),
        "markup leaked into text: {text:?}"
    );
    assert_eq!(
        text, "我先查询广州的实时天气和今天的预报。\n\n",
        "text = {text:?}"
    );
    assert_eq!(calls.len(), 1, "calls = {}, want 1", calls.len());
    assert_exec_command_call(&calls[0]);
}

// Go TestDSMLOfficialAndHalfwidthVariants (dsml_test.go:102-125)
#[test]
fn test_dsml_official_and_halfwidth_variants() {
    let official = "前言\n\
<｜DSML｜tool_calls>\n\
<｜DSML｜invoke name=\"shell\">\n\
<｜DSML｜parameter name=\"command\" string=\"true\">ls -la</｜DSML｜parameter>\n\
</｜DSML｜invoke>\n\
</｜DSML｜tool_calls>";
    let halfwidth = "前言\n\
<|DSML|function_calls>\n\
<|DSML|invoke name=\"shell\">\n\
<|DSML|parameter name=\"command\" string=\"true\">ls -la</|DSML|parameter>\n\
</|DSML|invoke>\n\
</|DSML|function_calls>";
    for (name, src) in [("official", official), ("halfwidth", halfwidth)] {
        let (text, calls) = collect_dsml_events(&split_dsml_text(src));
        assert_eq!(text, "前言\n", "{name}: text = {text:?}");
        assert_eq!(calls.len(), 1, "{name}: calls len = {}", calls.len());
        assert_eq!(calls[0].name, "shell", "{name}: call name");
        assert_eq!(
            calls[0].args.get("command"),
            Some(&json!("ls -la")),
            "{name}: calls = {calls:?}"
        );
    }
}

// Go TestDSMLParallelCallsAndTrailingText (dsml_test.go:126-146)
#[test]
fn test_dsml_parallel_calls_and_trailing_text() {
    let src = "<｜｜DSML｜｜ calls>\
<｜｜DSML｜｜ invoke name=\"first\"><｜｜DSML｜｜ parameter name=\"x\" string=\"false\">[1,2]</｜｜DSML｜｜ parameter></｜｜DSML｜｜ invoke>\
<｜｜DSML｜｜ invoke name=\"second\"><｜｜DSML｜｜ parameter name=\"ok\" string=\"false\">true</｜｜DSML｜｜ parameter></｜｜DSML｜｜ invoke>\
</｜｜DSML｜｜ calls>尾巴";
    let (text, calls) = collect_dsml_events(&split_dsml_text(src));
    assert_eq!(text, "尾巴", "text = {text:?}");
    assert_eq!(calls.len(), 2, "calls len = {}, want 2", calls.len());
    assert_eq!(calls[0].name, "first", "calls = {calls:?}");
    assert_eq!(calls[1].name, "second", "calls = {calls:?}");
    assert_eq!(
        calls[0]
            .args
            .get("x")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(2),
        "first.x = {:?}",
        calls[0].args.get("x")
    );
    assert_eq!(
        calls[1].args.get("ok").and_then(|v| v.as_bool()),
        Some(true),
        "second.ok = {:?}",
        calls[1].args.get("ok")
    );
}

// Go TestDSMLTruncatedEnvelopeRecoversCompleteCall (dsml_test.go:147-160)
#[test]
fn test_dsml_truncated_envelope_recovers_complete_call() {
    let src = "<｜｜DSML｜｜ calls>\n\
<｜｜DSML｜｜ invoke name=\"exec_command\">\n\
<｜｜DSML｜｜ parameter name=\"cmd\" string=\"true\">echo hi</｜｜DSML｜｜ parameter>\n\
</｜｜DSML｜｜ invoke>\n";
    let (text, calls) = collect_dsml_events(&split_dsml_text(src));
    assert_eq!(text, "", "text = {text:?}, want empty");
    assert_eq!(calls.len(), 1, "calls len = {}", calls.len());
    assert_eq!(calls[0].name, "exec_command", "calls = {calls:?}");
    assert_eq!(
        calls[0].args.get("cmd"),
        Some(&json!("echo hi")),
        "calls = {calls:?}"
    );
}

// Go TestDSMLTruncatedInvokeDropped (dsml_test.go:161-173)
#[test]
fn test_dsml_truncated_invoke_dropped() {
    let src = "<｜｜DSML｜｜ calls>\n\
<｜｜DSML｜｜ invoke name=\"exec_command\">\n\
<｜｜DSML｜｜ parameter name=\"cmd\" string=\"true\">rm -rf /";
    let (text, calls) = collect_dsml_events(&split_dsml_text(src));
    assert_eq!(text, "", "text = {text:?}, want empty");
    assert!(
        calls.is_empty(),
        "truncated invoke must not produce a call: {calls:?}"
    );
}

// Go TestDSMLPlainTextUnchanged (dsml_test.go:174-192)
#[test]
fn test_dsml_plain_text_unchanged() {
    let cases = [
        "compare a < b and c > d",
        "<div class=\"x\">hello</div>",
        "inline <| not a marker",
        "trailing angle <",
        "<｜hmm no marker",
    ];
    for src in cases {
        let (text, calls) = collect_dsml_events(&split_dsml_text(src));
        assert_eq!(text, src, "text = {text:?}, want {src:?}");
        assert!(calls.is_empty(), "{src:?}: unexpected calls {calls:?}");
    }
}

// Go TestDSMLBufferedConversion (dsml_test.go:193-228)
#[test]
fn test_dsml_buffered_conversion() {
    let msg: Map<String, Value> = json!({
        "id": "msg_1",
        "model": "deepseek-v4-flash",
        "content": [
            {"type": "text", "text": DSML_LEAKED_TEXT},
        ],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 10, "output_tokens": 5},
    })
    .as_object()
    .unwrap()
    .clone();
    // Go passes nil reg -> None enables DSML recovery.
    let obj = anthropic_to_responses_object_opt(&msg, "gpt-5-codex", None, None, false);
    let out = obj
        .get("output")
        .and_then(|v| v.as_array())
        .expect("output array");
    assert_eq!(
        out.len(),
        2,
        "output items = {}, want 2: {out:?}",
        out.len()
    );
    let msg_item = out[0].as_object().expect("first item map");
    assert_eq!(
        msg_item.get("type").and_then(|v| v.as_str()),
        Some("message"),
        "first item type = {:?}",
        msg_item.get("type")
    );
    let content_arr = msg_item
        .get("content")
        .and_then(|v| v.as_array())
        .expect("content array");
    let content = content_arr[0].as_object().expect("content[0] map");
    let got = content
        .get("text")
        .and_then(|v| v.as_str())
        .expect("text string");
    assert!(!got.contains("DSML"), "markup leaked: {got:?}");
    let call = out[1].as_object().expect("second item map");
    assert_eq!(
        call.get("type").and_then(|v| v.as_str()),
        Some("function_call"),
        "second item = {call:?}"
    );
    assert_eq!(
        call.get("name").and_then(|v| v.as_str()),
        Some("exec_command"),
        "second item = {call:?}"
    );
    let args_str = call
        .get("arguments")
        .and_then(|v| v.as_str())
        .expect("arguments string");
    let args: Value = serde_json::from_str(args_str).expect("arguments JSON parses");
    assert_eq!(
        args.get("yield_time_ms").and_then(|v| v.as_f64()),
        Some(30000.0),
        "args = {args:?}"
    );
}

// Go TestDSMLStreamingEvents (dsml_test.go:229-304)
#[test]
fn test_dsml_streaming_events() {
    let mut sse = String::new();
    sse.push_str("event: message_start\n");
    sse.push_str("data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_dsml\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"deepseek-v4-flash\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":12,\"output_tokens\":1}}}\n\n");
    sse.push_str("event: content_block_start\n");
    sse.push_str("data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n");
    let runes: Vec<char> = DSML_LEAKED_TEXT.chars().collect();
    let mut i = 0usize;
    while i < runes.len() {
        let end = (i + 7).min(runes.len());
        let chunk: String = runes[i..end].iter().collect();
        let m = json!({
            "type": "content_block_delta",
            "index": 0,
            "delta": {"type": "text_delta", "text": chunk},
        });
        sse.push_str("event: content_block_delta\ndata: ");
        sse.push_str(&String::from_utf8(p429_jsonutil::to_go_json_vec(&m)).unwrap());
        sse.push_str("\n\n");
        i += 7;
    }
    sse.push_str("event: content_block_stop\n");
    sse.push_str("data: {\"type\":\"content_block_stop\",\"index\":0}\n\n");
    sse.push_str("event: message_delta\n");
    sse.push_str("data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":60}}\n\n");
    sse.push_str("event: message_stop\n");
    sse.push_str("data: {\"type\":\"message_stop\"}\n\n");

    let mut tw = TranslatingWriter::new(true, "gpt-5-codex", None);
    tw.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    tw.set_status(200);
    tw.write(sse.as_bytes());
    tw.finish();

    let body = tw.sink().body_str();
    let (names, datas) = crate::support::resp_stream_events(&body);
    crate::support::assert_seq_numbers_named(&names, &datas);
    let mut streamed_text = String::new();
    let mut call_item: Option<Map<String, Value>> = None;
    for (i, name) in names.iter().enumerate() {
        match name.as_str() {
            "response.output_text.delta" => {
                streamed_text.push_str(
                    datas[i]
                        .get("delta")
                        .and_then(|v| v.as_str())
                        .expect("delta string"),
                );
            }
            "response.output_text.done" => {
                let t = datas[i]
                    .get("text")
                    .and_then(|v| v.as_str())
                    .expect("done text string");
                assert!(
                    !t.contains("DSML"),
                    "markup leaked in output_text.done: {t:?}"
                );
            }
            "response.output_item.done" => {
                let item = datas[i]
                    .get("item")
                    .and_then(|v| v.as_object())
                    .expect("item object");
                if item.get("type").and_then(|v| v.as_str()) == Some("function_call") {
                    call_item = Some(item.clone());
                }
            }
            _ => {}
        }
    }
    assert!(
        !streamed_text.contains("DSML")
            && streamed_text == "我先查询广州的实时天气和今天的预报。\n\n",
        "streamed text = {streamed_text:?}"
    );
    let call_item = call_item.expect("no function_call item reached the client");
    assert_eq!(
        call_item.get("name").and_then(|v| v.as_str()),
        Some("exec_command"),
        "call name = {:?}",
        call_item.get("name")
    );
    let args = call_item
        .get("arguments")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    assert!(
        args.contains("\"yield_time_ms\":30000"),
        "arguments = {args:?}"
    );

    let final_obj = datas
        .last()
        .expect("non-empty datas")
        .get("response")
        .and_then(|v| v.as_object())
        .expect("final response");
    let output = final_obj
        .get("output")
        .and_then(|v| v.as_array())
        .expect("final output array");
    assert_eq!(
        output.len(),
        2,
        "final output items = {}, want 2",
        output.len()
    );
    assert_eq!(
        output[0].get("type").and_then(|v| v.as_str()),
        Some("message"),
        "final output[0] type"
    );
    assert_eq!(
        output[1].get("type").and_then(|v| v.as_str()),
        Some("function_call"),
        "final output[1] type"
    );
}
