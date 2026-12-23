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
    assert!(
        !helpers::read_text(&rc2).contains(block_open),
        "must not append proxy block when XAI_API_KEY already exported"
    );
    assert!(
        out2.contains("already exported by"),
        "install must report existing XAI_API_KEY:\n{out2}"
    );
    assert_eq!(
        helpers::read_text(&rc2),
        "export XAI_API_KEY='sk-real'\n",
        "user's existing key line must stay intact"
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
