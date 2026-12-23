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
        Some(321),
        "the real upstream cost must ride along (output_tokens=321), got {}",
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

/// `TestResponsesSearchGuardSkipsStreamingClient` (search_guard_responses_test.go:190-198).
#[tokio::test]
async fn test_responses_search_guard_skips_streaming_client() {
    let rig = ProxyRig::new();
    let streaming_grok = r#"{"input":"广州天气","model":"grok-search","stream":true,"tools":[{"type":"web_search"}]}"#;
    let (out, _recent) = run_responses_guard_lane(
        &rig,
        &search_guard_responses_route(),
        streaming_grok,
        &search_guard_upstream_sse("[]", SEARCH_GUARD_RESPONSES_FABRICATED),
    )
    .await;
    assert!(
        out.contains(SEARCH_GUARD_RESPONSES_FABRICATED),
        "a streaming client keeps its live stream: {out}"
    );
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
