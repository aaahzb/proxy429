//! Ports of `internal/proxy/search_guard_test.go` and `search_guard_legacy_test.go`.

use crate::support::*;
use p429_proxy::last_user_message_text;

// ---------------------------------------------------------------------------
// TestOnlyEmptySearchResults (search_guard_test.go:16-43)
// ---------------------------------------------------------------------------

#[test]
fn test_only_empty_search_results() {
    let non_empty = r#"[{"type":"web_search_tool_result_content","url":"https://example.com","title":"result"}]"#;
    // (name, raw, want)
    let cases: Vec<(&str, String, bool)> = vec![
        ("one empty", search_guard_result_sse("[]"), true),
        (
            "multiple empty",
            format!("{}{}", search_guard_result_sse("[]"), search_guard_result_sse("[ ]")),
            true,
        ),
        (
            "no result block",
            "data: {\"type\":\"message_start\"}\n\n".to_string(),
            false,
        ),
        ("non empty", search_guard_result_sse(non_empty), false),
        (
            "mixed empty and non empty",
            format!("{}{}", search_guard_result_sse("[]"), search_guard_result_sse(non_empty)),
            false,
        ),
        (
            "missing content",
            "data: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"web_search_tool_result\"}}\n\n"
                .to_string(),
            false,
        ),
        ("null is not an empty array", search_guard_result_sse("null"), false),
        ("object is not an empty array", search_guard_result_sse("{}"), false),
        (
            "error object is not an empty array",
            search_guard_result_sse(r#"{"type":"web_search_tool_result_error","error_code":"unavailable"}"#),
            false,
        ),
        (
            "malformed result JSON",
            "data: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"web_search_tool_result\",\"content\":[]"
                .to_string(),
            false,
        ),
        (
            "empty array in prose does not count",
            "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"web_search_tool_result content []\"}}\n\n"
                .to_string(),
            false,
        ),
    ];
    for (name, raw, want) in cases {
        let got = only_empty_search_results(raw.as_bytes());
        assert_eq!(
            got, want,
            "{name}: onlyEmptySearchResults() = {got}, want {want} (raw: {raw:?})"
        );
    }
}

// ---------------------------------------------------------------------------
// TestSynthesizeSearchGuardSSE (search_guard_test.go:44-99)
// ---------------------------------------------------------------------------

#[test]
fn test_synthesize_search_guard_sse() {
    let usage = SearchGuardUsage {
        input: 101,
        cache_read: 23,
        cache_creation: 7,
        output: 42,
    };
    let raw = synthesize_search_guard_sse(1222, "claude-fable-5-1", usage);
    let text = String::from_utf8_lossy(&raw).into_owned();

    for want in [
        r#""model":"claude-fable-5-1""#,
        r#""input_tokens":101"#,
        r#""cache_read_input_tokens":23"#,
        r#""cache_creation_input_tokens":7"#,
        r#""output_tokens":42"#,
        SEARCH_GUARD_FIXED_TEXT,
    ] {
        assert!(
            text.contains(want),
            "synthetic stream missing {want:?}:\n{text}"
        );
    }
    assert!(
        !text.contains("proxy429") && !text.contains("p429"),
        "synthetic stream must not leak proxy brand in ids:\n{text}"
    );
    let msg_id = text
        .split(r#""id":""#)
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap_or("");
    assert!(
        msg_id.starts_with("msg_")
            && msg_id.len() == 28
            && msg_id[4..].chars().all(|c| c.is_ascii_hexdigit()),
        "guard message id should be a clean msg_<hex> id, got {msg_id:?}"
    );
    assert!(
        !text.contains("web_search_tool_result") && !text.contains("thinking_delta"),
        "synthetic stream must contain only the fixed text block:\n{text}"
    );

    let mut events: Vec<String> = Vec::new();
    let mut fixed_text = String::new();
    let mut delta_usage: Option<serde_json::Map<String, Value>> = None;
    for line in text.split('\n') {
        let Some(rest) = line.strip_prefix("data: ") else {
            continue;
        };
        let ev: Value = serde_json::from_str(rest)
            .unwrap_or_else(|e| panic!("invalid synthetic JSON line {line:?}: {e}"));
        let typ = ev
            .get("type")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        if typ == "content_block_delta" {
            let delta = ev["delta"].as_object().expect("delta must be an object");
            let piece = delta
                .get("text")
                .and_then(|t| t.as_str())
                .expect("delta.text must be a string");
            fixed_text.push_str(piece);
        }
        if typ == "message_delta" {
            delta_usage = Some(
                ev["usage"]
                    .as_object()
                    .expect("usage must be an object")
                    .clone(),
            );
        }
        events.push(typ);
    }
    let want_events = [
        "message_start",
        "content_block_start",
        "content_block_delta",
        "content_block_stop",
        "message_delta",
        "message_stop",
    ];
    let got_events: Vec<&str> = events.iter().map(|s| s.as_str()).collect();
    assert_eq!(
        got_events, want_events,
        "event sequence = {events:?}, want {want_events:?}"
    );
    assert_eq!(
        fixed_text, SEARCH_GUARD_FIXED_TEXT,
        "text = {fixed_text:?}, want exact fixed text {SEARCH_GUARD_FIXED_TEXT:?}"
    );
    let du = delta_usage.expect("message_delta usage missing");
    assert_eq!(
        du.get("output_tokens"),
        Some(&json!(42)),
        "message_delta output_tokens = {:?}, want 42",
        du.get("output_tokens")
    );
}

// ---------------------------------------------------------------------------
// TestEffectiveSearchGuardBaseRule (search_guard_test.go:100-130)
// ---------------------------------------------------------------------------

#[test]
fn test_effective_search_guard_base_rule() {
    let base = Config::default();
    // (name, route, fallback, want)
    let cases: &[(&str, Option<bool>, Option<bool>, bool)] = &[
        ("all unset", None, None, false),
        ("route on direct", Some(true), None, true),
        ("route off direct", Some(false), None, false),
        ("inherit fallback on", None, Some(true), true),
        ("inherit fallback off", None, Some(false), false),
        (
            "route on overrides fallback off",
            Some(true),
            Some(false),
            true,
        ),
        (
            "route off overrides fallback on",
            Some(false),
            Some(true),
            false,
        ),
    ];
    for &(name, route, fallback, want) in cases {
        let rr = RouteRule {
            no_bullshit_on_empty_standalone_search: route,
            ..Default::default()
        };
        let sf = SearchRoute {
            no_bullshit_on_empty_standalone_search: fallback,
            ..Default::default()
        };
        let got = effective_search_guard(Some(&base), Some(&rr), Some(&sf));
        assert_eq!(
            got, want,
            "{name}: effectiveSearchGuard() = {got}, want {want}"
        );
    }
    assert!(
        !effective_search_guard(Some(&base), None, None),
        "nil routes must default to guard off"
    );
}

// ---------------------------------------------------------------------------
// TestSearchGuardJSONOptionName (search_guard_test.go:131-148)
// ---------------------------------------------------------------------------

#[test]
fn test_search_guard_json_option_name() {
    let route: RouteRule = serde_json::from_str(r#"{"noBullshitOnEmptyStandaloneSearch":true}"#)
        .unwrap_or_else(|e| panic!("unmarshal route option: {e}"));
    assert_eq!(
        route.no_bullshit_on_empty_standalone_search,
        Some(true),
        "noBullshitOnEmptyStandaloneSearch:true did not enable the route guard"
    );

    let fallback: SearchRoute =
        serde_json::from_str(r#"{"noBullshitOnEmptyStandaloneSearch":false}"#)
            .unwrap_or_else(|e| panic!("unmarshal fallback option: {e}"));
    assert_eq!(
        fallback.no_bullshit_on_empty_standalone_search,
        Some(false),
        "explicit noBullshitOnEmptyStandaloneSearch:false must remain distinguishable from unset"
    );
}

// ---------------------------------------------------------------------------
// TestSearchGuardMarkerKeepsRequestBody (search_guard_test.go:149-166)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_search_guard_marker_keeps_request_body() {
    let rig = ProxyRig::new();
    let rr = RouteRule {
        pattern: "claude-opus*".into(),
        api: "sk-route".into(),
        model: "kimi-for-coding".into(),
        no_bullshit_on_empty_standalone_search: Some(true),
        ..Default::default()
    };
    let (out, bodies, _route_called, _recent) =
        run_search_e2e_full(&rig, rr, None, true, SEARCH_SUBAGENT_REQ, None).await;
    assert_eq!(
        bodies.len(),
        1,
        "route upstream should receive one POST, got {}",
        bodies.len()
    );
    let got = last_user_message_text(&bodies[0]);
    let want = last_user_message_text(SEARCH_SUBAGENT_REQ.as_bytes());
    assert_eq!(
        got, want,
        "guard must not alter the request body: last user text = {got:?}, want {want:?}"
    );
    check_passthrough(&out); // A non-empty result is not replaced.
}

// ---------------------------------------------------------------------------
// TestSearchGuardMarkerBodyByteIdentical (search_guard_test.go:167-182)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_search_guard_marker_body_byte_identical() {
    let rig = ProxyRig::new();
    let rr = RouteRule {
        pattern: "claude-opus*".into(),
        api: "sk-route".into(),
        no_bullshit_on_empty_standalone_search: Some(true),
        ..Default::default()
    };
    let (_out, bodies, _route_called, _recent) =
        run_search_e2e_full(&rig, rr, None, true, SEARCH_SUBAGENT_REQ, None).await;
    assert_eq!(
        bodies.len(),
        1,
        "route upstream should receive one POST, got {}",
        bodies.len()
    );
    let want_up =
        SEARCH_SUBAGENT_REQ.replacen(r#""max_tokens":32000"#, r#""max_tokens":131072"#, 1);
    assert_eq!(
        bodies[0].as_slice(),
        want_up.as_bytes(),
        "armed request body keeps all fields except the unconditional upstream max_tokens lift\nwant:     {}\nupstream: {}",
        want_up,
        String::from_utf8_lossy(&bodies[0])
    );
}

// ---------------------------------------------------------------------------
// TestSearchGuardLeavesSummaryInjectionAlone (search_guard_test.go:183-200)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_search_guard_leaves_summary_injection_alone() {
    let rig = ProxyRig::new();
    let rr = RouteRule {
        pattern: "claude-opus*".into(),
        api: "sk-route".into(),
        model: "kimi-for-coding".into(),
        claude_search_summary: "forceHigh".into(),
        no_bullshit_on_empty_standalone_search: Some(true),
        ..Default::default()
    };
    let (_out, bodies, _route_called, _recent) =
        run_search_e2e_full(&rig, rr, None, true, SEARCH_SUBAGENT_REQ, None).await;
    assert_eq!(
        bodies.len(),
        1,
        "route upstream should receive one POST, got {}",
        bodies.len()
    );
    let sent = String::from_utf8_lossy(&bodies[0]).into_owned();
    assert!(
        sent.contains("The user's original question (the search intent) is"),
        "configured summary injection disappeared: {sent}"
    );
    assert!(
        !sent.contains("state only that no results were found for this query"),
        "the guard must not inject its old no-results instruction: {sent}"
    );
}

// ---------------------------------------------------------------------------
// TestSearchGuardFallbackKeepsRequestBody (search_guard_test.go:201-214)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_search_guard_fallback_keeps_request_body() {
    let rig = ProxyRig::new();
    let rr = RouteRule {
        pattern: "claude-opus*".into(),
        api: "sk-route".into(),
        model: "ark-opus".into(),
        no_search: true,
        ..Default::default()
    };
    let sf = SearchRoute {
        api: "sk-sf".into(),
        model: "kimi-for-coding".into(),
        no_bullshit_on_empty_standalone_search: Some(true),
        ..Default::default()
    };
    let (_out, bodies, _route_called, _recent) =
        run_search_e2e_full(&rig, rr, Some(sf), false, SEARCH_SUBAGENT_REQ, None).await;
    assert_eq!(
        bodies.len(),
        1,
        "fallback upstream should receive one POST, got {}",
        bodies.len()
    );
    let got = last_user_message_text(&bodies[0]);
    let want = last_user_message_text(SEARCH_SUBAGENT_REQ.as_bytes());
    assert_eq!(
        got, want,
        "inherited guard must not alter the request body: last user text = {got:?}, want {want:?}"
    );
}

// ---------------------------------------------------------------------------
// TestSearchGuardNoMarkerLeavesBodyAlone (search_guard_test.go:215-227)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_search_guard_no_marker_leaves_body_alone() {
    let rig = ProxyRig::new();
    let body = r#"{"model":"claude-opus-4-8","stream":true,"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"search without the subagent marker"}]}"#;
    let rr = RouteRule {
        pattern: "claude-opus*".into(),
        api: "sk-route".into(),
        model: "kimi-for-coding".into(),
        no_bullshit_on_empty_standalone_search: Some(true),
        ..Default::default()
    };
    let (_out, bodies, _route_called, _recent) =
        run_search_e2e_full(&rig, rr, None, true, body, None).await;
    assert_eq!(
        bodies.len(),
        1,
        "route upstream should receive one POST, got {}",
        bodies.len()
    );
    let got = last_user_message_text(&bodies[0]);
    assert_eq!(
        got, "search without the subagent marker",
        "an unmarked request must reach the upstream unaltered: last user text = {got:?}"
    );
}

