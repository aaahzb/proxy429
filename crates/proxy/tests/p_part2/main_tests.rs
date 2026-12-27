use crate::support::*;

fn parse_config_ok(data: &str) -> Config {
    match p429_config::parse_config(data.as_bytes()) {
        Ok((c, _warns)) => c,
        Err(e) => panic!("parseConfig: {e}"),
    }
}

fn parse_config_err(data: &str) -> String {
    match p429_config::parse_config(data.as_bytes()) {
        Ok(_) => panic!("parseConfig unexpectedly succeeded for {data}"),
        Err(e) => e.to_string(),
    }
}

fn classifier_config(mode: Option<&str>) -> Config {
    Config {
        classifier_route: mode.map(|m| ClassifierRoute {
            classifier_thinking: m.to_string(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[derive(Clone, Default)]
struct SeenCall {
    called: bool,
    model: String,
    auth: String,
}

// sawDeltaUsage flag: set only by a message_delta carrying usage (real usage split arriving);
// message_start / other events don't set it. Aggregate stats rely on this flag to count only complete responses.
#[test]
fn test_parse_sse_stats_delta_usage_marker() {
    let stats = LiveStats::default();
    let mut last = 0i64;
    let mut last_in = 0i64;
    let mut last_cr = 0i64;
    let mut last_cc = 0i64;
    let mut saw = false;
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_start","message":{"usage":{"input_tokens":2899,"cache_read_input_tokens":0,"output_tokens":1}}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    assert!(!saw, "message_start 不应置 sawDeltaUsage");
    parse_sse_stats_go(
        &stats,
        br#"data: {"type":"message_delta","usage":{"input_tokens":0,"cache_read_input_tokens":2899,"output_tokens":16}}"#,
        &mut last,
        &mut last_in,
        &mut last_cr,
        &mut last_cc,
        &mut saw,
    );
    assert!(saw, "带 usage 的 message_delta 应置 sawDeltaUsage");
}

#[test]
fn test_parse_non_stream_usage() {
    // Anthropic non-streaming (classifier response)
    let (inp, cr, cc, out, ok) = parse_non_stream_usage_go(
        br#"{"type":"message","content":[{"type":"text","text":"x"}],"usage":{"input_tokens":143,"cache_read_input_tokens":61568,"cache_creation_input_tokens":7,"output_tokens":5}}"#,
    );
    assert!(
        ok && inp == 143 && cr == 61568 && cc == 7 && out == 5,
        "anthropic: ok={ok} in={inp} cr={cr} cc={cc} out={out} want 143/61568/7/5"
    );
    // OpenAI style (prompt_tokens/completion_tokens, no cache_*)
    let (inp, cr, cc, out, ok) = parse_non_stream_usage_go(
        br#"{"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":50}}"#,
    );
    assert!(
        ok && inp == 100 && cr == 0 && cc == 0 && out == 50,
        "openai: ok={ok} in={inp} cr={cr} cc={cc} out={out} want 100/0/0/50"
    );
    // No usage field
    let (_, _, _, _, ok) = parse_non_stream_usage_go(br#"{"foo":"bar"}"#);
    assert!(!ok, "no usage: should return ok=false");
    // Non-JSON
    let (_, _, _, _, ok) = parse_non_stream_usage_go(b"not json");
    assert!(!ok, "non-json: should return ok=false");
}

#[test]
fn test_human_num() {
    let cases: [(i64, &str); 6] = [
        (0, "0"),
        (999, "999"),
        (1234, "1.2k"),
        (1500, "1.5k"),
        (1000000, "1.00M"),
        (2500000, "2.50M"),
    ];
    for (input, want) in cases {
        let got = human_num(input);
        assert_eq!(got, want, "humanNum({input})={got:?} want {want:?}");
    }
}

#[test]
fn test_human_bytes() {
    let cases: [(i64, &str); 6] = [
        (0, "0B"),
        (512, "512B"),
        (1024, "1.0KB"),
        (2048, "2.0KB"),
        (1024 * 1024, "1.00MB"),
        (1_572_864, "1.50MB"),
    ];
    for (input, want) in cases {
        let got = human_bytes(input);
        assert_eq!(got, want, "humanBytes({input})={got:?} want {want:?}");
    }
}

// TestHeatSlotRotation pins the 15-minute ring semantics: slots are keyed by absolute unix/900 slot number,
// and writing a position whose stored slot number is stale (48h later lands on the same position) zeroes it first.
#[test]
fn test_heat_slot_rotation() {
    let rig = ProxyRig::new();
    let heat = &rig.app.recorder.heat;
    heat.reset_for_test();

    let t0: i64 = 900 * 200000; // arbitrary slot-aligned instant
    heat.add(t0, 3, 100, 200, 10, 20);
    heat.add(t0, 2, 50, 60, 5, 5);
    let got = heat.at(t0);
    assert_eq!(
        got,
        [5, 150, 260, 15, 25],
        "同一槽累计={got:?}, want [5 150 260 15 25]"
    );
    // Same ring position 192 slots (48h) later: the stale entry must be zeroed before recording.
    let later = t0 + (HEAT_SLOTS as i64) * 15 * 60;
    heat.add(later, 1, 7, 8, 0, 0);
    let got = heat.at(later);
    assert_eq!(
        got,
        [1, 7, 8, 0, 0],
        "过期槽未清零: {got:?}, want [1 7 8 0 0]"
    );
    let got = heat.at(t0);
    assert_eq!(got, [0, 0, 0, 0, 0], "旧槽仍可读: {got:?}, want 全零");
}

// TestHeatPersistenceRoundTrip pins heatmap.dat persistence: saved slots reload into the ring, and slots
// older than the 48h window are dropped on load.
#[test]
fn test_heat_persistence_round_trip() {
    let rig = ProxyRig::new();
    let heat = &rig.app.recorder.heat;
    heat.reset_for_test();

    let now = unix_secs_now();
    let recent = now - 30 * 60;
    heat.add(recent, 4, 200, 300, 40, 60);
    heat.add(now, 1, 2, 3, 4, 5);
    heat.save().unwrap_or_else(|e| panic!("heatSave: {e}"));
    heat.reset_for_test();
    heat.load(now).unwrap_or_else(|e| panic!("heatLoad: {e}"));
    assert_eq!(
        heat.at(recent),
        [4, 200, 300, 40, 60],
        "半小时前的槽未恢复: {:?}",
        heat.at(recent)
    );
    assert_eq!(
        heat.at(now),
        [1, 2, 3, 4, 5],
        "当前槽未恢复: {:?}",
        heat.at(now)
    );

    // A slot exactly 48h old is outside the window and must be dropped on load.
    heat.reset_for_test();
    let ancient = now - (HEAT_SLOTS as i64) * 15 * 60;
    heat.add(ancient, 9, 9, 9, 9, 9);
    heat.save().unwrap_or_else(|e| panic!("heatSave: {e}"));
    heat.reset_for_test();
    heat.load(now).unwrap_or_else(|e| panic!("heatLoad: {e}"));
    assert_eq!(
        heat.at(ancient),
        [0, 0, 0, 0, 0],
        "过期槽应被丢弃: {:?}",
        heat.at(ancient)
    );

    // A v1 file (half-hour slot scale) is rejected wholesale: the slot numbering changed with the 15-minute cells.
    let heat_file = heat.path().expect("heat path");
    std::fs::write(&heat_file, br#"{"v":1,"slots":[{"slot":1,"req":9}]}"#)
        .unwrap_or_else(|e| panic!("write v1: {e}"));
    heat.reset_for_test();
    heat.load(now).unwrap_or_else(|e| panic!("heatLoad: {e}"));
    for (i, e) in heat.slots_array().iter().enumerate() {
        assert_eq!(e.slot, 0, "v1 文件应整体拒绝, 槽 {i} = {e:?}");
    }
}

// TestHeatPathUsesDatName pins the heatmap persistence file name: heatmap.dat, never a .json name —
// a .json sibling gets picked up by listConfigFilesIn and shows up in the tray/web config switchers.
#[test]
fn test_heat_path_uses_dat_name() {
    let rig = ProxyRig::new();
    let p = rig.app.recorder.heat.path().expect("heat path");
    let base = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
    assert_eq!(
        base, "heatmap.dat",
        "热图文件名应为 heatmap.dat(避免被配置切换枚举识别), got {base}"
    );
}

// TestHeatLegacyJSONMigration pins the one-time rename: a legacy heatmap.json next to the active config is
// renamed to heatmap.dat on load with its data preserved, so it disappears from the config switchers.
#[test]
fn test_heat_legacy_json_migration() {
    let rig = ProxyRig::new();
    let heat = &rig.app.recorder.heat;
    heat.reset_for_test();

    let slot = unix_secs_now() / 900;
    let legacy = heat.legacy_path().expect("legacy heat path");
    let body = format!(
        r#"{{"v":2,"slots":[{{"slot":{},"req":7,"out":70,"in":30,"up":1,"down":2}}]}}"#,
        slot
    );
    std::fs::write(&legacy, body.as_bytes()).unwrap_or_else(|e| panic!("write legacy: {e}"));
    heat.load(unix_secs_now())
        .unwrap_or_else(|e| panic!("heatLoad: {e}"));
    let got = heat.at(slot * 900);
    assert_eq!(
        got,
        [7, 70, 30, 1, 2],
        "旧 heatmap.json 的数据应迁入环形缓冲: {got:?}"
    );
    assert!(
        !legacy.exists(),
        "迁移后旧 heatmap.json 应消失(否则仍会被配置切换枚举识别)"
    );
    let dat = heat.path().expect("heat path");
    assert!(dat.exists(), "迁移后应存在 heatmap.dat: {}", dat.display());
}

// TestMarkClientGone499 verifies archived status codes follow upstream bookkeeping: 499 only asks "did the upstream finish sending"
// (delivered), consistent with the upstream provider's backend view; local errors and non-200 statuses are unaffected.
#[test]
fn test_mark_client_gone_499() {
    let rig = ProxyRig::new();
    let mark = |status: u16, delivered: bool, cancel_ctx: bool| -> u16 {
        let f = rig.app.recorder.new_flight();
        f.set_status(status);
        if delivered {
            f.delivered.store(true, Ordering::SeqCst);
        }
        mark_client_gone(&f, cancel_ctx);
        rig.app.recorder.add_finished(&f);
        rig.app
            .recorder
            .finished
            .snapshot()
            .last()
            .expect("finished row")
            .status
    };

    let got = mark(200, false, true);
    assert_eq!(got, 499, "上游流没发完、下游断开 status={got}, want 499");
    let got = mark(200, false, false);
    assert_eq!(
        got, 499,
        "上游流没发完就结束（重试用尽等，非下游原因）status={got}, want 499"
    );
    let got = mark(200, true, true);
    assert_eq!(
        got, 200,
        "上游发完后下游才断开（Codex 收完即关连接）status={got}, want 200"
    );
    let got = mark(200, true, false);
    assert_eq!(got, 200, "完全正常 status={got}, want 200");
    let got = mark(0, false, true);
    assert_eq!(
        got, 499,
        "等上游响应期间下游取消 status={got}, want 499（请求已发到上游被中止）"
    );
    let got = mark(0, false, false);
    assert_eq!(
        got, 0,
        "本地错误（未触达上游）status={got}, want 0（不受 499 校正影响）"
    );
    let got = mark(429, false, true);
    assert_eq!(got, 429, "非 200 上游状态 status={got}, want 429（不动）");
}

// TestMaybeRewriteClassifierString verifies a string system matching the classifier disables thinking.
#[test]
fn test_maybe_rewrite_classifier_string() {
    let cfg = classifier_config(Some("off"));
    let stats = LiveStats::default();
    let body = br#"{"model":"x","system":"You are a security monitor. Check this.","thinking":{"type":"enabled","budget_tokens":1024},"reasoning_effort":"high","reasoning":{"effort":"high"},"max_tokens":2048,"messages":[]}"#;
    let (rw, _) = test_internals::maybeRewriteClassifier(Some(&cfg), &stats, body);
    let p = parse_body(&rw);
    assert_eq!(
        p.get("thinking").and_then(|th| th.get("type")),
        Some(&json!("disabled")),
        "thinking={:?} want type=disabled",
        p.get("thinking")
    );
    assert_eq!(
        p.get("reasoning_effort"),
        Some(&json!("none")),
        "reasoning_effort={:?} want none",
        p.get("reasoning_effort")
    );
    assert!(
        !p.contains_key("reasoning"),
        "reasoning 应被删除，got {:?}",
        p.get("reasoning")
    );
    // max_tokens is never touched: the original value is kept.
    assert_eq!(
        p.get("max_tokens").and_then(|v| v.as_f64()),
        Some(2048.0),
        "max_tokens={:?} want 2048（不动）",
        p.get("max_tokens")
    );
}

// TestMaybeRewriteClassifierArray verifies an array system matching the classifier disables thinking.
#[test]
fn test_maybe_rewrite_classifier_array() {
    let cfg = classifier_config(Some("off"));
    let stats = LiveStats::default();
    let body = br#"{"system":[{"type":"text","text":"You are a security monitor."}],"thinking":{"type":"enabled"},"max_tokens":1024}"#;
    let (out, _) = test_internals::maybeRewriteClassifier(Some(&cfg), &stats, body);
    let p = parse_body(&out);
    assert_eq!(
        p.get("thinking").and_then(|th| th.get("type")),
        Some(&json!("disabled")),
        "thinking={:?} want type=disabled",
        p.get("thinking")
    );
    // The original body has no reasoning_effort; the rewrite should append it.
    assert_eq!(
        p.get("reasoning_effort"),
        Some(&json!("none")),
        "reasoning_effort={:?} want none（应追加到 body）",
        p.get("reasoning_effort")
    );
    // Key order preserved: original fields first, reasoning_effort appended at the end.
    let want = vec!["system", "thinking", "max_tokens", "reasoning_effort"];
    let keys = top_level_keys(&out);
    assert_eq!(keys, want, "key 顺序:\n got {keys:?}\nwant {want:?}");
}

// TestMaybeRewriteClassifierNonClassifier verifies ordinary requests (system doesn't match) aren't rewritten.
#[test]
fn test_maybe_rewrite_classifier_non_classifier() {
    let cfg = classifier_config(Some("off"));
    let stats = LiveStats::default();
    let body = br#"{"system":"You are a helpful assistant.","thinking":{"type":"enabled"},"max_tokens":1024}"#;
    let (out, _) = test_internals::maybeRewriteClassifier(Some(&cfg), &stats, body);
    assert_eq!(out, body, "普通请求不应被改写");
}

// TestMaybeRewriteClassifierDisabled verifies no rewriting when the toggle is off.
#[test]
fn test_maybe_rewrite_classifier_disabled() {
    let cfg = classifier_config(None);
    let stats = LiveStats::default();
    let body = br#"{"system":"You are a security monitor.","thinking":{"type":"enabled"},"max_tokens":1024}"#;
    let (out, _) = test_internals::maybeRewriteClassifier(Some(&cfg), &stats, body);
    assert_eq!(out, body, "classifier_thinking 未配 off 时不应改写");
}

// TestMaybeRewriteClassifierPreservesOrder verifies the rewrite preserves original key order (no reordering).
// This is the core of the bug fix: the old implementation's json.Unmarshal into a map + Marshal reordered keys alphabetically.
#[test]
fn test_maybe_rewrite_classifier_preserves_order() {
    let cfg = classifier_config(Some("off"));
    let stats = LiveStats::default();
    // Deliberately uses a non-alphabetical key order (model first, messages after).
    let body = br#"{"model":"x","system":"You are a security monitor.","thinking":{"type":"enabled"},"reasoning_effort":"high","reasoning":{"effort":"high"},"max_tokens":2048,"messages":[]}"#;
    let (out, _) = test_internals::maybeRewriteClassifier(Some(&cfg), &stats, body);
    // reasoning is deleted; the rest keep their original order.
    let want = vec![
        "model",
        "system",
        "thinking",
        "reasoning_effort",
        "max_tokens",
        "messages",
    ];
    let keys = top_level_keys(&out);
    assert_eq!(keys, want, "key 顺序:\n got {keys:?}\nwant {want:?}");
}

// TestMaybeRewriteClassifierLow verifies the "low" policy's off phase: requests already thinking-off pass through
// byte-identical and uncounted (the mode is already enforced — under "low" the upgrade point owns that one real
// rewrite), and requests already thinking-low pass through untouched and uncounted, both judged by the
// Anthropic-native thinking knobs alone; everything else is normalized to thinking-off (the post-route quiet
// upgrade then raises it to low upstream).
#[test]
fn test_maybe_rewrite_classifier_low_adaptive_with_high_effort_normalized_to_off() {
    let cfg = classifier_config(Some("low"));
    let stats = LiveStats::default();
    let body = br#"{"model":"x","system":"You are a security monitor.","thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"reasoning":{"effort":"high"},"reasoning_effort":"high","max_tokens":2048,"messages":[]}"#;
    let (out, _) = test_internals::maybeRewriteClassifier(Some(&cfg), &stats, body);
    let p = parse_body(&out);
    assert_eq!(
        p.get("thinking").and_then(|th| th.get("type")),
        Some(&json!("disabled")),
        "thinking={:?} want disabled (off phase)",
        p.get("thinking")
    );
    assert_eq!(
        p.get("reasoning_effort"),
        Some(&json!("none")),
        "reasoning_effort={:?} want none",
        p.get("reasoning_effort")
    );
    assert!(
        !p.contains_key("reasoning"),
        "reasoning should be deleted, got {:?}",
        p.get("reasoning")
    );
    assert_eq!(
        p.get("max_tokens").and_then(|v| v.as_f64()),
        Some(2048.0),
        "max_tokens={:?} want 2048 (untouched)",
        p.get("max_tokens")
    );
    let rw = stats.classifier_rewrites.load(Ordering::SeqCst);
    assert_eq!(rw, 1, "rewrites={rw} want 1");
    let rw_cc = stats.classifier_rewrites_cc.load(Ordering::SeqCst);
    assert_eq!(rw_cc, 1, "rewritesCC={rw_cc} want 1");
}

#[test]
fn test_maybe_rewrite_classifier_low_codex_adaptive_gets_off_fields_appended() {
    let cfg = classifier_config(Some("low"));
    let stats = LiveStats::default();
    let body = br#"{"system":"You are judging one planned coding-agent action.","thinking":{"type":"adaptive"},"messages":[]}"#;
    let (out, _) = test_internals::maybeRewriteClassifier(Some(&cfg), &stats, body);
    let p = parse_body(&out);
    assert_eq!(
        p.get("thinking").and_then(|th| th.get("type")),
        Some(&json!("disabled")),
        "thinking={:?} want disabled",
        p.get("thinking")
    );
    assert_eq!(
        p.get("reasoning_effort"),
        Some(&json!("none")),
        "reasoning_effort={:?} want none (appended)",
        p.get("reasoning_effort")
    );
    let want = vec!["system", "thinking", "messages", "reasoning_effort"];
    let keys = top_level_keys(&out);
    assert_eq!(keys, want, "key order:\n got {keys:?}\nwant {want:?}");
    let rw_codex = stats.classifier_rewrites_codex.load(Ordering::SeqCst);
    assert_eq!(rw_codex, 1, "rewritesCodex={rw_codex} want 1");
}

#[test]
fn test_maybe_rewrite_classifier_low_already_off_and_already_low_pass_through() {
    let cfg = classifier_config(Some("low"));
    let stats = LiveStats::default();
    // Already thinking-off: byte-identical pass-through, no count (under "low" the upgrade
    // point performs and counts the one real rewrite). Already thinking-low (an enabled budget
    // at/below the low default, judged by the thinking field alone): same full pass-through,
    // for both classifier signatures.
    for body in [
        r#"{"system":"You are a security monitor.","thinking":{"type":"disabled"},"messages":[]}"#,
        r#"{"system":"You are a security monitor.","thinking":{"type":"enabled","budget_tokens":2048},"messages":[]}"#,
        r#"{"system":"You are judging one planned coding-agent action.","thinking":{"type":"enabled","budget_tokens":2048},"messages":[]}"#,
    ] {
        let (out, _) = test_internals::maybeRewriteClassifier(Some(&cfg), &stats, body.as_bytes());
        assert_eq!(
            out,
            body.as_bytes(),
            "want byte-identical passthrough, got {}",
            String::from_utf8_lossy(&out)
        );
    }
    // thinking absent is neither off nor low (adaptive models think by default): normalized.
    let bare = r#"{"system":"You are a security monitor.","messages":[]}"#;
    let (out, _) = test_internals::maybeRewriteClassifier(Some(&cfg), &stats, bare.as_bytes());
    let p = parse_body(&out);
    assert_eq!(
        p.get("thinking").and_then(|th| th.get("type")),
        Some(&json!("disabled")),
        "thinking={:?} want disabled: {}",
        p.get("thinking"),
        bare
    );
    assert_eq!(
        p.get("reasoning_effort"),
        Some(&json!("none")),
        "reasoning_effort={:?} want none: {}",
        p.get("reasoning_effort"),
        bare
    );
    let rw = stats.classifier_rewrites.load(Ordering::SeqCst);
    assert_eq!(
        rw, 1,
        "rewrites={rw} want 1 (only the bare body is rewritten)"
    );
}

// TestHasCatchAllRoute verifies the pattern:"*" catch-all determination (with a catch-all, the top-level upstream may be empty).
#[test]
fn test_has_catch_all_route() {
    assert!(
        !p429_config::has_catch_all_route(&[]),
        "空 routes 不应判定有兜底"
    );
    let plain = [RouteRule {
        pattern: "claude-*".to_string(),
        ..Default::default()
    }];
    assert!(
        !p429_config::has_catch_all_route(&plain),
        "普通通配 claude-* 不应判定有兜底"
    );
    let with_catch_all = [
        RouteRule {
            pattern: "claude-*".to_string(),
            ..Default::default()
        },
        RouteRule {
            pattern: "*".to_string(),
            ..Default::default()
        },
    ];
    assert!(
        p429_config::has_catch_all_route(&with_catch_all),
        "含 pattern:\"*\" 应判定有兜底"
    );
}

// TestHasImage unit-tests hasImage: true with an image block, false for pure text.
#[test]
fn test_has_image() {
    let cases: [(&str, &str, bool); 6] = [
        (
            "图片块",
            r#"{"messages":[{"content":[{"type":"text","text":"看图"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}"#,
            true,
        ),
        (
            "历史引用的转义形态",
            r#"{"messages":[{"content":[{"type":"text","text":"pasted source: {\"type\":\"image\",\"source\":{}}"}]}]}"#,
            false,
        ),
        (
            "纯文本字符串content",
            r#"{"messages":[{"role":"user","content":"hi"}]}"#,
            false,
        ),
        (
            "纯文本数组content",
            r#"{"messages":[{"content":[{"type":"text","text":"hi"}]}]}"#,
            false,
        ),
        ("空body", "", false),
        (
            "image_url不误判",
            r#"{"messages":[{"content":[{"type":"image_url","image_url":{"url":"x"}}]}]}"#,
            false,
        ),
    ];
    for (name, body, want) in cases {
        let got = test_internals::hasImage(body.as_bytes());
        assert_eq!(got, want, "hasImage({name}) = {got}, want {want}");
    }
}

// TestHasWebSearch unit-tests hasWebSearch: both server-side web_search and client-side WebSearch are recognized; pure text is false.
#[test]
fn test_has_web_search() {
    let cases: [(&str, &str, bool); 8] = [
        (
            "spaced web_search type",
            r#"{"tools":[{"type": "web_search_20250305", "name": "web_search"}]}"#,
            true,
        ),
        (
            "spaced web_search in content blocks",
            r#"{"content": [{"type": "web_search_tool_result", "content": []}]}"#,
            true,
        ),
        (
            "server-side web_search",
            r#"{"tools":[{"type":"web_search_20250305","name":"web_search","max_uses":5}]}"#,
            true,
        ),
        (
            "client-side WebSearch",
            r#"{"tools":[{"name":"WebSearch","description":"x","input_schema":{}}]}"#,
            false,
        ),
        (
            "历史引用的转义形态",
            r#"{"messages":[{"role":"user","content":"pasted source: {\"type\":\"web_search_20250305\",\"name\":\"web_search\"}"}]}"#,
            false,
        ),
        (
            "纯文本无工具",
            r#"{"messages":[{"role":"user","content":"hi"}]}"#,
            false,
        ),
        (
            "普通工具非搜索",
            r#"{"tools":[{"name":"computer","input_schema":{}}]}"#,
            false,
        ),
        ("空body", "", false),
    ];
    for (name, body, want) in cases {
        let got = test_internals::hasWebSearch(body.as_bytes());
        assert_eq!(got, want, "hasWebSearch({name}) = {got}, want {want}");
    }
}

// TestImageFallbackRoute end-to-end: image + text_only model + multimodal_fallback configured
// should switch to the fallback upstream, model changed to fallback.model, and the original route upstream must not be hit.
#[tokio::test]
async fn test_image_fallback_route() {
    let fb_seen = Arc::new(Mutex::new(SeenCall::default()));
    let seen = fb_seen.clone();
    let fb = spawn_custom_upstream(move |req: MockReq| {
        let seen = seen.clone();
        async move {
            let model = test_internals::extractModel(&req.body);
            let auth = req.header("authorization").to_string();
            {
                let mut g = seen.lock();
                g.called = true;
                g.model = model;
                g.auth = auth;
            }
            MockResp::sse("data: {\"type\":\"message_start\",\"message\":{\"model\":\"mm-actual-1\",\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
        }
    })
    .await;
    let route = spawn_sync_upstream(|_req| MockResp::text(200, "data: [DONE]\n\n")).await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: route.base_url.clone(),
            api: "sk-route-xxx".to_string(),
            model: "deepseek-V4-pro".to_string(),
            text_only: true,
            ..Default::default()
        }],
        multimodal_fallback: Some(MultimodalRoute {
            url: fb.base_url.clone(),
            api: "sk-mm-xxx".to_string(),
            model: "glm-4.5v".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    });
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);
    let proxy = serve_handler(&rig.app).await;

    // Contains an image block
    let resp = http_post_json(
        &proxy.endpoint("/v1/messages"),
        r#"{"model":"claude-opus-4-8","messages":[{"role":"user","content":[{"type":"text","text":"看图"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}"#,
    )
    .await;
    drop(resp);

    assert_eq!(
        route.hit_count(),
        0,
        "不应命中原 text_only 路由上游（应改走多模态兜底）"
    );
    let (called, model, auth) = {
        let g = fb_seen.lock();
        (g.called, g.model.clone(), g.auth.clone())
    };
    assert!(called, "应命中多模态兜底上游");
    assert_eq!(
        model, "glm-4.5v",
        "兜底上游收到的 model = {model:?}, want glm-4.5v"
    );
    assert_eq!(
        auth, "Bearer sk-mm-xxx",
        "兜底上游 Authorization = {auth:?}, want Bearer sk-mm-xxx"
    );
}

// TestImageFallbackNoImage end-to-end: no image + text_only model + fallback configured
// should go to the original route upstream (fallback not triggered).
#[tokio::test]
async fn test_image_fallback_no_image() {
    let route_seen = Arc::new(Mutex::new(SeenCall::default()));
    let seen = route_seen.clone();
    let route = spawn_custom_upstream(move |req: MockReq| {
        let seen = seen.clone();
        async move {
            let model = test_internals::extractModel(&req.body);
            {
                let mut g = seen.lock();
                g.called = true;
                g.model = model;
            }
            MockResp::sse("data: [DONE]\n\n")
        }
    })
    .await;
    let fb = spawn_sync_upstream(|_req| MockResp::text(200, "data: [DONE]\n\n")).await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: route.base_url.clone(),
            api: "sk-route-xxx".to_string(),
            model: "deepseek-V4-pro".to_string(),
            text_only: true,
            ..Default::default()
        }],
        multimodal_fallback: Some(MultimodalRoute {
            url: fb.base_url.clone(),
            api: "sk-mm-xxx".to_string(),
            model: "glm-4.5v".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    });
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);
    let proxy = serve_handler(&rig.app).await;

    // Pure-text request
    let resp = http_post_json(
        &proxy.endpoint("/v1/messages"),
        r#"{"model":"claude-opus-4-8","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    drop(resp);

    assert_eq!(fb.hit_count(), 0, "不应命中多模态兜底（请求无图片）");
    let (called, model) = {
        let g = route_seen.lock();
        (g.called, g.model.clone())
    };
    assert!(called, "应命中原 route 上游");
    assert_eq!(
        model, "deepseek-V4-pro",
        "原 route 上游收到的 model = {model:?}, want deepseek-V4-pro"
    );
}

// TestImageFallbackNotTextOnly end-to-end: image + non-text_only model + fallback configured
// should go to the original route upstream (the target model supports multimodal itself; no fallback).
#[tokio::test]
async fn test_image_fallback_not_text_only() {
    let route_called = Arc::new(AtomicBool::new(false));
    let rc = route_called.clone();
    let route = spawn_sync_upstream(move |_req| {
        rc.store(true, Ordering::SeqCst);
        MockResp::sse("data: [DONE]\n\n")
    })
    .await;
    let fb = spawn_sync_upstream(|_req| MockResp::text(200, "data: [DONE]\n\n")).await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: route.base_url.clone(),
            api: "sk-route-xxx".to_string(),
            model: "deepseek-V4-pro".to_string(),
            text_only: false,
            ..Default::default()
        }],
        multimodal_fallback: Some(MultimodalRoute {
            url: fb.base_url.clone(),
            api: "sk-mm-xxx".to_string(),
            model: "glm-4.5v".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    });
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);
    let proxy = serve_handler(&rig.app).await;

    let resp = http_post_json(
        &proxy.endpoint("/v1/messages"),
        r#"{"model":"claude-opus-4-8","messages":[{"role":"user","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}"#,
    )
    .await;
    drop(resp);

    assert_eq!(
        fb.hit_count(),
        0,
        "不应命中多模态兜底（目标模型非 text_only）"
    );
    assert!(route_called.load(Ordering::SeqCst), "应命中原 route 上游");
}

