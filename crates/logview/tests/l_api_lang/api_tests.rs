use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::support::*;
use p429_recorder::{
    ArchivedLineage, FinishedFlight, Flight, HEAT_SLOTS, STAGE_ATTEMPT, STAGE_FORWARD,
};
use serde_json::{json, Value};

// Ports internal/logview/api_test.go:18-49 (TestLogDataHeat).
#[tokio::test]
async fn test_log_data_heat() {
    let rig = new_rig();
    rig.recorder.heat.reset_for_test();
    let now = SystemTime::now();
    let now_unix = now.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
    rig.recorder.heat.add(now_unix, 3, 30, 300, 3000, 30000);

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    assert_eq!(rec.status, 200, "logData status: {}", rec.text());
    let d: Value = serde_json::from_slice(&rec.body).expect("logData JSON");
    let heat_base = d["heatBase"].as_i64().expect("heatBase i64");
    let heat = d["heat"].as_array().expect("heat array");

    let cur = now_unix / 900;
    assert_eq!(
        heat_base,
        cur - HEAT_SLOTS as i64 + 1,
        "heatBase={heat_base}, want {}",
        cur - HEAT_SLOTS as i64 + 1
    );
    assert_eq!(
        heat.len(),
        HEAT_SLOTS,
        "heat len={}, want {HEAT_SLOTS}",
        heat.len()
    );
    assert_eq!(
        heat[HEAT_SLOTS - 1],
        json!([3, 30, 300, 3000, 30000]),
        "latest heat slot mismatch"
    );
}

// Ports internal/logview/api_test.go:50-84 (TestLogDataClassifierSplit).
#[tokio::test]
async fn test_log_data_classifier_split() {
    let rig = new_rig();
    reset_stats(&rig);
    rig.recorder
        .stats
        .classifier_hits
        .store(9, Ordering::SeqCst);
    rig.recorder
        .stats
        .classifier_rewrites
        .store(6, Ordering::SeqCst);
    rig.recorder
        .stats
        .classifier_hits_cc
        .store(3, Ordering::SeqCst);
    rig.recorder
        .stats
        .classifier_rewrites_cc
        .store(1, Ordering::SeqCst);
    rig.recorder
        .stats
        .classifier_hits_codex
        .store(2, Ordering::SeqCst);
    rig.recorder
        .stats
        .classifier_rewrites_codex
        .store(2, Ordering::SeqCst);
    rig.recorder
        .stats
        .classifier_hits_grok
        .store(4, Ordering::SeqCst);
    rig.recorder
        .stats
        .classifier_rewrites_grok
        .store(3, Ordering::SeqCst);

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    assert_eq!(rec.status, 200, "status={}, want 200", rec.status);
    let d: Value = serde_json::from_slice(&rec.body).expect("decode");

    for (k, want) in [
        ("classifiers", 9.0f64),
        ("classifierNoThink", 6.0),
        ("classifiersCC", 3.0),
        ("classifierRewritesCC", 1.0),
        ("classifiersCodex", 2.0),
        ("classifierRewritesCodex", 2.0),
        ("classifiersGrok", 4.0),
        ("classifierRewritesGrok", 3.0),
    ] {
        let got = d.get(k).and_then(|v| v.as_f64());
        assert_eq!(got, Some(want), "{k}={:?}, want {want}", d.get(k));
    }
}

#[tokio::test]
async fn test_model_effort_structured_fields_in_status_and_recent() {
    let rig = new_rig();
    reset_stats(&rig);

    let f = Flight::new(9101, SystemTime::now());
    f.set_models("deepseek-flash", "k3.2-flash");
    f.set_upstream_model("k3.2-flash");
    f.set_think("max");
    f.set_think_rewrite("low", "max");
    f.set_translated("responses");
    rig.recorder.flights.register(f);

    let rec = call_handle(&rig.state, "GET", "/__logs/data", &[], &[], "127.0.0.1:1").await;
    assert_eq!(rec.status, 200, "logData status: {}", rec.text());
    let d: Value = serde_json::from_slice(&rec.body).expect("logData JSON");
    let fl = &d["flights"][0];
    assert_eq!(fl["id"], json!(9101));
    assert_eq!(fl["origModel"], json!("deepseek-flash"));
    assert_eq!(fl["targetModel"], json!("k3.2-flash"));
    assert_eq!(fl["upstreamModel"], json!("k3.2-flash"));
    assert_eq!(fl["think"], json!("max"));
    assert_eq!(fl["thinkFrom"], json!("low"));
    assert_eq!(fl["thinkTo"], json!("max"));
    assert_eq!(fl["translated"], json!("responses"));
    rig.recorder.flights.unregister(9101);

    // Archive through FinishedStore so orig/target/upstream copies and JSON keys all come from production code.
    rig.recorder.finished.add_finished_at(
        &Flight::new(9102, SystemTime::now()),
        SystemTime::now(),
        3600,
    );
    let f2 = Flight::new(9103, SystemTime::now());
    f2.set_models("deepseek-flash", "k3.2-flash");
    f2.set_upstream_model("k3.2-flash-2026");
    f2.set_think("max");
    f2.set_think_rewrite("low", "max");
    rig.recorder
        .finished
        .add_finished_at(&f2, SystemTime::now(), 3600);
    rig.recorder.finished.append_row_for_test(FinishedFlight {
        id: 9104,
        model: "handmade".to_string(),
        ..Default::default()
    });

    let rec2 = call_handle(
        &rig.state,
        "GET",
        "/__recentflights",
        &[],
        &[],
        "127.0.0.1:1",
    )
    .await;
    let d2: Value = serde_json::from_slice(&rec2.body).expect("recent JSON");
    let list = d2["list"].as_array().expect("list array");
    let row3 = list
        .iter()
        .find(|r| r["id"] == json!(9103))
        .expect("row 9103");
    assert_eq!(row3["origModel"], json!("deepseek-flash"));
    assert_eq!(row3["targetModel"], json!("k3.2-flash"));
    assert_eq!(row3["upstreamModel"], json!("k3.2-flash-2026"));
    assert_eq!(row3["think"], json!("max"));
    assert_eq!(row3["thinkFrom"], json!("low"));
    assert_eq!(row3["thinkTo"], json!("max"));

    let row4 = list
        .iter()
        .find(|r| r["id"] == json!(9104))
        .expect("row 9104");
    assert_eq!(row4["model"], json!("handmade"));
    assert!(
        row4.get("origModel").is_none(),
        "empty orig_model omitted so legacy fixtures fall back to model"
    );
    assert!(row4.get("targetModel").is_none());
    assert!(row4.get("upstreamModel").is_none());
}

// Ports internal/logview/api_test.go:85-111 (TestRecentFlightsNoStopField).
#[tokio::test]
async fn test_recent_flights_no_stop_field() {
    let rig = new_rig();
    reset_stats(&rig);
    rig.recorder
        .finished
        .replace_rows_for_test(vec![FinishedFlight {
            id: 1,
            no_stop: true,
            ..Default::default()
        }]);

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__recentflights",
        &[],
        &[],
        "127.0.0.1:1",
    )
    .await;
    let d: Value = serde_json::from_slice(&rec.body).expect("response JSON");
    let list = d["list"].as_array().expect("list array");
    assert!(
        list.len() == 1 && list[0]["noStop"] == json!(true),
        "recentFlights should carry noStop:true, got {}",
        rec.text()
    );

    // Negative control paired with the positive case: a row without no_stop emits noStop:false.
    rig.recorder
        .finished
        .replace_rows_for_test(vec![FinishedFlight {
            id: 2,
            no_stop: false,
            ..Default::default()
        }]);
    let rec_plain = call_handle(
        &rig.state,
        "GET",
        "/__recentflights",
        &[],
        &[],
        "127.0.0.1:1",
    )
    .await;
    let list_plain = rec_plain.json()["list"].as_array().unwrap().clone();
    assert_eq!(list_plain.len(), 1);
    assert_eq!(list_plain[0]["id"], json!(2));
    assert_eq!(list_plain[0]["noStop"], json!(false));
}

