use std::ffi::OsString;
use std::time::{Duration, Instant};

use bytes::Bytes;
use p429_testkit::*;
use tokio::time::timeout;

#[test]
fn msys_sh_and_bash_exist_and_avoid_wsl() {
    let sh = find_msys_sh()
        .expect("POSIX shell (MSYS sh.exe on Windows, native sh/bash elsewhere) must be found");
    let sh_lower = sh.to_string_lossy().to_lowercase();
    assert!(
        !sh_lower.contains("system32"),
        "sh must not be WSL launcher: {sh:?}"
    );

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let out = rt.block_on(async {
        run_command_timeout(
            sh.as_os_str(),
            &[
                OsString::from("-c"),
                OsString::from("uname -s; command -v sed; echo zero=$0"),
            ],
            &script_child_env(None, &[], &[]),
            None,
            b"",
            Duration::from_secs(15),
        )
        .await
        .unwrap()
    });
    assert!(
        out.status.success(),
        "sh failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    if cfg!(windows) {
        assert!(
            stdout.contains("MSYS") || stdout.contains("MINGW"),
            "unexpected uname: {stdout}"
        );
        assert!(
            stdout.contains("/usr/bin/sed"),
            "sed must resolve inside MSYS PATH: {stdout}"
        );
    } else {
        assert!(
            stdout.contains("Linux") || stdout.contains("Darwin"),
            "unexpected uname: {stdout}"
        );
        assert!(!stdout.trim().is_empty());
    }

    let bash = find_msys_bash().expect("POSIX shell for bash stubs must exist");
    if cfg!(windows) {
        assert_eq!(bash.file_name().unwrap(), "sh.exe");
    }
    let tmp = tempfile::tempdir().unwrap();
    let sh_file = tmp.path().join("probe.sh");
    std::fs::write(
        &sh_file,
        b"#!/usr/bin/env bash\ntest -n \"$BASH_VERSION\" && uname -s && command -v sed && command -v bash || true\ncat <<EOF\nheredoc ok\nEOF\n",
    )
    .unwrap();
    let out2 = rt.block_on(async {
        run_command_timeout(
            bash.as_os_str(),
            &[OsString::from(msys_path(&sh_file))],
            &script_child_env(None, &[], &[("SHELL", "/bin/bash")]),
            None,
            b"",
            Duration::from_secs(15),
        )
        .await
        .unwrap()
    });
    assert!(
        out2.status.success(),
        "bash script failed: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let s2 = String::from_utf8_lossy(&out2.stdout);
    if cfg!(windows) {
        assert!(
            s2.contains("MSYS") || s2.contains("MINGW"),
            "uname missing in: {s2}"
        );
        assert!(s2.contains("/usr/bin/sed"), "sed must resolve: {s2}");
    }
    assert!(s2.contains("heredoc ok"), "heredoc must work: {s2}");
}

#[test]
fn powershell_node_and_toml_python_are_available() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    // PowerShell exists only on Windows; the .ps1 lifecycle tests skip themselves elsewhere (like Go).
    if let Some(ps) = powershell_exe() {
        let out = rt
            .block_on(run_command_timeout(
                ps.as_os_str(),
                &[
                    "-NoProfile".into(),
                    "-Command".into(),
                    "Write-Output (6*7)".into(),
                ],
                &child_env_base(&[]),
                None,
                b"",
                Duration::from_secs(20),
            ))
            .unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
    } else {
        assert!(!cfg!(windows), "powershell.exe must be present on Windows");
    }

    let node = node_exe().expect("node present on this host");
    let out_node = rt
        .block_on(run_command_timeout(
            node.as_os_str(),
            &[OsString::from("--version")],
            &child_env_base(&[]),
            None,
            b"",
            Duration::from_secs(10),
        ))
        .unwrap();
    assert!(out_node.status.success());
    assert!(String::from_utf8_lossy(&out_node.stdout)
        .trim()
        .starts_with('v'));

    let argv = toml_python_argv().expect("python with tomllib present");
    let tmp = tempfile::tempdir().unwrap();
    let tpath = tmp.path().join("ok.toml");
    std::fs::write(&tpath, b"[a]\nx = 1\n").unwrap();
    let mut args: Vec<OsString> = argv[1..].to_vec();
    args.push(tpath.into_os_string());
    let out_t = rt
        .block_on(run_command_timeout(
            &argv[0],
            &args,
            &child_env_base(&[]),
            None,
            b"",
            Duration::from_secs(15),
        ))
        .unwrap();
    assert!(
        out_t.status.success(),
        "tomllib rejected valid toml: {:?}",
        out_t.stderr
    );
}