// TestImageFallbackNotConfigured end-to-end: image + text_only model + no fallback configured
// degrades to the original route upstream (the upstream handles the image itself, may error, but the proxy must not crash).
#[tokio::test]
async fn test_image_fallback_not_configured() {
    let route_called = Arc::new(AtomicBool::new(false));
    let rc = route_called.clone();
    let route = spawn_sync_upstream(move |_req| {
        rc.store(true, Ordering::SeqCst);
        MockResp::sse("data: [DONE]\n\n")
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: route.base_url.clone(),
            api: "sk-route-xxx".to_string(),
            model: "deepseek-V4-pro".to_string(),
            text_only: true,
            ..Default::default()
        }],
        ..Default::default()
    });
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);
    let proxy = serve_handler(&rig.app).await;

    let resp = http_post_json(
        &proxy.endpoint("/v1/messages"),
        r#"{"model":"claude-opus-4-8","messages":[{"role":"user","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}"#,
    )
    .await;
    drop(resp);

    assert!(
        route_called.load(Ordering::SeqCst),
        "未配兜底时应降级走原 route 上游"
    );
}

// TestNoRouteFallback end-to-end: without routes configured, requests go to the default upstream with model unchanged and client token passed through.
#[tokio::test]
async fn test_no_route_fallback() {
    let seen = Arc::new(Mutex::new(SeenCall::default()));
    let seen_w = seen.clone();
    let mock = spawn_custom_upstream(move |req: MockReq| {
        let seen = seen_w.clone();
        async move {
            let model = test_internals::extractModel(&req.body);
            let auth = req.header("authorization").to_string();
            {
                let mut g = seen.lock();
                g.called = true;
                g.model = model;
                g.auth = auth;
            }
            MockResp::sse("data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        // No Routes set: default upstream, client token passed through
        ..Default::default()
    });
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);
    let proxy = serve_handler(&rig.app).await;

    let resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/messages"),
        &[
            ("Authorization", "Bearer client-token-xxx"),
            ("Content-Type", "application/json"),
        ],
        br#"{"model":"glm-5.2","messages":[]}"#,
    )
    .await;
    drop(resp);

    let (called, model, auth) = {
        let g = seen.lock();
        (g.called, g.model.clone(), g.auth.clone())
    };
    assert!(called, "应命中默认上游");
    assert_eq!(
        model, "glm-5.2",
        "model = {model:?}, want glm-5.2（未路由不应改 model）"
    );
    assert_eq!(
        auth, "Bearer client-token-xxx",
        "Authorization = {auth:?}, want 透传客户端 token"
    );
}

