use crate::common::*;
use crate::support::*;

const IMAGE_BODY: &str = r#"{"model":"claude-opus-4-8","messages":[{"role":"user","content":[{"type":"text","text":"look"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}"#;
const SEARCH_TOOL: &str = r#","tools":[{"type":"web_search"}]"#;

async fn spawn_capture_upstream() -> (RunningMockServer, Arc<Mutex<Option<Value>>>) {
    let got: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let g = got.clone();
    let upstream = spawn_sync_upstream(move |req| {
        *g.lock() = req.json();
        MockResp::sse(&test_sse_all_blocks())
    })
    .await;
    (upstream, got)
}

fn captured(got: &Arc<Mutex<Option<Value>>>) -> Value {
    got.lock().clone().unwrap_or(Value::Null)
}

/// Go `TestLazyApplyDirectSearchE2E` (`lazy_apply_e2e_test.go:20-39`).
#[tokio::test]
async fn test_lazy_apply_direct_search_e2e() {
    let rig = ProxyRig::new();
    let lazy = LazyApplyConfig {
        claude_search_thinking: "max".to_string(),
        claude_search_summary: "forceHigh".to_string(),
        ..Default::default()
    };
    let (_out, bodies, _route_called, recent) = run_search_e2e_full(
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
        Some(lazy),
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "upstream should receive one request, got {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    for sub in [
        "detailed comprehensive",
        r#""thinking":{"type":"adaptive"}"#,
        r#""effort":"max""#,
    ] {
        assert!(
            up.contains(sub),
            "lazyApply search fields should reach the upstream (missing {sub:?}): {up}"
        );
    }
    for sub in [
        r#""searchMarker":true"#,
        r#""searchLevel":"high""#,
        r#""thinkTo":"max""#,
    ] {
        assert!(
            recent.contains(sub),
            "recent flight badges should reflect lazyApply (missing {sub:?}): {recent}"
        );
    }
}

/// Go `TestLazyApplyFallbackSearchE2E` (`lazy_apply_e2e_test.go:44-72`).
#[tokio::test]
async fn test_lazy_apply_fallback_search_e2e() {
    let rig = ProxyRig::new();
    let lazy = LazyApplyConfig {
        claude_search_thinking: "max".to_string(),
        claude_search_summary: "forceHigh".to_string(),
        ..Default::default()
    };
    let (_out, bodies, _route_called, _recent) = run_search_e2e_full(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "ark-opus".to_string(),
            no_search: true,
            ..Default::default()
        },
        Some(SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            claude_search_thinking: "low".to_string(),
            claude_search_summary: "forceLow".to_string(),
            ..Default::default()
        }),
        false,
        &big_max_search_req(),
        Some(lazy.clone()),
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "fallback should receive one request, got {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    assert!(
        up.contains("detailed comprehensive") && up.contains(r#""effort":"max""#),
        "route inherited values should beat fallback locals: {up}"
    );

    // The same route with noLazyApply lets the fallback's explicit low policy apply.
    let rr = RouteRule {
        pattern: "claude-opus*".to_string(),
        api: "sk-route".to_string(),
        model: "ark-opus".to_string(),
        no_search: true,
        no_lazy_apply: true,
        ..Default::default()
    };
    let (_out2, bodies2, _route_called2, _recent2) = run_search_e2e_full(
        &rig,
        rr,
        Some(SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            claude_search_thinking: "low".to_string(),
            claude_search_summary: "forceLow".to_string(),
            ..Default::default()
        }),
        false,
        &big_max_search_req(),
        Some(lazy),
    )
    .await;
    assert_eq!(
        bodies2.len(),
        1,
        "fallback should receive one request, got {}",
        bodies2.len()
    );
    let up2 = String::from_utf8_lossy(&bodies2[0]).into_owned();
    assert!(
        up2.contains("short plaintext summary") && up2.contains(r#""effort":"low""#),
        "route noLazyApply should expose fallback locals: {up2}"
    );
}

