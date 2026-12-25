use std::ffi::OsString;
use std::time::Duration;

use crate::support::*;
use p429_logview as lv;

// Ports internal/logview/lang_test.go:20-77 (TestUILangHandlerWritesProgramSettings).
#[tokio::test]
async fn test_uilang_handler_writes_program_settings() {
    let rig = new_rig();
    let path = rig.temp.path().join("config.json");
    let orig = "{\n  \"upstream\": \"http://x\",\n  \"max_retries\": 3\n}\n";
    std::fs::write(&path, orig.as_bytes()).unwrap();
    rig.config.set_current_path(&path);

    let ps_path = rig.config.program_settings_path();
    assert!(
        ps_path.starts_with(rig.temp.path()),
        "program settings must stay inside rig temp dir: {}",
        ps_path.display()
    );

    let post = |body: &str| {
        let state = &rig.state;
        let owned = body.to_string();
        async move {
            call_handle(
                &state,
                "POST",
                "/__uilang",
                &[("Content-Type", "application/json")],
                owned.as_bytes(),
                "127.0.0.1:12345",
            )
            .await
        }
    };

    // Switch to English -> ui-lang=en appears in program-settings.txt, effective language becomes en, config file untouched.
    let w = post(r#"{"lang":"en"}"#).await;
    assert_eq!(
        w.status,
        200,
        "POST en status={}, body={}",
        w.status,
        w.text()
    );
    assert_eq!(rig.config.read_program_setting("ui-lang"), "en");
    assert_eq!(
        String::from_utf8_lossy(&std::fs::read(&path).unwrap()),
        orig,
        "config file must not be modified"
    );
    assert_eq!(rig.platform.current_ui_lang(), "en");
    let ps_after_en = String::from_utf8_lossy(&std::fs::read(&ps_path).unwrap()).into_owned();
    assert!(
        ps_after_en.contains("ui-lang=en"),
        "program-settings content: {ps_after_en:?}"
    );

    // Empty string -> key deleted, falling back to system language; config file still untouched.
    let w = post(r#"{"lang":""}"#).await;
    assert_eq!(
        w.status,
        200,
        "POST empty status={}, body={}",
        w.status,
        w.text()
    );
    assert_eq!(rig.config.read_program_setting("ui-lang"), "");
    assert!(
        !String::from_utf8_lossy(&std::fs::read(&ps_path).unwrap()).contains("ui-lang="),
        "ui-lang key must be removed from program-settings.txt"
    );
    assert_eq!(
        String::from_utf8_lossy(&std::fs::read(&path).unwrap()),
        orig
    );
    assert_eq!(
        rig.platform.current_ui_lang(),
        "en",
        "rig detector falls back to en"
    );

    // Illegal value -> 400, program-settings.txt untouched.
    let before = std::fs::read(&ps_path).unwrap();
    let w = post(r#"{"lang":"fr"}"#).await;
    assert_eq!(w.status, 400, "POST fr status={}, want 400", w.status);
    assert_eq!(w.text(), "lang must be zh / en / empty (follow system)\n");
    let after = std::fs::read(&ps_path).unwrap();
    assert_eq!(
        before, after,
        "invalid value must not modify program-settings.txt"
    );
    assert_eq!(
        String::from_utf8_lossy(&std::fs::read(&path).unwrap()),
        orig
    );
    assert_eq!(rig.platform.current_ui_lang(), "en");

    // Additional positive branch for zh: accepted, persisted, and applied hot without touching config.json.
    let w = post(r#"{"lang":"zh"}"#).await;
    assert_eq!(w.status, 200);
    assert_eq!(rig.config.read_program_setting("ui-lang"), "zh");
    assert_eq!(rig.platform.current_ui_lang(), "zh");
    assert_eq!(
        String::from_utf8_lossy(&std::fs::read(&path).unwrap()),
        orig
    );
}

// Ports internal/logview/lang_test.go:78-100 (TestRenderLogViewerEN).
#[test]
fn test_render_log_viewer_en() {
    let en = lv::render_log_viewer_en(lv::LOG_VIEWER_HTML);
    for want in [
        r#"<html lang="en">"#,
        "<title>Proxy429 Console</title>",
        r#"data-tab="status">Status</div>"#,
        r#"data-tab="logs">Logs</div>"#,
        r#"data-tab="config">Config</div>"#,
        ">Docs</button>",
        ">Language",
    ] {
        assert!(en.contains(want), "English page missing {want:?}");
    }
    assert!(
        !en.contains(r#"<html lang="zh">"#),
        "English page must not retain lang=zh"
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains(r#"<html lang="zh">"#),
        "Chinese master page lang=zh must be unchanged"
    );
}

// Ports internal/logview/lang_test.go:102-118 (scriptRanges) using support::script_ranges.
// Ports internal/logview/lang_test.go:125-160 (TestRenderLogViewerENJSQuoteSafety).
#[test]
fn test_render_log_viewer_en_js_quote_safety() {
    let page = lv::LOG_VIEWER_HTML;
    let b = page.as_bytes();
    let ranges = script_ranges(page);
    assert!(!ranges.is_empty(), "page must contain <script> blocks");

    let in_script = |pos: usize| -> bool { ranges.iter().any(|(s, e)| pos >= *s && pos < *e) };

    for pair in lv::en_html_repl() {
        let key = &pair[0];
        let val = &pair[1];
        assert!(!key.is_empty(), "enHTMLRepl key must be non-empty");
        let kb = key.as_bytes();
        let mut js = false;
        let mut off = 0usize;
        while off + kb.len() <= b.len() {
            if &b[off..off + kb.len()] == kb {
                if in_script(off) {
                    js = true;
                    break;
                }
                off += 1;
            } else {
                off += 1;
            }
        }
        if !js {
            continue;
        }
        let kn = key.matches('\'').count();
        let vn = val.matches('\'').count();
        assert_eq!(
            kn, vn,
            "enHTMLRepl replacement injected into inline JS must keep single-quote count ({kn} -> {vn}): {key:?} -> {val:?}"
        );
    }
}

// Ports internal/logview/lang_test.go:161-181 (TestRenderLogViewerENJSSyntax).
#[tokio::test]
async fn test_render_log_viewer_en_js_syntax() {
    let node = p429_testkit::node_exe().expect("node.exe must be available on host (never skip)");
    let page = lv::render_log_viewer_en(lv::LOG_VIEWER_HTML);
    let dir = tempfile::tempdir().unwrap();
    let env = p429_testkit::child_env_base(&[]);
    let ranges = script_ranges(&page);
    assert!(
        !ranges.is_empty(),
        "rendered English page must contain script blocks"
    );

    for (i, (s, e)) in ranges.into_iter().enumerate() {
        let f = dir.path().join(format!("script{i}.js"));
        std::fs::write(&f, &page.as_bytes()[s..e]).unwrap();
        let args = [OsString::from("--check"), f.as_os_str().to_os_string()];
        let out = p429_testkit::run_command_timeout(
            node.as_os_str(),
            &args,
            &env,
            Some(dir.path()),
            &[],
            Duration::from_secs(120),
        )
        .await
        .expect("run node --check");
        assert!(
            out.status.success(),
            "English page script block {i} has JS syntax error:\n{}",
            crate::support::script_harness::combined_output(&out)
        );
    }
}

// Ports internal/logview/lang_test.go:182-209 (TestLogViewerVersionBadge).
#[tokio::test]
async fn test_log_viewer_version_badge() {
    let rig = new_rig();
    rig.platform.apply_ui_lang("zh");
    for v in ["beta cd66927-2100", "release v2026.10.12.1"] {
        rig.set_version(v);
        let w = call_handle(&rig.state, "GET", "/__logs", &[], &[], "127.0.0.1:12345").await;
        assert_eq!(w.status, 200);
        let body = w.text();
        assert!(
            body.contains(r#"id="verBox""#),
            "page missing version badge verBox"
        );
        assert!(
            body.contains(&format!(">{v}<")),
            "version badge should display {v:?} verbatim"
        );
        assert!(
            !body.contains("__VERSION__"),
            "__VERSION__ placeholder was not replaced"
        );
    }
}

// Ports internal/logview/lang_test.go:210-271 (TestRenderLogViewerENNoChinese).
#[test]
fn test_render_log_viewer_en_no_chinese() {
    let en = lv::render_log_viewer_en(lv::LOG_VIEWER_HTML);
    // Go applies both script exemptions conditionally (if i >= 0): the i18n table block
    // (lang_test.go:213-217) is present in page.html, while `function thinkEn(` (lang_test.go:221)
    // is an optional guard that does not match the current page. support::strip_en_page_exemptions
    // ports lang_test.go:212-254 verbatim including the conditional guards, // line comments,
    // <option value="zh">中文</option>, and /* */ CSS comments.
    let body = strip_en_page_exemptions(&en);
    let han = body
        .chars()
        .enumerate()
        .find(|(_, r)| ('\u{4e00}'..='\u{9fff}').contains(r));
    if let Some((ci, ch)) = han {
        let context: String = body.chars().skip(ci.saturating_sub(30)).take(60).collect();
        panic!("English page retains Chinese {ch:?} (context: {context:?})");
    }
}

// Ports internal/logview/lang_test.go:272-291 (TestLogViewerHandlerZHDocBody).
#[tokio::test]
async fn test_log_viewer_handler_zh_doc_body() {
    let rig = new_rig();
    rig.platform.apply_ui_lang("zh");
    let w = call_handle(&rig.state, "GET", "/__logs", &[], &[], "127.0.0.1:12345").await;
    assert_eq!(w.status, 200);
    let body = w.text();
    assert!(
        !body.contains("__DOC_BODY__"),
        "Chinese page retains __DOC_BODY__ placeholder"
    );
    assert!(
        body.contains(r#"<section class="docSec" id="doc-quickstart" data-group="开始使用">"#),
        "Chinese page missing doc body"
    );
}

// Ports internal/logview/lang_test.go:292-301 (TestLogViewerTreeFallsBackToOnscreen).
#[test]
fn test_log_viewer_tree_falls_back_to_onscreen() {
    assert!(
        lv::LOG_VIEWER_HTML.contains("tryTreeVal(lastRaw)"),
        "interactive tree missing fallback to on-screen content (tryTreeVal(lastRaw))"
    );
}

// Ports internal/logview/lang_test.go:302-310 (TestLogViewerTreeExpandsFirstLevel).
#[test]
fn test_log_viewer_tree_expands_first_level() {
    assert!(
        lv::LOG_VIEWER_HTML.contains("if(head) head.onclick(); // 第一层默认展开"),
        "jsonTreeRoot missing first-level default expansion"
    );
}

// Ports internal/logview/lang_test.go:311-328 (TestLogViewerUpstreamByteCards).
#[test]
fn test_log_viewer_upstream_byte_cards() {
    for want in [
        "card('发给上游', fmtBytes(d.bytesUp))",
        "card('上游返回', fmtBytes(d.bytesDown))",
    ] {
        assert!(
            lv::LOG_VIEWER_HTML.contains(want),
            "status card missing {want:?}"
        );
    }
    for gone in ["card('流出'", "card('速率'"] {
        assert!(
            !lv::LOG_VIEWER_HTML.contains(gone),
            "old card should have been removed: {gone:?}"
        );
    }
}

// Ports internal/logview/lang_test.go:329-344 (TestLogViewerInflightCardMerged).
#[test]
fn test_log_viewer_inflight_card_merged() {
    let want = "card('活跃/等待', d.active + ' / ' + d.waiting)";
    assert!(
        lv::LOG_VIEWER_HTML.contains(want),
        "status card missing merged card {want:?}"
    );
    for gone in ["card('活跃', d.active)", "card('等待', d.waiting)"] {
        assert!(
            !lv::LOG_VIEWER_HTML.contains(gone),
            "old separate card should have been removed: {gone:?}"
        );
    }
}

// Ports internal/logview/lang_test.go:345-365 (TestLogViewerInputCardUncached).
#[test]
fn test_log_viewer_input_card_uncached() {
    let want = "card('输入（未命中）', fmtNum(d.inputTokens), '未命中缓存的新鲜输入 token（中断的流不计入）；总输入 = 未命中 + 缓存读取 + 缓存写入，与各流 token 列「入」同构成')";
    assert!(
        lv::LOG_VIEWER_HTML.contains(want),
        "status card missing uncached input card {want:?}"
    );
    assert!(
        !lv::LOG_VIEWER_HTML.contains("card('输入', fmtNum(d.inputTokens))"),
        "old bare input card should have been removed"
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains("' title=\"'+escAttr(t)+'\"'"),
        "card() title must be injected via escAttr"
    );
    let en = lv::render_log_viewer_en(lv::LOG_VIEWER_HTML);
    assert!(
        en.contains("card('Input (uncached)'"),
        "English page missing Input (uncached) card"
    );
}

// Ports internal/logview/lang_test.go:366-409 (TestLogViewerHeatmap).
#[test]
fn test_log_viewer_heatmap() {
    for want in [
        r#"id="heatModal""#,
        ">活跃度</button>",
        "function heatHTML()",
        "latestHeat = d.heat",
        "heatBase",
        "function heatSetMetric(",
        ">请求次数</button>",
        ">输入+输出</button>",
        ">输出</button>",
        ">活跃度</div>",
        r#"id="heatMetricRow""#,
        "('+'+(c/4)+'h')",
        "text-align:center;white-space:nowrap",
        "nowSlot-191",
        "'-48h','-40h','-32h','-24h','-16h','-8h'",
    ] {
        assert!(
            lv::LOG_VIEWER_HTML.contains(want),
            "activity heatmap missing {want:?}"
        );
    }

    assert!(
        lv::LOG_VIEWER_HTML.contains("var heatMetric = 2;"),
        "activity heatmap default metric must be output (var heatMetric = 2;)"
    );
    assert!(
        lv::LOG_VIEWER_HTML
            .contains(r#"<button id="heatM2" class="ghost" style="margin-left:4px;padding:1px 8px;font-size:12px;border-color:#39d353""#),
        "output button must carry default highlight border"
    );
    assert!(
        !lv::LOG_VIEWER_HTML
            .contains(r#"<button id="heatM0" class="ghost" style="padding:1px 8px;font-size:12px;border-color:#39d353""#),
        "request-count button must not carry default highlight border"
    );
    assert!(
        !lv::LOG_VIEWER_HTML.contains("ydaySlot"),
        "heatmap window must roll continuously, not align to calendar days (found ydaySlot)"
    );

    let i_status = lv::LOG_VIEWER_HTML.find(r#"id="status""#);
    let i_heat = lv::LOG_VIEWER_HTML.find(r#"id="heatBtn""#);
    let i_cfg = lv::LOG_VIEWER_HTML.find(r#"id="curCfg""#);
    let i_reset = lv::LOG_VIEWER_HTML.find(r#"id="resetStatsBtn""#);
    assert!(
        matches!((i_status, i_heat, i_cfg, i_reset), (Some(s), Some(h), Some(c), Some(r)) if s < h && h < c && c < r),
        "toolbar order must be status, heatBtn, curCfg, resetStatsBtn, got {i_status:?}/{i_heat:?}/{i_cfg:?}/{i_reset:?}"
    );
}
