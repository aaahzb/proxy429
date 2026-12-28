use crate::support::*;

// Ported from Go internal/proxy/search_guard_responses_test.go.

/// Go `responsesOutputText` helper (search_guard_responses_test.go:325-346).
fn responses_output_text(resp: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    let Some(items) = resp.get("output").and_then(|v| v.as_array()) else {
        return String::new();
    };
    for it in items {
        if it.get("type").and_then(|v| v.as_str()) != Some("message") {
            continue;
        }
        let Some(content) = it.get("content").and_then(|v| v.as_array()) else {
            continue;
        };
        for c in content {
            if c.get("type").and_then(|v| v.as_str()) != Some("output_text") {
                continue;
            }
            if let Some(s) = c.get("text").and_then(|v| v.as_str()) {
                parts.push(s.to_string());
            }
        }
    }
    parts.concat()
}

/// `TestResponsesSearchGuardReplacesEmptyGrokSearch` (search_guard_responses_test.go:98-128).
#[tokio::test]
async fn test_responses_search_guard_replaces_empty_grok_search() {
    let rig = ProxyRig::new();
    let (out, recent) = run_responses_guard_lane(
        &rig,
        &search_guard_responses_route(),
        GROK_SEARCH_REQ,
        &search_guard_upstream_sse("[]", SEARCH_GUARD_RESPONSES_FABRICATED),
    )
    .await;

    let resp: Value = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("client body is not one Responses object: {e} ({out})"));
    let text = responses_output_text(&resp);
    assert_eq!(
        text, SEARCH_GUARD_FIXED_TEXT,
        "client answer = {text:?}, want the fixed no-results text"
    );
    assert!(
        !out.contains(SEARCH_GUARD_RESPONSES_FABRICATED),
        "the fabricated answer must never reach the client: {out}"
    );
    assert!(
        !out.contains("web_search_call"),
        "the discarded search items must not survive: {out}"
    );
    assert_eq!(
        resp.get("status").and_then(|v| v.as_str()),
        Some("completed"),
        "status = {:?}, want completed",
        resp.get("status")
    );
    let output_tokens = resp
        .get("usage")
        .and_then(|u| u.get("output_tokens"))
        .and_then(|v| v.as_f64())
        .map(|f| f as i64);
    assert_eq!(
        output_tokens,
        Some(1),
        "early guard cut at web_search_tool_result keeps only the pre-cut output_tokens reported in message_start (1), never burning the rest: {}",
        resp.get("usage").map(|v| v.to_string()).unwrap_or_default()
    );
    assert!(
        recent.contains(r#""searchGuard":true"#),
        "recent flight should carry the empty-search badge: {recent}"
    );
}

/// `TestResponsesSearchGuardKeepsRealResults` (search_guard_responses_test.go:129-144).
#[tokio::test]
async fn test_responses_search_guard_keeps_real_results() {
    let rig = ProxyRig::new();
    let sources =
        r#"[{"type":"web_search_result","url":"https://example.com/a","title":"真实结果"}]"#;
    let (out, recent) = run_responses_guard_lane(
        &rig,
        &search_guard_responses_route(),
        GROK_SEARCH_REQ,
        &search_guard_upstream_sse(sources, "REAL_SEARCH_ANSWER"),
    )
    .await;

    assert!(
        out.contains("REAL_SEARCH_ANSWER") && !out.contains(SEARCH_GUARD_FIXED_TEXT),
        "a source-bearing search must pass through unchanged: {out}"
    );
    assert!(
        !recent.contains(r#""searchGuard":true"#),
        "no badge for a search that found something: {recent}"
    );
}

/// `TestResponsesSearchGuardNeedsSearchEvidence` (search_guard_responses_test.go:145-160).
#[tokio::test]
async fn test_responses_search_guard_needs_search_evidence() {
    let rig = ProxyRig::new();
    let no_search = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_x\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"没有调用搜索的直接回答\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":9}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let (out, _recent) = run_responses_guard_lane(
        &rig,
        &search_guard_responses_route(),
        GROK_SEARCH_REQ,
        no_search,
    )
    .await;
    assert!(
        out.contains("没有调用搜索的直接回答") && !out.contains(SEARCH_GUARD_FIXED_TEXT),
        "a response with no search evidence must pass through: {out}"
    );
}

