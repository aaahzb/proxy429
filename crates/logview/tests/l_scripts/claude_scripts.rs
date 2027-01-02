use p429_logview as lv;

use crate::helpers;
use crate::support::script_harness as sh;
use crate::support::{assert_pure_ascii, count_subslice, new_rig, router_call};

#[tokio::test]
async fn test_claude_setup_ps1_markers() {
    // claude_test.go:21-72
    let tpl = lv::CLAUDE_SETUP_PS1;
    for anchor in lv::CLAUDE_PS1_ANCHORS {
        assert_eq!(
            count_subslice(tpl, anchor.as_bytes()),
            1,
            "claude-setup.ps1 anchor {anchor:?} must appear exactly once"
        );
    }
    for marker in [
        "env-v2",
        "env-v1",
        r"[Environment]::SetEnvironmentVariable($Name, $Value, 'User')",
        "'ANTHROPIC_BASE_URL'",
        "'ANTHROPIC_AUTH_TOKEN'",
        "'CLAUDE_CODE_AUTO_COMPACT_WINDOW'",
        "'ANTHROPIC_MODEL'",
        r"if ($cur -ne $p.Wrote) {",
        r#"if ("$_" -ne $ABORT_SENTINEL) { throw }"#,
        "backup-proxy429",
        "$Manifest.tmp.$PID",
        r"if ($map['format'] -eq 'env-v2') {",
        r"return '(hidden)'",
        "[long][math]::Floor([double]$ctx * [double]$compact / 100.0)",
    ] {
        assert!(
            count_subslice(tpl, marker.as_bytes()) >= 1,
            "claude-setup.ps1 missing marker {marker:?}"
        );
    }
    assert_eq!(
        count_subslice(tpl, b"__restore__"),
        0,
        "claude-setup.ps1 must not contain __restore__"
    );
    assert_eq!(
        count_subslice(tpl, b"__keep__"),
        0,
        "claude-setup.ps1 must not contain __keep__"
    );
    assert_eq!(
        count_subslice(tpl, b"$BAKED_MODEL"),
        0,
        "claude-setup.ps1 must not contain $BAKED_MODEL"
    );
    assert_pure_ascii("claude-setup.ps1", tpl);
    assert!(
        count_subslice(tpl, b"$DEFAULT_BASE_URL = 'http://127.0.0.1:8080'") >= 1,
        "claude-setup.ps1 default base_url must be http://127.0.0.1:8080"
    );
}

#[tokio::test]
async fn test_claude_setup_sh_markers() {
    // claude_test.go:73-118
    let tpl = lv::CLAUDE_SETUP_SH;
    for anchor in lv::CLAUDE_SH_ANCHORS {
        assert_eq!(
            count_subslice(tpl, anchor.as_bytes()),
            1,
            "claude-setup.sh anchor {anchor:?} must appear exactly once"
        );
    }
    assert_pure_ascii("claude-setup.sh", tpl);
    assert!(
        tpl.starts_with(b"#!"),
        "claude-setup.sh must start with shebang #!"
    );
    for marker in [
        "backup-proxy429",
        "rc-v1",
        "# >>> proxy429 claude code setup >>>",
        "# <<< proxy429 claude code setup <<<",
        "export ANTHROPIC_BASE_URL=",
        "export ANTHROPIC_AUTH_TOKEN=",
        "export CLAUDE_CODE_AUTO_COMPACT_WINDOW=",
        "DEFAULT_CTX='262144'",
        "DEFAULT_COMPACT='95'",
        "AUTO_COMPACT_WINDOW=$(( CTX_WINDOW * COMPACT_PERCENT / 100 ))",
        "${SHELL:-}",
        r#"_strip_block "$rc" > "$tmp""#,
        "[ ! -t 0 ]",
        "< /dev/tty",
        "_resolve_path",
        "Darwin",
        r#"if (skip && buf != "")"#,
        "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
    ] {
        assert!(
            count_subslice(tpl, marker.as_bytes()) >= 1,
            "claude-setup.sh missing marker {marker:?}"
        );
    }
    for banned in [
        "__restore__",
        "__keep__",
        "BAKED_MODEL",
        "export ANTHROPIC_MODEL=",
    ] {
        assert_eq!(
            count_subslice(tpl, banned.as_bytes()),
            0,
            "claude-setup.sh must not contain {banned:?}"
        );
    }
}

