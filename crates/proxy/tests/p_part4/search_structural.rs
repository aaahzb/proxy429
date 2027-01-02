use crate::support::*;

/// Go `TestIsStandaloneSearchRequest` (`search_structural_test.go:24-64`).
#[test]
fn test_is_standalone_search_request() {
    let cases: [(&str, &str, bool); 23] = [
        // The real wire body captured from Grok Build 1.0.98 (flight #41, see grokSearchReq): one bare query
        // string, one hosted web_search tool, f32 sampling artifacts. This is the fixture the detection exists for.
        ("captured grok search body", GROK_SEARCH_REQ, true),
        (
            "single user message array input",
            r#"{"model":"grok-search","input":[{"type":"message","role":"user","content":"广州天气 今天 预报"}],"tools":[{"type":"web_search"}]}"#,
            true,
        ),
        (
            "web_search_preview variant",
            r#"{"input":"today weather","tools":[{"type":"web_search_preview"}]}"#,
            true,
        ),
        (
            "role-only user item (type omitted)",
            r#"{"input":[{"role":"user","content":[{"type":"text","text":"query"}]}],"tools":[{"type":"web_search"}]}"#,
            true,
        ),
        (
            "null state fields",
            r#"{"input":"today weather","previous_response_id":null,"conversation":null,"tools":[{"type":"web_search"}]}"#,
            true,
        ),
        // Negatives: the translation port is shared with Codex, whose compatibility is the hard boundary.
        (
            "codex turn with function tools",
            r#"{"model":"gpt-Astra","input":[{"type":"message","role":"user","content":"fix the bug"}],"tools":[{"type":"web_search"},{"type":"function","name":"shell","parameters":{"type":"object"}}],"reasoning":{"effort":"high"}}"#,
            false,
        ),
        (
            "codex first turn, single user item, no hosted search alone",
            r#"{"model":"gpt-Astra","input":[{"type":"message","role":"user","content":"hi"}],"tools":[{"type":"function","name":"shell","parameters":{"type":"object"}}]}"#,
            false,
        ),
        (
            "conversation history",
            r#"{"input":[{"type":"message","role":"user","content":"hi"},{"type":"message","role":"assistant","content":"hello"},{"type":"message","role":"user","content":"search again"}],"tools":[{"type":"web_search"}]}"#,
            false,
        ),
        (
            "assistant role single item",
            r#"{"input":[{"type":"message","role":"assistant","content":"hi"}],"tools":[{"type":"web_search"}]}"#,
            false,
        ),
        (
            "non-message item type",
            r#"{"input":[{"type":"function_call_output","call_id":"c1","output":"x"}],"tools":[{"type":"web_search"}]}"#,
            false,
        ),
        ("no tools", r#"{"input":"today weather"}"#, false),
        (
            "empty tools",
            r#"{"input":"today weather","tools":[]}"#,
            false,
        ),
        (
            "unknown tool type",
            r#"{"input":"today weather","tools":[{"type":"session_title"}]}"#,
            false,
        ),
        (
            "mixed web_search and other tool",
            r#"{"input":"today weather","tools":[{"type":"web_search"},{"type":"x_search"}]}"#,
            false,
        ),
        (
            "input object",
            r#"{"input":{"role":"user","content":"hi"},"tools":[{"type":"web_search"}]}"#,
            false,
        ),
        (
            "blank string input",
            r#"{"input":"   ","tools":[{"type":"web_search"}]}"#,
            false,
        ),
        (
            "empty input",
            r#"{"input":"","tools":[{"type":"web_search"}]}"#,
            false,
        ),
        (
            "missing input",
            r#"{"tools":[{"type":"web_search"}]}"#,
            false,
        ),
        (
            "previous_response_id chaining",
            r#"{"input":"today weather","previous_response_id":"resp_123","tools":[{"type":"web_search"}]}"#,
            false,
        ),
        (
            "conversation chaining",
            r#"{"input":"today weather","conversation":{"id":"conv_1"},"tools":[{"type":"web_search"}]}"#,
            false,
        ),
        // The translated Anthropic body and native bodies never match: no top-level input field, and the
        // Anthropic tool entry carries a dated server-tool type the structural check rejects anyway.
        (
            "translated body (no input field)",
            r#"{"max_tokens":8192,"messages":[{"content":[{"text":"广州天气","type":"text"}],"role":"user"}],"model":"grok-search","stream":true,"temperature":0.1,"tools":[{"name":"web_search","type":"web_search_20250305"}],"top_p":0.95}"#,
            false,
        ),
        (
            "native anthropic body",
            r#"{"model":"claude-opus-4-8","max_tokens":64,"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"search this"}]}"#,
            false,
        ),
        ("non-json", "not json at all", false),
    ];
    for (name, body, want) in cases {
        let got = test_internals::is_standalone_search_request(body.as_bytes());
        assert_eq!(
            got, want,
            "{name}: isStandaloneSearchRequest = {got}, want {want}"
        );
    }
}

/// Go `TestGrokSearchEffortResponsesLane` (`search_structural_test.go:141-175`).
#[tokio::test]
async fn test_grok_search_effort_responses_lane() {
    let rig = ProxyRig::new();
    let cfg = Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "grok*".to_string(),
            model: "deepseek-flash".to_string(),
            claude_search_thinking: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let (upstream, out, recent) = run_responses_lane(&rig, &cfg, GROK_SEARCH_REQ).await;

    // Fields the translated body lacked are appended pretty-spaced by jsonutil.SetTopLevelJSONValue,
    // so match the inner pairs only.
    assert!(
        upstream.contains(r#""type":"adaptive""#) && upstream.contains(r#""effort":"max""#),
        "upstream body missing the adaptive/max rewrite: {upstream}"
    );
    for sub in [r#""temperature""#, r#""top_p""#] {
        assert!(
            !upstream.contains(sub),
            "thinking-on rewrite must drop {sub}: {upstream}"
        );
    }
    assert!(
        upstream.contains(r#""model":"deepseek-flash""#),
        "route model rewrite missing: {upstream}"
    );
    let parsed_out: Value = serde_json::from_str(&out).unwrap_or(Value::Null);
    assert!(
        parsed_out.get("reasoning").is_none(),
        "client sent no reasoning: upstream search thinking rewrite must not fabricate reasoning in client response: {out}"
    );
    for sub in [
        r#""searchMarker":true"#,
        r#""searchLevel":"""#,
        r#""searchPrompt":"""#,
        r#""thinkTo":"max""#,
    ] {
        assert!(
            recent.contains(sub),
            "recent flight missing search badge field {sub:?}: {recent}"
        );
    }
}

/// Go `TestCodexTurnNotTreatedAsGrokSearch` (`search_structural_test.go:177-219`).
#[tokio::test]
async fn test_codex_turn_not_treated_as_grok_search() {
    let rig = ProxyRig::new();
    const CODEX_TURN: &str = r#"{"model":"grok-4.6","input":[{"type":"message","role":"user","content":"hi"}],"tools":[{"type":"web_search"},{"type":"function","name":"shell","parameters":{"type":"object","properties":{}}}],"reasoning":{"effort":"high"}}"#;
    let cfg = Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "grok*".to_string(),
            model: "deepseek-flash".to_string(),
            claude_search_thinking: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let (upstream, out, recent) = run_responses_lane(&rig, &cfg, CODEX_TURN).await;

    assert!(
        !upstream.contains(r#""effort":"max""#),
        "codex turn must not receive the search thinking level: {upstream}"
    );
    // The thinking shape is what the client's own reasoning produced for this non-adaptive model
    // (enabled + budget), untouched by the search rewrite.
    assert!(
        upstream.contains(r#""type":"enabled""#) && upstream.contains(r#""budget_tokens":131071"#),
        "codex turn's own thinking shape must survive untouched: {upstream}"
    );
    assert!(
        !recent.contains(r#""searchMarker":true"#),
        "codex turn must not carry the search badge: {recent}"
    );
    // The client response echoes the client's own effort, never the search level.
    assert!(
        !out.contains(r#""reasoning":{"effort":"max"}"#),
        "client response must echo the client's own effort: {out}"
    );

    // The adaptive-thinking variant pins the boundary where a false positive would be visible: this client
    // asked for adaptive high, so a structural hit would have rewritten the body to adaptive max.
    const ADAPTIVE_TURN: &str = r#"{"model":"claude-opus-4-8","input":[{"type":"message","role":"user","content":"hi"}],"tools":[{"type":"web_search"},{"type":"function","name":"shell","parameters":{"type":"object"}}],"reasoning":{"effort":"high"}}"#;
    let cfg2 = Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            model: "deepseek-flash".to_string(),
            claude_search_thinking: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let (upstream2, _out2, recent2) = run_responses_lane(&rig, &cfg2, ADAPTIVE_TURN).await;
    assert!(
        upstream2.contains(r#""effort":"high""#) && !upstream2.contains(r#""effort":"max""#),
        "adaptive codex turn's own effort must survive untouched: {upstream2}"
    );
    assert!(
        !recent2.contains(r#""searchMarker":true"#),
        "adaptive codex turn must not carry the search badge: {recent2}"
    );
}