// ---------------------------------------------------------------------------
// TestSearchGuardFromLegacyConfigFile (search_guard_legacy_test.go:19-52)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_search_guard_from_legacy_config_file() {
    const LEGACY_CFG: &str = r#"{
		"upstream": "http://no-default.example.com",
		"listen": "127.0.0.1:18080",
		"max_retries": 0,
		"total_budget_sec": 10,
		"lazyApply": {"noBullshitOnEmptyClaudeSearch": true},
		"routes": [{"pattern": "claude-opus*", "url": "http://route.example.com", "api": "sk", "model": "kimi-for-coding"}]
	}"#;
    let rig = ProxyRig::new();
    let p = rig.temp.write_named("legacy.json", LEGACY_CFG);
    let (c, warns) = load_config(&p).unwrap_or_else(|e| {
        panic!(
            "a legacy-spelled config must still load (this is what made the app unopenable): {e}"
        )
    });
    assert_eq!(
        warns.len(),
        1,
        "expected one migration warning, got {warns:?}"
    );

    let rr = c.routes[0].clone();
    let upstream_sse = search_guard_upstream_sse("[]", SEARCH_GUARD_FABRICATED_ANSWER);
    let got = run_search_guard_e2e(
        &rig,
        rr,
        None,
        true,
        SEARCH_SUBAGENT_REQ,
        200,
        "text/event-stream",
        &upstream_sse,
        c.lazy_apply.clone(),
    )
    .await;

    assert!(
        got.client.contains(SEARCH_GUARD_FIXED_TEXT),
        "the legacy-spelled option must still arm the guard: {}",
        got.client
    );
    assert!(
        !got.client.contains(SEARCH_GUARD_FABRICATED_ANSWER),
        "fabricated answer leaked: {}",
        got.client
    );
    assert!(
        got.flight.search_guard,
        "flight should carry the empty-search badge"
    );
}