/// `TestResponsesSearchGuardIgnoresOrdinaryTurn` (search_guard_responses_test.go:161-174).
#[tokio::test]
async fn test_responses_search_guard_ignores_ordinary_turn() {
    let rig = ProxyRig::new();
    let codex_turn = r#"{"model":"grok-4.6","input":[{"type":"message","role":"user","content":"hi"}],"tools":[{"type":"web_search"},{"type":"function","name":"shell","parameters":{"type":"object","properties":{}}}],"reasoning":{"effort":"high"}}"#;
    let (out, recent) = run_responses_guard_lane(
        &rig,
        &search_guard_responses_route(),
        codex_turn,
        &search_guard_upstream_sse("[]", SEARCH_GUARD_RESPONSES_FABRICATED),
    )
    .await;

    assert!(
        out.contains(SEARCH_GUARD_RESPONSES_FABRICATED) && !out.contains(SEARCH_GUARD_FIXED_TEXT),
        "an ordinary conversation turn must never be rewritten: {out}"
    );
    assert!(
        !recent.contains(r#""searchGuard":true"#),
        "an ordinary turn should not be badged: {recent}"
    );
}

/// `TestResponsesSearchGuardOffByDefault` (search_guard_responses_test.go:175-189).
#[tokio::test]
async fn test_responses_search_guard_off_by_default() {
    let rig = ProxyRig::new();
    let off = Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "grok*".to_string(),
            model: "deepseek-flash".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let (out, _recent) = run_responses_guard_lane(
        &rig,
        &off,
        GROK_SEARCH_REQ,
        &search_guard_upstream_sse("[]", SEARCH_GUARD_RESPONSES_FABRICATED),
    )
    .await;
    assert!(
        out.contains(SEARCH_GUARD_RESPONSES_FABRICATED),
        "unconfigured route must not replace anything: {out}"
    );
}

/// Streaming standalone-search clients are guarded too: the upstream Anthropic stream is buffered
/// and replaced before protocol translation, so the client gets a normal Responses SSE of the fixed text.
#[tokio::test]
async fn test_responses_search_guard_replaces_streaming_client() {
    let rig = ProxyRig::new();
    let streaming_grok = r#"{"input":"广州天气","model":"grok-search","stream":true,"tools":[{"type":"web_search"}]}"#;
    let (out, recent) = run_responses_guard_lane(
        &rig,
        &search_guard_responses_route(),
        streaming_grok,
        &search_guard_upstream_sse("[]", SEARCH_GUARD_RESPONSES_FABRICATED),
    )
    .await;
    assert!(
        out.contains(SEARCH_GUARD_FIXED_TEXT) && out.contains("response.completed"),
        "streaming client must receive the fixed no-results answer in Responses SSE: {out}"
    );
    assert!(
        !out.contains(SEARCH_GUARD_RESPONSES_FABRICATED),
        "the fabricated answer must never reach a streaming client: {out}"
    );
    assert!(
        recent.contains(r#""searchGuard":true"#),
        "streaming guard hit must surface searchGuard: {recent}"
    );
}

/// Exact shape reported from another machine (`flight-14-output-up.txt`): Kimi emits an input-less
/// search preamble triplet with `content: []` followed by thinking + a text refusal/links answer.
#[tokio::test]
async fn test_responses_streaming_marker_desktop_payload_replaced() {
    let rig = ProxyRig::new();
    let req = r#"{"model":"grok-search","stream":true,"input":"Perform a web search for the query: site:weather.com.cn 广州 2026-12-27","tools":[{"type":"web_search"}]}"#;
    let (out, recent) = run_responses_guard_lane(
        &rig,
        &search_guard_responses_route(),
        req,
        &kimi_empty_search_refusal_sse(),
    )
    .await;
    assert!(
        out.contains(SEARCH_GUARD_FIXED_TEXT) && out.contains("response.completed"),
        "expected Responses SSE carrying the fixed no-results text, got: {out}"
    );
    for forbidden in [
        KIMI_REFUSAL_SNIPPET,
        "web_search_tool_result",
        "Search results for query",
        "I have no web search tool listed",
    ] {
        assert!(
            !out.contains(forbidden),
            "discarded upstream content {forbidden:?} leaked downstream: {out}"
        );
    }
    assert!(recent.contains(r#""searchGuard":true"#), "recent: {recent}");
    assert!(
        recent.contains(r#""searchMarker":true"#),
        "recent: {recent}"
    );
    assert!(
        recent.contains(r#""searchLevel":"""#),
        "marker shape must not inject summary: {recent}"
    );

    let rows = rig.app.recorder.finished.snapshot();
    let row = rows
        .iter()
        .find(|r| r.search_guard)
        .expect("a finished row with search_guard=true");
    assert_eq!(
        String::from_utf8_lossy(&row.content_down),
        out,
        "translated downstream recording must equal the exact client bytes (pure Responses SSE)"
    );
    assert!(
        String::from_utf8_lossy(&row.content).contains("web_search_tool_result")
            && String::from_utf8_lossy(&row.content).contains(r#""content":[]"#),
        "upstream-side recording retains what arrived before the cut (empty result evidence): {}",
        String::from_utf8_lossy(&row.content)
    );
    assert!(
        !String::from_utf8_lossy(&row.content).contains(KIMI_REFUSAL_SNIPPET),
        "post-empty refusal was cut off before it was sent over the network"
    );
}

#[tokio::test]
async fn test_responses_nonstream_marker_desktop_payload_replaced() {
    let rig = ProxyRig::new();
    let req = r#"{"model":"grok-search","stream":false,"input":"Perform a web search for the query: site:weather.com.cn 广州 2026-12-27","tools":[{"type":"web_search"}]}"#;
    let (out, recent) = run_responses_guard_lane(
        &rig,
        &search_guard_responses_route(),
        req,
        &kimi_empty_search_refusal_sse(),
    )
    .await;
    let resp: Value = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("client body is not one Responses object: {e} ({out})"));
    assert_eq!(
        responses_output_text(&resp),
        SEARCH_GUARD_FIXED_TEXT,
        "non-stream Responses answer must be replaced"
    );
    assert_eq!(
        resp.get("status").and_then(|v| v.as_str()),
        Some("completed")
    );
    assert_eq!(
        resp.get("model").and_then(|v| v.as_str()),
        Some("grok-search")
    );
    let out_tokens = resp
        .get("usage")
        .and_then(|u| u.get("output_tokens"))
        .and_then(|v| v.as_i64());
    assert_eq!(
        out_tokens,
        Some(0),
        "early cut stops the stream before message_delta so all 650 refusal output tokens are saved: {resp}"
    );
    assert_eq!(
        resp.get("usage")
            .and_then(|u| u.get("input_tokens"))
            .and_then(|v| v.as_i64()),
        Some(112),
        "input tokens consumed by upstream are kept: {resp}"
    );
    assert!(
        !out.contains("web_search_call"),
        "search items discarded: {out}"
    );
    assert!(recent.contains(r#""searchGuard":true"#), "recent: {recent}");
}

#[tokio::test]
async fn test_responses_streaming_structural_desktop_payload_replaced() {
    let rig = ProxyRig::new();
    let req = r#"{"input":"site:weather.com.cn 广州 2026-12-27","model":"grok-search","stream":true,"tools":[{"type":"web_search"}]}"#;
    let (out, recent) = run_responses_guard_lane(
        &rig,
        &search_guard_responses_route(),
        req,
        &kimi_empty_search_refusal_sse(),
    )
    .await;
    assert!(
        out.contains(SEARCH_GUARD_FIXED_TEXT) && out.contains("response.completed"),
        "structural streaming search must be guarded too: {out}"
    );
    assert!(!out.contains(KIMI_REFUSAL_SNIPPET), "refusal leaked: {out}");
    assert!(recent.contains(r#""searchGuard":true"#), "recent: {recent}");
    assert!(
        recent.contains(r#""searchMarker":true"#),
        "recent: {recent}"
    );
}

async fn run_chat_marker_guard_case(rig: &ProxyRig, stream: bool) -> (String, String) {
    reset_stats(&rig.app);
    rig.app.recorder.finished.clear_stats_data();

    let up_body = kimi_empty_search_refusal_sse();
    let upstream = spawn_sync_upstream(move |_req| MockResp::sse(&up_body)).await;
    let cfg = Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "grok*".to_string(),
            url: upstream.base_url.clone(),
            model: "k3.2-flash".to_string(),
            no_bullshit_on_empty_standalone_search: Some(true),
            ..Default::default()
        }],
        ..Default::default()
    };
    rig.app.config.store(cfg);

    let proxy = serve_chat_lane(&rig.app).await;
    let req = serde_json::json!({
        "model": "grok-search",
        "stream": stream,
        "messages": [{"role": "user", "content": "Perform a web search for the query: site:weather.com.cn 广州 2026-12-27"}],
        "tools": [{"type": "web_search"}],
    })
    .to_string();
    let resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/chat/completions"),
        &[("Content-Type", "application/json")],
        req.as_bytes(),
    )
    .await;
    let out = resp.text();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let rows = rig.app.recorder.finished.snapshot();
        if let Some(r) = rows.iter().find(|r| r.search_guard) {
            if r.content_down == out.as_bytes() {
                break;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("chat guard flight not archived/refreshed; out={out}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let recent = recent_flights_json(&rig.app).await;
    (out, recent)
}

#[tokio::test]
async fn test_responses_and_chat_early_abort_cuts_slow_upstream() {
    for (lane_path, stream_flag, model) in [
        ("/v1/responses", true, "grok-stream"),
        ("/v1/responses", false, "grok-nonstream"),
        ("/v1/chat/completions", true, "chat-stream"),
        ("/v1/chat/completions", false, "chat-nonstream"),
    ] {
        let full_sse = kimi_empty_search_refusal_sse();
        let prelude_tail: Vec<&str> = full_sse
            .split(
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":3",
            )
            .collect();
        let prelude = prelude_tail[0].to_string();
        let tail = format!(
            "event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":3{}",
            prelude_tail[1]
        );

        let cancel_slot: std::sync::Arc<std::sync::Mutex<Option<CancellationToken>>> =
            std::sync::Arc::new(std::sync::Mutex::new(None));
        let cancel_for_up = cancel_slot.clone();
        let upstream = spawn_custom_upstream(move |req: MockReq| {
            *cancel_for_up.lock().unwrap() = Some(req.cancel.clone());
            let prelude = prelude.clone();
            let tail = tail.clone();
            async move {
                MockResp {
                    status: 200,
                    headers: vec![("Content-Type".to_string(), "text/event-stream".to_string())],
                    body: Vec::new(),
                    chunks: vec![
                        (prelude.into_bytes(), Duration::ZERO),
                        (tail.into_bytes(), Duration::from_millis(3000)),
                    ],
                    close_early: false,
                }
            }
        })
        .await;

        let rig = ProxyRig::new_with_cfg(Config {
            upstream: upstream.base_url.clone(),
            max_retries: 0,
            total_budget_s: 20.0,
            routes: vec![RouteRule {
                pattern: "*".to_string(),
                url: upstream.base_url.clone(),
                model: "k3.2-flash".to_string(),
                no_bullshit_on_empty_standalone_search: Some(true),
                ..Default::default()
            }],
            ..Default::default()
        });
        let proxy = serve_responses_router(&rig.app).await;
        let body = if lane_path == "/v1/responses" {
            serde_json::json!({
                "model": model, "stream": stream_flag,
                "input": "Perform a web search for the query: site:weather.com.cn 广州 2026-12-27",
                "tools": [{"type": "web_search"}],
            })
        } else {
            serde_json::json!({
                "model": model, "stream": stream_flag,
                "messages": [{"role": "user", "content": "Perform a web search for the query: site:weather.com.cn 广州 2026-12-27"}],
                "tools": [{"type": "web_search"}],
            })
        }
        .to_string();

        let t0 = std::time::Instant::now();
        let resp = http_client_call(
            "POST",
            &proxy.endpoint(lane_path),
            &[("Content-Type", "application/json")],
            body.as_bytes(),
        )
        .await;
        let elapsed = t0.elapsed();
        let out = resp.text();

        assert_eq!(resp.status, 200, "{lane_path} stream={stream_flag}: {out}");
        assert!(
            out.contains(SEARCH_GUARD_FIXED_TEXT) && !out.contains(KIMI_REFUSAL_SNIPPET),
            "{lane_path} stream={stream_flag} must get fixed text without refusal: {out}"
        );
        assert!(
            elapsed < Duration::from_millis(1500),
            "{lane_path} stream={stream_flag} waited {elapsed:?} (upstream scheduled 3s more thinking)"
        );

        let up_cancel = cancel_slot.lock().unwrap().clone().expect("upstream hit");
        assert!(
            tokio::time::timeout(Duration::from_secs(1), up_cancel.cancelled())
                .await
                .is_ok(),
            "{lane_path} stream={stream_flag}: upstream connection not closed promptly"
        );

        let mut rows = rig.app.recorder.finished.snapshot();
        for _ in 0..100 {
            if let Some(r) = rows.iter().find(|r| r.search_guard) {
                if r.content_down == out.as_bytes() {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            rows = rig.app.recorder.finished.snapshot();
        }
        let r = rows
            .iter()
            .find(|r| r.search_guard)
            .unwrap_or_else(|| panic!("no search_guard row for {lane_path} stream={stream_flag}"));
        assert!(!r.no_stop && !r.gave_up, "flags: {r:?}");
        assert_eq!(
            r.status, 499,
            "{lane_path} stream={stream_flag}: early upstream cut must archive status 499 while client HTTP is 200"
        );
        assert_eq!(r.in_tokens, 112, "input tokens kept: {lane_path}");
        assert_eq!(
            r.content_down,
            out.as_bytes(),
            "down recording = client bytes"
        );
    }
}

#[tokio::test]
async fn test_codex_alpha_search_early_abort_cuts_slow_upstream() {
    let full_sse = kimi_empty_search_refusal_sse();
    let prelude_tail: Vec<&str> = full_sse
        .split("event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":3")
        .collect();
    let prelude = prelude_tail[0].to_string();
    let tail = format!(
        "event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":3{}",
        prelude_tail[1]
    );

    let cancel_slot: std::sync::Arc<std::sync::Mutex<Option<CancellationToken>>> =
        std::sync::Arc::new(std::sync::Mutex::new(None));
    let cancel_for_up = cancel_slot.clone();
    let upstream = spawn_custom_upstream(move |req: MockReq| {
        *cancel_for_up.lock().unwrap() = Some(req.cancel.clone());
        let prelude = prelude.clone();
        let tail = tail.clone();
        async move {
            MockResp {
                status: 200,
                headers: vec![("Content-Type".to_string(), "text/event-stream".to_string())],
                body: Vec::new(),
                chunks: vec![
                    (prelude.into_bytes(), Duration::ZERO),
                    (tail.into_bytes(), Duration::from_millis(3000)),
                ],
                close_early: false,
            }
        }
    })
    .await;

    let mut cfg = search_guard_alpha_route();
    cfg.upstream = upstream.base_url.clone();
    for r in &mut cfg.routes {
        r.url = upstream.base_url.clone();
    }
    let rig = ProxyRig::new_with_cfg(cfg);
    let proxy = serve_alpha_lane(&rig.app).await;

    let t0 = std::time::Instant::now();
    let resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/alpha/search"),
        &[("Content-Type", "application/json")],
        ALPHA_SEARCH_REQ_WITH_HISTORY.as_bytes(),
    )
    .await;
    let elapsed = t0.elapsed();
    let out = resp.text();

    assert_eq!(resp.status, 200, "alpha search response: {out}");
    let sr: Value = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("Codex SearchResponse must be JSON: {e} ({out})"));
    assert_eq!(
        sr.get("output").and_then(|v| v.as_str()),
        Some(SEARCH_GUARD_FIXED_TEXT),
        "Codex must receive the fixed no-results sentence as tool output: {sr}"
    );
    let results_len = match sr.get("results") {
        None | Some(Value::Null) => 0,
        Some(Value::Array(items)) => items.len(),
        other => panic!("unexpected results field: {other:?}"),
    };
    assert_eq!(results_len, 0, "Codex must receive zero sources: {sr}");
    assert!(!out.contains(KIMI_REFUSAL_SNIPPET), "refusal leaked: {out}");
    assert!(
        elapsed < Duration::from_millis(1500),
        "Codex waited {elapsed:?}; upstream had 3s of thinking left — alpha early cut failed"
    );

    let up_cancel = cancel_slot.lock().unwrap().clone().expect("upstream hit");
    assert!(
        tokio::time::timeout(Duration::from_secs(1), up_cancel.cancelled())
            .await
            .is_ok(),
        "alpha internal upstream connection was not closed immediately on empty result"
    );

    let mut rows = rig.app.recorder.finished.snapshot();
    for _ in 0..100 {
        if let Some(r) = rows.iter().find(|r| r.search_guard) {
            if !r.content_down.is_empty() {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        rows = rig.app.recorder.finished.snapshot();
    }
    let r = rows
        .iter()
        .find(|r| r.search_guard)
        .expect("inner alpha turn archived with search_guard=true");
    assert!(r.search_marker, "alpha inner turn carries [Search] marker");
    assert!(!r.no_stop && !r.gave_up);
    assert_eq!(r.status, 499, "alpha early upstream cut must archive 499");
    assert_eq!(r.in_tokens, 112);
    assert_eq!(r.out_tokens, 0, "all 650 refusal tokens saved for alpha");
}

#[tokio::test]
async fn test_chat_marker_desktop_payload_replaced_nonstream() {
    let rig = ProxyRig::new();
    let (out, recent) = run_chat_marker_guard_case(&rig, false).await;
    let v: Value = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("chat response must be JSON: {e} ({out})"));
    let content = v
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|t| t.as_str())
        .unwrap_or("");
    assert_eq!(content, SEARCH_GUARD_FIXED_TEXT, "chat answer: {v}");
    assert!(!out.contains(KIMI_REFUSAL_SNIPPET), "refusal leaked: {out}");
    assert!(recent.contains(r#""searchGuard":true"#), "recent: {recent}");
}

#[tokio::test]
async fn test_chat_marker_desktop_payload_replaced_stream() {
    let rig = ProxyRig::new();
    let (out, recent) = run_chat_marker_guard_case(&rig, true).await;
    assert!(
        out.contains("data: [DONE]"),
        "chat stream must end with [DONE]: {out}"
    );
    let mut text = String::new();
    for line in out.lines() {
        let Some(rest) = line.strip_prefix("data:") else {
            continue;
        };
        let payload = rest.trim();
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }
        let ev: Value = serde_json::from_str(payload).expect("valid chat SSE JSON");
        if let Some(piece) = ev
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("delta"))
            .and_then(|d| d.get("content"))
            .and_then(|t| t.as_str())
        {
            text.push_str(piece);
        }
    }
    assert_eq!(text, SEARCH_GUARD_FIXED_TEXT, "chat stream text: {out}");
    assert!(!out.contains(KIMI_REFUSAL_SNIPPET), "refusal leaked: {out}");
    assert!(recent.contains(r#""searchGuard":true"#), "recent: {recent}");
}

/// `TestCodexAlphaSearchGuardReplacesEmptySearch` (search_guard_responses_test.go:278-303).
#[tokio::test]
async fn test_codex_alpha_search_guard_replaces_empty_search() {
    let rig = ProxyRig::new();
    let (out, recent) = run_alpha_guard_lane(
        &rig,
        &search_guard_alpha_route(),
        ALPHA_SEARCH_REQ_WITH_HISTORY,
        &search_guard_upstream_sse("[]", SEARCH_GUARD_RESPONSES_FABRICATED),
        true,
    )
    .await;

    let sr: Value = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("client body is not a SearchResponse: {e} ({out})"));
    assert!(sr.is_object(), "client body is not a SearchResponse: {out}");
    let output = match sr.get("output") {
        None | Some(Value::Null) => "",
        Some(Value::String(s)) => s.as_str(),
        Some(other) => {
            panic!("client body is not a SearchResponse: output has wrong type: {other}")
        }
    };
    assert_eq!(
        output, SEARCH_GUARD_FIXED_TEXT,
        "tool output = {output:?}, want the fixed no-results text"
    );
    let results_len = match sr.get("results") {
        None | Some(Value::Null) => 0,
        Some(Value::Array(items)) => {
            for item in items {
                assert!(
                    item.is_object() || item.is_null(),
                    "client body is not a SearchResponse: results element has wrong type: {item}"
                );
            }
            items.len()
        }
        Some(other) => {
            panic!("client body is not a SearchResponse: results has wrong type: {other}")
        }
    };
    assert_eq!(
        results_len,
        0,
        "an empty search must report no sources: {}",
        sr.get("results").map(|v| v.to_string()).unwrap_or_default()
    );
    assert!(
        !out.contains(SEARCH_GUARD_RESPONSES_FABRICATED),
        "the fabricated answer must never reach Codex: {out}"
    );
    assert!(
        recent.contains(r#""searchGuard":true"#),
        "recent flight should carry the empty-search badge: {recent}"
    );
}

/// `TestCodexAlphaSearchGuardKeepsRealResults` (search_guard_responses_test.go:304-317).
#[tokio::test]
async fn test_codex_alpha_search_guard_keeps_real_results() {
    let rig = ProxyRig::new();
    let sources =
        r#"[{"type":"web_search_result","url":"https://example.com/real","title":"真实结果"}]"#;
    let (out, _recent) = run_alpha_guard_lane(
        &rig,
        &search_guard_alpha_route(),
        ALPHA_SEARCH_REQ_WITH_HISTORY,
        &search_guard_upstream_sse(sources, "REAL_SEARCH_ANSWER"),
        true,
    )
    .await;
    assert!(
        out.contains("https://example.com/real"),
        "a search with sources must report them: {out}"
    );
    assert!(
        !out.contains(SEARCH_GUARD_FIXED_TEXT),
        "a successful search must not be replaced: {out}"
    );
}

/// `TestCodexAlphaSearchGuardLeavesDirectCommandsAlone` (search_guard_responses_test.go:318-347).
#[tokio::test]
async fn test_codex_alpha_search_guard_leaves_direct_commands_alone() {
    let rig = ProxyRig::new();
    let direct =
        r#"{"id":"s2","model":"gpt-5-codex","commands":{"time":[{"utc_offset":"+08:00"}]}}"#;
    let (out, _recent) =
        run_alpha_guard_lane(&rig, &search_guard_alpha_route(), direct, "", false).await;
    assert!(
        out.contains("Current time at UTC+08:00") && !out.contains(SEARCH_GUARD_FIXED_TEXT),
        "direct commands must pass through untouched: {out}"
    );
}
