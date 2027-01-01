use crate::support::*;
use p429_proxy::last_user_message_text;

#[allow(clippy::too_many_arguments)]
async fn run_guard(
    rig: &ProxyRig,
    rr: RouteRule,
    sf: Option<SearchRoute>,
    route_serves: bool,
    client_body: &str,
    status: u16,
    content_type: &str,
    response_body: &str,
) -> SearchGuardE2EResult {
    let got = run_search_guard_e2e(
        rig,
        rr,
        sf,
        route_serves,
        client_body,
        status,
        content_type,
        response_body,
        None,
    )
    .await;
    assert!(
        !got.route_called,
        "the no_search route upstream must not serve a fallback request"
    );
    got
}

#[tokio::test]
async fn test_search_guard_replaces_empty_response() {
    let rig = ProxyRig::new();
    let on = true;
    let upstream = search_guard_upstream_sse("[]", SEARCH_GUARD_FABRICATED_ANSWER);
    let got = run_guard(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "kimi-for-coding".to_string(),
            no_bullshit_on_empty_standalone_search: Some(on),
            ..Default::default()
        },
        None,
        true,
        SEARCH_SUBAGENT_REQ,
        200,
        "text/event-stream",
        &upstream,
    )
    .await;

    assert!(
        got.client.contains(SEARCH_GUARD_FIXED_TEXT),
        "client did not receive the fixed no-results text:\n{}",
        got.client
    );
    for forbidden in [
        SEARCH_GUARD_FABRICATED_ANSWER,
        "web_search_tool_result",
        "server_tool_use",
        "thinking_delta",
    ] {
        assert!(
            !got.client.contains(forbidden),
            "discarded upstream content {:?} leaked downstream:\n{}",
            forbidden,
            got.client
        );
    }
    for required in [
        r#""model":"claude-opus-4-8""#,
        r#""input_tokens":100"#,
        r#""output_tokens":1"#,
        "event: message_delta",
        "event: message_stop",
    ] {
        assert!(
            got.client.contains(required),
            "synthetic client stream missing {:?}:\n{}",
            required,
            got.client
        );
    }
    let got_user = last_user_message_text(got.upstream_body.as_bytes());
    let want_user = last_user_message_text(SEARCH_SUBAGENT_REQ.as_bytes());
    assert_eq!(
        got_user, want_user,
        "armed request body must go upstream unaltered: last user text = {:?}, want {:?}",
        got_user, want_user
    );
    let upstream_recorded = String::from_utf8_lossy(&got.flight.content);
    assert!(
        upstream_recorded.contains("web_search_tool_result")
            && upstream_recorded.contains(r#""content":[]"#),
        "upstream-side recording keeps the empty result evidence received before the cut"
    );
    assert!(
        !upstream_recorded.contains(SEARCH_GUARD_FABRICATED_ANSWER),
        "early cut closes upstream before the fabricated answer is generated/sent"
    );
    assert_eq!(
        got.status, 200,
        "client HTTP status stays 200 on synthesized reply"
    );
    assert_eq!(
        got.flight.status, 499,
        "archived status must be 499 when upstream stream was cut mid-flight"
    );
    assert_eq!(
        got.flight.stage, STAGE_FORWARD,
        "guard cut is a green post-forward 499 (never clears cache lineage keys)"
    );
    assert!(
        got.recent.contains(r#""status":499"#) && got.recent.contains(r#""searchGuard":true"#),
        "recentflights JSON must drive the console status cell with 499 + searchGuard: {}",
        got.recent
    );
    assert_eq!(
        got.flight.content_down.as_slice(),
        got.client.as_bytes(),
        "downstream recording must equal the actual synthetic bytes\nrecorded: {}\nactual:   {}",
        String::from_utf8_lossy(&got.flight.content_down),
        got.client
    );
    assert_eq!(
        got.flight.bytes,
        got.client.len() as i64,
        "flight bytes = {}, want actual downstream size {}",
        got.flight.bytes,
        got.client.len()
    );
    assert!(
        got.flight.in_tokens == 100
            && got.flight.cache_read == 20
            && got.flight.cache_creation == 5
            && got.flight.out_tokens == 1,
        "early guard cut keeps input/cache usage and only pre-cut output tokens = in {} cr {} cc {} out {}, want 100/20/5/1",
        got.flight.in_tokens,
        got.flight.cache_read,
        got.flight.cache_creation,
        got.flight.out_tokens
    );
    assert!(
        !got.flight.no_stop && !got.flight.gave_up,
        "intentional guard abort must not set no_stop or gave_up"
    );
    let (inp, cr, cc, out) = rig.app.recorder.stats.with_inner(|s| {
        (
            s.input_tokens,
            s.cache_read,
            s.cache_creation,
            s.output_tokens,
        )
    });
    assert!(
        inp == 100 && cr == 20 && cc == 5 && out == 1,
        "global usage = in {} cr {} cc {} out {}, want exactly once 100/20/5/1 (never rolled back, post-cut 321 never generated)",
        inp,
        cr,
        cc,
        out
    );
    assert!(
        got.recent.contains(r#""searchGuard":true"#),
        "recentFlights should expose the triggered guard for the status badge: {}",
        got.recent
    );
}

#[tokio::test]
async fn test_search_guard_non_empty_matches_unguarded() {
    let rig = ProxyRig::new();
    let on = true;
    let result = r#"[{"type":"web_search_tool_result_content","url":"https://example.com","title":"real result"}]"#;
    let upstream = search_guard_upstream_sse(result, "REAL_SEARCH_ANSWER");
    let mut route = RouteRule {
        pattern: "claude-opus*".to_string(),
        api: "sk-route".to_string(),
        model: "kimi-for-coding".to_string(),
        no_bullshit_on_empty_standalone_search: Some(on),
        ..Default::default()
    };
    let guarded = run_guard(
        &rig,
        route.clone(),
        None,
        true,
        SEARCH_SUBAGENT_REQ,
        200,
        "text/event-stream",
        &upstream,
    )
    .await;
    route.no_bullshit_on_empty_standalone_search = None;
    let plain = run_guard(
        &rig,
        route,
        None,
        true,
        SEARCH_SUBAGENT_REQ,
        200,
        "text/event-stream",
        &upstream,
    )
    .await;
    assert_eq!(
        guarded.client, plain.client,
        "non-empty guarded stream must be byte-identical to unguarded\nguarded: {}\nplain:   {}",
        guarded.client, plain.client
    );
    assert!(
        guarded.client.contains("REAL_SEARCH_ANSWER")
            && !guarded.client.contains(SEARCH_GUARD_FIXED_TEXT),
        "real search result was incorrectly replaced: {}",
        guarded.client
    );
}

#[tokio::test]
async fn test_search_guard_disabled_passes_empty_response() {
    let rig = ProxyRig::new();
    let upstream = search_guard_upstream_sse("[]", SEARCH_GUARD_FABRICATED_ANSWER);
    let got = run_guard(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "kimi-for-coding".to_string(),
            ..Default::default()
        },
        None,
        true,
        SEARCH_SUBAGENT_REQ,
        200,
        "text/event-stream",
        &upstream,
    )
    .await;
    assert!(
        got.client.contains(SEARCH_GUARD_FABRICATED_ANSWER)
            && !got.client.contains(SEARCH_GUARD_FIXED_TEXT),
        "guard-off response must retain existing behavior: {}",
        got.client
    );
    let got_user = last_user_message_text(got.upstream_body.as_bytes());
    let want_user = last_user_message_text(SEARCH_SUBAGENT_REQ.as_bytes());
    assert_eq!(
        got_user, want_user,
        "guard-off request body must go upstream unaltered: last user text = {:?}, want {:?}",
        got_user, want_user
    );
}

async fn fallback_resolution_case(route: Option<bool>, fallback: Option<bool>, want_replace: bool) {
    let rig = ProxyRig::new();
    let upstream = search_guard_upstream_sse("[]", SEARCH_GUARD_FABRICATED_ANSWER);
    let got = run_guard(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "ark-opus".to_string(),
            no_search: true,
            no_bullshit_on_empty_standalone_search: route,
            ..Default::default()
        },
        Some(SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            no_bullshit_on_empty_standalone_search: fallback,
            ..Default::default()
        }),
        false,
        SEARCH_SUBAGENT_REQ,
        200,
        "text/event-stream",
        &upstream,
    )
    .await;
    let replaced = got.client.contains(SEARCH_GUARD_FIXED_TEXT);
    assert_eq!(
        replaced, want_replace,
        "replacement = {}, want {}; client: {}",
        replaced, want_replace, got.client
    );
    assert_ne!(
        got.client.contains(SEARCH_GUARD_FABRICATED_ANSWER),
        want_replace,
        "hard-answer leakage disagrees with replacement={}: {}",
        want_replace,
        got.client
    );
}

