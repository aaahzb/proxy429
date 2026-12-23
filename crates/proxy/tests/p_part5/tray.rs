use crate::support::*;

/// Direct call into the three config-file logview handlers Go `tray_test.go` exercises with a local RemoteAddr.
async fn call_logview_handler(rig: &ProxyRig, path: &str, body: &str) -> RespOut {
    let req = make_req_remote("POST", path, &[], body.as_bytes().to_vec(), "127.0.0.1:1");
    let resp = match path {
        "/__config" => p429_logview::config_post_handler(&rig.app.logview, req).await,
        "/__delconfig" => p429_logview::del_config_handler(&rig.app.logview, req).await,
        "/__renameconfig" => p429_logview::rename_config_handler(&rig.app.logview, req).await,
        other => panic!("unexpected logview path {other}"),
    };
    RespOut::from(collect_proxy_response(resp).await)
}

/// TestTrayState verifies the three-state priority: active>0 green (2) > waiting>0 yellow (1) > grey (0).
/// With parallel requests the higher priority wins, so setting both should return green.
#[test]
fn test_tray_state() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let stats = &rig.app.recorder.stats;
    let s = tray_state(stats);
    assert_eq!(s, 0, "空闲 want 0, got {s}");
    stats.add_waiting(1);
    let s = tray_state(stats);
    assert_eq!(s, 1, "waiting want 1, got {s}");
    // active beats waiting: with both set, green wins.
    stats.add_active(1);
    let s = tray_state(stats);
    assert_eq!(s, 2, "active+waiting want 2, got {s}");
}

/// TestTrayKickOnStatsChange verifies the status light is woken the instant the stream counters change instead of
/// waiting for the 200ms tick: AddWaiting/AddActive notify StatsChanged (the tray's kick), the kick coalesces
/// bursts (buffered 1) and never blocks even while one is still pending.
#[tokio::test]
async fn test_tray_kick_on_stats_change() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    // Drain any leftover kick from another test.
    rig.clear_tray_kick_channel().await;
    let stats = &rig.app.recorder.stats;

    stats.add_waiting(1);
    assert!(
        rig.app.tray.try_recv_kick().await.is_some(),
        "Waiting++ 应立即唤醒托盘"
    );
    let s = tray_state(stats);
    assert_eq!(s, 1, "waiting 时状态应为 1（黄），实际 {s}");

    stats.add_waiting(-1);
    assert!(
        rig.app.tray.try_recv_kick().await.is_some(),
        "Waiting-- 应立即唤醒托盘"
    );

    stats.add_active(1);
    assert!(
        rig.app.tray.try_recv_kick().await.is_some(),
        "Active++ 应立即唤醒托盘"
    );

    // Burst coalescing: while a kick is still pending, further changes must not block.
    stats.add_active(1);
    stats.add_active(-1);
    stats.add_active(-1);
    assert!(
        rig.app.tray.try_recv_kick().await.is_some(),
        "合并后的唤醒应仍在通道里"
    );
    // After draining, two rapid changes coalesce into a single pending wake-up.
    stats.add_waiting(1);
    stats.add_waiting(-1);
    assert!(
        rig.app.tray.try_recv_kick().await.is_some(),
        "缓冲 1 应保留一次唤醒"
    );
    assert!(
        rig.app.tray.try_recv_kick().await.is_none(),
        "缓冲 1 应把两次变化合并成一次唤醒"
    );
}

