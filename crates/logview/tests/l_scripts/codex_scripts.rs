use p429_logview as lv;

use crate::helpers;
use crate::support;
use crate::support::script_harness as sh;
use crate::support::{assert_pure_ascii, count_subslice, new_rig, router_call};

#[tokio::test]
async fn test_codex_setup_ps1_markers() {
    // codex_test.go:22-101
    let tpl = lv::CODEX_SETUP_PS1;
    for anchor in lv::CODEX_PS1_ANCHORS {
        assert_eq!(
            count_subslice(tpl, anchor.as_bytes()),
            1,
            "codex-setup.ps1 anchor {anchor:?} must appear exactly once"
        );
    }
    assert_eq!(
        count_subslice(tpl, b"'__restore__'"),
        0,
        "codex-setup.ps1 must not contain '__restore__'"
    );
    assert!(
        count_subslice(tpl, b"$KEEP_MODEL = '__keep__'") >= 1,
        "codex-setup.ps1 missing $KEEP_MODEL = '__keep__' definition"
    );
    assert_pure_ascii("codex-setup.ps1", tpl);
    assert!(
        count_subslice(tpl, b"$DEFAULT_BASE_URL = 'http://127.0.0.1:8081/v1'") >= 1,
        "codex-setup.ps1 default base_url mismatch"
    );
    for want in ["$DEFAULT_CTX     = 262144", "$DEFAULT_COMPACT = 95"] {
        assert!(
            count_subslice(tpl, want.as_bytes()) >= 1,
            "codex-setup.ps1 missing {want:?}"
        );
    }
    assert_eq!(
        count_subslice(tpl, b"Ensure-NoProxyForLoopback"),
        2,
        "Ensure-NoProxyForLoopback count"
    );
    assert_eq!(
        count_subslice(tpl, b"Proxy429 Local Proxy"),
        1,
        "Proxy429 Local Proxy count"
    );
    assert!(
        count_subslice(tpl, b"PROXY429_SKIP_PROXY_FIX") >= 1,
        "missing PROXY429_SKIP_PROXY_FIX"
    );
    for want in [
        r#"$script:KeepOut.Add("model_context_window = $($script:CtxWindow)")"#,
        r#"$script:KeepOut.Add("model_auto_compact_token_limit = $($script:AutoCompactLimit)")"#,
        r#"$script:KeepOut.Add('forced_login_method = "api"')"#,
    ] {
        assert!(
            count_subslice(tpl, want.as_bytes()) >= 1,
            "codex-setup.ps1 missing wiring {want:?}"
        );
    }
    for banned in [
        "$BAKED_MODEL",
        "$BAKED_CATALOG",
        "preferred_auth_method",
        "$KEEP_MODEL    =",
        "Get-BundledCatalogJson",
        "debug models --bundled",
        "use_responses_lite",
        "model_catalog_json = ",
        "proxy429-models.json\"",
        "BUILTIN_MODELS",
        "gpt-",
    ] {
        assert_eq!(
            count_subslice(tpl, banned.as_bytes()),
            0,
            "codex-setup.ps1 must not contain {banned:?}"
        );
    }
    for want in [
        r#"web_search = "live""#,
        "supports_standalone_web_search = true",
        "standalone_web_search = true",
        "$LEGACY_CATALOG_FILENAME = 'proxy429-models.json'",
    ] {
        assert!(
            count_subslice(tpl, want.as_bytes()) >= 1,
            "codex-setup.ps1 missing web marker {want:?}"
        );
    }
}

#[tokio::test]
async fn test_codex_setup_sh_markers() {
    // codex_test.go:102-142
    let tpl = lv::CODEX_SETUP_SH;
    for anchor in lv::CODEX_SH_ANCHORS {
        assert_eq!(
            count_subslice(tpl, anchor.as_bytes()),
            1,
            "codex-setup.sh anchor {anchor:?} must appear exactly once"
        );
    }
    assert_pure_ascii("codex-setup.sh", tpl);
    assert!(tpl.starts_with(b"#!"), "codex-setup.sh missing shebang");
    assert_eq!(
        count_subslice(tpl, b"Proxy429 Local Proxy"),
        1,
        "Proxy429 Local Proxy count"
    );
    for marker in [
        "backup-proxy429",
        "'__keep__'",
        "PROXY429_SKIP_PROXY_FIX",
        "model_context_window = $CTX_WINDOW",
        "model_auto_compact_token_limit = $AUTO_COMPACT_LIMIT",
        "DEFAULT_CTX='262144'",
        "DEFAULT_COMPACT='95'",
        "app-server daemon",
        r#"web_search = "live""#,
        "supports_standalone_web_search = true",
        "LEGACY_CATALOG_FILENAME='proxy429-models.json'",
    ] {
        assert!(
            count_subslice(tpl, marker.as_bytes()) >= 1,
            "codex-setup.sh missing marker {marker:?}"
        );
    }
    for banned in [
        "'__restore__'",
        "BAKED_MODEL",
        "BAKED_CATALOG",
        "preferred_auth_method",
        "write_catalog",
        "debug models --bundled",
        "use_responses_lite",
        "model_catalog_json = ",
        "BUILTIN_MODELS",
        "gpt-",
    ] {
        assert_eq!(
            count_subslice(tpl, banned.as_bytes()),
            0,
            "codex-setup.sh must not contain {banned:?}"
        );
    }
}