#[tokio::test]
async fn test_claude_script_handler_bake() {
    // claude_test.go:119-174
    let rig = new_rig();
    let qs = "?base=http://127.0.0.1:8080&ctx=131072&compact=90&action=restore&model=zzlegacy";

    let r = helpers::call_claude_handler(
        &rig.state,
        lv::CLAUDE_SETUP_PS1,
        &lv::CLAUDE_PS1_ANCHORS,
        false,
        &format!("/__claudesetup.ps1{qs}"),
        "127.0.0.1:43210",
    )
    .await;
    assert_eq!(r.status, 200);
    for want in [
        "$BAKED_BASE_URL = 'http://127.0.0.1:8080'",
        "$BAKED_CONTEXT_WINDOW = '131072'",
        "$BAKED_COMPACT_PERCENT = '90'",
        "$BAKED_ACTION = 'restore'",
    ] {
        assert!(
            helpers::contains_bytes(&r.body, want.as_bytes()),
            "ps1 bake missing {want:?}"
        );
    }
    assert!(
        !helpers::contains_bytes(&r.body, b"zzlegacy"),
        "legacy model must not be baked"
    );
    assert!(
        !r.body.starts_with(&[0xEF, 0xBB, 0xBF]),
        "ps1 body must not start with BOM"
    );

    let r = helpers::call_claude_handler(
        &rig.state,
        lv::CLAUDE_SETUP_SH,
        &lv::CLAUDE_SH_ANCHORS,
        true,
        &format!("/__claudesetup.sh{qs}"),
        "127.0.0.1:43210",
    )
    .await;
    assert_eq!(r.status, 200);
    for want in [
        "BAKED_BASE_URL='http://127.0.0.1:8080'",
        "BAKED_CONTEXT_WINDOW='131072'",
        "BAKED_COMPACT_PERCENT='90'",
        "BAKED_ACTION='restore'",
    ] {
        assert!(
            helpers::contains_bytes(&r.body, want.as_bytes()),
            "sh bake missing {want:?}"
        );
    }
    assert!(!r.body.contains(&b'\r'), "sh body must not contain CR");

    let r = helpers::call_claude_handler(
        &rig.state,
        lv::CLAUDE_SETUP_SH,
        &lv::CLAUDE_SH_ANCHORS,
        true,
        "/__claudesetup.sh",
        "127.0.0.1:43210",
    )
    .await;
    assert_eq!(r.status, 200);
    for want in [
        "BAKED_BASE_URL=''",
        "BAKED_CONTEXT_WINDOW=''",
        "BAKED_COMPACT_PERCENT=''",
        "BAKED_ACTION=''",
        "DEFAULT_CTX='262144'",
        "DEFAULT_COMPACT='95'",
    ] {
        assert!(
            helpers::contains_bytes(&r.body, want.as_bytes()),
            "sh default bake missing {want:?}"
        );
    }
}

#[tokio::test]
async fn test_claude_script_handler_validation() {
    // claude_test.go:175-214
    let rig = new_rig();
    for target in [
        "/__claudesetup.ps1?base=javascript:x",
        "/__claudesetup.ps1?base=http://x%27y",
        "/__claudesetup.ps1?ctx=abc",
        "/__claudesetup.ps1?ctx=4095",
        "/__claudesetup.ps1?compact=100",
        "/__claudesetup.ps1?compact=9%270",
        "/__claudesetup.ps1?action=keep",
    ] {
        let r = helpers::call_claude_handler(
            &rig.state,
            lv::CLAUDE_SETUP_PS1,
            &lv::CLAUDE_PS1_ANCHORS,
            false,
            target,
            "127.0.0.1:43210",
        )
        .await;
        assert_eq!(r.status, 400, "{target} must return 400, got {}", r.text());
    }

    let cases: [(bool, &str, &str); 5] = [
        (
            false,
            "/__claudesetup.ps1?action=restore",
            "$BAKED_ACTION = 'restore'",
        ),
        (
            true,
            "/__claudesetup.sh?action=restore",
            "BAKED_ACTION='restore'",
        ),
        (
            false,
            "/__claudesetup.ps1?model=__restore__",
            "$BAKED_ACTION = 'restore'",
        ),
        (
            true,
            "/__claudesetup.sh?model=__restore__",
            "BAKED_ACTION='restore'",
        ),
        (true, "/__claudesetup.sh", "BAKED_ACTION=''"),
    ];
    for (is_sh, target, want) in cases {
        let (tpl, anchors): (&[u8], &[&str]) = if is_sh {
            (lv::CLAUDE_SETUP_SH, &lv::CLAUDE_SH_ANCHORS)
        } else {
            (lv::CLAUDE_SETUP_PS1, &lv::CLAUDE_PS1_ANCHORS)
        };
        let r = helpers::call_claude_handler(
            &rig.state,
            tpl,
            anchors,
            is_sh,
            target,
            "127.0.0.1:43210",
        )
        .await;
        assert_eq!(r.status, 200, "{target} status must be 200");
        assert!(
            helpers::contains_bytes(&r.body, want.as_bytes()),
            "{target} missing {want:?}"
        );
    }
}