// Ports internal/logview/api_test.go:112-154 (TestRecentFlightsCompactionFields).
#[tokio::test]
async fn test_recent_flights_compaction_fields() {
    let rig = new_rig();
    reset_stats(&rig);
    rig.recorder.finished.replace_rows_for_test(vec![
        FinishedFlight {
            id: 1,
            compaction: true,
            in_tokens: 1000,
            cache_read: 169000,
            out_tokens: 20000,
            ..Default::default()
        },
        FinishedFlight {
            id: 2,
            compaction: true,
            ..Default::default()
        },
        FinishedFlight {
            id: 3,
            in_tokens: 1000,
            cache_read: 169000,
            out_tokens: 20000,
            ..Default::default()
        },
    ]);

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__recentflights",
        &[],
        &[],
        "127.0.0.1:1",
    )
    .await;
    let d: Value = serde_json::from_slice(&rec.body).expect("response JSON");
    let list = d["list"].as_array().expect("list array");
    assert_eq!(list.len(), 3, "want 3 rows, got {}", rec.text());

    // Newest first: ID 3 (plain), ID 2 (no usage), ID 1 (170k->20k, 88% / 88%).
    let r0 = &list[0];
    assert_eq!(r0["id"], json!(3));
    assert_eq!(r0["compaction"], json!(false));
    assert_eq!(r0["compactSave"], json!(""));
    assert_eq!(r0["compactSavePct"], json!(""));

    let r1 = &list[1];
    assert_eq!(r1["id"], json!(2));
    assert_eq!(r1["compaction"], json!(true));
    assert_eq!(r1["compactSave"], json!(""));
    assert_eq!(r1["compactSavePct"], json!(""));

    let r2 = &list[2];
    assert_eq!(r2["id"], json!(1));
    assert_eq!(r2["compaction"], json!(true));
    assert_eq!(r2["compactSave"], json!("170k->20k, 88%"));
    assert_eq!(r2["compactSavePct"], json!("88%"));
}

// Ports internal/logview/api_test.go:155-195 (TestRecentFlightsTokensField).
#[tokio::test]
async fn test_recent_flights_tokens_field() {
    let rig = new_rig();
    reset_stats(&rig);
    rig.recorder.finished.replace_rows_for_test(vec![
        FinishedFlight {
            id: 1,
            bytes: 394000,
            tok_in: 107000,
            tok_in_seen: true,
            ..Default::default()
        },
        FinishedFlight {
            id: 2,
            tok_in: 18,
            tok_in_seen: true,
            tok_out: 10,
            tok_out_seen: true,
            ..Default::default()
        },
        FinishedFlight {
            id: 3,
            ..Default::default()
        },
    ]);

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__recentflights",
        &[],
        &[],
        "127.0.0.1:1",
    )
    .await;
    let d: Value = serde_json::from_slice(&rec.body).expect("response JSON");
    let list = d["list"].as_array().expect("list array");
    assert_eq!(list.len(), 3, "want 3 rows, got {}", rec.text());

    // Newest first: ID 3 (nothing received), ID 2 (complete), ID 1 (cancelled before the delta).
    assert_eq!(list[0]["id"], json!(3));
    assert_eq!(list[0]["tokens"], json!("-"));
    assert_eq!(list[1]["id"], json!(2));
    assert_eq!(list[1]["tokens"], json!("18/10"));
    assert_eq!(list[2]["id"], json!(1));
    assert_eq!(list[2]["tokens"], json!("107k/-"));
    assert_eq!(list[2]["bytes"], json!(394000));
}

// Ports internal/logview/api_test.go:196-238 (TestLogDataFlightTokens).
#[tokio::test]
async fn test_log_data_flight_tokens() {
    let rig = new_rig();
    reset_stats(&rig);
    let f = Flight::new(7, UNIX_EPOCH);
    f.note_live_usage(107000, 0, 0, 4, true);
    let blank = Flight::new(8, UNIX_EPOCH);
    rig.recorder.flights.register(f);
    rig.recorder.flights.register(blank);

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    let d: Value = serde_json::from_slice(&rec.body).expect("logData JSON");
    let flights = d["flights"].as_array().expect("flights array");
    assert_eq!(
        flights.len(),
        2,
        "want 2 in-flight rows, got {}",
        rec.text()
    );
    assert_eq!(flights[0]["id"], json!(7));
    assert_eq!(flights[0]["tokens"], json!("107k/4"));
    assert_eq!(flights[1]["id"], json!(8));
    assert_eq!(flights[1]["tokens"], json!("-"));
}

// Ports internal/logview/api_test.go:239-282 (TestLogDataFlightTotal).
#[tokio::test]
async fn test_log_data_flight_total() {
    let rig = new_rig();
    reset_stats(&rig);
    let running = Flight::new(9, SystemTime::now() - Duration::from_millis(1500));
    let blank = Flight::new(10, UNIX_EPOCH);
    rig.recorder.flights.register(running);
    rig.recorder.flights.register(blank);

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    let d: Value = serde_json::from_slice(&rec.body).expect("logData JSON");
    let flights = d["flights"].as_array().expect("flights array");
    assert_eq!(
        flights.len(),
        2,
        "want 2 in-flight rows, got {}",
        rec.text()
    );

    assert_eq!(flights[0]["id"], json!(9));
    let total0 = flights[0]["total"].as_str().expect("total string");
    assert!(
        total0.ends_with('s'),
        "running stream total = {total0:?}, want seconds string"
    );
    let secs: f64 = total0
        .trim_end_matches('s')
        .parse()
        .unwrap_or_else(|e| panic!("running stream total {total0:?} parse failed: {e}"));
    assert!(
        (1.4..=60.0).contains(&secs),
        "running stream total = {total0:?}, want ≈1.5s"
    );

    assert_eq!(flights[1]["id"], json!(10));
    assert_eq!(flights[1]["total"], json!("-"));
}

