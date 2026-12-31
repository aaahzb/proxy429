mod support;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::time::Duration;

use bytes::Bytes;
use http::Method;
use p429_logview as lv;
use p429_pipeline::ProxyRequest;
use support::*;

const LOCAL_ROUTER_REMOTE: &str = "127.0.0.1:12345";
const SERVE_LOCAL_REMOTE: &str = "127.0.0.1:43210";

async fn serve_grok_script(
    tpl: &[u8],
    anchors: &[&str],
    is_sh: bool,
    target: &str,
    remote: &str,
) -> (u16, Vec<u8>) {
    let mut req = ProxyRequest::new(Method::GET, target, Bytes::new());
    req.remote_addr = remote.to_string();
    let resp = lv::grok_script_response(tpl, anchors, is_sh, &req);
    let (st, _, body) = collect_proxy_response(resp).await;
    (st, body)
}

fn assert_no_han_regex(doc: &str, regex: &regex::Regex) {
    if let Some(m) = regex.find(doc) {
        let b = doc.as_bytes();
        let lo = m.start().saturating_sub(40);
        let hi = (m.end() + 40).min(b.len());
        panic!(
            "EN doc contains Han text {:?} (byte context {:?})",
            &doc[m.start()..m.end()],
            String::from_utf8_lossy(&b[lo..hi.min(b.len())])
        );
    }
}

