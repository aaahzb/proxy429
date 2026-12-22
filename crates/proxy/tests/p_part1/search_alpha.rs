//! Ports of `internal/proxy/search_alpha_test.go`.

use crate::support::*;

// ---------------------------------------------------------------------------
// TestCodexAlphaSearchEffortDirectRoute (search_alpha_test.go:100-134)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_codex_alpha_search_effort_direct_route() {
    let rig = ProxyRig::new();
    let cfg = Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "gpt-5*".into(),
            model: "deepseek-flash".into(),
            claude_search_thinking: "max".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let (upstream, out, recent) =
        run_alpha_search_lane(&rig, &cfg, ALPHA_SEARCH_REQ_WITH_HISTORY).await;

    // Fields the translated body lacked are appended pretty-spaced by jsonutil.SetTopLevelJSONValue,
    // so match the inner pairs only.
    assert!(
        upstream.contains(r#""type":"adaptive""#) && upstream.contains(r#""effort":"max""#),
        "alpha-search turn missing the adaptive/max rewrite: {upstream}"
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
    assert!(
        out.contains(r#""output""#) && out.contains("https://example.com/a"),
        "client should receive the SearchResponse with sources: {out}"
    );
    let badge_fields: [&str; 4] = [
        r#""searchMarker":true"#,
        "\"searchLevel\":\"\"",
        "\"searchPrompt\":\"\"",
        r#""thinkTo":"max""#,
    ];
    for sub in badge_fields {
        assert!(
            recent.contains(sub),
            "recent flight missing search badge field {sub:?}: {recent}"
        );
    }
}

// ---------------------------------------------------------------------------
// TestCodexAlphaSearchEffortSearchFallback (search_alpha_test.go:135-157)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_codex_alpha_search_effort_search_fallback() {
    let rig = ProxyRig::new();
    let cfg = Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "gpt-5*".into(),
            no_search: true,
            ..Default::default()
        }],
        search_fallback: Some(SearchRoute {
            model: "deepseek-flash".into(),
            claude_search_thinking: "low".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let (upstream, _out, recent) =
        run_alpha_search_lane(&rig, &cfg, ALPHA_SEARCH_REQ_WITH_HISTORY).await;

    assert!(
        upstream.contains(r#""type":"adaptive""#) && upstream.contains(r#""effort":"low""#),
        "search-fallback alpha turn missing the adaptive/low rewrite: {upstream}"
    );
    assert!(
        upstream.contains(r#""model":"deepseek-flash""#),
        "search-fallback model rewrite missing: {upstream}"
    );
    for sub in [r#""searchMarker":true"#, r#""thinkTo":"low""#] {
        assert!(
            recent.contains(sub),
            "recent flight missing search badge field {sub:?}: {recent}"
        );
    }
}

// ---------------------------------------------------------------------------
// TestCodexAlphaSearchWithoutThinkingConfig (search_alpha_test.go:158-168)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_codex_alpha_search_without_thinking_config() {
    let rig = ProxyRig::new();
    let cfg = Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "gpt-5*".into(),
            model: "deepseek-flash".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let (upstream, _out, _recent) =
        run_alpha_search_lane(&rig, &cfg, ALPHA_SEARCH_REQ_WITH_HISTORY).await;

    assert!(
        !upstream.contains(r#""effort":"max""#) && !upstream.contains(r#""effort":"low""#),
        "unconfigured alpha turn must not receive a search thinking level: {upstream}"
    );
}