// Ports internal/logview/api_test.go:283-355 (TestLogDataFlightCacheAgeFreeze).
#[tokio::test]
async fn test_log_data_flight_cache_age_freeze() {
    let rig = new_rig();
    reset_stats(&rig);
    let t0 = SystemTime::now();
    rig.recorder
        .finished
        .replace_rows_for_test(vec![FinishedFlight {
            id: 1,
            conv_key: "s1|route:a".to_string(),
            start: t0 - Duration::from_secs(3 * 60),
            stage: STAGE_FORWARD,
            ..Default::default()
        }]);

    let fwd = Flight::new(2, t0 - Duration::from_secs(40));
    fwd.set_conv_id("s1");
    fwd.set_conv_anchor("route:a");
    fwd.set_last_flight(1);
    fwd.stage.store(STAGE_FORWARD, Ordering::SeqCst);

    let waiting = Flight::new(3, t0 - Duration::from_secs(20));
    waiting.set_conv_id("s2");
    waiting.set_conv_anchor("route:a");
    waiting.stage.store(STAGE_ATTEMPT, Ordering::SeqCst);

    let no_prev = Flight::new(4, t0 - Duration::from_secs(10));
    no_prev.set_conv_id("s3");
    no_prev.set_conv_anchor("route:a");
    no_prev.stage.store(STAGE_FORWARD, Ordering::SeqCst);

    rig.recorder.flights.register(fwd);
    rig.recorder.flights.register(waiting);
    rig.recorder.flights.register(no_prev);

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    let d: Value = serde_json::from_slice(&rec.body).expect("logData JSON");
    let mut got: HashMap<u64, String> = HashMap::new();
    for f in d["flights"].as_array().expect("flights array") {
        let id = f["id"].as_u64().unwrap();
        let ca = f
            .get("cacheAge")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        got.insert(id, ca);
    }
    assert_eq!(got.len(), 3, "want 3 flight entries, got {got:?}");
    assert_eq!(got.get(&2).map(String::as_str), Some("[2:20]"));
    assert_eq!(got.get(&3).map(String::as_str), Some("0:20"));
    assert_eq!(got.get(&4).map(String::as_str), Some("0:10"));

    let rf = call_handle(
        &rig.state,
        "GET",
        "/__recentflights",
        &[],
        &[],
        "127.0.0.1:1",
    )
    .await;
    let rd: Value = serde_json::from_slice(&rf.body).expect("recentflights JSON");
    let list = rd["list"].as_array().expect("list array");
    assert_eq!(list.len(), 1);
    assert_eq!(
        list[0]["cacheAge"].as_str(),
        got.get(&2).map(String::as_str)
    );
    assert_eq!(list[0]["cacheAgeFinal"], json!(false));
}

// Ports internal/logview/api_test.go:356-409 (TestLogDataFlightCacheAgeLineageParent).
#[tokio::test]
async fn test_log_data_flight_cache_age_lineage_parent() {
    let rig = new_rig();
    reset_stats(&rig);
    let t0 = SystemTime::now();
    rig.recorder.finished.replace_rows_for_test(vec![
        FinishedFlight {
            id: 1,
            conv_key: "s1|route:a".to_string(),
            start: t0 - Duration::from_secs(3 * 60),
            stage: STAGE_FORWARD,
            ..Default::default()
        },
        FinishedFlight {
            id: 2,
            conv_key: "s1|route:a".to_string(),
            title_refresh: true,
            stage: STAGE_FORWARD,
            start: t0 - Duration::from_secs(60),
            ..Default::default()
        },
    ]);

    let fwd = Flight::new(3, t0 - Duration::from_secs(10));
    fwd.set_conv_id("s1");
    fwd.set_conv_anchor("route:a");
    fwd.set_last_flight(1);
    fwd.stage.store(STAGE_FORWARD, Ordering::SeqCst);

    let title_live = Flight::new(4, t0 - Duration::from_secs(5));
    title_live.set_conv_id("s1");
    title_live.set_conv_anchor("route:a");
    title_live.title_refresh.store(true, Ordering::SeqCst);
    title_live.stage.store(STAGE_FORWARD, Ordering::SeqCst);

    rig.recorder.flights.register(fwd);
    rig.recorder.flights.register(title_live);

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    let d: Value = serde_json::from_slice(&rec.body).expect("logData JSON");
    let mut got: HashMap<u64, String> = HashMap::new();
    for f in d["flights"].as_array().expect("flights array") {
        let id = f["id"].as_u64().unwrap();
        let ca = f
            .get("cacheAge")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        got.insert(id, ca);
    }
    assert_eq!(got.len(), 2, "want 2 flight entries, got {got:?}");
    assert_eq!(got.get(&3).map(String::as_str), Some("[2:50]"));
    assert_eq!(got.get(&4).map(String::as_str), Some(""));
}

fn cls_conv_key(upstream_key: &str) -> String {
    format!("\u{0}cls|{upstream_key}|classifier")
}

fn cls_finished_row(id: u64, upstream_key: &str, start: SystemTime) -> FinishedFlight {
    FinishedFlight {
        id,
        route_reason: p429_recorder::ROUTE_CLASSIFIER,
        conv_key: cls_conv_key(upstream_key),
        upstream_key: upstream_key.to_string(),
        start,
        status: 200,
        stage: STAGE_FORWARD,
        ..Default::default()
    }
}