/// Go `TestLazyApplyNoSearchFallbackE2E` (`lazy_apply_e2e_test.go:74-103`).
#[tokio::test]
async fn test_lazy_apply_no_search_fallback_e2e() {
    let rig = ProxyRig::new();
    let lazy = LazyApplyConfig {
        no_search: true,
        ..Default::default()
    };
    let (_out, bodies, route_called, _recent) = run_search_e2e_full(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "ark-opus".to_string(),
            ..Default::default()
        },
        Some(SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            ..Default::default()
        }),
        false,
        SEARCH_SUBAGENT_REQ,
        Some(lazy.clone()),
    )
    .await;
    assert!(
        !route_called,
        "lazy no_search should divert away from the route upstream"
    );
    assert_eq!(
        bodies.len(),
        1,
        "search_fallback should serve the request, got {} bodies",
        bodies.len()
    );

    // Explicit local false must stop inheritance; presence metadata is set directly because the
    // E2E helper takes a struct literal, where false would otherwise mean "unset".
    let rr = RouteRule {
        pattern: "claude-opus*".to_string(),
        api: "sk-route".to_string(),
        model: "ark-opus".to_string(),
        presence: presence_keys(&["no_search"]),
        ..Default::default()
    };
    let (_out2, bodies2, route_called2, _recent2) = run_search_e2e_full(
        &rig,
        rr,
        Some(SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            ..Default::default()
        }),
        false,
        SEARCH_SUBAGENT_REQ,
        Some(lazy),
    )
    .await;
    assert!(
        route_called2,
        "explicit no_search:false should keep the request on the route"
    );
    assert_eq!(
        bodies2.len(),
        0,
        "search_fallback should not be called, got {} bodies",
        bodies2.len()
    );
}

async fn run_text_only_multimodal_case(route: RouteRule, want_route: bool, want_fallback: bool) {
    let lazy = LazyApplyConfig {
        text_only: true,
        ..Default::default()
    };
    let route_hit = Arc::new(AtomicBool::new(false));
    let rh = route_hit.clone();
    let route_mock = spawn_sync_upstream(move |_req| {
        rh.store(true, Ordering::SeqCst);
        MockResp::new(200, b"data: [DONE]\n\n".to_vec())
            .with_header("Content-Type", "text/event-stream")
    })
    .await;
    let fallback_hit = Arc::new(AtomicBool::new(false));
    let fh = fallback_hit.clone();
    let fb_mock = spawn_sync_upstream(move |_req| {
        fh.store(true, Ordering::SeqCst);
        MockResp::new(200, b"data: [DONE]\n\n".to_vec())
            .with_header("Content-Type", "text/event-stream")
    })
    .await;

    let mut rr = route;
    rr.pattern = "claude-opus*".to_string();
    rr.url = route_mock.base_url.clone();
    rr.api = "sk-route".to_string();
    rr.model = "deepseek-V4-pro".to_string();

    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    rig.app.config.store(Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![rr],
        multimodal_fallback: Some(MultimodalRoute {
            url: fb_mock.base_url.clone(),
            api: "sk-mm".to_string(),
            model: "glm-4.5v".to_string(),
            ..Default::default()
        }),
        lazy_apply: Some(lazy),
        ..Default::default()
    });
    rig.app.recorder.stats.reset_sample_cap(5);
    let proxy = serve_handler(&rig.app).await;

    let _resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/messages"),
        &[("Content-Type", "application/json")],
        IMAGE_BODY.as_bytes(),
    )
    .await;

    let route_called = route_hit.load(Ordering::SeqCst);
    let fallback_called = fallback_hit.load(Ordering::SeqCst);
    assert_eq!(
        route_called, want_route,
        "routeCalled = {route_called}, want {want_route}"
    );
    assert_eq!(
        fallback_called, want_fallback,
        "fallbackCalled = {fallback_called}, want {want_fallback}"
    );
}

/// Go `TestLazyApplyTextOnlyMultimodalE2E/lazy_text_only_diverts` (`lazy_apply_e2e_test.go:104-179`).
#[tokio::test]
async fn test_lazy_apply_text_only_multimodal_e2e_lazy_text_only_diverts() {
    run_text_only_multimodal_case(RouteRule::default(), false, true).await;
}

/// Go `TestLazyApplyTextOnlyMultimodalE2E/local_false_stops_inheritance` (`lazy_apply_e2e_test.go:104-179`).
#[tokio::test]
async fn test_lazy_apply_text_only_multimodal_e2e_local_false_stops_inheritance() {
    run_text_only_multimodal_case(
        RouteRule {
            presence: presence_keys(&["text_only"]),
            ..Default::default()
        },
        true,
        false,
    )
    .await;
}

/// Go `TestLazyApplyTextOnlyMultimodalE2E/noLazyApply_stops_inheritance` (`lazy_apply_e2e_test.go:104-179`).
#[tokio::test]
async fn test_lazy_apply_text_only_multimodal_e2e_no_lazy_apply_stops_inheritance() {
    run_text_only_multimodal_case(
        RouteRule {
            no_lazy_apply: true,
            ..Default::default()
        },
        true,
        false,
    )
    .await;
}

