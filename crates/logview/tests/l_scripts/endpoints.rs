use p429_logview as lv;

use crate::support::script_harness as sh;
use crate::support::{call_handle, http_get_base, new_rig, router_call, LogviewRig};

fn anchors_for(is_sh: bool, is_grok: bool) -> Vec<&'static str> {
    if is_grok {
        if is_sh {
            lv::GROK_SH_ANCHORS.to_vec()
        } else {
            lv::GROK_PS1_ANCHORS.to_vec()
        }
    } else if is_sh {
        // All 4 non-Grok sh anchors share the same shape; fetch from Claude/Codex constants explicitly.
        lv::CODEX_SH_ANCHORS.to_vec()
    } else {
        lv::CODEX_PS1_ANCHORS.to_vec()
    }
}

async fn assert_endpoint_common(rig: &LogviewRig, path: &str, is_sh: bool, is_grok: bool) {
    let r = router_call(rig.state.clone(), "GET", path, &[], b"", "127.0.0.1:50000").await;
    assert_eq!(r.status, 200, "GET {path} status: {}", r.text());
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(r.header("Cache-Control").as_deref(), Some("no-store"));
    for a in anchors_for(is_sh, is_grok) {
        assert!(
            r.text().contains(a),
            "GET {path} missing default anchor {a:?}"
        );
    }
    if is_sh {
        assert!(
            r.body.starts_with(b"#!"),
            "GET {path} sh must start with shebang"
        );
        assert!(
            !r.body.contains(&b'\r'),
            "GET {path} sh must not contain CR"
        );
    } else {
        assert!(
            !r.body.starts_with(&[0xEF, 0xBB, 0xBF]),
            "GET {path} ps1 must not start with BOM"
        );
    }
    assert!(r.text().contains("严禁把模型名字显式写到编程工具的配置里"));

    let q = "?base=http://127.0.0.1:8081/v1&ctx=131072&compact=90&action=restore&model=zzlegacy";
    let baked = router_call(
        rig.state.clone(),
        "GET",
        &format!("{path}{q}"),
        &[],
        b"",
        "127.0.0.1:50000",
    )
    .await;
    assert_eq!(baked.status, 200);
    assert_eq!(
        baked.header("Content-Type").as_deref(),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(baked.header("Cache-Control").as_deref(), Some("no-store"));
    let (b_anchor, c_anchor, k_anchor, a_anchor) = if is_sh {
        (
            "BAKED_BASE_URL='http://127.0.0.1:8081/v1'",
            "BAKED_CONTEXT_WINDOW='131072'",
            "BAKED_COMPACT_PERCENT='90'",
            "BAKED_ACTION='restore'",
        )
    } else {
        (
            "$BAKED_BASE_URL = 'http://127.0.0.1:8081/v1'",
            "$BAKED_CONTEXT_WINDOW = '131072'",
            "$BAKED_COMPACT_PERCENT = '90'",
            "$BAKED_ACTION = 'restore'",
        )
    };
    let bt = baked.text();
    for want in [b_anchor, c_anchor, k_anchor, a_anchor] {
        assert!(bt.contains(want), "GET {path} baked body missing {want:?}");
    }
    assert!(
        !bt.contains("zzlegacy"),
        "legacy model param must not be baked"
    );
    if is_sh {
        assert!(!baked.body.contains(&b'\r'));
    } else {
        assert!(!baked.body.starts_with(&[0xEF, 0xBB, 0xBF]));
    }

    // Legacy model restore sentinel bakes restore action.
    let legacy = router_call(
        rig.state.clone(),
        "GET",
        &format!("{path}?model=__restore__"),
        &[],
        b"",
        "127.0.0.1:50000",
    )
    .await;
    assert_eq!(legacy.status, 200);
    let want_restore = if is_sh {
        "BAKED_ACTION='restore'"
    } else {
        "$BAKED_ACTION = 'restore'"
    };
    assert!(legacy.text().contains(want_restore));

    if is_grok {
        for val in ["0", "1"] {
            let cg = router_call(
                rig.state.clone(),
                "GET",
                &format!("{path}?cache={val}"),
                &[],
                b"",
                "127.0.0.1:50000",
            )
            .await;
            assert_eq!(cg.status, 200);
            let want_cache = if is_sh {
                format!("BAKED_CACHE_FRIENDLY='{val}'")
            } else {
                format!("$BAKED_CACHE_FRIENDLY = '{val}'")
            };
            assert!(
                cg.text().contains(&want_cache),
                "GET {path}?cache={val} missing {want_cache}"
            );
        }
    }

    let long_base = format!("{path}?base=http://{}", "a".repeat(200));
    let bad_cases: Vec<(String, &str)> = vec![
        (
            format!("{path}?base=javascript:x"),
            "base parameter is not a valid http(s) URL\n",
        ),
        (
            format!("{path}?base=http://x%27y"),
            "base parameter is not a valid http(s) URL\n",
        ),
        (long_base, "base parameter is not a valid http(s) URL\n"),
        (
            format!("{path}?ctx=abc"),
            "ctx parameter must be an integer in 4096..2000000\n",
        ),
        (
            format!("{path}?ctx=4095"),
            "ctx parameter must be an integer in 4096..2000000\n",
        ),
        (
            format!("{path}?ctx=2000001"),
            "ctx parameter must be an integer in 4096..2000000\n",
        ),
        (
            format!("{path}?ctx=12345678"),
            "ctx parameter must be an integer in 4096..2000000\n",
        ),
        (
            format!("{path}?compact=0"),
            "compact parameter must be an integer in 1..99\n",
        ),
        (
            format!("{path}?compact=100"),
            "compact parameter must be an integer in 1..99\n",
        ),
        (
            format!("{path}?compact=9%270"),
            "compact parameter must be an integer in 1..99\n",
        ),
        (
            format!("{path}?action=keep"),
            "action parameter must be restore\n",
        ),
        (
            format!("{path}?action=RESTORE"),
            "action parameter must be restore\n",
        ),
    ];
    for (target, want_body) in bad_cases {
        let br = router_call(
            rig.state.clone(),
            "GET",
            &target,
            &[],
            b"",
            "127.0.0.1:50000",
        )
        .await;
        assert_eq!(br.status, 400, "GET {target} must be 400: {}", br.text());
        assert_eq!(br.text(), want_body, "GET {target} 400 body mismatch");
        assert_eq!(
            br.header("Content-Type").as_deref(),
            Some("text/plain; charset=utf-8")
        );
    }

    if is_grok {
        for target in [
            format!("{path}?cache=2"),
            format!("{path}?cache=-1"),
            format!("{path}?cache=true"),
        ] {
            let cr = router_call(
                rig.state.clone(),
                "GET",
                &target,
                &[],
                b"",
                "127.0.0.1:50000",
            )
            .await;
            assert_eq!(cr.status, 400, "GET {target} must be 400");
            assert_eq!(cr.text(), "cache parameter must be 0 or 1\n");
        }
    } else {
        let ignored_cache = router_call(
            rig.state.clone(),
            "GET",
            &format!("{path}?cache=2"),
            &[],
            b"",
            "127.0.0.1:50000",
        )
        .await;
        assert_eq!(
            ignored_cache.status, 200,
            "non-Grok endpoints ignore cache param"
        );
    }

    // Non-local and missing ConnectInfo -> 403 via router; non-local via handle_http -> 403.
    for rem in ["10.0.0.5:1234", "192.0.2.1:1234", ""] {
        let nr = router_call(rig.state.clone(), "GET", path, &[], b"", rem).await;
        assert_eq!(nr.status, 403, "router GET {path} from {rem:?} must be 403");
        assert_eq!(nr.text(), "forbidden (local only)\n");
    }
    let hr = call_handle(&rig.state, "GET", path, &[], b"", "10.0.0.5:1234").await;
    assert_eq!(hr.status, 403);
    assert_eq!(hr.text(), "forbidden (local only)\n");

    // Also exercise over real loopback TCP server (127.0.0.1:0, ConnectInfo populated from socket).
    let (base, handle) = sh::start_script_server(rig.state.clone()).await;
    let http_ok = http_get_base(
        &base,
        &format!("{path}?base=http://127.0.0.1:8081/v1&ctx=131072"),
    )
    .await;
    assert_eq!(
        http_ok.status,
        200,
        "real HTTP GET {path} failed: {}",
        http_ok.text()
    );
    assert_eq!(
        http_ok.header("Content-Type").as_deref(),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(http_ok.header("Cache-Control").as_deref(), Some("no-store"));
    let http_bad = http_get_base(&base, &format!("{path}?ctx=4095")).await;
    assert_eq!(http_bad.status, 400);
    assert_eq!(
        http_bad.text(),
        "ctx parameter must be an integer in 4096..2000000\n"
    );
    handle.abort();
}

#[tokio::test]
async fn endpoint_get_claude_setup_ps1_contract() {
    let rig = new_rig();
    assert_endpoint_common(&rig, "/__claudesetup.ps1", false, false).await;
    let r = router_call(
        rig.state.clone(),
        "GET",
        "/__claudesetup.ps1",
        &[],
        b"",
        "127.0.0.1:50000",
    )
    .await;
    assert_eq!(count_str(&r.text(), "$BAKED_BASE_URL = ''"), 1);
    assert_eq!(count_str(&r.text(), "$BAKED_CONTEXT_WINDOW = ''"), 1);
    assert_eq!(count_str(&r.text(), "$BAKED_COMPACT_PERCENT = ''"), 1);
    assert_eq!(count_str(&r.text(), "$BAKED_ACTION = ''"), 1);
}

#[tokio::test]
async fn endpoint_get_claude_setup_sh_contract() {
    let rig = new_rig();
    assert_endpoint_common(&rig, "/__claudesetup.sh", true, false).await;
    let r = router_call(
        rig.state.clone(),
        "GET",
        "/__claudesetup.sh",
        &[],
        b"",
        "127.0.0.1:50000",
    )
    .await;
    assert_eq!(count_str(&r.text(), "BAKED_BASE_URL=''"), 1);
    assert_eq!(count_str(&r.text(), "BAKED_CONTEXT_WINDOW=''"), 1);
    assert_eq!(count_str(&r.text(), "BAKED_COMPACT_PERCENT=''"), 1);
    assert_eq!(count_str(&r.text(), "BAKED_ACTION=''"), 1);
}

#[tokio::test]
async fn endpoint_get_codex_setup_ps1_contract() {
    let rig = new_rig();
    assert_endpoint_common(&rig, "/__codexsetup.ps1", false, false).await;
    let r = router_call(
        rig.state.clone(),
        "GET",
        "/__codexsetup.ps1",
        &[],
        b"",
        "127.0.0.1:50000",
    )
    .await;
    assert_eq!(count_str(&r.text(), "$BAKED_BASE_URL = ''"), 1);
    assert_eq!(count_str(&r.text(), "$BAKED_CONTEXT_WINDOW = ''"), 1);
    assert_eq!(count_str(&r.text(), "$BAKED_COMPACT_PERCENT = ''"), 1);
    assert_eq!(count_str(&r.text(), "$BAKED_ACTION = ''"), 1);
}

#[tokio::test]
async fn endpoint_get_codex_setup_sh_contract() {
    let rig = new_rig();
    assert_endpoint_common(&rig, "/__codexsetup.sh", true, false).await;
    let r = router_call(
        rig.state.clone(),
        "GET",
        "/__codexsetup.sh",
        &[],
        b"",
        "127.0.0.1:50000",
    )
    .await;
    assert_eq!(count_str(&r.text(), "BAKED_BASE_URL=''"), 1);
    assert_eq!(count_str(&r.text(), "BAKED_CONTEXT_WINDOW=''"), 1);
    assert_eq!(count_str(&r.text(), "BAKED_COMPACT_PERCENT=''"), 1);
    assert_eq!(count_str(&r.text(), "BAKED_ACTION=''"), 1);
}

#[tokio::test]
async fn endpoint_get_grok_setup_ps1_contract() {
    let rig = new_rig();
    assert_endpoint_common(&rig, "/__groksetup.ps1", false, true).await;
    let r = router_call(
        rig.state.clone(),
        "GET",
        "/__groksetup.ps1",
        &[],
        b"",
        "127.0.0.1:50000",
    )
    .await;
    for a in lv::GROK_PS1_ANCHORS {
        assert_eq!(count_str(&r.text(), a), 1, "anchor {a} count");
    }
}

#[tokio::test]
async fn endpoint_get_grok_setup_sh_contract() {
    let rig = new_rig();
    assert_endpoint_common(&rig, "/__groksetup.sh", true, true).await;
    let r = router_call(
        rig.state.clone(),
        "GET",
        "/__groksetup.sh",
        &[],
        b"",
        "127.0.0.1:50000",
    )
    .await;
    for a in lv::GROK_SH_ANCHORS {
        assert_eq!(count_str(&r.text(), a), 1, "anchor {a} count");
    }
}

fn count_str(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}
