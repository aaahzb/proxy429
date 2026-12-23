#![allow(dead_code, unused_imports)]

//! Concurrency and stress coverage beyond the ported Go tests:
//! - parallel streaming traffic while the console endpoints are polled
//! - parallel requests while configs are hot-switched/reloaded and the Responses listener rebinds

mod support;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use support::*;

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("probe free port")
        .local_addr()
        .expect("probe local_addr")
        .port()
}

fn sse_stream_chunks() -> Vec<Vec<u8>> {
    let events = [
        (
            "message_start",
            r#"{"type":"message_start","message":{"id":"msg_stress","type":"message","role":"assistant","model":"m","content":[],"usage":{"input_tokens":10,"output_tokens":1}}}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"chunk-1"}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"chunk-2"}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"chunk-3"}}"#,
        ),
        (
            "content_block_stop",
            r#"{"type":"content_block_stop","index":0}"#,
        ),
        (
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}"#,
        ),
        ("message_stop", r#"{"type":"message_stop"}"#),
    ];
    events
        .iter()
        .map(|(e, d)| format!("event: {e}\ndata: {d}\n\n").into_bytes())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stress_concurrent_streams_with_console_polling() {
    let upstream = spawn_custom_upstream(|_req| async move {
        MockResp::sse_chunks(sse_stream_chunks(), Duration::from_millis(2))
    })
    .await;

    let rig = ProxyRig::builder()
        .config_json(r#"{"max_retries":0}"#)
        .upstream(upstream.base_url())
        .build();
    rig.app.recorder.set_finished_cap(500);
    let srv = serve_main_router(&rig.app).await;
    let url = srv.endpoint("/v1/messages");
    let body = r#"{"model":"m","max_tokens":16,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#;

    const CLIENTS: usize = 24;
    const POLLERS: usize = 4;
    let done = Arc::new(AtomicBool::new(false));
    let mut clients = Vec::new();
    for _ in 0..CLIENTS {
        let url = url.clone();
        clients.push(tokio::spawn(async move {
            let resp = http_post_json(&url, body).await;
            (resp.status, resp.text())
        }));
    }

    let mut pollers = Vec::new();
    for _ in 0..POLLERS {
        let app = rig.app.clone();
        let done = done.clone();
        pollers.push(tokio::spawn(async move {
            let mut polls = 0usize;
            while !done.load(Ordering::SeqCst) && polls < 300 {
                let data =
                    call_logview_router(&app, "GET", "/__logs/data", &[], "", "127.0.0.1:1").await;
                assert_eq!(data.status, 200, "console /__logs/data under load");
                let parsed: serde_json::Value =
                    serde_json::from_slice(&data.body).expect("/__logs/data JSON under load");
                assert!(parsed.is_object());

                let recent =
                    call_logview_router(&app, "GET", "/__recentflights", &[], "", "127.0.0.1:1")
                        .await;
                assert_eq!(recent.status, 200, "console /__recentflights under load");
                let recent_json: serde_json::Value =
                    serde_json::from_slice(&recent.body).expect("/__recentflights JSON under load");
                assert!(recent_json.is_object());

                polls += 1;
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            polls
        }));
    }

    for c in clients {
        let (status, text) = c.await.expect("client task");
        assert_eq!(status, 200, "stream client status: {text}");
        assert!(text.contains("message_stop"), "stream tail missing: {text}");
        assert!(text.contains("chunk-3"));
    }
    done.store(true, Ordering::SeqCst);

    let mut total_polls = 0usize;
    for p in pollers {
        total_polls += p.await.expect("poller task");
    }
    assert!(total_polls > 0, "pollers made no progress");

    let ok = wait_until(Duration::from_secs(10), || async {
        rig.app.recorder.finished.snapshot().len() >= CLIENTS
    })
    .await;
    let finished = rig.app.recorder.finished.snapshot();
    assert!(ok, "finished rows = {}, want {CLIENTS}", finished.len());
    assert_eq!(finished.len(), CLIENTS);
    assert!(
        upstream.hit_count() == CLIENTS,
        "upstream hits = {}",
        upstream.hit_count()
    );
    assert!(rig.app.recorder.stats.snapshot().bytes_down > 0);
}

fn json_upstream_body(from: &'static str) -> String {
    format!(
        r#"{{"id":"msg_{from}","type":"message","role":"assistant","model":"m","content":[{{"type":"text","text":"from-{from}"}}],"stop_reason":"end_turn","usage":{{"input_tokens":3,"output_tokens":2}}}}"#
    )
}

async fn port_accepts(port: u16) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_millis(500),
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await,
        Ok(Ok(_))
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stress_concurrent_reload_switch_and_listener_rebind() {
    let up_a = spawn_sync_upstream(|_| MockResp::json(200, &json_upstream_body("a"))).await;
    let up_b = spawn_sync_upstream(|_| MockResp::json(200, &json_upstream_body("b"))).await;

    let port_a = free_port();
    let port_b = free_port();
    assert_ne!(port_a, port_b);
    let cfg_a = format!(
        r#"{{"upstream":"{}","max_retries":0,"responses_listen":"127.0.0.1:{port_a}"}}"#,
        up_a.base_url()
    );
    let cfg_b = format!(
        r#"{{"upstream":"{}","max_retries":0,"responses_listen":"127.0.0.1:{port_b}"}}"#,
        up_b.base_url()
    );

    let rig = ProxyRig::builder().config_json(&cfg_a).build();
    rig.app.recorder.set_finished_cap(500);
    let path_a = rig.temp.write_named("a.json", &cfg_a);
    let path_b = rig.temp.write_named("b.json", &cfg_b);
    rig.temp.write_config(&cfg_a);
    let srv = serve_main_router(&rig.app).await;
    let url = srv.endpoint("/v1/messages");
    let body = r#"{"model":"m","max_tokens":8,"messages":[{"role":"user","content":"hi"}]}"#;

    const WORKERS: usize = 8;
    const PER_WORKER: usize = 12;
    const SWITCHES: usize = 8;
    let done = Arc::new(AtomicBool::new(false));

    let mut clients = Vec::new();
    for _ in 0..WORKERS {
        let url = url.clone();
        clients.push(tokio::spawn(async move {
            for _ in 0..PER_WORKER {
                let resp = http_post_json(&url, body).await;
                assert_eq!(
                    resp.status,
                    200,
                    "proxy under config churn: {}",
                    resp.text()
                );
                let v = resp.json();
                let text = v["content"][0]["text"].as_str().unwrap_or("");
                assert!(
                    text == "from-a" || text == "from-b",
                    "unexpected body: {}",
                    resp.text()
                );
            }
            PER_WORKER
        }));
    }

    let app_switch = rig.app.clone();
    let pa = path_a.clone();
    let pb = path_b.clone();
    let switcher = tokio::spawn(async move {
        for i in 0..SWITCHES {
            if i % 2 == 0 {
                let _ = p429_proxy::switch_config(&app_switch, &pa);
                tokio::time::sleep(Duration::from_millis(1)).await;
            } else {
                let _ = p429_proxy::switch_config(&app_switch, &pb);
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
    });

    let app_reload = rig.app.clone();
    let reloader = tokio::spawn(async move {
        for _ in 0..SWITCHES {
            let _ = p429_proxy::reload_config(&app_reload);
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });

    let mut pollers = Vec::new();
    for _ in 0..2 {
        let app = rig.app.clone();
        let done = done.clone();
        pollers.push(tokio::spawn(async move {
            let mut polls = 0usize;
            while !done.load(Ordering::SeqCst) && polls < 500 {
                let data =
                    call_logview_router(&app, "GET", "/__logs/data", &[], "", "127.0.0.1:1").await;
                assert_eq!(data.status, 200);
                let _: serde_json::Value =
                    serde_json::from_slice(&data.body).expect("/__logs/data JSON");
                let recent =
                    call_logview_router(&app, "GET", "/__recentflights", &[], "", "127.0.0.1:1")
                        .await;
                assert_eq!(recent.status, 200);
                let _: serde_json::Value =
                    serde_json::from_slice(&recent.body).expect("/__recentflights JSON");
                polls += 1;
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            polls
        }));
    }

    let mut total_clients = 0usize;
    for c in clients {
        total_clients += c.await.expect("client worker");
    }
    done.store(true, Ordering::SeqCst);
    switcher.await.expect("switcher");
    reloader.await.expect("reloader");
    for p in pollers {
        assert!(p.await.expect("poller") > 0);
    }
    assert_eq!(total_clients, WORKERS * PER_WORKER);

    // Settle on config B and verify the Responses listener followed the switches.
    p429_proxy::switch_config(&rig.app, &path_b).expect("settle switch to b.json");
    assert!(rig.app.config.current_config_path().ends_with("b.json"));
    let bound = rig.app.translate.responses_bound_addr();
    assert_eq!(bound.map(|a| a.port()), Some(port_b), "bound={bound:?}");
    let ok = wait_until(Duration::from_secs(5), || async {
        port_accepts(port_b).await
    })
    .await;
    assert!(ok, "responses listener on port {port_b} not accepting");
    let stale = wait_until(Duration::from_secs(5), || async {
        !port_accepts(port_a).await
    })
    .await;
    assert!(
        stale,
        "old responses listener on port {port_a} still accepting"
    );

    let total = WORKERS * PER_WORKER;
    let ok = wait_until(Duration::from_secs(10), || async {
        rig.app.recorder.finished.snapshot().len() >= total
    })
    .await;
    let finished = rig.app.recorder.finished.snapshot();
    assert!(ok, "finished rows = {}, want {total}", finished.len());
    assert_eq!(finished.len(), total);
    assert_eq!(up_a.hit_count() + up_b.hit_count(), total);
    assert!(rig
        .logs()
        .iter()
        .any(|l| l.contains("[switch] switched to b.json")));
}
