//! Ports of the assigned `internal/proxy/main_test.go` tests (part 1 slice).

use crate::support::*;
use crate::{bytes_contains, wait_finished_count};
use p429_proxy::{
    detect_classifier, extract_model, extract_think_mode, is_legacy_title_refresh_request,
    last_user_message_text, maybe_rewrite_classifier, remove_speed_field, restore_title_tools,
};

fn parse_obj(t: &[u8]) -> Value {
    Value::Object(parse_body(t))
}

// ---------------------------------------------------------------------------
// TestAddModelUsage (main_test.go:258-287)
// ---------------------------------------------------------------------------

#[test]
fn test_add_model_usage() {
    let rig = ProxyRig::new();
    let stats = &rig.app.recorder.stats;
    stats.with_inner_mut(|s| s.model_stats.clear());
    stats.add_model_usage("deepseek-v4", 100, 200, 20, 50);
    stats.add_model_usage("kimi", 10, 500, 0, 5);
    stats.add_model_usage("deepseek-v4", 50, 100, 10, 30);
    // Empty model name / all-zero should be ignored
    stats.add_model_usage("", 1, 2, 3, 4);
    stats.add_model_usage("zero", 0, 0, 0, 0);
    let got = stats.snapshot_model_stats();
    assert_eq!(got.len(), 2, "want 2 models, got {}: {got:?}", got.len());
    // Descending by total: deepseek-v4=150+300+30+80=560, kimi=10+500+0+5=515
    assert_eq!(
        got[0].model, "deepseek-v4",
        "first should be deepseek-v4 (total 560), got {}",
        got[0].model
    );
    let ds = &got[0];
    assert_eq!(ds.input, 150, "deepseek-v4 input");
    assert_eq!(ds.cache_read, 300, "deepseek-v4 cache_read");
    assert_eq!(ds.cache_creation, 30, "deepseek-v4 cache_creation");
    assert_eq!(ds.output, 80, "deepseek-v4 output");
    // Cleanup
    stats.with_inner_mut(|s| s.model_stats.clear());
}

// ---------------------------------------------------------------------------
// TestCacheHitRate (main_test.go:288-305)
// ---------------------------------------------------------------------------

