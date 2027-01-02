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

#[tokio::test]
async fn test_codex_alpha_search_web_run_token_budget_uncapped_by_claude_search_thinking() {
    let rig = ProxyRig::new();

    for budget in [1024i64, 2500, 10000] {
        let mut v: Value = serde_json::from_str(ALPHA_SEARCH_REQ_WITH_HISTORY).unwrap();
        v["max_output_tokens"] = json!(budget);
        let client_body = v.to_string();

        let cfg_pinned = Config {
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
        let (up_body, out, _recent) = run_alpha_search_lane(&rig, &cfg_pinned, &client_body).await;
        assert!(
            out.contains("https://example.com/a"),
            "alpha search failed: {out}"
        );
        let up: Value = serde_json::from_str(&up_body).unwrap();
        assert_eq!(up["output_config"]["effort"], json!("max"), "up={up}");
        assert_eq!(
            up["max_tokens"],
            json!(131072),
            "claudeSearchThinking must lift web.run's truncation budget {budget} to 131072: {up}"
        );
        assert!(
            !out.contains("max_output_tokens"),
            "SearchResponse returned to web.run must not leak internal max_output_tokens: {out}"
        );

        let cfg_unpinned = Config {
            max_retries: 0,
            total_budget_s: 10.0,
            routes: vec![RouteRule {
                pattern: "gpt-5*".into(),
                model: "deepseek-flash".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let (up_body_np, _out_np, _r_np) =
            run_alpha_search_lane(&rig, &cfg_unpinned, &client_body).await;
        let up_np: Value = serde_json::from_str(&up_body_np).unwrap();
        assert_eq!(
            up_np["max_tokens"],
            json!(131072),
            "hard cap is removed unconditionally on upstream requests even with reasoning=None and no claudeSearchThinking: {up_np}"
        );
        assert!(
            up_np.get("thinking").is_none(),
            "without claudeSearchThinking no thinking shape is added when reasoning is absent: {up_np}"
        );
    }
}

#[tokio::test]
async fn test_codex_alpha_search_removed_cap_key_still_uncaps_web_run_budget() {
    let rig = ProxyRig::new();
    for budget in [1024i64, 10000] {
        let mut v: Value = serde_json::from_str(ALPHA_SEARCH_REQ_WITH_HISTORY).unwrap();
        v["max_output_tokens"] = json!(budget);
        let client_body = v.to_string();

        let cfg_raw = serde_json::json!({
            "upstream": "http://placeholder-upstream.invalid",
            "max_retries": 0,
            "total_budget_s": 10,
            "noMaxTokenCap": false,
            "routes": [{
                "pattern": "gpt-5*",
                "model": "deepseek-flash",
                "claudeSearchThinking": "max"
            }]
        })
        .to_string();
        let cfg = p429_config::parse_config(cfg_raw.as_bytes())
            .expect("legacy config parses")
            .0;
        let (up_body, _out, _r) = run_alpha_search_lane(&rig, &cfg, &client_body).await;
        let up: Value = serde_json::from_str(&up_body).unwrap();
        assert_eq!(
            up["max_tokens"],
            json!(131072),
            "removed switch cannot restore legacy cap forwarding of web.run budget: {up}"
        );
        assert_eq!(
            up["output_config"]["effort"],
            json!("max"),
            "claudeSearchThinking still applies with legacy key present: {up}"
        );
    }
}
