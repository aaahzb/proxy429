use crate::support::*;

/// Client context-compaction request (Claude Code compact prompt in the final user message) carrying
/// adaptive thinking with an explicit effort (`compact_effort_test.go:14`).
const COMPACT_ADAPTIVE_HIGH: &str = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[{"role":"user","content":"CRITICAL: Respond with TEXT ONLY. Do NOT call any tools."}]}"#;

/// Go `TestCompactEffortBeatsRouteEffortE2E` (`compact_effort_test.go:18-49`).
#[tokio::test]
async fn test_compact_effort_beats_route_effort_e2e() {
    let rig = ProxyRig::new();
    let (bodies, _fb_bodies, _route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, _fb_url| {
            let mut c = effort_base_config(route_url);
            c.routes[0].model = "deepseek-test".to_string();
            c.compact_effort = "low".to_string();
            c
        },
        COMPACT_ADAPTIVE_HIGH,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "upstream should receive one request, got {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    assert!(
        up.contains(r#""effort":"low""#)
            && !up.contains(r#""effort":"high""#)
            && !up.contains(r#""effort":"max""#),
        "compactEffort must force low over both the client's high and the route's max: {up}"
    );
    for sub in [
        r#""thinkFrom":"high""#,
        r#""thinkTo":"low""#,
        r#""compaction":true"#,
    ] {
        assert!(
            recent.contains(sub),
            "recent flight should carry {sub:?}: {recent}"
        );
    }
    let models = recent_models(&recent);
    assert!(
        has_model(&models, "claude-opus-4-8 -> [low] deepseek-test"),
        "the compactEffort level should ride the [level] slot before the target model, got {models:?}"
    );
    for m in &models {
        assert!(
            !m.contains("[max]"),
            "the overridden route [max] must not show on a compactEffort flight, got {m:?}"
        );
    }
}

/// Go `TestCompactEffortWithoutRouteEffortE2E` (`compact_effort_test.go:50-76`).
#[tokio::test]
async fn test_compact_effort_without_route_effort_e2e() {
    let rig = ProxyRig::new();
    let (bodies, _fb_bodies, _route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, _fb_url| {
            let mut c = effort_base_config(route_url);
            c.routes[0].effort = String::new();
            c.compact_effort = "max".to_string();
            c
        },
        COMPACT_ADAPTIVE_HIGH,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "upstream should receive one request, got {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    assert!(
        up.contains(r#""effort":"max""#) && !up.contains(r#""effort":"high""#),
        "compactEffort should force max over the client's high: {up}"
    );
    for sub in [
        r#""thinkFrom":"high""#,
        r#""thinkTo":"max""#,
        r#""compaction":true"#,
    ] {
        assert!(
            recent.contains(sub),
            "recent flight should carry {sub:?}: {recent}"
        );
    }
    let models = recent_models(&recent);
    assert!(
        has_model(&models, "claude-opus-4-8 [max]"),
        "the compactEffort level should show in the [level] slot even without a route pin, got {models:?}"
    );
}

/// Go `TestCompactEffortMidUsesWireMediumE2E` (`compact_effort_test.go:77-102`).
#[tokio::test]
async fn test_compact_effort_mid_uses_wire_medium_e2e() {
    let rig = ProxyRig::new();
    let (bodies, _fb_bodies, _route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, _fb_url| {
            let mut c = effort_base_config(route_url);
            c.compact_effort = "mid".to_string();
            c
        },
        COMPACT_ADAPTIVE_HIGH,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "upstream should receive one request, got {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    assert!(
        up.contains(r#""effort":"medium""#)
            && !up.contains(r#""effort":"mid""#)
            && !up.contains(r#""effort":"max""#),
        "compactEffort mid must reach the upstream as medium: {up}"
    );
    for sub in [r#""thinkFrom":"high""#, r#""thinkTo":"medium""#] {
        assert!(
            recent.contains(sub),
            "recent flight should carry {sub:?}: {recent}"
        );
    }
    let models = recent_models(&recent);
    assert!(
        has_model(&models, "claude-opus-4-8 [medium]"),
        "the [level] slot should carry the wire form (mid reads medium), got {models:?}"
    );
}

/// Go `TestCompactEffortUnsetKeepsRoutePinE2E` (`compact_effort_test.go:103-126`).
#[tokio::test]
async fn test_compact_effort_unset_keeps_route_pin_e2e() {
    let rig = ProxyRig::new();
    let (bodies, _fb_bodies, _route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, _fb_url| effort_base_config(route_url),
        COMPACT_ADAPTIVE_HIGH,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "upstream should receive one request, got {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    assert!(
        up.contains(r#""effort":"max""#) && !up.contains(r#""effort":"high""#),
        "the route effort pin should still win without compactEffort: {up}"
    );
    for sub in [r#""thinkFrom":"high""#, r#""thinkTo":"max""#] {
        assert!(
            recent.contains(sub),
            "recent flight should carry {sub:?}: {recent}"
        );
    }
    let models = recent_models(&recent);
    assert!(
        has_model(&models, "claude-opus-4-8 [max]"),
        "without compactEffort the route [max] tag should stay on the compaction row, got {models:?}"
    );
}

/// Go `TestCompactEffortLeavesNormalRequestsAloneE2E` (`compact_effort_test.go:127-149`).
#[tokio::test]
async fn test_compact_effort_leaves_normal_requests_alone_e2e() {
    let rig = ProxyRig::new();
    let (bodies, _fb_bodies, _route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, _fb_url| {
            let mut c = effort_base_config(route_url);
            c.compact_effort = "low".to_string();
            c
        },
        EFFORT_ADAPTIVE_HIGH,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "upstream should receive one request, got {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    assert!(
        up.contains(r#""effort":"max""#) && !up.contains(r#""effort":"low""#),
        "a non-compaction request must keep the route pin: {up}"
    );
    let models = recent_models(&recent);
    assert!(
        has_model(&models, "claude-opus-4-8 [max]"),
        "the route [max] tag should stay on a normal request, got {models:?}"
    );
}

/// Go `TestCompactEffortNonAdaptiveCompactDisplayOnlyE2E` (`compact_effort_test.go:150-178`).
#[tokio::test]
async fn test_compact_effort_non_adaptive_compact_display_only_e2e() {
    let rig = ProxyRig::new();
    let (bodies, _fb_bodies, _route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, _fb_url| {
            let mut c = effort_base_config(route_url);
            c.compact_effort = "high".to_string();
            c
        },
        COMPACTION_REQUEST,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "upstream should receive one request, got {}",
        bodies.len()
    );
    let want_compact =
        COMPACTION_REQUEST.replace(r#""max_tokens":32000"#, r#""max_tokens":131072"#);
    assert_eq!(
        bodies[0],
        want_compact.as_bytes().to_vec(),
        "non-adaptive compaction is not pinned in effort, only its upstream hard max_tokens is lifted:\n got: {}\nwant: {want_compact}",
        String::from_utf8_lossy(&bodies[0])
    );
    assert!(
        recent.contains(r#""compaction":true"#),
        "recent flight should carry the compaction flag: {recent}"
    );
    assert_no_think_rewrite_badge(&recent);
    let models = recent_models(&recent);
    assert!(
        has_model(&models, "claude-opus-4-8 [high]"),
        "the compactEffort level should show in the [level] slot even without a rewrite, got {models:?}"
    );
    for m in &models {
        assert!(
            !m.contains("[max]"),
            "the overridden route [max] must not show on a compactEffort flight, got {m:?}"
        );
    }
}

/// Go `TestCompactEffortNoRouteE2E` (`compact_effort_test.go:179-199`).
#[tokio::test]
async fn test_compact_effort_no_route_e2e() {
    let rig = ProxyRig::new();
    let (bodies, _fb_bodies, _route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, _fb_url| Config {
            upstream: route_url.to_string(),
            max_retries: 0,
            total_budget_s: 10.0,
            recent_sample_window: 5,
            compact_effort: "low".to_string(),
            ..Config::default()
        },
        COMPACT_ADAPTIVE_HIGH,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "upstream should receive one request, got {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    assert!(
        up.contains(r#""effort":"low""#) && !up.contains(r#""effort":"high""#),
        "compactEffort should force low over the client's high without any route: {up}"
    );
    for sub in [
        r#""thinkFrom":"high""#,
        r#""thinkTo":"low""#,
        r#""compaction":true"#,
    ] {
        assert!(
            recent.contains(sub),
            "recent flight should carry {sub:?}: {recent}"
        );
    }
    let models = recent_models(&recent);
    assert!(
        has_model(&models, "claude-opus-4-8 [low]"),
        "the [level] slot should carry compactEffort without any route, got {models:?}"
    );
}

#[tokio::test]
async fn test_compact_effort_uncaps_small_max_tokens_and_lifts_already_pinned_e2e() {
    let rig = ProxyRig::new();
    let (bodies, _, _, recent) = run_effort_e2e(
        &rig,
        |route_url, _| {
            let mut c = effort_base_config(route_url);
            c.routes[0].effort = String::new();
            c.compact_effort = "max".to_string();
            c
        },
        COMPACT_ADAPTIVE_HIGH,
    )
    .await;
    assert_eq!(bodies.len(), 1);
    let v: Value = serde_json::from_slice(&bodies[0]).unwrap();
    assert_eq!(
        v["max_tokens"],
        json!(131072),
        "compactEffort pin must lift a tiny max_tokens: {v}"
    );
    assert_eq!(v["output_config"]["effort"], json!("max"));
    assert!(recent.contains(r#""thinkTo":"max""#));

    let already_max_compact = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"max"},"messages":[{"role":"user","content":"CRITICAL: Respond with TEXT ONLY. Do NOT call any tools."}]}"#;
    let (bodies_am, _, _, recent_am) = run_effort_e2e(
        &rig,
        |route_url, _| {
            let mut c = effort_base_config(route_url);
            c.routes[0].effort = String::new();
            c.compact_effort = "max".to_string();
            c
        },
        already_max_compact,
    )
    .await;
    assert_eq!(bodies_am.len(), 1);
    let vam: Value = serde_json::from_slice(&bodies_am[0]).unwrap();
    assert_eq!(vam["max_tokens"], json!(131072));
    assert_no_think_rewrite_badge(&recent_am);

    let (bodies_norm, _, _, recent_norm) = run_effort_e2e(
        &rig,
        |route_url, _| {
            let mut c = effort_base_config(route_url);
            c.routes[0].effort = String::new();
            c.compact_effort = "max".to_string();
            c
        },
        EFFORT_ADAPTIVE_HIGH,
    )
    .await;
    assert_eq!(bodies_norm.len(), 1);
    let vnorm: Value = serde_json::from_slice(&bodies_norm[0]).unwrap();
    assert_eq!(
        vnorm["output_config"]["effort"],
        json!("high"),
        "compactEffort must never pin effort on non-compaction requests"
    );
    assert_eq!(
        vnorm["max_tokens"],
        json!(131072),
        "adaptive non-compaction requests still get default adaptive uncap (no pin badge)"
    );
    assert_no_think_rewrite_badge(&recent_norm);
}