#[test]
fn test_cache_hit_rate() {
    // (cr, in, cc, want)
    let cases: &[(i64, i64, i64, &str)] = &[
        (50, 40, 10, "50.0%"),     // 50/(40+50+10)=50%
        (5, 10, 3, "27.8%"),       // 5/18≈27.78%
        (0, 0, 0, "-"),            // No usage data
        (0, 0, 7, "0.0%"),         // Writes without any hits
        (9000, 45814, 0, "16.4%"), // Kimi field-measured magnitude: 9000/54814
    ];
    for &(cr, input, cc, want) in cases {
        let got = cache_hit_rate(cr, input, cc);
        assert_eq!(
            got, want,
            "cacheHitRate({cr},{input},{cc})={got:?} want {want:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// TestHandlerLatencySampling (main_test.go:389-439)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_handler_latency_sampling() {
    // Mock upstream: returns a complete SSE stream (message_start -> message_delta -> message_stop).
    // The sleeps simulate real first-byte latency and streaming duration.
    let up = spawn_custom_upstream(|_req| async move {
        tokio::time::sleep(Duration::from_millis(15)).await;
        MockResp {
            status: 200,
            headers: vec![("Content-Type".into(), "text/event-stream".into())],
            body: Vec::new(),
            chunks: vec![
                (
                    b"data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_lat\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up\",\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\n".to_vec(),
                    Duration::ZERO,
                ),
                (
                    b"data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n".to_vec(),
                    Duration::ZERO,
                ),
                (
                    b"data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n".to_vec(),
                    Duration::from_millis(10),
                ),
                (
                    b"data: {\"type\":\"content_block_stop\",\"index\":0}\n\n".to_vec(),
                    Duration::ZERO,
                ),
                (
                    b"data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":50}}\n\n".to_vec(),
                    Duration::from_millis(25),
                ),
                (b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec(), Duration::ZERO),
                (b"data: [DONE]\n\n".to_vec(), Duration::ZERO),
            ],
            close_early: false,
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        ..Default::default()
    });
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let resp = http_post_json(
        &srv.endpoint("/v1/messages"),
        r#"{"model":"x","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        resp.status,
        200,
        "status={}, body={}",
        resp.status,
        String::from_utf8_lossy(&resp.body)
    );
    assert!(
        resp.header("content-type").contains("application/json"),
        "non-stream client must get JSON ct"
    );
    let v: Value = serde_json::from_slice(&resp.body).expect("complete message JSON");
    assert_eq!(
        v["type"], "message",
        "non-stream body must be message JSON: {v}"
    );

    let (avg_fb, tps) = rig.app.recorder.stats.recent_latency();
    assert!(avg_fb > 0.0, "avgFB={avg_fb} want >0（应采样到首字延迟）");
    assert!(tps > 0.0, "tps={tps} want >0（应采样到 token/s）");
}

// ---------------------------------------------------------------------------
// TestCountTokensFlightTag (main_test.go:440-494)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_count_tokens_flight_tag() {
    // Mock upstream: the real count_tokens response shape — a single top-level input_tokens field.
    let up = spawn_sync_upstream(|_req| {
        MockResp::new(200, br#"{"input_tokens":42}"#.to_vec())
            .with_header("Content-Type", "application/json")
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });

    let srv = serve_handler(&rig.app).await;
    let resp = http_client_call(
        "POST",
        &srv.endpoint("/v1/messages/count_tokens"),
        &[("Content-Type", "application/json")],
        br#"{"model":"x","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        resp.status,
        200,
        "状态码 = {}（应为 200），响应: {}",
        resp.status,
        resp.text()
    );
    assert_eq!(
        resp.text(),
        r#"{"input_tokens":42}"#,
        "响应体 = {:?}（应原样透传上游）",
        resp.text()
    );

    // The handler defer archives before response EOF; the finished list here must contain this stream.
    let ok = wait_until(Duration::from_secs(3), || async {
        !rig.app.recorder.finished.snapshot().is_empty()
    })
    .await;
    assert!(ok, "完成流列表为空（handler defer 应已归档本流）");
    let rows = rig.app.recorder.finished.snapshot();
    let ff = rows.last().unwrap();
    assert!(
        ff.count_tokens,
        "完成流缺 countTokens 标记（网页将无法区分探针与空响应）"
    );
    let content = String::from_utf8_lossy(&ff.content).into_owned();
    assert!(
        content.contains(r#""input_tokens":42"#),
        "完成流内容 = {content:?}（应含 tee 下来的上游原文）"
    );

    // Stats immunity: input/output must both stay 0 (parseSSEStats needs data: prefixes,
    // parseNonStreamUsage needs a top-level usage key; the count_tokens response has neither).
    let (in_tok, out_tok) = rig
        .app
        .recorder
        .stats
        .with_inner(|s| (s.input_tokens, s.output_tokens));
    assert!(
        in_tok == 0 && out_tok == 0,
        "count_tokens 响应污染了统计: input={in_tok} output={out_tok}（应均为 0）"
    );
}

// ---------------------------------------------------------------------------
// TestAddFinishedTotalMs (main_test.go:495-513)
// ---------------------------------------------------------------------------

#[test]
fn test_add_finished_total_ms() {
    let rig = ProxyRig::new();
    let id = rig.app.recorder.flights.next_id();
    let start = SystemTime::now() - Duration::from_millis(123);
    let f = Flight::new(id, start);
    rig.app.recorder.add_finished(&f);
    let rows = rig.app.recorder.finished.snapshot();
    let ff = rows.last().expect("finished row");
    assert_eq!(ff.id, f.id, "归档末位 id={}, want {}", ff.id, f.id);
    assert!(
        ff.total_ms >= 123,
        "totalMs={}, want ≥123（应为 flight 建立到归档的耗时）",
        ff.total_ms
    );
    assert!(
        ff.ended >= f.start,
        "ended={:?} 不应早于 start={:?}",
        ff.ended,
        f.start
    );
}

// ---------------------------------------------------------------------------
// TestAddFinishedAttempts (main_test.go:514-526)
// ---------------------------------------------------------------------------

#[test]
fn test_add_finished_attempts() {
    let rig = ProxyRig::new();
    let id = rig.app.recorder.flights.next_id();
    let f = Flight::new(id, SystemTime::now());
    f.attempt.store(3, Ordering::SeqCst);
    rig.app.recorder.add_finished(&f);
    let rows = rig.app.recorder.finished.snapshot();
    let ff = rows.last().expect("finished row");
    assert_eq!(
        ff.attempts, 3,
        "attempts={}, want 3（重试 2 次）",
        ff.attempts
    );
}

// ---------------------------------------------------------------------------
// TestFlightAttemptMs (main_test.go:527-538)
// ---------------------------------------------------------------------------

#[test]
fn test_flight_attempt_ms() {
    let f = Flight::default();
    assert_eq!(
        f.attempt_ms(),
        -1,
        "attemptStart=0 应返回 -1（退避中），got {}",
        f.attempt_ms()
    );
    let t = unix_nanos_now() - 1500 * 1_000_000;
    f.attempt_start.store(t, Ordering::SeqCst);
    let got = f.attempt_ms();
    assert!(
        (1400..=5000).contains(&got),
        "attemptMs 应约 1500ms，got {got}"
    );
}

// ---------------------------------------------------------------------------
// TestClearStatsFinished (main_test.go:552-565)
// ---------------------------------------------------------------------------

#[test]
fn test_clear_stats_finished() {
    let rig = ProxyRig::new();
    rig.app
        .recorder
        .finished
        .append_row_for_test(FinishedFlight {
            id: 999999,
            ..Default::default()
        });
    clear_stats_with_cfg(
        &rig.app,
        &Config {
            recent_sample_window: 5,
            ..Default::default()
        },
    );
    let n = rig.app.recorder.finished.snapshot().len();
    assert_eq!(n, 0, "clearStats 后 finished 剩 {n} 条, want 0");
}

// ---------------------------------------------------------------------------
// TestClearStatsUpstreamBytes (main_test.go:566-579)
// ---------------------------------------------------------------------------

#[test]
fn test_clear_stats_upstream_bytes() {
    let rig = ProxyRig::new();
    rig.app.recorder.stats.bytes_up.store(123, Ordering::SeqCst);
    rig.app
        .recorder
        .stats
        .bytes_down
        .store(456, Ordering::SeqCst);
    clear_stats_with_cfg(
        &rig.app,
        &Config {
            recent_sample_window: 5,
            ..Default::default()
        },
    );
    let up = rig.app.recorder.stats.bytes_up.load(Ordering::SeqCst);
    let down = rig.app.recorder.stats.bytes_down.load(Ordering::SeqCst);
    assert_eq!(up, 0, "clearStats 后 bytesUp={up}, want 0");
    assert_eq!(down, 0, "clearStats 后 bytesDown={down}, want 0");
}

// ---------------------------------------------------------------------------
// TestClearStatsHeat (main_test.go:716-728)
// ---------------------------------------------------------------------------

#[test]
fn test_clear_stats_heat() {
    let rig = ProxyRig::new();
    rig.app.recorder.heat.reset_for_test();
    let now = unix_secs_now();
    rig.app.recorder.heat.add(now, 2, 10, 20, 5, 5);
    clear_stats_with_cfg(
        &rig.app,
        &Config {
            recent_sample_window: 5,
            ..Default::default()
        },
    );
    let got = rig.app.recorder.heat.at(now);
    assert_eq!(got, [0i64; 5], "clearStats 后热图槽={got:?}, want 全零");
}

// ---------------------------------------------------------------------------
// TestForwardDeliveredOnMessageStop (main_test.go:774-814)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_forward_delivered_on_message_stop() {
    let rig = ProxyRig::new();
    let sse_full = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let headers = HeaderMap::new();

    let f = rig.app.recorder.new_flight();
    let mut reader = StreamLineReader::from_bytes(sse_full.as_bytes().to_vec());
    let mut sink = BufferSink::new();
    forward_to_sink(
        &mut reader,
        &[],
        200,
        &headers,
        &f,
        &rig.app.recorder.stats,
        ForwardOpts::default(),
        &mut sink,
    )
    .await;
    assert!(
        f.delivered.load(Ordering::SeqCst),
        "含 message_stop 的完整流应标记 delivered"
    );

    // Stream breaks midway (non-EOF error read): not marked (the wrap-up defer re-marks such streams as 499).
    let f2 = rig.app.recorder.new_flight();
    let stream: ByteStream = Box::pin(futures::stream::iter(vec![
        Ok(Bytes::from_static(
            b"event: message_start\ndata: {\"type\":\"message_start\"}\n\n",
        )),
        Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "unexpected EOF",
        )),
    ]));
    let mut reader2 = StreamLineReader::new(stream);
    let mut sink2 = BufferSink::new();
    forward_to_sink(
        &mut reader2,
        &[],
        200,
        &headers,
        &f2,
        &rig.app.recorder.stats,
        ForwardOpts::default(),
        &mut sink2,
    )
    .await;
    assert!(
        !f2.delivered.load(Ordering::SeqCst),
        "上游流中途出错不应标记 delivered"
    );
}

// ---------------------------------------------------------------------------
// TestForwardToolCallCount (main_test.go:894-918)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_forward_tool_call_count() {
    let rig = ProxyRig::new();
    let sse = concat!(
        r#"data: {"type":"message_start","message":{"usage":{"output_tokens":1}}}"#,
        "\n\n",
        r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t1","name":"Read","input":{}}}"#,
        "\n\n",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":\"/a\"}"}}"#,
        "\n\n",
        r#"data: {"type":"content_block_stop","index":0}"#,
        "\n\n",
        r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t2","name":"Edit","input":{}}}"#,
        "\n\n",
        r#"data: {"type":"content_block_stop","index":1}"#,
        "\n\n",
        r#"data: {"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"t3","name":"Edit","input":{}}}"#,
        "\n\n",
        r#"data: {"type":"content_block_stop","index":2}"#,
        "\n\n",
        r#"data: {"type":"content_block_start","index":3,"content_block":{"type":"server_tool_use","id":"s1","name":"web_search","input":{}}}"#,
        "\n\n",
        r#"data: {"type":"message_stop"}"#,
        "\n\n"
    );
    let f = rig.app.recorder.new_flight();
    let headers = HeaderMap::new();
    let mut reader = StreamLineReader::from_bytes(sse.as_bytes().to_vec());
    let mut sink = BufferSink::new();
    forward_to_sink(
        &mut reader,
        &[],
        200,
        &headers,
        &f,
        &rig.app.recorder.stats,
        ForwardOpts::default(),
        &mut sink,
    )
    .await;
    // Read single with args→*1; Edit twice with empty args still shows the raw count *2; web_search single empty-args→*0
    // (index 3 has no content_block_stop: at stream wrap-up, unclosed calls are judged empty from received content).
    assert_eq!(f.tool_calls_tag(), "[Read*1][Edit*2][web_search*0]");
}

// ---------------------------------------------------------------------------
// TestDetectClassifierSource (main_test.go:1044-1072)
// ---------------------------------------------------------------------------