// TestLoadConfigEnumValidation locks the new enums: classifier_route.classifier_thinking accepts only ""/"off"/"low",
// and convertOff2Low on all four route kinds (routes[]/fast_route/multimodal_fallback/search_fallback) accepts
// only ""/"translate"/"all" — anything else fails at load instead of silently degrading to off.
#[test]
fn test_load_config_enum_validation() {
    let rig = ProxyRig::new();
    let check_ok = |name: &str, body: &str, ctx: &str| {
        let p = rig.temp.write_named(name, body);
        if let Err(e) = p429_config::load_config(&p) {
            panic!("{ctx}: {e} ({body})");
        }
    };
    let check_err = |name: &str, body: &str, ctx: &str| {
        let p = rig.temp.write_named(name, body);
        assert!(p429_config::load_config(&p).is_err(), "{ctx}: {body}");
    };

    check_ok(
        "enum-ct-off.json",
        r#"{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking":"off"}}"#,
        "classifier_thinking=off should be legal",
    );
    check_ok(
        "enum-ct-low.json",
        r#"{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking":"low"}}"#,
        "classifier_thinking=low should be legal",
    );
    check_ok(
        "enum-ct-inherit.json",
        r#"{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking":"inherit"}}"#,
        "classifier_thinking=inherit should be legal",
    );
    check_err(
        "enum-ct-medium.json",
        r#"{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking":"medium"}}"#,
        "classifier_thinking=medium should be rejected (only off/low/inherit)",
    );
    // Per-source overrides accept ""/"off"/"low"/"inherit" as well; anything else is rejected.
    check_ok(
        "enum-ct-per-source.json",
        r#"{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking_cc":"off","classifier_thinking_codex":"low","classifier_thinking_grok":"inherit"}}"#,
        "per-source overrides off/low/inherit should be legal",
    );
    check_err(
        "enum-ct-codex-medium.json",
        r#"{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking_codex":"medium"}}"#,
        "classifier_thinking_codex=medium should be rejected (only off/low/inherit)",
    );
    check_err(
        "enum-ct-grok-medium.json",
        r#"{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking_grok":"medium"}}"#,
        "classifier_thinking_grok=medium should be rejected (only off/low/inherit)",
    );
    check_err(
        "enum-ct-cc-medium.json",
        r#"{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking_cc":"medium"}}"#,
        "classifier_thinking_cc=medium should be rejected (only off/low/inherit)",
    );
    // convertOff2Low: translate/all legal on all four kinds...
    let good = [
        r#"{"upstream":"http://x","routes":[{"pattern":"m*","url":"http://y","convertOff2Low":"translate"}]}"#,
        r#"{"upstream":"http://x","fast_route":{"url":"http://y","convertOff2Low":"all"}}"#,
        r#"{"upstream":"http://x","multimodal_fallback":{"url":"http://y","convertOff2Low":"translate"}}"#,
        r#"{"upstream":"http://x","search_fallback":{"url":"http://y","model":"m","convertOff2Low":"all"}}"#,
    ];
    for (i, body) in good.iter().enumerate() {
        check_ok(&format!("enum-conv-good-{i}.json"), body, "应合法");
    }
    // ...anything else rejected on all four kinds.
    let bad = [
        r#"{"upstream":"http://x","routes":[{"pattern":"m*","url":"http://y","convertOff2Low":"yes"}]}"#,
        r#"{"upstream":"http://x","fast_route":{"url":"http://y","convertOff2Low":"native"}}"#,
        r#"{"upstream":"http://x","multimodal_fallback":{"url":"http://y","convertOff2Low":"1"}}"#,
        r#"{"upstream":"http://x","search_fallback":{"url":"http://y","model":"m","convertOff2Low":"on"}}"#,
    ];
    for (i, body) in bad.iter().enumerate() {
        check_err(&format!("enum-conv-bad-{i}.json"), body, "应报错拒载");
    }
}