#[tokio::test]
async fn test_search_guard_fallback_resolution_inherit_fallback_on() {
    fallback_resolution_case(None, Some(true), true).await;
}

#[tokio::test]
async fn test_search_guard_fallback_resolution_explicit_route_off_beats_fallback_on() {
    fallback_resolution_case(Some(false), Some(true), false).await;
}

#[tokio::test]
async fn test_search_guard_fallback_resolution_explicit_route_on_beats_fallback_off() {
    fallback_resolution_case(Some(true), Some(false), true).await;
}

#[tokio::test]
async fn test_search_guard_unmarked_passes_and_marked_non_sse_json_replaced() {
    let rig = ProxyRig::new();
    let on = true;
    let unmarked = r#"{"model":"claude-opus-4-8","stream":true,"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"ordinary request"}]}"#;
    let upstream = search_guard_upstream_sse("[]", SEARCH_GUARD_FABRICATED_ANSWER);
    let got = run_guard(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "kimi-for-coding".to_string(),
            no_bullshit_on_empty_standalone_search: Some(on),
            ..Default::default()
        },
        None,
        true,
        unmarked,
        200,
        "text/event-stream",
        &upstream,
    )
    .await;
    assert!(
        got.client.contains(SEARCH_GUARD_FABRICATED_ANSWER)
            && !got.client.contains(SEARCH_GUARD_FIXED_TEXT),
        "unmarked response must not be replaced: {}",
        got.client
    );

    let json_body = r#"{"id":"msg_json_empty","type":"message","role":"assistant","model":"k3.2-flash","content":[{"type":"text","text":"FABRICATED_ANSWER_MUST_NOT_REACH_CLAUDE_CODE"},{"type":"web_search_tool_result","content":[]}],"stop_reason":"end_turn","usage":{"input_tokens":42,"output_tokens":17}}"#;
    let unmarked_json = String::from_utf8_lossy(json_body.as_bytes()).to_string();
    let got_unmarked_json = run_guard(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "kimi-for-coding".to_string(),
            no_bullshit_on_empty_standalone_search: Some(on),
            ..Default::default()
        },
        None,
        true,
        unmarked,
        200,
        "application/json",
        &unmarked_json,
    )
    .await;
    let expected_unmarked_json =
        unmarked_json.replacen(r#""model":"k3.2-flash""#, r#""model":"claude-opus-4-8""#, 1);
    assert_eq!(
        got_unmarked_json.client, expected_unmarked_json,
        "unmarked non-SSE JSON must pass through unchanged apart from model writeback to client's model:\n got: {}\nwant: {}",
        got_unmarked_json.client, expected_unmarked_json
    );

    // Marked standalone searches are guarded on non-streaming upstream JSON too.
    let got_json = run_guard(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "kimi-for-coding".to_string(),
            no_bullshit_on_empty_standalone_search: Some(on),
            ..Default::default()
        },
        None,
        true,
        SEARCH_SUBAGENT_REQ,
        200,
        "application/json",
        &json_body,
    )
    .await;
    let v: Value = serde_json::from_str(&got_json.client).unwrap_or_else(|e| {
        panic!(
            "guarded non-SSE reply must be JSON: {e} ({})",
            got_json.client
        )
    });
    let content = v.get("content").and_then(|c| c.as_array());
    assert_eq!(
        content.map(|a| a.len()),
        Some(1),
        "expected single text block: {v}"
    );
    assert_eq!(
        content
            .and_then(|a| a.first())
            .and_then(|b| b.get("text"))
            .and_then(|t| t.as_str()),
        Some(SEARCH_GUARD_FIXED_TEXT)
    );
    assert_eq!(
        v.get("model").and_then(|m| m.as_str()),
        Some("claude-opus-4-8")
    );
    assert_eq!(
        v.get("stop_reason").and_then(|s| s.as_str()),
        Some("end_turn")
    );
    assert_eq!(
        v.get("usage")
            .and_then(|u| u.get("output_tokens"))
            .and_then(|n| n.as_i64()),
        Some(17)
    );
    assert!(got_json.flight.search_guard);
    assert_eq!(
        got_json.flight.status, 200,
        "non-SSE whole-JSON replacement finishes upstream normally -> archived status stays 200"
    );
    assert_eq!(got_json.flight.content_down, got_json.client.as_bytes());

    // Non-empty non-SSE JSON passes through byte-identically even on a marker request.
    let non_empty_json = r#"{"type":"message","model":"k3.2-flash","content":[{"type":"web_search_tool_result","content":[{"type":"web_search_result","url":"https://example.com"}]}],"usage":{"input_tokens":5,"output_tokens":3}}"#;
    let got_non_empty_json = run_guard(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "kimi-for-coding".to_string(),
            no_bullshit_on_empty_standalone_search: Some(on),
            ..Default::default()
        },
        None,
        true,
        SEARCH_SUBAGENT_REQ,
        200,
        "application/json",
        non_empty_json,
    )
    .await;
    let expected_non_empty_json =
        non_empty_json.replacen(r#""model":"k3.2-flash""#, r#""model":"claude-opus-4-8""#, 1);
    assert_eq!(got_non_empty_json.client, expected_non_empty_json);
    assert!(!got_non_empty_json.flight.search_guard);
}