async fn recent_list_by_id(rig: &crate::support::LogviewRig) -> HashMap<u64, Value> {
    let rec = call_handle(
        &rig.state,
        "GET",
        "/__recentflights",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    let v: Value = serde_json::from_slice(&rec.body).expect("recentflights JSON");
    let mut out = HashMap::new();
    for row in v["list"].as_array().expect("list array") {
        out.insert(row["id"].as_u64().unwrap(), row.clone());
    }
    out
}

fn is_ticking_min_sec(s: &str) -> bool {
    if s == "-" || s.starts_with('[') || !s.contains(':') {
        return false;
    }
    s.split(':')
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

#[tokio::test]
async fn test_recent_flights_sessionless_classifier_chain() {
    let rig = new_rig();
    reset_stats(&rig);
    let t0 = SystemTime::now();
    let up = "http://cls-up|k3.2-flash";

    let mut side = cls_finished_row(11, up, t0 - Duration::from_secs(50));
    side.title_refresh = true;
    let mut pre_forward = cls_finished_row(13, up, t0 - Duration::from_secs(30));
    pre_forward.stage = STAGE_ATTEMPT;
    pre_forward.status = 499;
    let other_up = cls_finished_row(
        16,
        "http://other-up|other-model",
        t0 - Duration::from_secs(5),
    );

    rig.recorder.finished.replace_rows_for_test(vec![
        cls_finished_row(10, up, t0 - Duration::from_secs(60)),
        side,
        FinishedFlight {
            last_flight: 10,
            ..cls_finished_row(12, up, t0 - Duration::from_secs(40))
        },
        pre_forward,
        FinishedFlight {
            last_flight: 12,
            ..cls_finished_row(14, up, t0 - Duration::from_secs(15))
        },
        other_up,
    ]);

    let rows = recent_list_by_id(&rig).await;
    assert_eq!(
        rows[&10]["cacheAge"],
        json!("[0:20]"),
        "#10: {:?}",
        rows[&10]
    );
    assert_eq!(rows[&10]["cacheAgeFinal"], json!(true));
    assert_eq!(
        rows[&12]["cacheAge"],
        json!("[0:25]"),
        "#12: {:?}",
        rows[&12]
    );
    assert_eq!(rows[&12]["cacheAgeFinal"], json!(true));

    let a14 = rows[&14]["cacheAge"].as_str().unwrap_or("");
    assert!(
        is_ticking_min_sec(a14) && a14.starts_with("0:"),
        "latest session-less classifier #14 must tick without brackets, got {a14:?}"
    );
    assert_eq!(rows[&14]["cacheAgeFinal"], json!(false));

    for id in [11, 13] {
        assert_eq!(rows[&id]["cacheAge"], json!("-"), "row #{id} must stay -");
        assert_eq!(rows[&id]["cacheAgeFinal"], json!(false));
    }

    let a16 = rows[&16]["cacheAge"].as_str().unwrap_or("");
    assert!(
        is_ticking_min_sec(a16),
        "classifier on a different upstream #16 must tick independently, got {a16:?}"
    );
    assert_eq!(rows[&16]["cacheAgeFinal"], json!(false));
}

#[tokio::test]
async fn test_recent_flights_yellow_499_real_archive_and_non499_pre_forward() {
    let rig = new_rig();
    reset_stats(&rig);
    let t0 = SystemTime::now();
    rig.recorder
        .finished
        .replace_rows_for_test(vec![FinishedFlight {
            id: 40,
            conv_key: "s1|route:a".to_string(),
            start: t0 - Duration::from_secs(50),
            status: 200,
            stage: STAGE_FORWARD,
            ..Default::default()
        }]);

    let p499 = Flight::new(41, t0 - Duration::from_secs(30));
    p499.set_conv_id("s1");
    p499.set_conv_anchor("route:a");
    p499.set_status(499);
    p499.set_stage(STAGE_ATTEMPT);
    rig.recorder.add_finished(&p499);

    rig.recorder.finished.append_row_for_test(FinishedFlight {
        id: 42,
        conv_key: "s1|route:a".to_string(),
        last_flight: 40,
        start: t0 - Duration::from_secs(20),
        status: 502,
        stage: STAGE_ATTEMPT,
        ..Default::default()
    });

    let rows = recent_list_by_id(&rig).await;
    for id in [41, 42] {
        assert_eq!(rows[&id]["cacheAge"], json!("-"), "pre-forward #{id}");
        assert_eq!(rows[&id]["cacheAgeFinal"], json!(false));
    }
    let a40 = rows[&40]["cacheAge"].as_str().unwrap_or("");
    assert!(
        is_ticking_min_sec(a40),
        "pre-forward interruptions must not freeze predecessor #40, got {a40:?}"
    );
    assert_eq!(rows[&40]["cacheAgeFinal"], json!(false));
}

#[tokio::test]
async fn test_recent_flights_sessionless_classifier_skips_untracked_ancestors_for_cache_age() {
    let rig = new_rig();
    reset_stats(&rig);
    let t0 = SystemTime::now();
    let up = "http://cls-up|k3.2-flash";

    let mut pre_forward = cls_finished_row(51, up, t0 - Duration::from_secs(20));
    pre_forward.stage = STAGE_ATTEMPT;
    pre_forward.status = 503;
    pre_forward.last_flight = 50;

    rig.recorder.finished.replace_rows_for_test(vec![
        cls_finished_row(50, up, t0 - Duration::from_secs(40)),
        pre_forward,
        FinishedFlight {
            last_flight: 51,
            ..cls_finished_row(52, up, t0 - Duration::from_secs(10))
        },
    ]);

    let rows = recent_list_by_id(&rig).await;
    assert_eq!(rows[&50]["cacheAge"], json!("[0:30]"));
    assert_eq!(rows[&50]["cacheAgeFinal"], json!(true));
    assert_eq!(
        rows[&51]["cacheAge"],
        json!("-"),
        "pre-forward #51 stays '-'"
    );
    assert_eq!(rows[&51]["cacheAgeFinal"], json!(false));
    assert!(is_ticking_min_sec(
        rows[&52]["cacheAge"].as_str().unwrap_or("")
    ));

    let side = FinishedFlight {
        id: 53,
        title_refresh: true,
        last_flight: 52,
        ..cls_finished_row(53, up, t0 - Duration::from_secs(8))
    };
    rig.recorder.finished.append_row_for_test(side);
    let fwd53_active = Flight::new(54, t0 - Duration::from_secs(5));
    fwd53_active.set_conv_id("\u{0}cls|http://cls-up|k3.2-flash");
    fwd53_active.set_conv_anchor("classifier");
    fwd53_active.set_last_flight(53);
    fwd53_active.stage.store(STAGE_FORWARD, Ordering::SeqCst);
    rig.recorder.flights.register(fwd53_active);

    let after = recent_list_by_id(&rig).await;
    assert_eq!(
        after[&52]["cacheAge"],
        json!("[0:05]"),
        "#52 is frozen by forwarding active descendant #54 even though side row #53 sits between them"
    );
    assert_eq!(after[&52]["cacheAgeFinal"], json!(false));
    assert_eq!(after[&53]["cacheAge"], json!("-"));

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    let d: Value = serde_json::from_slice(&rec.body).expect("logData JSON");
    let live54 = d["flights"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == 54)
        .expect("in-flight #54");
    assert_eq!(
        live54["cacheAge"], after[&52]["cacheAge"],
        "handle_log_data and handle_recent_flights must show identical frozen bracket for the same chain"
    );
}

#[tokio::test]
async fn test_log_data_cache_age_skips_stageless_finished_parent() {
    let rig = new_rig();
    reset_stats(&rig);
    let t0 = SystemTime::now();
    let cls_ck = cls_conv_key("up|m");
    let t_ref = SystemTime::now();
    let t_p = t_ref.duration_since(UNIX_EPOCH).unwrap().as_nanos() as i64 - 30_000_000_000i64;
    rig.recorder.finished.replace_rows_for_test(vec![
        FinishedFlight {
            id: 60,
            route_reason: p429_recorder::ROUTE_CLASSIFIER,
            conv_key: cls_ck,
            stage: STAGE_ATTEMPT,
            status: 503,
            start: t0 - Duration::from_secs(30),
            forward_ns: 0,
            ..Default::default()
        },
        FinishedFlight {
            id: 58,
            route_reason: p429_recorder::ROUTE_CLASSIFIER,
            conv_key: cls_conv_key("up|m"),
            stage: STAGE_FORWARD,
            status: 200,
            start: t0 - Duration::from_secs(45),
            forward_ns: t_p,
            ..Default::default()
        },
    ]);
    let child = Flight::new(61, t0 - Duration::from_secs(5));
    child.set_conv_id("\u{0}cls|up|m");
    child.set_conv_anchor("classifier");
    child.set_last_flight(60);
    child.set_stage(STAGE_FORWARD);
    rig.recorder.flights.register(child);

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    let d: Value = serde_json::from_slice(&rec.body).expect("logData JSON");
    let f61 = d["flights"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == 61)
        .unwrap();
    assert!(
        f61["cacheAge"].as_str().unwrap_or("").starts_with('['),
        "classifier child refreshes and brackets its nearest actual cache-refreshing ancestor #58, skipping stageless #60, got {:?}",
        f61.get("cacheAge")
    );
}

#[tokio::test]
async fn test_recent_flights_sessionless_classifier_inflight_successor() {
    let rig = new_rig();
    reset_stats(&rig);
    let t0 = SystemTime::now();
    let up = "http://cls-up|k3.2-flash";

    rig.recorder
        .finished
        .replace_rows_for_test(vec![cls_finished_row(20, up, t0 - Duration::from_secs(30))]);

    let yellow = Flight::new(23, t0 - Duration::from_secs(2));
    yellow
        .route_reason
        .store(p429_recorder::ROUTE_CLASSIFIER, Ordering::SeqCst);
    yellow.set_upstream_key(up);
    yellow.set_conv_id("\u{0}cls|http://cls-up|k3.2-flash");
    yellow.set_conv_anchor("classifier");
    yellow.set_last_flight(20);
    yellow.stage.store(STAGE_ATTEMPT, Ordering::SeqCst);
    rig.recorder.flights.register(yellow);

    let live = recent_list_by_id(&rig).await;
    assert!(
        is_ticking_min_sec(live[&20]["cacheAge"].as_str().unwrap_or("")),
        "yellow-light classifier must not freeze previous row yet: {:?}",
        live[&20]
    );

    let fwd = Flight::new(21, t0 - Duration::from_secs(8));
    fwd.route_reason
        .store(p429_recorder::ROUTE_CLASSIFIER, Ordering::SeqCst);
    fwd.set_upstream_key(up);
    fwd.set_conv_id("\u{0}cls|http://cls-up|k3.2-flash");
    fwd.set_conv_anchor("classifier");
    fwd.set_last_flight(20);
    fwd.stage.store(STAGE_FORWARD, Ordering::SeqCst);
    rig.recorder.flights.register(fwd);

    let after = recent_list_by_id(&rig).await;
    assert_eq!(
        after[&20]["cacheAge"],
        json!("[0:22]"),
        "forwarding successor via last_flight freezes predecessor: {:?}",
        after[&20]
    );
    assert_eq!(after[&20]["cacheAgeFinal"], json!(false));

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    let d: Value = serde_json::from_slice(&rec.body).expect("logData JSON");
    let live21 = d["flights"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == 21)
        .expect("in-flight #21");
    assert_eq!(
        live21["cacheAge"],
        json!("[0:22]"),
        "in-flight classifier successor shows the same bracket as its predecessor, got {:?}",
        live21.get("cacheAge")
    );
}

#[tokio::test]
async fn test_recent_flights_sessionless_forwarded_timer_stays_unbracketed() {
    let rig = new_rig();
    reset_stats(&rig);
    let t0 = SystemTime::now();
    rig.recorder.finished.replace_rows_for_test(vec![
        FinishedFlight {
            id: 30,
            conv_key: String::new(),
            upstream_key: "up|m".to_string(),
            route_reason: p429_recorder::ROUTE_PATTERN,
            status: 200,
            stage: STAGE_FORWARD,
            start: t0 - Duration::from_secs(25),
            ..Default::default()
        },
        FinishedFlight {
            id: 32,
            conv_key: String::new(),
            upstream_key: "up|m".to_string(),
            route_reason: p429_recorder::ROUTE_PATTERN,
            status: 200,
            stage: STAGE_FORWARD,
            start: t0 - Duration::from_secs(5),
            ..Default::default()
        },
    ]);

    let rows = recent_list_by_id(&rig).await;
    for id in [30, 32] {
        let ca = rows[&id]["cacheAge"].as_str().unwrap_or("");
        assert!(
            is_ticking_min_sec(ca),
            "session-less forwarded row #{id} must tick m:ss, got {ca:?}"
        );
        assert_eq!(rows[&id]["cacheAgeFinal"], json!(false));
    }
}

// Ports internal/logview/api_test.go:410-485 (TestStreamLineageCacheFields).
#[tokio::test]
async fn test_stream_lineage_cache_fields() {
    let rig = new_rig();
    reset_stats(&rig);
    let live = Flight::new(7, UNIX_EPOCH);
    live.set_models("claude-x", "deepseek-flash");
    live.note_live_usage(10, 90, 5, 7, true);
    rig.recorder.flights.register(live);

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    let d: Value = serde_json::from_slice(&rec.body).expect("logData JSON");
    let flights = d["flights"].as_array().expect("flights array");
    assert_eq!(flights.len(), 1, "want 1 in-flight row, got {}", rec.text());
    let lf = &flights[0];
    assert_eq!(lf["id"], json!(7));
    assert_eq!(lf["realModel"], json!("deepseek-flash"));
    assert_eq!(lf["cacheRead"], json!(90));
    assert_eq!(lf["cacheCreation"], json!(5));
    assert_eq!(lf["inTokens"], json!(10));
    assert_eq!(lf["outTokens"], json!(7));

    rig.recorder
        .finished
        .replace_rows_for_test(vec![FinishedFlight {
            id: 1,
            conv_key: "s1|route:a".to_string(),
            start: SystemTime::now(),
            real_model: "deepseek-flash".to_string(),
            cache_read: 900,
            cache_creation: 100,
            in_tokens: 20,
            out_tokens: 30,
            ..Default::default()
        }]);
    let rf = call_handle(
        &rig.state,
        "GET",
        "/__recentflights",
        &[],
        &[],
        "127.0.0.1:1",
    )
    .await;
    let rd: Value = serde_json::from_slice(&rf.body).expect("recentflights JSON");
    let list = rd["list"].as_array().expect("list array");
    assert_eq!(list.len(), 1, "want 1 finished row, got {}", rf.text());
    let ff = &list[0];
    assert_eq!(ff["id"], json!(1));
    assert_eq!(ff["realModel"], json!("deepseek-flash"));
    assert_eq!(ff["cacheRead"], json!(900));
    assert_eq!(ff["cacheCreation"], json!(100));
    assert_eq!(ff["inTokens"], json!(20));
    assert_eq!(ff["outTokens"], json!(30));
}

// Ports internal/logview/api_test.go:486-585 (TestLineageHandlerSumsWholeSeries).
#[tokio::test]
async fn test_lineage_handler_sums_whole_series() {
    let rig = new_rig();
    reset_stats(&rig);

    let mut archive = Vec::new();
    for i in 1u64..=30 {
        archive.push(ArchivedLineage {
            id: i,
            last_flight: i - 1,
            real_model: "deepseek-flash".to_string(),
            cache_read: i as i64,
            cache_creation: 1,
            in_tokens: 2,
            out_tokens: 3,
            ..Default::default()
        });
    }
    rig.recorder
        .finished
        .replace_all_for_test(Vec::new(), archive);

    let live = Flight::new(31, UNIX_EPOCH);
    live.set_models("grok-4.6", "deepseek-flash");
    live.set_last_flight(30);
    live.note_live_usage(5, 100, 10, 7, true);
    rig.recorder.flights.register(live);

    let call = |id: &str| {
        let state = rig.state.clone();
        let path = format!("/__lineage?id={id}");
        async move {
            let r = router_call(state, "GET", &path, &[], &[], "127.0.0.1:1234").await;
            let v = if r.status == 200 {
                serde_json::from_slice(&r.body).expect("lineage JSON")
            } else {
                Value::Null
            };
            (r.status, v)
        }
    };

    let (code, d) = call("31").await;
    assert_eq!(code, 200, "status = {code}");
    assert_eq!(d["id"], json!(31));
    assert_eq!(d["count"], json!(31));
    let ids = d["ids"].as_array().expect("ids array");
    assert_eq!(ids.len(), 31);
    assert_eq!(ids[0], json!(1));
    assert_eq!(ids[30], json!(31));
    assert_eq!(
        ids.iter().map(|v| v.as_u64().unwrap()).collect::<Vec<_>>(),
        (1u64..=31).collect::<Vec<_>>()
    );
    assert_eq!(d["partial"], json!(false));
    assert_eq!(d["missing"], json!(0));
    let models = d["models"].as_array().expect("models array");
    assert_eq!(models.len(), 1);
    let m0 = &models[0];
    assert_eq!(m0["model"], json!("deepseek-flash"));
    assert_eq!(m0["cacheRead"], json!(565));
    assert_eq!(m0["cacheCreation"], json!(40));
    assert_eq!(m0["input"], json!(65));
    assert_eq!(m0["output"], json!(97));

    // Root row: its own series only, no partial flag.
    let (code, d) = call("1").await;
    assert_eq!(code, 200);
    assert_eq!(d["count"], json!(1));
    assert_eq!(d["partial"], json!(false));
    assert_eq!(d["ids"][0], json!(1));

    // A chain link missing from both the ring and the archive: ids up to the gap, partial names the gap.
    rig.recorder.finished.append_archive_row(ArchivedLineage {
        id: 500,
        last_flight: 499,
        real_model: "m".to_string(),
        ..Default::default()
    });
    let (code, d) = call("500").await;
    assert_eq!(code, 200);
    assert_eq!(d["partial"], json!(true));
    assert_eq!(d["missing"], json!(499));
    assert_eq!(d["count"], json!(1));
    assert_eq!(d["ids"], json!([500]));

    // Unknown id: empty chain, partial with the requested id as missing.
    let (code, d) = call("9999").await;
    assert_eq!(code, 200);
    assert_eq!(d["partial"], json!(true));
    assert_eq!(d["missing"], json!(9999));
    assert_eq!(d["ids"].as_array().map(Vec::len), Some(0));
    assert_eq!(d["models"].as_array().map(Vec::len), Some(0));

    let (code, _) = call("abc").await;
    assert_eq!(code, 400, "invalid id should be 400");
}

// Ports internal/logview/api_test.go:586-657 (TestLogDataConfigError).
#[tokio::test]
async fn test_log_data_config_error() {
    let rig = new_rig();
    rig.config
        .set_config_load_error(r#"work.json: lazyApply: json: unknown field "x""#);

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    let d: Value = serde_json::from_slice(&rec.body).expect("logData JSON");
    let cfg_err = d["configError"].as_str().unwrap_or("");
    assert!(!cfg_err.is_empty(), "configError must name the problem");
    assert_eq!(cfg_err, r#"work.json: lazyApply: json: unknown field "x""#);

    rig.config.set_config_load_error("");
    let rec2 = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    let body2 = rec2.text();
    assert!(
        !body2.contains("configError"),
        "a healthy config must not emit the field: {body2}"
    );
}

async fn hijack_dismiss_status(
    state: &p429_logview::LogviewState,
    method: &str,
    addr: &str,
) -> (u16, String) {
    let r = call_handle(state, method, "/__hijackdismiss", &[], &[], addr).await;
    (r.status, r.text())
}

// Ports internal/logview/api_test.go:658-675 (TestHijackDismissHandlerRefusesWithoutRisk).
#[tokio::test]
async fn test_hijack_dismiss_handler_refuses_without_risk() {
    let rig = new_rig();
    let state = &rig.state;

    let (code, body) = hijack_dismiss_status(state, "POST", "10.0.0.9:1").await;
    assert_eq!(code, 403, "non-local POST={code} want 403");
    assert_eq!(body, "forbidden (local only)\n");

    let (code, body) = hijack_dismiss_status(state, "GET", "127.0.0.1:1").await;
    assert_eq!(code, 405, "local GET={code} want 405");
    assert_eq!(body, "method not allowed\n");

    let (code, body) = hijack_dismiss_status(state, "POST", "127.0.0.1:1").await;
    assert_eq!(code, 409, "local POST without risk={code} want 409");
    assert_eq!(body, "no system-proxy note to dismiss\n");
    assert!(!rig.platform.proxy_hijack_dismissed());

    // Positive control: once risk is armed, local POST succeeds and dismisses.
    arm_proxy_hijack_risk(&rig.platform, "127.0.0.1:7890").await;
    assert!(rig.platform.proxy_hijack_risk());
    let (code, body) = hijack_dismiss_status(state, "POST", "127.0.0.1:1").await;
    assert_eq!(code, 200, "armed local POST={code} want 200 ({body})");
    assert_eq!(body, "{\"ok\":true}\n");
    assert!(rig.platform.proxy_hijack_dismissed());
}

#[tokio::test]
async fn test_recent_flights_cache_age_timeline_uses_forwarding_active_row() {
    let rig = new_rig();
    reset_stats(&rig);
    rig.recorder.finished.set_cap_only(3);
    let t0 = SystemTime::now();

    let cls_ck = cls_conv_key("up|m");
    let mk_row = |id: u64, stage: i32, secs: u64, last: u64, ck: String| FinishedFlight {
        id,
        conv_key: ck,
        last_flight: last,
        stage,
        status: 200,
        start: t0 - Duration::from_secs(secs),
        ..Default::default()
    };

    // #1 is a classifier row; an unrelated filler and a pre-forward classifier row (#2) sit around it.
    rig.recorder.finished.replace_rows_for_test(vec![
        mk_row(4, 3, 20, 0, "other|s".to_string()),
        mk_row(2, 2, 40, 1, cls_ck.clone()),
        mk_row(6, 3, 10, 0, "other|s".to_string()),
        mk_row(1, 3, 50, 0, cls_ck.clone()),
    ]);

    let live = Flight::new(9, t0 - Duration::from_secs(2));
    live.set_conv_id("\u{0}cls|up|m");
    live.set_conv_anchor("classifier");
    live.set_last_flight(2);
    live.stage.store(STAGE_FORWARD, Ordering::SeqCst);
    rig.recorder.flights.register(live);

    let rows = recent_list_by_id(&rig).await;
    assert_eq!(
        rows[&1]["cacheAge"],
        json!("[0:48]"),
        "#1 brackets the forwarding active classifier #9; stageless #2 never enters the timeline"
    );
    assert_eq!(rows[&1]["cacheAgeFinal"], json!(false));
    assert_eq!(rows[&2]["cacheAge"], json!("-"));
}

#[tokio::test]
async fn test_recent_flights_cache_age_finalized_freeze_does_not_revert() {
    let rig = new_rig();
    reset_stats(&rig);
    let t0 = SystemTime::now();
    let up = "http://cls-up|k3.2-flash";
    let now_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64;
    rig.recorder.finished.replace_rows_for_test(vec![
        FinishedFlight {
            forward_ns: now_ns - 100_000_000_000,
            ..cls_finished_row(1, up, t0 - Duration::from_secs(100))
        },
        FinishedFlight {
            last_flight: 1,
            forward_ns: now_ns - 40_000_000_000,
            ..cls_finished_row(3, up, t0 - Duration::from_secs(50))
        },
    ]);

    let r1 = recent_list_by_id(&rig).await;
    assert_eq!(r1[&1]["cacheAge"], json!("[1:00]"));
    assert_eq!(r1[&1]["cacheAgeFinal"], json!(true));

    let mid_active = Flight::new(2, t0 - Duration::from_secs(60));
    mid_active.set_conv_id("\u{0}cls|http://cls-up|k3.2-flash");
    mid_active.set_conv_anchor("classifier");
    mid_active.set_last_flight(1);
    mid_active
        .forward_ns
        .store(now_ns - 5_000_000_000, Ordering::SeqCst);
    mid_active.set_stage(STAGE_FORWARD);
    mid_active
        .forward_ns
        .store(now_ns - 5_000_000_000, Ordering::SeqCst);
    rig.recorder.flights.register(mid_active);

    let r2 = recent_list_by_id(&rig).await;
    assert_eq!(
        r2[&1]["cacheAge"],
        json!("[1:00]"),
        "already finalized [1:00] bracket must never change, got {}",
        r2[&1]["cacheAge"]
    );
    assert_eq!(r2[&1]["cacheAgeFinal"], json!(true));
}

#[tokio::test]
async fn test_cls_cache_age_slow_yellow_sibling_never_unfreezes_parent() {
    let rig = new_rig();
    reset_stats(&rig);
    let t0 = SystemTime::now();
    let up = "http://cls-up|k3.2-flash";
    let ck = cls_conv_key(up);

    let mk = |id: u64, secs_ago: i64, last: u64, stage: i32, fwd_ns: i64| FinishedFlight {
        id,
        route_reason: p429_recorder::ROUTE_CLASSIFIER,
        conv_key: ck.clone(),
        upstream_key: up.to_string(),
        start: t0 - Duration::from_secs(secs_ago.unsigned_abs()),
        last_flight: last,
        stage,
        forward_ns: fwd_ns,
        status: 200,
        ..Default::default()
    };

    // P (#1) started at t-10s and reached forward at T=100 (t-9s); M (#2) started at t-9s (last=1), still yellow (no forward);
    // C (#3) started at t-8s (last=2) and already forwarded at T=200 and archived.
    let now_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64;
    let t_p = now_ns - 9_000_000_000i64;
    let t_c = now_ns - 2_000_000_000i64;

    rig.recorder.finished.replace_rows_for_test(vec![
        mk(1, 10, 0, STAGE_FORWARD, t_p),
        mk(3, 8, 2, STAGE_FORWARD, t_c),
    ]);
    let m = Flight::new(2, t0 - Duration::from_secs(9));
    m.set_conv_id("\u{0}cls|http://cls-up|k3.2-flash");
    m.set_conv_anchor("classifier");
    m.set_last_flight(1);
    m.stage.store(STAGE_ATTEMPT, Ordering::SeqCst);
    rig.recorder.flights.register(m);

    let r1 = recent_list_by_id(&rig).await;
    let p_age1 = r1[&1]["cacheAge"].as_str().unwrap().to_string();
    assert_eq!(
        r1[&1]["cacheAgeFinal"],
        json!(true),
        "P frozen by C, cacheAgeFinal=true initially, got {p_age1}"
    );
    assert_eq!(
        p_age1, "[0:07]",
        "P bracket is C_fwd - P_fwd = 7s, got {p_age1}"
    );

    // Now M turns green (reaches forward 3s AFTER C): P's freeze must NEVER change, C freezes under M, live M shows C's bracket.
    let m_f = rig.recorder.flights.get(2).unwrap();
    m_f.set_stage(STAGE_FORWARD);
    m_f.forward_ns
        .store(t_c + 1_500_000_000i64, Ordering::SeqCst);

    for _ in 0..4 {
        let r2 = recent_list_by_id(&rig).await;
        assert_eq!(
            r2[&1]["cacheAge"],
            json!(p_age1),
            "P's bracket value must NEVER change once frozen, got {}",
            r2[&1]["cacheAge"]
        );
        assert_eq!(
            r2[&1]["cacheAgeFinal"],
            json!(true),
            "P's cacheAgeFinal must NEVER regress to false"
        );

        let rec = call_handle(
            &rig.state,
            "GET",
            "/__logs/data",
            &[],
            &[],
            "127.0.0.1:1234",
        )
        .await;
        let d: Value = serde_json::from_slice(&rec.body).unwrap();
        let live_m = d["flights"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == 2)
            .unwrap();
        assert_eq!(
            live_m["cacheAge"], r2[&3]["cacheAge"],
            "in-flight latest refresher M must show the exact bracket it freezes onto its predecessor C"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // M finishes and archives: P unchanged, C's value unchanged and final flips to true.
    let before_m_fin = recent_list_by_id(&rig).await;
    let c_bracket_before = before_m_fin[&3]["cacheAge"].as_str().unwrap().to_string();
    assert!(c_bracket_before.starts_with('['));
    let m_ref = rig.recorder.flights.get(2).unwrap();
    m_ref.set_stage(STAGE_FORWARD);
    m_ref
        .forward_ns
        .store(t_c + 1_500_000_000i64, Ordering::SeqCst);
    rig.recorder.finalize_flight(&m_ref);

    let r3 = recent_list_by_id(&rig).await;
    assert_eq!(r3[&1]["cacheAge"], json!(p_age1));
    assert_eq!(r3[&1]["cacheAgeFinal"], json!(true));
    assert_eq!(
        r3[&3]["cacheAge"],
        json!(c_bracket_before),
        "C's frozen bracket value stays identical after M archives"
    );
    assert_eq!(
        r3[&3]["cacheAgeFinal"],
        json!(true),
        "C becomes finalized once M archives"
    );
}

#[tokio::test]
async fn test_cls_cache_age_retry_stage_regression_keeps_timeline_position() {
    let rig = new_rig();
    reset_stats(&rig);
    let t0 = SystemTime::now();
    let up = "http://cls-retry|m";
    let ck = cls_conv_key(up);
    let now_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64;
    let t_p = now_ns - 100_000_000_000i64;
    let t_x = now_ns - 80_000_000_000i64;
    let t_c = now_ns - 50_000_000_000i64;
    let mk = |id: u64, last: u64, start_secs: u64, fwd_ns: i64| FinishedFlight {
        id,
        route_reason: p429_recorder::ROUTE_CLASSIFIER,
        conv_key: ck.clone(),
        upstream_key: up.to_string(),
        start: t0 - Duration::from_secs(start_secs),
        last_flight: last,
        stage: STAGE_FORWARD,
        forward_ns: fwd_ns,
        status: 200,
        ..Default::default()
    };
    rig.recorder
        .finished
        .replace_rows_for_test(vec![mk(1, 0, 110, t_p), mk(3, 2, 60, t_c)]);

    let x = Flight::new(2, t0 - Duration::from_secs(90));
    x.set_conv_id("\u{0}cls|http://cls-retry|m");
    x.set_conv_anchor("classifier");
    x.set_last_flight(1);
    x.forward_ns.store(t_x, Ordering::SeqCst);
    x.stage.store(STAGE_ATTEMPT, Ordering::SeqCst);
    rig.recorder.flights.register(x.clone());

    let r1 = recent_list_by_id(&rig).await;
    assert_eq!(
        r1[&1]["cacheAge"],
        json!("[0:20]"),
        "retrying successor #2 with forward_ns must stay in the refresh timeline"
    );
    assert_eq!(r1[&1]["cacheAgeFinal"], json!(false));

    x.set_stage(STAGE_FORWARD);
    let r2 = recent_list_by_id(&rig).await;
    assert_eq!(r2[&1]["cacheAge"], json!("[0:20]"));
    assert_eq!(r2[&1]["cacheAgeFinal"], json!(false));

    rig.recorder.finalize_flight(&x);
    let r3 = recent_list_by_id(&rig).await;
    assert_eq!(r3[&1]["cacheAge"], json!("[0:20]"));
    assert_eq!(r3[&1]["cacheAgeFinal"], json!(true));
}

#[tokio::test]
async fn test_cls_cache_age_trimming_successor_preserves_frozen_bracket() {
    let rig = new_rig();
    reset_stats(&rig);
    let t0 = SystemTime::now();
    let up = "http://cls-trim|m";
    let ck = cls_conv_key(up);
    let now_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64;
    let t_p = now_ns - 90_000_000_000i64;
    let t_m = now_ns - 60_000_000_000i64;
    let mk = |id: u64, last: u64, start_secs: u64, fwd_ns: i64| FinishedFlight {
        id,
        route_reason: p429_recorder::ROUTE_CLASSIFIER,
        conv_key: ck.clone(),
        upstream_key: up.to_string(),
        start: t0 - Duration::from_secs(start_secs),
        last_flight: last,
        stage: STAGE_FORWARD,
        forward_ns: fwd_ns,
        status: 200,
        ..Default::default()
    };
    // Archival order is #2 then #1 while refresh order is #1 then #2.
    rig.recorder
        .finished
        .replace_all_for_test(vec![mk(2, 1, 70, t_m), mk(1, 0, 100, t_p)], Vec::new());

    let r1 = recent_list_by_id(&rig).await;
    assert_eq!(r1[&1]["cacheAge"], json!("[0:30]"));
    assert_eq!(r1[&1]["cacheAgeFinal"], json!(true));

    rig.recorder.set_finished_cap(1);
    let ids: Vec<u64> = rig
        .recorder
        .finished
        .snapshot()
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(ids, vec![1], "cap=1 must evict successor #2 and keep #1");

    let r2 = recent_list_by_id(&rig).await;
    assert_eq!(
        r2[&1]["cacheAge"],
        json!("[0:30]"),
        "trimming an archived successor must never change a frozen bracket"
    );
    assert_eq!(r2[&1]["cacheAgeFinal"], json!(true));
}

#[tokio::test]
async fn test_lineage_late_link_after_trim_stays_single_linear_chain() {
    let rig = new_rig();
    reset_stats(&rig);
    let up = "http://cls-late|m";
    let b = rig.recorder.new_flight();
    b.route_reason
        .store(p429_recorder::ROUTE_CLASSIFIER, Ordering::SeqCst);
    rig.recorder.register(b.clone());

    let c = rig.recorder.new_flight();
    c.route_reason
        .store(p429_recorder::ROUTE_CLASSIFIER, Ordering::SeqCst);
    c.set_stage(STAGE_FORWARD);
    c.set_status(200);
    rig.recorder.register(c.clone());
    rig.recorder.link_classifier_chain(&c, up);
    rig.recorder.finalize_flight(&c);

    let d = rig.recorder.new_flight();
    d.route_reason
        .store(p429_recorder::ROUTE_CLASSIFIER, Ordering::SeqCst);
    d.set_stage(STAGE_FORWARD);
    d.set_status(200);
    rig.recorder.register(d.clone());
    rig.recorder.link_classifier_chain(&d, up);
    rig.recorder.finalize_flight(&d);

    rig.recorder.set_finished_cap(1);
    rig.recorder.set_finished_cap(15);

    b.set_stage(STAGE_FORWARD);
    b.set_status(200);
    rig.recorder.link_classifier_chain(&b, up);

    for id in 1u64..=3 {
        let rec = call_handle(
            &rig.state,
            "GET",
            &format!("/__lineage?id={id}"),
            &[],
            &[],
            "127.0.0.1:1234",
        )
        .await;
        let v: Value = serde_json::from_slice(&rec.body).expect("lineage JSON");
        let ids: Vec<u64> = v["ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_u64().unwrap())
            .collect();
        assert_eq!(
            ids,
            (1u64..=id).collect::<Vec<_>>(),
            "late link after trimming #2 must keep one linear chain for id {id}: {v}"
        );
        assert_eq!(v["partial"], json!(false));
    }
}

#[tokio::test]
async fn test_lineage_pre_forward_499_late_link_is_trim_independent() {
    let rig = new_rig();
    reset_stats(&rig);
    rig.recorder.finished.set_cap_only(15);
    let up = "http://cls-499-trim|m";
    let cls = |f: &Flight| {
        f.route_reason
            .store(p429_recorder::ROUTE_CLASSIFIER, Ordering::SeqCst);
    };

    let f = rig.recorder.new_flight();
    cls(&f);
    rig.recorder.register(f.clone());

    let c = rig.recorder.new_flight();
    cls(&c);
    rig.recorder.register(c.clone());
    c.set_stage(STAGE_ATTEMPT);
    c.set_status(499);
    rig.recorder.link_classifier_chain(&c, up);
    rig.recorder.finalize_flight(&c);

    let q = rig.recorder.new_flight();
    cls(&q);
    rig.recorder.register(q.clone());
    q.set_stage(STAGE_FORWARD);
    q.set_status(200);
    rig.recorder.link_classifier_chain(&q, up);
    rig.recorder.finalize_flight(&q);

    f.set_stage(STAGE_FORWARD);
    f.set_status(200);
    rig.recorder.link_classifier_chain(&f, up);
    rig.recorder.finalize_flight(&f);

    let lineage_ids = |id: u64| {
        let state = rig.state.clone();
        async move {
            let rec = call_handle(
                &state,
                "GET",
                &format!("/__lineage?id={id}"),
                &[],
                &[],
                "127.0.0.1:1234",
            )
            .await;
            let v: Value = serde_json::from_slice(&rec.body).expect("lineage JSON");
            let ids: Vec<u64> = v["ids"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_u64().unwrap())
                .collect();
            (ids, v)
        }
    };

    for (id, want) in [(1u64, vec![1u64]), (2, vec![1, 2]), (3, vec![1, 2, 3])] {
        let (ids, v) = lineage_ids(id).await;
        assert_eq!(ids, want, "before trim lineage {id}: {v}");
        assert_eq!(v["partial"], json!(false));
    }
    let rf = recent_list_by_id(&rig).await;
    assert_eq!(
        rf[&2]["last"],
        json!(1),
        "cleared 499 row last: {:?}",
        rf[&2]
    );
    assert_eq!(rf[&2]["cacheAge"], json!("-"));
    assert_eq!(rf[&3]["last"], json!(2));
    assert_eq!(rf[&1]["last"], json!(0));

    rig.recorder.set_finished_cap(1);
    assert_eq!(
        rig.recorder
            .finished
            .snapshot()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        vec![f.id],
        "cap=1 trims C and Q from the finished ring while the archive keeps them"
    );
    for (id, want) in [(1u64, vec![1u64]), (2, vec![1, 2]), (3, vec![1, 2, 3])] {
        let (ids, v) = lineage_ids(id).await;
        assert_eq!(ids, want, "after trim lineage {id}: {v}");
        assert_eq!(v["partial"], json!(false));
    }
}

#[tokio::test]
async fn test_cls_cache_age_duplicate_active_finished_row_deduplicated() {
    let rig = new_rig();
    reset_stats(&rig);
    let t0 = SystemTime::now();
    let up = "http://cls-dup|m";
    let now_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64;
    let t_p = now_ns - 10_000_000_000i64;
    let t_x = now_ns - 2_000_000_000i64;
    rig.recorder.finished.replace_rows_for_test(vec![
        FinishedFlight {
            forward_ns: t_p,
            ..cls_finished_row(1, up, t0 - Duration::from_secs(20))
        },
        FinishedFlight {
            last_flight: 1,
            forward_ns: t_x,
            ..cls_finished_row(2, up, t0 - Duration::from_secs(5))
        },
    ]);

    let dup = Flight::new(2, t0 - Duration::from_secs(5));
    dup.set_conv_id("\u{0}cls|http://cls-dup|m");
    dup.set_conv_anchor("classifier");
    dup.set_last_flight(1);
    dup.forward_ns.store(t_x, Ordering::SeqCst);
    dup.set_stage(STAGE_FORWARD);
    rig.recorder.flights.register(dup);

    let rows = recent_list_by_id(&rig).await;
    assert_eq!(rows[&1]["cacheAge"], json!("[0:08]"));
    assert_eq!(rows[&1]["cacheAgeFinal"], json!(true));
    let x_age = rows[&2]["cacheAge"].as_str().unwrap_or("");
    assert!(
        !x_age.starts_with('[') && is_ticking_min_sec(x_age),
        "duplicate active+finished #2 must not produce a [0:00] bracket, got {x_age:?}"
    );

    let rec = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    let d: Value = serde_json::from_slice(&rec.body).expect("logData JSON");
    let live = d["flights"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == 2)
        .expect("active #2");
    assert_eq!(
        live["cacheAge"].as_str().unwrap_or(""),
        x_age,
        "active duplicate must not show a different bracket than the finished row"
    );
}