#[test]
fn test_detect_classifier_source() {
    let cases: &[(&str, &str, ClassifierSource)] = &[
        (
            "cc string system",
            r#"{"system":"You are a security monitor. Check this.","messages":[]}"#,
            ClassifierCC,
        ),
        (
            "cc array system",
            r#"{"system":[{"type":"text","text":"You are a security monitor."}],"messages":[]}"#,
            ClassifierCC,
        ),
        (
            "codex guardian",
            r#"{"system":"You are judging one planned coding-agent action.\nAssess the exact action.","messages":[]}"#,
            ClassifierCodex,
        ),
        (
            "codex guardian array",
            r#"{"system":[{"type":"text","text":"You are judging one planned coding-agent action."}],"messages":[]}"#,
            ClassifierCodex,
        ),
        (
            "codex async reviewer",
            r#"{"system":"You are acting as a first-step asynchronous security reviewer. Your decisions are non-blocking.","messages":[]}"#,
            ClassifierCodex,
        ),
        (
            "grok auto mode",
            r#"{"system":"You review a command that a coding agent wants to run on its user's machine. Decide whether it can run now.","messages":[]}"#,
            ClassifierGrok,
        ),
        (
            "grok auto mode array",
            r#"{"system":[{"type":"text","text":"You review a command that a coding agent wants to run on its user's machine."}],"messages":[]}"#,
            ClassifierGrok,
        ),
        (
            "prefix not at start",
            r#"{"system":"Note: You are a security monitor.","messages":[]}"#,
            ClassifierNone,
        ),
        (
            "ordinary system",
            r#"{"system":"You are a helpful assistant.","messages":[]}"#,
            ClassifierNone,
        ),
        ("no system field", r#"{"messages":[]}"#, ClassifierNone),
    ];
    for &(name, body, want) in cases {
        let got = detect_classifier(body.as_bytes());
        assert_eq!(got, want, "{name}: detectClassifier={got:?}, want {want:?}");
    }
}

// ---------------------------------------------------------------------------
// TestClassifierHitCounting (main_test.go:1163-1241)
// ---------------------------------------------------------------------------

const CC_CLS_BODY: &str = r#"{"model":"x","system":"You are a security monitor.","thinking":{"type":"enabled"},"max_tokens":100,"messages":[{"role":"user","content":"hi"}]}"#;
const CODEX_CLS_BODY: &str = r#"{"model":"x","system":"You are judging one planned coding-agent action.","thinking":{"type":"adaptive"},"max_tokens":100,"messages":[{"role":"user","content":"hi"}]}"#;
const CODEX_ASYNC_CLS_BODY: &str = r#"{"model":"x","system":"You are acting as a first-step asynchronous security reviewer.","thinking":{"type":"adaptive"},"max_tokens":100,"messages":[{"role":"user","content":"hi"}]}"#;
const GROK_CLS_BODY: &str = r#"{"model":"x","system":"You review a command that a coding agent wants to run on its user's machine.","thinking":{"type":"adaptive"},"max_tokens":100,"messages":[{"role":"user","content":"hi"}]}"#;

fn classifier_counters(stats: &LiveStats) -> [i64; 8] {
    [
        stats.classifier_hits.load(Ordering::SeqCst),
        stats.classifier_rewrites.load(Ordering::SeqCst),
        stats.classifier_hits_cc.load(Ordering::SeqCst),
        stats.classifier_rewrites_cc.load(Ordering::SeqCst),
        stats.classifier_hits_codex.load(Ordering::SeqCst),
        stats.classifier_rewrites_codex.load(Ordering::SeqCst),
        stats.classifier_hits_grok.load(Ordering::SeqCst),
        stats.classifier_rewrites_grok.load(Ordering::SeqCst),
    ]
}

async fn post_all_classifier_bodies(srv: &RunningServer) {
    for body in [
        CC_CLS_BODY,
        CODEX_CLS_BODY,
        CODEX_ASYNC_CLS_BODY,
        GROK_CLS_BODY,
    ] {
        let _ = post_json_to_server(srv, "/v1/messages", body).await;
    }
}

#[tokio::test]
async fn test_classifier_hit_counting() {
    let up = spawn_sync_upstream(|_req| {
        MockResp::new(
            200,
            br#"{"id":"m1","usage":{"input_tokens":10,"output_tokens":1}}"#.to_vec(),
        )
        .with_header("Content-Type", "application/json")
    })
    .await;

    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let srv = serve_handler(&rig.app).await;
    let stats = &rig.app.recorder.stats;

    // No classifier route: hits tally per source, no rewrites.
    rig.store_config(Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    post_all_classifier_bodies(&srv).await;
    let got = classifier_counters(stats);
    assert_eq!(
        got,
        [4, 0, 1, 0, 2, 0, 1, 0],
        "no rewrite policy: counters (hits,rewrites,hitsCC,rewritesCC,hitsCodex,rewritesCodex,hitsGrok,rewritesGrok)={got:?}, want [4, 0, 1, 0, 2, 0, 1, 0]"
    );

    // "off": every source gets thinking disabled (the adaptive shapes included).
    rig.store_config(Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        classifier_route: Some(ClassifierRoute {
            url: up.base_url.clone(),
            classifier_thinking: "off".into(),
            ..Default::default()
        }),
        ..Default::default()
    });
    post_all_classifier_bodies(&srv).await;
    let got = classifier_counters(stats);
    assert_eq!(
        got,
        [8, 4, 2, 1, 4, 2, 2, 1],
        "off rewrites every source: counters={got:?}, want [8, 4, 2, 1, 4, 2, 2, 1]"
    );

    // "low": every source is off-normalized and its rewrite is counted (small max_tokens never blocks the low upgrade).
    rig.store_config(Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        classifier_route: Some(ClassifierRoute {
            url: up.base_url.clone(),
            classifier_thinking: "low".into(),
            ..Default::default()
        }),
        ..Default::default()
    });
    post_all_classifier_bodies(&srv).await;
    let got = classifier_counters(stats);
    assert_eq!(
        got,
        [12, 8, 3, 2, 6, 4, 3, 2],
        "low off-normalizes every source: counters={got:?}, want [12, 8, 3, 2, 6, 4, 3, 2]"
    );

    // Non-classifier request: no counter rises.
    let _ = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"x","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    let got = classifier_counters(stats);
    assert_eq!(
        got,
        [12, 8, 3, 2, 6, 4, 3, 2],
        "ordinary request: counters={got:?}, want [12, 8, 3, 2, 6, 4, 3, 2]"
    );
}

// ---------------------------------------------------------------------------
// TestExtractModel (main_test.go:1242-1269)
// ---------------------------------------------------------------------------