#[tokio::test]
async fn test_codex_script_handler_bake() {
    // codex_test.go:194-252
    let rig = new_rig();
    let qs = "?base=http://127.0.0.1:8081/v1&ctx=131072&compact=90&action=restore&model=zzlegacy&catalog=zzlegacy2";

    let r = helpers::call_codex_handler(
        &rig.state,
        lv::CODEX_SETUP_PS1,
        &lv::CODEX_PS1_ANCHORS,
        false,
        &format!("/__codexsetup.ps1{qs}"),
        "127.0.0.1:43210",
    )
    .await;
    assert_eq!(r.status, 200);
    for want in [
        "$BAKED_BASE_URL = 'http://127.0.0.1:8081/v1'",
        "$BAKED_CONTEXT_WINDOW = '131072'",
        "$BAKED_COMPACT_PERCENT = '90'",
        "$BAKED_ACTION = 'restore'",
    ] {
        assert!(
            helpers::contains_bytes(&r.body, want.as_bytes()),
            "ps1 bake missing {want:?}"
        );
    }
    for banned in ["zzlegacy", "zzlegacy2"] {
        assert!(
            !helpers::contains_bytes(&r.body, banned.as_bytes()),
            "legacy param {banned} must not be baked"
        );
    }
    assert!(
        !r.body.starts_with(&[0xEF, 0xBB, 0xBF]),
        "ps1 body must not start with BOM"
    );

    let r = helpers::call_codex_handler(
        &rig.state,
        lv::CODEX_SETUP_SH,
        &lv::CODEX_SH_ANCHORS,
        true,
        &format!("/__codexsetup.sh{qs}"),
        "127.0.0.1:43210",
    )
    .await;
    assert_eq!(r.status, 200);
    for want in [
        "BAKED_BASE_URL='http://127.0.0.1:8081/v1'",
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

    let r = helpers::call_codex_handler(
        &rig.state,
        lv::CODEX_SETUP_SH,
        &lv::CODEX_SH_ANCHORS,
        true,
        "/__codexsetup.sh?base=http://127.0.0.1:8081/v1",
        "127.0.0.1:43210",
    )
    .await;
    assert_eq!(r.status, 200);
    for want in [
        "BAKED_CONTEXT_WINDOW=''",
        "BAKED_COMPACT_PERCENT=''",
        "BAKED_ACTION=''",
        "DEFAULT_CTX='262144'",
        "DEFAULT_COMPACT='95'",
    ] {
        assert!(
            helpers::contains_bytes(&r.body, want.as_bytes()),
            "sh partial bake missing {want:?}"
        );
    }
}

#[tokio::test]
async fn test_codex_script_handler_validation() {
    // codex_test.go:253-307
    let rig = new_rig();
    let base_err = "base parameter is not a valid http(s) URL\n";
    let ctx_err = "ctx parameter must be an integer in 4096..2000000\n";
    let compact_err = "compact parameter must be an integer in 1..99\n";
    let action_err = "action parameter must be restore\n";
    let bad: [(String, &str); 12] = [
        ("/__codexsetup.ps1?base=javascript:x".to_string(), base_err),
        ("/__codexsetup.ps1?base=http://x%27y".to_string(), base_err),
        (
            format!("/__codexsetup.ps1?base=http://{}", "a".repeat(200)),
            base_err,
        ),
        ("/__codexsetup.ps1?ctx=abc".to_string(), ctx_err),
        ("/__codexsetup.ps1?ctx=4095".to_string(), ctx_err),
        ("/__codexsetup.ps1?ctx=2000001".to_string(), ctx_err),
        ("/__codexsetup.ps1?ctx=12345678".to_string(), ctx_err),
        ("/__codexsetup.ps1?compact=0".to_string(), compact_err),
        ("/__codexsetup.ps1?compact=100".to_string(), compact_err),
        ("/__codexsetup.ps1?compact=9%270".to_string(), compact_err),
        ("/__codexsetup.ps1?action=keep".to_string(), action_err),
        ("/__codexsetup.ps1?action=RESTORE".to_string(), action_err),
    ];
    for (target, want_body) in bad {
        let r = helpers::call_codex_handler(
            &rig.state,
            lv::CODEX_SETUP_PS1,
            &lv::CODEX_PS1_ANCHORS,
            false,
            &target,
            "127.0.0.1:43210",
        )
        .await;
        assert_eq!(r.status, 400, "{target} must return 400: {}", r.text());
        assert_eq!(r.text(), want_body, "{target} error body");
    }

    let cases: [(bool, &str, &str); 4] = [
        (
            false,
            "/__codexsetup.ps1?action=restore",
            "$BAKED_ACTION = 'restore'",
        ),
        (
            true,
            "/__codexsetup.sh?action=restore",
            "BAKED_ACTION='restore'",
        ),
        (
            false,
            "/__codexsetup.ps1?model=__restore__",
            "$BAKED_ACTION = 'restore'",
        ),
        (
            true,
            "/__codexsetup.sh?model=__restore__",
            "BAKED_ACTION='restore'",
        ),
    ];
    for (is_sh, target, want) in cases {
        let (tpl, anchors): (&[u8], &[&str]) = if is_sh {
            (lv::CODEX_SETUP_SH, &lv::CODEX_SH_ANCHORS)
        } else {
            (lv::CODEX_SETUP_PS1, &lv::CODEX_PS1_ANCHORS)
        };
        let r =
            helpers::call_codex_handler(&rig.state, tpl, anchors, is_sh, target, "127.0.0.1:43210")
                .await;
        assert_eq!(r.status, 200, "{target} status must be 200");
        assert!(
            helpers::contains_bytes(&r.body, want.as_bytes()),
            "{target} missing {want:?}"
        );
    }

    let r = helpers::call_codex_handler(
        &rig.state,
        lv::CODEX_SETUP_SH,
        &lv::CODEX_SH_ANCHORS,
        true,
        "/__codexsetup.sh?model=zzlegacy&catalog=zzlegacy2",
        "127.0.0.1:43210",
    )
    .await;
    assert_eq!(r.status, 200);
    assert!(
        !helpers::contains_bytes(&r.body, b"zzlegacy"),
        "legacy model/catalog must not be baked"
    );
    assert!(
        helpers::contains_bytes(&r.body, b"BAKED_ACTION=''"),
        "unset action must stay empty anchor"
    );
}

#[tokio::test]
async fn test_codex_script_handler_local_only() {
    // codex_test.go:308-322
    let rig = new_rig();
    let r = helpers::call_codex_handler(
        &rig.state,
        lv::CODEX_SETUP_PS1,
        &lv::CODEX_PS1_ANCHORS,
        false,
        "/__codexsetup.ps1",
        "192.0.2.1:1234",
    )
    .await;
    assert_eq!(r.status, 403);
    assert_eq!(r.text(), "forbidden (local only)\n");
    let ok = helpers::call_codex_handler(
        &rig.state,
        lv::CODEX_SETUP_PS1,
        &lv::CODEX_PS1_ANCHORS,
        false,
        "/__codexsetup.ps1",
        "127.0.0.1:43210",
    )
    .await;
    assert_eq!(ok.status, 200);
    let rr = router_call(
        rig.state.clone(),
        "GET",
        "/__codexsetup.ps1",
        &[],
        b"",
        "10.0.0.5:1234",
    )
    .await;
    assert_eq!(rr.status, 403);
}

#[tokio::test]
async fn test_codex_setup_writes_no_model_name() {
    // codex_test.go:323-356
    let ps1 = String::from_utf8_lossy(lv::CODEX_SETUP_PS1).into_owned();
    let sh_text = String::from_utf8_lossy(lv::CODEX_SETUP_SH).into_owned();
    assert!(
        ps1.contains(r#"$script:KeepOut.Add("model_context_window = $($script:CtxWindow)")"#)
            && ps1.contains(r#"$script:KeepOut.Add("model_auto_compact_token_limit = $($script:AutoCompactLimit)")"#),
        "ps1: rebuild must write model_context_window and model_auto_compact_token_limit"
    );
    assert!(
        sh_text.contains(r#"KR_OUT[$n]="model_context_window = $CTX_WINDOW""#)
            && sh_text
                .contains(r#"KR_OUT[$n]="model_auto_compact_token_limit = $AUTO_COMPACT_LIMIT""#),
        "sh: rebuild must write model_context_window and model_auto_compact_token_limit"
    );
    for (name, src) in [("ps1", ps1.as_str()), ("sh", sh_text.as_str())] {
        assert!(
            !src.contains("preferred_auth_method"),
            "{name}: preferred_auth_method must stay gone"
        );
        assert!(
            src.contains("__keep__"),
            "{name}: manifest marker __keep__ must stay"
        );
        assert!(
            src.contains("严禁把模型名字显式写到编程工具的配置里"),
            "{name}: hard-rule sentence must be visible"
        );
        assert!(
            !src.contains("model_catalog_json = "),
            "{name}: model_catalog_json must never be written"
        );
        assert!(
            src.contains(r#"web_search = "live""#),
            "{name}: web_search = \"live\" must be written"
        );
        assert!(
            src.contains("supports_standalone_web_search = true"),
            "{name}: supports_standalone_web_search must be written"
        );
        assert!(
            src.contains("standalone_web_search = true"),
            "{name}: features.standalone_web_search = true must be written so Codex actually exposes web.run"
        );
    }
}

#[tokio::test]
async fn test_log_viewer_shared_window_row() {
    // codex_test.go:357-387
    let html = lv::LOG_VIEWER_HTML;
    for want in [
        r#"id="setupClient""#,
        r#"id="setupCtx" type="number" value="262144" min="4096" max="2000000""#,
        r#"id="setupCompact" type="number" value="95" min="1" max="99""#,
        "const toolWindowDefaults = {codex:{ctx:262144,compact:95}, grok:{ctx:500000,compact:95}, claude:{ctx:262144,compact:95}};",
        "function windowQueryParts(){",
        "function regenerateAllSetupCmds(){ genCodexCmds(); genGrokCmds(); genClaudeCmds(); }",
        "function syncWindowDefaultsForTool(tool){",
        "document.getElementById('setupCtx').addEventListener('input', regenerateAllSetupCmds);",
        "document.getElementById('setupCompact').addEventListener('input', regenerateAllSetupCmds);",
        "syncWindowDefaultsForTool(v);",
        ">写入代理配置（使用编程工具内置的模型名）</option>",
        ">还原配置</option>",
    ] {
        assert!(html.contains(want), "shared window row missing {want:?}");
    }
    for banned in [
        r#"id="codexModel""#,
        r#"id="grokModel""#,
        r#"id="claudeModel""#,
        r#"id="claudeModelCustom""#,
        r#"id="codexModelCustom""#,
        "deriveCodexModels",
        "matchPat",
        "syncModelLists",
        "refreshCodexModels",
        "refreshClaudeModels",
        "codexModelChoice",
        "claudeModelChoice",
    ] {
        assert!(
            !html.contains(banned),
            "page must not contain default-model picker {banned:?}"
        );
    }
}

async fn bake_codex(rig: &support::LogviewRig, q: &str) -> Vec<u8> {
    helpers::bake_body(&rig.state, &format!("/__codexsetup.ps1{q}")).await
}

#[tokio::test]
async fn test_codex_script_window_lifecycle_ps1() {
    if sh::skip_no_powershell("test_codex_script_window_lifecycle_ps1") {
        return;
    }
    // codex_script_test.go:176-282
    let work = tempfile::tempdir().unwrap();
    let home = work.path().join("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    let cfg_path = home.join("config.toml");
    let legacy_catalog = home.join("proxy429-models.json");
    let manifest_path = home.join("backup-proxy429").join("manifest.txt");
    let prev_config = home.join("backup-proxy429").join("config.toml.prev");
    let user_models = home.join("models.json");
    let user_models_content = "{\"models\":[{\"slug\":\"deepseek-v4-pro\"}]}\n";
    helpers::write_text(&cfg_path, sh::RICH_SEED);
    helpers::write_text(&user_models, user_models_content);

    let rig = new_rig();
    let install_script = bake_codex(&rig, sh::CODEX_INSTALL_Q).await;
    let rerun_script = bake_codex(&rig, sh::CODEX_RERUN_Q).await;
    let restore_script = bake_codex(&rig, sh::CODEX_RESTORE_Q).await;

    // 1) install
    let out1 = sh::must_run_codex_ps1(&install_script, &home, "").await;
    let cfg = helpers::read_text(&cfg_path);
    sh::assert_keep_rebuilt(&cfg, 131072, 117964);
    assert!(
        out1.contains("Rebuilt config.toml from scratch")
            && out1.contains("codex app-server daemon restart"),
        "install output missing rebuild/restart notice:\n{out1}"
    );
    assert!(
        out1.contains("Context window: 131072 tokens; auto-compact at 90% (model_auto_compact_token_limit = 117964)"),
        "install output missing window explanation:\n{out1}"
    );
    helpers::assert_not_exists(&legacy_catalog, "install must not write catalog file");
    assert_eq!(
        helpers::read_text(&user_models),
        user_models_content,
        "install must not modify user models.json"
    );
    helpers::assert_not_exists(
        &home.join("backup-proxy429").join("models.json"),
        "install must not move user models.json into backup",
    );
    assert_eq!(
        helpers::read_text(&home.join("backup-proxy429").join("config.toml")),
        sh::RICH_SEED,
        "pre-install backup must equal original config bytes"
    );
    helpers::assert_not_exists(
        &prev_config,
        "first install must not write config.toml.prev",
    );
    for line in [
        "script_version=2.2.0",
        "model_slug=__keep__",
        "catalog_value=",
        "original_config_existed=1",
        "base_url=http://127.0.0.1:8081/v1",
        "--- config.toml changes ---",
    ] {
        assert!(
            sh::manifest_has_line(&manifest_path, line),
            "manifest missing {line:?}:\n{}",
            helpers::read_text(&manifest_path)
        );
    }
    sh::assert_valid_toml_file(&cfg_path)
        .await
        .expect("install config.toml valid TOML");

    // 2) rerun
    let out2 = sh::must_run_codex_ps1(&rerun_script, &home, "").await;
    let refreshed = helpers::read_text(&cfg_path);
    sh::assert_keep_rebuilt(&refreshed, 200000, 170000);
    assert!(
        !refreshed.contains("model_context_window = 131072")
            && !refreshed.contains("model_auto_compact_token_limit = 117964"),
        "old window values still present after rerun:\n{refreshed}"
    );
    assert!(
        out2.contains("Proxy429 wiring refreshed"),
        "rerun output missing refresh notice:\n{out2}"
    );
    assert_eq!(
        helpers::read_text(&prev_config),
        cfg,
        "rerun must snapshot previous config into config.toml.prev"
    );
    for line in [
        "script_version=2.2.0",
        "model_slug=__keep__",
        "catalog_value=",
    ] {
        assert!(
            sh::manifest_has_line(&manifest_path, line),
            "rerun manifest missing {line:?}"
        );
    }
    assert_eq!(helpers::read_text(&user_models), user_models_content);
    sh::assert_valid_toml_file(&cfg_path)
        .await
        .expect("rerun config.toml valid TOML");

    // 3) restore
    let out = sh::must_run_codex_ps1(&restore_script, &home, "y\n").await;
    assert_eq!(
        helpers::read_text(&cfg_path),
        sh::RICH_SEED,
        "restore must restore original config bytes"
    );
    assert_eq!(helpers::read_text(&user_models), user_models_content);
    helpers::assert_not_exists(
        &home.join("backup-proxy429"),
        "restore must delete backup dir",
    );
    helpers::assert_not_exists(&legacy_catalog, "restore must not create catalog file");
    assert!(
        !out.contains("proxy429-models.json deleted"),
        "restore must not report deleting catalog:\n{out}"
    );
    assert!(
        out.contains("this version wrote no catalog"),
        "restore must state catalog was not written:\n{out}"
    );
}

#[tokio::test]
async fn test_codex_script_leaves_user_catalog_ps1() {
    if sh::skip_no_powershell("test_codex_script_leaves_user_catalog_ps1") {
        return;
    }
    // codex_script_test.go:283-336
    let work = tempfile::tempdir().unwrap();
    let home = work.path().join("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    let orig = "approval_policy = \"never\"\n";
    let user_catalog = "{\"models\":[{\"slug\":\"my-own-model\"}]}\n";
    let cfg_path = home.join("config.toml");
    let legacy_path = home.join("proxy429-models.json");
    let manifest_path = home.join("backup-proxy429").join("manifest.txt");
    helpers::write_text(&cfg_path, orig);
    helpers::write_text(&legacy_path, user_catalog);

    let rig = new_rig();
    let install_script = bake_codex(&rig, sh::CODEX_INSTALL_Q).await;
    let restore_script = bake_codex(&rig, sh::CODEX_RESTORE_Q).await;

    sh::must_run_codex_ps1(&install_script, &home, "").await;
    let cfg = helpers::read_text(&cfg_path);
    assert!(
        cfg.contains("model_provider = \"proxy429\""),
        "install must write provider:\n{cfg}"
    );
    assert!(
        !cfg.contains("model_catalog_json") && !cfg.contains("proxy429-models"),
        "install must not reference user catalog in config:\n{cfg}"
    );
    assert_eq!(
        helpers::read_text(&legacy_path),
        user_catalog,
        "install modified user catalog"
    );
    assert!(
        sh::manifest_has_line(&manifest_path, "catalog_value="),
        "new manifest must record empty catalog_value"
    );

    sh::must_run_codex_ps1(&install_script, &home, "").await;
    assert_eq!(
        helpers::read_text(&legacy_path),
        user_catalog,
        "rerun modified user catalog"
    );

    sh::must_run_codex_ps1(&restore_script, &home, "y\n").await;
    assert_eq!(
        helpers::read_text(&legacy_path),
        user_catalog,
        "restore must keep user catalog"
    );
    assert_eq!(
        helpers::read_text(&cfg_path),
        orig,
        "restore must restore original config bytes"
    );
}

#[tokio::test]
async fn test_codex_script_legacy_catalog_cleanup_ps1() {
    if sh::skip_no_powershell("test_codex_script_legacy_catalog_cleanup_ps1") {
        return;
    }
    // codex_script_test.go:337-414
    let work = tempfile::tempdir().unwrap();
    let home = work.path().join("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    let cfg_path = home.join("config.toml");
    let models_path = home.join("proxy429-models.json");
    let backup_dir = home.join("backup-proxy429");
    let manifest_path = backup_dir.join("manifest.txt");
    let models_slash = sh::win_slash_path(&models_path);
    let cfg = format!(
        "approval_policy = \"never\"\n\
         model_provider = \"proxy429\"\n\
         model = \"fable\"\n\
         model_catalog_json = \"{models_slash}\"\n\
         \n\
         [model_providers.proxy429]\n\
         name = \"Proxy429 Local Proxy\"\n\
         base_url = \"http://127.0.0.1:8081/v1\"\n\
         wire_api = \"responses\"\n\
         \n\
         [tui]\n\
         model = \"fable\"\n"
    );
    helpers::write_text(&cfg_path, &cfg);
    helpers::write_text(&models_path, "{\"models\":[{\"slug\":\"fable\"}]}\n");
    helpers::write_text(
        &backup_dir.join("config.toml"),
        &format!("approval_policy = \"never\"\nmodel = \"o3\"\nmodel_catalog_json = \"{models_slash}\"\n"),
    );
    let manifest = format!(
        "script_version=2.1.0\n\
         installed_at=2026-12-04 18:00:00\n\
         original_config_existed=1\n\
         base_url=http://127.0.0.1:8081/v1\n\
         codex_home={}\n\
         catalog_value={models_slash}\n\
         model_slug=fable\n",
        home.to_string_lossy()
    );
    helpers::write_text(&manifest_path, &manifest);

    let rig = new_rig();
    let rerun_script = bake_codex(&rig, sh::CODEX_INSTALL_Q).await;
    let out = sh::must_run_codex_ps1(&rerun_script, &home, "").await;
    let got = helpers::read_text(&cfg_path);
    assert!(
        got.contains("approval_policy = \"never\""),
        "rebuild must keep approval_policy:\n{got}"
    );
    assert!(
        !got.contains("model = \"")
            && !got.contains("\"fable\"")
            && !got.contains("[tui]")
            && !got.contains("o3")
            && !got.contains("model_catalog_json"),
        "rebuild must not restore old pin/tui/catalog state:\n{got}"
    );
    assert!(
        got.contains(r#"web_search = "live""#)
            && got.contains("supports_standalone_web_search = true"),
        "rebuild must write web config:\n{got}"
    );
    helpers::assert_not_exists(&models_path, "rerun must delete script-owned catalog");
    assert!(
        out.contains("Deleted the leftover model catalog of an older script version"),
        "rerun must report deleting legacy catalog:\n{out}"
    );
    for line in [
        "script_version=2.1.0",
        "model_slug=__keep__",
        "catalog_value=",
    ] {
        assert!(
            sh::manifest_has_line(&manifest_path, line),
            "manifest after cleanup missing {line:?}:\n{}",
            helpers::read_text(&manifest_path)
        );
    }
    sh::assert_valid_toml_file(&cfg_path)
        .await
        .expect("cleaned config valid TOML");

    sh::must_run_codex_ps1(&rerun_script, &home, "").await;
    let got2 = helpers::read_text(&cfg_path);
    assert_eq!(
        got2, got,
        "second rerun after cleanup must be byte-identical"
    );
}

#[tokio::test]
async fn test_codex_script_duplicate_key_ps1() {
    if sh::skip_no_powershell("test_codex_script_duplicate_key_ps1") {
        return;
    }
    // codex_script_test.go:418-443
    let work = tempfile::tempdir().unwrap();
    let home = work.path().join("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    let cfg_path = home.join("config.toml");
    let seed = "approval_policy = \"never\"\napproval_policy = \"on-request\"\n";
    helpers::write_text(&cfg_path, seed);

    let rig = new_rig();
    let script = bake_codex(&rig, sh::CODEX_INSTALL_Q).await;
    let (out, ok) = sh::run_codex_ps1(&script, &home, "").await;
    assert!(!ok, "duplicate top-level key must abort install:\n{out}");
    assert!(
        out.contains("duplicate top-level key"),
        "must report readable duplicate key error:\n{out}"
    );
    assert!(
        !out.contains("cannot be retrieved"),
        "StrictMode variable exception leaked:\n{out}"
    );
    assert_eq!(
        helpers::read_text(&cfg_path),
        seed,
        "config must remain unchanged after abort"
    );
    let leftovers: Vec<String> = std::fs::read_dir(&home)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".proxy429-tmp"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files left behind after abort: {leftovers:?}"
    );
}

#[tokio::test]
async fn test_codex_script_fresh_machine_ps1() {
    if sh::skip_no_powershell("test_codex_script_fresh_machine_ps1") {
        return;
    }
    // codex_script_test.go:447-507
    let work = tempfile::tempdir().unwrap();
    let home = work.path().join("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    let cfg_path = home.join("config.toml");
    let legacy_catalog = home.join("proxy429-models.json");
    let manifest_path = home.join("backup-proxy429").join("manifest.txt");

    let rig = new_rig();
    let s_install = bake_codex(&rig, sh::CODEX_INSTALL_Q).await;
    let out1 = sh::must_run_codex_ps1(&s_install, &home, "").await;
    let cfg = helpers::read_text(&cfg_path);
    assert!(
        cfg.contains("model_provider = \"proxy429\"")
            && cfg.contains("model_context_window = 131072"),
        "fresh install must write provider wiring and window:\n{cfg}"
    );
    assert!(
        cfg.contains(r#"web_search = "live""#)
            && cfg.contains("supports_standalone_web_search = true"),
        "fresh install must write web config:\n{cfg}"
    );
    helpers::assert_not_exists(&legacy_catalog, "install must not write catalog file");
    helpers::assert_not_exists(
        &home.join("backup-proxy429").join("config.toml"),
        "script-created config must not be backed up as pre-existing",
    );
    assert!(
        out1.contains("config.toml does not exist; a new one will be created"),
        "fresh machine output missing notice:\n{out1}"
    );
    assert!(
        sh::manifest_has_line(&manifest_path, "original_config_existed=0")
            && sh::manifest_has_line(&manifest_path, "catalog_value="),
        "fresh manifest must record original_config_existed=0 and empty catalog_value"
    );

    let s_rerun = bake_codex(&rig, sh::CODEX_RERUN_Q).await;
    let out = sh::must_run_codex_ps1(&s_rerun, &home, "").await;
    let cfg = helpers::read_text(&cfg_path);
    assert!(
        !cfg.contains("model_context_window = 131072")
            && cfg.contains("model_auto_compact_token_limit = 170000"),
        "rerun must refresh window values:\n{cfg}"
    );
    assert!(
        cfg.contains("model_provider = \"proxy429\"") && cfg.contains("[model_providers.proxy429]"),
        "rerun must write provider wiring:\n{cfg}"
    );
    assert!(
        out.contains("Proxy429 wiring refreshed"),
        "rerun output missing refresh notice:\n{out}"
    );
    assert!(
        !out.contains("Cannot find path") && !out.contains("cannot be retrieved"),
        "missing backup config leaked raw PowerShell error:\n{out}"
    );
    assert!(
        sh::manifest_has_line(&manifest_path, "model_slug=__keep__")
            && sh::manifest_has_line(&manifest_path, "catalog_value="),
        "rerun manifest must record keep and empty catalog_value"
    );
    sh::assert_valid_toml_file(&cfg_path)
        .await
        .expect("rerun config valid TOML");

    let s_restore = bake_codex(&rig, sh::CODEX_RESTORE_Q).await;
    sh::must_run_codex_ps1(&s_restore, &home, "y\n").await;
    helpers::assert_not_exists(
        &cfg_path,
        "restore on fresh machine must delete script-created config.toml",
    );
    helpers::assert_not_exists(&legacy_catalog, "restore must not create catalog file");
}

async fn run_menu_bom_comment_case(label: &str, line: &str) {
    // codex_script_test.go:516-569
    let work = tempfile::tempdir().unwrap();
    let home = work.path().join("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    let cfg_path = home.join("config.toml");
    let manifest_path = home.join("backup-proxy429").join("manifest.txt");
    let mut seed = b"\xef\xbb\xbfapproval_policy = \"never\"\n\n[model_providers.proxy429]\nname = \"Proxy429 Local Proxy\"\n".to_vec();
    seed.extend_from_slice(line.as_bytes());
    seed.extend_from_slice(b"wire_api = \"responses\"\n");
    helpers::write_bytes(&cfg_path, &seed);
    let manifest = "script_version=2.1.0\n\
        original_config_existed=1\n\
        base_url=http://127.0.0.1:19999/v1\n\
        catalog_value=\n\
        model_slug=__keep__\n";
    helpers::write_text(&manifest_path, manifest);

    let rig = new_rig();
    let script = bake_codex(&rig, "?ctx=131072&compact=90").await;
    let out = sh::must_run_codex_ps1(&script, &home, "1\n").await;
    assert!(
        out.contains("Choose an action:"),
        "{label}: menu must appear without baked address and with backup:\n{out}"
    );
    let cfg_bytes = sh::read_file_bytes(&cfg_path);
    let cfg = String::from_utf8_lossy(&cfg_bytes).into_owned();
    assert!(
        cfg.contains("approval_policy = \"never\""),
        "rebuild lost first key after BOM:\nconfig:\n{cfg}\noutput:\n{out}"
    );
    assert!(
        !cfg.contains("laptop") && cfg.contains("base_url = \"http://127.0.0.1:9999/v1\"\n"),
        "rebuild must recover clean base_url from old provider block (beating manifest):\n{cfg}"
    );
    assert!(
        cfg.contains("model_context_window = 131072")
            && cfg.contains("model_auto_compact_token_limit = 117964"),
        "menu rerun must write baked window values:\n{cfg}"
    );
    assert!(
        cfg.contains(r#"web_search = "live""#)
            && cfg.contains("supports_standalone_web_search = true")
            && !cfg.contains("model_catalog_json"),
        "menu rerun must write web config without catalog:\n{cfg}"
    );
    assert!(
        sh::manifest_has_line(&manifest_path, "base_url=http://127.0.0.1:9999/v1"),
        "manifest base_url must sync to provider block value:\n{}",
        helpers::read_text(&manifest_path)
    );
    helpers::assert_not_exists(
        &home.join("proxy429-models.json"),
        "menu rerun must not write catalog",
    );
    assert!(
        !cfg_bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
        "rebuilt config must not start with BOM"
    );
    sh::assert_valid_toml_file(&cfg_path)
        .await
        .expect("menu rerun config valid TOML");
}

#[tokio::test]
async fn test_codex_script_menu_bom_and_comment_ps1_double_quoted() {
    if sh::skip_no_powershell("test_codex_script_menu_bom_and_comment_ps1_double_quoted") {
        return;
    }
    run_menu_bom_comment_case(
        "double-quoted",
        "base_url = \"http://127.0.0.1:9999/v1\" # laptop\n",
    )
    .await;
}

#[tokio::test]
async fn test_codex_script_menu_bom_and_comment_ps1_single_quoted() {
    if sh::skip_no_powershell("test_codex_script_menu_bom_and_comment_ps1_single_quoted") {
        return;
    }
    run_menu_bom_comment_case(
        "single-quoted",
        "base_url = 'http://127.0.0.1:9999/v1' # laptop\n",
    )
    .await;
}

#[tokio::test]
async fn test_codex_script_never_touches_user_models_ps1() {
    if sh::skip_no_powershell("test_codex_script_never_touches_user_models_ps1") {
        return;
    }
    // codex_script_test.go:577-617
    let work = tempfile::tempdir().unwrap();
    let home = work.path().join("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    let cfg_path = home.join("config.toml");
    let user_models = home.join("models.json");
    let backup_models = home.join("backup-proxy429").join("models.json");
    let first = "{\"models\":[{\"slug\":\"first\"}]}\n";
    let second = "{\"models\":[{\"slug\":\"second\"}]}\n";
    helpers::write_text(&cfg_path, "approval_policy = \"never\"\n");
    helpers::write_text(&user_models, first);

    let rig = new_rig();
    let script = bake_codex(&rig, sh::CODEX_INSTALL_Q).await;
    sh::must_run_codex_ps1(&script, &home, "").await;
    assert_eq!(
        helpers::read_text(&user_models),
        first,
        "install modified user models.json"
    );
    helpers::assert_not_exists(
        &backup_models,
        "install must not create models.json quarantine backup",
    );

    helpers::write_text(&user_models, second);
    let out = sh::must_run_codex_ps1(&script, &home, "").await;
    assert_eq!(
        helpers::read_text(&user_models),
        second,
        "rerun modified user models.json"
    );
    assert!(
        !(out.contains("model catalog") && out.contains("Moved")),
        "rerun must not report moving catalog:\n{out}"
    );

    let sr = bake_codex(&rig, sh::CODEX_RESTORE_Q).await;
    sh::must_run_codex_ps1(&sr, &home, "y\n").await;
    assert_eq!(
        helpers::read_text(&user_models),
        second,
        "restore modified user models.json"
    );
}

#[tokio::test]
async fn test_codex_scripts_write_features_standalone_web_search() {
    let work = tempfile::tempdir().unwrap();
    let rig = new_rig();

    let seed = "approval_policy = \"never\"\n\n[features]\nstandalone_web_search = false\nother_experiment = true\n";
    let home_ps1 = work.path().join("ps1-home");
    std::fs::create_dir_all(&home_ps1).unwrap();
    let cfg_ps1 = home_ps1.join("config.toml");
    helpers::write_text(&cfg_ps1, seed);
    if !sh::skip_no_powershell("test_codex_scripts_write_features_standalone_web_search ps1") {
        let install = bake_codex(&rig, sh::CODEX_INSTALL_Q).await;
        sh::must_run_codex_ps1(&install, &home_ps1, "").await;
        let cfg = helpers::read_text(&cfg_ps1);
        assert!(
            cfg.contains("\n[features]\nstandalone_web_search = true\n"),
            "ps1 must write features.standalone_web_search:\n{cfg}"
        );
        assert!(
            cfg.contains("approval_policy = \"never\""),
            "permission key must survive:\n{cfg}"
        );
        assert!(
            sh::assert_valid_toml_file(&cfg_ps1).await.is_ok(),
            "ps1 rebuilt TOML must parse"
        );
        sh::must_run_codex_ps1(&install, &home_ps1, "").await;
        assert_eq!(
            helpers::read_text(&cfg_ps1),
            cfg,
            "ps1 rerun must be byte-identical and not report features as dropped"
        );
        assert!(
            !cfg.contains("other_experiment"),
            "source feature flags must be dropped on rebuild: {cfg}"
        );
    }

    let home_sh = work.path().join("sh-home");
    std::fs::create_dir_all(&home_sh).unwrap();
    let cfg_sh = home_sh.join("config.toml");
    helpers::write_text(&cfg_sh, seed);
    let install_sh = helpers::bake_body(
        &rig.state,
        &format!("/__codexsetup.sh{}", sh::CODEX_INSTALL_Q),
    )
    .await;
    let home_s = home_sh.to_string_lossy().to_string();
    let overrides = [
        ("CODEX_HOME", home_s.as_str()),
        ("PROXY429_SKIP_PROXY_FIX", "1"),
    ];
    let (out1, ok1) = sh::run_sh_script(
        &install_sh,
        "codex-install.sh",
        &home_sh,
        &[],
        &overrides,
        "",
        120,
    )
    .await;
    assert!(ok1, "codex sh install failed:\n{out1}");
    let cfg1 = helpers::read_text(&cfg_sh);
    assert!(
        cfg1.contains("\n[features]\nstandalone_web_search = true\n"),
        "sh must write features.standalone_web_search:\n{cfg1}"
    );
    assert!(
        !cfg1.contains("other_experiment"),
        "sh source feature flags must be dropped on rebuild: {cfg1}"
    );
    sh::assert_valid_toml_file(&cfg_sh)
        .await
        .expect("sh rebuilt TOML must parse via tomllib");
    let (out2, ok2) = sh::run_sh_script(
        &install_sh,
        "codex-install.sh",
        &home_sh,
        &[],
        &overrides,
        "",
        120,
    )
    .await;
    assert!(ok2, "codex sh rerun failed:\n{out2}");
    assert_eq!(
        helpers::read_text(&cfg_sh),
        cfg1,
        "sh rerun must be byte-identical\nout1={out1}\nout2={out2}"
    );
}

#[tokio::test]
async fn redline_cc6_codex_manifest_base_url_trimmed_both_variants() {
    let rig = new_rig();
    let seed = "[model_providers.proxy429]\nname = \"Proxy429 Local Proxy\"\n";
    let manifest = "script_version=2.2.0\nmodel_slug=__keep__\ncatalog_value=\noriginal_config_existed=1\nbase_url= http://127.0.0.1:8081/v1 \n";
    if !sh::skip_no_powershell("redline codex manifest trim ps1") {
        let home = tempfile::tempdir().unwrap();
        sh::write_sh_stubs(home.path()).ok();
        helpers::write_text(&home.path().join("config.toml"), seed);
        std::fs::create_dir_all(home.path().join("backup-proxy429")).unwrap();
        helpers::write_text(
            &home.path().join("backup-proxy429").join("manifest.txt"),
            manifest,
        );
        let script = helpers::bake_body(&rig.state, "/__codexsetup.ps1").await;
        let out = sh::must_run_codex_ps1(&script, home.path(), "").await;
        let cfg = helpers::read_text(&home.path().join("config.toml"));
        assert!(
            cfg.contains("base_url = \"http://127.0.0.1:8081/v1\""),
            "ps1 must accept trimmed manifest base_url:\n{cfg}\n{out}"
        );
        assert!(
            sh::manifest_has_line(
                &home.path().join("backup-proxy429").join("manifest.txt"),
                "base_url=http://127.0.0.1:8081/v1"
            ),
            "ps1 manifest must record trimmed base_url"
        );
    }
    sh::test_msys_sh_available();
    let home = tempfile::tempdir().unwrap();
    sh::write_sh_stubs(home.path()).ok();
    helpers::write_text(&home.path().join("config.toml"), seed);
    std::fs::create_dir_all(home.path().join("backup-proxy429")).unwrap();
    helpers::write_text(
        &home.path().join("backup-proxy429").join("manifest.txt"),
        manifest,
    );
    let script = helpers::bake_body(&rig.state, "/__codexsetup.sh").await;
    let home_s = home.path().to_string_lossy().to_string();
    let overrides = [
        ("CODEX_HOME", home_s.as_str()),
        ("PROXY429_SKIP_PROXY_FIX", "1"),
    ];
    let (out, ok) = sh::run_sh_script(
        &script,
        "codex-setup-baked.sh",
        home.path(),
        &[],
        &overrides,
        "",
        120,
    )
    .await;
    assert!(ok, "sh must accept trimmed manifest base_url:\n{out}");
    let cfg = helpers::read_text(&home.path().join("config.toml"));
    assert!(
        cfg.contains("base_url = \"http://127.0.0.1:8081/v1\""),
        "sh must rewrite provider base_url from trimmed manifest:\n{cfg}\n{out}"
    );
    assert!(
        sh::manifest_has_line(
            &home.path().join("backup-proxy429").join("manifest.txt"),
            "base_url=http://127.0.0.1:8081/v1"
        ),
        "sh manifest must record trimmed base_url"
    );
}