async fn run_guard_case(
    route: RouteRule,
    fallback: Option<SearchRoute>,
    route_serves: bool,
    lazy: Option<LazyApplyConfig>,
    want_replace: bool,
) {
    let upstream = search_guard_upstream_sse("[]", SEARCH_GUARD_FABRICATED_ANSWER);
    let rig = ProxyRig::new();
    let got = run_search_guard_e2e(
        &rig,
        route,
        fallback,
        route_serves,
        SEARCH_SUBAGENT_REQ,
        200,
        "text/event-stream",
        &upstream,
        lazy,
    )
    .await;
    assert!(
        !got.route_called,
        "the no_search route upstream must not serve a fallback request"
    );
    let replaced = got.client.contains(SEARCH_GUARD_FIXED_TEXT);
    assert_eq!(
        replaced, want_replace,
        "replacement = {replaced}, want {want_replace}; client: {}",
        got.client
    );
    assert_ne!(
        got.client.contains(SEARCH_GUARD_FABRICATED_ANSWER),
        want_replace,
        "hard-answer leakage disagrees with replacement={want_replace}: {}",
        got.client
    );
}

/// Go `TestLazyApplyGuardE2E/lazy_arms_the_route_guard` (`lazy_apply_e2e_test.go:180-236`).
#[tokio::test]
async fn test_lazy_apply_guard_e2e_lazy_arms_the_route_guard() {
    let on = LazyApplyConfig {
        no_bullshit_on_empty_standalone_search: Some(true),
        ..Default::default()
    };
    run_guard_case(
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "kimi-for-coding".to_string(),
            ..Default::default()
        },
        None,
        true,
        Some(on),
        true,
    )
    .await;
}

/// Go `TestLazyApplyGuardE2E/route_noLazyApply_disarms_the_guard` (`lazy_apply_e2e_test.go:180-236`).
#[tokio::test]
async fn test_lazy_apply_guard_e2e_route_no_lazy_apply_disarms_the_guard() {
    let on = LazyApplyConfig {
        no_bullshit_on_empty_standalone_search: Some(true),
        ..Default::default()
    };
    run_guard_case(
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "kimi-for-coding".to_string(),
            no_lazy_apply: true,
            ..Default::default()
        },
        None,
        true,
        Some(on),
        false,
    )
    .await;
}

/// Go `TestLazyApplyGuardE2E/explicit_local_false_beats_lazy` (`lazy_apply_e2e_test.go:180-236`).
#[tokio::test]
async fn test_lazy_apply_guard_e2e_explicit_local_false_beats_lazy() {
    let on = LazyApplyConfig {
        no_bullshit_on_empty_standalone_search: Some(true),
        ..Default::default()
    };
    run_guard_case(
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "kimi-for-coding".to_string(),
            no_bullshit_on_empty_standalone_search: Some(false),
            ..Default::default()
        },
        None,
        true,
        Some(on),
        false,
    )
    .await;
}

/// Go `TestLazyApplyGuardE2E/fallback_lazy_layer_arms_the_fallback_lane` (`lazy_apply_e2e_test.go:180-236`).
#[tokio::test]
async fn test_lazy_apply_guard_e2e_fallback_lazy_layer_arms_the_fallback_lane() {
    let on = LazyApplyConfig {
        no_bullshit_on_empty_standalone_search: Some(true),
        ..Default::default()
    };
    run_guard_case(
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "ark-opus".to_string(),
            no_search: true,
            no_lazy_apply: true,
            ..Default::default()
        },
        Some(SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            ..Default::default()
        }),
        false,
        Some(on),
        true,
    )
    .await;
}

async fn run_classifier_case(
    config_json: &str,
    kind: ClassifierSource,
    want_mode: &str,
    want_rewritten: bool,
) {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let (c, _warns) =
        parse_config(config_json.as_bytes()).unwrap_or_else(|e| panic!("parse config: {e}"));
    rig.app.config.store(c.clone());
    let got_mode = classifier_thinking_mode_for(Some(&c), kind);
    assert_eq!(
        got_mode, want_mode,
        "classifierThinkingModeFor = {got_mode:?}, want {want_mode:?}"
    );
    let body = r#"{"model":"x","system":"You are a security monitor. Check this.","thinking":{"type":"enabled"},"max_tokens":1024}"#;
    let (out, rewritten) =
        test_internals::maybeRewriteClassifier(Some(&c), &rig.app.recorder.stats, body.as_bytes());
    assert_eq!(
        rewritten,
        want_rewritten,
        "rewritten = {rewritten}, want {want_rewritten} (out: {})",
        String::from_utf8_lossy(&out)
    );
    if want_rewritten {
        let parsed = parse_body(&out);
        let th_type = json_obj_str(parsed.get("thinking"), "type");
        assert_eq!(
            th_type,
            "disabled",
            "thinking={:?}, want disabled",
            parsed.get("thinking")
        );
    }
}

