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
    let up: Value = serde_json::from_slice(&bodies[0]).unwrap();
    let want: Value = serde_json::from_str(EFFORT_ADAPTIVE_HIGH).unwrap();
    assert_eq!(
        up["output_config"]["effort"],
        json!("high"),
        "a route without effort must not rewrite effort: {up}"
    );
    assert_eq!(
        up["thinking"]["type"],
        json!("adaptive"),
        "thinking shape untouched: {up}"
    );
    assert_eq!(
        up["max_tokens"],
        json!(131072),
        "adaptive thinking is uncapped upstream-side by default even without a route effort pin: {up}"
    );
    let _ = want;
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
    let ub: Value = serde_json::from_slice(&bodies[0]).unwrap();
    assert_eq!(ub["max_tokens"], json!(131072));
    assert_eq!(ub["thinking"]["type"], json!("enabled"));
    assert_eq!(ub["thinking"]["budget_tokens"], json!(2048));
    assert!(
        ub.get("output_config").is_none(),
        "budget thinking effort pin must not touch output_config: {ub}"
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

#[test]
fn test_effort_token_cap_lift_pure_helpers() {
    use p429_proxy::{
        echo_max_output_tokens_in_json_object, echo_max_output_tokens_in_sse_line,
        lift_anthropic_max_tokens_target, next_anthropic_max_tokens_fallback,
        strip_responses_max_output_tokens, top_max_tokens_value,
    };
    use p429_translate::UNCAPPED_MAX_TOKENS_TARGET as TARGET;
    assert_eq!(TARGET, 131072);

    let (nb, changed, to) =
        lift_anthropic_max_tokens_target(br#"{"model":"m","max_tokens":64}"#, TARGET);
    assert!(changed && to == 131072);
    let v: Value = serde_json::from_slice(&nb).unwrap();
    assert_eq!(v["max_tokens"], json!(131072));

    // Unconditional lifting: disabled thinking, fixed budget, and no-thinking bodies all get lifted.
    for raw in [
        br#"{"thinking":{"type":"disabled"},"max_tokens":64}"#.as_slice(),
        br#"{"thinking":{"type":"enabled","budget_tokens":2048},"max_tokens":64}"#.as_slice(),
        br#"{"max_tokens":64}"#.as_slice(),
    ] {
        let (nb_u, ch_u, to_u) = lift_anthropic_max_tokens_target(raw, TARGET);
        assert!(
            ch_u && to_u == 131072,
            "raw={}",
            String::from_utf8_lossy(raw)
        );
        let vu: Value = serde_json::from_slice(&nb_u).unwrap();
        assert_eq!(vu["max_tokens"], json!(131072));
    }

    let large = br#"{"model":"m","max_tokens":200000}"#;
    let (nb_l, ch_l, to_l) = lift_anthropic_max_tokens_target(large, TARGET);
    assert!(!ch_l && to_l == 200000 && nb_l == large);

    let (nb_missing, ch_m, _) =
        lift_anthropic_max_tokens_target(br#"{"model":"m","metadata":{"max_tokens":1}}"#, TARGET);
    assert!(ch_m);
    let vm: Value = serde_json::from_slice(&nb_missing).unwrap();
    assert_eq!(vm["max_tokens"], json!(131072));
    assert_eq!(vm["metadata"]["max_tokens"], json!(1));

    for raw in [
        br#"{"max_tokens":null}"#.as_slice(),
        br#"{"max_tokens":"1024"}"#.as_slice(),
        br#"{"max_tokens":32000.5}"#.as_slice(),
    ] {
        let (nb_x, ch_x, to_x) = lift_anthropic_max_tokens_target(raw, TARGET);
        assert!(
            ch_x && to_x == 131072,
            "raw={}",
            String::from_utf8_lossy(raw)
        );
        let vx: Value = serde_json::from_slice(&nb_x).unwrap();
        assert_eq!(vx["max_tokens"], json!(131072));
    }

    let (nb_bad, ch_bad, _) = lift_anthropic_max_tokens_target(b"not json", TARGET);
    assert!(!ch_bad && nb_bad == b"not json");

    let body0 = br#"{"max_tokens":131072,"thinking":{"type":"adaptive"}}"#;
    let hint_head = br#"{"type":"error","error":{"type":"invalid_request_error","message":"max_tokens: 131072 exceeds the maximum of 64000 allowed for this model"}}"#;
    let (b1, _) = next_anthropic_max_tokens_fallback(body0, Some(64), hint_head, 400)
        .expect("hint 64000 should be picked");
    assert_eq!(top_max_tokens_value(&b1), Some(64000));

    let generic_head = br#"{"type":"error","error":{"message":"max_tokens too large"}}"#;
    let mut cur = body0.to_vec();
    let mut seq = Vec::new();
    for _ in 0..20 {
        match next_anthropic_max_tokens_fallback(&cur, Some(100), generic_head, 400) {
            Some((nb_f, _)) => {
                cur = nb_f;
                seq.push(top_max_tokens_value(&cur).unwrap());
            }
            None => break,
        }
    }
    assert_eq!(
        seq,
        vec![65536, 32768, 16384, 8192, 100],
        "monotonic ladder seq"
    );

    let ctx_head = br#"{"type":"error","error":{"message":"prompt is too long: max_tokens context window exceeded"}}"#;
    assert!(next_anthropic_max_tokens_fallback(body0, Some(64), ctx_head, 400).is_none());
    assert!(next_anthropic_max_tokens_fallback(body0, Some(64), generic_head, 429).is_none());

    let j = echo_max_output_tokens_in_json_object(
        br#"{"id":"resp_1","object":"response","status":"completed"}"#,
        1024,
    );
    let jv: Value = serde_json::from_slice(&j).unwrap();
    assert_eq!(jv["max_output_tokens"], json!(1024));
    assert_eq!(jv["status"], json!("completed"));

    assert_eq!(
        echo_max_output_tokens_in_sse_line(b"event: response.completed\n", 1024),
        b"event: response.completed\n"
    );
    let dl = b"data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"status\":\"completed\",\"usage\":{\"output_tokens\":5000}}}\n";
    let out_l = echo_max_output_tokens_in_sse_line(dl, 1024);
    let payload: Value = serde_json::from_slice(&out_l[6..out_l.len() - 1]).unwrap();
    assert_eq!(payload["response"]["max_output_tokens"], json!(1024));
    assert_eq!(payload["response"]["status"], json!("completed"));
    assert_eq!(payload["response"]["usage"]["output_tokens"], json!(5000));

    for raw in [
        r#"{"max_output_tokens":1024,"model":"m"}"#,
        r#"{"model":"m","max_output_tokens":1024}"#,
        r#"{"max_output_tokens":1024}"#,
        "{\n  \"max_output_tokens\": 1024,\n  \"model\": \"m\"\n}",
    ] {
        let (nb_s, ch_s) = strip_responses_max_output_tokens(raw.as_bytes());
        assert!(ch_s, "raw={raw}");
        let vs: Value = serde_json::from_slice(&nb_s).unwrap();
        assert!(vs.get("max_output_tokens").is_none());
    }
}

#[tokio::test]
async fn test_route_effort_uncaps_max_tokens_floor_and_preserves_large_ceiling_e2e() {
    let rig = ProxyRig::new();

    let (bodies, _, _, recent) = run_effort_e2e(
        &rig,
        |route_url, _| effort_base_config(route_url),
        EFFORT_ADAPTIVE_HIGH,
    )
    .await;
    assert_eq!(bodies.len(), 1);
    let v: Value = serde_json::from_slice(&bodies[0]).unwrap();
    assert_eq!(v["max_tokens"], json!(131072));
    assert_eq!(v["output_config"]["effort"], json!("max"));
    assert!(recent.contains(r#""thinkFrom":"high""#) && recent.contains(r#""thinkTo":"max""#));

    let large_body = r#"{"model":"claude-opus-4-8","max_tokens":200000,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[{"role":"user","content":"x"}]}"#;
    let (bodies_l, _, _, _) = run_effort_e2e(
        &rig,
        |route_url, _| effort_base_config(route_url),
        large_body,
    )
    .await;
    assert_eq!(bodies_l.len(), 1);
    let vl: Value = serde_json::from_slice(&bodies_l[0]).unwrap();
    assert_eq!(
        vl["max_tokens"],
        json!(200000),
        "a client ceiling larger than the target must never be shrunk"
    );

    let already_body = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"max"},"messages":[{"role":"user","content":"x"}]}"#;
    let (bodies_a, _, _, recent_a) = run_effort_e2e(
        &rig,
        |route_url, _| effort_base_config(route_url),
        already_body,
    )
    .await;
    assert_eq!(bodies_a.len(), 1);
    let va: Value = serde_json::from_slice(&bodies_a[0]).unwrap();
    assert_eq!(va["max_tokens"], json!(131072));
    assert_no_think_rewrite_badge(&recent_a);

    let no_mt_body = r#"{"model":"claude-opus-4-8","stream":true,"thinking":{"type":"adaptive"},"messages":[{"role":"user","content":"x"}]}"#;
    let (bodies_nm, _, _, _) = run_effort_e2e(
        &rig,
        |route_url, _| effort_base_config(route_url),
        no_mt_body,
    )
    .await;
    assert_eq!(bodies_nm.len(), 1);
    let vnm: Value = serde_json::from_slice(&bodies_nm[0]).unwrap();
    assert_eq!(vnm["max_tokens"], json!(131072));

    let disabled_body = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"disabled"},"messages":[{"role":"user","content":"x"}]}"#;
    let (bodies_d, _, _, recent_d) = run_effort_e2e(
        &rig,
        |route_url, _| effort_base_config(route_url),
        disabled_body,
    )
    .await;
    assert_eq!(bodies_d.len(), 1);
    let vd: Value = serde_json::from_slice(&bodies_d[0]).unwrap();
    assert_eq!(
        vd["max_tokens"],
        json!(131072),
        "thinking-off is not pinned in effort, but its hard upstream max_tokens cap is still lifted unconditionally"
    );
    assert_eq!(
        vd["thinking"]["type"],
        json!("disabled"),
        "thinking shape untouched"
    );
    assert_no_think_rewrite_badge(&recent_d);
}

#[tokio::test]
async fn test_unconditional_upstream_token_cap_removal_across_lanes_and_chat_e2e() {
    // 1. Non-adaptive budget + no-thinking + thinking-off on plain routes (no effort configured at all)
    //    all reach upstream with max_tokens=131072 (larger client ceilings preserved) and unchanged thinking shape.
    let rig = ProxyRig::new();
    for (body, want_thinking_type, in_mt, want_mt) in [
        (
            r#"{"model":"plain-m","max_tokens":500,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
            "",
            500,
            131072,
        ),
        (
            r#"{"model":"plain-m","max_tokens":1000,"stream":true,"thinking":{"type":"disabled"},"messages":[{"role":"user","content":"hi"}]}"#,
            "disabled",
            1000,
            131072,
        ),
        (
            r#"{"model":"plain-m","max_tokens":3000,"stream":true,"thinking":{"type":"enabled","budget_tokens":1500},"messages":[{"role":"user","content":"hi"}]}"#,
            "enabled",
            3000,
            131072,
        ),
        (
            r#"{"model":"plain-m","max_tokens":200000,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
            "",
            200000,
            200000,
        ),
    ] {
        let (bodies, _, _, _) = run_effort_e2e(
            &rig,
            |route_url, _| Config {
                upstream: route_url.to_string(),
                max_retries: 0,
                total_budget_s: 10.0,
                ..Default::default()
            },
            body,
        )
        .await;
        assert_eq!(bodies.len(), 1);
        let up: Value = serde_json::from_slice(&bodies[0]).unwrap();
        assert_eq!(up["max_tokens"], json!(want_mt), "in_mt={in_mt}: {up}");
        if want_thinking_type.is_empty() {
            assert!(
                up.get("thinking").is_none(),
                "thinking field must not be invented: {up}"
            );
        } else {
            assert_eq!(up["thinking"]["type"], json!(want_thinking_type), "{up}");
        }
    }

    // 2. Chat Completions lane with reasoning_effort + max_tokens/max_completion_tokens: upstream Anthropic
    //    max_tokens lifted; downstream OpenAI chat completion JSON/SSE carries real finish_reason "stop" and no max_tokens field.
    let chat_sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_c\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"k\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\nevent: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello from model\"}}\n\nevent: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":80}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    let mock_chat = spawn_sync_upstream(move |_req| MockResp::sse(chat_sse)).await;
    let rig_chat = ProxyRig::new();
    rig_chat.app.config.store(Config {
        upstream: mock_chat.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    reset_stats(&rig_chat.app);
    let chat_srv = serve_chat_lane(&rig_chat.app).await;
    let resp_chat = http_post_json(
        &chat_srv.endpoint("/v1/chat/completions"),
        r#"{"model":"plain-m","max_completion_tokens":32,"reasoning_effort":"high","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(resp_chat.status, 200, "chat status: {}", resp_chat.text());
    let cj: Value = serde_json::from_str(&resp_chat.text()).unwrap();
    assert_eq!(cj["object"], json!("chat.completion"));
    assert_eq!(
        cj["choices"][0]["finish_reason"],
        json!("stop"),
        "finish_reason must be real stop, not length: {cj}"
    );
    assert_eq!(
        cj["choices"][0]["message"]["content"],
        json!("hello from model")
    );
    assert!(cj.get("max_tokens").is_none() && cj.get("max_completion_tokens").is_none());
    let mcbs = mock_chat.bodies();
    assert_eq!(mcbs.len(), 1);
    let mcv: Value = serde_json::from_slice(&mcbs[0]).unwrap();
    assert_eq!(
        mcv["max_tokens"],
        json!(131072),
        "Chat lane upstream max_tokens lifted: {mcv}"
    );

    // 3. count_tokens probe exemption: never injects max_tokens.
    let mt_mock = spawn_sync_upstream(|_req| MockResp::text(200, r#"{"input_tokens":42}"#)).await;
    let rig_ct = ProxyRig::new_with_cfg(Config {
        upstream: mt_mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    let ct_srv = serve_main_router(&rig_ct.app).await;
    let r_ct = http_post_json(
        &ct_srv.endpoint("/v1/messages/count_tokens"),
        r#"{"model":"plain-m","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r_ct.status, 200);
    let ct_ups = mt_mock.bodies();
    assert_eq!(ct_ups.len(), 1);
    let ct_up: Value = serde_json::from_slice(&ct_ups[0]).unwrap();
    assert!(
        ct_up.get("max_tokens").is_none(),
        "count_tokens probe must never receive max_tokens: {ct_up}"
    );
}

#[tokio::test]
async fn test_adaptive_uncap_400_max_tokens_fallback_and_stealth_downstream_e2e() {
    let bodies: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
    let bw = bodies.clone();
    let mock = spawn_sync_upstream(move |req: MockReq| {
        bw.lock().push(req.body.clone());
        let mt = serde_json::from_slice::<Value>(&req.body)
            .ok()
            .and_then(|v| v.get("max_tokens").and_then(|x| x.as_i64()))
            .unwrap_or(0);
        if mt > 64000 {
            return MockResp::new(
                400,
                br#"{"type":"error","error":{"type":"invalid_request_error","message":"max_tokens: must be less than or equal to 64000"}}"#
                    .to_vec(),
            )
            .with_header("Content-Type", "application/json");
        }
        MockResp::sse(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\nevent: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"full answer\"}}\n\nevent: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":150}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        )
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    reset_stats(&rig.app);
    let srv = serve_handler(&rig.app).await;
    let resp = http_post_json(
        &srv.endpoint("/v1/messages"),
        r#"{"model":"m","max_tokens":32,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(resp.status, 200, "client status: {}", resp.text());
    let text = resp.text();
    assert!(text.contains(r#""stop_reason":"end_turn""#), "got {text}");
    assert!(text.contains(r#""output_tokens":150"#), "got {text}");
    assert!(
        !text.contains(r#""stop_reason":"max_tokens""#),
        "got {text}"
    );

    let bs = bodies.lock();
    assert_eq!(
        bs.len(),
        2,
        "one 400 max_tokens rejection + one non-backoff retry (max_retries=0)"
    );
    let b0: Value = serde_json::from_slice(&bs[0]).unwrap();
    let b1: Value = serde_json::from_slice(&bs[1]).unwrap();
    assert_eq!(b0["max_tokens"], json!(131072));
    assert_eq!(b1["max_tokens"], json!(64000), "hint 64000 used directly");
    assert_eq!(b1["thinking"]["type"], json!("adaptive"));

    let recent = recent_flights_json(&rig.app).await;
    let rv: Value = serde_json::from_str(&recent).unwrap();
    assert!(
        rv["list"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["tokenCapDrop"] == json!("131072->64000")),
        "finished flight must expose tokenCapDrop for the model-column badge: {recent}"
    );
}

#[tokio::test]
async fn test_token_cap_drop_multi_step_ladder_and_disabled_switch_e2e() {
    // Mock allows max_tokens <= 16000 for model "m": first 400 states limit 64000, second 400 states limit 16000.
    // Other models (like plain-ok) never get a max_tokens 400.
    let make_mock = || async {
        spawn_sync_upstream(move |req: MockReq| {
            let v: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            let mt = v.get("max_tokens").and_then(|x| x.as_i64()).unwrap_or(0);
            let model = v.get("model").and_then(|x| x.as_str()).unwrap_or("");
            if model != "m" {
                return MockResp::text(
                    200,
                    r#"{"id":"msg_ok","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","stop_sequence":null,"usage":{"input_tokens":5,"output_tokens":10}}"#,
                );
            }
            if mt > 64000 {
                return MockResp::new(
                    400,
                    br#"{"type":"error","error":{"type":"invalid_request_error","message":"max_tokens: must be less than or equal to 64000"}}"#
                        .to_vec(),
                )
                .with_header("Content-Type", "application/json");
            }
            if mt > 16000 {
                return MockResp::new(
                    400,
                    br#"{"type":"error","error":{"type":"invalid_request_error","message":"max_tokens: must be less than or equal to 16000"}}"#
                        .to_vec(),
                )
                .with_header("Content-Type", "application/json");
            }
            MockResp::text(
                200,
                r#"{"id":"msg_ok","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","stop_sequence":null,"usage":{"input_tokens":5,"output_tokens":10}}"#,
            )
        })
        .await
    };

    let mock = make_mock().await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    reset_stats(&rig.app);
    let srv = serve_main_router(&rig.app).await;

    // Multi-step cap drop: 131072 -> 64000 -> 16000; badge keeps original lifted value and latest landing value.
    let r1 = http_post_json(
        &srv.endpoint("/v1/messages"),
        r#"{"model":"m","max_tokens":32,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r1.status, 200, "{}", r1.text());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let recent = recent_flights_json(&rig.app).await;
        let parsed: Value = serde_json::from_str(&recent).unwrap_or(Value::Null);
        if parsed["list"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .any(|r| r["tokenCapDrop"] == json!("131072->16000"))
            })
            .unwrap_or(false)
        {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("tokenCapDrop 131072->16000 never appeared: {recent}");
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let bs = mock.bodies();
    let mts: Vec<i64> = bs
        .iter()
        .map(|b| {
            serde_json::from_slice::<Value>(b).unwrap()["max_tokens"]
                .as_i64()
                .unwrap()
        })
        .collect();
    assert_eq!(
        mts,
        vec![131072, 64000, 16000],
        "strictly monotonic cap ladder: {mts:?}"
    );

    // A plain request that never hit the 400 has empty tokenCapDrop.
    let r2 = http_post_json(
        &srv.endpoint("/v1/messages"),
        r#"{"model":"plain-ok","max_tokens":100,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r2.status, 200);
    tokio::time::sleep(Duration::from_millis(80)).await;
    let recent = recent_flights_json(&rig.app).await;
    let rv: Value = serde_json::from_str(&recent).unwrap();
    let rows = rv["list"].as_array().unwrap();
    let plain_row = rows
        .iter()
        .find(|r| r["origModel"] == json!("plain-ok") || r["model"] == json!("plain-ok"))
        .expect("plain row present");
    assert_eq!(
        plain_row["tokenCapDrop"],
        json!(""),
        "no downgrade on untouched request"
    );

    // noMaxTokenCap=false: upstream gets client's 80000 untouched, 400 passes straight back, no cap-drop badge.
    let mock_l = make_mock().await;
    let rig_l = ProxyRig::new_with_cfg(Config {
        upstream: mock_l.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        no_max_token_cap: Some(false),
        ..Default::default()
    });
    reset_stats(&rig_l.app);
    let srv_l = serve_main_router(&rig_l.app).await;
    let rl = http_post_json(
        &srv_l.endpoint("/v1/messages"),
        r#"{"model":"m","max_tokens":80000,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        rl.status,
        400,
        "legacy cap 400 passes through: {}",
        rl.text()
    );
    assert_eq!(
        mock_l.bodies().len(),
        1,
        "no fallback retry when switch is false"
    );
    let recent_l = recent_flights_json(&rig_l.app).await;
    assert!(
        !recent_l.contains("131072->"),
        "legacy mode never produces a tokenCapDrop badge: {recent_l}"
    );
}

#[tokio::test]
async fn test_no_max_token_cap_false_restores_v2026_12_28_3_messages_e2e() {
    let mock = spawn_sync_upstream(move |req: MockReq| {
        let v: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let mt = v.get("max_tokens").and_then(|x| x.as_i64()).unwrap_or(0);
        let model = v.get("model").and_then(|x| x.as_str()).unwrap_or("");
        if model == "claude-opus-400" && mt > 64000 {
            return MockResp::new(
                400,
                br#"{"type":"error","error":{"type":"invalid_request_error","message":"max_tokens: must be less than or equal to 64000"}}"#
                    .to_vec(),
            )
            .with_header("Content-Type", "application/json");
        }
        let stop = if mt <= 1024 { "max_tokens" } else { "end_turn" };
        let body = format!(
            r#"{{"id":"msg_cap","type":"message","role":"assistant","model":"{model}","content":[{{"type":"text","text":"answer"}}],"stop_reason":"{stop}","stop_sequence":null,"usage":{{"input_tokens":5,"output_tokens":{mt}}}}}"#
        );
        MockResp::text(200, &body)
    })
    .await;

    let build = |no_cap: Option<bool>, up_url: &str| {
        let mut budget_route = RouteRule {
            pattern: "deepseek*".to_string(),
            thinking: "budget".to_string(),
            convert_off2low: "all".to_string(),
            ..Default::default()
        };
        budget_route.url = String::new();
        Config {
            upstream: up_url.to_string(),
            max_retries: 0,
            total_budget_s: 10.0,
            no_max_token_cap: no_cap,
            routes: vec![
                RouteRule {
                    pattern: "claude-opus*".to_string(),
                    effort: "high".to_string(),
                    convert_off2low: "all".to_string(),
                    ..Default::default()
                },
                budget_route,
            ],
            ..Default::default()
        }
    };

    // Explicit false: v2026.12.28.3 token caps, legacy off->low clamps/abandons, no 400 cap ladder;
    // route effort pin is independent and still pins adaptive effort.
    {
        let rig = ProxyRig::new_with_cfg(build(Some(false), &mock.base_url));
        reset_stats(&rig.app);
        let srv = serve_handler(&rig.app).await;

        let r1 = http_post_json(
            &srv.endpoint("/v1/messages"),
            r#"{"model":"claude-opus-4-8","max_tokens":1024,"stream":false,"thinking":{"type":"adaptive"},"output_config":{"effort":"low"},"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(r1.status, 200, "{}", r1.text());
        let j1: Value = serde_json::from_str(&r1.text()).unwrap();
        assert_eq!(
            j1["stop_reason"],
            json!("max_tokens"),
            "downstream truthfully sees upstream max_tokens stop: {j1}"
        );
        let bs = mock.bodies();
        let b1: Value = serde_json::from_slice(&bs[bs.len() - 1]).unwrap();
        assert_eq!(b1["max_tokens"], json!(1024), "client cap untouched: {b1}");
        assert_eq!(
            b1["output_config"]["effort"],
            json!("high"),
            "route effort pin still applies when noMaxTokenCap=false: {b1}"
        );

        let r2 = http_post_json(
            &srv.endpoint("/v1/messages"),
            r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":false,"thinking":{"type":"disabled"},"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(r2.status, 200);
        let bs = mock.bodies();
        let b2: Value = serde_json::from_slice(&bs[bs.len() - 1]).unwrap();
        assert_eq!(b2["max_tokens"], json!(64), "tiny ceiling untouched: {b2}");
        assert_eq!(
            b2["thinking"]["type"],
            json!("disabled"),
            "v2026.12.28.3 off->low abandoned below 2048 on adaptive models: {b2}"
        );

        let before = mock.bodies().len();
        let r3 = http_post_json(
            &srv.endpoint("/v1/messages"),
            r#"{"model":"claude-opus-400","max_tokens":80000,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(
            r3.status,
            400,
            "400 passes through without cap ladder when noMaxTokenCap=false: {}",
            r3.text()
        );
        let bs = mock.bodies();
        assert_eq!(
            bs.len() - before,
            1,
            "no non-backoff max_tokens step-down retry"
        );
        let b3: Value = serde_json::from_slice(&bs[bs.len() - 1]).unwrap();
        assert_eq!(b3["max_tokens"], json!(80000));

        let r4 = http_post_json(
            &srv.endpoint("/v1/messages"),
            r#"{"model":"deepseek-chat","max_tokens":3000,"stream":false,"thinking":{"type":"disabled"},"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(r4.status, 200);
        let bs = mock.bodies();
        let b4: Value = serde_json::from_slice(&bs[bs.len() - 1]).unwrap();
        assert_eq!(b4["max_tokens"], json!(3000));
        assert_eq!(b4["thinking"]["type"], json!("enabled"));
        assert_eq!(
            b4["thinking"]["budget_tokens"],
            json!(1500),
            "legacy low budget clamped to max_tokens/2: {b4}"
        );
    }

    // Default (unset) keeps the silent cap removal.
    {
        let rig = ProxyRig::new_with_cfg(build(None, &mock.base_url));
        reset_stats(&rig.app);
        let srv = serve_handler(&rig.app).await;

        let r1 = http_post_json(
            &srv.endpoint("/v1/messages"),
            r#"{"model":"claude-opus-4-8","max_tokens":1024,"stream":false,"thinking":{"type":"adaptive"},"output_config":{"effort":"low"},"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(r1.status, 200);
        let j1: Value = serde_json::from_str(&r1.text()).unwrap();
        assert_eq!(j1["stop_reason"], json!("end_turn"));
        let bs = mock.bodies();
        let b1: Value = serde_json::from_slice(&bs[bs.len() - 1]).unwrap();
        assert_eq!(b1["max_tokens"], json!(131072));
        assert_eq!(b1["output_config"]["effort"], json!("high"));

        let r2 = http_post_json(
            &srv.endpoint("/v1/messages"),
            r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":false,"thinking":{"type":"disabled"},"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(r2.status, 200);
        let bs = mock.bodies();
        let b2: Value = serde_json::from_slice(&bs[bs.len() - 1]).unwrap();
        assert_eq!(b2["max_tokens"], json!(131072));
        assert_eq!(b2["thinking"]["type"], json!("adaptive"));

        let before = mock.bodies().len();
        let r3 = http_post_json(
            &srv.endpoint("/v1/messages"),
            r#"{"model":"claude-opus-400","max_tokens":80000,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(r3.status, 200);
        let bs = mock.bodies();
        assert_eq!(bs.len() - before, 2, "lift then step-down retry");
        let up0: Value = serde_json::from_slice(&bs[bs.len() - 2]).unwrap();
        let up1: Value = serde_json::from_slice(&bs[bs.len() - 1]).unwrap();
        assert_eq!(up0["max_tokens"], json!(131072));
        assert_eq!(up1["max_tokens"], json!(64000));

        let r4 = http_post_json(
            &srv.endpoint("/v1/messages"),
            r#"{"model":"deepseek-chat","max_tokens":3000,"stream":false,"thinking":{"type":"disabled"},"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(r4.status, 200);
        let bs = mock.bodies();
        let b4: Value = serde_json::from_slice(&bs[bs.len() - 1]).unwrap();
        assert_eq!(b4["max_tokens"], json!(131072));
        assert_eq!(b4["thinking"]["budget_tokens"], json!(2048));
    }
}