// TestLoadConfigRemovedKeys locks the degraded-migration semantics: the three removed top-level keys no longer fail
// loadConfig — the config loads and runs (the keys stay inert), and each removed key comes back as a non-fatal warning
// that drives the red tray icon. (Only the web save handler still rejects them, see TestConfigPostRemovedKeysRejected.)
#[test]
fn test_load_config_removed_keys() {
    let rig = ProxyRig::new();
    let cases: [(&str, &str); 3] = [
        (
            "classifier_thinking_disabled",
            r#""classifier_thinking": "off""#,
        ),
        ("classifier_max_tokens", "no longer modified"),
        ("translateNone2Low", "convertOff2Low"),
    ];
    for (i, (key, hint)) in cases.iter().enumerate() {
        let body = format!("{{\"upstream\":\"http://x\",\"{key}\":true}}");
        let p = rig.temp.write_named(&format!("removed-{i}.json"), &body);
        match p429_config::load_config(&p) {
            Err(e) => panic!("旧键 {key:?} 不应再拒载（降级启动）: {e}"),
            Ok((c, warns)) => {
                assert_eq!(
                    c.upstream, "http://x",
                    "旧键 {key:?}：配置应正常加载: upstream={:?}",
                    c.upstream
                );
                assert_eq!(
                    warns,
                    vec![key.to_string()],
                    "旧键 {key:?} 应产生对应警告: {warns:?}"
                );
                let got = p429_config::removed_key_warning_en(key);
                assert!(
                    got.contains(hint),
                    "旧键 {key:?} 的英文警告应含迁移提示 {hint:?}: {got}"
                );
            }
        }
    }
}

