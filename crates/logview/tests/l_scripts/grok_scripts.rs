use std::path::Path;

use crate::helpers;
use crate::support;
use crate::support::script_harness as sh;

#[tokio::test]
async fn test_grok_script_sh_xai_api_key_lifecycle() {
    // grok_script_test.go:712-859 — go_baseline_skipped in Go CI (no sh); MUST run for real on MSYS sh.exe.
    sh::test_msys_sh_available();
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

    let stub_holder = tempfile::tempdir().unwrap();
    let (stub_native, _stub_msys) = sh::write_grok_stub(stub_holder.path(), false);

    let rc_name = sh::bash_rc_name();
    let block_open = "# >>> proxy429 grok build setup >>>";
    let prompt_open = "# >>> proxy429 grok auto-review prompt type >>>";
    let q = "?base=http://127.0.0.1:8081/v1";

    let rig = support::new_rig();
    let state = rig.state.clone();
    let run = |home: &Path, grok_home: &Path, query: &str, stdin: &[u8]| {
        let state = state.clone();
        let home = home.to_path_buf();
        let grok_home = grok_home.to_path_buf();
        let query = query.to_string();
        let stdin = stdin.to_vec();
        let stub_native = stub_native.clone();
        async move {
            let body = helpers::bake_body(&state, &format!("/__groksetup.sh{query}")).await;
            assert!(!body.contains(&b'\r'), "baked grok sh must be LF-only");
            let script_dir = tempfile::tempdir().unwrap();
            let script_path = script_dir.path().join("grok-setup-baked.sh");
            helpers::write_bytes(&script_path, &body);
            let home_msys = sh::msys_forward_path(&home);
            let gh_msys = sh::msys_forward_path(&grok_home);
            let env = sh::sh_child_env(
                &home,
                &[&stub_native],
                &[
                    ("HOME", home_msys.as_str()),
                    ("GROK_HOME", gh_msys.as_str()),
                    ("SHELL", "/bin/bash"),
                    ("XAI_API_KEY", ""),
                ],
            );
            let out = sh::run_sh_with_stdin(&script_path, &[], &env, None, &stdin, 120)
                .await
                .expect("grok sh process run completed without timeout/spawn error");
            let text = sh::combined_output(&out);
            assert!(
                out.status.success(),
                "grok sh script failed ({:?}):\n{text}",
                out.status.code()
            );
            text
        }
    };

    // 1) install -> rerun -> restore (Windows regular .bashrc per grok_script_test.go:769-771)
    let dir1 = tempfile::tempdir().unwrap();
    let home1 = dir1.path().join("home1");
    let gh1 = home1.join("grokhome");
    std::fs::create_dir_all(&gh1).unwrap();
    let rc1 = home1.join(rc_name);
    helpers::write_text(&rc1, "# user line\nexport FOO=1\n");
    let home1_msys = sh::msys_forward_path(&home1);

    let out1 = run(&home1, &gh1, q, b"").await;
    let rct1 = helpers::read_text(&rc1);
    assert_eq!(
        rct1.matches(block_open).count(),
        1,
        "install must write exactly one XAI_API_KEY block:\n{rct1}"
    );
    for want in [
        "# user line",
        "export FOO=1",
        "export XAI_API_KEY='proxy429'",
    ] {
        assert!(rct1.contains(want), "rc missing {want:?}:\n{rct1}");
    }
    assert!(
        out1.contains("XAI_API_KEY placeholder written to"),
        "install output missing placeholder notice:\n{out1}"
    );
    let marker = gh1.join("backup-proxy429").join("xai-api-key-created");
    assert_eq!(
        helpers::read_text(&marker),
        format!("rc_file={home1_msys}/{rc_name}\n"),
        "xai-api-key-created marker content mismatch"
    );

    run(&home1, &gh1, q, b"").await;
    assert_eq!(
        helpers::read_text(&rc1).matches(block_open).count(),
        1,
        "rerun must keep exactly one block"
    );

    run(&home1, &gh1, "?action=restore", b"y\n").await;
    let rc1_after = helpers::read_text(&rc1);
    assert!(
        !rc1_after.contains(block_open) && !rc1_after.contains("XAI_API_KEY"),
        "restore left proxy429 block:\n{rc1_after}"
    );
    assert!(
        rc1_after.contains("# user line") && rc1_after.contains("export FOO=1"),
        "restore lost user rc lines:\n{rc1_after}"
    );
    assert_eq!(rc1_after, "# user line\nexport FOO=1\n");
    helpers::assert_not_exists(
        &gh1.join("backup-proxy429"),
        "restore must delete backup dir",
    );

    // 2) pre-existing XAI_API_KEY exported by startup file is never overridden
    let dir2 = tempfile::tempdir().unwrap();
    let home2 = dir2.path().join("home2");
    let gh2 = home2.join("grokhome");
    std::fs::create_dir_all(&gh2).unwrap();
    let rc2 = home2.join(rc_name);
    helpers::write_text(&rc2, "export XAI_API_KEY='sk-real'\n");
    let out2 = run(&home2, &gh2, q, b"").await;
    let rc2_text = helpers::read_text(&rc2);
    assert!(
        !rc2_text.contains(block_open),
        "must not append XAI_API_KEY proxy block when XAI_API_KEY already exported"
    );
    assert!(
        out2.contains("already exported by"),
        "install must report existing XAI_API_KEY:\n{out2}"
    );
    assert!(rc2_text.contains("export XAI_API_KEY='sk-real'"));
    assert!(!rc2_text.contains("export XAI_API_KEY='proxy429'"));
    assert!(
        !rc2_text.contains(prompt_open),
        "install must no longer write prompt-type rc blocks:\n{rc2_text}"
    );
    let cfg2 = helpers::read_text(&gh2.join("config.toml"));
    assert!(
        cfg2.contains("[auto_mode]") && cfg2.contains(r#"prompt_type = "bare_instructions""#),
        "install must write [auto_mode] prompt_type into config.toml:\n{cfg2}"
    );

    // 3) user-edited block is left in place by rerun and restore
    let dir3 = tempfile::tempdir().unwrap();
    let home3 = dir3.path().join("home3");
    let gh3 = home3.join("grokhome");
    std::fs::create_dir_all(&gh3).unwrap();
    let rc3_path = home3.join(rc_name);
    run(&home3, &gh3, q, b"").await;
    let before_edit = helpers::read_text(&rc3_path);
    assert!(
        before_edit.contains("export XAI_API_KEY='proxy429'"),
        "install must have written placeholder block:\n{before_edit}"
    );
    let edited = before_edit.replacen(
        "export XAI_API_KEY='proxy429'",
        "export XAI_API_KEY='sk-user'",
        1,
    );
    helpers::write_text(&rc3_path, &edited);
    let out3 = run(&home3, &gh3, q, b"").await;
    assert!(
        out3.contains("edited since installation"),
        "rerun must report user-edited block:\n{out3}"
    );
    run(&home3, &gh3, "?action=restore", b"y\n").await;
    let rc3_after = helpers::read_text(&rc3_path);
    assert!(
        rc3_after.contains(block_open) && rc3_after.contains("sk-user"),
        "restore must leave user-edited block:\n{rc3_after}"
    );
    assert!(
        !rc3_after.contains(prompt_open),
        "pristine auto-review prompt block must still be removed on restore"
    );
}

#[tokio::test]
async fn test_grok_script_sh_auto_review_prompt_type_lifecycle() {
    sh::test_msys_sh_available();
    let stub_holder = tempfile::tempdir().unwrap();
    let (stub_native, _stub_msys) = sh::write_grok_stub(stub_holder.path(), false);

    let base_q = "?base=http%3A%2F%2F127.0.0.1%3A8081%2Fv1&ctx=500000&compact=95";
    let pt_line = r#"prompt_type = "bare_instructions""#;
    let legacy_open = "# >>> proxy429 grok auto-review prompt type >>>";
    let legacy_export = "export GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE='bare_instructions'";

    let rig = support::new_rig();
    let run = |home: &Path, grok_home: &Path, shell: &str, query: &str, stdin: &[u8]| {
        let state = rig.state.clone();
        let home = home.to_path_buf();
        let grok_home = grok_home.to_path_buf();
        let shell = shell.to_string();
        let query = query.to_string();
        let stdin = stdin.to_vec();
        let stub_native = stub_native.clone();
        async move {
            let body = helpers::bake_body(&state, &format!("/__groksetup.sh{query}")).await;
            assert!(!body.contains(&b'\r'), "baked grok sh must be LF-only");
            let script_dir = tempfile::tempdir().unwrap();
            let script_path = script_dir.path().join("grok-setup-baked.sh");
            helpers::write_bytes(&script_path, &body);
            let home_msys = sh::msys_forward_path(&home);
            let gh_msys = sh::msys_forward_path(&grok_home);
            let env = sh::sh_child_env(
                &home,
                &[&stub_native],
                &[
                    ("HOME", home_msys.as_str()),
                    ("GROK_HOME", gh_msys.as_str()),
                    ("SHELL", shell.as_str()),
                    ("XAI_API_KEY", ""),
                    ("GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE", "full"),
                ],
            );
            let out = sh::run_sh_with_stdin(&script_path, &[], &env, None, &stdin, 120)
                .await
                .expect("grok sh process run completed");
            let text = sh::combined_output(&out);
            assert!(
                out.status.success(),
                "grok sh failed ({:?}):\n{text}",
                out.status.code()
            );
            text
        }
    };

    let rc_name = sh::bash_rc_name();
    let seeds: Vec<(&str, Option<&str>)> = vec![
        ("fresh-no-config-file", None),
        ("append-table", Some("[ui]\npermission_mode = \"auto\"\ntheme = \"dark\"\n")),
        (
            "rewrite-full-keep-siblings",
            Some("[auto_mode]\nprompt_type = \"full\"\nclassify_timeout_ms = 45000\n\n[ui]\ntheme = \"dark\"\n"),
        ),
        (
            "insert-into-existing-table-keep-enabled",
            Some("[auto_mode]\nenabled = false\nreasoning_effort = \"low\"\n\n[ui]\ntheme = \"dark\"\n"),
        ),
        (
            "quoted-prompt-type-key",
            Some("[auto_mode]\n\"prompt_type\" = 'full'\n"),
        ),
        (
            "top-level-dotted-conflict",
            Some("auto_mode.prompt_type = \"full\"\n\n[ui]\ntheme = \"dark\"\n"),
        ),
    ];

    for (cache_suffix, shell) in [
        ("", "/bin/bash"),
        ("&cache=0", "/bin/bash"),
        ("&cache=1", "/bin/zsh"),
    ] {
        for (case_name, seed) in &seeds {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().join("home");
            let gh = home.join("grokhome");
            std::fs::create_dir_all(&gh).unwrap();
            let cfg_path = gh.join("config.toml");
            if let Some(s) = seed {
                helpers::write_text(&cfg_path, s);
            }
            let rc_path = home.join(rc_name);
            helpers::write_text(&rc_path, "# user shell line\nexport FOO=1\n");

            let out = run(&home, &gh, shell, &format!("{base_q}{cache_suffix}"), b"").await;
            let cfg = helpers::read_text(&cfg_path);
            sh::assert_valid_toml_file(&cfg_path)
                .await
                .unwrap_or_else(|e| {
                    panic!("invalid TOML for {case_name} {cache_suffix}: {e}\n{cfg}")
                });

            // Install never writes prompt-type env vars or rc blocks, and never creates the legacy marker.
            assert!(
                !cfg.contains("GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE"),
                "env var name leaked into config.toml:\n{cfg}"
            );
            assert!(
                !helpers::read_text(&rc_path).contains("GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE"),
                "rc file must not get prompt-type export:\n{}",
                helpers::read_text(&rc_path)
            );
            assert!(
                helpers::read_text(&rc_path).starts_with("# user shell line\nexport FOO=1\n"),
                "install lost user rc lines"
            );
            assert!(
                !helpers::read_text(&rc_path).contains("proxy429 grok auto-review prompt type"),
                "rc file must not get prompt-type block"
            );
            assert!(
                !gh.join("backup-proxy429")
                    .join("auto-review-prompt-type")
                    .exists(),
                "install must not write the legacy prompt-type env marker"
            );
            assert!(
                !out.contains("GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE (User environment) set to"),
                "install reported setting User env var:\n{out}"
            );

            if *case_name == "top-level-dotted-conflict" {
                assert!(
                    out.contains("Auto-review prompt-type edit skipped"),
                    "conflict case must warn about skipped prompt-type edit:\n{out}"
                );
                assert!(cfg.contains("auto_mode.prompt_type = \"full\""));
                assert_eq!(
                    cfg.matches("\n[auto_mode]").count(),
                    0,
                    "conflict must not append [auto_mode]:\n{cfg}"
                );
                assert!(cfg.contains(r#"xai_api_base_url = "http://127.0.0.1:8081/v1""#));
            } else {
                assert_eq!(
                    cfg.matches("[auto_mode]").count(),
                    1,
                    "expected single [auto_mode]:\n{cfg}"
                );
                assert_eq!(
                    cfg.matches(pt_line).count(),
                    1,
                    "expected single prompt_type:\n{cfg}"
                );
                assert!(
                    !cfg.contains("prompt_type = \"full\""),
                    "full prompt_type survived:\n{cfg}"
                );
                assert!(cfg.contains("auto_compact_threshold_percent = 95"));

                if *case_name == "rewrite-full-keep-siblings" {
                    assert!(
                        out.contains("Rewrote auto_mode.prompt_type"),
                        "missing rewrite report:\n{out}"
                    );
                    assert!(
                        cfg.contains("classify_timeout_ms = 45000"),
                        "sibling key lost:\n{cfg}"
                    );
                    assert!(
                        !cfg.contains("enabled = "),
                        "must not add enabled key:\n{cfg}"
                    );
                }
                if *case_name == "insert-into-existing-table-keep-enabled" {
                    assert!(
                        cfg.contains("enabled = false"),
                        "enabled=false must stay untouched:\n{cfg}"
                    );
                    assert!(
                        cfg.contains("reasoning_effort = \"low\""),
                        "reasoning_effort lost:\n{cfg}"
                    );
                    // prompt_type must belong to [auto_mode], i.e. appear before the [ui] header.
                    let ia = cfg.find("[auto_mode]").unwrap();
                    let ip = cfg.find(pt_line).unwrap();
                    let iu = cfg.find("[ui]").unwrap();
                    assert!(
                        ia < ip && ip < iu,
                        "prompt_type inserted outside [auto_mode]:\n{cfg}"
                    );
                }
                if *case_name == "quoted-prompt-type-key" {
                    assert!(
                        !cfg.contains("\"prompt_type\""),
                        "old quoted key left duplicated:\n{cfg}"
                    );
                }
            }

            // Idempotent rerun (opposite cache flag also keeps bare_instructions).
            run(&home, &gh, shell, &format!("{base_q}&cache=1"), b"").await;
            let cfg2 = helpers::read_text(&cfg_path);
            if *case_name != "top-level-dotted-conflict" {
                assert_eq!(
                    cfg2.matches(pt_line).count(),
                    1,
                    "rerun duplicated prompt_type:\n{cfg2}"
                );
                assert_eq!(
                    cfg2.matches("[auto_mode]").count(),
                    1,
                    "rerun duplicated [auto_mode]:\n{cfg2}"
                );
            }

            // Restore returns exact pre-install config bytes (or removes the file when absent).
            run(&home, &gh, shell, "?action=restore", b"y\n").await;
            assert!(!gh.join("backup-proxy429").exists());
            match seed {
                Some(s) => {
                    assert_eq!(
                        helpers::read_text(&cfg_path),
                        *s,
                        "restore config bytes mismatch for {case_name}"
                    );
                    assert!(!helpers::read_text(&cfg_path).contains("bare_instructions"));
                }
                None => {
                    assert!(
                        !cfg_path.exists(),
                        "restore must delete config.toml that did not exist pre-install"
                    );
                }
            }
            assert_eq!(
                helpers::read_text(&rc_path),
                "# user shell line\nexport FOO=1\n",
                "restore touched user rc lines"
            );
        }
    }

    // Legacy 2.3.0 rc block marker cleanup on restore (pristine removed, edited left alone).
    for edited_block in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let gh = home.join("grokhome");
        std::fs::create_dir_all(&gh).unwrap();
        run(&home, &gh, "/bin/bash", base_q, b"").await;

        let rc_path = home.join(".bashrc");
        let export_line = if edited_block {
            "export GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE='just_command'"
        } else {
            legacy_export
        };
        let legacy_block = format!(
            "{legacy_open}\n{export_line}\n# <<< proxy429 grok auto-review prompt type <<<\n"
        );
        helpers::write_text(
            &rc_path,
            &format!("# user line\nexport FOO=1\n{legacy_block}"),
        );
        let marker = gh.join("backup-proxy429").join("auto-review-prompt-type");
        helpers::write_text(
            &marker,
            &format!("rc_file={}\n", sh::msys_forward_path(&rc_path)),
        );

        run(&home, &gh, "/bin/bash", "?action=restore", b"y\n").await;
        let rc_after = helpers::read_text(&rc_path);
        assert!(rc_after.contains("# user line\nexport FOO=1"));
        assert!(!gh.join("backup-proxy429").exists());
        if edited_block {
            assert!(
                rc_after.contains("export GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE='just_command'"),
                "edited legacy block must be left alone:\n{rc_after}"
            );
        } else {
            assert!(
                !rc_after.contains(legacy_open)
                    && !rc_after.contains("GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE"),
                "pristine legacy block must be removed:\n{rc_after}"
            );
        }
    }
}

#[tokio::test]
async fn test_grok_script_ps1_auto_review_prompt_type_irm_lifecycle() {
    if !cfg!(windows) || !sh::powershell_available() {
        return;
    }
    let stub_holder = tempfile::tempdir().unwrap();
    let (stub_native, _stub_msys) = sh::write_grok_stub(stub_holder.path(), false);
    let env_name = "GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE";
    let base_q = "base=http%3A%2F%2F127.0.0.1%3A8081%2Fv1&ctx=500000&compact=95";
    let pt_line = r#"prompt_type = "bare_instructions""#;

    let rig = support::new_rig();

    // 1) cache=0, cache=1 and omitted cache all write [auto_mode] prompt_type in config.toml
    //    and NEVER touch the User or process environment variable on install.
    for (idx, cache_part) in ["&cache=0", "&cache=1", ""].iter().enumerate() {
        let work = tempfile::tempdir().unwrap();
        let gh = work.path().join("grokhome");
        let env_dir = work.path().join("shim-env");
        std::fs::create_dir_all(&gh).unwrap();
        std::fs::create_dir_all(&env_dir).unwrap();
        helpers::write_text(
            &gh.join("config.toml"),
            "[ui]\npermission_mode = \"auto\"\n",
        );

        let q = format!("/__groksetup.ps1?{base_q}{cache_part}");
        let (out, ok, sess_env) = sh::run_grok_ps1_irm(
            rig.state.clone(),
            work.path(),
            &[&stub_native],
            &gh,
            &env_dir,
            &q,
            Some("full"),
            "",
        )
        .await;
        assert!(ok, "ps1 irm install failed (case {idx}):\n{out}");
        sh::assert_user_env_unset(&env_dir, env_name);
        assert_eq!(
            sess_env.as_deref(),
            Some("full"),
            "install must not modify current session env var: {out}"
        );

        let cfg_path = gh.join("config.toml");
        let cfg = helpers::read_text(&cfg_path);
        assert_eq!(cfg.matches("[auto_mode]").count(), 1, "{cfg}");
        assert_eq!(cfg.matches(pt_line).count(), 1, "{cfg}");
        assert!(cfg.contains("permission_mode = \"auto\""));
        assert!(
            out.contains(r#"[auto_mode] prompt_type = "bare_instructions""#),
            "install report missing [auto_mode] line:\n{out}"
        );
        assert!(!gh
            .join("backup-proxy429")
            .join("auto-review-prompt-type")
            .exists());

        // Rerun with another cache flag stays idempotent.
        let q2 = if cache_part.is_empty() {
            format!("/__groksetup.ps1?{base_q}&cache=1")
        } else {
            format!("/__groksetup.ps1?{base_q}&cache=0")
        };
        let (out2, ok2, _) = sh::run_grok_ps1_irm(
            rig.state.clone(),
            work.path(),
            &[&stub_native],
            &gh,
            &env_dir,
            &q2,
            None,
            "",
        )
        .await;
        assert!(ok2, "ps1 rerun failed:\n{out2}");
        let cfg2 = helpers::read_text(&cfg_path);
        assert_eq!(cfg2.matches(pt_line).count(), 1);
        assert_eq!(cfg2.matches("[auto_mode]").count(), 1);
        sh::assert_valid_toml_file(&cfg_path)
            .await
            .expect("valid TOML after ps1 rerun");

        // Restore puts back exact pre-install config bytes.
        let (out3, ok3, _) = sh::run_grok_ps1_irm(
            rig.state.clone(),
            work.path(),
            &[&stub_native],
            &gh,
            &env_dir,
            "/__groksetup.ps1?action=restore",
            None,
            "y\n",
        )
        .await;
        assert!(ok3, "restore failed:\n{out3}");
        assert_eq!(
            helpers::read_text(&cfg_path),
            "[ui]\npermission_mode = \"auto\"\n"
        );
        assert!(!gh.join("backup-proxy429").exists());
    }

    // 2) Existing [auto_mode] with prompt_type='full' and sibling keys: rewrite prompt_type only.
    let work2 = tempfile::tempdir().unwrap();
    let gh2 = work2.path().join("grokhome");
    let env_dir2 = work2.path().join("shim-env");
    std::fs::create_dir_all(&gh2).unwrap();
    std::fs::create_dir_all(&env_dir2).unwrap();
    let seed2 = "[auto_mode]\nenabled = false\nprompt_type = 'full'\nclassify_timeout_ms = 12000\n";
    helpers::write_text(&gh2.join("config.toml"), seed2);

    let (out_b, ok_b, _) = sh::run_grok_ps1_irm(
        rig.state.clone(),
        work2.path(),
        &[&stub_native],
        &gh2,
        &env_dir2,
        &format!("/__groksetup.ps1?{base_q}&cache=0"),
        None,
        "",
    )
    .await;
    assert!(ok_b, "{out_b}");
    assert!(out_b.contains("Rewrote auto_mode.prompt_type"), "{out_b}");
    let cfg_b = helpers::read_text(&gh2.join("config.toml"));
    assert!(cfg_b.contains("enabled = false") && cfg_b.contains("classify_timeout_ms = 12000"));
    assert_eq!(cfg_b.matches(pt_line).count(), 1);
    sh::assert_valid_toml_file(&gh2.join("config.toml"))
        .await
        .expect("valid TOML");

    // 3) Legacy 2.3.0 User env marker cleanup on restore (had_previous=0 -> removed;
    //    had_previous=1 -> restored prior value; changed value -> left alone).
    for (marker_body, prior_user, expected_after) in [
        (
            "had_previous=0\nprevious=\nwrote=bare_instructions\n",
            Some("bare_instructions"),
            None,
        ),
        (
            "had_previous=1\nprevious=no_user_tool_prefix\nwrote=bare_instructions\n",
            Some("bare_instructions"),
            Some("no_user_tool_prefix"),
        ),
        (
            "had_previous=0\nprevious=\nwrote=bare_instructions\n",
            Some("just_command"),
            Some("just_command"),
        ),
    ] {
        // Fresh backup directory from a new install, then plant the legacy marker + User env.
        let work3 = tempfile::tempdir().unwrap();
        let gh3 = work3.path().join("grokhome");
        let env_dir3 = work3.path().join("shim-env");
        std::fs::create_dir_all(&gh3).unwrap();
        std::fs::create_dir_all(&env_dir3).unwrap();
        let (_, ok3i, _) = sh::run_grok_ps1_irm(
            rig.state.clone(),
            work3.path(),
            &[&stub_native],
            &gh3,
            &env_dir3,
            &format!("/__groksetup.ps1?{base_q}"),
            None,
            "",
        )
        .await;
        assert!(ok3i);
        if let Some(pu) = prior_user {
            sh::seed_user_env(&env_dir3, env_name, pu);
        }
        helpers::write_text(
            &gh3.join("backup-proxy429").join("auto-review-prompt-type"),
            marker_body,
        );

        let (out_r, ok_r, _) = sh::run_grok_ps1_irm(
            rig.state.clone(),
            work3.path(),
            &[&stub_native],
            &gh3,
            &env_dir3,
            "/__groksetup.ps1?action=restore",
            None,
            "y\n",
        )
        .await;
        assert!(ok_r, "legacy cleanup restore failed:\n{out_r}");
        match expected_after {
            None => sh::assert_user_env_unset(&env_dir3, env_name),
            Some(want) => sh::assert_user_env(&env_dir3, env_name, want),
        }
    }
}

#[tokio::test]
async fn test_grok_cache_merge_all_sh() {
    // grok_script_test.go:464-478 — Go's `sh` subtest runs ALL 28 table cases under the `sh` variant.
    sh::test_msys_sh_available();
    let rig = support::new_rig();
    let cases = sh::grok_script_cases();
    assert_eq!(
        cases.len(),
        28,
        "grok_script_cases() must hold all 28 Go table cases"
    );
    let mut handles = Vec::new();
    for c in cases {
        let state = rig.state.clone();
        let name = c.name.clone();
        handles.push((
            name.clone(),
            tokio::spawn(async move {
                sh::run_grok_named_case(&state, "sh", &name).await;
            }),
        ));
    }
    let mut passed = 0usize;
    let mut failures = Vec::new();
    for (name, h) in handles {
        match h.await {
            Ok(()) => passed += 1,
            Err(e) => failures.push(format!("sh case {name} failed: {e}")),
        }
    }
    assert_eq!(
        passed, 28,
        "all 28 sh cache-merge cases must pass; failures: {failures:?}"
    );
}

#[tokio::test]
async fn redline_cc2_grok_script_bom_and_menu_trim_parity() {
    sh::test_msys_sh_available();
    let rig = support::new_rig();
    let state = rig.state.clone();

    // 1) A UTF-8 BOM at the start of config.toml must not hide the first table header
    // (otherwise the script appends a duplicate table and writes invalid TOML).
    for v in sh::GROK_SCRIPT_VARIANTS {
        if v.ps1 && sh::skip_no_powershell("grok BOM parity") {
            continue;
        }
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let gh = dir.path().join("grokhome");
        std::fs::create_dir_all(&gh).unwrap();
        let (stub_native, _stub_msys) = sh::write_grok_stub(dir.path(), false);
        let seed = "\u{feff}[endpoints]\nxai_api_base_url = \"http://old:9/v1\"\n\n[features]\nremote_fetch = true\n\n[models]\ndefault = \"fable\"\n";
        helpers::write_text(&gh.join("config.toml"), seed);
        std::fs::create_dir_all(gh.join("backup-proxy429")).unwrap();
        helpers::write_text(
            &gh.join("backup-proxy429").join("config.toml"),
            "\u{feff}[models]\ndefault = \"grok-4.6\"\n",
        );
        helpers::write_text(
            &gh.join("backup-proxy429").join("manifest.txt"),
            "original_config_existed=1\nmanaged_models=fable\n",
        );
        let body = helpers::bake_body(
            &state,
            &format!("{}?base=http://127.0.0.1:8081/v1", v.endpoint),
        )
        .await;
        let script_path = dir.path().join(v.file);
        let shim_env_dir = dir.path().join("shim-user-env");
        std::fs::create_dir_all(&shim_env_dir).unwrap();
        let (out, label) = if v.ps1 {
            helpers::write_bytes(&script_path, &sh::apply_env_shim(&body));
            let gh_s = gh.to_string_lossy().into_owned();
            let shim_s = shim_env_dir.to_string_lossy().into_owned();
            let env = sh::ps_child_env(
                dir.path(),
                &[&stub_native],
                &[
                    ("GROK_HOME", gh_s.as_str()),
                    ("XAI_API_KEY", "proxy429"),
                    ("PROXY429_TEST_ENV_DIR", shim_s.as_str()),
                ],
            );
            (
                sh::run_ps1_with_stdin(&script_path, &[], &env, None, b"", 120)
                    .await
                    .unwrap(),
                "ps1",
            )
        } else {
            helpers::write_bytes(&script_path, &body);
            let gh_m = sh::msys_forward_path(&gh);
            let env = sh::sh_child_env(
                &home,
                &[&stub_native],
                &[("GROK_HOME", gh_m.as_str()), ("XAI_API_KEY", "proxy429")],
            );
            (
                sh::run_sh_with_stdin(&script_path, &[], &env, None, b"", 120)
                    .await
                    .unwrap(),
                "sh",
            )
        };
        let text = sh::combined_output(&out);
        assert!(out.status.success(), "{label} BOM install failed:\n{text}");
        let cfg_path = gh.join("config.toml");
        if let Err(e) = sh::assert_valid_toml_file(&cfg_path).await {
            panic!(
                "{label}: BOM-prefixed config produced invalid TOML: {e}\n{}",
                helpers::read_text(&cfg_path)
            );
        }
        let cfg = helpers::read_text(&cfg_path);
        assert_eq!(
            cfg.matches("[endpoints]").count(),
            1,
            "{label}: duplicate [endpoints] after BOM config:\n{cfg}"
        );
        assert_eq!(
            cfg.matches("[features]").count(),
            1,
            "{label}: duplicate [features] after BOM config:\n{cfg}"
        );
        assert!(
            cfg.contains("xai_api_base_url = \"http://127.0.0.1:8081/v1\""),
            "{label}: endpoint not rewritten:\n{cfg}"
        );
        assert!(
            !cfg.contains("models_base_url"),
            "{label}: old models_base_url left:\n{cfg}"
        );
        assert!(
            cfg.contains("default = \"grok-4.6\""),
            "{label}: BOM backup [models] default not restored:\n{cfg}"
        );
        assert!(
            !cfg.contains("fable"),
            "{label}: managed old default left:\n{cfg}"
        );
        assert!(
            text.contains("Restored models.default from the pre-install backup"),
            "{label}: missing restore report:\n{text}"
        );
    }

    // 2) Interactive menu: a whitespace-padded "2 " choice must restore in both variants.
    for v in sh::GROK_SCRIPT_VARIANTS {
        if v.ps1 && sh::skip_no_powershell("grok menu trim parity") {
            continue;
        }
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let gh = dir.path().join("grokhome");
        std::fs::create_dir_all(&gh).unwrap();
        let (stub_native, _) = sh::write_grok_stub(dir.path(), false);
        let backup_cfg = "[features]\nremote_fetch = false\n";
        helpers::write_text(&gh.join("config.toml"), "[features]\nremote_fetch = true\n");
        std::fs::create_dir_all(gh.join("backup-proxy429")).unwrap();
        helpers::write_text(&gh.join("backup-proxy429").join("config.toml"), backup_cfg);
        helpers::write_text(
            &gh.join("backup-proxy429").join("manifest.txt"),
            "original_config_existed=1\nmanaged_models=\n",
        );
        let body = helpers::bake_body(&state, v.endpoint).await;
        let script_path = dir.path().join(v.file);
        let shim_env_dir = dir.path().join("shim-user-env");
        std::fs::create_dir_all(&shim_env_dir).unwrap();
        let (out, label) = if v.ps1 {
            helpers::write_bytes(&script_path, &sh::apply_env_shim(&body));
            let gh_s = gh.to_string_lossy().into_owned();
            let shim_s = shim_env_dir.to_string_lossy().into_owned();
            let env = sh::ps_child_env(
                dir.path(),
                &[&stub_native],
                &[
                    ("GROK_HOME", gh_s.as_str()),
                    ("XAI_API_KEY", "proxy429"),
                    ("PROXY429_TEST_ENV_DIR", shim_s.as_str()),
                ],
            );
            (
                sh::run_ps1_with_stdin(&script_path, &[], &env, None, b"2 \ny\n", 120)
                    .await
                    .unwrap(),
                "ps1",
            )
        } else {
            helpers::write_bytes(&script_path, &body);
            let gh_m = sh::msys_forward_path(&gh);
            let env = sh::sh_child_env(
                &home,
                &[&stub_native],
                &[("GROK_HOME", gh_m.as_str()), ("XAI_API_KEY", "proxy429")],
            );
            (
                sh::run_sh_with_stdin(&script_path, &[], &env, None, b"2 \ny\n", 120)
                    .await
                    .unwrap(),
                "sh",
            )
        };
        let text = sh::combined_output(&out);
        assert!(
            out.status.success(),
            "{label} padded menu restore failed:\n{text}"
        );
        assert!(
            text.contains("config.toml restored"),
            "{label}: padded '2 ' did not restore:\n{text}"
        );
        assert!(
            !gh.join("backup-proxy429").exists(),
            "{label}: restore must delete backup dir:\n{text}"
        );
        assert_eq!(
            helpers::read_text(&gh.join("config.toml")),
            backup_cfg,
            "{label}: restored bytes mismatch"
        );
    }
}

#[tokio::test]
async fn redline_cc3_grok_malformed_quoted_value_parity() {
    sh::test_msys_sh_available();
    let rig = support::new_rig();
    let state = rig.state.clone();
    for v in sh::GROK_SCRIPT_VARIANTS {
        if v.ps1 && sh::skip_no_powershell("grok malformed quote parity") {
            continue;
        }
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let gh = dir.path().join("grokhome");
        std::fs::create_dir_all(&gh).unwrap();
        let (stub_native, _stub_msys) = sh::write_grok_stub(dir.path(), false);
        // Malformed unterminated quoted value that would equal a managed id if the
        // leading quote were stripped: both variants must return the raw trimmed value.
        helpers::write_text(&gh.join("config.toml"), "[models]\ndefault = \"fable\n");
        std::fs::create_dir_all(gh.join("backup-proxy429")).unwrap();
        helpers::write_text(
            &gh.join("backup-proxy429").join("manifest.txt"),
            "original_config_existed=1\nmanaged_models=fable\n",
        );
        let body = helpers::bake_body(
            &state,
            &format!("{}?base=http://127.0.0.1:8081/v1", v.endpoint),
        )
        .await;
        let script_path = dir.path().join(v.file);
        let shim_env_dir = dir.path().join("shim-user-env");
        std::fs::create_dir_all(&shim_env_dir).unwrap();
        let (out, label) = if v.ps1 {
            helpers::write_bytes(&script_path, &sh::apply_env_shim(&body));
            let gh_s = gh.to_string_lossy().into_owned();
            let shim_s = shim_env_dir.to_string_lossy().into_owned();
            let env = sh::ps_child_env(
                dir.path(),
                &[&stub_native],
                &[
                    ("GROK_HOME", gh_s.as_str()),
                    ("XAI_API_KEY", "proxy429"),
                    ("PROXY429_TEST_ENV_DIR", shim_s.as_str()),
                ],
            );
            (
                sh::run_ps1_with_stdin(&script_path, &[], &env, None, b"", 120)
                    .await
                    .unwrap(),
                "ps1",
            )
        } else {
            helpers::write_bytes(&script_path, &body);
            let gh_m = sh::msys_forward_path(&gh);
            let env = sh::sh_child_env(
                &home,
                &[&stub_native],
                &[("GROK_HOME", gh_m.as_str()), ("XAI_API_KEY", "proxy429")],
            );
            (
                sh::run_sh_with_stdin(&script_path, &[], &env, None, b"", 120)
                    .await
                    .unwrap(),
                "sh",
            )
        };
        let text = sh::combined_output(&out);
        assert!(
            out.status.success(),
            "{label} malformed-quote install failed:\n{text}"
        );
        assert!(
            !text.contains("Removed models.default"),
            "{label}: unterminated quoted value must not match a managed id:\n{text}"
        );
        let cfg = helpers::read_text(&gh.join("config.toml"));
        assert!(
            cfg.contains("default = \"fable"),
            "{label}: malformed quoted value must be preserved raw:\n{cfg}"
        );
    }
}

#[tokio::test]
async fn redline_cc7_grok_missing_config_dir_rejected_both_variants() {
    sh::test_msys_sh_available();
    let rig = support::new_rig();
    let state = rig.state.clone();
    for v in sh::GROK_SCRIPT_VARIANTS {
        if v.ps1 && sh::skip_no_powershell("grok missing config dir parity") {
            continue;
        }
        for query in [
            format!("{}?base=http://127.0.0.1:8081/v1", v.endpoint),
            format!("{}?action=restore", v.endpoint),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().join("home");
            let gh = dir.path().join("grokhome");
            std::fs::create_dir_all(&home).unwrap();
            assert!(!gh.exists(), "precondition: GROK_HOME must not exist");
            let (stub_native, _stub_msys) = sh::write_grok_stub(dir.path(), false);
            let body = helpers::bake_body(&state, &query).await;
            let script_path = dir.path().join(v.file);
            let shim_env_dir = dir.path().join("shim-user-env");
            std::fs::create_dir_all(&shim_env_dir).unwrap();
            let (out, label) = if v.ps1 {
                helpers::write_bytes(&script_path, &sh::apply_env_shim(&body));
                let gh_s = gh.to_string_lossy().into_owned();
                let shim_s = shim_env_dir.to_string_lossy().into_owned();
                let env = sh::ps_child_env(
                    dir.path(),
                    &[&stub_native],
                    &[
                        ("GROK_HOME", gh_s.as_str()),
                        ("XAI_API_KEY", "proxy429"),
                        ("PROXY429_TEST_ENV_DIR", shim_s.as_str()),
                    ],
                );
                (
                    sh::run_ps1_with_stdin(&script_path, &[], &env, None, b"", 120)
                        .await
                        .unwrap(),
                    "ps1",
                )
            } else {
                helpers::write_bytes(&script_path, &body);
                let home_msys = sh::msys_forward_path(&home);
                let gh_msys = sh::msys_forward_path(&gh);
                let env = sh::sh_child_env(
                    &home,
                    &[&stub_native],
                    &[
                        ("HOME", home_msys.as_str()),
                        ("GROK_HOME", gh_msys.as_str()),
                        ("XAI_API_KEY", "proxy429"),
                    ],
                );
                (
                    sh::run_sh_with_stdin(&script_path, &[], &env, None, b"", 120)
                        .await
                        .unwrap(),
                    "sh",
                )
            };
            let text = sh::combined_output(&out);
            assert!(
                !out.status.success(),
                "{label} {query}: missing Grok config dir must abort:\n{text}"
            );
            assert!(
                text.contains("Grok config directory not found:"),
                "{label} {query}: missing prerequisite message:\n{text}"
            );
            assert!(
                text.contains(&gh.to_string_lossy().to_string())
                    || text.contains(&sh::msys_forward_path(&gh)),
                "{label} {query}: message must name the missing directory:\n{text}"
            );
            assert!(
                !gh.exists(),
                "{label} {query}: aborting must not create the config directory"
            );
        }
    }
}

#[tokio::test]
async fn redline_cc6_grok_trailing_blank_lines_parity() {
    sh::test_msys_sh_available();
    let rig = support::new_rig();
    let state = rig.state.clone();
    let seed = "[endpoints]\nxai_api_base_url = \"http://old:9/v1\"\n\n\n";
    let mut cfgs: Vec<String> = Vec::new();
    for v in sh::GROK_SCRIPT_VARIANTS {
        if v.ps1 && sh::skip_no_powershell("grok trailing blanks parity") {
            continue;
        }
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let gh = dir.path().join("grokhome");
        std::fs::create_dir_all(&gh).unwrap();
        let (stub_native, _stub_msys) = sh::write_grok_stub(dir.path(), false);
        helpers::write_text(&gh.join("config.toml"), seed);
        let body = helpers::bake_body(
            &state,
            &format!("{}?base=http://127.0.0.1:8081/v1", v.endpoint),
        )
        .await;
        let script_path = dir.path().join(v.file);
        let shim_env_dir = dir.path().join("shim-user-env");
        std::fs::create_dir_all(&shim_env_dir).unwrap();
        let (out, label) = if v.ps1 {
            helpers::write_bytes(&script_path, &sh::apply_env_shim(&body));
            let gh_s = gh.to_string_lossy().into_owned();
            let shim_s = shim_env_dir.to_string_lossy().into_owned();
            let env = sh::ps_child_env(
                dir.path(),
                &[&stub_native],
                &[
                    ("GROK_HOME", gh_s.as_str()),
                    ("XAI_API_KEY", "proxy429"),
                    ("PROXY429_TEST_ENV_DIR", shim_s.as_str()),
                ],
            );
            (
                sh::run_ps1_with_stdin(&script_path, &[], &env, None, b"", 120)
                    .await
                    .unwrap(),
                "ps1",
            )
        } else {
            helpers::write_bytes(&script_path, &body);
            let gh_m = sh::msys_forward_path(&gh);
            let env = sh::sh_child_env(
                &home,
                &[&stub_native],
                &[("GROK_HOME", gh_m.as_str()), ("XAI_API_KEY", "proxy429")],
            );
            (
                sh::run_sh_with_stdin(&script_path, &[], &env, None, b"", 120)
                    .await
                    .unwrap(),
                "sh",
            )
        };
        let text = sh::combined_output(&out);
        assert!(
            out.status.success(),
            "{label} trailing-blank install failed:\n{text}"
        );
        let cfg_path = gh.join("config.toml");
        sh::assert_valid_toml_file(&cfg_path)
            .await
            .expect("valid TOML");
        let cfg = helpers::read_text(&cfg_path);
        assert!(
            !cfg.contains("v1\"\n\n\n"),
            "{label}: trailing blanks must be dropped before appended tables:\n{cfg}"
        );
        cfgs.push(cfg);
    }
    if cfgs.len() == 2 {
        assert_eq!(
            cfgs[0], cfgs[1],
            "ps1 and sh must produce byte-identical config for trailing-blank input"
        );
    }
}