/// Go `TestLazyApplyClassifierE2E/cc_inherits_lazy_off` (`lazy_apply_e2e_test.go:237-298`).
#[tokio::test]
async fn test_lazy_apply_classifier_e2e_cc_inherits_lazy_off() {
    run_classifier_case(
        r#"{"upstream":"http://u","classifier_route":{"url":"http://c","api":"sk","model":"m"},"lazyApply":{"classifier_thinking_cc":"off"}}"#,
        ClassifierSource::Cc,
        "off",
        true,
    )
    .await;
}

/// Go `TestLazyApplyClassifierE2E/noLazyApply_disables_inheritance` (`lazy_apply_e2e_test.go:237-298`).
#[tokio::test]
async fn test_lazy_apply_classifier_e2e_no_lazy_apply_disables_inheritance() {
    run_classifier_case(
        r#"{"upstream":"http://u","classifier_route":{"url":"http://c","api":"sk","model":"m","noLazyApply":true},"lazyApply":{"classifier_thinking_cc":"off"}}"#,
        ClassifierSource::Cc,
        "",
        false,
    )
    .await;
}

/// Go `TestLazyApplyClassifierE2E/explicit_empty_cc_blocks_lazy_cc_and_falls_back_to_shared` (`lazy_apply_e2e_test.go:237-298`).
#[tokio::test]
async fn test_lazy_apply_classifier_e2e_explicit_empty_cc_blocks_lazy_cc_and_falls_back_to_shared()
{
    run_classifier_case(
        r#"{"upstream":"http://u","classifier_route":{"url":"http://c","api":"sk","model":"m","classifier_thinking_cc":""},"lazyApply":{"classifier_thinking":"off","classifier_thinking_cc":"low"}}"#,
        ClassifierSource::Cc,
        "off",
        true,
    )
    .await;
}

/// Go `TestLazyApplyClassifierE2E/lazy_per-source_beats_lazy_shared` (`lazy_apply_e2e_test.go:237-298`).
#[tokio::test]
async fn test_lazy_apply_classifier_e2e_lazy_per_source_beats_lazy_shared() {
    run_classifier_case(
        r#"{"upstream":"http://u","classifier_route":{"url":"http://c","api":"sk","model":"m"},"lazyApply":{"classifier_thinking":"off","classifier_thinking_codex":"low"}}"#,
        ClassifierSource::Codex,
        "low",
        true,
    )
    .await;
}

async fn run_responses_thinking_case(
    route: RouteRule,
    lazy: Option<LazyApplyConfig>,
    want_enabled: bool,
) {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let (mock, got) = spawn_capture_upstream().await;
    let mut rr = route;
    rr.pattern = "claude-opus*".to_string();
    rr.url = mock.base_url.clone();
    rr.model = "kimi-for-coding".to_string();
    rig.app.config.store(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![rr],
        lazy_apply: lazy,
        ..Default::default()
    });
    let proxy = serve_responses_lane(&rig.app).await;
    let _resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/responses"),
        &[("Content-Type", "application/json")],
        br#"{"model":"claude-opus-4-8","input":"hi","reasoning":{"effort":"high"}}"#,
    )
    .await;
    let got_val = captured(&got);
    let th = got_val.get("thinking");
    if want_enabled {
        assert_eq!(
            json_obj_str(th, "type"),
            "enabled",
            "thinking={th:?}, want enabled/131071 (uncapped theoretical budget max_tokens-1)"
        );
        assert_eq!(
            json_to_int64(th.and_then(|t| t.get("budget_tokens"))),
            131071,
            "thinking={th:?}, want enabled/131071 (uncapped theoretical budget max_tokens-1)"
        );
        assert!(
            got_val.get("output_config").map_or(true, |v| v.is_null()),
            "budget path should not send output_config: {:?}",
            got_val.get("output_config")
        );
    } else {
        assert_eq!(
            json_obj_str(th, "type"),
            "adaptive",
            "thinking={th:?} output_config={:?}, want adaptive/high",
            got_val.get("output_config")
        );
        assert_eq!(
            json_obj_str(got_val.get("output_config"), "effort"),
            "high",
            "thinking={th:?} output_config={:?}, want adaptive/high",
            got_val.get("output_config")
        );
    }
}