async fn forward_guard_skip_case(status: u16, translated: &str) {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let upstream = search_guard_upstream_sse("[]", SEARCH_GUARD_FABRICATED_ANSWER);
    let f = Flight::new(1, SystemTime::now());
    f.set_orig_model("claude-opus-4-8");
    f.set_search_guard_armed(true);
    if !translated.is_empty() {
        f.set_translated(translated);
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );
    let mut reader = StreamLineReader::from_bytes(upstream.into_bytes());
    let res = forward_collect(
        &mut reader,
        &[],
        status,
        &headers,
        &f,
        &rig.app.recorder.stats,
        ForwardOpts::default(),
    )
    .await;
    let body = res.text();
    assert!(
        body.contains(SEARCH_GUARD_FABRICATED_ANSWER) && !body.contains(SEARCH_GUARD_FIXED_TEXT),
        "out-of-scope response was replaced: {}",
        body
    );
}

#[tokio::test]
async fn test_forward_search_guard_skips_non200_and_responses_origin_non_200() {
    forward_guard_skip_case(429, "").await;
}

#[tokio::test]
async fn test_forward_search_guard_non200_on_responses_translation() {
    // Non-200 responses still skip the guard even on Responses-translation flights.
    forward_guard_skip_case(429, TRANSLATED_RESPONSES).await;
}