#[tokio::test]
async fn test_claude_script_handler_local_only() {
    // claude_test.go:215-226 (httptest.NewRequest default RemoteAddr = 192.0.2.1:1234)
    let rig = new_rig();
    let r = helpers::call_claude_handler(
        &rig.state,
        lv::CLAUDE_SETUP_PS1,
        &lv::CLAUDE_PS1_ANCHORS,
        false,
        "/__claudesetup.ps1",
        "192.0.2.1:1234",
    )
    .await;
    assert_eq!(r.status, 403);
    assert_eq!(r.text(), "forbidden (local only)\n");

    // Positive control: local request reaches the handler and returns 200; router mount also 403s non-local.
    let ok = helpers::call_claude_handler(
        &rig.state,
        lv::CLAUDE_SETUP_PS1,
        &lv::CLAUDE_PS1_ANCHORS,
        false,
        "/__claudesetup.ps1",
        "127.0.0.1:43210",
    )
    .await;
    assert_eq!(ok.status, 200);
    let rr = router_call(
        rig.state.clone(),
        "GET",
        "/__claudesetup.ps1",
        &[],
        b"",
        "10.0.0.5:1234",
    )
    .await;
    assert_eq!(rr.status, 403);
}

#[tokio::test]
async fn test_log_viewer_setup_client_switch() {
    // claude_test.go:227-285
    let html = lv::LOG_VIEWER_HTML;
    for want in [
        r#"id="setupClient""#,
        r#"id="setupCtx""#,
        r#"id="setupCompact""#,
        r#"id="codexBox""#,
        r#"id="grokBox""#,
        r#"id="claudeBox""#,
        r#"id="codexAction""#,
        r#"id="grokAction""#,
        r#"id="claudeAction""#,
        r#"id="claudeCmdWin""#,
        r#"id="claudeCmdSh""#,
        "document.getElementById('setupClient').onchange = () => {",
        "syncWindowDefaultsForTool(v);",
        "showSetupClient(v);",
        "document.getElementById('codexBox').style.display = (v === 'codex') ? '' : 'none';",
        "document.getElementById('grokBox').style.display = (v === 'grok') ? '' : 'none';",
        "document.getElementById('claudeBox').style.display = (v === 'claude') ? '' : 'none';",
        "if(v === 'grok') genGrokCmds();",
        "else if(v === 'claude') genClaudeCmds();",
        "else genCodexCmds();",
        "/__claudesetup.ps1?",
        "/__claudesetup.sh?",
        "const addr = String(c.listen || '').trim();",
        "if(document.getElementById('claudeAction').value === '__restore__'){",
        "codexScriptCmds('action=restore')",
        "grokScriptCmds('action=restore')",
        "claudeScriptCmds('action=restore')",
    ] {
        assert!(html.contains(want), "logViewerHTML missing {want:?}");
    }
    assert!(
        html.matches("genClaudeCmds();").count() >= 4,
        "genClaudeCmds(); count = {} (expected >= 4)",
        html.matches("genClaudeCmds();").count()
    );
    let b = html.as_bytes();
    let start = helpers::find_subslice(b, br#"id="setupClient""#)
        .map(|i| i as i64)
        .unwrap_or(-1);
    let ctx_at = helpers::find_subslice(b, br#"id="setupCtx""#)
        .map(|i| i as i64)
        .unwrap_or(-1);
    let compact_at = helpers::find_subslice(b, br#"id="setupCompact""#)
        .map(|i| i as i64)
        .unwrap_or(-1);
    let codex_at = helpers::find_subslice(b, br#"id="codexBox""#)
        .map(|i| i as i64)
        .unwrap_or(-1);
    assert!(
        start >= 0 && start < ctx_at && ctx_at < compact_at && compact_at < codex_at,
        "row order (setupClient/setupCtx/setupCompact/codexBox) = {start}/{ctx_at}/{compact_at}/{codex_at}"
    );
    let seg = &b[start as usize..compact_at as usize];
    assert_eq!(
        count_subslice(seg, b"</div>"),
        0,
        "</div> between setupClient and setupCompact"
    );
}

#[tokio::test]
async fn test_claude_script_handler_byte_hygiene() {
    // claude_test.go:286-304
    let rig = new_rig();
    let crlf = String::from_utf8_lossy(lv::CLAUDE_SETUP_SH).replace('\n', "\r\n");
    let r = helpers::call_claude_handler(
        &rig.state,
        crlf.as_bytes(),
        &lv::CLAUDE_SH_ANCHORS,
        true,
        "/__claudesetup.sh",
        "127.0.0.1:43210",
    )
    .await;
    assert_eq!(r.status, 200);
    assert!(
        !r.body.contains(&b'\r'),
        "CRLF sh template still has CR after serving"
    );
    assert!(
        helpers::contains_bytes(&r.body, b"#!/"),
        "sanity: body is the shell script"
    );

    let mut bom = vec![0xEF, 0xBB, 0xBF];
    bom.extend_from_slice(lv::CLAUDE_SETUP_PS1);
    let r = helpers::call_claude_handler(
        &rig.state,
        &bom,
        &lv::CLAUDE_PS1_ANCHORS,
        false,
        "/__claudesetup.ps1",
        "127.0.0.1:43210",
    )
    .await;
    assert_eq!(r.status, 200);
    assert!(
        !r.body.starts_with(&[0xEF, 0xBB, 0xBF]),
        "BOM ps1 template still has BOM after serving"
    );
    assert!(
        helpers::contains_bytes(&r.body, b"$BAKED_ACTION"),
        "sanity: body is the ps1 script"
    );
}

#[tokio::test]
async fn test_claude_script_ps1_lifecycle() {
    if sh::skip_no_powershell("test_claude_script_ps1_lifecycle") {
        return;
    }
    // claude_script_test.go:126-188
    let home_dir = tempfile::tempdir().unwrap();
    let env_dir = tempfile::tempdir().unwrap();
    let home = home_dir.path();
    let env = env_dir.path();
    sh::seed_user_env(env, "ANTHROPIC_BASE_URL", "http://old:1234");
    sh::seed_user_env(env, "ANTHROPIC_AUTH_TOKEN", "real-key-TEST-ONLY");
    sh::seed_user_env(env, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", "111");
    sh::seed_user_env(env, "ANTHROPIC_MODEL", "claude-opus-pin");

    let rig = new_rig();
    let manifest_path = home.join("backup-proxy429").join("manifest.txt");
    let s1 = helpers::bake_body(
        &rig.state,
        "/__claudesetup.ps1?base=http://127.0.0.1:8080&ctx=131072&compact=90",
    )
    .await;
    let out1 = sh::must_run_claude_ps1(&s1, home, env, "").await;
    let want_manifest = "format=env-v2\n\
        prev_base_url=http://old:1234\n\
        wrote_base_url=http://127.0.0.1:8080\n\
        prev_auth_token=real-key-TEST-ONLY\n\
        wrote_auth_token=proxy429\n\
        prev_auto_compact_window=111\n\
        wrote_auto_compact_window=117964\n";
    assert_eq!(helpers::read_text(&manifest_path), want_manifest);
    sh::assert_user_env(env, "ANTHROPIC_BASE_URL", "http://127.0.0.1:8080");
    sh::assert_user_env(env, "ANTHROPIC_AUTH_TOKEN", "proxy429");
    sh::assert_user_env(env, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", "117964");
    sh::assert_user_env(env, "ANTHROPIC_MODEL", "claude-opus-pin");
    assert!(
        out1.contains("CLAUDE_CODE_AUTO_COMPACT_WINDOW=117964"),
        "install output missing window:\n{out1}"
    );
    assert!(
        out1.contains("ANTHROPIC_MODEL is set"),
        "install must warn about user ANTHROPIC_MODEL:\n{out1}"
    );

    let s2 = helpers::bake_body(
        &rig.state,
        "/__claudesetup.ps1?base=http://127.0.0.1:8080&ctx=200000&compact=85",
    )
    .await;
    sh::must_run_claude_ps1(&s2, home, env, "").await;
    sh::assert_user_env(env, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", "170000");
    let want_refreshed = want_manifest.replacen(
        "wrote_auto_compact_window=117964",
        "wrote_auto_compact_window=170000",
        1,
    );
    assert_eq!(helpers::read_text(&manifest_path), want_refreshed);

    let s3 = helpers::bake_body(&rig.state, "/__claudesetup.ps1?action=restore").await;
    let out3 = sh::must_run_claude_ps1(&s3, home, env, "y\n").await;
    sh::assert_user_env(env, "ANTHROPIC_BASE_URL", "http://old:1234");
    sh::assert_user_env(env, "ANTHROPIC_AUTH_TOKEN", "real-key-TEST-ONLY");
    sh::assert_user_env(env, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", "111");
    sh::assert_user_env(env, "ANTHROPIC_MODEL", "claude-opus-pin");
    helpers::assert_not_exists(
        &home.join("backup-proxy429"),
        "restore must delete backup dir",
    );
    assert!(
        out3.contains("ANTHROPIC_BASE_URL restored to 'http://old:1234'"),
        "restore output:\n{out3}"
    );
    assert!(
        out3.contains("(hidden)"),
        "restore listing must hide token:\n{out3}"
    );
    assert!(
        !out3.contains("real-key-TEST-ONLY"),
        "restore must never echo real token:\n{out3}"
    );
}

#[tokio::test]
async fn test_claude_script_ps1_restore_leaves_edited_value() {
    if sh::skip_no_powershell("test_claude_script_ps1_restore_leaves_edited_value") {
        return;
    }
    // claude_script_test.go:189-215
    let home_dir = tempfile::tempdir().unwrap();
    let env_dir = tempfile::tempdir().unwrap();
    let home = home_dir.path();
    let env = env_dir.path();
    let rig = new_rig();

    let s1 = helpers::bake_body(
        &rig.state,
        "/__claudesetup.ps1?base=http://127.0.0.1:8080&ctx=262144&compact=95",
    )
    .await;
    sh::must_run_claude_ps1(&s1, home, env, "").await;
    sh::assert_user_env(env, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", "249036");

    sh::seed_user_env(env, "ANTHROPIC_BASE_URL", "http://custom:9999");
    let sr = helpers::bake_body(&rig.state, "/__claudesetup.ps1?action=restore").await;
    let out = sh::must_run_claude_ps1(&sr, home, env, "y\n").await;
    sh::assert_user_env(env, "ANTHROPIC_BASE_URL", "http://custom:9999");
    assert!(
        out.contains("ANTHROPIC_BASE_URL is no longer the value the setup wrote; left untouched."),
        "restore should report edited value left untouched:\n{out}"
    );
    sh::assert_user_env_unset(env, "ANTHROPIC_AUTH_TOKEN");
    sh::assert_user_env_unset(env, "CLAUDE_CODE_AUTO_COMPACT_WINDOW");
    helpers::assert_not_exists(
        &home.join("backup-proxy429"),
        "restore must delete backup dir",
    );
}

#[tokio::test]
async fn test_claude_script_ps1_legacy_v1_upgrade() {
    if sh::skip_no_powershell("test_claude_script_ps1_legacy_v1_upgrade") {
        return;
    }
    // claude_script_test.go:216-265
    let home_dir = tempfile::tempdir().unwrap();
    let env_dir = tempfile::tempdir().unwrap();
    let home = home_dir.path();
    let env = env_dir.path();
    let manifest_dir = home.join("backup-proxy429");
    std::fs::create_dir_all(&manifest_dir).unwrap();
    let legacy = "format=env-v1\n\
        prev_base_url=__UNSET__\n\
        wrote_base_url=http://127.0.0.1:8080\n\
        prev_auth_token=__UNSET__\n\
        wrote_auth_token=proxy429\n\
        prev_model=__UNSET__\n\
        wrote_model=claude-opus-legacy\n";
    helpers::write_text(&manifest_dir.join("manifest.txt"), legacy);
    sh::seed_user_env(env, "ANTHROPIC_BASE_URL", "http://127.0.0.1:8080");
    sh::seed_user_env(env, "ANTHROPIC_AUTH_TOKEN", "proxy429");
    sh::seed_user_env(env, "ANTHROPIC_MODEL", "claude-opus-legacy");

    let rig = new_rig();
    let s1 = helpers::bake_body(
        &rig.state,
        "/__claudesetup.ps1?base=http://127.0.0.1:8080&ctx=131072&compact=90",
    )
    .await;
    let out = sh::must_run_claude_ps1(&s1, home, env, "").await;
    assert!(
        out.contains("reverted ANTHROPIC_MODEL pinned by the previous setup (removed)"),
        "upgrade over env-v1 must revert model pin:\n{out}"
    );
    sh::assert_user_env_unset(env, "ANTHROPIC_MODEL");
    sh::assert_user_env(env, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", "117964");
    let want_manifest = "format=env-v2\n\
        prev_base_url=__UNSET__\n\
        wrote_base_url=http://127.0.0.1:8080\n\
        prev_auth_token=__UNSET__\n\
        wrote_auth_token=proxy429\n\
        prev_auto_compact_window=__UNSET__\n\
        wrote_auto_compact_window=117964\n";
    let manifest_path = manifest_dir.join("manifest.txt");
    assert_eq!(helpers::read_text(&manifest_path), want_manifest);

    let sr = helpers::bake_body(&rig.state, "/__claudesetup.ps1?action=restore").await;
    sh::must_run_claude_ps1(&sr, home, env, "y\n").await;
    sh::assert_user_env_unset(env, "ANTHROPIC_BASE_URL");
    sh::assert_user_env_unset(env, "ANTHROPIC_AUTH_TOKEN");
    sh::assert_user_env_unset(env, "CLAUDE_CODE_AUTO_COMPACT_WINDOW");
    sh::assert_user_env_unset(env, "ANTHROPIC_MODEL");
}

#[tokio::test]
async fn test_claude_script_sh_lifecycle() {
    // claude_script_test.go:266-376 — go_baseline_skipped in Go CI (no sh); MUST run for real on MSYS sh.exe.
    sh::test_msys_sh_available();
    let sh_path = sh::msys_sh();
    if cfg!(windows) {
        let norm_sh = sh_path
            .to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase();
        assert!(
            norm_sh.ends_with(r"\usr\bin\sh.exe"),
            "MSYS sh.exe path: {}",
            sh_path.display()
        );
    }
    {
        let probe_dir = tempfile::tempdir().unwrap();
        let probe_env = sh::sh_child_env(probe_dir.path(), &[], &[]);
        let probe = sh::run_sh_c(
            "printf '%s\\n' \"$BASH_VERSION\"",
            &probe_env,
            probe_dir.path(),
            15,
        )
        .await;
        assert!(
            probe.status.success(),
            "sh probe failed: {}",
            sh::combined_output(&probe)
        );
        let ptxt = String::from_utf8_lossy(&probe.stdout);
        if cfg!(windows) {
            let probe2 = sh::run_sh_c(
                "[ -d /c/Windows ] && echo IS_MSYS",
                &probe_env,
                probe_dir.path(),
                15,
            )
            .await;
            assert!(
                probe2.status.success(),
                "MSYS sh probe failed: {}",
                sh::combined_output(&probe2)
            );
            assert!(
                String::from_utf8_lossy(&probe2.stdout).contains("IS_MSYS"),
                "shell must be MSYS (sees /c/Windows)"
            );
            assert!(
                ptxt.contains("5."),
                "expected bash 5.x BASH_VERSION, got:\n{ptxt}"
            );
        } else if !ptxt.trim().is_empty() {
            assert!(
                ptxt.contains('.'),
                "expected a bash version string, got:\n{ptxt}"
            );
        }
    }

    let work = tempfile::tempdir().unwrap();
    let home = work.path().join("claude-home");
    std::fs::create_dir_all(&home).unwrap();
    let stub_dir = work.path().join("stub");
    sh::write_sh_stubs(&stub_dir).unwrap();

    let rc_name = sh::bash_rc_name();
    let rc_path = home.join(rc_name);
    let seed = "# user line\nexport FOO=1\n";
    helpers::write_text(&rc_path, seed);
    let home_msys = sh::msys_forward_path(&home);

    let rig = new_rig();
    let state = rig.state.clone();
    let run = |q: &str, stdin: &[u8]| {
        let state = state.clone();
        let home = home.clone();
        let home_msys = home_msys.clone();
        let stub_dir = stub_dir.clone();
        let q = q.to_string();
        let stdin = stdin.to_vec();
        async move {
            let body = helpers::bake_body(&state, &format!("/__claudesetup.sh{q}")).await;
            let script_dir = tempfile::tempdir().unwrap();
            let script_path = script_dir.path().join("claude-setup-baked.sh");
            assert!(
                !body.contains(&b'\r'),
                "baked sh from handler must be LF-only"
            );
            helpers::write_bytes(&script_path, &body);
            let home_msys_ref = home_msys.as_str();
            let env = sh::sh_child_env(
                &home,
                &[&stub_dir],
                &[
                    ("HOME", home_msys_ref),
                    ("SHELL", "/bin/bash"),
                    ("CLAUDE_CONFIG_DIR", ""),
                    ("ANTHROPIC_MODEL", ""),
                    ("ANTHROPIC_API_KEY", ""),
                    ("ANTHROPIC_AUTH_TOKEN", ""),
                ],
            );
            let out = sh::run_sh_with_stdin(&script_path, &[], &env, None, &stdin, 120)
                .await
                .expect("claude sh process run completed without timeout/spawn error");
            let text = sh::combined_output(&out);
            assert!(
                out.status.success(),
                "claude sh script failed ({:?}):\n{text}",
                out.status.code()
            );
            text
        }
    };

    let block_open = "# >>> proxy429 claude code setup >>>";
    let out1 = run("?base=http://127.0.0.1:8080&ctx=131072&compact=90", b"").await;
    let rc = helpers::read_text(&rc_path);
    assert_eq!(
        rc.matches(block_open).count(),
        1,
        "install must write exactly one block:\n{rc}"
    );
    for want in [
        "export FOO=1",
        "export ANTHROPIC_BASE_URL='http://127.0.0.1:8080'",
        "export ANTHROPIC_AUTH_TOKEN='proxy429'",
        "export CLAUDE_CODE_AUTO_COMPACT_WINDOW='117964'",
    ] {
        assert!(rc.contains(want), ".bashrc missing {want:?}:\n{rc}");
    }
    assert!(
        !rc.contains("ANTHROPIC_MODEL"),
        ".bashrc must never write ANTHROPIC_MODEL:\n{rc}"
    );
    assert!(
        out1.contains("CLAUDE_CODE_AUTO_COMPACT_WINDOW=117964"),
        "install output missing window:\n{out1}"
    );
    let manifest_path = home
        .join(".claude")
        .join("backup-proxy429")
        .join("manifest.txt");
    let want_manifest = format!("format=rc-v1\nrc_file={home_msys}/{rc_name}\n");
    assert_eq!(helpers::read_text(&manifest_path), want_manifest);

    run("?base=http://127.0.0.1:8080&ctx=200000&compact=85", b"").await;
    let rc = helpers::read_text(&rc_path);
    assert_eq!(
        rc.matches(block_open).count(),
        1,
        "refresh must keep exactly one block:\n{rc}"
    );
    for want in [
        "export FOO=1",
        "export CLAUDE_CODE_AUTO_COMPACT_WINDOW='170000'",
    ] {
        assert!(
            rc.contains(want),
            "refreshed .bashrc missing {want:?}:\n{rc}"
        );
    }
    assert!(
        !rc.contains("117964"),
        "old window value still present after refresh:\n{rc}"
    );

    run("?action=restore", b"y\n").await;
    let rc = helpers::read_text(&rc_path);
    assert!(
        !rc.contains(block_open) && !rc.contains("ANTHROPIC_BASE_URL"),
        "restore left proxy429 block:\n{rc}"
    );
    assert!(
        rc.contains("export FOO=1") && rc.contains("# user line"),
        "restore lost user rc lines:\n{rc}"
    );
    assert_eq!(rc, seed, "restore should restore original rc bytes");
    helpers::assert_not_exists(
        &home.join(".claude").join("backup-proxy429"),
        "restore must delete backup dir",
    );
}

#[tokio::test]
async fn redline_cc3_claude_setup_whitespace_address_and_menu_manifest_parity() {
    let rig = new_rig();

    // (1) A whitespace-only reply to the proxy-address prompt falls back to DEFAULT_BASE_URL
    // in both variants (ps1 must trim before the emptiness test, like sh).
    {
        let home = tempfile::tempdir().unwrap();
        let env_dir = tempfile::tempdir().unwrap();
        if !sh::skip_no_powershell("redline claude whitespace address ps1") {
            let s = helpers::bake_body(&rig.state, "/__claudesetup.ps1").await;
            let out = sh::must_run_claude_ps1(&s, home.path(), env_dir.path(), "   \n").await;
            sh::assert_user_env(
                env_dir.path(),
                "ANTHROPIC_BASE_URL",
                "http://127.0.0.1:8080",
            );
            assert!(
                out.contains("ANTHROPIC_BASE_URL=http://127.0.0.1:8080"),
                "ps1 whitespace-only address must fall back to the default:\n{out}"
            );
        }
        sh::test_msys_sh_available();
        let home_sh = tempfile::tempdir().unwrap();
        let rc_path = home_sh.path().join(sh::bash_rc_name());
        helpers::write_text(&rc_path, "# user line\n");
        let s = helpers::bake_body(&rig.state, "/__claudesetup.sh").await;
        let (out, ok) = sh::run_claude_sh(&s, home_sh.path(), "   \n").await;
        assert!(
            ok,
            "sh whitespace-only address must fall back to the default:\n{out}"
        );
        let rc = helpers::read_text(&rc_path);
        assert!(
            rc.contains("export ANTHROPIC_BASE_URL='http://127.0.0.1:8080'"),
            "sh whitespace-only reply must install default base URL:\n{rc}"
        );
    }

    // (2) A stale backup directory without manifest.txt must not offer the restore menu in
    // either variant (ps1 tests manifest.txt; sh must test the same, not just the directory).
    {
        let home = tempfile::tempdir().unwrap();
        let env_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join("backup-proxy429")).unwrap();
        if !sh::skip_no_powershell("redline claude menu manifest ps1") {
            let s = helpers::bake_body(
                &rig.state,
                "/__claudesetup.ps1?base=http://127.0.0.1:8081/v1",
            )
            .await;
            let out = sh::must_run_claude_ps1(&s, home.path(), env_dir.path(), "2\n").await;
            assert!(
                !out.contains("Choose an action:"),
                "ps1 must not offer restore without manifest.txt:\n{out}"
            );
            sh::assert_user_env(
                env_dir.path(),
                "ANTHROPIC_BASE_URL",
                "http://127.0.0.1:8081/v1",
            );
        }
        sh::test_msys_sh_available();
        let home_sh = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home_sh.path().join(".claude").join("backup-proxy429")).unwrap();
        let rc_path = home_sh.path().join(sh::bash_rc_name());
        helpers::write_text(&rc_path, "# user line\n");
        let s = helpers::bake_body(
            &rig.state,
            "/__claudesetup.sh?base=http://127.0.0.1:8081/v1",
        )
        .await;
        let (out, ok) = sh::run_claude_sh(&s, home_sh.path(), "2\n").await;
        assert!(
            ok,
            "sh must install when only a stale backup dir exists without manifest.txt:\n{out}"
        );
        assert!(
            !out.contains("Choose an action:"),
            "sh must not offer restore without manifest.txt:\n{out}"
        );
        let rc = helpers::read_text(&rc_path);
        assert!(
            rc.contains("export ANTHROPIC_BASE_URL='http://127.0.0.1:8081/v1'"),
            "install must proceed after a stale backup dir:\n{rc}"
        );
    }
}

#[tokio::test]
async fn redline_cc6_claude_baked_address_trimmed_both_variants() {
    let rig = new_rig();
    let padded = " http://127.0.0.1:8080 ";
    // PowerShell: trim baked base URL before validation (mirrors sh).
    if !sh::skip_no_powershell("redline claude baked trim ps1") {
        let body =
            helpers::bake_body(&rig.state, "/__claudesetup.ps1?base=http://127.0.0.1:8080").await;
        let src = String::from_utf8(body).unwrap();
        assert!(src.contains("$BAKED_BASE_URL = 'http://127.0.0.1:8080'"));
        let padded_src = src.replace(
            "$BAKED_BASE_URL = 'http://127.0.0.1:8080'",
            &format!("$BAKED_BASE_URL = '{padded}'"),
        );
        let home = tempfile::tempdir().unwrap();
        let env_dir = tempfile::tempdir().unwrap();
        let out =
            sh::must_run_claude_ps1(padded_src.as_bytes(), home.path(), env_dir.path(), "").await;
        sh::assert_user_env(
            env_dir.path(),
            "ANTHROPIC_BASE_URL",
            "http://127.0.0.1:8080",
        );
        assert!(
            out.contains("ANTHROPIC_BASE_URL=http://127.0.0.1:8080"),
            "ps1 must trim padded baked base URL:\n{out}"
        );
    }
    sh::test_msys_sh_available();
    let body = helpers::bake_body(&rig.state, "/__claudesetup.sh?base=http://127.0.0.1:8080").await;
    let src = String::from_utf8(body).unwrap();
    assert!(src.contains("BAKED_BASE_URL='http://127.0.0.1:8080'"));
    let padded_src = src.replace(
        "BAKED_BASE_URL='http://127.0.0.1:8080'",
        &format!("BAKED_BASE_URL='{padded}'"),
    );
    let home = tempfile::tempdir().unwrap();
    let rc_path = home.path().join(sh::bash_rc_name());
    helpers::write_text(&rc_path, "# user line\n");
    let (out, ok) = sh::run_claude_sh(padded_src.as_bytes(), home.path(), "").await;
    assert!(
        ok,
        "sh padded baked base URL must be trimmed and accepted:\n{out}"
    );
    let rc = helpers::read_text(&rc_path);
    assert!(
        rc.contains("export ANTHROPIC_BASE_URL='http://127.0.0.1:8080'"),
        "sh must install trimmed baked base URL:\n{rc}"
    );
}