/// Go `TestLazyApplyResponsesThinkingE2E/auto_default_stays_adaptive` (`lazy_apply_e2e_test.go:303-369`).
#[tokio::test]
async fn test_lazy_apply_responses_thinking_e2e_auto_default_stays_adaptive() {
    run_responses_thinking_case(RouteRule::default(), None, false).await;
}

/// Go `TestLazyApplyResponsesThinkingE2E/lazy_budget_forces_enabled` (`lazy_apply_e2e_test.go:303-369`).
#[tokio::test]
async fn test_lazy_apply_responses_thinking_e2e_lazy_budget_forces_enabled() {
    run_responses_thinking_case(
        RouteRule::default(),
        Some(LazyApplyConfig {
            thinking: "budget".to_string(),
            ..Default::default()
        }),
        true,
    )
    .await;
}

/// Go `TestLazyApplyResponsesThinkingE2E/route_noLazyApply_restores_auto` (`lazy_apply_e2e_test.go:303-369`).
#[tokio::test]
async fn test_lazy_apply_responses_thinking_e2e_route_no_lazy_apply_restores_auto() {
    run_responses_thinking_case(
        RouteRule {
            no_lazy_apply: true,
            ..Default::default()
        },
        Some(LazyApplyConfig {
            thinking: "budget".to_string(),
            ..Default::default()
        }),
        false,
    )
    .await;
}

/// Go `TestLazyApplyResponsesThinkingE2E/local_auto_beats_lazy_budget` (`lazy_apply_e2e_test.go:303-369`).
#[tokio::test]
async fn test_lazy_apply_responses_thinking_e2e_local_auto_beats_lazy_budget() {
    run_responses_thinking_case(
        RouteRule {
            thinking: "auto".to_string(),
            ..Default::default()
        },
        Some(LazyApplyConfig {
            thinking: "budget".to_string(),
            ..Default::default()
        }),
        false,
    )
    .await;
}

async fn run_responses_convert_off2low_case(
    route: RouteRule,
    fast: Option<FastRoute>,
    lazy: Option<LazyApplyConfig>,
    want_translate: bool,
) {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let (mock, got) = spawn_capture_upstream().await;
    let mut route = route;
    route.pattern = "claude-opus*".to_string();
    route.url = mock.base_url.clone();
    route.model = "kimi-for-coding".to_string();
    let fast = fast.map(|mut f| {
        f.url = mock.base_url.clone();
        f
    });
    let fast_present = fast.is_some();
    rig.app.config.store(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![route],
        fast_route: fast,
        lazy_apply: lazy,
        ..Default::default()
    });
    let proxy = serve_responses_lane(&rig.app).await;
    let model = if fast_present {
        "fast_route"
    } else {
        "claude-opus-4-8"
    };
    let body = format!(r#"{{"model":"{model}","input":"hi","reasoning":{{"effort":"none"}}}}"#);
    let _resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/responses"),
        &[("Content-Type", "application/json")],
        body.as_bytes(),
    )
    .await;
    let got_val = captured(&got);
    let th = got_val.get("thinking");
    let got_type = json_obj_str(th, "type");
    if want_translate {
        // Adaptive route models upgrade a disabled request to adaptive thinking; budget models (fast_route)
        // get the low floor. Either shape proves convertOff2Low reached the translation layer.
        let budget_ok = got_type == "enabled"
            && json_to_int64(th.and_then(|t| t.get("budget_tokens"))) == 131071;
        assert!(
            got_type == "adaptive" || budget_ok,
            "thinking={th:?}, want adaptive or enabled/131071"
        );
    } else {
        assert!(
            got_type != "adaptive" && got_type != "enabled",
            "client effort none should stay off without convertOff2Low: {th:?}"
        );
    }
}

/// Go `TestLazyApplyResponsesConvertOff2LowE2E/client_off_stays_off` (`lazy_apply_e2e_test.go:370-448`).
#[tokio::test]
async fn test_lazy_apply_responses_convert_off2low_e2e_client_off_stays_off() {
    run_responses_convert_off2low_case(RouteRule::default(), None, None, false).await;
}

