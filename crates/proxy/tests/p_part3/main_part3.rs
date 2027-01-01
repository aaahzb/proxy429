use crate::support::*;

// Ported from Go internal/proxy/main_test.go (part 3).

// Complete native Anthropic SSE stream (terminal event is `message_stop`, never an OpenAI `[DONE]` stub),
// so both `stream:true` and non-stream clients receive a well-formed response from mock upstreams.
const SSE_START_DONE: &str = concat!(
    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_ssd\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
    "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n",
    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
);

/// `TestTrafficRTCountsUpstreamBytes` (main_test.go:28-51).
#[tokio::test]
async fn test_traffic_rt_counts_upstream_bytes() {
    let up = spawn_sync_upstream(|_req| MockResp::text(200, "0123456789")).await;
    let rig = ProxyRig::builder().upstream(&up.base_url).build();

    let body = br#"{"hello":"upstream"}"#;
    let req = rig
        .app
        .upstream_client
        .inner()
        .post(&up.base_url)
        .header("content-type", "application/json")
        .body(body.to_vec())
        .build()
        .expect("build upstream request");
    let resp = rig
        .app
        .upstream_client
        .execute(req, &rig.app.recorder)
        .await
        .expect("POST through trafficRT failed");
    assert_eq!(resp.status(), 200);
    let (_status, _headers, got_body) =
        resp.collect(1024).await.expect("collect upstream response");
    assert_eq!(got_body, b"0123456789");

    let bytes_up = rig.app.recorder.stats.bytes_up.load(Ordering::SeqCst);
    assert_eq!(
        bytes_up,
        body.len() as i64,
        "bytesUp={}, want {} (request body bytes)",
        bytes_up,
        body.len()
    );
    let bytes_down = rig.app.recorder.stats.bytes_down.load(Ordering::SeqCst);
    assert_eq!(
        bytes_down, 10,
        "bytesDown={}, want 10 (response body bytes)",
        bytes_down
    );
}

/// `TestParseSSEStatsMessageStart` (main_test.go:94-118).
#[test]
fn test_parse_sse_stats_message_start() {
    let stats = LiveStats::default();
    let mut last = 0i64;
    let mut last_in = 0i64;
    let mut last_cr = 0i64;
    let mut last_cc = 0i64;
    let mut saw = false;
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_start","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":5,"cache_creation_input_tokens":3,"output_tokens":1}}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    assert_eq!(
        stats.with_inner(|s| s.cache_read),
        5,
        "cacheRead={} want 5",
        stats.with_inner(|s| s.cache_read)
    );
    assert_eq!(
        stats.with_inner(|s| s.cache_creation),
        3,
        "cacheCreation={} want 3",
        stats.with_inner(|s| s.cache_creation)
    );
    assert_eq!(
        stats.with_inner(|s| s.input_tokens),
        10,
        "input={} want 10",
        stats.with_inner(|s| s.input_tokens)
    );
    assert_eq!(
        stats.with_inner(|s| s.output_tokens),
        1,
        "output={} want 1",
        stats.with_inner(|s| s.output_tokens)
    );
    assert!(
        last == 1 && last_cc == 3,
        "last={} lastCC={} want 1/3",
        last,
        last_cc
    );
    assert!(!saw, "message_start 不应置 sawDeltaUsage");
}

/// `TestParseSSEStatsOutputDelta` (main_test.go:119-132).
#[test]
fn test_parse_sse_stats_output_delta() {
    let stats = LiveStats::default();
    let mut last = 0i64;
    let mut last_in = 0i64;
    let mut last_cr = 0i64;
    let mut last_cc = 0i64;
    let mut saw = false;
    // Single stream: output_tokens is cumulative 1→10→20→50; the global should record only the final 50 (sum of deltas).
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_start","message":{"usage":{"output_tokens":1}}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_delta","usage":{"output_tokens":10}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_delta","usage":{"output_tokens":20}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_delta","usage":{"output_tokens":50}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    let output = stats.with_inner(|s| s.output_tokens);
    assert_eq!(output, 50, "output={} want 50", output);
}

/// `TestParseSSEStatsMultiStream` (main_test.go:133-144).
#[test]
fn test_parse_sse_stats_multi_stream() {
    let stats = LiveStats::default();
    let (mut last_a, mut last_b) = (0i64, 0i64);
    let (mut in_a, mut in_b) = (0i64, 0i64);
    let (mut cr_a, mut cr_b) = (0i64, 0i64);
    let (mut cc_a, mut cc_b) = (0i64, 0i64);
    let (mut saw_a, mut saw_b) = (false, false);
    // Two concurrent streams each keep their own lastOutput; the global accumulates both currents: 100+30=130.
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_delta","usage":{"output_tokens":100}}"#,
        &mut last_a,
        &mut in_a,
        &mut cr_a,
        &mut cc_a,
        &mut saw_a,
    );
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_delta","usage":{"output_tokens":30}}"#,
        &mut last_b,
        &mut in_b,
        &mut cr_b,
        &mut cc_b,
        &mut saw_b,
    );
    let output = stats.with_inner(|s| s.output_tokens);
    assert_eq!(output, 130, "output={} want 130", output);
}