#[test]
fn test_is_empty_search_result_start_line() {
    let check = p429_proxy::is_empty_search_result_start_line;
    assert!(check(b"data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"web_search_tool_result\",\"content\":[]}}\n"));
    assert!(check(b"data:{\"type\":\"content_block_start\",\"content_block\":{\"type\":\"web_search_tool_result\",\"content\": [ ]}}\r\n"));
    assert!(check(b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"web_search_tool_result\",\"content\":[]}}\n".split(|&c| c == b'\n').nth(1).unwrap()));
    for no in [
        &b"data: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"web_search_tool_result\",\"content\":[{\"type\":\"web_search_result\",\"url\":\"https://a\"}]}}"[..],
        b"data: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"web_search_tool_result\",\"content\":null}}",
        b"data: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"web_search_tool_result\"}}",
        b"data: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"web_search_tool_result\",\"content\":{\"type\":\"web_search_tool_result_error\"}}}",
        b"data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"web_search_tool_result content:[]\"}}",
        b"data: [DONE]",
        b": ping",
    ] {
        assert!(!check(no), "must not early-cut on: {}", String::from_utf8_lossy(no));
    }
}

#[test]
fn test_only_empty_search_message_json_and_synth() {
    let empty = br#"{"type":"message","content":[{"type":"web_search_tool_result","content":[]}],"stop_reason":"end_turn","usage":{"input_tokens":10,"output_tokens":3}}"#;
    assert!(p429_proxy::only_empty_search_message_json(empty));
    let two_empty = br#"{"content":[{"type":"web_search_tool_result","content":[]},{"type":"text","text":"hi"},{"type":"web_search_tool_result","content":[]}]}"#;
    assert!(p429_proxy::only_empty_search_message_json(two_empty));
    for bad in [
        &br#"{"content":[]}"#[..],
        br#"{"content":[{"type":"text","text":"no search"}]}"#.as_slice(),
        br#"{"content":[{"type":"web_search_tool_result"}]}"#.as_slice(),
        br#"{"content":[{"type":"web_search_tool_result","content":null}]}"#.as_slice(),
        br#"{"content":[{"type":"web_search_tool_result","content":[{"type":"web_search_result","url":"https://a"}]}]}"#.as_slice(),
        b"not json".as_slice(),
    ] {
        assert!(
            !p429_proxy::only_empty_search_message_json(bad),
            "must not match: {}",
            String::from_utf8_lossy(bad)
        );
    }
    let usage = SearchGuardUsage {
        input: 100,
        cache_read: 20,
        cache_creation: 5,
        output: 321,
    };
    let raw = p429_proxy::synthesize_search_guard_json(42, "orig-model", usage);
    let v: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(v["model"], json!("orig-model"));
    assert_eq!(v["stop_reason"], json!("end_turn"));
    assert_eq!(
        v["content"],
        json!([{"type":"text","text":SEARCH_GUARD_FIXED_TEXT}])
    );
    assert_eq!(v["usage"]["input_tokens"], json!(100));
    assert_eq!(v["usage"]["cache_read_input_tokens"], json!(20));
    assert_eq!(v["usage"]["cache_creation_input_tokens"], json!(5));
    assert_eq!(v["usage"]["output_tokens"], json!(321));
    assert!(
        !p429_proxy::only_empty_search_message_json(&raw),
        "synthetic guard reply contains no result blocks so it can never re-trigger"
    );
}