fn walk_config_example_keys(v: &serde_json::Value, keys: &mut HashSet<String>) {
    match v {
        serde_json::Value::Object(map) => {
            for (k, child) in map {
                keys.insert(k.clone());
                if k != "vars" {
                    walk_config_example_keys(child, keys);
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for child in arr {
                walk_config_example_keys(child, keys);
            }
        }
        _ => {}
    }
}

// internal/logview/doc_test.go:39-80
#[test]
fn test_doc_section_parity() {
    let zh = doc_sections(lv::LOG_VIEWER_DOC_ZH);
    let en = doc_sections(lv::LOG_VIEWER_DOC_EN);
    assert!(
        zh.len() >= 10 && en.len() >= 10,
        "too few doc sections: zh={} en={}",
        zh.len(),
        en.len()
    );
    assert_eq!(
        zh.len(),
        en.len(),
        "section count mismatch: zh={} en={}",
        zh.len(),
        en.len()
    );

    let mut seen: HashSet<&str> = HashSet::new();
    for i in 0..zh.len() {
        assert_eq!(zh[i].0, en[i].0, "section {i} id mismatch");
        assert!(
            seen.insert(zh[i].0.as_str()),
            "duplicate section id {:?}",
            zh[i].0
        );
    }

    let zshape = group_shape(&zh);
    let eshape = group_shape(&en);
    assert!(
        equal_ints(&zshape, &eshape),
        "group boundaries diverge: zh={zshape:?} en={eshape:?}"
    );

    for (name, body) in [("ZH", lv::LOG_VIEWER_DOC_ZH), ("EN", lv::LOG_VIEWER_DOC_EN)] {
        assert_eq!(
            body.matches("<h3>").count(),
            zh.len(),
            "{name} doc <h3> count must be one per section ({})",
            zh.len()
        );
    }
}

// internal/logview/doc_test.go:81-97
#[test]
fn test_doc_browser_chrome() {
    let doc_chrome = [
        r#"<div class="docHead">"#,
        r#"<div class="docTitle">"#,
        r#"<input id="docSearch""#,
        r#"id="docSearchInfo""#,
        r#"onclick="docClose()""#,
        r#"<nav class="docNav" id="docNav"></nav>"#,
        r#"<div class="docBody doc" id="docBody">"#,
        r#"id="docNoResult""#,
    ];
    for (side_name, doc) in [("ZH", lv::LOG_VIEWER_DOC_ZH), ("EN", lv::LOG_VIEWER_DOC_EN)] {
        for want in doc_chrome {
            assert!(
                doc.contains(want),
                "{side_name} doc is missing docs-browser chrome {want:?}"
            );
        }
        let n = count_subslice(doc.as_bytes(), b"<pre data-copy=\"");
        assert!(
            n >= 3,
            "{side_name} doc has {n} copyable blocks, want at least 3"
        );
    }
}

// internal/logview/doc_test.go:98-127
#[test]
fn test_doc_english_has_no_han() {
    let han_re = regex::Regex::new(r"\p{Han}").expect("valid \\p{Han} regex");
    assert!(
        han_re.is_match(lv::LOG_VIEWER_DOC_ZH),
        "positive control: Han regex must match Chinese doc fragment"
    );
    assert_no_han_regex(lv::LOG_VIEWER_DOC_EN, &han_re);
}

#[test]
fn test_doc_developer_and_github_links() {
    for (name, doc) in [("ZH", lv::LOG_VIEWER_DOC_ZH), ("EN", lv::LOG_VIEWER_DOC_EN)] {
        for want in [
            r#"<section class="docSec" id="doc-about""#,
            "aaahzb",
            r#"href="https://github.com/aaahzb/proxy429""#,
            r#"href="https://github.com/aaahzb/proxy429/issues""#,
            r#"href="https://github.com/aaahzb""#,
            r#"target="_blank""#,
            "MIT License",
        ] {
            assert!(doc.contains(want), "{name} doc missing {want:?}");
        }
        assert!(
            doc.matches(r#"href="https://github.com/aaahzb/proxy429""#)
                .count()
                >= 2,
            "{name} doc should link the GitHub repo both near the top and in the About section"
        );
    }
    assert!(
        lv::LOG_VIEWER_DOC_ZH.contains("关于与开发者") && lv::LOG_VIEWER_DOC_ZH.contains("开发者")
    );
    assert!(
        lv::LOG_VIEWER_DOC_EN.contains("About &amp; developer")
            && lv::LOG_VIEWER_DOC_EN.contains("Developer")
    );
}

// internal/logview/doc_test.go:128-162
#[test]
fn test_doc_covers_config_example_keys() {
    let example: serde_json::Value = serde_json::from_slice(p429_config::config_example_bytes())
        .expect("config example is valid JSON");
    let mut keys = HashSet::new();
    walk_config_example_keys(&example, &mut keys);
    assert!(
        keys.len() >= 30,
        "walked only {} config keys, example shape changed?",
        keys.len()
    );

    for (name, doc) in [("ZH", lv::LOG_VIEWER_DOC_ZH), ("EN", lv::LOG_VIEWER_DOC_EN)] {
        for k in &keys {
            let row = format!("<tr><td><code>{k}</code></td>");
            assert!(
                doc.contains(&row),
                "{name} doc has no reference-table row for config key {k:?}"
            );
        }
    }
}

// internal/logview/grok_test.go:21-96
#[test]
fn test_grok_setup_ps1_markers() {
    let tpl = lv::GROK_PS1_TEMPLATE;
    for anchor in lv::GROK_PS1_ANCHORS {
        assert_eq!(
            count_subslice(tpl, anchor.as_bytes()),
            1,
            "anchor {anchor:?} must appear exactly once in grok-setup.ps1"
        );
    }
    assert!(
        !bytes_contains(tpl, b"'__restore__'"),
        "script must not contain __restore__ model sentinel (restore is action=restore)"
    );
    assert_pure_ascii("grok-setup.ps1", tpl);
    assert!(
        bytes_contains(tpl, b"$DEFAULT_BASE_URL = 'http://127.0.0.1:8081/v1'"),
        "script default base_url must be http://127.0.0.1:8081/v1"
    );
    for want in ["$DEFAULT_CTX      = 500000", "$DEFAULT_COMPACT  = 95"] {
        assert!(
            bytes_contains(tpl, want.as_bytes()),
            "missing Grok window default {want:?}"
        );
    }
    let markers = [
        "$Out.Add('[endpoints]')",
        "$Out.Add(\"xai_api_base_url = ",
        "-ceq 'endpoints'",
        "-ceq 'models_base_url'",
        "$Out.Add('[features]')",
        "$Out.Add('remote_fetch = false')",
        "-ceq 'features'",
        "$CacheFriendly = ($BAKED_CACHE_FRIENDLY -eq '1')",
        "-ceq 'compaction.pruning'",
        "$Out.Add('[compaction.pruning]')",
        "$Out.Add('retained = \"after_request\"')",
        "function Get-BuiltinModelIds {",
        "Could not list Grok''s built-in models",
        "$Out.Add('[session]')",
        "$Out.Add(\"auto_compact_threshold_percent = $($script:CompactPercent)\")",
        "-ceq 'auto_compact_threshold_percent'",
        r#"$Out.Add("[model.`"$id`"]")"#,
        "$Out.Add(\"context_window = $($script:CtxWindow)\")",
        "-ceq 'context_window'",
        "$Out.Add('[auto_mode]')",
        r#"$Out.Add('prompt_type = "bare_instructions"')"#,
        "$Out.Add(\"prompt_type = $newv\")",
        "$inAutoMode",
        "$autoModeConflict",
        "Rewrote auto_mode.prompt_type",
        "Restore-AutoReviewPromptType",
    ];
    for marker in markers {
        assert!(
            bytes_contains(tpl, marker.as_bytes()),
            "grok-setup.ps1 missing marker {marker:?}"
        );
    }
    let banned = [
        "$Out.Add(\"[models]\")",
        "$Out.Add(\"models_base_url = ",
        "Added endpoints.models_base_url",
        "$BAKED_CATALOG",
        "$BAKED_SEARCH",
        "Build-ModelSections",
        "reasoning_efforts",
        "api_backend",
        "supports_backend_search",
        "GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE', 'full'",
        "function Write-AutoReviewPromptType",
        "SetEnvironmentVariable('GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE', $AUTO_PROMPT_TYPE",
    ];
    for b in banned {
        assert!(
            !bytes_contains(tpl, b.as_bytes()),
            "grok-setup.ps1 must not contain banned marker {b:?}"
        );
    }
}

// internal/logview/grok_test.go:97-163
#[test]
fn test_grok_setup_sh_markers() {
    let tpl = lv::GROK_SH_TEMPLATE;
    for anchor in lv::GROK_SH_ANCHORS {
        assert_eq!(
            count_subslice(tpl, anchor.as_bytes()),
            1,
            "anchor {anchor:?} must appear exactly once in grok-setup.sh"
        );
    }
    assert_pure_ascii("grok-setup.sh", tpl);
    assert!(
        tpl.starts_with(b"#!"),
        "grok-setup.sh must start with shebang"
    );
    let markers = [
        "backup-proxy429",
        "managed_models=",
        "DEFAULT_CTX='500000'",
        "DEFAULT_COMPACT='95'",
        "out_add '[endpoints]'",
        "out_add \"xai_api_base_url = ",
        "[ \"$hdr\" = 'endpoints' ]",
        "models_base_url)",
        "out_add '[features]'",
        "out_add 'remote_fetch = false'",
        "[ \"$hdr\" = 'features' ]",
        "[ \"$BAKED_CACHE_FRIENDLY\" = '1' ] && CACHE_FRIENDLY=1",
        "elif [ \"$hdr\" = 'compaction.pruning' ]; then",
        "out_add '[compaction.pruning]'",
        "out_add 'retained = \"after_request\"'",
        "_enumerate_models() {",
        "Could not list Grok",
        "out_add '[session]'",
        "out_add \"auto_compact_threshold_percent = $COMPACT_PERCENT\"",
        "out_add \"[model.\\\"$id\\\"]\"",
        "out_add \"context_window = $CTX_WINDOW\"",
        "out_add '[auto_mode]'",
        r#"out_add 'prompt_type = "bare_instructions"'"#,
        "AUTO_MODE_CONFLICT",
        "Rewrote auto_mode.prompt_type",
        "restore_auto_review_prompt_block()",
    ];
    for marker in markers {
        assert!(
            bytes_contains(tpl, marker.as_bytes()),
            "grok-setup.sh missing marker {marker:?}"
        );
    }
    let banned = [
        "out_add \"[models]\"",
        "out_add \"models_base_url = ",
        "Added endpoints.models_base_url",
        "BAKED_CATALOG",
        "BAKED_SEARCH",
        "DEFAULT_MODEL=",
        "reasoning_efforts",
        "api_backend",
        "supports_backend_search",
        "export GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE='full'",
        r#"export GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE="full""#,
        "persist_auto_review_prompt_type",
    ];
    for b in banned {
        assert!(
            !bytes_contains(tpl, b.as_bytes()),
            "grok-setup.sh must not contain banned marker {b:?}"
        );
    }
}

// internal/logview/grok_test.go:164-249
#[tokio::test]
async fn test_grok_script_handler_bake() {
    let qs = "?base=http://127.0.0.1:8081/v1&ctx=131072&compact=90&cache=1&action=restore&model=zzlegacy&catalog=zzlegacy2&search=zzlegacy3:x&native=zzlegacy4";

    let (code, body) = serve_grok_script(
        lv::GROK_PS1_TEMPLATE,
        &lv::GROK_PS1_ANCHORS,
        false,
        &format!("/__groksetup.ps1{qs}"),
        SERVE_LOCAL_REMOTE,
    )
    .await;
    assert_eq!(code, 200, "ps1 status");
    for want in [
        "$BAKED_BASE_URL = 'http://127.0.0.1:8081/v1'",
        "$BAKED_CONTEXT_WINDOW = '131072'",
        "$BAKED_COMPACT_PERCENT = '90'",
        "$BAKED_CACHE_FRIENDLY = '1'",
        "$BAKED_ACTION = 'restore'",
    ] {
        assert!(
            bytes_contains(&body, want.as_bytes()),
            "ps1 baked result missing {want:?}"
        );
    }
    assert!(
        !bytes_contains(&body, b"zzlegacy"),
        "legacy params must not be baked into ps1"
    );
    assert!(
        !body.starts_with(&[0xEF, 0xBB, 0xBF]),
        "ps1 body must not carry a UTF-8 BOM"
    );

    let (code, body) = serve_grok_script(
        lv::GROK_SH_TEMPLATE,
        &lv::GROK_SH_ANCHORS,
        true,
        &format!("/__groksetup.sh{qs}"),
        SERVE_LOCAL_REMOTE,
    )
    .await;
    assert_eq!(code, 200, "sh status");
    for want in [
        "BAKED_BASE_URL='http://127.0.0.1:8081/v1'",
        "BAKED_CONTEXT_WINDOW='131072'",
        "BAKED_COMPACT_PERCENT='90'",
        "BAKED_CACHE_FRIENDLY='1'",
        "BAKED_ACTION='restore'",
    ] {
        assert!(
            bytes_contains(&body, want.as_bytes()),
            "sh baked result missing {want:?}"
        );
    }
    assert!(!body.contains(&b'\r'), "sh body must not contain CR");

    let (code, body) = serve_grok_script(
        lv::GROK_SH_TEMPLATE,
        &lv::GROK_SH_ANCHORS,
        true,
        "/__groksetup.sh?model=zzlegacy&catalog=zzlegacy2&search=zzlegacy3:x&native=zzlegacy4",
        SERVE_LOCAL_REMOTE,
    )
    .await;
    assert_eq!(code, 200, "sh no-param status");
    for want in [
        "BAKED_BASE_URL=''",
        "BAKED_CONTEXT_WINDOW=''",
        "BAKED_COMPACT_PERCENT=''",
        "BAKED_CACHE_FRIENDLY=''",
        "BAKED_ACTION=''",
        "DEFAULT_CTX='500000'",
        "DEFAULT_COMPACT='95'",
    ] {
        assert!(
            bytes_contains(&body, want.as_bytes()),
            "sh default output missing {want:?}"
        );
    }
    assert!(
        !bytes_contains(&body, b"zzlegacy"),
        "legacy params must not be baked into sh"
    );

    for (name, is_sh, path, want) in [
        (
            "ps1 cache off",
            false,
            "/__groksetup.ps1?cache=0",
            "$BAKED_CACHE_FRIENDLY = '0'",
        ),
        (
            "sh cache off",
            true,
            "/__groksetup.sh?cache=0",
            "BAKED_CACHE_FRIENDLY='0'",
        ),
    ] {
        let tpl = if is_sh {
            lv::GROK_SH_TEMPLATE
        } else {
            lv::GROK_PS1_TEMPLATE
        };
        let anchors: &[&str] = if is_sh {
            &lv::GROK_SH_ANCHORS
        } else {
            &lv::GROK_PS1_ANCHORS
        };
        let (code, body) = serve_grok_script(tpl, anchors, is_sh, path, SERVE_LOCAL_REMOTE).await;
        assert_eq!(code, 200, "{name} status");
        assert!(
            bytes_contains(&body, want.as_bytes()),
            "{name} baked result missing {want:?}"
        );
    }
}

// internal/logview/grok_test.go:250-295
#[tokio::test]
async fn test_grok_script_handler_validation() {
    let long_base = format!("/__groksetup.ps1?base=http://{}", "a".repeat(200));
    let bad = [
        (
            "base not http(s)",
            "/__groksetup.ps1?base=javascript:x".to_string(),
        ),
        (
            "base with single quote",
            "/__groksetup.ps1?base=http://x%27y".to_string(),
        ),
        (
            "base with space",
            "/__groksetup.ps1?base=http://x%20y".to_string(),
        ),
        ("base too long", long_base),
        ("cache not 0/1", "/__groksetup.ps1?cache=2".to_string()),
        (
            "cache non-empty invalid",
            "/__groksetup.ps1?cache=yes".to_string(),
        ),
        ("ctx non-numeric", "/__groksetup.ps1?ctx=abc".to_string()),
        ("ctx out of range", "/__groksetup.ps1?ctx=4095".to_string()),
        (
            "compact out of range",
            "/__groksetup.ps1?compact=100".to_string(),
        ),
        ("action invalid", "/__groksetup.ps1?action=keep".to_string()),
    ];
    for (name, target) in &bad {
        let (code, _) = serve_grok_script(
            lv::GROK_PS1_TEMPLATE,
            &lv::GROK_PS1_ANCHORS,
            false,
            target,
            SERVE_LOCAL_REMOTE,
        )
        .await;
        assert_eq!(code, 400, "{name}: ps1 status for {target} (expected 400)");
        let (sh_code, _) = serve_grok_script(
            lv::GROK_SH_TEMPLATE,
            &lv::GROK_SH_ANCHORS,
            true,
            &target.replacen("/__groksetup.ps1", "/__groksetup.sh", 1),
            SERVE_LOCAL_REMOTE,
        )
        .await;
        assert_eq!(
            sh_code, 400,
            "{name}: sh status for {target} (expected 400)"
        );
    }

    // Positive boundary controls for the same whitelist ranges.
    for ok_q in [
        "?ctx=4096&compact=1&cache=0",
        "?ctx=2000000&compact=99&cache=1",
        "?base=http://127.0.0.1:8081/v1",
    ] {
        let (code, _) = serve_grok_script(
            lv::GROK_PS1_TEMPLATE,
            &lv::GROK_PS1_ANCHORS,
            false,
            &format!("/__groksetup.ps1{ok_q}"),
            SERVE_LOCAL_REMOTE,
        )
        .await;
        assert_eq!(code, 200, "valid boundary params {ok_q} must return 200");
    }

    for (name, is_sh, path, want) in [
        (
            "ps1 restore",
            false,
            "/__groksetup.ps1?action=restore",
            "$BAKED_ACTION = 'restore'",
        ),
        (
            "sh restore",
            true,
            "/__groksetup.sh?action=restore",
            "BAKED_ACTION='restore'",
        ),
        (
            "ps1 legacy restore",
            false,
            "/__groksetup.ps1?model=__restore__",
            "$BAKED_ACTION = 'restore'",
        ),
        (
            "sh legacy restore",
            true,
            "/__groksetup.sh?model=__restore__",
            "BAKED_ACTION='restore'",
        ),
        ("sh install", true, "/__groksetup.sh", "BAKED_ACTION=''"),
    ] {
        let tpl = if is_sh {
            lv::GROK_SH_TEMPLATE
        } else {
            lv::GROK_PS1_TEMPLATE
        };
        let anchors: &[&str] = if is_sh {
            &lv::GROK_SH_ANCHORS
        } else {
            &lv::GROK_PS1_ANCHORS
        };
        let (code, body) = serve_grok_script(tpl, anchors, is_sh, path, SERVE_LOCAL_REMOTE).await;
        assert_eq!(code, 200, "{name} status");
        assert!(
            bytes_contains(&body, want.as_bytes()),
            "{name} baked result missing {want:?}"
        );
    }
}

// internal/logview/grok_test.go:296-321
#[tokio::test]
async fn test_grok_script_handler_ignores_old_params() {
    let cases = [
        ("ps1", false, "/__groksetup.ps1?model=fable&native=grok-4.6%2Cgrok-4.5&catalog=fable,opus&search=fable-search:fable"),
        ("sh", true, "/__groksetup.sh?model=fable&native=grok-4.6%2Cgrok-4.5&catalog=fable,opus&search=fable-search:fable"),
        ("ps1 tricky model", false, "/__groksetup.ps1?model=x%27y"),
    ];
    for (name, is_sh, target) in cases {
        let tpl = if is_sh {
            lv::GROK_SH_TEMPLATE
        } else {
            lv::GROK_PS1_TEMPLATE
        };
        let anchors: &[&str] = if is_sh {
            &lv::GROK_SH_ANCHORS
        } else {
            &lv::GROK_PS1_ANCHORS
        };
        let (code, body) = serve_grok_script(tpl, anchors, is_sh, target, SERVE_LOCAL_REMOTE).await;
        assert_eq!(
            code, 200,
            "{name}: status with legacy params (expected 200)"
        );
        for banned in [
            "'fable'",
            "'fable,opus'",
            "'fable-search:fable'",
            "'grok-4.6,grok-4.5'",
            "x'y",
        ] {
            assert!(
                !bytes_contains(&body, banned.as_bytes()),
                "{name}: legacy param must not be baked (found {banned})"
            );
        }
    }

    let rig = new_rig();
    for target in [
        "/__groksetup.ps1?model=fable&native=grok-4.6%2Cgrok-4.5&catalog=fable,opus&search=fable-search:fable",
        "/__groksetup.sh?model=fable&native=grok-4.6%2Cgrok-4.5&catalog=fable,opus&search=fable-search:fable",
    ] {
        let r = call_local(&rig.state, "GET", target, &[]).await;
        assert_eq!(r.status, 200, "routed {target}");
        assert!(!r.text().contains("fable"), "legacy model must not appear in served {target}");
    }
}

// internal/logview/grok_test.go:322-335
#[tokio::test]
async fn test_grok_script_handler_local_only() {
    // httptest.NewRequest default RemoteAddr is 192.0.2.1:1234 (not localhost).
    let (code, body) = serve_grok_script(
        lv::GROK_PS1_TEMPLATE,
        &lv::GROK_PS1_ANCHORS,
        false,
        "/__groksetup.ps1",
        "192.0.2.1:1234",
    )
    .await;
    assert_eq!(code, 403, "non-local access status");
    assert_eq!(String::from_utf8_lossy(&body), "forbidden (local only)\n");

    let rig = new_rig();
    for path in ["/__groksetup.ps1", "/__groksetup.sh"] {
        for remote in ["192.0.2.1:1234", "10.0.0.5:1234", ""] {
            let r = router_call(rig.state.clone(), "GET", path, &[], &[], remote).await;
            assert_eq!(r.status, 403, "router {path} remote {remote:?}");
            assert_eq!(r.text(), "forbidden (local only)\n");
        }
    }
    let ok = call_local(&rig.state, "GET", "/__groksetup.ps1", &[]).await;
    assert_eq!(ok.status, 200, "positive control: local request is allowed");
}

// internal/logview/grok_test.go:336-346
#[test]
fn test_log_viewer_grok_cache_toggle() {
    for want in [
        r#"id="grokCache""#,
        "qs += '&cache=' + (document.getElementById('grokCache').checked ? '1' : '0');",
        "document.getElementById('grokCache').addEventListener('change', genGrokCmds);",
    ] {
        assert!(
            lv::LOG_VIEWER_HTML.contains(want),
            "Grok cache toggle missing {want:?}"
        );
    }
}

// internal/logview/page_test.go:9-19
#[test]
fn test_flight_info_last_json() {
    let b = lv::go_json_marshal(&lv::FlightInfo {
        id: 80,
        last: 73,
        ..Default::default()
    });
    let s = String::from_utf8(b).unwrap();
    assert!(
        s.contains("\"last\":73"),
        "flightInfo should carry last field: {s}"
    );

    let b2 = lv::go_json_marshal(&lv::FlightInfo {
        id: 80,
        ..Default::default()
    });
    let s2 = String::from_utf8(b2).unwrap();
    assert!(
        !s2.contains("last"),
        "flightInfo without parent must omit last: {s2}"
    );
}

// internal/logview/page_test.go:20-30
#[test]
fn test_flight_info_compaction_json() {
    let b = lv::go_json_marshal(&lv::FlightInfo {
        id: 80,
        compaction: true,
        ..Default::default()
    });
    let s = String::from_utf8(b).unwrap();
    assert!(
        s.contains("\"compaction\":true"),
        "flightInfo should carry compaction field: {s}"
    );

    let b2 = lv::go_json_marshal(&lv::FlightInfo {
        id: 80,
        ..Default::default()
    });
    let s2 = String::from_utf8(b2).unwrap();
    assert!(
        !s2.contains("compaction"),
        "non-compaction flightInfo must omit compaction: {s2}"
    );
}

// internal/logview/page_test.go:31-43
#[test]
fn test_flight_info_title_refresh_json() {
    let b = lv::go_json_marshal(&lv::FlightInfo {
        id: 80,
        title_refresh: true,
        ..Default::default()
    });
    let s = String::from_utf8(b).unwrap();
    assert!(
        s.contains("\"titleRefresh\":true"),
        "flightInfo should carry titleRefresh field: {s}"
    );

    let b2 = lv::go_json_marshal(&lv::FlightInfo {
        id: 80,
        ..Default::default()
    });
    let s2 = String::from_utf8(b2).unwrap();
    assert!(
        !s2.contains("titleRefresh"),
        "normal flightInfo must omit titleRefresh: {s2}"
    );
}

// internal/logview/page_test.go:44-57
#[test]
fn test_title_refresh_console_badge() {
    assert!(
        lv::LOG_VIEWER_HTML.contains(r#"if(f.titleRefresh) model += '<span style="color:#c586c0">[Title]</span>';"#),
        "modelCell should append the purple [Title] badge from f.titleRefresh after the model chain"
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains("f.titleRefresh"),
        "the page JS should read the titleRefresh field served by both flight lists"
    );
}

// internal/logview/page_test.go:58-77
#[test]
fn test_status_lamp_fixed_slot() {
    for want in [
        "#status { display:inline-block; white-space:nowrap; overflow:hidden; text-overflow:ellipsis; vertical-align:bottom; }",
        "for (const t of ['⚪ 连接中','🟢 流式中','🟡 等待首字节','⚪ 空闲'])",
        "stEl.style.width = statusSlot;",
    ] {
        assert!(lv::LOG_VIEWER_HTML.contains(want), "status lamp is missing fixed-width wiring: {want:?}");
    }
    let n = lv::LOG_VIEWER_HTML
        .matches("stEl.style.width = statusSlot;")
        .count();
    assert!(
        n >= 2,
        "poll and init should both apply the locked slot, found {n} assignments"
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains("stEl.style.width=''; // 断开提示更长：放弃定宽，完整显示"),
        "the disconnected branch must drop the fixed width so the warning is not clipped"
    );
}

// internal/logview/page_test.go:78-90
#[test]
fn test_log_viewer_lineage_last_tag() {
    assert!(
        lv::LOG_VIEWER_HTML.contains("&lt;-"),
        "page missing <- parent-flight marker rendering"
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains("f.last"),
        "page JS does not read last field"
    );
}

// internal/logview/page_test.go:91-128
#[test]
fn test_tokens_column() {
    assert_eq!(
        lv::LOG_VIEWER_HTML.matches("<th>token 入/出").count(),
        1,
        "the merged stream table should carry exactly one token in/out header"
    );
    assert!(
        !lv::LOG_VIEWER_HTML.contains("<th>字节</th>"),
        "the standalone bytes column is gone; its value now rides in the token cell"
    );
    assert!(
        lv::LOG_VIEWER_HTML
            .contains("apiCell(f.translated);\n  cells += tokensCell(f.tokens, f.bytes);"),
        "rows should render the token cell (with bytes) right after the API cell"
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains(r#"' <span style="color:#777">('+fmtBytes(bytes)+')</span>'"#),
        "token cells should append the byte count in parentheses"
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains("'<td>'+tok+size+'</td>'"),
        "token cells should render the bare value without brackets"
    );
    assert!(
        !lv::LOG_VIEWER_HTML.contains("'<td>['+tok+']</td>'"),
        "token cells should not wrap the value in brackets"
    );

    let en = lv::render_log_viewer_en(lv::LOG_VIEWER_HTML);
    assert_eq!(
        en.matches("<th>token in/out").count(),
        1,
        "the English merged table should carry exactly one token in/out header"
    );
    assert!(
        !en.contains("<th>token 入/出"),
        "Chinese token header leaked into the English console"
    );
    assert!(
        en.contains("the parentheses carry that stream's byte count"),
        "English token header tooltip should explain the inline byte count"
    );
}

// internal/logview/page_test.go:129-189
#[test]
fn test_merged_stream_table() {
    assert!(
        !lv::LOG_VIEWER_HTML.contains(r#"id="finishedFlights""#),
        "the separate finished-streams table should be gone; both states share one table"
    );
    for want in [
        r#"<div id="streamsScroll"><table id="flights">"#,
        r#"<div class="secHead">流 <span id="streamsCount""#,
        r#"<th>#</th><th>model</th><th>API<span class="thq""#,
        r#"</span></th><th>token 入/出<span class="thq""#,
        r#"</span></th><th>总时间<span class="thq""#,
        "</span></th><th>状态码</th><th>缓存命中</th><th>缓存年龄",
        r#"<th>首字</th><th>tok/s</th><th>结束<span class="thq""#,
    ] {
        assert!(
            lv::LOG_VIEWER_HTML.contains(want),
            "merged table is missing {want:?}"
        );
    }
    assert!(
        lv::LOG_VIEWER_HTML
            .contains(r#"var slot = '<span style="display:inline-block;width:16px">'"#),
        "the status light should ride inside the # cell in a fixed 16px slot"
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains("function timeCell(f){"),
        "总时间 column needs a single renderer"
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains("return '<td>' + (f.total || '-') + '</td>';"),
        "总时间 column must show only the total"
    );
    assert!(
        !lv::LOG_VIEWER_HTML.contains("fmtStageDur"),
        "the stage stopwatch must be gone from the table"
    );
    for want in [
        "if(f.bytes > 0){",
        "cells += '<td><span style=\"color:#d7ba7d\">[在途]</span></td>';",
        "cells += '<td><span style=\"color:#d7ba7d\">[尝试' + (f.attempt||1) + ']</span></td>';",
    ] {
        assert!(
            lv::LOG_VIEWER_HTML.contains(want),
            "结束 column in-flight form missing: {want:?}"
        );
    }
    assert!(
        lv::LOG_VIEWER_HTML.contains("function renderStreams(live, done){"),
        "both lists should go through one renderer"
    );
    assert_eq!(
        lv::LOG_VIEWER_HTML.matches("return b.id-a.id;").count(),
        2,
        "both lists should sort by descending id"
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains("#flights tr.inflight > td { background:#22292a; }"),
        "in-flight rows should carry a subtle tint"
    );
}

// internal/logview/page_test.go:190-225
#[test]
fn test_single_scroll_region() {
    for want in [
        "#flightViewFrame { flex:1 1 auto; min-height:0; overflow:hidden; display:flex; flex-direction:column; background:#1e1e1e; border:1px solid #333; padding:8px; }",
        r#"<div id="flightViewFrame"><div id="flightView"></div></div>"#,
        "#flightView { flex:1 1 auto; min-height:0; overflow:auto; }",
        "#flightView.gridMode { display:grid; gap:4px; grid-template-rows:100%; overflow:hidden; white-space:normal; word-break:normal; }",
        "#flightView.gridMode > div { display:flex; flex-direction:column; min-height:0; overflow:hidden; }",
        "#flightView.gridMode .cellPre { flex:1 1 auto; min-height:0; overflow:auto;",
        "#pane-status.active { display:flex; flex-direction:column; min-height:0; overflow:hidden; }",
        "const paneH = Math.max(0, window.innerHeight - bar.getBoundingClientRect().height);",
    ] {
        assert!(lv::LOG_VIEWER_HTML.contains(want), "single-scroll-region rule missing: {want:?}");
    }
    assert!(
        lv::LOG_VIEWER_HTML.contains(
            r#"flex:0 0 auto">流 #'+f.id+lastTag(f)+' '+(f.model||'')+'</div><pre class="cellPre">"#
        ),
        "the pane's stream-number row must sit outside the scrolling .cellPre"
    );
    assert!(
        !lv::LOG_VIEWER_HTML.contains("max-height:240px;overflow:auto"),
        "preview cells must not carry a fixed max-height: it forced the outer viewer to scroll as well"
    );
    let n = lv::LOG_VIEWER_HTML
        .matches("classList.remove('gridMode')")
        .count();
    assert!(
        n >= 3,
        "every viewer mode switch should clear gridMode, found {n}"
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains("fv.classList.add('gridMode');"),
        "the multi-stream preview should enter gridMode"
    );
}

#[test]
fn test_max_flights_default_eight() {
    assert!(
        lv::LOG_VIEWER_HTML.contains(r#"id="maxFlightsInput" min="1" max="20" value="8""#),
        "maxFlightsInput default value must be 8"
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains("let maxFlights = 8;"),
        "maxFlights JS default must be 8"
    );
    assert!(
        !lv::LOG_VIEWER_HTML.contains("let maxFlights = 3;"),
        "old default maxFlights = 3 must be gone"
    );
}

#[test]
fn test_stream_table_and_chrome_fixed_slots() {
    let html = lv::LOG_VIEWER_HTML;
    for want in [
        "#flights { table-layout:fixed; width:100%; }",
        "#flights td, #flights th { white-space:nowrap; overflow:hidden; text-overflow:ellipsis; }",
        "#flights tr { height:26px; }",
        "scrollbar-gutter:stable;",
        "+labelFlightCells(cells)+",
        "flex:0 0 128px; width:128px; height:54px;",
        "function renderCards(d){",
        "    renderCards(d);",
        "#curCfg { flex:0 1 auto; min-width:0; max-width:380px;",
        "#finishedCapLabel { margin-left:10px; color:#9a9a9a; white-space:nowrap; }",
        "#finishedCapMsg:not(:empty) { margin-left:8px; }",
        "#flightViewSideNote { order:1;",
        "#flightViewHead > span:last-of-type { position:absolute; right:0;",
        ".fxT { table-layout:fixed;",
    ] {
        assert!(html.contains(want), "fixed-layout wiring missing: {want:?}");
    }

    let tpos = html.find(r#"<table id="flights">"#).expect("flights table");
    let c0 = html[tpos..]
        .find("<colgroup>")
        .map(|i| i + tpos)
        .expect("colgroup open");
    let c1 = html[tpos..]
        .find("</colgroup>")
        .map(|i| i + tpos)
        .expect("colgroup close");
    let th = html[tpos..]
        .find("<thead>")
        .map(|i| i + tpos)
        .expect("thead");
    assert!(
        tpos < c0 && c0 < c1 && c1 < th,
        "colgroup must sit between <table> and <thead>"
    );
    assert_eq!(
        html[c0..c1].matches("<col ").count(),
        11,
        "11 cols expected"
    );
    assert!(
        html.contains("#flights col.flc1 { width:auto; }"),
        "model column flexes"
    );
    for cls in [
        "flc0", "flc2", "flc3", "flc4", "flc5", "flc6", "flc7", "flc8", "flc9", "flc10",
    ] {
        assert!(
            html.contains(&format!("#flights col.{cls} {{ width:")),
            "fixed pixel width rule missing for {cls}"
        );
    }

    let en = lv::render_log_viewer_en(html);
    assert!(en.contains(r#"<html lang="en">"#));
    assert!(en.contains(r#"<colgroup><col class="flc0">"#));
    assert!(html.contains("#flights col.flc5 { width:64px; }"));
    assert!(
        !html.contains("html[lang=\"en\"] #flights col.flc"),
        "EN must share the same colgroup widths as ZH"
    );
    for h in [
        "<th>#</th>",
        "<th>HTTP</th>",
        "<th>Cache hit</th>",
        "<th>TTFT</th>",
    ] {
        assert!(en.contains(h), "EN header translation broken for {h}");
    }
    assert!(
        !en.contains("<th>状态码</th>"),
        "ZH status header must be translated in EN"
    );

    let top_row_start = html
        .find("<div style=\"margin-bottom:8px;display:flex;align-items:center;flex-wrap:nowrap;white-space:nowrap\">")
        .expect("top toolbar row");
    let top_row_end = top_row_start
        + html[top_row_start..]
            .find("</div>")
            .expect("top toolbar row end");
    let top_row = &html[top_row_start..top_row_end];
    for (left, right) in [
        (r#"id="status""#, r#"id="heatBtn""#),
        (r#"id="heatBtn""#, r#"id="curCfg""#),
        (r#"id="curCfg""#, r#"id="resetStatsBtn""#),
    ] {
        let a = top_row.find(left).expect("left control in top row");
        let b = top_row.find(right).expect("right control in top row");
        assert!(a < b, "top row must place {left} before {right}");
    }
    assert!(
        !top_row.contains("finishedCapInput"),
        "max-rows input belongs on the streams header, not the top row"
    );

    let sh_start = html
        .find(r#"<div class="secHead">流 <span id="streamsCount""#)
        .expect("streams header");
    let sh_end = sh_start + html[sh_start..].find("</div>").expect("streams header end");
    let sh = &html[sh_start..sh_end];
    let p_count = sh.find(r#"id="streamsCount""#).expect("streamsCount");
    let p_label = sh
        .find(r#"id="finishedCapLabel""#)
        .expect("finishedCapLabel");
    let p_inp = sh
        .find(r#"id="finishedCapInput""#)
        .expect("finishedCapInput");
    let p_btn = sh.find(r#"id="finishedCapBtn""#).expect("finishedCapBtn");
    assert!(
        p_count < p_label && p_label < p_inp && p_inp < p_btn,
        "streams header order must be counts -> max-rows label/input -> Set button"
    );

    assert!(html.contains(r#"<span id="flightViewKind"></span>"#));
    assert_eq!(
        html.matches("document.getElementById('flightViewKind').textContent = '';")
            .count(),
        2,
        "viewerIdle and non-selected chrome branch both clear flightViewKind"
    );
    assert!(!html.contains("getElementById('flightViewKind').textContent = '输出'"));
}

#[test]
fn test_max_show_rows_backfills_finished() {
    let html = lv::LOG_VIEWER_HTML;
    assert!(
        !html.contains("保留完成流: "),
        "old keep-finished label must be gone"
    );
    assert!(
        html.contains(r#"最多显示行数: <input id="finishedCapInput""#),
        "new label wired to finishedCapInput"
    );
    assert!(
        !html.contains(r#"最多显示: <input id="finishedCapInput""#),
        "old compact label replaced by 最多显示行数"
    );
    assert!(html.contains("var maxShowRows = 15;"));
    assert!(html.contains("function renderStreams(live, done){"));
    assert!(html.contains("var keepDone = Math.max(0, n - liveShow.length);"));
    assert!(html.contains(".slice(0, keepDone)"));
    assert!(html.contains(
        "'· 在途 ' + liveShow.length + ' · 完成 ' + doneShow.length + ' · 共 ' + (liveShow.length + doneShow.length) + ' 行'"
    ));
    assert!(html.contains("maxShowRows = d.finishedCap;"));
    assert!(html.contains("if(fcPendingCap !== null){ maxShowRows = fcPendingCap; }"));

    let en = lv::render_log_viewer_en(html);
    assert!(
        en.contains(r#"Max rows: <input id="finishedCapInput""#),
        "EN label must be translated"
    );
    assert!(
        en.contains(r#"title="Max rows shown in the streams table (including running); 0 shows running streams only""#),
        "EN max-rows tooltip must be translated"
    );
    assert!(
        !en.contains("最多显示行数"),
        "no leftover ZH max-rows label in EN page"
    );
    assert!(
        !en.contains("保留完成流"),
        "no leftover ZH label in EN page"
    );
    assert!(
        !en.contains("Keep finished"),
        "old EN Keep finished label gone"
    );
}

#[test]
fn test_status_dash_and_middle_ellipsis_ids() {
    let html = lv::LOG_VIEWER_HTML;
    assert!(html.contains(
        "if(f.stage===3) return f.status ? (f.status===200 ? '200' : '['+f.status+']') : '-';"
    ));
    assert!(html.contains("function flightStatusTip(f){"));
    assert!(html.contains("shown = '#' + idStr.slice(0, 3) + '…' + idStr.slice(-4);"));
    assert!(html.contains("lampNumText(f)"));

    let en = lv::render_log_viewer_en(html);
    assert!(
        en.contains("'Awaiting first byte'"),
        "stage 2 tip translated"
    );
    assert!(en.contains("'Routing'"), "stage 1 tip translated");
    assert!(en.contains("'Parsing request'"), "stage 0 tip translated");
    assert!(
        en.contains("(f.gaveUp?'[failed]':"),
        "exhausted badge uses compact [failed] in EN"
    );
    assert!(!en.contains("return 'Waiting';"));
    assert!(!en.contains("return 'Request';"));
}

#[test]
fn test_api_origin_only_and_effort_tags_on_model() {
    let html = lv::LOG_VIEWER_HTML;
    assert!(
        html.contains("#flights col.flc2 { width:98px; }"),
        "API column narrowed to 98px"
    );
    assert!(!html.contains("#flights col.flc2 { width:162px; }"));
    assert!(
        html.contains("#flights col.flc1 { width:auto; }"),
        "model column flexes into the freed width"
    );
    assert!(html.contains("function apiCell(translated){"));
    assert!(!html.contains("function apiCell(translated, think, thinkFrom, thinkTo)"));
    assert!(html.contains("function modelChainHtml(f){"));
    assert!(html.contains("var model = modelChainHtml(f);"));
    assert!(html.contains(
        "esc(orig) + (src ? '<span style=\"color:'+downColor+'\">['+esc(src)+']</span>' : '')"
    ));
    assert!(html.contains("'<span style=\"color:'+downColor+'\">['+esc(src)+'</span><span style=\"color:#9a9a9a\">-&gt;</span><span style=\"color:'+upColor+'\">'+esc(tgt)+']</span>'"));
    assert!(html.contains(r"rawThink === '\u5173' ? 'off' : rawThink"));
    assert!(!html.contains("'['+esc((thinkFrom||'auto')+'->'+thinkTo)+']'"));

    let en = lv::render_log_viewer_en(html);
    assert!(
        en.contains("Protocol origin: orange [Anthropic] = native Anthropic port"),
        "new API tooltip translated"
    );
    assert!(
        !en.contains("Protocol: orange [Anthropic]"),
        "old thinking-merged API tooltip removed from EN"
    );
    assert_eq!(lv::en_html_repl().len(), 279);
}

#[test]
fn test_model_column_left_aligned_chain_badges_by_frequency_tools_separated() {
    let html = lv::LOG_VIEWER_HTML;
    let start = html.find("function modelCell(f){").expect("modelCell fn");
    let end = start
        + html[start..]
            .find("\nfunction apiCell(")
            .expect("apiCell after modelCell");
    let body = &html[start..end];
    let pos = |needle: &str| {
        body.find(needle)
            .unwrap_or_else(|| panic!("modelCell missing {needle:?}"))
    };
    let chain = pos("var model = modelChainHtml(f);");
    let route = pos("if(tag) model += tag;");
    let search = pos("if(f.searchMarker)");
    let compact = pos("if(f.compaction)");
    let title = pos("if(f.titleRefresh)");
    let count_tok = pos("if(f.countTokens)");
    let stripped = pos("if(f.stripped > 0)");
    let cap_drop = pos("if(f.tokenCapDrop)");
    let tools = pos("if(f.tools)");
    assert!(
        chain < route && route < search && search < compact && compact < title
            && title < count_tok && count_tok < stripped && stripped < cap_drop
            && cap_drop < tools,
        "modelCell order must be chain -> diversion tag (when present) -> Search -> Compact -> Title -> count_tokens -> strip -> cap-drop -> tools"
    );
    assert!(
        html.contains("var tags = ['','','[分类器]','[Fast]','[多模态兜底]','[搜索兜底]'];"),
        "routeTag must return empty for default upstream (0) and ordinary pattern matches (1), showing only special diversions"
    );
    assert!(
        !html.contains("'[Pattern]'"),
        "[Pattern] literal must not appear anywhere in console JS"
    );
    assert!(
        body.contains(r#"model += '<span style="color:#555;margin:0 2px">|</span><span style="color:#d7ba7d">' + esc(f.tools) + '</span>';"#),
        "tools sit at the far right with a narrow 2px-margin pipe and no space characters around it"
    );
    assert!(
        !body.contains("model = tag + model")
            && !body.contains(" | ")
            && !body.contains("model += ' '")
            && !body.contains("']</span>' + model"),
        "bracketed badges never use space characters or get prepended before the model chain"
    );
}

#[tokio::test]
async fn test_route_tag_only_marks_diversions_and_en_search_fallback_distinct() {
    let node = p429_testkit::node_exe().expect("node.exe must be available on this host");
    assert_eq!(
        lv::en_html_repl().len(),
        279,
        "en_html_repl must stay 279 pairs"
    );
    let zh_html = lv::LOG_VIEWER_HTML;
    assert!(zh_html.contains("<html lang=\"zh\">"));
    let en_html = lv::render_log_viewer_en(zh_html);
    assert!(en_html.contains("<html lang=\"en\">"));
    assert!(
        !en_html.contains("'[Pattern]'"),
        "EN console JS must not emit [Pattern]"
    );

    let dir = tempfile::tempdir().expect("temp dir");
    for (label, html, want_tags, want_cell_marker) in [
        (
            "zh",
            zh_html.to_string(),
            serde_json::json!(["", "", "[分类器]", "[Fast]", "[多模态兜底]", "[搜索兜底]"]),
            r#"<td>m<span style="color:#4ec9b0">[Search]</span></td>"#,
        ),
        (
            "en",
            en_html,
            serde_json::json!([
                "",
                "",
                "[Classifier]",
                "[Fast]",
                "[MultimodalFallback]",
                "[SearchFallback]"
            ]),
            r#"<td>m<span style="color:#4ec9b0">[Search]</span></td>"#,
        ),
    ] {
        let route_fn = lv::extract_js_func(&html, "routeTag").expect("routeTag fn");
        let cell_fn = lv::extract_js_func(&html, "modelCell").expect("modelCell fn");
        let esc_fn = lv::extract_js_func(&html, "esc").expect("esc fn");
        let esc_attr_fn = r#"function escAttr(s){ return esc(s).replace(/"/g,'&quot;'); }"#;
        let strip = "function stripTags(s){ return String(s).replace(/<[^>]*>/g, ''); }";
        let harness = format!(
            "{esc_fn}\n{esc_attr_fn}\nfunction modelChainHtml(f){{ return esc(f.m || 'm'); }}\n{route_fn}\n{cell_fn}\n{strip}\n\
             const tagTexts = [0,1,2,3,4,5].map(r => stripTags(routeTag(r)));\n\
             const plain = modelCell({{routeReason:1, m:'plain-model'}});\n\
             const normalSearch = modelCell({{routeReason:1, m:'m', searchMarker:true}});\n\
             const fbSearch = modelCell({{routeReason:5, m:'m', searchMarker:true}});\n\
             const mmFb = modelCell({{routeReason:4, m:'img'}});\n\
             const clsFb = modelCell({{routeReason:2, m:'cls'}});\n\
             process.stdout.write(JSON.stringify({{tagTexts, plain, normalSearch, fbSearch, mmFb, clsFb}}));\n"
        );
        let path = dir.path().join(format!("rt_{label}.js"));
        std::fs::write(&path, harness.as_bytes()).expect("write routeTag harness");
        let env = p429_testkit::child_env_base(&[]);
        let args = [OsString::from(path.as_os_str())];
        let out = p429_testkit::run_command_timeout(
            node.as_os_str(),
            &args,
            &env,
            Some(dir.path()),
            &[],
            Duration::from_secs(30),
        )
        .await
        .expect("run node routeTag harness");
        assert!(
            out.status.success(),
            "{label} routeTag node failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json stdout");
        assert_eq!(v["tagTexts"], want_tags, "{label} routeTag labels mismatch");
        assert_eq!(
            v["plain"], "<td>plain-model</td>",
            "{label} normal pattern row must have zero route tags"
        );
        assert_eq!(
            v["normalSearch"],
            serde_json::Value::String(want_cell_marker.to_string()),
            "{label} normal search row has [Search] directly after model chain"
        );
        let mm = v["mmFb"].as_str().unwrap_or("");
        let cls = v["clsFb"].as_str().unwrap_or("");
        if label == "zh" {
            assert_eq!(v["fbSearch"], "<td>m<span style=\"color:#7ec8e3\">[搜索兜底]</span><span style=\"color:#4ec9b0\">[Search]</span></td>");
            assert!(mm.contains("[多模态兜底]") && !mm.contains("[搜索]"));
            assert!(cls.contains("[分类器]"));
        } else {
            assert_eq!(v["fbSearch"], "<td>m<span style=\"color:#7ec8e3\">[SearchFallback]</span><span style=\"color:#4ec9b0\">[Search]</span></td>");
            assert!(mm.contains("[MultimodalFallback]") && !mm.contains("[Pattern]"));
            assert!(cls.contains("[Classifier]"));
        }
    }
}

// internal/logview/page_test.go:226-258
#[test]
fn test_compaction_console_badge() {
    assert!(
        lv::LOG_VIEWER_HTML.contains("f.compaction")
            && lv::LOG_VIEWER_HTML.contains("f.compactSavePct")
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains(r#"(f.compactSave?' title="'+escAttr(f.compactSave)+'"':'')"#),
        "the compact result should live in the badge's hover title, attribute-escaped"
    );
    assert!(
        !lv::LOG_VIEWER_HTML.contains(r#"title="'+esc(f.compactSave)"#),
        "the badge's title attribute must not use text-only esc (quotes would break out)"
    );
    assert!(
        lv::LOG_VIEWER_HTML.contains(r#"if(f.compaction) model += '<span style="color:#ce9178"'"#),
        "the [Compact] badge should sit after the model chain in the trailing attribute badge group"
    );
    assert!(
        !lv::LOG_VIEWER_HTML.contains("[Compact-"),
        "the [Compact] badge should no longer carry the compactEffort level"
    );
    assert!(
        !lv::LOG_VIEWER_HTML.contains(r#"esc(f.compactSave)+']</span>'"#),
        "finished rows should no longer append the compact result after the model name"
    );
    assert!(
        !lv::LOG_VIEWER_HTML.contains("f.compactEffort"),
        "the page should no longer read the removed compactEffort JSON field"
    );
    let en = lv::render_log_viewer_en(lv::LOG_VIEWER_HTML);
    assert!(
        en.contains("Context-compaction badge"),
        "English console doc should describe the [Compact] badge"
    );
    assert!(
        !en.contains("上下文压缩标记"),
        "Chinese compaction doc leaked into the English console"
    );
}

// internal/logview/page_test.go:259-277
#[test]
fn test_config_error_banner() {
    for want in [
        r#"id="cfgErrorNote""#,
        r#"id="cfgErrorText""#,
        "d.configError",
        "openConfigTab()",
        "去配置页修复",
    ] {
        assert!(
            lv::LOG_VIEWER_HTML.contains(want),
            "console page missing {want:?}"
        );
    }
    let en = lv::render_log_viewer_en(lv::LOG_VIEWER_HTML);
    for want in ["Config not in effect", "Fix on the Config tab"] {
        assert!(en.contains(want), "English console missing {want:?}");
    }
    assert!(
        !en.contains(">去配置页修复</button>"),
        "Chinese banner button leaked into the English console"
    );
}

// internal/logview/page_test.go:278-289
#[test]
fn test_search_guard_console_badge() {
    assert!(
        lv::LOG_VIEWER_HTML.contains("[空搜]") && lv::LOG_VIEWER_HTML.contains("f.searchGuard"),
        "Chinese finished-status cell should contain the red [空搜] badge driven by f.searchGuard"
    );
    let en = lv::render_log_viewer_en(lv::LOG_VIEWER_HTML);
    assert!(
        en.contains("[empty-search]"),
        "English console should translate the badge to [empty-search]"
    );
    assert!(
        !en.contains("[空搜]"),
        "Chinese empty-search badge leaked into the English console"
    );
}

// internal/logview/parse_test.go:49-148
#[tokio::test]
async fn test_parse_sse_html_renders_search_blocks() {
    let node = p429_testkit::node_exe().expect("node.exe must be available on this host");
    assert!(
        node.is_file(),
        "node executable must exist at {}",
        node.display()
    );

    let fn_src = js_extract(lv::LOG_VIEWER_HTML, "parseSSEHTML")
        .expect("parseSSEHTML must be found in the page source");
    assert!(
        !fn_src.is_empty(),
        "extracted parseSSEHTML source must be non-empty"
    );
    assert!(
        fn_src.starts_with("function parseSSEHTML("),
        "extracted function must start with declaration"
    );
    assert!(
        fn_src.ends_with('}'),
        "extracted function must end with closing brace"
    );
    assert_eq!(
        lv::extract_js_func(lv::LOG_VIEWER_HTML, "parseSSEHTML").as_deref(),
        Some(fn_src.as_str()),
        "support::js_extract and lv::extract_js_func must agree"
    );

    let non_streaming = r#"{"id":"msg_1","type":"message","role":"assistant","model":"deepseek-flash","content":[{"type":"thinking","thinking":"let me search"},{"type":"server_tool_use","id":"call_1","name":"web_search","input":{"query":"上海 天气预报"},"caller":{"type":"direct"}},{"type":"web_search_tool_result","tool_use_id":"call_1","content":[{"type":"web_search_result","title":"上海当前天气","url":"https://example.com/a"},{"type":"web_search_result","title":"墨迹天气","url":"https://example.com/b"}]},{"type":"text","text":"以下是结果汇总"}]}"#;

    let streaming = [
        r#"event: message_start
data: {"type":"message_start","message":{"id":"msg_2","type":"message","role":"assistant","content":[],"usage":{"input_tokens":10}}}"#,
        r#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
        r#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"let me search"}}"#,
        r#"event: content_block_stop
data: {"type":"content_block_stop","index":0}"#,
        r#"event: content_block_start
data: {"type":"content_block_start","index":1,"content_block":{"type":"server_tool_use","id":"call_1","name":"web_search","input":{}}}"#,
        r#"event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"query\": \"上海 天气预报\"}"}}"#,
        r#"event: content_block_stop
data: {"type":"content_block_stop","index":1}"#,
        r#"event: content_block_start
data: {"type":"content_block_start","index":2,"content_block":{"type":"web_search_tool_result","tool_use_id":"call_1","content":[{"type":"web_search_result","title":"上海当前天气","url":"https://example.com/a"},{"type":"web_search_result","title":"墨迹天气","url":"https://example.com/b"}]}}"#,
        r#"event: content_block_stop
data: {"type":"content_block_stop","index":2}"#,
        r#"event: content_block_start
data: {"type":"content_block_start","index":3,"content_block":{"type":"text","text":""}}"#,
        r#"event: content_block_delta
data: {"type":"content_block_delta","index":3,"delta":{"type":"text_delta","text":"以下是结果汇总"}}"#,
        r#"event: content_block_stop
data: {"type":"content_block_stop","index":3}"#,
        r#"event: message_stop
data: {"type":"message_stop"}"#,
    ]
    .join("\n\n")
        + "\n\n";

    let failed_search = r#"{"type":"message","content":[{"type":"web_search_tool_result","tool_use_id":"call_9","content":{"type":"web_search_tool_result_error","error_code":"max_uses_exceeded"}}]}"#;

    let responses_search = r#"{"object":"response","output":[{"type":"web_search_call","id":"ws_1","action":{"query":"上海 天气","sources":[{"url":"https://example.com/c"}]}}]}"#;

    let cases = serde_json::json!([
        {"name": "nonstream", "body": non_streaming},
        {"name": "stream", "body": streaming},
        {"name": "failed", "body": failed_search},
        {"name": "responses", "body": responses_search},
    ])
    .to_string();

    let harness = format!(
        "{fn_src}\nfunction esc(s){{ return String(s).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;'); }}\nconst cases = {cases};\nprocess.stdout.write(JSON.stringify(cases.map(c => ({{name: c.name, html: parseSSEHTML(c.body)}}))));\n"
    );

    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("parse.js");
    std::fs::write(&path, harness.as_bytes()).expect("write parse.js harness");

    let env = p429_testkit::child_env_base(&[]);
    let args = [OsString::from(path.as_os_str())];
    let out = p429_testkit::run_command_timeout(
        node.as_os_str(),
        &args,
        &env,
        Some(dir.path()),
        &[],
        Duration::from_secs(60),
    )
    .await
    .expect("run node parse.js harness");
    assert!(
        out.status.success() && out.status.code() == Some(0),
        "node run failed (status {:?}):\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let got: Vec<HashMap<String, String>> =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!(
                "harness output is not JSON: {e} ({})",
                String::from_utf8_lossy(&out.stdout)
            )
        });
    assert_eq!(got.len(), 4, "harness must return 4 cases");
    let mut by_name: HashMap<String, String> = HashMap::new();
    for g in got {
        by_name.insert(g["name"].clone(), g["html"].clone());
    }
    assert_eq!(by_name.len(), 4, "harness case names must be distinct");

    let common_search = [
        "ss-think",
        "ss-tool",
        "web_search",
        "上海 天气预报",
        "ss-search",
        "(2)",
        "上海当前天气",
        "墨迹天气",
        "ss-text",
        "以下是结果汇总",
    ];
    for (name, subs) in [
        ("nonstream", common_search.as_slice()),
        ("stream", common_search.as_slice()),
        ("failed", &["ss-error", "max_uses_exceeded"][..]),
        (
            "responses",
            &["ss-search", "上海 天气", "https://example.com/c"][..],
        ),
    ] {
        let html = by_name.get(name).map(|s| s.as_str()).unwrap_or("");
        assert!(!html.is_empty(), "{name}: no HTML produced");
        for s in subs {
            assert!(
                html.contains(s),
                "{name}: rendered output is missing {s:?}: {html}"
            );
        }
    }
}

// internal/logview/parse_test.go:149-161
#[test]
fn test_log_viewer_parser_covers_search_blocks() {
    for want in [
        "else if(c.type === 'tool_use' || c.type === 'server_tool_use') blocks.push({type:'tool', name:c.name||c.type, input: JSON.stringify(c.input||{})});",
        "else if(c.type === 'web_search_tool_result') blocks.push(searchBlock(c.content));",
        "function searchBlock(content){",
        "if(Array.isArray(content)) return {type:'search', results: content};",
        "var rs = Array.isArray(b.results) ? b.results : [];",
    ] {
        assert!(lv::LOG_VIEWER_HTML.contains(want), "parser is missing {want:?}");
    }
}

#[tokio::test]
async fn endpoint_get_configs_contract() {
    let rig = new_rig();

    // Local-only guard via axum router (ConnectInfo present vs absent) and direct handler entry.
    for method in ["GET", "POST"] {
        let r = router_call(
            rig.state.clone(),
            method,
            "/__configs",
            &[],
            &[],
            "10.0.0.5:1234",
        )
        .await;
        assert_eq!(r.status, 403, "non-local {method} /__configs must be 403");
        assert_eq!(r.text(), "forbidden (local only)\n");
        assert_eq!(
            r.header("Content-Type").as_deref(),
            Some("text/plain; charset=utf-8")
        );

        let r = router_call(rig.state.clone(), method, "/__configs", &[], &[], "").await;
        assert_eq!(
            r.status, 403,
            "missing ConnectInfo {method} /__configs must be 403"
        );
        assert_eq!(r.text(), "forbidden (local only)\n");

        let r = call_handle(&rig.state, method, "/__configs", &[], &[], "10.0.0.5:1234").await;
        assert_eq!(r.status, 403);
        assert_eq!(r.text(), "forbidden (local only)\n");
        let r = call_handle(&rig.state, method, "/__configs", &[], &[], "").await;
        assert_eq!(r.status, 403);
    }

    // Go configsHandler (config.go:98-111) has no method check; GET works and POST also works.
    let r = router_call(
        rig.state.clone(),
        "GET",
        "/__configs",
        &[],
        &[],
        LOCAL_ROUTER_REMOTE,
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(r.header("Cache-Control").as_deref(), Some("no-store"));
    let j = r.json();
    assert_eq!(j["current"], "config.json");
    assert_eq!(j["dir"], rig.temp.path().to_string_lossy().to_string());
    assert_eq!(j["files"], serde_json::json!(["config.json"]));

    let post_r = call_local(&rig.state, "POST", "/__configs", &[]).await;
    assert_eq!(
        post_r.status, 200,
        "Go configsHandler accepts non-GET methods too"
    );
    assert_eq!(post_r.json()["current"], "config.json");

    // List contents: sorted .json names excluding config.example.json, non-.json, and directories.
    rig.temp
        .write_named("work.json", r#"{"upstream":"http://127.0.0.1:2"}"#);
    rig.temp
        .write_named("alpha.json", r#"{"upstream":"http://127.0.0.1:3"}"#);
    rig.temp.write_named("config.example.json", "{}");
    rig.temp.write_named("notes.txt", "not a config");
    std::fs::create_dir_all(rig.temp.path().join("nested.json")).unwrap();

    let r = router_call(
        rig.state.clone(),
        "GET",
        "/__configs",
        &[],
        &[],
        LOCAL_ROUTER_REMOTE,
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(
        r.json()["files"],
        serde_json::json!(["alpha.json", "config.json", "work.json"])
    );

    // Nil slice -> JSON null when the config directory has no .json config files (state.go:58-76, config.go:109).
    let empty_dir = rig.temp.path().join("empty-configs");
    std::fs::create_dir_all(&empty_dir).unwrap();
    rig.config.set_current_path(empty_dir.join("config.json"));
    let r = router_call(
        rig.state.clone(),
        "GET",
        "/__configs",
        &[],
        &[],
        LOCAL_ROUTER_REMOTE,
    )
    .await;
    assert_eq!(r.status, 200);
    let j = r.json();
    assert_eq!(j["current"], "config.json");
    assert_eq!(j["dir"], empty_dir.to_string_lossy().to_string());
    assert!(
        j["files"].is_null(),
        "Go nil slice must encode as null, got {j}"
    );
}

#[tokio::test]
async fn endpoint_post_switch_contract() {
    let rig = new_rig();
    rig.temp
        .write_named("work.json", r#"{"upstream":"http://127.0.0.1:2"}"#);
    let body = br#"{"name":"work.json"}"#;

    for remote in ["10.0.0.5:1234", ""] {
        let r = router_call(rig.state.clone(), "POST", "/__switch", &[], body, remote).await;
        assert_eq!(r.status, 403, "router POST /__switch remote {remote:?}");
        assert_eq!(r.text(), "forbidden (local only)\n");

        let r = call_handle(&rig.state, "POST", "/__switch", &[], body, remote).await;
        assert_eq!(r.status, 403, "handle POST /__switch remote {remote:?}");
        assert_eq!(r.text(), "forbidden (local only)\n");
    }
    // Local-only check precedes method check in Go (config.go:115-122).
    let r = router_call(
        rig.state.clone(),
        "GET",
        "/__switch",
        &[],
        &[],
        "10.0.0.5:1234",
    )
    .await;
    assert_eq!(r.status, 403);
    assert!(rig.switched_paths().is_empty());

    // Method check: non-POST returns 405.
    for method in ["GET", "PUT", "DELETE"] {
        let r = router_call(
            rig.state.clone(),
            method,
            "/__switch",
            &[],
            &[],
            LOCAL_ROUTER_REMOTE,
        )
        .await;
        assert_eq!(r.status, 405, "{method} /__switch must be 405");
        assert_eq!(r.text(), "method not allowed\n");
        assert_eq!(
            r.header("Content-Type").as_deref(),
            Some("text/plain; charset=utf-8")
        );
    }
    let r = call_local(&rig.state, "GET", "/__switch", &[]).await;
    assert_eq!(r.status, 405);
    assert_eq!(r.text(), "method not allowed\n");

    // Happy path via router.
    let r = router_call(
        rig.state.clone(),
        "POST",
        "/__switch",
        &[("Content-Type", "application/json")],
        body,
        LOCAL_ROUTER_REMOTE,
    )
    .await;
    assert_eq!(r.status, 200, "switch: {}", r.text());
    assert_eq!(r.text(), "{\"current\":\"work.json\",\"ok\":true}\n");
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(r.header("Cache-Control"), None);
    let switched = rig.switched_paths();
    assert_eq!(switched.len(), 1);
    assert_eq!(
        switched[0],
        rig.temp
            .path()
            .join("work.json")
            .to_string_lossy()
            .to_string()
    );
    // handle_switch passes the requested name verbatim in "current" and delegates state switch to SwitchConfig.
    assert_eq!(rig.switch_paths.lock().len(), 1);

    // Bad names -> 400 without invoking switch_config.
    let before_paths = rig.switched_paths();
    for bad_name in ["", "../a.json", "a/b", "a\\b", "..json", "a/../b.json"] {
        let b = serde_json::json!({"name": bad_name}).to_string();
        let r = router_call(
            rig.state.clone(),
            "POST",
            "/__switch",
            &[("Content-Type", "application/json")],
            b.as_bytes(),
            LOCAL_ROUTER_REMOTE,
        )
        .await;
        assert_eq!(r.status, 400, "bad name {bad_name:?} must 400");
        assert_eq!(r.text(), "invalid config file name\n");
    }
    assert_eq!(rig.switched_paths(), before_paths);

    // Malformed / empty JSON body -> 400 parse failed.
    let r = call_json(&rig.state, "POST", "/__switch", "", "127.0.0.1:1").await;
    assert_eq!(r.status, 400);
    assert_eq!(r.text(), "parse failed: EOF\n");
    let r = call_json(
        &rig.state,
        "POST",
        "/__switch",
        r#"{"name":"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(r.status, 400);
    assert_eq!(r.text(), "parse failed: unexpected EOF\n");
    assert_eq!(rig.switched_paths(), before_paths);

    // SwitchConfig error propagates as 500.
    rig.set_switch_err(Some("nope".to_string()));
    let r = router_call(
        rig.state.clone(),
        "POST",
        "/__switch",
        &[("Content-Type", "application/json")],
        body,
        LOCAL_ROUTER_REMOTE,
    )
    .await;
    assert_eq!(r.status, 500);
    assert_eq!(r.text(), "switch failed: nope\n");
    rig.set_switch_err(None);
}

#[tokio::test]
async fn endpoint_post_newconfig_contract() {
    let rig = new_rig();
    let body = br#"{"name":"work"}"#;

    for remote in ["10.0.0.5:1234", ""] {
        let r = router_call(rig.state.clone(), "POST", "/__newconfig", &[], body, remote).await;
        assert_eq!(r.status, 403);
        assert_eq!(r.text(), "forbidden (local only)\n");
        let r = call_handle(&rig.state, "POST", "/__newconfig", &[], body, remote).await;
        assert_eq!(r.status, 403);
    }
    assert!(!rig.temp.path().join("work.json").exists());
    assert!(rig.switched_paths().is_empty());

    for method in ["GET", "PUT"] {
        let r = router_call(
            rig.state.clone(),
            method,
            "/__newconfig",
            &[],
            &[],
            LOCAL_ROUTER_REMOTE,
        )
        .await;
        assert_eq!(r.status, 405);
        assert_eq!(r.text(), "method not allowed\n");
    }
    assert_eq!(
        call_local(&rig.state, "GET", "/__newconfig", &[])
            .await
            .status,
        405
    );

    // Create from embedded config.example.json bytes + switch callback.
    let r = router_call(
        rig.state.clone(),
        "POST",
        "/__newconfig",
        &[("Content-Type", "application/json")],
        body,
        LOCAL_ROUTER_REMOTE,
    )
    .await;
    assert_eq!(r.status, 200, "newconfig: {}", r.text());
    assert_eq!(r.text(), "{\"current\":\"work.json\",\"ok\":true}\n");
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(r.header("Cache-Control"), None);
    let work_path = rig.temp.path().join("work.json");
    assert!(work_path.exists());
    assert_eq!(
        std::fs::read(&work_path).unwrap(),
        p429_config::config_example_bytes(),
        "new config must be byte-identical to embedded config.example.json"
    );
    let switched = rig.switched_paths();
    assert_eq!(switched.len(), 1);
    assert_eq!(switched[0], work_path.to_string_lossy().to_string());

    // 409 conflict on existing name (both bare name and .json suffix normalize to work.json).
    for b in [r#"{"name":"work.json"}"#, r#"{"name":"work"}"#] {
        let r = router_call(
            rig.state.clone(),
            "POST",
            "/__newconfig",
            &[("Content-Type", "application/json")],
            b.as_bytes(),
            LOCAL_ROUTER_REMOTE,
        )
        .await;
        assert_eq!(r.status, 409);
        assert_eq!(r.text(), "file already exists: work.json\n");
    }
    assert_eq!(
        rig.switched_paths().len(),
        1,
        "conflict must not trigger switch"
    );

    // Explicit .json suffix and TrimSpace normalization (config.go:147-156).
    let r = call_json(
        &rig.state,
        "POST",
        "/__newconfig",
        r#"{"name":" padded.json "}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(r.status, 200, "padded newconfig: {}", r.text());
    assert_eq!(r.text(), "{\"current\":\"padded.json\",\"ok\":true}\n");
    assert!(rig.temp.path().join("padded.json").exists());
    assert_eq!(rig.switched_paths().len(), 2);

    // Invalid names -> 400.
    for bad_name in ["", "   ", "../a.json", "a/b", "a\\b", ".."] {
        let b = serde_json::json!({"name": bad_name}).to_string();
        let r = router_call(
            rig.state.clone(),
            "POST",
            "/__newconfig",
            &[("Content-Type", "application/json")],
            b.as_bytes(),
            LOCAL_ROUTER_REMOTE,
        )
        .await;
        assert_eq!(r.status, 400, "bad name {bad_name:?}");
        assert_eq!(
            r.text(),
            "invalid config file name (plain file name only, no path)\n"
        );
    }

    // Empty body -> 400 EOF.
    let r = router_call(
        rig.state.clone(),
        "POST",
        "/__newconfig",
        &[],
        &[],
        LOCAL_ROUTER_REMOTE,
    )
    .await;
    assert_eq!(r.status, 400);
    assert_eq!(r.text(), "parse failed: EOF\n");

    // Switch failure after creation -> 500, file still written (config.go:197-202).
    rig.set_switch_err(Some("switch-boom".to_string()));
    let r = call_json(
        &rig.state,
        "POST",
        "/__newconfig",
        r#"{"name":"after_fail"}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(r.status, 500);
    assert_eq!(r.text(), "created but switch failed: switch-boom\n");
    assert!(rig.temp.path().join("after_fail.json").exists());
    rig.set_switch_err(None);
}

#[tokio::test]
async fn endpoint_post_renameconfig_contract() {
    let rig = new_rig();

    rig.temp
        .write_named("a.json", r#"{"upstream":"http://127.0.0.1:10"}"#);
    let body = br#"{"old":"a.json","new":"b.json"}"#;

    for remote in ["10.0.0.5:1234", ""] {
        let r = router_call(
            rig.state.clone(),
            "POST",
            "/__renameconfig",
            &[],
            body,
            remote,
        )
        .await;
        assert_eq!(r.status, 403);
        assert_eq!(r.text(), "forbidden (local only)\n");
        let r = call_handle(&rig.state, "POST", "/__renameconfig", &[], body, remote).await;
        assert_eq!(r.status, 403);
    }
    assert!(rig.temp.path().join("a.json").exists());
    assert!(!rig.temp.path().join("b.json").exists());
    assert_eq!(rig.tray_changed_call_count(), 0);

    for method in ["GET", "PUT"] {
        let r = router_call(
            rig.state.clone(),
            method,
            "/__renameconfig",
            &[],
            &[],
            LOCAL_ROUTER_REMOTE,
        )
        .await;
        assert_eq!(r.status, 405);
        assert_eq!(r.text(), "method not allowed\n");
    }

    // Rename non-active file: files move, current path unchanged, tray notified once (tray_test.go:225-255 / config.go:256-262).
    let r = router_call(
        rig.state.clone(),
        "POST",
        "/__renameconfig",
        &[("Content-Type", "application/json")],
        body,
        LOCAL_ROUTER_REMOTE,
    )
    .await;
    assert_eq!(r.status, 200, "rename: {}", r.text());
    assert_eq!(r.text(), "{\"current\":\"config.json\",\"ok\":true}\n");
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(r.header("Cache-Control"), None);
    assert!(!rig.temp.path().join("a.json").exists());
    assert!(rig.temp.path().join("b.json").exists());
    assert_eq!(
        std::fs::read(rig.temp.path().join("b.json")).unwrap(),
        br#"{"upstream":"http://127.0.0.1:10"}"#
    );
    assert_eq!(rig.config.current_config_path(), rig.temp.config_path);
    assert_eq!(rig.tray_changed_call_count(), 1);
    assert!(rig.switched_paths().is_empty());

    // Rename current config: current path updates and active-config.txt records the new basename (config.go:252-262, state.go:110-117).
    let before_tray = rig.tray_changed_call_count();
    let r = router_call(
        rig.state.clone(),
        "POST",
        "/__renameconfig",
        &[("Content-Type", "application/json")],
        br#"{"old":"config","new":"active2"}"#,
        LOCAL_ROUTER_REMOTE,
    )
    .await;
    assert_eq!(r.status, 200, "rename active: {}", r.text());
    assert_eq!(r.text(), "{\"current\":\"active2.json\",\"ok\":true}\n");
    let new_active = rig.temp.path().join("active2.json");
    assert_eq!(rig.config.current_config_path(), new_active);
    assert!(!rig.temp.config_path.exists());
    assert!(new_active.exists());
    assert_eq!(
        std::fs::read(&rig.temp.active_config).unwrap(),
        b"active2.json",
        "active-config.txt must hold exact basename bytes with no trailing newline"
    );
    assert_eq!(
        rig.config.read_active_config_state(),
        new_active.to_string_lossy().to_string()
    );
    assert_eq!(rig.tray_changed_call_count(), before_tray + 1);

    // Rename a non-current file afterwards must NOT overwrite active-config.txt or current path.
    let r = call_json(
        &rig.state,
        "POST",
        "/__renameconfig",
        r#"{"old":"b.json","new":"c.json"}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["current"], "active2.json");
    assert_eq!(rig.config.current_config_path(), new_active);
    assert_eq!(
        std::fs::read(&rig.temp.active_config).unwrap(),
        b"active2.json"
    );

    // Error branches: missing source, existing target, invalid names, malformed body.
    let tray_now = rig.tray_changed_call_count();
    let r = call_json(
        &rig.state,
        "POST",
        "/__renameconfig",
        r#"{"old":"missing.json","new":"x"}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(r.status, 400);
    assert_eq!(r.text(), "source file does not exist: missing.json\n");

    let r = call_json(
        &rig.state,
        "POST",
        "/__renameconfig",
        r#"{"old":"active2.json","new":"c"}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(r.status, 409);
    assert_eq!(r.text(), "target already exists: c.json\n");
    assert!(new_active.exists() && rig.temp.path().join("c.json").exists());

    for (payload, want_err) in [
        (
            r#"{"old":"../a.json","new":"ok"}"#,
            "invalid source file name\n",
        ),
        (
            r#"{"old":"c.json","new":"a/b"}"#,
            "invalid target file name\n",
        ),
        (r#"{"old":"","new":"ok"}"#, "invalid source file name\n"),
    ] {
        let r = call_json(
            &rig.state,
            "POST",
            "/__renameconfig",
            payload,
            "127.0.0.1:1",
        )
        .await;
        assert_eq!(r.status, 400, "payload {payload}");
        assert_eq!(r.text(), want_err);
    }
    let r = call_json(&rig.state, "POST", "/__renameconfig", "", "127.0.0.1:1").await;
    assert_eq!(r.status, 400);
    assert_eq!(r.text(), "parse failed: EOF\n");
    assert_eq!(rig.tray_changed_call_count(), tray_now);
    assert_eq!(rig.config.current_config_path(), new_active);
}

#[tokio::test]
async fn endpoint_post_delconfig_contract() {
    let rig = new_rig();
    rig.temp
        .write_named("b.json", r#"{"upstream":"http://127.0.0.1:11"}"#);
    rig.temp
        .write_named("c.json", r#"{"upstream":"http://127.0.0.1:12"}"#);
    let body = br#"{"name":"b.json"}"#;

    for remote in ["10.0.0.5:1234", ""] {
        let r = router_call(rig.state.clone(), "POST", "/__delconfig", &[], body, remote).await;
        assert_eq!(r.status, 403);
        assert_eq!(r.text(), "forbidden (local only)\n");
        let r = call_handle(&rig.state, "POST", "/__delconfig", &[], body, remote).await;
        assert_eq!(r.status, 403);
    }
    assert!(rig.temp.path().join("b.json").exists());
    assert_eq!(rig.tray_changed_call_count(), 0);

    for method in ["GET", "PUT", "DELETE"] {
        let r = router_call(
            rig.state.clone(),
            method,
            "/__delconfig",
            &[],
            &[],
            LOCAL_ROUTER_REMOTE,
        )
        .await;
        assert_eq!(r.status, 405);
        assert_eq!(r.text(), "method not allowed\n");
    }

    // Deleting the active config is refused and posts NO tray notification (tray_test.go:211-220, config.go:287-291).
    for active_name in ["config.json", "config"] {
        let b = serde_json::json!({"name": active_name}).to_string();
        let r = router_call(
            rig.state.clone(),
            "POST",
            "/__delconfig",
            &[("Content-Type", "application/json")],
            b.as_bytes(),
            LOCAL_ROUTER_REMOTE,
        )
        .await;
        assert_eq!(r.status, 400, "delete active {active_name:?} must 400");
        assert_eq!(
            r.text(),
            "cannot delete the active config; switch to another config first\n"
        );
        assert!(rig.temp.config_path.exists());
        assert_eq!(rig.tray_changed_call_count(), 0);
    }

    // Deleting non-active files succeeds and notifies tray per deletion (tray_test.go:200-210, config.go:298-305).
    let r = router_call(
        rig.state.clone(),
        "POST",
        "/__delconfig",
        &[("Content-Type", "application/json")],
        body,
        LOCAL_ROUTER_REMOTE,
    )
    .await;
    assert_eq!(r.status, 200, "delete b.json: {}", r.text());
    assert_eq!(r.text(), "{\"ok\":true}\n");
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(r.header("Cache-Control"), None);
    assert!(!rig.temp.path().join("b.json").exists());
    assert_eq!(rig.tray_changed_call_count(), 1);

    // Bare name without .json suffix normalizes via validConfigName.
    let r = call_json(
        &rig.state,
        "POST",
        "/__delconfig",
        r#"{"name":"c"}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(r.status, 200);
    assert!(!rig.temp.path().join("c.json").exists());
    assert_eq!(rig.tray_changed_call_count(), 2);
    assert!(rig.temp.config_path.exists());

    // Cross-surface consistency: /__configs file list no longer shows deleted entries.
    let cfgs = router_call(
        rig.state.clone(),
        "GET",
        "/__configs",
        &[],
        &[],
        LOCAL_ROUTER_REMOTE,
    )
    .await;
    assert_eq!(cfgs.status, 200);
    assert_eq!(cfgs.json()["files"], serde_json::json!(["config.json"]));

    // Missing file, invalid names, malformed body -> 400 and no extra tray callbacks.
    let tray_now = rig.tray_changed_call_count();
    let r = call_json(
        &rig.state,
        "POST",
        "/__delconfig",
        r#"{"name":"missing.json"}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(r.status, 400);
    assert_eq!(r.text(), "file does not exist: missing.json\n");

    for bad_name in ["", "../a.json", "a/b", "a\\b"] {
        let b = serde_json::json!({"name": bad_name}).to_string();
        let r = call_json(&rig.state, "POST", "/__delconfig", &b, "127.0.0.1:1").await;
        assert_eq!(r.status, 400, "bad name {bad_name:?}");
        assert_eq!(r.text(), "invalid config file name\n");
    }

    let r = call_json(&rig.state, "POST", "/__delconfig", "", "127.0.0.1:1").await;
    assert_eq!(r.status, 400);
    assert_eq!(r.text(), "parse failed: EOF\n");
    assert_eq!(rig.tray_changed_call_count(), tray_now);
}

#[test]
fn test_cache_age_grey_and_tooltip_scope() {
    let html = lv::LOG_VIEWER_HTML;
    assert!(
        html.contains(".idle { color:#969696; } .wait { color:#d9b34a; } .active { color:#4ec9b0; } .dead { color:#c75; }"),
        "original pane teal main text CSS must be restored verbatim"
    );
    assert!(
        !html.contains("#flights td {"),
        "table cells must not override the inherited main text color"
    );
    assert!(
        html.contains("f.cacheAge.charAt(0)==='['"),
        "only finished rows' bracketed cacheAge must get the grey span"
    );
    assert!(!html.contains("没有会话标识的请求显示 -"));
    assert!(html.contains("无会话标识的分类器"));
    let en = lv::render_log_viewer_en(html);
    assert!(!en.contains("requests without a session marker show"));
    assert!(en.contains("classifier requests without a session marker"));
    let pair = lv::en_html_repl()
        .iter()
        .find(|p| p[0].starts_with("按会话+路由并沿消息链"))
        .expect("cache age tooltip pair");
    assert!(
        !pair[1].contains('"'),
        "EN tooltip sits inside title=... so it must not contain double quotes"
    );
    assert_eq!(lv::render_log_viewer_en(&pair[0]), pair[1]);
}

#[test]
fn test_lineage_modal_two_line_title_without_total() {
    let html = lv::LOG_VIEWER_HTML;
    assert!(
        html.contains("function lineageTitle(ids){")
            && html.contains("return '#' + cur + ' → … → #' + first;")
            && !html.contains("ids.length <= 8"),
        "lineageTitle must show current id then first id without an id-count summary"
    );
    let line = "    titleEl.innerHTML = '缓存命中明细<br><span style=\"font-size:13px;color:#b8b8b8\">流系列 ' + lineageTitle(res.ids) + '</span>';\n    document.getElementById('cacheModalTotal').textContent = '';";
    assert!(
        html.contains(line),
        "lineage modal must set a two-line title and clear cacheModalTotal"
    );
    let en_line = lv::render_log_viewer_en(line);
    assert!(
        en_line.contains("'Cache-hit details<br>")
            && en_line.contains(">Stream series '")
            && !en_line
                .chars()
                .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
        "EN rendering of lineage modal title must have no leftover Chinese: {en_line}"
    );
}