/// Go `TestLazyApplyResponsesConvertOff2LowE2E/route_inherits_lazy_translate` (`lazy_apply_e2e_test.go:370-448`).
#[tokio::test]
async fn test_lazy_apply_responses_convert_off2low_e2e_route_inherits_lazy_translate() {
    run_responses_convert_off2low_case(
        RouteRule::default(),
        None,
        Some(LazyApplyConfig {
            convert_off2low: "translate".to_string(),
            ..Default::default()
        }),
        true,
    )
    .await;
}

/// Go `TestLazyApplyResponsesConvertOff2LowE2E/route_noLazyApply_keeps_off` (`lazy_apply_e2e_test.go:370-448`).
#[tokio::test]
async fn test_lazy_apply_responses_convert_off2low_e2e_route_no_lazy_apply_keeps_off() {
    run_responses_convert_off2low_case(
        RouteRule {
            no_lazy_apply: true,
            ..Default::default()
        },
        None,
        Some(LazyApplyConfig {
            convert_off2low: "translate".to_string(),
            ..Default::default()
        }),
        false,
    )
    .await;
}

/// Go `TestLazyApplyResponsesConvertOff2LowE2E/fast_route_inherits_lazy_translate` (`lazy_apply_e2e_test.go:370-448`).
#[tokio::test]
async fn test_lazy_apply_responses_convert_off2low_e2e_fast_route_inherits_lazy_translate() {
    run_responses_convert_off2low_case(
        RouteRule::default(),
        Some(FastRoute {
            model: "k3-256k".to_string(),
            ..Default::default()
        }),
        Some(LazyApplyConfig {
            convert_off2low: "translate".to_string(),
            ..Default::default()
        }),
        true,
    )
    .await;
}

/// Go `TestLazyApplyResponsesConvertOff2LowE2E/fast_route_noLazyApply_keeps_off` (`lazy_apply_e2e_test.go:370-448`).
#[tokio::test]
async fn test_lazy_apply_responses_convert_off2low_e2e_fast_route_no_lazy_apply_keeps_off() {
    run_responses_convert_off2low_case(
        RouteRule::default(),
        Some(FastRoute {
            model: "k3-256k".to_string(),
            no_lazy_apply: true,
            ..Default::default()
        }),
        Some(LazyApplyConfig {
            convert_off2low: "translate".to_string(),
            ..Default::default()
        }),
        false,
    )
    .await;
}

async fn run_fallback_thinking_case(
    route: RouteRule,
    sf_thinking: &str,
    lazy: Option<LazyApplyConfig>,
    tools: &str,
    want_enabled: bool,
) {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let (mock, got) = spawn_capture_upstream().await;
    let mut rr = route;
    rr.pattern = "claude-opus*".to_string();
    rr.url = mock.base_url.clone();
    rr.model = "kimi-for-coding".to_string();
    let sf = SearchRoute {
        url: mock.base_url.clone(),
        api: "sk-sf".to_string(),
        model: "ark-search".to_string(),
        thinking: sf_thinking.to_string(),
        ..Default::default()
    };
    rig.app.config.store(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![rr],
        search_fallback: Some(sf),
        lazy_apply: lazy,
        ..Default::default()
    });
    let proxy = serve_responses_lane(&rig.app).await;
    let body = [
        r#"{"model":"claude-opus-4-8","input":"hi","reasoning":{"effort":"high"}"#,
        tools,
        "}",
    ]
    .concat();
    let _resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/responses"),
        &[("Content-Type", "application/json")],
        body.as_bytes(),
    )
    .await;
    let got_val = captured(&got);
    let th = got_val.get("thinking");
    if want_enabled {
        assert_eq!(
            json_obj_str(th, "type"),
            "enabled",
            "thinking={th:?}, want enabled/131071 (uncapped theoretical budget max_tokens-1)"
        );
        assert_eq!(
            json_to_int64(th.and_then(|t| t.get("budget_tokens"))),
            131071,
            "thinking={th:?}, want enabled/131071 (uncapped theoretical budget max_tokens-1)"
        );
    } else {
        assert_eq!(
            json_obj_str(th, "type"),
            "adaptive",
            "thinking={th:?} output_config={:?}, want adaptive/high",
            got_val.get("output_config")
        );
        assert_eq!(
            json_obj_str(got_val.get("output_config"), "effort"),
            "high",
            "thinking={th:?} output_config={:?}, want adaptive/high",
            got_val.get("output_config")
        );
    }
}

