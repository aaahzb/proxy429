use crate::support::*;

fn check_force_adaptive_effort(
    body: &str,
    effort: &str,
    want_changed: bool,
    want_level: &str,
    want_contains: &[&str],
    want_absent: &[&str],
) {
    let (out, level, changed) = test_internals::forceAdaptiveEffort(body.as_bytes(), effort);
    assert_eq!(
        changed,
        want_changed,
        "changed = {changed}, want {want_changed} (out: {})",
        String::from_utf8_lossy(&out)
    );
    assert_eq!(level, want_level, "level = {level:?}, want {want_level:?}");
    if !changed {
        assert_eq!(
            out,
            body.as_bytes(),
            "an untouched body must stay byte-identical, got {}",
            String::from_utf8_lossy(&out)
        );
        return;
    }
    let s = String::from_utf8_lossy(&out);
    for sub in want_contains {
        assert!(s.contains(sub), "missing {sub:?}: {s}");
    }
    for sub in want_absent {
        assert!(!s.contains(sub), "must not contain {sub:?}: {s}");
    }
    let parsed: Result<serde_json::Map<String, Value>, _> = serde_json::from_slice(&out);
    assert!(
        parsed.is_ok(),
        "rewritten body is not valid JSON: {}",
        parsed.err().map(|e| e.to_string()).unwrap_or_default()
    );
}

macro_rules! force_adaptive_case {
    ($name:ident, $body:expr, $effort:expr, $changed:expr, $level:expr, [$($c:expr),*], [$($a:expr),*]) => {
        #[test]
        fn $name() {
            check_force_adaptive_effort(
                $body,
                $effort,
                $changed,
                $level,
                &[$($c),*],
                &[$($a),*],
            );
        }
    };
}