/// `TestParseSSEStatsIgnoresNonData` (main_test.go:145-159).
#[test]
fn test_parse_sse_stats_ignores_non_data() {
    let stats = LiveStats::default();
    let mut last = 0i64;
    let mut last_in = 0i64;
    let mut last_cr = 0i64;
    let mut last_cc = 0i64;
    let mut saw = false;
    parse_sse_stats_go(
        &stats,
        br#"event: content_block_delta"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    parse_sse_stats_go(
        &stats,
        br#"data: [DONE]"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    parse_sse_stats_go(
        &stats,
        b"",
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"content_block_delta","delta":{"text":"x"}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    let output = stats.with_inner(|s| s.output_tokens);
    let cache_read = stats.with_inner(|s| s.cache_read);
    assert!(
        output == 0 && cache_read == 0,
        "非 usage 事件不应计数: output={} cacheRead={}",
        output,
        cache_read
    );
}

/// `TestParseSSEStatsUsageNoDoubleCount` (main_test.go:160-181).
#[test]
fn test_parse_sse_stats_usage_no_double_count() {
    let stats = LiveStats::default();
    let mut last = 0i64;
    let mut last_in = 0i64;
    let mut last_cr = 0i64;
    let mut last_cc = 0i64;
    let mut saw = false;
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_start","message":{"usage":{"input_tokens":45814,"cache_read_input_tokens":9000,"output_tokens":1}}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_delta","usage":{"input_tokens":1270,"cache_read_input_tokens":200,"output_tokens":50}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    let input = stats.with_inner(|s| s.input_tokens);
    assert_eq!(input, 1270, "input={} want 1270 (取最后值，非 max)", input);
    let cache_read = stats.with_inner(|s| s.cache_read);
    assert_eq!(
        cache_read, 200,
        "cacheRead={} want 200 (取最后值)",
        cache_read
    );
    let output = stats.with_inner(|s| s.output_tokens);
    assert_eq!(output, 50, "output={} want 50", output);
    // last should also be the final value
    assert!(
        last_in == 1270 && last_cr == 200 && last == 50,
        "last={}/{}/{} want 1270/200/50",
        last_in,
        last_cr,
        last
    );
}

/// `TestParseSSEStatsUsageMissingField` (main_test.go:182-204).
#[test]
fn test_parse_sse_stats_usage_missing_field() {
    let stats = LiveStats::default();
    let mut last = 0i64;
    let mut last_in = 0i64;
    let mut last_cr = 0i64;
    let mut last_cc = 0i64;
    let mut saw = false;
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_start","message":{"usage":{"input_tokens":100,"cache_read_input_tokens":50,"output_tokens":1}}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    // message_delta carries only output_tokens; input/cache_read are missing and should stay 100/50
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_delta","usage":{"output_tokens":80}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    let input = stats.with_inner(|s| s.input_tokens);
    assert_eq!(input, 100, "input={} want 100 (缺失字段不应覆盖)", input);
    let cache_read = stats.with_inner(|s| s.cache_read);
    assert_eq!(
        cache_read, 50,
        "cacheRead={} want 50 (缺失字段不应覆盖)",
        cache_read
    );
    let output = stats.with_inner(|s| s.output_tokens);
    assert_eq!(output, 80, "output={} want 80", output);
    assert!(saw, "带 usage 的 message_delta 应置 sawDeltaUsage");
}

/// `TestRollbackUsageStats` (main_test.go:221-234).
#[test]
fn test_rollback_usage_stats() {
    let stats = LiveStats::default();
    let mut last = 0i64;
    let mut last_in = 0i64;
    let mut last_cr = 0i64;
    let mut last_cc = 0i64;
    let mut saw = false;
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_start","message":{"usage":{"input_tokens":2899,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"output_tokens":1}}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    let in_before = stats.with_inner(|s| s.input_tokens);
    let out_before = stats.with_inner(|s| s.output_tokens);
    assert!(
        in_before == 2899 && out_before == 1,
        "中断前: in={} out={} want 2899/1",
        in_before,
        out_before
    );
    rollback_usage_stats(&stats, last_in, last_cr, last_cc, last);
    let in_after = stats.with_inner(|s| s.input_tokens);
    let cr_after = stats.with_inner(|s| s.cache_read);
    let cc_after = stats.with_inner(|s| s.cache_creation);
    let out_after = stats.with_inner(|s| s.output_tokens);
    assert!(
        in_after == 0 && cr_after == 0 && cc_after == 0 && out_after == 0,
        "回滚后应全零: in={} cr={} cc={} out={}",
        in_after,
        cr_after,
        cc_after,
        out_after
    );
}

/// `TestRecentLatency` (main_test.go:335-356).
#[test]
fn test_recent_latency() {
    let stats = LiveStats::default();
    stats.reset_sample_cap(3);
    // 3 samples: first-byte 100/200/300ms, streaming 1000/2000/3000ms, output 10/20/30 tokens
    stats.push_first_byte(100);
    stats.push_throughput(1000, 10);
    stats.push_first_byte(200);
    stats.push_throughput(2000, 20);
    stats.push_first_byte(300);
    stats.push_throughput(3000, 30);
    let (avg_fb, tps) = stats.recent_latency();
    // Average first-byte = (100+200+300)/3 = 200ms
    assert_eq!(avg_fb, 200.0, "avgFB={} want 200", avg_fb);
    // Weighted throughput = (10+20+30) / ((1000+2000+3000)/1000) = 60/6 = 10 tok/s
    assert_eq!(tps, 10.0, "tps={} want 10", tps);
}

/// `TestRecentLatencyRingOverwrite` (main_test.go:357-377).
#[test]
fn test_recent_latency_ring_overwrite() {
    let stats = LiveStats::default();
    stats.reset_sample_cap(2);
    stats.push_first_byte(100);
    stats.push_throughput(1000, 10);
    stats.push_first_byte(200);
    stats.push_throughput(1000, 20);
    stats.push_first_byte(300);
    stats.push_throughput(1000, 30); // Capacity 2; overwrites the 1st sample (100,10)
    let (avg_fb, tps) = stats.recent_latency();
    // Window holds 200/300: average first-byte = 250ms
    assert_eq!(avg_fb, 250.0, "avgFB={} want 250（环形覆盖后）", avg_fb);
    // Throughput = (20+30)/(2000/1000) = 25 tok/s
    assert_eq!(tps, 25.0, "tps={} want 25", tps);
}

/// `TestRecentLatencyEmpty` (main_test.go:378-388).
#[test]
fn test_recent_latency_empty() {
    let stats = LiveStats::default();
    stats.reset_sample_cap(5);
    let (avg_fb, tps) = stats.recent_latency();
    assert!(
        avg_fb == 0.0 && tps == 0.0,
        "空窗口 avgFB={} tps={} want 0,0",
        avg_fb,
        tps
    );
}

/// `TestParseToolCallName` (main_test.go:815-837).
#[test]
fn test_parse_tool_call_name() {
    let cases: &[(&str, &str)] = &[
        (
            r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"Read","input":{}}}"#,
            "Read",
        ),
        (
            r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"server_tool_use","id":"s1","name":"web_search","input":{}}}"#,
            "web_search",
        ),
        (
            r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
            "",
        ),
        (
            r#"data: {"type":"content_block_start","index":2,"content_block":{"type":"web_search_tool_result","tool_use_id":"s1","content":[]}}"#,
            "",
        ),
        (r#"data: {"type":"message_stop"}"#, ""),
        (r#"data: [DONE]"#, ""),
        (r#"event: content_block_start"#, ""),
        (r#"data: {garbage content_block_start tool_use"#, ""),
        ("", ""),
    ];
    for (line, want) in cases {
        let got = parse_tool_call_name(line.as_bytes());
        assert_eq!(
            got, *want,
            "parseToolCallName({:?})={:?}, want {:?}",
            line, got, want
        );
    }
}

/// `TestParseToolEmptySignals` (main_test.go:838-893).
#[test]
fn test_parse_tool_empty_signals() {
    // start: index and start's own input must both be captured (a complete server_tool_use block directly concludes non-empty)
    let (ts, ok) = parse_tool_call_start_go(
        br#"data: {"type":"content_block_start","index":3,"content_block":{"type":"server_tool_use","id":"s1","name":"web_search","input":{"query":"q"}}}"#,
    );
    assert!(
        ok && ts.index == 3 && ts.name == "web_search" && !is_empty_args_json_bytes(&ts.input),
        "parseToolCallStart 非空 input={:?} ok={}",
        ts,
        ok
    );
    // delta: only input_json_delta counts, text_delta doesn't
    let (idx, partial, ok) = parse_tool_args_delta_go(
        br#"data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"a\":"}}"#,
    );
    assert!(
        ok && idx == 2 && partial == r#"{"a":"#,
        "parseToolArgsDelta=({},{:?},{})",
        idx,
        partial,
        ok
    );
    let (_, _, ok) = parse_tool_args_delta_go(
        br#"data: {"type":"content_block_delta","index":2,"delta":{"type":"text_delta","text":"x"}}"#,
    );
    assert!(!ok, "text_delta 不应认作参数 delta");
    // stop: only the index is needed
    let (idx, ok) = parse_tool_block_stop_go(br#"data: {"type":"content_block_stop","index":2}"#);
    assert!(ok && idx == 2, "parseToolBlockStop=({},{})", idx, ok);
    // Responses done: terminal empty-args state of the three item kinds
    let done_cases: &[(&str, &str, bool, bool)] = &[
        (
            r#"data: {"type":"response.output_item.done","item":{"id":"f1","type":"function_call","name":"Read","arguments":"{\"file_path\":\"/a\"}"}}"#,
            "f1",
            false,
            true,
        ),
        (
            r#"data: {"type":"response.output_item.done","item":{"id":"f2","type":"function_call","name":"Ls","arguments":"{}"}}"#,
            "f2",
            true,
            true,
        ),
        (
            r#"data: {"type":"response.output_item.done","item":{"id":"f3","type":"function_call","name":"Ls","arguments":""}}"#,
            "f3",
            true,
            true,
        ),
        (
            r#"data: {"type":"response.output_item.done","item":{"id":"c1","type":"custom_tool_call","name":"apply_patch","input":"*** Patch"}}"#,
            "c1",
            false,
            true,
        ),
        (
            r#"data: {"type":"response.output_item.done","item":{"id":"w1","type":"web_search_call","action":{"type":"search","query":"q","sources":[{"url":"https://a.cn"}]}}}"#,
            "w1",
            false,
            true,
        ),
        (
            r#"data: {"type":"response.output_item.done","item":{"id":"w2","type":"web_search_call","action":{"type":"search"}}}"#,
            "w2",
            true,
            true,
        ),
        (
            r#"data: {"type":"response.output_item.done","item":{"id":"m1","type":"message"}}"#,
            "",
            false,
            false,
        ),
        (
            r#"data: {"type":"response.output_item.added","item":{"id":"f1","type":"function_call","name":"Read"}}"#,
            "",
            false,
            false,
        ),
    ];
    for (line, id, empty, ok) in done_cases {
        let (got_id, got_empty, got_ok) = parse_responses_tool_done_go(line.as_bytes());
        assert!(
            got_id == *id && got_empty == *empty && got_ok == *ok,
            "parseResponsesToolDone({:?})=({:?},{},{}), want ({:?},{},{})",
            line,
            got_id,
            got_empty,
            got_ok,
            id,
            empty,
            ok
        );
    }
    // isEmptyArgsJSON boundaries
    for s in ["", "{}", " { } ", "null", "\n\t"] {
        assert!(is_empty_args_json(s), "isEmptyArgsJSON({:?}) 应为 true", s);
    }
    for s in [r#"{"a":1}"#, r#""{}""#, r#"["x"]"#] {
        assert!(
            !is_empty_args_json(s),
            "isEmptyArgsJSON({:?}) 应为 false",
            s
        );
    }
}

/// `TestToolCallsTag` (main_test.go:919-938).
#[test]
fn test_tool_calls_tag() {
    let f = Flight::new(0, SystemTime::now());
    assert_eq!(
        f.tool_calls_tag(),
        "",
        "无工具调用 want 空串, got {:?}",
        f.tool_calls_tag()
    );
    f.note_tool_call(""); // Empty names ignored
    f.note_tool_call("Bash");
    f.note_tool_call("Read");
    f.note_tool_call("Bash");
    f.note_tool_call("Bash");
    let got = f.tool_calls_tag();
    assert_eq!(
        got, "[Bash*3][Read*1]",
        "toolCallsTag={:?}, want {:?}",
        got, "[Bash*3][Read*1]"
    );
    f.note_tool_call_empty("Read"); // Single call with empty args → *0
    f.note_tool_call_empty("Bash"); // Multiple calls show the raw *N; empty-args marks don't affect it
    f.note_tool_call_empty("Nobody"); // Uncounted tools: ignored
    let got = f.tool_calls_tag();
    assert_eq!(
        got, "[Bash*3][Read*0]",
        "toolCallsTag={:?}, want {:?}",
        got, "[Bash*3][Read*0]"
    );
}

/// `TestReplaceModelValue` (main_test.go:1675-1698).
#[test]
fn test_replace_model_value() {
    let out = p429_proxy::replace_model_value(br#"{"model":"a","x":1}"#, "bb");
    let got = p429_proxy::extract_model(&out);
    assert_eq!(got, "bb", "model got {:?} want bb", got);
    if let Err(e) = serde_json::from_slice::<Value>(&out) {
        panic!(
            "改写后非合法 JSON: {} (out={})",
            e,
            String::from_utf8_lossy(&out)
        );
    }
    let out2 = p429_proxy::replace_model_value(br#"{"messages":[]}"#, "x");
    assert_eq!(
        String::from_utf8_lossy(&out2),
        r#"{"messages":[]}"#,
        "无 model 字段应原样返回，got {}",
        String::from_utf8_lossy(&out2)
    );
    // Top level only: a nested model earlier in history keeps its exact bytes.
    let nested = r#"{"messages":[{"input":{"model":"gpt-Sol"}}],"model":"grok"}"#;
    let out3 = p429_proxy::replace_model_value(nested.as_bytes(), "kimi-for-coding");
    let want3 = r#"{"messages":[{"input":{"model":"gpt-Sol"}}],"model":"kimi-for-coding"}"#;
    assert_eq!(
        String::from_utf8_lossy(&out3),
        want3,
        "只应改顶层 model，got {}",
        String::from_utf8_lossy(&out3)
    );
}

/// `TestRewriteResponseModel` (main_test.go:1699-1762), with all 6 Go `t.Run` subtests.
#[test]
fn test_rewrite_response_model() {
    struct Case {
        name: &'static str,
        line: &'static str,
        orig: &'static str,
        want: &'static str,
        want_model: &'static str,
        modified: bool,
    }
    let cases = [
        Case {
            name: "chat分块顶层model",
            line: r#"data: {"id":"c1","object":"chat.completion.chunk","model":"kimi-for-coding","choices":[]}"#,
            orig: "gpt-Sol",
            want: r#"data: {"id":"c1","object":"chat.completion.chunk","model":"gpt-Sol","choices":[]}"#,
            want_model: "kimi-for-coding",
            modified: true,
        },
        Case {
            name: "anthropic message_start 嵌套model",
            line: r#"data: {"type":"message_start","message":{"id":"m1","type":"message","role":"assistant","model":"deepseek-flash","content":[],"usage":{"input_tokens":5}}}"#,
            orig: "gpt-Sol",
            want: r#"data: {"type":"message_start","message":{"id":"m1","type":"message","role":"assistant","model":"gpt-Sol","content":[],"usage":{"input_tokens":5}}}"#,
            want_model: "deepseek-flash",
            modified: true,
        },
        Case {
            name: "responses response.created 嵌套model",
            line: r#"data: {"type":"response.created","response":{"id":"resp_1","object":"response","status":"in_progress","model":"grok-4.6","output":[]},"sequence_number":1}"#,
            orig: "gpt-Sol",
            want: r#"data: {"type":"response.created","response":{"id":"resp_1","object":"response","status":"in_progress","model":"gpt-Sol","output":[]},"sequence_number":1}"#,
            want_model: "grok-4.6",
            modified: true,
        },
        Case {
            // A "model" echoed inside streamed tool-argument text is not a protocol field: not recognized, not rewritten (the old first-substring scan corrupted it).
            name: "响应内容中的model原样",
            line: r#"data: {"type":"response.function_call_arguments.delta","item_id":"item_1","output_index":0,"delta":"{\"description\":\"x\",\"model\":\"gpt-Sol\"}"}"#,
            orig: "mapped-model",
            want: r#"data: {"type":"response.function_call_arguments.delta","item_id":"item_1","output_index":0,"delta":"{\"description\":\"x\",\"model\":\"gpt-Sol\"}"}"#,
            want_model: "",
            modified: false,
        },
        Case {
            name: "已等于原模型",
            line: r#"data: {"model":"gpt-Sol"}"#,
            orig: "gpt-Sol",
            want: r#"data: {"model":"gpt-Sol"}"#,
            want_model: "",
            modified: false,
        },
        Case {
            name: "非data行原样",
            line: "event: message_start",
            orig: "gpt-Sol",
            want: "event: message_start",
            want_model: "",
            modified: false,
        },
    ];
    for tc in cases {
        let (got, m, modified) = p429_proxy::rewrite_response_model(tc.line.as_bytes(), tc.orig);
        let got_str = String::from_utf8_lossy(&got);
        assert!(
            got_str == tc.want && m == tc.want_model && modified == tc.modified,
            "{}: got ({}, {:?}, {}), want ({}, {:?}, {})",
            tc.name,
            got_str,
            m,
            modified,
            tc.want,
            tc.want_model,
            tc.modified
        );
    }
}

/// `TestRouteHandler` (main_test.go:1763-1831).
#[tokio::test]
async fn test_route_handler() {
    let route_mock = spawn_sync_upstream(|_req| MockResp::sse(SSE_START_DONE)).await;
    let default_mock = spawn_sync_upstream(|_req| MockResp::sse(SSE_START_DONE)).await;

    let cfg = Config {
        upstream: default_mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: route_mock.base_url.clone(),
            api: "sk-route-xxx".to_string(),
            model: "deepseek-V4-pro".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let _resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;

    assert_eq!(
        default_mock.hit_count(),
        0,
        "不应命中默认上游（应被路由到目标）"
    );
    let reqs = route_mock.requests_snapshot();
    assert!(!reqs.is_empty(), "应命中路由目标上游");
    let ureq = &reqs[0];
    let model = p429_proxy::extract_model(&ureq.body);
    assert_eq!(
        model, "deepseek-V4-pro",
        "目标上游收到的 model = {:?}, want deepseek-V4-pro",
        model
    );
    let auth = ureq.header("authorization");
    assert_eq!(
        auth, "Bearer sk-route-xxx",
        "目标上游 Authorization = {:?}, want Bearer sk-route-xxx",
        auth
    );
}

/// `TestReservedRoutePattern` (main_test.go:1832-1908).
#[tokio::test]
async fn test_reserved_route_pattern() {
    let srv_fb = spawn_sync_upstream(|_req| MockResp::sse(SSE_START_DONE)).await;
    let srv_fr = spawn_sync_upstream(|_req| MockResp::sse(SSE_START_DONE)).await;
    let srv_wild = spawn_sync_upstream(|_req| MockResp::sse(SSE_START_DONE)).await;
    let srv_all = spawn_sync_upstream(|_req| MockResp::sse(SSE_START_DONE)).await;

    let cfg = Config {
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![
            RouteRule {
                pattern: "Fallback".to_string(),
                url: srv_fb.base_url.clone(),
                ..Default::default()
            },
            RouteRule {
                pattern: "fast_route".to_string(),
                url: srv_fr.base_url.clone(),
                ..Default::default()
            },
            RouteRule {
                pattern: "Fall*".to_string(),
                url: srv_wild.base_url.clone(),
                ..Default::default()
            },
            RouteRule {
                pattern: "*".to_string(),
                url: srv_all.base_url.clone(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let mocks: [(&str, &RunningMockServer); 4] = [
        ("fb", &srv_fb),
        ("fr", &srv_fr),
        ("wild", &srv_wild),
        ("all", &srv_all),
    ];
    // (model, [fb, fr, wild, all])
    let cases: [(&str, [bool; 4]); 3] = [
        // The reserved-name route is skipped; the Fall* wildcard catches it
        ("Fallback", [false, false, true, false]),
        // The reserved-name route is ineffective (the request has no speed field, so the fast branch doesn't trigger); the * catch-all catches it
        ("fast_route", [false, false, false, true]),
        // Reserved-name patterns don't act as wildcards; the * catch-all catches it
        ("claude-x", [false, false, false, true]),
    ];
    for (model, want) in cases {
        for (_, m) in mocks.iter() {
            m.clear();
        }
        let body =
            format!(r#"{{"model":"{model}","messages":[{{"role":"user","content":"hi"}}]}}"#);
        let resp = post_json_to_server(&srv, "/v1/messages", &body).await;
        assert_eq!(
            resp.status, 200,
            "model={} code={}, want 200",
            model, resp.status
        );
        let hits: Vec<(&str, bool)> = mocks
            .iter()
            .map(|(name, m)| (*name, m.hit_count() > 0))
            .collect();
        for (i, (name, got)) in hits.iter().enumerate() {
            assert_eq!(
                *got, want[i],
                "model={} {} 命中={}, want {}（全量 hit={:?}）",
                model, name, got, want[i], hits
            );
        }
    }
}

/// `TestSearchFallbackRoute` (main_test.go:2824-2893).
#[tokio::test]
async fn test_search_fallback_route() {
    let sf_body = "data: {\"type\":\"message_start\",\"message\":{\"model\":\"ds-search-1\",\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n";
    let sf_mock = spawn_sync_upstream(move |_req| MockResp::sse(sf_body)).await;
    let route_mock = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;

    let cfg = Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: route_mock.base_url.clone(),
            api: "sk-route-xxx".to_string(),
            model: "ark-opus".to_string(),
            no_search: true,
            ..Default::default()
        }],
        search_fallback: Some(SearchRoute {
            url: sf_mock.base_url.clone(),
            api: "sk-sf-xxx".to_string(),
            model: "deepseek-search".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let _resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","tools":[{"type":"web_search_20250305","name":"web_search","max_uses":5}],"messages":[{"role":"user","content":"搜一下"}]}"#,
    )
    .await;

    assert_eq!(
        route_mock.hit_count(),
        0,
        "不应命中原 no_search 路由上游（应改走搜索兜底）"
    );
    let reqs = sf_mock.requests_snapshot();
    assert!(!reqs.is_empty(), "应命中搜索兜底上游");
    let ureq = &reqs[0];
    let model = p429_proxy::extract_model(&ureq.body);
    assert_eq!(
        model, "deepseek-search",
        "兜底上游收到的 model = {:?}, want deepseek-search",
        model
    );
    let auth = ureq.header("authorization");
    assert_eq!(
        auth, "Bearer sk-sf-xxx",
        "兜底上游 Authorization = {:?}, want Bearer sk-sf-xxx",
        auth
    );
}

/// `TestSearchFallbackNoSearch` (main_test.go:2894-2958).
#[tokio::test]
async fn test_search_fallback_no_search() {
    let route_mock = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;
    let sf_mock = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;

    let cfg = Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: route_mock.base_url.clone(),
            api: "sk-route-xxx".to_string(),
            model: "ark-opus".to_string(),
            no_search: true,
            ..Default::default()
        }],
        search_fallback: Some(SearchRoute {
            url: sf_mock.base_url.clone(),
            api: "sk-sf-xxx".to_string(),
            model: "deepseek-search".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let _resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;

    assert_eq!(sf_mock.hit_count(), 0, "不应命中搜索兜底（请求无搜索工具）");
    let reqs = route_mock.requests_snapshot();
    assert!(!reqs.is_empty(), "应命中原 route 上游");
    let model = p429_proxy::extract_model(&reqs[0].body);
    assert_eq!(
        model, "ark-opus",
        "原 route 上游收到的 model = {:?}, want ark-opus",
        model
    );
}

/// `TestSearchFallbackNotNoSearch` (main_test.go:2959-3018).
#[tokio::test]
async fn test_search_fallback_not_no_search() {
    let route_mock = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;
    let sf_mock = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;

    let cfg = Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: route_mock.base_url.clone(),
            api: "sk-route-xxx".to_string(),
            model: "ark-opus".to_string(),
            no_search: false,
            ..Default::default()
        }],
        search_fallback: Some(SearchRoute {
            url: sf_mock.base_url.clone(),
            api: "sk-sf-xxx".to_string(),
            model: "deepseek-search".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let _resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"搜一下"}]}"#,
    )
    .await;

    assert_eq!(
        sf_mock.hit_count(),
        0,
        "不应命中搜索兜底（目标模型非 no_search）"
    );
    assert!(
        !route_mock.requests_snapshot().is_empty(),
        "应命中原 route 上游"
    );
}

/// `TestSearchFallbackWithImage` (main_test.go:3092-3165).
#[tokio::test]
async fn test_search_fallback_with_image() {
    let mf_mock = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;
    let sf_mock = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;
    let route_mock = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;

    let cfg = Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: route_mock.base_url.clone(),
            api: "sk-route-xxx".to_string(),
            model: "ark-opus".to_string(),
            text_only: true,
            no_search: true,
            ..Default::default()
        }],
        search_fallback: Some(SearchRoute {
            url: sf_mock.base_url.clone(),
            api: "sk-sf-xxx".to_string(),
            model: "deepseek-search".to_string(),
            ..Default::default()
        }),
        // NoSearch defaults to false; search supported
        multimodal_fallback: Some(MultimodalRoute {
            url: mf_mock.base_url.clone(),
            api: "sk-mf-xxx".to_string(),
            model: "kimi-vl".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    // Carries both an image and a search tool
    let _resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":[{"type":"text","text":"搜图里的"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}"#,
    )
    .await;

    assert!(
        sf_mock.hit_count() > 0,
        "应命中 search_fallback（带图搜索一律走 sf）"
    );
    assert_eq!(route_mock.hit_count(), 0, "不应命中原 route 上游");
    assert_eq!(
        mf_mock.hit_count(),
        0,
        "不应命中 multimodal_fallback（搜索请求不走 mf）"
    );
}

/// `TestSearchFallbackWithImageSfSupports` (main_test.go:3166-3231).
#[tokio::test]
async fn test_search_fallback_with_image_sf_supports() {
    let sf_mock = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;
    let mf_mock = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;

    let cfg = Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: "http://no-route.example.com".to_string(),
            api: "sk-route-xxx".to_string(),
            model: "ark-opus".to_string(),
            text_only: true,
            no_search: true,
            ..Default::default()
        }],
        search_fallback: Some(SearchRoute {
            url: sf_mock.base_url.clone(),
            api: "sk-sf-xxx".to_string(),
            model: "kimi-vl".to_string(),
            ..Default::default()
        }),
        multimodal_fallback: Some(MultimodalRoute {
            url: mf_mock.base_url.clone(),
            api: "sk-mf-xxx".to_string(),
            model: "kimi-vl".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let _resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}"#,
    )
    .await;

    assert_eq!(
        mf_mock.hit_count(),
        0,
        "不应命中 multimodal_fallback（search_fallback 两个能力都满足，应优先）"
    );
    let reqs = sf_mock.requests_snapshot();
    assert!(!reqs.is_empty(), "应命中 search_fallback");
    let model = p429_proxy::extract_model(&reqs[0].body);
    assert_eq!(
        model, "kimi-vl",
        "search_fallback 收到的 model = {:?}, want kimi-vl",
        model
    );
}

/// `TestSearchFallbackNotConfigured` (main_test.go:3232-3279).
#[tokio::test]
async fn test_search_fallback_not_configured() {
    let route_mock = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;

    let cfg = Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: route_mock.base_url.clone(),
            api: "sk-route-xxx".to_string(),
            model: "ark-opus".to_string(),
            no_search: true,
            ..Default::default()
        }],
        // Neither SearchFallback nor MultimodalFallback configured
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let _resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"搜一下"}]}"#,
    )
    .await;

    assert!(
        !route_mock.requests_snapshot().is_empty(),
        "未配兜底时应降级走原 route 上游"
    );
}