// TestLoadConfigSearchFallbackThinkingValidation locks search_fallback.thinking to the same enum as
// routes[].thinking: the fallback is a route for diverted search requests, so a misconfigured shape
// must fail at load instead of silently falling back to the client model's mapping.
#[test]
fn test_load_config_search_fallback_thinking_validation() {
    let rig = ProxyRig::new();
    for (i, v) in ["", "auto", "adaptive", "budget"].iter().enumerate() {
        let body = format!(
            "{{\"upstream\":\"http://x\",\"search_fallback\":{{\"url\":\"http://y\",\"thinking\":\"{v}\"}}}}"
        );
        let p = rig
            .temp
            .write_named(&format!("sf-thinking-{i}.json"), &body);
        if let Err(e) = p429_config::load_config(&p) {
            panic!("search_fallback thinking={v:?} should be legal: {e}");
        }
    }
    let body =
        "{\"upstream\":\"http://x\",\"search_fallback\":{\"url\":\"http://y\",\"thinking\":\"turbo\"}}";
    let p = rig.temp.write_named("sf-thinking-turbo.json", body);
    assert!(
        p429_config::load_config(&p).is_err(),
        "search_fallback thinking=turbo should fail"
    );
}

// TestLoadConfigThinkingValidation locks validation of the route thinking parameter: ""/auto/adaptive/budget
// are legal, anything else fails at load — a misconfiguration isn't silently degraded to auto while the thinking shape keeps being misjudged from the client model name.
#[test]
fn test_load_config_thinking_validation() {
    let rig = ProxyRig::new();
    for (i, v) in ["", "auto", "adaptive", "budget"].iter().enumerate() {
        let body = format!(
            "{{\"upstream\":\"http://x\",\"routes\":[{{\"pattern\":\"m*\",\"url\":\"http://y\",\"thinking\":\"{v}\"}}]}}"
        );
        let p = rig
            .temp
            .write_named(&format!("route-thinking-{i}.json"), &body);
        if let Err(e) = p429_config::load_config(&p) {
            panic!("thinking={v:?} 应合法: {e}");
        }
    }
    let body =
        "{\"upstream\":\"http://x\",\"routes\":[{\"pattern\":\"m*\",\"url\":\"http://y\",\"thinking\":\"turbo\"}]}";
    let p = rig.temp.write_named("route-thinking-turbo.json", body);
    assert!(
        p429_config::load_config(&p).is_err(),
        "thinking=turbo 应报错"
    );
}