#[test]
fn test_extract_model() {
    let cases: &[(&str, &str, &str)] = &[
        ("正常", r#"{"model":"glm-5.2","messages":[]}"#, "glm-5.2"),
        (
            "带空格",
            r#"{ "model" : "claude-sonnet-5", "max_tokens": 100 }"#,
            "claude-sonnet-5",
        ),
        (
            "model在后",
            r#"{"max_tokens":100,"model":"deepseek-v3"}"#,
            "deepseek-v3",
        ),
        ("无model字段", r#"{"messages":[]}"#, ""),
        ("model非字符串", r#"{"model":123}"#, ""),
        (
            "转义引号不提前终止",
            r#"{"model":"a\"b","messages":[]}"#,
            r#"a\"b"#,
        ),
        // A nested model (an agent config echoed inside tool_use input) ahead of the top-level model must not hijack routing, the log, or the rewrite.
        (
            "历史中的model不劫持",
            r#"{"max_tokens":1,"messages":[{"role":"assistant","content":[{"type":"tool_use","input":{"description":"x","model":"gpt-Sol"}}]}],"model":"grok","stream":true}"#,
            "grok",
        ),
        (
            "仅嵌套model",
            r#"{"messages":[{"input":{"model":"gpt-Sol"}}]}"#,
            "",
        ),
    ];
    for &(name, body, want) in cases {
        let got = extract_model(body.as_bytes());
        assert_eq!(got, want, "{name}: extractModel got {got:?}, want {want:?}");
    }
}

// ---------------------------------------------------------------------------
// TestExtractThinkMode (main_test.go:1270-1297)
// ---------------------------------------------------------------------------

#[test]
fn test_extract_think_mode() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "关思考",
            r#"{"model":"m","thinking":{"type":"disabled"}}"#,
            "off",
        ),
        (
            "开带预算",
            r#"{"model":"m","thinking":{"type":"enabled","budget_tokens":2048}}"#,
            "on 2048",
        ),
        ("开无预算", r#"{"thinking":{"type":"enabled"}}"#, "on"),
        (
            "adaptive 无 effort",
            r#"{"thinking":{"type":"adaptive"}}"#,
            "adaptive",
        ),
        (
            "adaptive 带 effort 只显档位",
            r#"{"thinking":{"type":"adaptive"},"output_config":{"effort":"high"}}"#,
            "high",
        ),
        (
            "仅 output_config 只显档位",
            r#"{"output_config":{"effort":"low"}}"#,
            "low",
        ),
        (
            "未知 type 原样",
            r#"{"thinking":{"type":"future_mode"}}"#,
            "future_mode",
        ),
        ("无思考字段", r#"{"model":"m","messages":[]}"#, ""),
        ("thinking 非对象", r#"{"thinking":true}"#, ""),
        ("非 JSON", "not json", ""),
    ];
    for &(name, body, want) in cases {
        let got = extract_think_mode(body.as_bytes());
        assert_eq!(
            got, want,
            "{name}: extractThinkMode got {got:?}, want {want:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// TestForwardNoStopBadge (main_test.go:1453-1486)
// ---------------------------------------------------------------------------

async fn forward_direct(
    rig: &ProxyRig,
    body: &str,
    content_type: Option<&str>,
    cancelled: bool,
) -> std::sync::Arc<Flight> {
    let f = rig.app.recorder.new_flight();
    let mut headers = HeaderMap::new();
    if let Some(ct) = content_type {
        headers.insert(
            "content-type",
            HeaderValue::from_str(ct).expect("content-type"),
        );
    }
    let mut reader = StreamLineReader::from_bytes(body.as_bytes().to_vec());
    let mut sink = BufferSink::new();
    let opts = ForwardOpts {
        headers_sent: false,
        downstream_tapped: false,
        request_cancelled: cancelled,
    };
    forward_to_sink(
        &mut reader,
        &[],
        200,
        &headers,
        &f,
        &rig.app.recorder.stats,
        opts,
        &mut sink,
    )
    .await;
    f
}

#[tokio::test]
async fn test_forward_no_stop_badge() {
    let rig = ProxyRig::new();
    let sse_head = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n"
    );
    let sse_stop = "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

    let f = forward_direct(&rig, sse_head, Some("text/event-stream"), false).await;
    assert!(
        f.with_inner(|i| i.no_stop),
        "200 SSE 流结束但没收到 message_stop 应置 noStop"
    );

    let f = forward_direct(
        &rig,
        &format!("{sse_head}{sse_stop}"),
        Some("text/event-stream"),
        false,
    )
    .await;
    assert!(
        !f.with_inner(|i| i.no_stop),
        "含 message_stop 的完整流不应置 noStop"
    );

    let f = forward_direct(
        &rig,
        r#"{"usage":{"input_tokens":1,"output_tokens":2}}"#,
        Some("application/json"),
        false,
    )
    .await;
    assert!(
        !f.with_inner(|i| i.no_stop),
        "非 SSE JSON 响应没有 message_stop 概念，不应置 noStop"
    );

    let f = forward_direct(&rig, sse_head, Some("text/event-stream"), true).await;
    assert!(
        !f.with_inner(|i| i.no_stop),
        "下游取消导致的断流（499 场景）不应置 noStop"
    );
}

// ---------------------------------------------------------------------------
// TestClassifierRouteHit (main_test.go:1967-2054)
// ---------------------------------------------------------------------------

const ROUTE_MOCK_SSE: &str = "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n";

#[tokio::test]
async fn test_classifier_route_hit() {
    let clf_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;
    // Model route target (must not be hit: classifier route takes priority)
    let model_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;
    let default_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;

    let cfg = Config {
        upstream: default_up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        classifier_route: Some(ClassifierRoute {
            url: clf_up.base_url.clone(),
            api: "sk-clf-xxx".into(),
            model: "deepseek-v4-flash".into(),
            ..Default::default()
        }),
        routes: vec![RouteRule {
            pattern: "claude-opus*".into(),
            url: model_up.base_url.clone(),
            api: "sk-model-xxx".into(),
            model: "glm-5.2".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    // Classifier request: system prefix matches; the original model is claude-opus-4-8 (would have hit the model route, but classifier route takes priority)
    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","system":"You are a security monitor. Check this.","messages":[]}"#,
    )
    .await;
    let _ = resp.body;

    assert_eq!(default_up.hit_count(), 0, "不应命中默认上游");
    assert_eq!(
        model_up.hit_count(),
        0,
        "不应命中 model 路由目标（分类器路由应优先）"
    );
    assert_eq!(clf_up.hit_count(), 1, "应命中分类器路由目标");
    let reqs = clf_up.requests_snapshot();
    let req = &reqs[0];
    let got_model = extract_model(&req.body);
    assert_eq!(
        got_model, "deepseek-v4-flash",
        "分类器目标收到的 model = {got_model:?}, want deepseek-v4-flash"
    );
    assert_eq!(
        req.header("authorization"),
        "Bearer sk-clf-xxx",
        "分类器目标 Authorization = {:?}, want Bearer sk-clf-xxx",
        req.header("authorization")
    );
}

// ---------------------------------------------------------------------------
// TestClassifierRouteFallback (main_test.go:2055-2119)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_classifier_route_fallback() {
    let model_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;
    let default_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;

    let cfg = Config {
        upstream: default_up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        // ClassifierRoute deliberately unset: classifier requests should fall back to model routing
        routes: vec![RouteRule {
            pattern: "claude-opus*".into(),
            url: model_up.base_url.clone(),
            api: "sk-model-xxx".into(),
            model: "glm-5.2".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","system":"You are a security monitor. Check this.","messages":[]}"#,
    )
    .await;
    let _ = resp.body;

    assert_eq!(
        default_up.hit_count(),
        0,
        "不应命中默认上游（未配 classifier_route 应按 model 路由）"
    );
    assert_eq!(
        model_up.hit_count(),
        1,
        "应命中 model 路由目标（未配 classifier_route 时回退）"
    );
    let reqs = model_up.requests_snapshot();
    let got_model = extract_model(&reqs[0].body);
    assert_eq!(
        got_model, "glm-5.2",
        "model 路由目标 model = {got_model:?}, want glm-5.2"
    );
}

// ---------------------------------------------------------------------------
// TestClassifierRouteNotClassifier (main_test.go:2120-2200)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_classifier_route_not_classifier() {
    let clf_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;
    let model_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;
    let default_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;

    let cfg = Config {
        upstream: default_up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        classifier_route: Some(ClassifierRoute {
            url: clf_up.base_url.clone(),
            api: "sk-clf-xxx".into(),
            model: "deepseek-v4-flash".into(),
            ..Default::default()
        }),
        routes: vec![RouteRule {
            pattern: "claude-opus*".into(),
            url: model_up.base_url.clone(),
            api: "sk-model-xxx".into(),
            model: "glm-5.2".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    // Ordinary request: system lacks the classifier prefix; should follow model routing, not trigger the classifier route
    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","system":"You are a helpful assistant.","messages":[]}"#,
    )
    .await;
    let _ = resp.body;

    assert_eq!(
        clf_up.hit_count(),
        0,
        "不应命中分类器路由目标（非分类器请求）"
    );
    assert_eq!(
        default_up.hit_count(),
        0,
        "不应命中默认上游（应按 model 路由）"
    );
    assert_eq!(model_up.hit_count(), 1, "应命中 model 路由目标");
    let reqs = model_up.requests_snapshot();
    let got_model = extract_model(&reqs[0].body);
    assert_eq!(
        got_model, "glm-5.2",
        "model 路由目标 model = {got_model:?}, want glm-5.2"
    );
}

// ---------------------------------------------------------------------------
// TestFastRouteHit (main_test.go:2201-2301)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_fast_route_hit() {
    let fast_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;
    let model_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;
    let default_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;

    let cfg = Config {
        upstream: default_up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        fast_route: Some(FastRoute {
            url: fast_up.base_url.clone(),
            api: "sk-fast-xxx".into(),
            model: "deepseek-v4-pro".into(),
            ..Default::default()
        }),
        routes: vec![RouteRule {
            pattern: "claude-opus*".into(),
            url: model_up.base_url.clone(),
            api: "sk-model-xxx".into(),
            model: "glm-5.2".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let req_body = r#"{"model":"claude-opus-4-8","speed":"fast","max_tokens":100,"stream":true,"messages":[]}"#;
    let resp = post_json_to_server(&srv, "/v1/messages", req_body).await;

    assert_eq!(default_up.hit_count(), 0, "不应命中默认上游");
    assert_eq!(
        model_up.hit_count(),
        0,
        "不应命中 model 路由目标（fast 路由应优先）"
    );
    assert_eq!(fast_up.hit_count(), 1, "应命中 fast 路由目标");
    let reqs = fast_up.requests_snapshot();
    let req = &reqs[0];
    let got_model = extract_model(&req.body);
    assert_eq!(
        got_model, "deepseek-v4-pro",
        "fast 目标收到的 model = {got_model:?}, want deepseek-v4-pro"
    );
    assert_eq!(
        req.header("authorization"),
        "Bearer sk-fast-xxx",
        "fast 目标 Authorization = {:?}, want Bearer sk-fast-xxx",
        req.header("authorization")
    );
    assert!(
        !bytes_contains(&req.body, br#""speed":"fast""#),
        "上游收到的 body 不应含 speed 字段，got: {}",
        String::from_utf8_lossy(&req.body)
    );
    assert_eq!(
        req.header("anthropic-beta"),
        "",
        "上游不应收到 Anthropic-Beta 头，got: {:?}",
        req.header("anthropic-beta")
    );
    assert_eq!(
        resp.header("anthropic-fast-output-tokens-remaining"),
        "999999",
        "响应头 anthropic-fast-output-tokens-remaining = {:?}, want 999999",
        resp.header("anthropic-fast-output-tokens-remaining")
    );
    assert_eq!(
        resp.header("anthropic-fast-input-tokens-remaining"),
        "999999",
        "响应头 anthropic-fast-input-tokens-remaining = {:?}, want 999999",
        resp.header("anthropic-fast-input-tokens-remaining")
    );
}

// ---------------------------------------------------------------------------
// TestFastRouteNotConfigured (main_test.go:2302-2359)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_fast_route_not_configured() {
    let model_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;

    let cfg = Config {
        upstream: "http://no-default-should-not-hit.example.com".into(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".into(),
            url: model_up.base_url.clone(),
            api: "sk-model-xxx".into(),
            model: "glm-5.2".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","speed":"fast","messages":[]}"#,
    )
    .await;
    let _ = &resp.body;

    assert_eq!(
        model_up.hit_count(),
        1,
        "应走 model 路由（未配 fast_route 时回退）"
    );
    let reqs = model_up.requests_snapshot();
    let req = &reqs[0];
    let got_model = extract_model(&req.body);
    assert_eq!(
        got_model, "glm-5.2",
        "model 路由目标 model = {got_model:?}, want glm-5.2"
    );
    assert!(
        bytes_contains(&req.body, br#""speed":"fast""#),
        "未配 fast_route 时 speed 字段应原样透传，got: {}",
        String::from_utf8_lossy(&req.body)
    );
    assert_eq!(
        resp.header("anthropic-fast-output-tokens-remaining"),
        "",
        "未命中 fast_route 时不应注入伪造的 fast 响应头"
    );
}

// ---------------------------------------------------------------------------
// TestFastRouteClassifierPriority (main_test.go:2360-2417)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_fast_route_classifier_priority() {
    let clf_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;
    let fast_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;

    let cfg = Config {
        upstream: "http://no-default-should-not-hit.example.com".into(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        classifier_route: Some(ClassifierRoute {
            url: clf_up.base_url.clone(),
            api: "sk-clf-xxx".into(),
            model: "deepseek-v4-flash".into(),
            ..Default::default()
        }),
        fast_route: Some(FastRoute {
            url: fast_up.base_url.clone(),
            api: "sk-fast-xxx".into(),
            model: "deepseek-v4-pro".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-opus-4-8","speed":"fast","system":"You are a security monitor. Check this.","messages":[]}"#,
    )
    .await;
    let _ = &resp.body;

    assert_eq!(
        clf_up.hit_count(),
        1,
        "应命中分类器路由（分类器优先于 fast）"
    );
    assert_eq!(fast_up.hit_count(), 0, "不应命中 fast 路由（分类器应优先）");
    assert_eq!(
        resp.header("anthropic-fast-output-tokens-remaining"),
        "",
        "未命中 fast_route 的请求不应收到伪造的 fast 限流头"
    );
    assert_eq!(
        resp.header("anthropic-fast-input-tokens-remaining"),
        "",
        "未命中 fast_route 的请求不应收到伪造的 fast 限流头"
    );
}

// ---------------------------------------------------------------------------
// TestFastRouteHeaderOnly (main_test.go:2418-2476)
// ---------------------------------------------------------------------------
// TestFastRouteHeaderOnly (main_test.go:2418-2476)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_fast_route_header_only() {
    let fast_up = spawn_sync_upstream(|_req| MockResp::sse(ROUTE_MOCK_SSE)).await;
    let model_up = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;

    let cfg = Config {
        upstream: "http://no-default-should-not-hit.example.com".into(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        fast_route: Some(FastRoute {
            url: fast_up.base_url.clone(),
            api: "sk-fast-xxx".into(),
            model: "deepseek-v4-pro".into(),
            ..Default::default()
        }),
        routes: vec![RouteRule {
            pattern: "claude-sonnet*".into(),
            url: model_up.base_url.clone(),
            api: "sk-model-xxx".into(),
            model: "glm-5.2".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    // The body has no "speed":"fast"; the Anthropic-Beta request header alone must not trigger the fast route
    let resp = http_client_call(
        "POST",
        &srv.endpoint("/v1/messages"),
        &[
            ("Content-Type", "application/json"),
            ("Anthropic-Beta", "fast-mode-2026-02-01"),
        ],
        br#"{"model":"claude-sonnet-5","messages":[]}"#,
    )
    .await;
    let _ = resp.body;

    assert_eq!(
        fast_up.hit_count(),
        0,
        "不应命中 fast 路由（仅靠 header 不应触发）"
    );
    assert_eq!(model_up.hit_count(), 1, "应按 model 路由回退");
}

// ---------------------------------------------------------------------------
// TestFastRouteBodyWhitespace (main_test.go:2477-2536)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_fast_route_body_whitespace() {
    let fast_up = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;

    let cfg = Config {
        upstream: "http://no-default-should-not-hit.example.com".into(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        fast_route: Some(FastRoute {
            url: fast_up.base_url.clone(),
            api: "sk-fast-xxx".into(),
            model: "deepseek-v4-pro".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    // speed field with whitespace and not in first position
    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-sonnet-5", "speed": "fast", "messages":[]}"#,
    )
    .await;
    let _ = resp.body;

    assert_eq!(fast_up.hit_count(), 1, "应命中 fast 路由目标");
    let reqs = fast_up.requests_snapshot();
    let req = &reqs[0];
    let got_model = extract_model(&req.body);
    assert_eq!(
        got_model, "deepseek-v4-pro",
        "fast 目标收到的 model = {got_model:?}, want deepseek-v4-pro"
    );
    assert!(
        !bytes_contains(&req.body, b"speed"),
        "上游 body 不应含 speed 字段，got: {}",
        String::from_utf8_lossy(&req.body)
    );
}

// ---------------------------------------------------------------------------
// TestEnhanceSearchRoute (main_test.go:3019-3091)
// ---------------------------------------------------------------------------

const ENHANCE_SEARCH_SSE: &str = concat!(
    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"deepseek-V4-pro\"}}\n\n",
    "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"srvtoolu_enh\",\"name\":\"web_search\"}}\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Result 1: summary\"}}\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n",
    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
);

#[tokio::test]
async fn test_enhance_search_route() {
    let route_up = spawn_sync_upstream(|_req| MockResp::sse(ENHANCE_SEARCH_SSE)).await;

    let cfg = Config {
        upstream: "http://no-default.example.com".into(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-haiku*".into(),
            url: route_up.base_url.clone(),
            api: "sk-route-xxx".into(),
            model: "deepseek-V4-pro".into(),
            enhance_search: Some(EnhanceSearchConfig {
                summary_level: "mid".into(),
                ..Default::default()
            }),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    rig.app.recorder.stats.reset_sample_cap(5);

    let srv = serve_handler(&rig.app).await;
    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"claude-haiku-4-5","stream":true,"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"Perform a web search for the query: 广州天气"}]}"#,
    )
    .await;

    let bodies = route_up.bodies();
    assert_eq!(
        bodies.len(),
        1,
        "单请求模式应只打 1 次上游，实际 {} 次",
        bodies.len()
    );
    let sb = String::from_utf8_lossy(&bodies[0]).into_owned();
    assert!(
        sb.contains(r#"Perform a web search for the query: 广州天气\n\nCurrent date and time is"#),
        "摘要指令应注入到标记所在字符串内，实际请求体: {sb}"
    );
    assert!(
        sb.contains("medium-detail plaintext summary"),
        "enhance_search 的 mid 档指令未注入"
    );
    let s = resp.text();
    assert!(
        s.contains("server_tool_use"),
        "响应缺 server_tool_use 块（上游 SSE 应原样透传）"
    );
    assert!(
        s.contains("Result 1: summary"),
        "响应缺上游摘要文本（上游 SSE 应原样透传）"
    );
}

// ---------------------------------------------------------------------------
// TestClassifierThinkingPerSource (main_test.go:3453-3507)
// ---------------------------------------------------------------------------

#[test]
fn test_classifier_thinking_per_source() {
    let cc_adaptive = br#"{"system":"You are a security monitor.","thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[]}"#;
    let codex_adaptive = br#"{"system":"You are judging one planned coding-agent action.","thinking":{"type":"adaptive"},"messages":[]}"#;

    // "cc override off wins over shared low"
    {
        let stats = LiveStats::default();
        let cfg = Config {
            classifier_route: Some(ClassifierRoute {
                classifier_thinking: "low".into(),
                classifier_thinking_cc: "off".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (out, _) = maybe_rewrite_classifier(Some(&cfg), &stats, cc_adaptive);
        let p = parse_obj(&out);
        assert_eq!(
            p["thinking"]["type"], "disabled",
            "cc override off should disable thinking, got {}",
            p["thinking"]
        );
        let (out, _) = maybe_rewrite_classifier(Some(&cfg), &stats, codex_adaptive);
        let p = parse_obj(&out);
        // Shared "low" fallback: the off phase runs here; the low upgrade happens post-routing in the handler.
        assert_eq!(
            p["thinking"]["type"], "disabled",
            "codex falls back to shared low: thinking={} want disabled (off phase)",
            p["thinking"]
        );
        assert_eq!(
            stats.classifier_rewrites_cc.load(Ordering::SeqCst),
            1,
            "rewrites CC"
        );
        assert_eq!(
            stats.classifier_rewrites_codex.load(Ordering::SeqCst),
            1,
            "rewrites Codex"
        );
    }

    // "codex-only policy leaves cc untouched"
    {
        let stats = LiveStats::default();
        let cfg = Config {
            classifier_route: Some(ClassifierRoute {
                classifier_thinking_codex: "low".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (out, _) = maybe_rewrite_classifier(Some(&cfg), &stats, cc_adaptive);
        assert_eq!(
            out, cc_adaptive,
            "cc has no effective policy (shared unset, cc override unset): should pass through untouched"
        );
        let (out, _) = maybe_rewrite_classifier(Some(&cfg), &stats, codex_adaptive);
        let p = parse_obj(&out);
        assert_eq!(
            p["thinking"]["type"], "disabled",
            "codex override low: thinking={} want disabled (off phase)",
            p["thinking"]
        );
        assert_eq!(
            p["reasoning_effort"], "none",
            "codex override low: reasoning_effort={} want none (appended)",
            p["reasoning_effort"]
        );
    }

    // "empty override falls back to shared, not to empty"
    {
        let stats = LiveStats::default();
        let cfg = Config {
            classifier_route: Some(ClassifierRoute {
                classifier_thinking: "off".into(),
                classifier_thinking_codex: "low".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (out, _) = maybe_rewrite_classifier(Some(&cfg), &stats, cc_adaptive);
        let p = parse_obj(&out);
        assert_eq!(
            p["thinking"]["type"], "disabled",
            "cc falls back to shared off: thinking={} want disabled",
            p["thinking"]
        );
    }
}

// ---------------------------------------------------------------------------
// TestClassifierLowOffThenUpgrade (main_test.go:3508-3656)
// ---------------------------------------------------------------------------

const CLASSIFIER_LOW_THINK_SSE: &str = concat!(
    "event: message_start\n",
    r#"data: {"type":"message_start","message":{"id":"m1","model":"x","usage":{"input_tokens":10,"output_tokens":1}}}"#,
    "\n\n",
    "event: content_block_start\n",
    r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"hmm"}}"#,
    "\n\n",
    "event: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"..."}}"#,
    "\n\n",
    "event: content_block_stop\n",
    r#"data: {"type":"content_block_stop","index":0}"#,
    "\n\n",
    "event: content_block_start\n",
    r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
    "\n\n",
    "event: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"OK"}}"#,
    "\n\n",
    "event: content_block_stop\n",
    r#"data: {"type":"content_block_stop","index":1}"#,
    "\n\n",
    "event: message_delta\n",
    r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}"#,
    "\n\n",
    "event: message_stop\n",
    r#"data: {"type":"message_stop"}"#,
    "\n\n"
);

/// Go `run` closure inside TestClassifierLowOffThenUpgrade: returns (upstream JSON, client body, classifierRewrites).
async fn run_classifier_low_case(body: &str) -> (Value, Vec<u8>, i64) {
    let up = spawn_sync_upstream(|_req| MockResp::sse(CLASSIFIER_LOW_THINK_SSE)).await;
    let cfg = Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        classifier_route: Some(ClassifierRoute {
            url: up.base_url.clone(),
            classifier_thinking: "low".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    reset_stats(&rig.app);
    let srv = serve_handler(&rig.app).await;
    let out = post_json_to_server(&srv, "/v1/messages", body).await;
    let up_body = up
        .bodies()
        .into_iter()
        .next()
        .expect("upstream body recorded");
    let up_json: Value = serde_json::from_slice(&up_body)
        .unwrap_or_else(|e| panic!("upstream body is not JSON: {e}"));
    let rewrites = rig
        .app
        .recorder
        .stats
        .classifier_rewrites
        .load(Ordering::SeqCst);
    (up_json, out.body, rewrites)
}

#[tokio::test]
async fn test_classifier_low_off_then_upgrade() {
    let assert_stripped_nonstream_json = |label: &str, body: &[u8]| {
        let v: Value = serde_json::from_slice(body).unwrap_or_else(|e| {
            panic!(
                "{label}: expected non-stream JSON message, got {e}: {}",
                String::from_utf8_lossy(body)
            )
        });
        assert_eq!(v["type"], "message", "{label}: not a message object: {v}");
        let content = v["content"].as_array().expect("content array");
        assert!(
            content.iter().all(|b| b["type"] != "thinking"),
            "{label}: thinking block leaked: {v}"
        );
        assert!(
            content
                .iter()
                .any(|b| b["type"] == "text" && !b["text"].as_str().unwrap_or("").is_empty()),
            "{label}: missing non-empty text block: {v}"
        );
    };

    // "adaptive model: upgraded to adaptive low and stripped"
    let (up, resp_body, _) = run_classifier_low_case(
        r#"{"model":"claude-fable-5","system":"You are a security monitor.","thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"max_tokens":4096,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        up["thinking"]["type"], "adaptive",
        "upstream thinking type={} want adaptive",
        up["thinking"]
    );
    assert_eq!(
        up["output_config"]["effort"], "low",
        "upstream output_config={} want effort low",
        up["output_config"]
    );
    assert_eq!(
        up["reasoning_effort"], "low",
        "upstream reasoning_effort={} want low",
        up["reasoning_effort"]
    );
    assert!(
        !bytes_contains(&resp_body, b"thinking_delta"),
        "response should be stripped of thinking blocks, got: {}",
        String::from_utf8_lossy(&resp_body)
    );
    assert_stripped_nonstream_json("adaptive low", &resp_body);

    // "budget model: upgraded to enabled max_tokens-1 and stripped"
    let (up, resp_body, _) = run_classifier_low_case(
        r#"{"model":"x","system":"You are a security monitor.","thinking":{"type":"enabled","budget_tokens":8192},"max_tokens":4096,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        up["thinking"]["type"], "enabled",
        "upstream thinking={} want enabled/131071",
        up["thinking"]
    );
    assert_eq!(
        p429_jsonutil::to_int64(&up["thinking"]["budget_tokens"]),
        131071,
        "upstream thinking={} want enabled/131071",
        up["thinking"]
    );
    assert!(
        !bytes_contains(&resp_body, b"thinking_delta"),
        "response should be stripped of thinking blocks, got: {}",
        String::from_utf8_lossy(&resp_body)
    );

    // "tiny ceiling: still upgraded (uncapped low budget), max_tokens lifted upstream to 131072"
    let (up, resp_body_tiny, _) = run_classifier_low_case(
        r#"{"model":"x","system":"You are a security monitor.","thinking":{"type":"enabled","budget_tokens":8192},"max_tokens":1000,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        up["thinking"]["type"], "enabled",
        "upstream thinking={} want enabled (1000 ceiling no longer abandons upgrade)",
        up["thinking"]
    );
    assert_eq!(
        p429_jsonutil::to_int64(&up["thinking"]["budget_tokens"]),
        131071,
        "upstream budget_tokens want 131071 (not halved by tiny ceiling): {}",
        up["thinking"]
    );
    assert_eq!(
        p429_jsonutil::to_int64(&up["max_tokens"]),
        131072,
        "upstream max_tokens={} want 131072 (lifted upstream-side)",
        up["max_tokens"]
    );
    assert_eq!(
        up["reasoning_effort"], "low",
        "upgraded low rewrite sets reasoning_effort=low, got {}",
        up["reasoning_effort"]
    );
    assert!(
        !bytes_contains(&resp_body_tiny, b"thinking_delta")
            && !bytes_contains(&resp_body_tiny, b"\"type\":\"thinking\""),
        "upgraded tiny-ceiling response must still strip thinking from the client"
    );

    // "already thinking-off: off phase passes through, upgrade counts the one real rewrite"
    let (up, resp_body, rewrites) = run_classifier_low_case(
        r#"{"model":"x","system":"You are a security monitor.","thinking":{"type":"disabled"},"max_tokens":4096,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        up["thinking"]["type"], "enabled",
        "upstream thinking={} want enabled/2048",
        up["thinking"]
    );
    assert_eq!(
        p429_jsonutil::to_int64(&up["thinking"]["budget_tokens"]),
        131071,
        "upstream thinking={} want enabled/131071",
        up["thinking"]
    );
    assert_eq!(
        p429_jsonutil::to_int64(&up["max_tokens"]),
        131072,
        "upstream max_tokens={} want 131072 (lifted upstream-side on off->low)",
        up["max_tokens"]
    );
    assert_eq!(
        up["reasoning_effort"], "low",
        "upstream reasoning_effort={} want low (set by the upgrade, not the skipped off phase)",
        up["reasoning_effort"]
    );
    assert!(
        !bytes_contains(&resp_body, b"thinking_delta"),
        "upgraded response must be stripped, got: {}",
        String::from_utf8_lossy(&resp_body)
    );
    assert_eq!(
        rewrites, 1,
        "classifierRewrites={rewrites} want 1 (the upgrade is the one real rewrite; the skipped off phase must not count)"
    );

    // "already thinking-off, tiny ceiling: now upgraded, max_tokens lifted, rewrite counted, thinking stripped downstream"
    let (up, resp_body_64, rewrites) = run_classifier_low_case(
        r#"{"model":"x","system":"You are a security monitor.","thinking":{"type":"disabled"},"max_tokens":64,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        up["thinking"]["type"], "enabled",
        "upstream thinking={} want enabled (64 ceiling no longer blocks off->low)",
        up["thinking"]
    );
    assert_eq!(
        p429_jsonutil::to_int64(&up["max_tokens"]),
        131072,
        "upstream max_tokens={} want 131072 (lifted upstream-side)",
        up["max_tokens"]
    );
    assert_eq!(
        rewrites, 1,
        "classifierRewrites={rewrites} want 1 (off->low upgrade performed)"
    );
    assert!(
        !bytes_contains(&resp_body_64, b"thinking_delta"),
        "tiny-ceiling upgraded response must be stripped for the thinking-off client"
    );

    // "already low: full pass-through, thinking kept in the response, no count"
    let (up, resp_body, rewrites) = run_classifier_low_case(
        r#"{"model":"x","system":"You are a security monitor.","thinking":{"type":"enabled","budget_tokens":2048},"max_tokens":4096,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        up["thinking"]["type"], "enabled",
        "upstream thinking={} want the client's own enabled/2048, untouched",
        up["thinking"]
    );
    assert_eq!(
        p429_jsonutil::to_int64(&up["thinking"]["budget_tokens"]),
        2048,
        "upstream thinking={} want the client's own enabled/2048, untouched",
        up["thinking"]
    );
    assert!(
        up.get("reasoning_effort").is_none(),
        "pass-through must not append reasoning_effort, got {}",
        up["reasoning_effort"]
    );
    {
        let v: Value = serde_json::from_slice(&resp_body).expect("non-stream JSON message");
        assert!(
            v["content"]
                .as_array()
                .map(|arr| arr.iter().any(|b| b["type"] == "thinking"))
                .unwrap_or(false),
            "the client asked for thinking (low): non-stream response must keep thinking blocks, got: {}",
            String::from_utf8_lossy(&resp_body)
        );
    }
    assert_eq!(
        rewrites, 0,
        "classifierRewrites={rewrites} want 0 (no rewrite happened)"
    );
}

// ---------------------------------------------------------------------------
// TestClassifierAlreadyTargetPassThrough (main_test.go:3657-3719)
// ---------------------------------------------------------------------------

#[test]
fn test_classifier_already_target_pass_through() {
    let sys = r#""system":"You are a security monitor. Check this.""#;
    // (name, mode, body, wantPass, wantCount)
    let cases: Vec<(&str, &str, String, bool, i64)> = vec![
        (
            "off policy, already disabled",
            "off",
            format!(
                r#"{{"model":"x",{sys},"thinking":{{"type":"disabled"}},"max_tokens":64,"messages":[]}}"#
            ),
            true,
            0,
        ),
        (
            "off policy, disabled + effort none (aux field irrelevant)",
            "off",
            format!(
                r#"{{"model":"x",{sys},"thinking":{{"type":"disabled"}},"reasoning_effort":"none","max_tokens":64,"messages":[]}}"#
            ),
            true,
            0,
        ),
        (
            "off policy, disabled + reasoning present (aux field irrelevant)",
            "off",
            format!(
                r#"{{"model":"x",{sys},"thinking":{{"type":"disabled"}},"reasoning":{{"effort":"none"}},"max_tokens":64,"messages":[]}}"#
            ),
            true,
            0,
        ),
        (
            "off policy, off word but thinking absent (not enforceably off)",
            "off",
            format!(
                r#"{{"model":"x",{sys},"reasoning_effort":"off","max_tokens":64,"messages":[]}}"#
            ),
            false,
            1,
        ),
        (
            "off policy, no thinking fields at all (adaptive default thinks)",
            "off",
            format!(r#"{{"model":"x",{sys},"max_tokens":64,"messages":[]}}"#),
            false,
            1,
        ),
        (
            "low policy, already disabled (off phase skips; the upgrade owns the rewrite)",
            "low",
            format!(
                r#"{{"model":"x",{sys},"thinking":{{"type":"disabled"}},"max_tokens":64,"messages":[]}}"#
            ),
            true,
            0,
        ),
        (
            "low policy, disabled + effort high (aux contradiction ignored; the upgrade fixes it)",
            "low",
            format!(
                r#"{{"model":"x",{sys},"thinking":{{"type":"disabled"}},"reasoning_effort":"high","max_tokens":64,"messages":[]}}"#
            ),
            true,
            0,
        ),
        (
            "low policy, effort low word alone (thinking absent: not enforceably low)",
            "low",
            format!(
                r#"{{"model":"x",{sys},"reasoning_effort":"low","max_tokens":64,"messages":[]}}"#
            ),
            false,
            1,
        ),
        (
            "low policy, adaptive + output_config low",
            "low",
            format!(
                r#"{{"model":"x",{sys},"thinking":{{"type":"adaptive"}},"output_config":{{"effort":"low"}},"max_tokens":4096,"messages":[]}}"#
            ),
            true,
            0,
        ),
        (
            "low policy, enabled budget 1024",
            "low",
            format!(
                r#"{{"model":"x",{sys},"thinking":{{"type":"enabled","budget_tokens":1024}},"max_tokens":4096,"messages":[]}}"#
            ),
            true,
            0,
        ),
        (
            "low policy, enabled budget 2048",
            "low",
            format!(
                r#"{{"model":"x",{sys},"thinking":{{"type":"enabled","budget_tokens":2048}},"max_tokens":4096,"messages":[]}}"#
            ),
            true,
            0,
        ),
        (
            "low policy, enabled budget 1024 + native effort high (contradicting native knobs)",
            "low",
            format!(
                r#"{{"model":"x",{sys},"thinking":{{"type":"enabled","budget_tokens":1024}},"output_config":{{"effort":"high"}},"max_tokens":4096,"messages":[]}}"#
            ),
            false,
            1,
        ),
        (
            "low policy, enabled budget 8192",
            "low",
            format!(
                r#"{{"model":"x",{sys},"thinking":{{"type":"enabled","budget_tokens":8192}},"max_tokens":4096,"messages":[]}}"#
            ),
            false,
            1,
        ),
        (
            "low policy, adaptive + effort high",
            "low",
            format!(
                r#"{{"model":"x",{sys},"thinking":{{"type":"adaptive"}},"output_config":{{"effort":"high"}},"max_tokens":4096,"messages":[]}}"#
            ),
            false,
            1,
        ),
        (
            "low policy, bare adaptive (default effort is not low)",
            "low",
            format!(
                r#"{{"model":"x",{sys},"thinking":{{"type":"adaptive"}},"max_tokens":4096,"messages":[]}}"#
            ),
            false,
            1,
        ),
        (
            "off policy, enabled 1024 (low is not off)",
            "off",
            format!(
                r#"{{"model":"x",{sys},"thinking":{{"type":"enabled","budget_tokens":1024}},"max_tokens":4096,"messages":[]}}"#
            ),
            false,
            1,
        ),
    ];
    for (name, mode, body, want_pass, want_count) in cases {
        let stats = LiveStats::default();
        let cfg = Config {
            classifier_route: Some(ClassifierRoute {
                classifier_thinking: mode.to_string(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (out, _) = maybe_rewrite_classifier(Some(&cfg), &stats, body.as_bytes());
        if want_pass {
            assert_eq!(
                out.as_slice(),
                body.as_bytes(),
                "{name}: want byte-identical passthrough, got {}",
                String::from_utf8_lossy(&out)
            );
        } else {
            assert_ne!(
                out.as_slice(),
                body.as_bytes(),
                "{name}: want a rewrite, body unchanged"
            );
        }
        let got = stats.classifier_rewrites.load(Ordering::SeqCst);
        assert_eq!(
            got, want_count,
            "{name}: classifierRewrites={got} want {want_count}"
        );
    }
}

// ---------------------------------------------------------------------------
// TestDeleteFieldSpanWhitespace (main_test.go:3755-3772)
// ---------------------------------------------------------------------------

#[test]
fn test_delete_field_span_whitespace() {
    let cases: &[(&str, &str)] = &[
        (r#"{"speed":"fast","model":"x"}"#, r#"{"model":"x"}"#),
        (r#"{"speed":"fast" , "model":"x"}"#, r#"{ "model":"x"}"#),
        (r#"{"model":"x" , "speed":"fast"}"#, r#"{"model":"x" }"#),
        (r#"{"a":1,"speed":"fast" ,"b":2}"#, r#"{"a":1 ,"b":2}"#),
        (r#"{"speed":"fast"}"#, r#"{}"#),
    ];
    for &(input, want) in cases {
        let got = String::from_utf8(remove_speed_field(input.as_bytes())).expect("utf8 output");
        assert_eq!(
            got, want,
            "removeSpeedField({input}) = {got:?}（应为 {want:?}）"
        );
        assert!(
            serde_json::from_str::<Value>(&got).is_ok(),
            "removeSpeedField({input}) 产出非法 JSON: {got}"
        );
    }
}