/// Go `TestLazyApplyResponsesFallbackThinkingE2E/fallback_thinking_beats_the_hit_route's` (`lazy_apply_e2e_test.go:449-553`).
#[tokio::test]
async fn test_lazy_apply_responses_fallback_thinking_e2e_fallback_thinking_beats_the_hit_routes() {
    run_fallback_thinking_case(
        RouteRule {
            no_search: true,
            thinking: "budget".to_string(),
            ..Default::default()
        },
        "adaptive",
        None,
        SEARCH_TOOL,
        false,
    )
    .await;
}

/// Go `TestLazyApplyResponsesFallbackThinkingE2E/fallback_local_beats_lazy` (`lazy_apply_e2e_test.go:449-553`).
#[tokio::test]
async fn test_lazy_apply_responses_fallback_thinking_e2e_fallback_local_beats_lazy() {
    run_fallback_thinking_case(
        RouteRule {
            no_search: true,
            ..Default::default()
        },
        "adaptive",
        Some(LazyApplyConfig {
            thinking: "budget".to_string(),
            ..Default::default()
        }),
        SEARCH_TOOL,
        false,
    )
    .await;
}

/// Go `TestLazyApplyResponsesFallbackThinkingE2E/fallback_inherits_lazy` (`lazy_apply_e2e_test.go:449-553`).
#[tokio::test]
async fn test_lazy_apply_responses_fallback_thinking_e2e_fallback_inherits_lazy() {
    run_fallback_thinking_case(
        RouteRule {
            no_search: true,
            ..Default::default()
        },
        "",
        Some(LazyApplyConfig {
            thinking: "budget".to_string(),
            ..Default::default()
        }),
        SEARCH_TOOL,
        true,
    )
    .await;
}

/// Go `TestLazyApplyResponsesFallbackThinkingE2E/no_diversion_keeps_the_route_shape` (`lazy_apply_e2e_test.go:449-553`).
#[tokio::test]
async fn test_lazy_apply_responses_fallback_thinking_e2e_no_diversion_keeps_the_route_shape() {
    run_fallback_thinking_case(
        RouteRule {
            no_search: true,
            thinking: "budget".to_string(),
            ..Default::default()
        },
        "adaptive",
        None,
        "",
        true,
    )
    .await;
}

/// Go `TestLazyApplyResponsesFallbackThinkingE2E/search-capable_route_keeps_the_route_shape` (`lazy_apply_e2e_test.go:449-553`).
#[tokio::test]
async fn test_lazy_apply_responses_fallback_thinking_e2e_search_capable_route_keeps_the_route_shape(
) {
    run_fallback_thinking_case(
        RouteRule {
            thinking: "budget".to_string(),
            ..Default::default()
        },
        "adaptive",
        None,
        SEARCH_TOOL,
        true,
    )
    .await;
}

async fn post_expect_200(proxy: &RunningServer, body: &str) -> RespOut {
    let resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/messages"),
        &[("Content-Type", "application/json")],
        body.as_bytes(),
    )
    .await;
    assert_eq!(
        resp.status, 200,
        "status = {}, want 200 (an empty url after lazyApply means no reroute, not a missing upstream)",
        resp.status
    );
    resp
}