// TestNoTrayFlagRegistered: the -no-tray flag must exist and default to false — headless runs
// (CI runners, the smoke rig) rely on it to skip the system tray.
#[test]
fn test_no_tray_flag_registered() {
    let defaults = parse_cli_args(&[]).expect("empty args must parse");
    assert!(
        !defaults.no_tray,
        "-no-tray 默认值应为 false，实际为 {}",
        defaults.no_tray
    );
    let enabled = parse_cli_args(&["-no-tray".to_string()])
        .expect("缺少 -no-tray 标志：无头模式（CI/冒烟）需要它关闭托盘");
    assert!(enabled.no_tray, "-no-tray must enable no_tray");
    let disabled =
        parse_cli_args(&["-no-tray=false".to_string()]).expect("-no-tray=false must parse");
    assert!(!disabled.no_tray, "-no-tray=false must keep no_tray false");
}

#[test]
fn test_parse_config_pattern_array_array_expands_in_place_preserving_order_and_fields() {
    let data = r#"{
				"upstream": "http://default",
				"routes": [
						{"pattern": "pre*", "url": "http://pre"},
						{"pattern": ["*fable*", "*opus*"], "url": "http://kimi", "api": "k", "model": "k3"},
						{"pattern": "post*", "url": "http://post"}
				]
		}"#;
    let c = parse_config_ok(data);
    assert_eq!(
        c.routes.len(),
        4,
        "want 4 routes after expansion, got {}",
        c.routes.len()
    );
    let want = ["pre*", "*fable*", "*opus*", "post*"];
    for (i, p) in want.iter().enumerate() {
        assert_eq!(
            c.routes[i].pattern,
            *p,
            "route #{} pattern = {:?}, want {:?}",
            i + 1,
            c.routes[i].pattern,
            p
        );
    }
    for i in [1usize, 2] {
        assert!(
            c.routes[i].url == "http://kimi" && c.routes[i].api == "k" && c.routes[i].model == "k3",
            "copy {i} lost fields: url={:?} api={:?} model={:?}",
            c.routes[i].url,
            c.routes[i].api,
            c.routes[i].model
        );
    }
}