#[tokio::test]
async fn test_forward_search_guard_skips_non200_and_responses_origin_responses_native() {
    forward_guard_skip_case(200, TRANSLATED_RESPONSES_RAW).await;
}

#[tokio::test]
async fn test_forward_search_guard_after_keepalive() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let f = Flight::new(9, SystemTime::now());
    f.set_orig_model("claude-opus-4-8");
    f.set_search_guard_armed(true);
    let upstream = search_guard_upstream_sse("[]", SEARCH_GUARD_FABRICATED_ANSWER);
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );
    let mut reader = StreamLineReader::from_bytes(upstream.into_bytes());
    let mut sink = BufferSink::new();
    sink.set_header("Content-Type", "text/event-stream");
    sink.write_head(200);
    sink.write(b"event: ping\ndata: {\"type\":\"ping\"}\n\n");
    forward_to_sink(
        &mut reader,
        &[],
        200,
        &headers,
        &f,
        &rig.app.recorder.stats,
        ForwardOpts {
            headers_sent: true,
            ..Default::default()
        },
        &mut sink,
    )
    .await;
    let body = sink.body_str();
    assert!(
        body.contains("event: ping") && body.contains(SEARCH_GUARD_FIXED_TEXT),
        "synthetic stream should legally follow keepalive pings: {}",
        body
    );
    assert!(
        !body.contains(SEARCH_GUARD_FABRICATED_ANSWER),
        "hard answer leaked after keepalive: {}",
        body
    );
}