/// Go `TestLazyApplyEmptyConnectionURLE2E` (`lazy_apply_e2e_test.go:554-646`).
#[tokio::test]
async fn test_lazy_apply_empty_connection_url_e2e() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let def_auths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let def_models: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let da = def_auths.clone();
    let dm = def_models.clone();
    let def_mock = spawn_sync_upstream(move |req| {
        let body = req.json().unwrap_or(Value::Null);
        let model = body
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        da.lock().push(req.header("authorization").to_string());
        dm.lock().push(model);
        MockResp::sse(&test_sse_all_blocks())
    })
    .await;
    let lazy_hits = Arc::new(AtomicUsize::new(0));
    let lh = lazy_hits.clone();
    let lazy_mock = spawn_sync_upstream(move |_req| {
        lh.fetch_add(1, Ordering::SeqCst);
        MockResp::status(200)
    })
    .await;

    let cfg_text = format!(
        r#"{{
        "upstream": "{up}",
        "max_retries": 0,
        "total_budget_s": 10,
        "lazyApply": {{"url": "{lazy}", "api": "sk-lazy", "model": "deepseek-flash"}},
        "routes": [{{"pattern": "claude-*", "url": "", "no_search": true, "text_only": true}}],
        "classifier_route": {{"url": "", "classifier_thinking_cc": "off"}},
        "fast_route": {{"url": ""}},
        "search_fallback": {{"url": ""}},
        "multimodal_fallback": {{"url": ""}}
    }}"#,
        up = def_mock.base_url,
        lazy = lazy_mock.base_url
    );
    let (c, _warns) =
        parse_config(cfg_text.as_bytes()).unwrap_or_else(|e| panic!("parse config: {e}"));
    rig.app.config.store(c);
    let proxy = serve_handler(&rig.app).await;

    let resp = post_expect_200(
        &proxy,
        r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    let got_header = resp.header("anthropic-fast-output-tokens-remaining");
    assert_eq!(
        got_header, "",
        "url-less fast_route must not advertise fast availability, got header {got_header:?}"
    );
    post_expect_200(
        &proxy,
        r#"{"model":"claude-sonnet-5","max_tokens":64,"stream":true,"system":"You are a security monitor. Check this.","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    post_expect_200(
        &proxy,
        r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"speed":"fast","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    post_expect_200(&proxy, SEARCH_SUBAGENT_REQ).await;
    post_expect_200(
        &proxy,
        r#"{"model":"claude-opus-4-8","stream":true,"max_tokens":64,"messages":[{"role":"user","content":[{"type":"text","text":"look"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}"#,
    )
    .await;

    let lazy_hits = lazy_hits.load(Ordering::SeqCst);
    assert_eq!(
        lazy_hits, 0,
        "explicit empty urls must never reach the lazyApply upstream, got {lazy_hits} hits"
    );
    let auths = def_auths.lock().clone();
    let models = def_models.lock().clone();
    assert_eq!(
        auths.len(),
        5,
        "default upstream hits = {}, want 5 (plain route, classifier, fast, search, image all degrade to the route)",
        auths.len()
    );
    for (i, a) in auths.iter().enumerate() {
        assert_eq!(
            a, "Bearer sk-lazy",
            "hit {i} Authorization = {a:?}, want the inherited api"
        );
    }
    for (i, m) in models.iter().enumerate() {
        assert_eq!(
            m, "deepseek-flash",
            "hit {i} model = {m:?}, want the inherited model rewrite"
        );
    }
}

/// Go `TestLazyApplyConnectionE2E` (`lazy_apply_e2e_test.go:647-716`).
#[tokio::test]
async fn test_lazy_apply_connection_e2e() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let auths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let models: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let au = auths.clone();
    let mo = models.clone();
    let mock = spawn_sync_upstream(move |req| {
        let body = req.json().unwrap_or(Value::Null);
        let model = body
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        au.lock().push(req.header("authorization").to_string());
        mo.lock().push(model);
        MockResp::sse(&test_sse_all_blocks())
    })
    .await;

    let cfg_text = format!(
        r#"{{
        "upstream": "http://no-default.example.com",
        "vars": {{"U": "{url}", "K": "sk-lazy", "M": "deepseek-flash"}},
        "max_retries": 0,
        "total_budget_s": 10,
        "lazyApply": {{"url": "$U", "api": "$K", "model": "$M"}},
        "routes": [{{"pattern": "claude-opus*", "effort": "max"}}],
        "classifier_route": {{"classifier_thinking_cc": "off"}},
        "fast_route": {{}}
    }}"#,
        url = mock.base_url
    );
    let (c, _warns) =
        parse_config(cfg_text.as_bytes()).unwrap_or_else(|e| panic!("parse config: {e}"));
    rig.app.config.store(c);
    let proxy = serve_handler(&rig.app).await;

    for body in [
        r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
        r#"{"model":"claude-sonnet-5","max_tokens":64,"stream":true,"system":"You are a security monitor. Check this.","messages":[{"role":"user","content":"hi"}]}"#,
        r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"speed":"fast","messages":[{"role":"user","content":"hi"}]}"#,
    ] {
        let resp = http_client_call(
            "POST",
            &proxy.endpoint("/v1/messages"),
            &[("Content-Type", "application/json")],
            body.as_bytes(),
        )
        .await;
        assert_eq!(
            resp.status, 200,
            "status = {}, want 200 (body: {body})",
            resp.status
        );
    }

    let auths = auths.lock().clone();
    let models = models.lock().clone();
    assert_eq!(
        auths.len(),
        3,
        "upstream hits = {}, want 3 (route + classifier + fast all inherit the lazyApply url)",
        auths.len()
    );
    for (i, a) in auths.iter().enumerate() {
        assert_eq!(
            a, "Bearer sk-lazy",
            "hit {i} Authorization = {a:?}, want the inherited api"
        );
    }
    for (i, m) in models.iter().enumerate() {
        assert_eq!(
            m, "deepseek-flash",
            "hit {i} model = {m:?}, want the inherited model rewrite"
        );
    }
}
