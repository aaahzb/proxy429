use crate::support::*;

// SSE fixtures: a complete stream ending in message_stop, and a partial stream with no terminal event.
const DRAIN_SSE_FULL: &str = concat!(
    "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
    "data: {\"type\":\"message_stop\"}\n\n",
);

const DRAIN_SSE_PARTIAL: &str = concat!(
    "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
);

async fn last_finished_status(rig: &ProxyRig, base_n: usize) -> u16 {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let rows = rig.app.recorder.finished.snapshot();
        if rows.len() > base_n {
            return rows.last().unwrap().status;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("流未在 3s 内归档");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn read_until_marker(resp: &mut reqwest::Response, marker: &str) {
    let mut seen: Vec<u8> = Vec::new();
    loop {
        let chunk = tokio::time::timeout(Duration::from_secs(3), resp.chunk())
            .await
            .unwrap_or_else(|_| panic!("timeout waiting for {marker}"))
            .unwrap_or_else(|e| panic!("stream error before {marker}: {e}"));
        match chunk {
            Some(b) => {
                seen.extend_from_slice(&b);
                if String::from_utf8_lossy(&seen).contains(marker) {
                    return;
                }
            }
            None => panic!("流在见到 {marker} 前结束"),
        }
    }
}

// TestPostDeliveryDisconnectDrainsUpstream pins the Codex quirk fix: the client closes the connection right
// after the terminal event (message_stop). Delivery is complete, so the cancel must NOT propagate upstream —
// the proxy keeps draining the upstream body to EOF and the provider observes a clean completion (no 499).
#[tokio::test]
async fn test_post_delivery_disconnect_drains_upstream() {
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let sc = saw_cancel.clone();
    let upstream = spawn_custom_upstream(move |req: MockReq| {
        let sc = sc.clone();
        let cancel = req.cancel.clone();
        async move {
            tokio::spawn(async move {
                tokio::select! {
                    _ = cancel.cancelled() => { sc.store(true, Ordering::SeqCst); }
                    _ = tokio::time::sleep(Duration::from_millis(650)) => {}
                }
            });
            // First chunk: the complete SSE stream (message_stop). Second chunk 600ms later models Go's
            // post-flush `<-time.After(600 * time.Millisecond)` window before the handler returns EOF.
            MockResp {
                status: 200,
                headers: vec![("Content-Type".into(), "text/event-stream".into())],
                body: Vec::new(),
                chunks: vec![
                    (DRAIN_SSE_FULL.as_bytes().to_vec(), Duration::ZERO),
                    (b": end\n\n".to_vec(), Duration::from_millis(600)),
                ],
                close_early: false,
            }
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        ..Default::default()
    });
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);
    let base_n = rig.app.recorder.finished.snapshot().len();
    let srv = serve_handler(&rig.app).await;

    let mut resp = http_send(
        "POST",
        &srv.endpoint("/v1/messages"),
        &[
            ("Content-Type", "application/json"),
            ("Connection", "close"),
        ],
        br#"{"model":"m","max_tokens":100,"stream":true,"messages":[]}"#,
    )
    .await;
    read_until_marker(&mut resp, "message_stop").await;
    // writeAndCount writes downstream before the parse marks delivered; let the parse land before disconnecting.
    tokio::time::sleep(Duration::from_millis(80)).await;
    drop(resp);

    let st = last_finished_status(&rig, base_n).await;
    assert_eq!(st, 200, "已完成投递后下游才断开 status={st}, want 200");
    assert!(
        !saw_cancel.load(Ordering::SeqCst),
        "上游观察到了完成投递后的断连（取消不应再传导，代理应读到 EOF 收尾）"
    );
}

// TestMidStreamDisconnectPropagates499 is the control: the client disconnects before any terminal event.
// The cancel MUST propagate upstream (the provider legitimately records 499) and the flight records 499.
#[tokio::test]
async fn test_mid_stream_disconnect_propagates_499() {
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let sc = saw_cancel.clone();
    let upstream = spawn_custom_upstream(move |req: MockReq| {
        let sc = sc.clone();
        let cancel = req.cancel.clone();
        async move {
            tokio::spawn(async move {
                tokio::select! {
                    _ = cancel.cancelled() => { sc.store(true, Ordering::SeqCst); }
                    _ = tokio::time::sleep(Duration::from_millis(2000)) => {}
                }
            });
            // Partial stream only (no message_stop); the 2s tail models Go's `<-time.After(2 * time.Second)`.
            MockResp {
                status: 200,
                headers: vec![("Content-Type".into(), "text/event-stream".into())],
                body: Vec::new(),
                chunks: vec![
                    (DRAIN_SSE_PARTIAL.as_bytes().to_vec(), Duration::ZERO),
                    (b": keepalive\n\n".to_vec(), Duration::from_millis(2000)),
                ],
                close_early: false,
            }
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        ..Default::default()
    });
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);
    let base_n = rig.app.recorder.finished.snapshot().len();
    let srv = serve_handler(&rig.app).await;

    let mut resp = http_send(
        "POST",
        &srv.endpoint("/v1/messages"),
        &[
            ("Content-Type", "application/json"),
            ("Connection", "close"),
        ],
        br#"{"model":"m","max_tokens":100,"stream":true,"messages":[]}"#,
    )
    .await;
    read_until_marker(&mut resp, "text_delta").await;
    drop(resp); // Genuine mid-stream disconnect.

    let st = last_finished_status(&rig, base_n).await;
    assert_eq!(st, 499, "中途断开 status={st}, want 499");
    let cancelled = wait_until(Duration::from_secs(1), || {
        let sc = saw_cancel.clone();
        async move { sc.load(Ordering::SeqCst) }
    })
    .await;
    assert!(cancelled, "上游未观察到中途断连（投递完成前取消必须传导）");
}