#[test]
fn run_command_timeout_kills_slow_child_and_reads_large_output() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let sh = find_msys_sh().unwrap();
    let t0 = Instant::now();
    let res = rt.block_on(run_command_timeout(
        sh.as_os_str(),
        &[OsString::from("-c"), OsString::from("while :; do :; done")],
        &script_child_env(None, &[], &[]),
        None,
        b"",
        Duration::from_millis(400),
    ));
    assert_eq!(res.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    assert!(t0.elapsed() < Duration::from_secs(3));

    let big = rt
        .block_on(run_command_timeout(
            sh.as_os_str(),
            &[
                OsString::from("-c"),
                OsString::from(
                    "i=0; while [ $i -lt 5000 ]; do echo 0123456789abcdef; i=$((i+1)); done",
                ),
            ],
            &script_child_env(None, &[], &[]),
            None,
            b"",
            Duration::from_secs(10),
        ))
        .unwrap();
    assert!(big.status.success());
    assert_eq!(big.stdout.len(), 5000 * 17);
}

#[tokio::test]
async fn mock_upstream_static_scripted_and_hit_tracking() {
    let m = MockUpstream::scripted(vec![
        MockReply::json(429, "{\"err\":\"429\"}"),
        MockReply::json(200, "{\"ok\":1}"),
    ])
    .await;
    let client = reqwest::Client::new();
    let r1 = client
        .post(format!("{}/v1/messages?x=1", m.base_url()))
        .body("{\"a\":1}")
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), 429);
    let r2 = client
        .post(format!("{}/v1/messages", m.base_url()))
        .body("{\"a\":2}")
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), 200);
    assert_eq!(r2.text().await.unwrap(), "{\"ok\":1}");
    let r3 = client
        .get(format!("{}/v1/messages", m.base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(r3.status(), 200, "repeat_last=true repeats final step");

    assert_eq!(m.hit_count(), 3);
    assert_eq!(m.requests.lock()[0].path, "/v1/messages");
    assert_eq!(m.requests.lock()[0].query.as_deref(), Some("x=1"));
    assert_eq!(m.requests.lock()[0].method, "POST");
    assert_eq!(m.bodies()[0], b"{\"a\":1}");
}

#[tokio::test]
async fn mock_upstream_close_early_and_hang_headers() {
    let m = MockUpstream::start(|req| {
        if req.path == "/hang" {
            MockReply::HangHeaders {
                until: Duration::from_millis(700),
            }
        } else {
            MockReply::CloseEarly {
                status: 200,
                headers: vec![("Content-Type".into(), "text/event-stream".into())],
                chunks: vec![(
                    Bytes::from_static(b"event: message_start\n\n"),
                    Duration::from_millis(30),
                )],
            }
        }
    })
    .await;
    let client = reqwest::Client::new();

    let t0 = Instant::now();
    let hung = timeout(
        Duration::from_millis(250),
        client.get(format!("{}/hang", m.base_url())).send(),
    )
    .await;
    assert!(
        hung.is_err(),
        "HangHeaders must delay response headers beyond 250ms"
    );
    assert!(t0.elapsed() >= Duration::from_millis(200));

    let t1 = Instant::now();
    let ok = client
        .get(format!("{}/hang", m.base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), 200);
    assert!(
        t1.elapsed() >= Duration::from_millis(600),
        "headers arrived too early: {:?}",
        t1.elapsed()
    );

    let r = client
        .get(format!("{}/trunc", m.base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let body_res = r.bytes().await;
    assert!(
        body_res.is_err(),
        "CloseEarly body read must fail mid-stream, got {body_res:?}"
    );
}

#[test]
fn temp_config_dir_isolates_files() {
    let t1 = TempConfigDir::new("{\"a\":1}");
    let t2 = TempConfigDir::new("{\"b\":2}");
    assert_ne!(t1.path(), t2.path());
    assert_eq!(
        t1.config_path.parent().unwrap(),
        t1.active_config.parent().unwrap()
    );
    assert_eq!(
        t1.program_settings.file_name().unwrap(),
        "program-settings.txt"
    );
    assert_eq!(t1.active_config.file_name().unwrap(), "active-config.txt");
    assert_eq!(
        std::fs::read_to_string(&t1.config_path).unwrap(),
        "{\"a\":1}"
    );
    t1.write_config("{\"a\":3}");
    assert_eq!(
        std::fs::read_to_string(&t1.config_path).unwrap(),
        "{\"a\":3}"
    );
    let named = t1.write_named("alt.json", "{\"c\":4}");
    assert!(named.exists());
    assert!(!t2.dir.path().join("alt.json").exists());
}

#[tokio::test]
async fn local_remote_req_and_oneshot_body_work() {
    let app = axum::Router::new().fallback(|req: axum::extract::Request| async move {
        let ext_ip = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|c| c.0.to_string())
            .unwrap_or_default();
        format!(
            "{} {} {}",
            req.uri(),
            ext_ip,
            req.headers()
                .get("x-k")
                .map(|v| v.to_str().unwrap_or(""))
                .unwrap_or("")
        )
    });
    let mut r = local_req("POST", "/v1/messages?m=1", "body");
    r.headers_mut().insert("x-k", "v1".parse().unwrap());
    let (st, _h, b) = oneshot_body(app.clone(), r).await;
    assert_eq!(st, 200);
    assert_eq!(
        String::from_utf8(b).unwrap(),
        "/v1/messages?m=1 127.0.0.1:12345 v1"
    );

    let r2 = remote_req("GET", "/x", "10.0.0.9:777", "");
    let (_s2, _h2, b2) = oneshot_body(app, r2).await;
    assert_eq!(String::from_utf8(b2).unwrap(), "/x 10.0.0.9:777 ");
}

#[test]
fn sse_helpers_and_child_env_and_js_extract() {
    let raw =
        ": keepalive\r\nevent: message_start\r\ndata: {\"a\":\r\ndata: 1}\r\n\r\ndata: only\n\n";
    let ev = parse_sse_events(raw);
    assert_eq!(ev.len(), 2);
    assert_eq!(ev[0].0, "message_start");
    assert_eq!(ev[0].1, "{\"a\":\n1}");
    assert_eq!(ev[1].0, "message");

    assert_eq!(sse_event("ping", "{}"), "event: ping\ndata: {}\n\n");
    for s in [
        test_sse_all_blocks(),
        chat_test_sse(),
        test_sse_empty_search_triplet(),
        test_sse_streamed_query_search(),
    ] {
        let evs = parse_sse_events(&s);
        assert!(evs.len() >= 5);
        assert_eq!(evs[0].0, "message_start");
        assert_eq!(evs.last().unwrap().0, "message_stop");
    }

    let env = child_env_base(&[("PATH", "C:\\custom"), ("path", "C:\\custom2")]);
    let path_matches: Vec<_> = env
        .iter()
        .filter(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case("path"))
        .collect();
    if cfg!(windows) {
        assert_eq!(path_matches.len(), 1);
        assert_eq!(path_matches[0].1.to_string_lossy(), "C:\\custom2");
    } else {
        assert_eq!(path_matches.len(), 2);
        let by_key: std::collections::BTreeMap<String, String> = env
            .iter()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            })
            .collect();
        assert_eq!(by_key.get("PATH").map(String::as_str), Some("C:\\custom"));
        assert_eq!(by_key.get("path").map(String::as_str), Some("C:\\custom2"));
    }

    assert_eq!(
        msys_path(std::path::Path::new("D:\\foo\\bar")),
        if cfg!(windows) {
            "/d/foo/bar"
        } else {
            "D:/foo/bar"
        }
    );

    let js = "function foo(a) { // }\n if (a) { return \"}\"; } /* } */ return `{x: 1}`; }\nfunction bar() {}";
    let f = extract_js_func(js, "foo").unwrap();
    assert!(f.starts_with("function foo(a)"));
    assert!(f.contains("return `{x: 1}`; }"));
    assert!(extract_js_func(js, "missing").is_none());
}