/// TestTrayTip verifies the multi-line tooltip: idle / single state / both states coexisting, plus the
/// config-problem lines (removed keys, or a config that failed to load) prepended before the activity lines.
#[test]
fn test_tray_tip() {
    let rig = ProxyRig::builder().ui_lang("zh").build();
    let cases: &[(i64, i64, &str, &str)] = &[
        (0, 0, "", "Proxy429\nidle"),
        (2, 0, "", "Proxy429\nactive 2"),
        (0, 3, "", "Proxy429\nwaiting 3"),
        (2, 3, "", "Proxy429\nactive 2\nwaiting 3"),
        (
            0,
            0,
            "warn",
            "Proxy429\n⚠ 配置含已删除的键，详见控制台文档\nidle",
        ),
        (
            2,
            0,
            "warn",
            "Proxy429\n⚠ 配置含已删除的键，详见控制台文档\nactive 2",
        ),
        (
            1,
            3,
            "warn",
            "Proxy429\n⚠ 配置含已删除的键，详见控制台文档\nactive 1\nwaiting 3",
        ),
        (
            0,
            0,
            "error",
            "Proxy429\n⚠ 配置加载失败，未转发任何请求；打开控制台修复\nidle",
        ),
    ];
    for &(active, waiting, problem, want) in cases {
        let got = tray_tip(&rig.app.platform, active, waiting, problem);
        assert_eq!(
            got, want,
            "trayTip({active},{waiting},{problem:?})={got:?} want {want:?}"
        );
    }
}