force_adaptive_case!(
    test_force_adaptive_effort_replaces_the_carried_effort_in_place,
    r#"{"model":"M","thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[]}"#,
    "low",
    true,
    "low",
    [r#""effort":"low""#, r#""thinking":{"type":"adaptive"}"#],
    [r#""effort":"high""#]
);
force_adaptive_case!(
    test_force_adaptive_effort_appends_output_config_when_absent,
    r#"{"model":"M","thinking":{"type":"adaptive"},"messages":[]}"#,
    "low",
    true,
    "low",
    [r#""effort":"low""#],
    []
);
force_adaptive_case!(
    test_force_adaptive_effort_already_at_the_target_level_is_a_no_op_that_still_reports_the_level,
    r#"{"model":"M","thinking":{"type":"adaptive"},"output_config":{"effort":"max"},"messages":[]}"#,
    "max",
    false,
    "max",
    [],
    []
);
force_adaptive_case!(
    test_force_adaptive_effort_mid_target_equals_a_medium_body,
    r#"{"model":"M","thinking":{"type":"adaptive"},"output_config":{"effort":"medium"},"messages":[]}"#,
    "mid",
    false,
    "medium",
    [],
    []
);
force_adaptive_case!(
    test_force_adaptive_effort_medium_body_is_raised_to_high,
    r#"{"model":"M","thinking":{"type":"adaptive"},"output_config":{"effort":"medium"},"messages":[]}"#,
    "high",
    true,
    "high",
    [r#""effort":"high""#],
    [r#""effort":"medium""#]
);
force_adaptive_case!(
    test_force_adaptive_effort_mid_target_is_written_upstream_as_medium,
    r#"{"model":"M","thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[]}"#,
    "mid",
    true,
    "medium",
    [r#""effort":"medium""#],
    [r#""effort":"high""#, r#""effort":"mid""#]
);
force_adaptive_case!(
    test_force_adaptive_effort_enabled_budget_passes_through,
    r#"{"model":"M","thinking":{"type":"enabled","budget_tokens":2048},"messages":[]}"#,
    "max",
    false,
    "",
    [],
    []
);
force_adaptive_case!(
    test_force_adaptive_effort_disabled_passes_through,
    r#"{"model":"M","thinking":{"type":"disabled"},"messages":[]}"#,
    "max",
    false,
    "",
    [],
    []
);
force_adaptive_case!(
    test_force_adaptive_effort_no_thinking_passes_through,
    r#"{"model":"M","messages":[]}"#,
    "max",
    false,
    "",
    [],
    []
);
force_adaptive_case!(
    test_force_adaptive_effort_null_thinking_passes_through,
    r#"{"model":"M","thinking":null,"output_config":{"effort":"high"},"messages":[]}"#,
    "max",
    false,
    "",
    [],
    []
);
force_adaptive_case!(
    test_force_adaptive_effort_stray_adaptive_string_inside_a_budget_thinking_object_is_not_adaptive,
    r#"{"model":"M","thinking":{"type":"enabled","budget_tokens":2048,"note":"adaptive"},"messages":[]}"#,
    "max",
    false,
    "",
    [],
    []
);
force_adaptive_case!(
    test_force_adaptive_effort_adaptive_mentioned_in_messages_never_decides,
    r#"{"model":"M","thinking":{"type":"enabled","budget_tokens":2048},"messages":[{"role":"user","content":"please set thinking to adaptive"}]}"#,
    "max",
    false,
    "",
    [],
    []
);
force_adaptive_case!(
    test_force_adaptive_effort_empty_effort_never_touches_the_body,
    r#"{"model":"M","thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[]}"#,
    "",
    false,
    "",
    [],
    []
);
force_adaptive_case!(
    test_force_adaptive_effort_unknown_level_never_touches_the_body,
    r#"{"model":"M","thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[]}"#,
    "bogus",
    false,
    "",
    [],
    []
);
force_adaptive_case!(
    test_force_adaptive_effort_malformed_json_passes_through,
    r#"{"thinking":{"type":"adaptive"}"#,
    "low",
    false,
    "",
    [],
    []
);

// TestRouteEffortForcesAdaptiveE2E locks the handler wiring: the route-level effort pin rewrites an adaptive
// request's effort whatever the client sent, and the recent flight carries the [from->to] badge fields from
// the pre-rewrite value to the level actually written.
#[tokio::test]
async fn test_route_effort_forces_adaptive_e2e() {
    let rig = ProxyRig::new();
    let (bodies, _fb_bodies, _route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, _| effort_base_config(route_url),
        EFFORT_ADAPTIVE_HIGH,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "upstream should receive one request, got {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]);
    assert!(
        up.contains(r#""effort":"max""#) && !up.contains(r#""effort":"high""#),
        "route effort should force max over the client's high: {up}"
    );
    assert!(
        up.contains(r#""thinking":{"type":"adaptive"}"#),
        "thinking shape must stay adaptive: {up}"
    );
    for sub in [r#""thinkFrom":"high""#, r#""thinkTo":"max""#] {
        assert!(
            recent.contains(sub),
            "recent flight should carry {sub:?}: {recent}"
        );
    }
}

// TestRouteWithoutEffortLeavesBodyAloneE2E locks the opt-out: a route without effort forwards the client's
// bytes untouched and shows no rewrite badge.
#[tokio::test]
async fn test_route_without_effort_leaves_body_alone_e2e() {
    let rig = ProxyRig::new();
    let (bodies, _fb_bodies, _route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, _| {
            let mut c = effort_base_config(route_url);
            c.routes[0].effort = String::new();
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
    assert_eq!(
        bodies[0],
        EFFORT_ADAPTIVE_HIGH.as_bytes(),
        "a route without effort must not touch the body:\n got: {}\nwant: {}",
        String::from_utf8_lossy(&bodies[0]),
        EFFORT_ADAPTIVE_HIGH
    );
    assert_no_think_rewrite_badge(&recent);
}

// TestRouteEffortLeavesBudgetShapeAloneE2E locks the adaptive-only gate: an enabled+budget body passes through
// byte-identical even on a route with an effort pin.
#[tokio::test]
async fn test_route_effort_leaves_budget_shape_alone_e2e() {
    let rig = ProxyRig::new();
    let (bodies, _fb_bodies, _route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, _| effort_base_config(route_url),
        EFFORT_BUDGET_BODY,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "upstream should receive one request, got {}",
        bodies.len()
    );
    assert_eq!(
        bodies[0],
        EFFORT_BUDGET_BODY.as_bytes(),
        "budget thinking must pass through untouched:\n got: {}\nwant: {}",
        String::from_utf8_lossy(&bodies[0]),
        EFFORT_BUDGET_BODY
    );
    assert_no_think_rewrite_badge(&recent);
}

// TestRouteEffortNotAppliedAfterSearchFallbackE2E locks the capture site: a request diverted to search_fallback
// never inherits the hit route's effort pin (the fallback is the route that actually serves it).
#[tokio::test]
async fn test_route_effort_not_applied_after_search_fallback_e2e() {
    let rig = ProxyRig::new();
    let (route_bodies, fb_bodies, route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, fb_url| {
            let mut c = effort_base_config(route_url);
            c.routes[0].no_search = true;
            c.search_fallback = Some(SearchRoute {
                url: fb_url.to_string(),
                api: "sk-sf".to_string(),
                ..Default::default()
            });
            c
        },
        EFFORT_SEARCH_BODY,
    )
    .await;
    assert!(
        !route_called && route_bodies.is_empty(),
        "the no_search route upstream must not be hit, got {} bodies",
        route_bodies.len()
    );
    assert_eq!(
        fb_bodies.len(),
        1,
        "search_fallback should receive one request, got {}",
        fb_bodies.len()
    );
    let up = String::from_utf8_lossy(&fb_bodies[0]);
    assert!(
        up.contains(r#""effort":"high""#) && !up.contains(r#""effort":"max""#),
        "the hit route's effort pin must not apply after a search fallback: {up}"
    );
    assert_no_think_rewrite_badge(&recent);
}

// TestSearchRewriteWinsOverRouteEffortE2E locks the rewrite precedence on one request: the route effort pin runs
// first, then the search sub-agent thinking rewrite owns both the final body and the badge — the API column reads
// [max->low] (the pin's value being the prior state), and the upstream receives the search level.
#[tokio::test]
async fn test_search_rewrite_wins_over_route_effort_e2e() {
    let rig = ProxyRig::new();
    let (bodies, _fb_bodies, _route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, _| {
            let mut c = effort_base_config(route_url);
            c.routes[0].claude_search_thinking = "low".to_string();
            c
        },
        EFFORT_SEARCH_MARKER,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "upstream should receive one request, got {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]);
    assert!(
        up.contains(r#""effort":"low""#) && !up.contains(r#""effort":"max""#),
        "the search thinking rewrite must win over the route effort pin: {up}"
    );
    for sub in [r#""thinkFrom":"max""#, r#""thinkTo":"low""#] {
        assert!(
            recent.contains(sub),
            "the badge must show the last rewrite [max->low], missing {sub:?}: {recent}"
        );
    }
}

// TestRouteEffortSkipsStealthUpgradeE2E locks the convertOff2Low precedence: on the translated port the quiet
// off->low upgrade has already rewritten an explicit thinking-off body into adaptive+low before the pin point
// (n2lMode stealth in ctx), and the polluting "off at max" outcome is exactly what must not happen — the pin
// leaves the upgrade body alone so both ports agree on low.
#[tokio::test]
async fn test_route_effort_skips_stealth_upgrade_e2e() {
    let bodies: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
    let b_w = bodies.clone();
    let mock = spawn_sync_upstream(move |req: MockReq| {
        b_w.lock().push(req.body.clone());
        MockResp::sse(&test_sse_all_blocks())
    })
    .await;
    let rig = ProxyRig::new_with_cfg(effort_base_config(&mock.base_url));
    rig.reset_stats();

    // Stand in for the Responses translation port: serve the request through the real handler with the stealth
    // upgrade marker on the context, exactly as the translate entry point leaves it.
    let next = main_next_handler(&rig.app);
    let proxy = serve_custom_handler(&rig.app, move |mut req: ProxyRequest| {
        let next = next.clone();
        async move {
            req.meta.n2l = N2LMode::Stealth;
            next(req).await
        }
    })
    .await;
    let resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/messages"),
        &[("Content-Type", "application/json")],
        EFFORT_STEALTH_LOW.as_bytes(),
    )
    .await;
    drop(resp);

    let recent =
        poll_recent_flights_until(&rig.app, |s| s.contains(r#""model":"claude-opus-4-8"#), 100)
            .await;
    let bs = bodies.lock().clone();
    assert_eq!(
        bs.len(),
        1,
        "upstream should receive one request, got {}",
        bs.len()
    );
    let up = String::from_utf8_lossy(&bs[0]);
    assert!(
        up.contains(r#""effort":"low""#) && !up.contains(r#""effort":"max""#),
        "the stealth off->low upgrade owns its level; the route pin must not override it: {up}"
    );
    assert_no_think_rewrite_badge(&recent);
}

// TestRouteEffortShownInModelColumnE2E locks the model-column display: a route with effort shows [level] before
// the target model (appended when the model is not rewritten), whether or not the body-side rewrite applied, and
// the level is the wire form (mid shows as medium). The API column's [from->to] badge stays rewrite-only.
#[tokio::test]
async fn test_route_effort_shown_in_model_column_e2e_rewritten_model() {
    let rig = ProxyRig::new();
    let (_bodies, _fb_bodies, _route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, _| {
            let mut c = effort_base_config(route_url);
            c.routes[0].model = "deepseek-test".to_string();
            c.routes[0].effort = "mid".to_string();
            c
        },
        EFFORT_ADAPTIVE_HIGH,
    )
    .await;
    let models = recent_models(&recent);
    assert!(
        has_model(&models, "claude-opus-4-8 -> [medium] deepseek-test"),
        "model column should read {:?}, got {:?}",
        "claude-opus-4-8 -> [medium] deepseek-test",
        models
    );
    for sub in [r#""thinkFrom":"high""#, r#""thinkTo":"medium""#] {
        assert!(
            recent.contains(sub),
            "recent flight should carry {sub:?}: {recent}"
        );
    }
}

#[tokio::test]
async fn test_route_effort_shown_in_model_column_e2e_model_kept() {
    let rig = ProxyRig::new();
    let (_bodies, _fb_bodies, _route_called, recent) = run_effort_e2e(
        &rig,
        |route_url, _| effort_base_config(route_url),
        EFFORT_BUDGET_BODY,
    )
    .await;
    let models = recent_models(&recent);
    assert!(
        has_model(&models, "claude-opus-4-8 [max]"),
        "model column should append [max] when no model rewrite happened, got {:?}",
        models
    );
    assert_no_think_rewrite_badge(&recent);
}
