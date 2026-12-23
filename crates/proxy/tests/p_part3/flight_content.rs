use crate::support::*;

// Ported from Go internal/proxy/flight_content_test.go.

/// `TestAppendContentAlignsToEventBoundary` (flight_content_test.go:18-47).
#[test]
fn test_append_content_aligns_to_event_boundary() {
    let f = Flight::new(0, SystemTime::now());
    let event = b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n";
    for _ in 0..3000 {
        f.append_content(event);
    }
    let snap = f.snapshot_content();
    let cap = p429_recorder::FLIGHT_CONTENT_CAP;
    assert!(
        snap.len() <= cap,
        "content 长度 {} 超过 cap {}",
        snap.len(),
        cap
    );

    let first = String::from_utf8_lossy(&snap[..snap.len().min(60)]).into_owned();
    assert!(
        first.starts_with("event:") || first.starts_with("data:"),
        "截断后开头不是完整 SSE 行: {first:?}"
    );
    assert!(
        !(first.starts_with("ext") || first.starts_with("\"}")),
        "截断后开头是半截 JSON: {first:?}"
    );
}

/// Go `serveFlightReq` helper (flight_content_test.go:49-64): GET `/__flightreq?id=<id>` from localhost.
async fn serve_flight_req(rig: &ProxyRig, id: u64) -> (u16, Vec<u8>) {
    let resp = call_logview_router(
        &rig.app,
        "GET",
        &format!("/__flightreq?id={id}"),
        &[],
        "",
        "127.0.0.1:43210",
    )
    .await;
    (resp.status, resp.body)
}

/// `TestFlightReqHandler` (flight_content_test.go:67-104).
#[tokio::test]
async fn test_flight_req_handler() {
    let rig = ProxyRig::new();
    let want = r#"{"model":"x","messages":[{"role":"user","content":"你好"}]}"#;
    let in_flight = rig.app.recorder.new_flight();
    in_flight.set_req_body(want.as_bytes());
    rig.app.recorder.flights.register(in_flight.clone());

    let (code, body) = serve_flight_req(&rig, in_flight.id).await;
    assert_eq!(
        code,
        200,
        "在途流请求体 code={}, want 200（body={:?}）",
        code,
        String::from_utf8_lossy(&body)
    );
    assert_eq!(
        String::from_utf8_lossy(&body),
        want,
        "在途流请求体={:?}, want {:?}",
        String::from_utf8_lossy(&body),
        want
    );

    rig.app.recorder.add_finished(&in_flight);
    rig.app.recorder.flights.unregister(in_flight.id);
    let (code, body) = serve_flight_req(&rig, in_flight.id).await;
    assert_eq!(
        code,
        200,
        "完成流请求体 code={}, want 200（body={:?}）",
        code,
        String::from_utf8_lossy(&body)
    );
    assert_eq!(
        String::from_utf8_lossy(&body),
        want,
        "完成流请求体={:?}, want {:?}",
        String::from_utf8_lossy(&body),
        want
    );

    let unknown_id = rig.app.recorder.flights.next_id();
    let (code, _) = serve_flight_req(&rig, unknown_id).await;
    assert_eq!(code, 404, "未知 id code={}, want 404", code);
}

/// `TestSetReqBodyTruncation` (flight_content_test.go:105-119).
#[test]
fn test_set_req_body_truncation() {
    let f = Flight::new(0, SystemTime::now());
    f.set_full_store(false);
    let cap = p429_recorder::FLIGHT_CONTENT_CAP;
    let big = vec![b'a'; cap + 100];
    f.set_req_body(&big);
    let snap = f.snapshot_req_body();
    assert_eq!(snap.len(), cap, "截断后长度={}, want {}", snap.len(), cap);
    assert!(
        snap.as_slice() == &big[..cap],
        "截断内容应为原文前 {} 字节",
        cap
    );
}

/// Go `serveFlightFull` helper (flight_content_test.go:121-136): GET `/__flight?id=<id>&full=1` from localhost.
async fn serve_flight_full(rig: &ProxyRig, id: u64) -> (u16, Vec<u8>) {
    let resp = call_logview_router(
        &rig.app,
        "GET",
        &format!("/__flight?id={id}&full=1"),
        &[],
        "",
        "127.0.0.1:43210",
    )
    .await;
    (resp.status, resp.body)
}

/// `TestFullStoreAlwaysOn` (flight_content_test.go:140-174).
#[tokio::test]
async fn test_full_store_always_on() {
    let rig = ProxyRig::new();
    assert!(
        rig.app.recorder.full_store.load(Ordering::SeqCst),
        "储存完整结构体应默认开启（开关已移除，不再提供关闭途径）"
    );

    let f = rig.app.recorder.new_flight();
    let cap = p429_recorder::FLIGHT_CONTENT_CAP;
    let big = vec![b'b'; cap + 10];
    f.set_req_body(&big);
    f.append_content(b"event: message_start\ndata: {}\n\n");
    f.append_content(b"event: content_block_delta\ndata: {}\n\n");
    rig.app.recorder.flights.register(f.clone());

    let got = f.snapshot_req_body().len();
    assert_eq!(
        got,
        big.len(),
        "reqBody 长度={}, want 不截断 {}",
        got,
        big.len()
    );
    assert!(!f.req_trunc(), "reqTrunc 应为 false（未截断）");
    assert!(
        f.has_full_content(),
        "hasFullContent 应为 true（appendContent 记了完整副本）"
    );

    let (code, dl) = serve_flight_full(&rig, f.id).await;
    assert_eq!(
        code,
        200,
        "full=1 code={}, want 200（body={:?}）",
        code,
        String::from_utf8_lossy(&dl)
    );
    let want = "event: message_start\ndata: {}\n\nevent: content_block_delta\ndata: {}\n\n";
    assert_eq!(
        String::from_utf8_lossy(&dl),
        want,
        "full=1 下载内容={:?}, want {:?}",
        String::from_utf8_lossy(&dl),
        want
    );
}

