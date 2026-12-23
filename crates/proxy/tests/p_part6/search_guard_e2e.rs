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
        r#""output_tokens":321"#,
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
    assert!(
        String::from_utf8_lossy(&got.flight.content).contains(SEARCH_GUARD_FABRICATED_ANSWER),
        "upstream-side flight recording must preserve the discarded hard answer"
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
            && got.flight.out_tokens == 321,
        "flight usage = in {} cr {} cc {} out {}, want 100/20/5/321",
        got.flight.in_tokens,
        got.flight.cache_read,
        got.flight.cache_creation,
        got.flight.out_tokens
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
        inp == 100 && cr == 20 && cc == 5 && out == 321,
        "global usage = in {} cr {} cc {} out {}, want exactly once 100/20/5/321",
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
async fn test_search_guard_no_marker_and_non_sse_pass_through() {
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

    let mut json_body = String::new();
    json_body.push_str(r#"{"type":"message","content":[{"type":"text","text":""#);
    json_body.push_str(SEARCH_GUARD_FABRICATED_ANSWER);
    json_body.push_str(r#""},{"type":"web_search_tool_result","content":[]}]}"#);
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
        "application/json",
        &json_body,
    )
    .await;
    assert_eq!(
        got.client, json_body,
        "non-SSE JSON changed under the guard:\n got: {}\nwant: {}",
        got.client, json_body
    );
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
async fn test_forward_search_guard_skips_non200_and_responses_origin_responses_translation() {
    forward_guard_skip_case(200, TRANSLATED_RESPONSES).await;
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
