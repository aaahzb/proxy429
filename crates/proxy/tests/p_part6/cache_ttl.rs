use crate::support::*;
use p429_proxy::extract_conv_id;
use p429_recorder::test_internals::record_cache_obs_locked;
use p429_recorder::{
    CacheObsEntry, CacheObsKind, CacheObsRow, CACHE_OBS_MAX_KEY_LEN, STAGE_FORWARD,
};

fn ns_minutes(n: i64) -> i64 {
    n * 60 * 1_000_000_000
}

fn ago(t: SystemTime, d: Duration) -> SystemTime {
    t.checked_sub(d).expect("system time sub")
}

async fn recent_list(rig: &ProxyRig) -> Vec<Value> {
    let body = recent_flights_json(&rig.app).await;
    let d: Value = serde_json::from_str(&body).unwrap_or_else(|e| panic!("响应非 JSON: {e}"));
    d.get("list")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_else(|| panic!("响应缺少 list: {d}"))
}

#[test]
fn test_extract_conv_id() {
    let chunk = format!(
        "{{\"role\":\"user\",\"content\":\"{}\"}},",
        "x".repeat(1024)
    );
    let big_messages = format!(
        "\"messages\":[{}{{\"role\":\"user\",\"content\":\"尾\"}}]",
        chunk.repeat(64)
    );
    let mut big_body = String::new();
    big_body.push_str(r#"{"model":"claude-x","#);
    big_body.push_str(&big_messages);
    big_body.push_str(r#","metadata":{"user_id":"{\"session_id\":\"sid-big\"}"}}"#);

    let cases: Vec<(&str, String, &str)> = vec![
        (
            "Claude Code JSON 形态 user_id 取 session_id",
            r#"{"model":"claude-x","metadata":{"user_id":"{\"device_id\":\"d\",\"account_uuid\":\"a\",\"session_id\":\"sid-123\"}"}}"#.to_string(),
            "sid-123",
        ),
        ("巨型 messages 在前 metadata 在后", big_body, "sid-big"),
        (
            "纯字符串 user_id 原样返回",
            r#"{"metadata":{"user_id":"free-text-session"}}"#.to_string(),
            "free-text-session",
        ),
        (
            "JSON 形态但无 session_id 时原样返回整串（稳定即可关联）",
            r#"{"metadata":{"user_id":"{\"foo\":1}"}}"#.to_string(),
            r#"{"foo":1}"#,
        ),
        ("无 metadata", r#"{"model":"x","messages":[]}"#.to_string(), ""),
        ("metadata 无 user_id", r#"{"metadata":{"other":"v"}}"#.to_string(), ""),
        ("metadata 非对象", r#"{"metadata":"str"}"#.to_string(), ""),
        ("非法 JSON", r#"{oops"#.to_string(), ""),
        ("空 body", String::new(), ""),
    ];
    for (name, body, want) in &cases {
        let got = extract_conv_id(body.as_bytes());
        assert_eq!(
            got, *want,
            "{}: extractConvID = {:?}，期望 {:?}",
            name, got, want
        );
    }
}

#[test]
fn test_conv_key_of() {
    let f = Flight::new(1, SystemTime::now());
    let key_of = |f: &Flight| {
        let (cid, anchor) = f.with_inner(|i| (i.conv_id.clone(), i.conv_anchor.clone()));
        conv_key_of(&cid, &anchor)
    };
    let got = key_of(&f);
    assert_eq!(got, "", "无 convID 应返回空，实际 {:?}", got);
    f.set_conv_id("sid-1");
    f.set_conv_anchor("route:claude-*");
    let got = key_of(&f);
    assert_eq!(got, "sid-1|route:claude-*", "锚定键 = {:?}", got);
}

#[test]
fn test_add_finished_499_anchor() {
    let rig = ProxyRig::new();
    let rec = rig.recorder();
    let mk_flight = |id: u64, status: u16, stage: i32| -> Arc<Flight> {
        let f = Flight::new(id, SystemTime::now());
        f.with_inner(|i| {
            i.conv_id = "s1".to_string();
            i.conv_anchor = "route:a".to_string();
        });
        f.set_status(status);
        f.set_stage(stage);
        f
    };

    rec.finished.replace_rows_for_test(Vec::new());
    rec.finished.cap.store(200, Ordering::SeqCst);
    rec.add_finished(&mk_flight(1, 200, 3));
    rec.add_finished(&mk_flight(2, 499, 2));
    let rows = rec.finished.snapshot();
    assert_eq!(
        rows[1].conv_key, "",
        "黄灯 499 应置空锚定键，实际 {:?}",
        rows[1].conv_key
    );
    rec.finished.cap.store(1, Ordering::SeqCst);
    rec.finished.trim_finished_locked();
    let rows = rec.finished.snapshot();
    assert!(
        rows.len() == 2 && rows[0].id == 1,
        "黄灯 499 不抢锚，#1 应受保护留 2 行，实际 {:?}",
        rows
    );

    rec.finished.replace_rows_for_test(Vec::new());
    rec.finished.cap.store(200, Ordering::SeqCst);
    rec.add_finished(&mk_flight(1, 200, 3));
    rec.add_finished(&mk_flight(3, 499, 3));
    let rows = rec.finished.snapshot();
    assert_eq!(
        rows[1].conv_key, "s1|route:a",
        "绿灯 499 应保留锚定键，实际 {:?}",
        rows[1].conv_key
    );
    rec.finished.cap.store(1, Ordering::SeqCst);
    rec.finished.trim_finished_locked();
    let rows = rec.finished.snapshot();
    assert!(
        rows.len() == 1 && rows[0].id == 3,
        "绿灯 499 照常锚定，应只留 #3，实际 {:?}",
        rows
    );
}

#[tokio::test]
async fn test_recent_flights_cache_refreshed() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let key = "s1|route:a";
    let t0 = SystemTime::now();
    rig.app
        .recorder
        .finished
        .replace_rows_for_test(vec![FinishedFlight {
            id: 1,
            conv_key: key.to_string(),
            start: ago(t0, Duration::from_secs(180)),
            stage: STAGE_FORWARD,
            ..Default::default()
        }]);

    async fn call(rig: &ProxyRig) -> String {
        let list = recent_list(rig).await;
        if list.len() != 1 {
            panic!("期望 1 行，实际 {}", list.len());
        }
        list[0]
            .get("cacheAge")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    }
    fn register(
        rig: &ProxyRig,
        id: u64,
        conv_id: &str,
        anchor: &str,
        stage: i32,
        start: SystemTime,
        parent: u64,
    ) {
        let f = Flight::new(id, start);
        f.with_inner(|i| {
            i.conv_id = conv_id.to_string();
            i.conv_anchor = anchor.to_string();
            i.last_flight = parent;
        });
        f.set_stage(stage);
        rig.app.recorder.register(f);
    }

    let got = call(&rig).await;
    assert!(
        got.contains(':'),
        "无在途流应为实时年龄（约 3:0x），实际 {:?}",
        got
    );
    register(&rig, 90, "s1", "route:a", 2, t0, 1);
    let got = call(&rig).await;
    assert!(
        got.contains(':'),
        "黄灯在途流不应触发冻结显示，实际 {:?}",
        got
    );
    register(&rig, 91, "other", "route:a", 3, t0, 1);
    let got = call(&rig).await;
    assert!(
        got.contains(':'),
        "异键绿灯在途流不应触发冻结显示，实际 {:?}",
        got
    );
    register(
        &rig,
        92,
        "s1",
        "route:a",
        3,
        ago(t0, Duration::from_secs(40)),
        1,
    );
    let got = call(&rig).await;
    assert_eq!(
        got, "[2:20]",
        "同键绿灯在途流应冻结显示 [2:20]，实际 {:?}",
        got
    );
    rig.app.recorder.flights.unregister(92);
    let got = call(&rig).await;
    assert!(
        got.contains(':'),
        "在途流结束后应恢复实时递增，实际 {:?}",
        got
    );
    rig.app.recorder.flights.unregister(90);
    rig.app.recorder.flights.unregister(91);
}

#[tokio::test]
async fn test_recent_flights_cache_age_superseded_bracket() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let t0 = SystemTime::now();
    rig.app.recorder.finished.replace_rows_for_test(vec![
        FinishedFlight {
            id: 1,
            conv_key: "s1|route:a".to_string(),
            start: ago(t0, Duration::from_secs(600)),
            stage: STAGE_FORWARD,
            ..Default::default()
        },
        FinishedFlight {
            id: 2,
            conv_key: "s1|route:a".to_string(),
            start: ago(t0, Duration::from_secs(360)),
            last_flight: 1,
            stage: STAGE_FORWARD,
            ..Default::default()
        },
        FinishedFlight {
            id: 3,
            conv_key: "s1|route:a".to_string(),
            start: ago(t0, Duration::from_secs(120)),
            last_flight: 2,
            stage: STAGE_FORWARD,
            ..Default::default()
        },
        FinishedFlight {
            id: 4,
            conv_key: String::new(),
            start: ago(t0, Duration::from_secs(60)),
            stage: STAGE_FORWARD,
            ..Default::default()
        },
    ]);

    let list = recent_list(&rig).await;
    let mut ages: HashMap<u64, String> = HashMap::new();
    let mut finals: HashMap<u64, bool> = HashMap::new();
    for r in &list {
        let id = r.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
        ages.insert(
            id,
            r.get("cacheAge")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        );
        finals.insert(
            id,
            r.get("cacheAgeFinal")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        );
    }
    let age = |id: u64| ages.get(&id).cloned().unwrap_or_default();
    let fin = |id: u64| finals.get(&id).cloned().unwrap_or(false);
    assert_eq!(
        age(1),
        "[4:00]",
        "#1 被取代行应显示 [4:00]（#2 开始时缓存年龄），实际 {:?}",
        age(1)
    );
    assert_eq!(
        age(2),
        "[4:00]",
        "#2 被取代行应显示 [4:00]（#3 开始时缓存年龄），实际 {:?}",
        age(2)
    );
    assert!(
        fin(1) && fin(2),
        "被取代完成行的方括号应标 cacheAgeFinal=true（页面显示灰色），实际 #1={} #2={}",
        fin(1),
        fin(2)
    );
    assert!(
        age(3).contains(':') && !age(3).contains('['),
        "#3 最新行应继续实时递增（无方括号），实际 {:?}",
        age(3)
    );
    assert!(
        !fin(3) && !fin(4),
        "最新行与无会话标识行都不应标 cacheAgeFinal，实际 #3={} #4={}",
        fin(3),
        fin(4)
    );
    assert!(
        age(4).contains(':') && !age(4).contains('['),
        "无会话标识转发完成行应显示递增计时，实际 {:?}",
        age(4)
    );
}

#[tokio::test]
async fn test_recent_flights_cache_age_follows_lineage() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let t0 = SystemTime::now();
    rig.app.recorder.finished.replace_rows_for_test(vec![
        FinishedFlight {
            id: 1,
            conv_key: "s1|route:a".to_string(),
            start: ago(t0, Duration::from_secs(19)),
            stage: STAGE_FORWARD,
            ..Default::default()
        },
        FinishedFlight {
            id: 2,
            conv_key: "s1|route:a".to_string(),
            title_refresh: true,
            stage: STAGE_FORWARD,
            start: ago(t0, Duration::from_secs(18)),
            ..Default::default()
        },
        FinishedFlight {
            id: 3,
            conv_key: "s1|route:a".to_string(),
            last_flight: 1,
            stage: STAGE_FORWARD,
            start: ago(t0, Duration::from_secs(1)),
            ..Default::default()
        },
        FinishedFlight {
            id: 4,
            conv_key: "s1|route:a".to_string(),
            title_refresh: true,
            stage: STAGE_FORWARD,
            start: ago(t0, Duration::from_millis(500)),
            ..Default::default()
        },
    ]);

    let list = recent_list(&rig).await;
    let mut ages: HashMap<u64, String> = HashMap::new();
    let mut finals: HashMap<u64, bool> = HashMap::new();
    for r in &list {
        let id = r.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
        ages.insert(
            id,
            r.get("cacheAge")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        );
        finals.insert(
            id,
            r.get("cacheAgeFinal")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        );
    }
    let age = |id: u64| ages.get(&id).cloned().unwrap_or_default();
    let fin = |id: u64| finals.get(&id).cloned().unwrap_or(false);
    assert!(
        age(1) == "[0:18]" && fin(1),
        "#1 的方括号应按其沿链后继 #3 的开始计算为灰色 [0:18]（不是被 #2 截断的 [0:01]），实际 {:?} final={}",
        age(1),
        fin(1)
    );
    assert!(
        age(2) == "-" && !fin(2),
        "[Title] 旁路请求 #2 不参与缓存年龄，应显示 -，实际 {:?} final={}",
        age(2),
        fin(2)
    );
    assert!(
        age(3).contains(':') && !age(3).contains('[') && !fin(3),
        "#3 尚无任何流接续（没有成为前置），应继续递增（cacheAgeFinal=false），实际 {:?} final={}",
        age(3),
        fin(3)
    );
    assert!(
        age(4) == "-" && !fin(4),
        "[Title] 旁路请求 #4 不参与缓存年龄，应显示 -，实际 {:?} final={}",
        age(4),
        fin(4)
    );
}

#[tokio::test]
async fn test_recent_flights_cache_age_bracket_continuity() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let t0 = SystemTime::now();
    rig.app
        .recorder
        .finished
        .replace_rows_for_test(vec![FinishedFlight {
            id: 1,
            conv_key: "s1|route:a".to_string(),
            start: ago(t0, Duration::from_secs(180)),
            stage: STAGE_FORWARD,
            ..Default::default()
        }]);
    let f = Flight::new(
        2,
        ago(t0, Duration::from_secs(180)) + Duration::from_secs(40),
    );
    f.with_inner(|i| {
        i.conv_id = "s1".to_string();
        i.conv_anchor = "route:a".to_string();
        i.last_flight = 1;
    });
    f.set_stage(3);
    rig.app.recorder.register(f.clone());

    async fn call(rig: &ProxyRig) -> (String, bool) {
        let list = recent_list(rig).await;
        for r in &list {
            if r.get("id").and_then(|v| v.as_u64()) == Some(1) {
                return (
                    r.get("cacheAge")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    r.get("cacheAgeFinal")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                );
            }
        }
        panic!("response missing row #1: {:?}", list);
    }

    let (got, fin) = call(&rig).await;
    assert!(
        !(got != "[0:40]" || fin),
        "在途时 #1 应冻结为 [0:40] 且 cacheAgeFinal=false，实际 {:?} final={}",
        got,
        fin
    );
    rig.app.recorder.flights.unregister(2);
    rig.app
        .recorder
        .finished
        .append_row_for_test(FinishedFlight {
            id: 2,
            conv_key: "s1|route:a".to_string(),
            start: f.start,
            last_flight: 1,
            stage: STAGE_FORWARD,
            ..Default::default()
        });
    let (got, fin) = call(&rig).await;
    assert!(
        !(got != "[0:40]" || !fin),
        "在途流完成后 #1 应保持 [0:40] 并转灰（cacheAgeFinal=true），实际 {:?} final={}",
        got,
        fin
    );
}

#[tokio::test]
async fn test_recent_flights_cache_age_no_negative() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let t0 = SystemTime::now();
    rig.app
        .recorder
        .finished
        .replace_rows_for_test(vec![FinishedFlight {
            id: 1,
            conv_key: "s1|route:a".to_string(),
            start: ago(t0, Duration::from_secs(60)),
            stage: STAGE_FORWARD,
            ..Default::default()
        }]);
    let f = Flight::new(93, ago(t0, Duration::from_secs(600)));
    f.with_inner(|i| {
        i.conv_id = "s1".to_string();
        i.conv_anchor = "route:a".to_string();
        i.last_flight = 1;
    });
    f.set_stage(3);
    rig.app.recorder.register(f);

    let list = recent_list(&rig).await;
    if list.len() != 1 {
        panic!("期望 1 行，实际 {}", list.len());
    }
    let got = list[0]
        .get("cacheAge")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    assert!(
        !(got.contains('-') || got.contains('[')),
        "在途流早于锚行开始时不应冻结（更不能为负），实际 {:?}",
        got
    );
    assert!(
        got.contains(':'),
        "应显示实时年龄（约 1:0x），实际 {:?}",
        got
    );
    rig.app.recorder.flights.unregister(93);
}

fn mk_ff(id: u64, key: &str, start: SystemTime) -> FinishedFlight {
    FinishedFlight {
        id,
        conv_key: key.to_string(),
        start,
        ..Default::default()
    }
}

fn trim_finished_with(rig: &ProxyRig, rows: Vec<FinishedFlight>, cap: i32) -> Vec<FinishedFlight> {
    rig.app.recorder.finished.replace_rows_for_test(rows);
    rig.app.recorder.finished.cap.store(cap, Ordering::SeqCst);
    rig.app.recorder.finished.trim_finished_locked();
    rig.app.recorder.finished.snapshot()
}

#[test]
fn test_trim_finished_locked_user_example_14_keep_10_protect_s2_11_rows() {
    let rig = ProxyRig::new();
    let fresh = SystemTime::now();
    let mut input = vec![mk_ff(0, "S2|route:a", fresh)];
    for i in 1..=13u64 {
        input.push(mk_ff(i, "S1|route:b", fresh));
    }
    let rows = trim_finished_with(&rig, input, 10);
    assert_eq!(rows.len(), 11, "应留 11 行，实际 {}", rows.len());
    assert_eq!(
        rows[0].conv_key, "S2|route:a",
        "首行应是被保护的 S2，实际 {:?}",
        rows[0].conv_key
    );
    for (i, ff) in rows[1..].iter().enumerate() {
        let want_id = (i as u64) + 4;
        assert_eq!(
            ff.id,
            want_id,
            "finished[{}].id = {}，期望 {}",
            i + 1,
            ff.id,
            want_id
        );
    }
}

#[test]
fn test_trim_finished_locked_refreshed_row_not_protected() {
    let rig = ProxyRig::new();
    let fresh = SystemTime::now();
    let rows = trim_finished_with(
        &rig,
        vec![mk_ff(0, "K|r", fresh), mk_ff(1, "K|r", fresh)],
        1,
    );
    assert!(
        rows.len() == 1 && rows[0].id == 1,
        "应只剩最新行 id=1，实际 {:?}",
        rows
    );
}

#[test]
fn test_trim_finished_locked_outside_window_not_protected() {
    let rig = ProxyRig::new();
    let fresh = SystemTime::now();
    let stale = ago(fresh, Duration::from_secs(3600));
    let rows = trim_finished_with(&rig, vec![mk_ff(0, "K|r", stale), mk_ff(1, "", fresh)], 1);
    assert!(
        rows.len() == 1 && rows[0].id == 1,
        "超窗口行应被裁，实际 {:?}",
        rows
    );
}

#[test]
fn test_trim_finished_locked_keyless_row_not_protected() {
    let rig = ProxyRig::new();
    let fresh = SystemTime::now();
    let rows = trim_finished_with(&rig, vec![mk_ff(0, "", fresh), mk_ff(1, "K|r", fresh)], 1);
    assert!(
        rows.len() == 1 && rows[0].id == 1,
        "无键行应被裁，实际 {:?}",
        rows
    );
}

#[test]
fn test_trim_finished_locked_under_cap_is_noop() {
    let rig = ProxyRig::new();
    let fresh = SystemTime::now();
    let stale = ago(fresh, Duration::from_secs(3600));
    let rows = trim_finished_with(&rig, vec![mk_ff(0, "", stale), mk_ff(1, "K|r", stale)], 10);
    assert_eq!(rows.len(), 2, "不应裁剪，实际 {} 行", rows.len());
}

#[test]
fn test_trim_finished_locked_all_unprotected_falls_back_to_fifo() {
    let rig = ProxyRig::new();
    let fresh = SystemTime::now();
    let stale = ago(fresh, Duration::from_secs(3600));
    let rows = trim_finished_with(
        &rig,
        vec![
            mk_ff(0, "", stale),
            mk_ff(1, "K|r", stale),
            mk_ff(2, "K|r", fresh),
            mk_ff(3, "", stale),
        ],
        2,
    );
    assert!(
        rows.len() == 2 && rows[0].id == 2 && rows[1].id == 3,
        "应留 id 2、3，实际 {:?}",
        rows
    );
}

#[test]
fn test_obs_key_of() {
    let f = Flight::new(1, SystemTime::now());
    let key_of = |f: &Flight| {
        let (cid, ukey) = f.with_inner(|i| (i.conv_id.clone(), i.upstream_key.clone()));
        obs_key_of(&cid, &ukey)
    };
    let got = key_of(&f);
    assert_eq!(got, "", "convID/upstreamKey 都空应返回空，实际 {:?}", got);
    f.set_conv_id("sid-1");
    let got = key_of(&f);
    assert_eq!(got, "", "upstreamKey 空应返回空，实际 {:?}", got);
    f.set_upstream_key("https://api.x.com|model-a");
    let got = key_of(&f);
    assert_eq!(got, "sid-1|https://api.x.com|model-a", "配对键 = {:?}", got);
    f.set_conv_id(&"x".repeat(600));
    let got = key_of(&f);
    assert_eq!(
        got.len(),
        CACHE_OBS_MAX_KEY_LEN,
        "超长配对键应截断到 {}，实际 {}",
        CACHE_OBS_MAX_KEY_LEN,
        got.len()
    );
}

#[test]
fn test_classify_cache_observation() {
    let cases: [(&str, i64, i64, i64, i64, i64, i32); 12] = [
        (
            "存活：命中率 100%",
            2000,
            5000,
            100,
            0,
            ns_minutes(5),
            OBS_ALIVE,
        ),
        (
            "存活：命中率恰 95% 边界（总量 2000）",
            2000,
            1900,
            100,
            0,
            ns_minutes(3),
            OBS_ALIVE,
        ),
        (
            "中间地带 94% 不观测",
            2000,
            1880,
            120,
            0,
            ns_minutes(3),
            OBS_NONE,
        ),
        (
            "中间地带 60% 不观测",
            1000,
            1200,
            800,
            0,
            ns_minutes(5),
            OBS_NONE,
        ),
        (
            "死亡：前条命中过 + 后条零命中",
            1000,
            0,
            3000,
            0,
            ns_minutes(8),
            OBS_DEAD,
        ),
        (
            "死亡：残留命中 20% 也算（系统提示词缓存）",
            1000,
            400,
            1600,
            0,
            ns_minutes(8),
            OBS_DEAD,
        ),
        (
            "命中率恰 50% 边界不观测",
            1000,
            1000,
            1000,
            0,
            ns_minutes(8),
            OBS_NONE,
        ),
        (
            "前条未命中过的零命中不算死亡（前条没写过缓存）",
            0,
            0,
            3000,
            0,
            ns_minutes(8),
            OBS_NONE,
        ),
        (
            "体量不足 1024 不观测（命中率虽达标，总体量 1000）",
            1000,
            950,
            50,
            0,
            ns_minutes(5),
            OBS_NONE,
        ),
        ("间隔为零不观测", 1000, 5000, 100, 0, 0, OBS_NONE),
        (
            "间隔为负不观测",
            1000,
            5000,
            100,
            0,
            -ns_minutes(1),
            OBS_NONE,
        ),
        (
            "体量不足优先于死亡判定",
            1000,
            0,
            500,
            0,
            ns_minutes(8),
            OBS_NONE,
        ),
    ];
    for (name, prev_cr, cur_cr, cur_in, cur_cc, interval_ns, want) in cases {
        let (got, got_iv) =
            classify_cache_observation(prev_cr, cur_cr, cur_in, cur_cc, interval_ns);
        assert_eq!(got, want, "{}: kind = {}，期望 {}", name, got, want);
        if got != OBS_NONE {
            assert_eq!(
                got_iv, interval_ns,
                "{}: interval = {}，期望 {}",
                name, got_iv, interval_ns
            );
        }
    }
}

#[test]
fn test_record_cache_obs_locked() {
    let mut map: BTreeMap<String, CacheObsEntry> = BTreeMap::new();
    let now = || SystemTime::now();

    record_cache_obs_locked(&mut map, "u|m", CacheObsKind::Alive, ns_minutes(5), now());
    assert!(
        map["u|m"].alive_at.is_some(),
        "首次成界应记下界形成时间 aliveAt"
    );
    let stale = ago(SystemTime::now(), Duration::from_secs(3600));

    map.get_mut("u|m").unwrap().alive_at = Some(stale);
    record_cache_obs_locked(&mut map, "u|m", CacheObsKind::Alive, ns_minutes(3), now());
    assert_eq!(
        map["u|m"].alive_at,
        Some(stale),
        "下界数值未变化不应重置形成时间"
    );
    record_cache_obs_locked(&mut map, "u|m", CacheObsKind::Alive, ns_minutes(9), now());
    assert!(
        map["u|m"].alive_at.map_or(false, |t| t > stale),
        "下界抬高应重置形成时间"
    );
    record_cache_obs_locked(&mut map, "u|m", CacheObsKind::Dead, ns_minutes(20), now());
    record_cache_obs_locked(&mut map, "u|m", CacheObsKind::Dead, ns_minutes(30), now());
    record_cache_obs_locked(&mut map, "u2|m2", CacheObsKind::Alive, ns_minutes(1), now());

    {
        let e = &map["u|m"];
        assert_eq!(
            e.alive_max_ns,
            ns_minutes(9),
            "aliveMax = {}，期望 9min",
            e.alive_max_ns
        );
        assert_eq!(
            e.dead_min_ns,
            ns_minutes(20),
            "deadMin = {}，期望 20min",
            e.dead_min_ns
        );
        assert_eq!(e.samples, 5, "samples = {}，期望 5", e.samples);
        let e2 = &map["u2|m2"];
        assert!(
            e2.alive_max_ns == ns_minutes(1) && e2.samples == 1,
            "另一上游键应独立累积，实际 {:?}",
            e2
        );
    }

    map.get_mut("u|m").unwrap().alive_at = Some(stale);
    record_cache_obs_locked(&mut map, "u|m", CacheObsKind::Alive, ns_minutes(25), now());
    {
        let e = &map["u|m"];
        assert!(
            e.alive_max_ns == ns_minutes(25) && e.dead_min_ns == 0,
            "新存活越过旧上界：上界应作废，实际 aliveMax={} deadMin={}",
            e.alive_max_ns,
            e.dead_min_ns
        );
        assert!(
            e.dead_at.is_none(),
            "上界作废重测时其形成时间应清零（界不存在则形成时间不存在）"
        );
        assert_eq!(
            e.samples, 1,
            "交叉作废后 samples = {}，期望 1（归零重计，本次观测为第 1 次）",
            e.samples
        );
        assert!(
            e.alive_at.map_or(false, |t| t > stale),
            "下界抬高应重置下界形成时间"
        );
    }

    map.get_mut("u|m").unwrap().alive_at = Some(stale);
    record_cache_obs_locked(&mut map, "u|m", CacheObsKind::Dead, ns_minutes(40), now());
    {
        let e = &map["u|m"];
        assert!(
            e.alive_max_ns == ns_minutes(25) && e.dead_min_ns == ns_minutes(40),
            "不矛盾的死亡应两侧并存，实际 aliveMax={} deadMin={}",
            e.alive_max_ns,
            e.dead_min_ns
        );
        assert_eq!(e.samples, 2, "不矛盾观测后 samples = {}，期望 2", e.samples);
        assert_eq!(e.alive_at, Some(stale), "新增死亡观测不应动下界形成时间");
        assert!(e.dead_at.is_some(), "上界成立应记上界形成时间 deadAt");
    }

    map.get_mut("u|m").unwrap().dead_at = Some(stale);
    record_cache_obs_locked(&mut map, "u|m", CacheObsKind::Dead, ns_minutes(10), now());
    {
        let e = &map["u|m"];
        assert!(
            e.alive_max_ns == 0 && e.dead_min_ns == ns_minutes(10),
            "新死亡跌破旧下界：下界应作废，实际 aliveMax={} deadMin={}",
            e.alive_max_ns,
            e.dead_min_ns
        );
        assert!(
            e.alive_at.is_none(),
            "下界作废重测时其形成时间应清零（界不存在则形成时间不存在）"
        );
        assert_eq!(
            e.samples, 1,
            "再次交叉作废后 samples = {}，期望 1",
            e.samples
        );
        assert!(
            e.dead_at.map_or(false, |t| t > stale),
            "上界压低应重置上界形成时间"
        );
    }
}

#[test]
fn test_snapshot_cache_obs() {
    let rig = ProxyRig::new();
    rig.app
        .recorder
        .finished
        .replace_cache_obs_for_test(BTreeMap::new());
    let got = rig
        .app
        .recorder
        .finished
        .snapshot_cache_obs(SystemTime::now());
    assert!(got.is_empty(), "无观测应返回 nil，实际 {:?}", got);

    let mut map: BTreeMap<String, CacheObsEntry> = BTreeMap::new();
    map.insert(
        "https://api.kimi.com/coding|k3-256k".to_string(),
        CacheObsEntry {
            alive_max_ns: ns_minutes(23) + 30 * 1_000_000_000,
            dead_min_ns: ns_minutes(41) + 5 * 1_000_000_000,
            samples: 12,
            alive_at: None,
            dead_at: None,
        },
    );
    map.insert(
        "http://a.com|m".to_string(),
        CacheObsEntry {
            alive_max_ns: ns_minutes(102),
            dead_min_ns: 0,
            samples: 3,
            alive_at: None,
            dead_at: None,
        },
    );
    map.insert(
        "https://b.com|d".to_string(),
        CacheObsEntry {
            alive_max_ns: 0,
            dead_min_ns: ns_minutes(7) + 9 * 1_000_000_000,
            samples: 2,
            alive_at: None,
            dead_at: None,
        },
    );
    rig.app.recorder.finished.replace_cache_obs_for_test(map);
    let got = rig
        .app
        .recorder
        .finished
        .snapshot_cache_obs(SystemTime::now());
    if got.len() != 3 {
        panic!("应有 3 行，实际 {:?}", got);
    }
    let want = [
        CacheObsRow {
            url: "a.com".to_string(),
            model: "m".to_string(),
            alive: "1:42:00".to_string(),
            dead: String::new(),
            samples: 3,
            alive_age: String::new(),
            dead_age: String::new(),
        },
        CacheObsRow {
            url: "api.kimi.com/coding".to_string(),
            model: "k3-256k".to_string(),
            alive: "23:30".to_string(),
            dead: "41:05".to_string(),
            samples: 12,
            alive_age: String::new(),
            dead_age: String::new(),
        },
        CacheObsRow {
            url: "b.com".to_string(),
            model: "d".to_string(),
            alive: String::new(),
            dead: "07:09".to_string(),
            samples: 2,
            alive_age: String::new(),
            dead_age: String::new(),
        },
    ];
    for (i, w) in want.iter().enumerate() {
        assert_eq!(&got[i], w, "行 {} = {:?}，期望 {:?}", i, got[i], w);
    }

    let now = SystemTime::now();
    let mut entries = rig.app.recorder.finished.cache_obs_snapshot_entries();
    {
        let b = entries.get_mut("https://b.com|d").expect("b.com entry");
        b.dead_at = Some(ago(now, Duration::from_secs(90)));
        b.alive_at = Some(ago(now, Duration::from_secs(180)));
    }
    rig.app
        .recorder
        .finished
        .replace_cache_obs_for_test(entries);
    let got = rig.app.recorder.finished.snapshot_cache_obs(now);
    assert!(
        got[2].dead_age == "1:30" && got[2].alive_age == "",
        "b.com 应 <形成 1:30、≥形成空（无下界），实际 {:?}",
        got[2]
    );
    assert!(
        got[0].alive_age == ""
            && got[0].dead_age == ""
            && got[1].alive_age == ""
            && got[1].dead_age == "",
        "无时间戳的两行两列形成时间应全空，实际 {:?}",
        got
    );
}