/// `TestSetStageColorDuration` (flight_content_test.go:175-213).
#[tokio::test]
async fn test_set_stage_color_duration() {
    let f = Flight::new(0, SystemTime::now());
    let start_ns = f
        .start
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("start after epoch")
        .as_nanos() as i64;
    f.stage_start
        .store(start_ns - 100_000_000, Ordering::SeqCst);

    // White→yellow (routing): color changed, timer resets.
    f.set_stage(STAGE_ROUTE);
    let ms = f.stage_ms();
    assert!(
        ms <= 50,
        "白→黄后 stageMs={}, want ≈0（灯色变化应重置计时）",
        ms
    );

    // Yellow→yellow (routing→attempt): same-color advance, timer not reset.
    tokio::time::sleep(Duration::from_millis(30)).await;
    let before = f.stage_ms();
    f.set_stage(STAGE_ATTEMPT);
    let after = f.stage_ms();
    assert!(
        after >= before,
        "路由→尝试同色推进不应重置：黄灯 {}ms → {}ms",
        before,
        after
    );

    // Retry re-entering attempt (repeated setStage on the same stage): still not reset.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let before = f.stage_ms();
    f.set_stage(STAGE_ATTEMPT);
    let after = f.stage_ms();
    assert!(
        after >= before,
        "重试同色不应重置：黄灯 {}ms → {}ms",
        before,
        after
    );

    // Yellow→green (response received, forwarding): color changed, timer resets.
    f.set_stage(STAGE_FORWARD);
    let ms = f.stage_ms();
    assert!(
        ms <= 50,
        "黄→绿后 stageMs={}, want ≈0（灯色变化应重置计时）",
        ms
    );
}

/// `TestFullStoreMidStreamToggleNotFull` (flight_content_test.go:214-276).
#[tokio::test]
async fn test_full_store_mid_stream_toggle_not_full() {
    let rig = ProxyRig::new();

    // Mid-stream flag-on: the head flowed with the flag off → no full copy on either side.
    let f = rig.app.recorder.new_flight();
    f.set_full_store(false);
    f.append_content(b"event: message_start\ndata: {}\n\n");
    f.append_content_down(b"event: message_start\ndata: {}\n\n");
    f.set_full_store(true);
    f.append_content(b"event: content_block_delta\ndata: {}\n\n");
    f.append_content_down(b"event: content_block_delta\ndata: {}\n\n");
    assert!(
        !f.has_full_content(),
        "中途开启后 hasFullContent 应为 false（缺头的半截副本不能算完整输出）"
    );
    assert!(
        !f.has_full_content_down(),
        "中途开启后 hasFullContentDown 应为 false（缺头的半截副本不能算完整输出）"
    );
    assert!(
        f.snapshot_full_content_opt().is_none(),
        "中途开启后 snapshotFullContent 应为 nil, got {} 字节",
        f.snapshot_full_content().len()
    );
    assert!(
        f.snapshot_full_content_down_opt().is_none(),
        "中途开启后 snapshotFullContentDown 应为 nil, got {} 字节",
        f.snapshot_full_content_down().len()
    );
    assert!(
        f.snapshot_content()
            .windows(b"message_start".len())
            .any(|w| w == b"message_start"),
        "截断副本应仍含头部 message_start: {:?}",
        String::from_utf8_lossy(&f.snapshot_content())
    );
    assert!(
        f.snapshot_content_down()
            .windows(b"message_start".len())
            .any(|w| w == b"message_start"),
        "下游侧截断副本应仍含头部 message_start: {:?}",
        String::from_utf8_lossy(&f.snapshot_content_down())
    );

    rig.app.recorder.flights.register(f.clone());
    let (code, dl) = serve_flight_full(&rig, f.id).await;
    assert_eq!(
        code,
        404,
        "中途开启流的 full=1 应为 404, got {}（body={:?}）",
        code,
        String::from_utf8_lossy(&dl)
    );
    rig.app.recorder.flights.unregister(f.id);

    // Off-and-on flapping leaves a gap mid-copy → likewise not a full copy.
    let g = rig.app.recorder.new_flight();
    g.append_content(b"event: message_start\ndata: {}\n\n");
    g.set_full_store(false);
    g.append_content(b"event: content_block_delta\ndata: {}\n\n");
    g.set_full_store(true);
    g.append_content(b"event: message_stop\ndata: {}\n\n");
    assert!(
        !g.has_full_content(),
        "关-开拨动留下缺口后 hasFullContent 应为 false（有缺口的副本不能算完整输出）"
    );

    // Control: the flag on before the stream's first byte still records a complete full copy.
    let h = rig.app.recorder.new_flight();
    h.append_content(b"event: message_start\ndata: {}\n\n");
    h.append_content(b"event: message_stop\ndata: {}\n\n");
    assert!(
        h.has_full_content(),
        "开关先于流开启时 hasFullContent 应为 true（正常路径不受标志位影响）"
    );
}