#[tokio::test]
async fn test_search_guard_convert_all_to_stream_replaces_and_keeps_healthy() {
    let up_empty = kimi_empty_search_refusal_sse();
    let up1 = spawn_sync_upstream(move |_req| MockResp::sse(&up_empty)).await;
    let route = RouteRule {
        pattern: "claude-opus*".to_string(),
        url: up1.base_url.clone(),
        model: "k3.2-flash".to_string(),
        no_bullshit_on_empty_standalone_search: Some(true),
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: up1.base_url.clone(),
        convert_all_to_stream: true,
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![route.clone()],
        ..Default::default()
    });
    let non_stream_marker = SEARCH_SUBAGENT_REQ.replace("\"stream\":true", "\"stream\":false");
    let out = call_handler_json(&rig.app, "POST", "/v1/messages", &non_stream_marker).await;
    assert_eq!(out.status, 200);
    let v: Value = serde_json::from_str(&out.text()).expect("streamified reply is JSON");
    assert_eq!(
        v.get("content"),
        Some(&json!([{"type": "text", "text": SEARCH_GUARD_FIXED_TEXT}])),
        "convertAlltoStream empty search must be replaced: {v}"
    );
    assert_eq!(
        v.get("stop_reason").and_then(|s| s.as_str()),
        Some("end_turn")
    );
    assert!(!out.text().contains(KIMI_REFUSAL_SNIPPET));
    let mut rows = rig.app.recorder.finished.snapshot();
    for _ in 0..100 {
        if !rows.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        rows = rig.app.recorder.finished.snapshot();
    }
    assert_eq!(rows.len(), 1, "flight must be archived");
    assert!(
        rows[0].search_guard,
        "archived flight must carry search_guard"
    );
    assert_eq!(rows[0].content_down, out.body);
    assert_eq!(rows[0].in_tokens, 112);
    assert_eq!(
        rows[0].out_tokens, 0,
        "convertAlltoStream early abort cuts before the refusal's 650 output tokens are spent"
    );
    assert!(!rows[0].no_stop && !rows[0].gave_up);
    assert_eq!(
        rows[0].status, 499,
        "convertAlltoStream early abort cuts upstream mid-stream -> archived status 499 (client HTTP 200)"
    );

    // Healthy non-empty search under convertAlltoStream passes through untouched by the guard.
    let sources = r#"[{"type":"web_search_result","url":"https://example.com/a","title":"A"}]"#;
    let healthy_sse = search_guard_upstream_sse(sources, "REAL_SEARCH_ANSWER_HEALTHY");
    let up_ok = spawn_sync_upstream(move |_req| MockResp::sse(&healthy_sse)).await;
    rig.app.config.store(Config {
        upstream: up_ok.base_url.clone(),
        convert_all_to_stream: true,
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            url: up_ok.base_url.clone(),
            ..route
        }],
        ..Default::default()
    });
    let out_ok = call_handler_json(&rig.app, "POST", "/v1/messages", &non_stream_marker).await;
    assert_eq!(out_ok.status, 200);
    assert!(
        out_ok.text().contains("REAL_SEARCH_ANSWER_HEALTHY")
            && !out_ok.text().contains(SEARCH_GUARD_FIXED_TEXT),
        "healthy streamified search must pass through: {}",
        out_ok.text()
    );
    let mut rows_ok = rig.app.recorder.finished.snapshot();
    for _ in 0..100 {
        if rows_ok.len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        rows_ok = rig.app.recorder.finished.snapshot();
    }
    assert!(rows_ok.iter().any(|r| !r.search_guard));
    assert_eq!(
        rows_ok.iter().find(|r| !r.search_guard).unwrap().status,
        200,
        "healthy streamified search completes upstream normally -> archived 200"
    );
}