#[tokio::test]
async fn read_chunk_timeout_returns_chunk_and_times_out() {
    let mut s: p429_pipeline::ByteStream = Box::pin(futures::stream::once(async {
        Ok(Bytes::from_static(b"abc"))
    }));
    let got = read_chunk_timeout(&mut s, Duration::from_millis(500))
        .await
        .unwrap();
    assert_eq!(got, Some(Bytes::from_static(b"abc")));

    let mut slow: p429_pipeline::ByteStream = Box::pin(futures::stream::once(async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        Ok(Bytes::from_static(b"late"))
    }));
    assert!(read_chunk_timeout(&mut slow, Duration::from_millis(100))
        .await
        .is_err());
}

#[test]
fn golden_jsonl_and_b64_helpers_work() {
    let rows = read_golden_jsonl("jsonutil__locate_top_fields");
    assert!(!rows.is_empty());
    assert!(rows[0].is_object());
    assert_eq!(b64_encode(b"hello\x00world"), "aGVsbG8Ad29ybGQ=");
    let raw = b64_decode(&b64_encode(&[0u8, 1, 2, 255, 128]));
    assert_eq!(raw, vec![0u8, 1, 2, 255, 128]);
    assert!(golden_file_path("nonexistent_suite")
        .to_string_lossy()
        .contains("nonexistent_suite.jsonl"));
}

#[tokio::test]
async fn call_next_and_proxy_call_helpers_work() {
    let next: p429_pipeline::NextHandler =
        std::sync::Arc::new(|req: p429_pipeline::ProxyRequest| {
            Box::pin(async move {
                let body = format!("{} {}", req.method, req.path());
                Ok(p429_pipeline::ProxyResponse::from_bytes(
                    202,
                    "text/plain",
                    body,
                ))
            })
        });
    let (st, h, b) = proxy_call_bytes(
        &next,
        "POST",
        "/v1/responses?x=1",
        &[("x-test", "1")],
        b"{}".to_vec(),
        1024,
    )
    .await;
    assert_eq!(st, 202);
    assert_eq!(h.get("content-type").unwrap(), "text/plain");
    assert_eq!(String::from_utf8(b).unwrap(), "POST /v1/responses");
}
