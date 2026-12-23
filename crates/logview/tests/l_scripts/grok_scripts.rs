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
    let prompt_export = "export GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE='bare_instructions'";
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
    assert_eq!(
        rc2_text.matches(prompt_open).count(),
        1,
        "auto-review prompt block must be written even when XAI_API_KEY is preset:\n{rc2_text}"
    );
    assert!(rc2_text.contains(prompt_export));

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

    let prompt_open = "# >>> proxy429 grok auto-review prompt type >>>";
    let prompt_close = "# <<< proxy429 grok auto-review prompt type <<<";
    let prompt_export = "export GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE='bare_instructions'";
    let base_q = "?base=http%3A%2F%2F127.0.0.1%3A8081%2Fv1&ctx=500000&compact=95";
    let bash_rc_name = sh::bash_rc_name();

    let rig = support::new_rig();
    let run = |home: &Path,
               grok_home: &Path,
               shell: &str,
               query: &str,
               stdin: &[u8],
               proc_prompt: &str| {
        let state = rig.state.clone();
        let home = home.to_path_buf();
        let grok_home = grok_home.to_path_buf();
        let shell = shell.to_string();
        let query = query.to_string();
        let stdin = stdin.to_vec();
        let proc_prompt = proc_prompt.to_string();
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
                    (
                        "GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE",
                        proc_prompt.as_str(),
                    ),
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

    // 1) bare_instructions written for cache omitted, cache=0, and cache=1, even when the
    //    shell already exports full (both in process env and earlier in the rc file).
    for (idx, (cache_suffix, proc_val)) in [
        ("", "full"),
        ("&cache=0", "full"),
        ("&cache=1", "just_command"),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let gh = home.join("grokhome");
        std::fs::create_dir_all(&gh).unwrap();
        let rc_path = home.join(bash_rc_name);
        let seed = "export GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE='full'
# user line
";
        helpers::write_text(&rc_path, seed);

        let out = run(
            &home,
            &gh,
            "/bin/bash",
            &format!("{base_q}{cache_suffix}"),
            b"",
            proc_val,
        )
        .await;
        assert!(
            out.contains("GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE=bare_instructions written to"),
            "install must report bare_instructions write (cache_suffix={cache_suffix}):\n{out}"
        );
        let rc_text = helpers::read_text(&rc_path);
        assert_eq!(rc_text.matches(prompt_open).count(), 1, "{rc_text}");
        assert_eq!(rc_text.matches(prompt_close).count(), 1, "{rc_text}");
        assert_eq!(rc_text.matches(prompt_export).count(), 1, "{rc_text}");
        assert!(!rc_text.contains(
            "GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE='full'
# >>> proxy429 grok auto-review"
        ));

        // Sourcing the rc must leave bare_instructions as the effective value even though
        // an earlier user line exported 'full'.
        let rc_msys = sh::msys_forward_path(&rc_path);
        let eff_env = sh::sh_child_env(&home, &[&stub_native], &[]);
        let eff = sh::run_sh_c(
            &format!(". '{rc_msys}' >/dev/null 2>&1; printf '%s' \"$GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE\""),
            &eff_env,
            &home,
            15,
        )
        .await;
        assert_eq!(
            String::from_utf8_lossy(&eff.stdout),
            "bare_instructions",
            "sourced rc must export bare_instructions (case {idx})"
        );

        let marker = gh.join("backup-proxy429").join("auto-review-prompt-type");
        assert_eq!(
            helpers::read_text(&marker),
            format!("rc_file={}/{bash_rc_name}\n", sh::msys_forward_path(&home))
        );

        // Rerun is idempotent and still exactly one block.
        run(
            &home,
            &gh,
            "/bin/bash",
            &format!("{base_q}{cache_suffix}"),
            b"",
            "bare_instructions",
        )
        .await;
        assert_eq!(helpers::read_text(&rc_path).matches(prompt_open).count(), 1);

        // Config itself never receives the env var or a model name from it.
        let cfg = helpers::read_text(&gh.join("config.toml"));
        assert!(!cfg.contains("GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE"));
        assert!(!cfg.contains("bare_instructions"));

        // Restore removes the block cleanly and keeps user lines untouched.
        run(
            &home,
            &gh,
            "/bin/bash",
            "?action=restore",
            b"y\n",
            "bare_instructions",
        )
        .await;
        assert_eq!(
            helpers::read_text(&rc_path),
            seed,
            "restore must return rc to seed"
        );
        assert!(!gh.join("backup-proxy429").exists());
    }

    // 2) Switching shells between runs cleans the pristine block from the old rc.
    let dir_sw = tempfile::tempdir().unwrap();
    let home_sw = dir_sw.path().join("home");
    let gh_sw = home_sw.join("grokhome");
    std::fs::create_dir_all(&gh_sw).unwrap();
    run(&home_sw, &gh_sw, "/bin/bash", base_q, b"", "").await;
    let bashrc = home_sw.join(bash_rc_name);
    assert!(helpers::read_text(&bashrc).contains(prompt_open));
    run(&home_sw, &gh_sw, "/bin/zsh", base_q, b"", "").await;
    assert!(!helpers::read_text(&bashrc).contains(prompt_open));
    let zshrc = home_sw.join(".zshrc");
    assert_eq!(helpers::read_text(&zshrc).matches(prompt_open).count(), 1);

    // 3) A user-edited prompt block is left in place on rerun and restore.
    let dir_ed = tempfile::tempdir().unwrap();
    let home_ed = dir_ed.path().join("home");
    let gh_ed = home_ed.join("grokhome");
    std::fs::create_dir_all(&gh_ed).unwrap();
    run(&home_ed, &gh_ed, "/bin/bash", base_q, b"", "").await;
    let rc_ed = home_ed.join(bash_rc_name);
    let edited = helpers::read_text(&rc_ed).replacen(
        prompt_export,
        "export GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE='just_command'",
        1,
    );
    helpers::write_text(&rc_ed, &edited);
    let out_ed = run(&home_ed, &gh_ed, "/bin/bash", base_q, b"", "").await;
    assert!(out_ed.contains("edited since installation"), "{out_ed}");
    run(&home_ed, &gh_ed, "/bin/bash", "?action=restore", b"y\n", "").await;
    assert!(helpers::read_text(&rc_ed)
        .contains("export GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE='just_command'"));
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

    let rig = support::new_rig();

    // 1) cache=0, cache=1 and omitted cache all persist bare_instructions at User scope via
    //    the exact `irm ... | iex` flow, and also set it in the running PowerShell session.
    for (idx, cache_part) in ["&cache=0", "&cache=1", ""].iter().enumerate() {
        let work = tempfile::tempdir().unwrap();
        let gh = work.path().join("grokhome");
        let env_dir = work.path().join("shim-env");
        std::fs::create_dir_all(&gh).unwrap();
        std::fs::create_dir_all(&env_dir).unwrap();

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
        assert_eq!(
            sh::read_user_env(&env_dir, env_name).as_deref(),
            Some("bare_instructions"),
            "{out}"
        );
        assert_eq!(
            sess_env.as_deref(),
            Some("bare_instructions"),
            "current session must see bare_instructions immediately: {out}"
        );
        assert!(out.contains(
            "GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE (User environment) set to 'bare_instructions'"
        ));

        let marker = gh.join("backup-proxy429").join("auto-review-prompt-type");
        assert_eq!(
            helpers::read_text(&marker),
            "had_previous=0\nprevious=\nwrote=bare_instructions\n"
        );

        // Rerun with a different cache flag keeps had_previous=0 (not bare_instructions).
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
        assert!(helpers::read_text(&marker).starts_with("had_previous=0\nprevious=\n"));

        // Restore removes the User value again.
        let (out3, _, _) = sh::run_grok_ps1_irm(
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
        sh::assert_user_env_unset(&env_dir, env_name);
        assert!(
            out3.contains("GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE (User environment) removed again"),
            "restore output:\n{out3}"
        );
        assert!(!gh.join("backup-proxy429").exists());
    }

    // 2) A pre-existing User value is recorded once and restored on restore.
    let work2 = tempfile::tempdir().unwrap();
    let gh2 = work2.path().join("grokhome");
    let env_dir2 = work2.path().join("shim-env");
    std::fs::create_dir_all(&gh2).unwrap();
    std::fs::create_dir_all(&env_dir2).unwrap();
    sh::seed_user_env(&env_dir2, env_name, "no_user_tool_prefix");

    let (out_b, ok_b, sess_b) = sh::run_grok_ps1_irm(
        rig.state.clone(),
        work2.path(),
        &[&stub_native],
        &gh2,
        &env_dir2,
        &format!("/__groksetup.ps1?{base_q}&cache=1"),
        None,
        "",
    )
    .await;
    assert!(ok_b, "{out_b}");
    assert_eq!(
        sh::read_user_env(&env_dir2, env_name).as_deref(),
        Some("bare_instructions")
    );
    assert_eq!(sess_b.as_deref(), Some("bare_instructions"));
    assert!(
        helpers::read_text(&gh2.join("backup-proxy429").join("auto-review-prompt-type"))
            .contains("had_previous=1\nprevious=no_user_tool_prefix\n")
    );

    // Rerun keeps the first prior value, then restore brings it back.
    let (_, ok_b2, _) = sh::run_grok_ps1_irm(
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
    assert!(ok_b2);
    sh::assert_user_env(&env_dir2, env_name, "bare_instructions");

    let (out_b3, _, sess_b3) = sh::run_grok_ps1_irm(
        rig.state.clone(),
        work2.path(),
        &[&stub_native],
        &gh2,
        &env_dir2,
        "/__groksetup.ps1?action=restore",
        None,
        "y\n",
    )
    .await;
    sh::assert_user_env(&env_dir2, env_name, "no_user_tool_prefix");
    assert_eq!(sess_b3.as_deref(), Some("no_user_tool_prefix"));
    assert!(
        out_b3.contains("restored to its pre-install value 'no_user_tool_prefix'"),
        "{out_b3}"
    );

    // 3) A value the user changes after installation is left alone by restore.
    sh::seed_user_env(&env_dir2, env_name, "just_command");
    // Reinstall fresh backup dir first so restore has a marker.
    let _ = sh::run_grok_ps1_irm(
        rig.state.clone(),
        work2.path(),
        &[&stub_native],
        &gh2,
        &env_dir2,
        &format!("/__groksetup.ps1?{base_q}"),
        None,
        "",
    )
    .await;
    sh::seed_user_env(&env_dir2, env_name, "just_command");
    let (out_c, _, _) = sh::run_grok_ps1_irm(
        rig.state.clone(),
        work2.path(),
        &[&stub_native],
        &gh2,
        &env_dir2,
        "/__groksetup.ps1?action=restore",
        None,
        "y\n",
    )
    .await;
    sh::assert_user_env(&env_dir2, env_name, "just_command");
    assert!(
        out_c.contains("changed since installation; left in place"),
        "{out_c}"
    );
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