/// TestSwitchConfigNotifiesTray verifies switchConfig posts a submenu-rebuild notification to the tray on success —
/// web-side config switches/creates don't go through the tray-click path, so tray checkmarks refresh via this
/// notification; failed switches don't post.
#[tokio::test]
async fn test_switch_config_notifies_tray() {
    let rig = ProxyRig::new();
    let a = rig
        .temp
        .write_named("a.json", r#"{"upstream":"http://127.0.0.1:1"}"#);
    let b = rig
        .temp
        .write_named("b.json", r#"{"upstream":"http://127.0.0.1:1"}"#);
    let _ = a;
    // Drain the notification channel first, excluding backlog left by other tests via switchConfig
    rig.clear_tray_cfg_channel().await;

    if let Err(e) = switch_config(&rig.app, &b) {
        panic!("switchConfig: {e}");
    }
    assert!(
        rig.app.tray.try_recv_cfg().await.is_some(),
        "switchConfig 成功后应投递托盘重建通知"
    );
    let cur = rig.app.config.current_config_path();
    let base = cur
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    assert_eq!(base, "b.json", "currentConfigPath={:?}, want b.json", cur);

    // A failed switch (file doesn't exist) posts no notification; checkmarks stay put
    assert!(
        switch_config(&rig.app, rig.temp.path().join("nope.json")).is_err(),
        "切换到不存在的文件应报错"
    );
    assert!(
        rig.app.tray.try_recv_cfg().await.is_none(),
        "失败切换不应投递托盘重建通知"
    );
}

/// TestDelConfigNotifiesTray verifies web-side config-file deletion also posts a tray-rebuild notification on
/// success — otherwise the deleted entry in the tray's 「切换配置」 submenu would linger until a manual 「刷新列表」;
/// deleting the config currently in use is refused and posts nothing.
#[tokio::test]
async fn test_del_config_notifies_tray() {
    let rig = ProxyRig::new();
    let a = rig
        .temp
        .write_named("a.json", r#"{"upstream":"http://127.0.0.1:1"}"#);
    let b = rig
        .temp
        .write_named("b.json", r#"{"upstream":"http://127.0.0.1:1"}"#);
    rig.app.config.set_current_path(&a);
    // Drain the notification channel first, excluding backlog left by other tests
    rig.clear_tray_cfg_channel().await;

    let resp = call_logview_handler(&rig, "/__delconfig", r#"{"name":"b.json"}"#).await;
    assert_eq!(resp.status, 200, "删除 b.json 应 200，实际 {}", resp.status);
    assert!(!b.exists(), "b.json 应已删除");
    assert!(
        rig.app.tray.try_recv_cfg().await.is_some(),
        "删除配置成功后应投递托盘重建通知"
    );

    // Deleting the config in use is refused; no notification posted
    let resp = call_logview_handler(&rig, "/__delconfig", r#"{"name":"a.json"}"#).await;
    assert_eq!(resp.status, 400, "删除当前配置应 400，实际 {}", resp.status);
    assert!(
        rig.app.tray.try_recv_cfg().await.is_none(),
        "删除被拒绝时不应投递托盘重建通知"
    );
}

/// TestRenameConfigNotifiesTray verifies web-side config-file renaming posts a tray-rebuild notification —
/// the file list changed (when renaming the current config the checkmark follows the new name), not waiting for a
/// manual 「刷新列表」.
#[tokio::test]
async fn test_rename_config_notifies_tray() {
    let rig = ProxyRig::new();
    let a = rig
        .temp
        .write_named("a.json", r#"{"upstream":"http://127.0.0.1:1"}"#);
    rig.app.config.set_current_path(&a);
    // Drain the notification channel first, excluding backlog left by other tests
    rig.clear_tray_cfg_channel().await;

    let resp = call_logview_handler(
        &rig,
        "/__renameconfig",
        r#"{"old":"a.json","new":"b.json"}"#,
    )
    .await;
    assert_eq!(
        resp.status,
        200,
        "重命名应 200，实际 {}: {}",
        resp.status,
        resp.text()
    );
    let cur = rig.app.config.current_config_path();
    let base = cur
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    assert_eq!(
        base, "b.json",
        "重命名当前配置后 currentConfigPath={:?}, want b.json",
        cur
    );
    assert!(
        rig.app.tray.try_recv_cfg().await.is_some(),
        "重命名配置后应投递托盘重建通知"
    );
}

/// TestSaveConfigCreateNotifiesTray verifies the "save will create" path posts a tray-rebuild notification —
/// when the current config file didn't exist before (e.g. deleted externally), saving creates it, changing the file
/// list; an ordinary save of an existing file doesn't change the list and posts nothing.
#[tokio::test]
async fn test_save_config_create_notifies_tray() {
    let rig = ProxyRig::new();
    let p = rig.temp.path().join("c.json");
    rig.app.config.set_current_path(&p);
    // Drain the notification channel first, excluding backlog left by other tests
    rig.clear_tray_cfg_channel().await;

    let resp =
        call_logview_handler(&rig, "/__config", r#"{"upstream":"http://127.0.0.1:1"}"#).await;
    assert_eq!(resp.status, 200, "保存应 200，实际 {}", resp.status);
    assert!(p.exists(), "保存应新建文件");
    assert!(
        rig.app.tray.try_recv_cfg().await.is_some(),
        "保存新建配置文件后应投递托盘重建通知"
    );

    // An ordinary save of an existing file posts nothing
    let resp =
        call_logview_handler(&rig, "/__config", r#"{"upstream":"http://127.0.0.1:1"}"#).await;
    assert_eq!(resp.status, 200, "再次保存应 200，实际 {}", resp.status);
    assert!(
        rig.app.tray.try_recv_cfg().await.is_none(),
        "普通保存（文件已存在）不应投递托盘重建通知"
    );
}

/// TestConfigPostRemovedKeysRejected locks the save-side strictness: removed keys are non-fatal at startup
/// (degraded run), but the web save handler refuses to write them to disk — HTTP 400 with the migration hint (shown
/// inline in #cfgMsg), and the file is never created/touched.
#[tokio::test]
async fn test_config_post_removed_keys_rejected() {
    let rig = ProxyRig::new();
    let p = rig.temp.path().join("c.json");
    rig.app.config.set_current_path(&p);

    let resp = call_logview_handler(
        &rig,
        "/__config",
        r#"{"upstream":"http://127.0.0.1:1","translateNone2Low":true}"#,
    )
    .await;
    assert_eq!(
        resp.status, 400,
        "含已删除键的保存应 400，实际 {}",
        resp.status
    );
    let body = resp.text();
    assert!(
        body.contains(r#"config key "translateNone2Low" was removed"#)
            && body.contains("convertOff2Low"),
        "400 文案应含键名与迁移提示: {body}"
    );
    assert!(!p.exists(), "被拒的配置不应写盘");
}