/// `TestRetryPingKeepalive` (main_test.go:3280-3335).
#[tokio::test]
async fn test_retry_ping_keepalive() {
    const NATIVE_SSE: &str = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-up\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"你好\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    let count = Arc::new(AtomicUsize::new(0));
    let count_in = count.clone();
    let mock = spawn_custom_upstream(move |_req: MockReq| {
        let n = count_in.fetch_add(1, Ordering::SeqCst) + 1;
        async move {
            if n < 3 {
                MockResp::status(429)
            } else {
                MockResp::json(
                    200,
                    r#"{"id":"msg_ok","type":"message","role":"assistant","model":"claude-up","content":[{"type":"text","text":"ok after retry"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":2}}"#,
                )
            }
        }
    })
    .await;

    let cfg = Config {
        upstream: mock.base_url.clone(),
        retry_status_codes: vec![429, 500, 502, 503, 504],
        max_retries: 5,
        base_delay_s: 0.1,
        max_delay_s: 0.3,
        total_budget_s: 10.0,
        ping_interval_s: 0.03,
        recent_sample_window: 5,
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg.clone());
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;

    assert_eq!(resp.status, 200, "状态码 = {}, want 200", resp.status);
    assert!(
        resp.header("content-type").contains("application/json"),
        "非流式重试成功响应必须 application/json, got {:?}",
        resp.header("content-type")
    );
    let s = resp.text();
    assert!(
        !s.lines()
            .any(|l| l.starts_with("event:") || l.starts_with("data:"))
            && !s.contains("event: ping")
            && !s.contains("event: error"),
        "非流式请求不得收到任何 SSE 帧/保活帧, got: {:?}",
        s
    );
    let v: serde_json::Value = serde_json::from_str(&s).expect("非流式响应必须是合法 JSON");
    assert_eq!(
        v["type"], "message",
        "非流式重试成功应为完整 message JSON: {s}"
    );
    assert_eq!(
        v["content"][0]["text"], "ok after retry",
        "重试成功应返回真实非流式响应内容: {s}"
    );
    assert_eq!(
        v["stop_reason"], "end_turn",
        "保留上游真实 stop_reason: {s}"
    );

    // Stream clients keep SSE ping keepalive during retry backoff.
    let scount = Arc::new(AtomicUsize::new(0));
    let scount_in = scount.clone();
    let smock = spawn_custom_upstream(move |_req: MockReq| {
        let n = scount_in.fetch_add(1, Ordering::SeqCst) + 1;
        async move {
            if n < 3 {
                MockResp::status(429)
            } else {
                MockResp::sse(NATIVE_SSE)
            }
        }
    })
    .await;
    let mut scfg = cfg.clone();
    scfg.upstream = smock.base_url.clone();
    let srig = ProxyRig::new_with_cfg(scfg);
    let ssrv = serve_handler(&srig.app).await;
    let sresp = post_json_to_server(
        &ssrv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(sresp.status, 200);
    assert!(
        sresp.text().contains("event: ping"),
        "流式请求重试期间应发 SSE ping 保活, got: {:?}",
        sresp.text()
    );
}

/// `TestRetryBackoffCancellable` (main_test.go:3336-3381).
#[tokio::test]
async fn test_retry_backoff_cancellable() {
    let mock = spawn_sync_upstream(|_req| MockResp::status(429)).await;

    let cfg = Config {
        upstream: mock.base_url.clone(),
        retry_status_codes: vec![429, 500, 502, 503, 504],
        max_retries: 50,
        base_delay_s: 10.0, // Long backoff, to ensure it doesn't end via that
        max_delay_s: 20.0,
        total_budget_s: 120.0,
        ping_interval_s: 1.0,
        recent_sample_window: 5,
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let client = http_client();
    let start = Instant::now();
    let fut = client
        .post(&srv.endpoint("/v1/messages"))
        .header("Content-Type", "application/json")
        .body(r#"{"model":"x","messages":[{"role":"user","content":"hi"}]}"#)
        .send();
    tokio::pin!(fut);
    // Mirrors Go: the client cancels its request after 200ms; it must not wait out the 10s backoff.
    let resp = tokio::select! {
        r = &mut fut => Some(r),
        _ = tokio::time::sleep(Duration::from_millis(200)) => None,
    };
    let elapsed = start.elapsed();
    drop(resp);
    // After the client cancels, sleepWithPing should immediately detect ctx.Done and return; it must not sleep the full 10s backoff.
    assert!(
        elapsed <= Duration::from_secs(2),
        "客户端取消后代理耗时 {:?}，应快速停止(<2s)",
        elapsed
    );
}

/// Maps historical Go ID `TestRetryExhaustedSSEError` (main_test.go:3382-3427); Rust name states
/// both halves explicitly: non-stream half gets real HTTP 429 JSON (no SSE); only the `stream:true`
/// half gets SSE keepalive and an in-band `event: error` preserving `rate_limit_error`.
#[tokio::test]
async fn test_retry_exhausted_nonstream_json_and_stream_sse_error() {
    let mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            429,
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
        )
    })
    .await;

    let cfg = Config {
        upstream: mock.base_url.clone(),
        retry_status_codes: vec![429, 500, 502, 503, 504],
        max_retries: 1,
        base_delay_s: 0.05,
        max_delay_s: 0.1,
        total_budget_s: 10.0,
        ping_interval_s: 0.02,
        recent_sample_window: 5,
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg.clone());
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"x","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;

    assert_eq!(
        resp.status,
        429,
        "非流式重试用尽必须透传上游真实状态码 429, got {} body {:?}",
        resp.status,
        resp.text()
    );
    let s = resp.text();
    assert!(
        !s.contains("event: error")
            && !s.contains("event: ping")
            && !s.contains("overloaded_error"),
        "非流式用尽不得发送 SSE error 或保活帧, got: {:?}",
        s
    );
    assert!(
        s.contains("rate_limit_error") && s.contains("slow down"),
        "非流式用尽应透传上游原始错误 JSON, got: {:?}",
        s
    );

    let smock = spawn_sync_upstream(|_req| {
        MockResp::json(
            429,
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
        )
    })
    .await;
    let mut scfg = cfg;
    scfg.upstream = smock.base_url.clone();
    let srig = ProxyRig::new_with_cfg(scfg);
    let ssrv = serve_handler(&srig.app).await;
    let sresp = post_json_to_server(
        &ssrv,
        "/v1/messages",
        r#"{"model":"x","stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(sresp.status, 200, "流式保活头已发，状态保持 200");
    let st = sresp.text();
    assert!(
        st.contains("event: ping") && st.contains("event: error"),
        "流式保活后用尽应发 SSE error 事件, got: {:?}",
        st
    );
    assert!(
        st.contains("rate_limit_error") && !st.contains("overloaded_error"),
        "流式 SSE error 应保留上游真实错误类型 rate_limit_error, got: {:?}",
        st
    );
}

/// `TestWriteSSEErrorGaveUp` (main_test.go:3428-3452).
#[test]
fn test_write_sse_error_gave_up() {
    let f = Flight::new(0, SystemTime::now());
    let mut out = Vec::new();
    writeSSEError(&mut out, "upstream status 429", Some(&f));
    assert!(f.with_inner(|i| i.gave_up), "writeSSEError 未置 gaveUp");
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("rate_limit_error")
            && !s.contains("overloaded_error")
            && s.contains("upstream status 429"),
        "429 兜底错误事件必须保持 rate_limit_error 而非 overloaded_error: {:?}",
        s
    );

    let f5 = Flight::new(0, SystemTime::now());
    let mut out5 = Vec::new();
    writeSSEError(&mut out5, "upstream status 503", Some(&f5));
    let s5 = String::from_utf8_lossy(&out5);
    assert!(
        s5.contains("overloaded_error"),
        "仅 5xx/无类型兜底默认 overloaded_error: {:?}",
        s5
    );

    let f2 = Flight::new(0, SystemTime::now());
    f2.set_translated(TRANSLATED_RESPONSES_RAW);
    let mut out2 = Vec::new();
    writeSSEError(&mut out2, "x", Some(&f2));
    assert!(f2.with_inner(|i| i.gave_up), "responses-raw 未置 gaveUp");
    let s2 = String::from_utf8_lossy(&out2);
    assert!(
        s2.contains("response.failed"),
        "responses-raw 兜底事件形态不对: {:?}",
        s2
    );
}