#[tokio::test]
async fn test_search_guard_spaced_web_search_type_triggers_fallback() {
    let rig = ProxyRig::new();
    let req = r#"{"model":"claude-opus-4-8","stream":true,"max_tokens":8192,"tools":[{"type": "web_search_20250305", "name": "web_search"}],"messages":[{"role":"user","content":"Perform a web search for the query: site:weather.com.cn 广州"}]}"#;
    let got = run_guard(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "ark-opus".to_string(),
            no_search: true,
            no_bullshit_on_empty_standalone_search: None,
            ..Default::default()
        },
        Some(SearchRoute {
            api: "sk-sf".to_string(),
            model: "k3.2-flash".to_string(),
            no_bullshit_on_empty_standalone_search: Some(true),
            ..Default::default()
        }),
        false,
        req,
        200,
        "text/event-stream",
        &kimi_empty_search_refusal_sse(),
    )
    .await;
    assert!(
        got.client.contains(SEARCH_GUARD_FIXED_TEXT) && !got.client.contains(KIMI_REFUSAL_SNIPPET),
        "spaced web_search tool type must divert to search_fallback and arm its guard: {}",
        got.client
    );
    assert!(got.flight.search_guard);
}

#[tokio::test]
async fn test_search_guard_early_abort_cuts_slow_upstream_native() {
    let full_sse = kimi_empty_search_refusal_sse();
    let prelude_tail: Vec<&str> = full_sse
        .split("event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":3")
        .collect();
    assert_eq!(prelude_tail.len(), 2);
    let prelude = prelude_tail[0].to_string();
    let tail = format!(
        "event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":3{}",
        prelude_tail[1]
    );

    let cancel_slot: std::sync::Arc<std::sync::Mutex<Option<tokio_util::sync::CancellationToken>>> =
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
            pattern: "claude-opus*".to_string(),
            url: upstream.base_url.clone(),
            model: "k3.2-flash".to_string(),
            no_bullshit_on_empty_standalone_search: Some(true),
            ..Default::default()
        }],
        ..Default::default()
    });
    reset_stats(&rig.app);
    let srv = serve_handler(&rig.app).await;

    let t0 = std::time::Instant::now();
    let resp = post_json_to_server(&srv, "/v1/messages", SEARCH_SUBAGENT_REQ).await;
    let elapsed = t0.elapsed();
    let client = resp.text();

    assert_eq!(resp.status, 200);
    assert!(
        client.contains(SEARCH_GUARD_FIXED_TEXT) && client.contains("event: message_stop"),
        "client must receive complete fixed SSE immediately: {client}"
    );
    assert!(
        !client.contains(KIMI_REFUSAL_SNIPPET)
            && !client.contains("thinking_delta")
            && !client.contains("web_search_tool_result"),
        "neither post-empty thinking/refusal nor discarded tool blocks may reach client: {client}"
    );
    assert!(
        elapsed < Duration::from_millis(1500),
        "client waited {elapsed:?}; upstream was scheduled to think/stream for 3s more — early cut failed"
    );

    let up_cancel = cancel_slot
        .lock()
        .unwrap()
        .clone()
        .expect("upstream request captured");
    assert!(
        tokio::time::timeout(Duration::from_secs(1), up_cancel.cancelled())
            .await
            .is_ok(),
        "upstream connection was not closed promptly after empty web_search_tool_result (upstream never saw client disconnect)"
    );

    let mut rows = rig.app.recorder.finished.snapshot();
    for _ in 0..100 {
        if !rows.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        rows = rig.app.recorder.finished.snapshot();
    }
    assert_eq!(rows.len(), 1);
    let r = &rows[0];
    assert!(r.search_guard && !r.no_stop && !r.gave_up, "flags: {r:?}");
    assert_eq!(
        r.status, 499,
        "native early cut archives 499 for upstream disconnect while client got HTTP 200"
    );
    assert_eq!(r.stage, STAGE_FORWARD);
    assert_eq!(
        r.in_tokens, 112,
        "real input_tokens from message_start retained"
    );
    assert_eq!(
        r.out_tokens, 0,
        "all 650 output tokens after empty result were never spent"
    );
    assert_eq!(r.content_down, client.as_bytes());
    assert!(String::from_utf8_lossy(&r.content).contains("web_search_tool_result"));

    let (gi, go) = rig
        .app
        .recorder
        .stats
        .with_inner(|s| (s.input_tokens, s.output_tokens));
    assert_eq!(
        (gi, go),
        (112, 0),
        "global token stats must keep pre-cut input 112 and not roll back, output stays 0 (got {gi}/{go})"
    );
}