#[test]
fn test_parse_config_pattern_array_both_patterns_match_the_same_upstream() {
    let data = r#"{
				"upstream": "http://default",
				"routes": [{"pattern": ["*fable*", "*opus*"], "url": "http://kimi", "api": "k"}]
		}"#;
    let c = parse_config_ok(data);
    for model in ["claude-fable-5", "claude-opus-4-8"] {
        let rr = p429_config::match_route_rule(&c, model);
        assert!(
            rr.is_some_and(|r| r.url == "http://kimi"),
            "config.MatchRouteRule({model:?}) = {:?}, want http://kimi route",
            rr.map(|r| r.url.clone())
        );
    }
    let rr = p429_config::match_route_rule(&c, "gpt-5");
    assert!(
        rr.is_none(),
        "unrelated model unexpectedly matched: {:?}",
        rr.map(|r| r.url.clone())
    );
}

#[test]
fn test_parse_config_pattern_array_empty_array_rejected() {
    let data = r#"{"upstream": "http://d", "routes": [{"pattern": [], "url": "http://x"}]}"#;
    let err = parse_config_err(data);
    assert!(
        err.contains("route #1 pattern array is empty"),
        "want empty-array error, got {err}"
    );
}

#[test]
fn test_parse_config_pattern_array_non_string_member_rejected() {
    for bad in [
        r#"["a", 5]"#,
        r#"["a", null]"#,
        r#"["a", ["b"]]"#,
        r#"["a", true]"#,
    ] {
        let data = format!(
            "{{\"upstream\": \"http://d\", \"routes\": [{{\"pattern\": {bad}, \"url\": \"http://x\"}}]}}"
        );
        let err = match p429_config::parse_config(data.as_bytes()) {
            Ok(_) => panic!("pattern {bad}: want member-type error, got ok"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("route #1 pattern must be a string or an array of strings"),
            "pattern {bad}: want member-type error, got {err}"
        );
    }
}

#[test]
fn test_parse_config_pattern_array_single_missing_and_null_patterns_untouched() {
    let data = r#"{
				"upstream": "http://d",
				"routes": [{"pattern": "a", "url": "http://x"}, {"url": "http://y"}, {"pattern": null, "url": "http://z"}]
		}"#;
    let c = parse_config_ok(data);
    assert!(
        c.routes.len() == 3
            && c.routes[0].pattern == "a"
            && c.routes[1].pattern == ""
            && c.routes[2].pattern == "",
        "unexpected routes: {:?}",
        c.routes
            .iter()
            .map(|r| r.pattern.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn test_parse_config_pattern_array_catch_all_inside_array_counts() {
    let data = r#"{"routes": [{"pattern": ["a", "*"], "url": "http://x"}]}"#;
    let c = parse_config_ok(data);
    assert!(
        p429_config::has_catch_all_route(&c.routes),
        "array member * should satisfy hasCatchAllRoute"
    );
}

#[test]
fn test_parse_config_pattern_array_reserved_name_disables_only_that_copy() {
    let data = r#"{"upstream": "http://d", "routes": [{"pattern": ["Fallback", "*opus*"], "url": "http://kimi"}]}"#;
    let c = parse_config_ok(data);
    assert_eq!(c.routes.len(), 2, "want 2 copies, got {}", c.routes.len());
    let rr = p429_config::match_route_rule(&c, "Fallback");
    assert!(
        rr.is_none(),
        "reserved copy should be skipped, got {:?}",
        rr.map(|r| r.url.clone())
    );
    let rr = p429_config::match_route_rule(&c, "claude-opus-4");
    assert!(
        rr.is_some_and(|r| r.url == "http://kimi"),
        "sibling copy should still match, got {:?}",
        rr.map(|r| r.url.clone())
    );
}

#[test]
fn test_parse_config_pattern_array_vars_inside_pattern_array_resolved_before_expansion() {
    let data = r#"{
				"vars": {"P1": "*fable*"},
				"upstream": "http://d",
				"routes": [{"pattern": ["$P1", "*opus*"], "url": "http://kimi"}]
		}"#;
    let c = parse_config_ok(data);
    assert!(
        c.routes.len() == 2 && c.routes[0].pattern == "*fable*" && c.routes[1].pattern == "*opus*",
        "vars not resolved in pattern array: {:?}",
        c.routes
            .iter()
            .map(|r| r.pattern.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn test_parse_config_vars_basic_braced_and_url() {
    let c = parse_config_ok(
        r#"{"vars": {"KIMI_KEY": "sk-real", "KIMI_BASE": "https://api.moonshot.cn"},
			"routes": [{"pattern": "kimi*", "url": "$KIMI_BASE", "api": "${KIMI_KEY}"}]}"#,
    );
    assert_eq!(
        c.routes[0].api, "sk-real",
        "routes[0].api = {:?}, want sk-real",
        c.routes[0].api
    );
    assert_eq!(
        c.routes[0].url, "https://api.moonshot.cn",
        "routes[0].url = {:?}, want https://api.moonshot.cn",
        c.routes[0].url
    );
}

#[test]
fn test_parse_config_vars_shared_reference_and_nesting() {
    let c = parse_config_ok(
        r#"{"vars": {"A": "$B-x", "B": "sk", "K": "smoke"},
			"search_fallback": {"url": "http://h", "api": "$K"},
			"routes": [{"pattern": "a", "url": "http://h", "api": "$A"},
				{"pattern": "b", "url": "http://h", "api": "$K"}]}"#,
    );
    assert_eq!(
        c.routes[0].api, "sk-x",
        "routes[0].api = {:?}, want sk-x (var referencing a var)",
        c.routes[0].api
    );
    assert_eq!(
        c.routes[1].api, "smoke",
        "routes[1].api = {:?}, want smoke",
        c.routes[1].api
    );
    let sf_api = c.search_fallback.as_ref().map(|sf| sf.api.clone());
    assert_eq!(
        sf_api.as_deref(),
        Some("smoke"),
        "search_fallback.api = {sf_api:?}, want smoke"
    );
    assert_eq!(
        c.vars.get("A").map(String::as_str),
        Some("sk-x"),
        "c.Vars[A] = {:?}, want sk-x",
        c.vars.get("A")
    );
}

#[test]
fn test_parse_config_vars_undefined_variable_names_the_path() {
    let err = parse_config_err(
        r#"{"routes": [{"pattern": "a", "url": "http://h", "api": "$KIMI_KET"}]}"#,
    );
    for sub in [r#"undefined variable "KIMI_KET""#, "routes[0].api"] {
        assert!(err.contains(sub), "error {err:?} missing {sub:?}");
    }
}

#[test]
fn test_parse_config_vars_undefined_inside_vars_names_vars_path() {
    let err = parse_config_err(r#"{"vars": {"A": "$NOPE"}, "routes": []}"#);
    assert!(
        err.contains("vars.A"),
        "want error naming vars.A, got {err}"
    );
}

#[test]
fn test_parse_config_vars_non_string_var_value() {
    let err = parse_config_err(r#"{"vars": {"KIMI_KEY": 123}, "routes": []}"#);
    assert!(
        err.contains("vars.KIMI_KEY must be a string"),
        "want vars.KIMI_KEY must be a string, got {err}"
    );
}

#[test]
fn test_parse_config_vars_literal_dollar_preserved() {
    let c = parse_config_ok(
        r#"{"vars": {}, "upstream": "http://u/$5/x$",
			"routes": [{"pattern": "a", "url": "http://h?a=$ x", "api": "sk"}]}"#,
    );
    assert_eq!(
        c.upstream, "http://u/$5/x$",
        "upstream = {:?}, want literal $ preserved",
        c.upstream
    );
    assert_eq!(
        c.routes[0].url, "http://h?a=$ x",
        "routes[0].url = {:?}, want literal $ preserved",
        c.routes[0].url
    );
}

#[test]
fn test_parse_config_vars_empty_var_value() {
    let c = parse_config_ok(
        r#"{"vars": {"E": ""}, "routes": [{"pattern": "a", "url": "http://h", "api": "$E"}]}"#,
    );
    assert_eq!(
        c.routes[0].api, "",
        "routes[0].api = {:?}, want empty",
        c.routes[0].api
    );
}

#[test]
fn test_parse_config_vars_vars_absent_leaves_values_alone() {
    let c = parse_config_ok(
        r#"{"upstream": "http://u", "routes": [{"pattern": "a", "url": "http://h", "api": "sk-plain"}]}"#,
    );
    assert_eq!(
        c.routes[0].api, "sk-plain",
        "routes[0].api = {:?}, want sk-plain",
        c.routes[0].api
    );
}
