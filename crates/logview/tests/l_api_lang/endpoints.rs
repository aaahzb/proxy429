use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::SystemTime;

use crate::support::*;
use p429_logview::{LogviewState, LAZY_PREVIEW_PATH};
use p429_recorder::{FinishedFlight, Flight, HEAT_SLOTS};
use serde_json::json;

const LOCAL_ADDR: &str = "127.0.0.1:50000";

async fn rc(state: &Arc<LogviewState>, method: &str, path: &str, body: &[u8]) -> RespOut {
    router_call(state.clone(), method, path, &[], body, LOCAL_ADDR).await
}

async fn rc_json(state: &Arc<LogviewState>, method: &str, path: &str, body: &str) -> RespOut {
    router_call(
        state.clone(),
        method,
        path,
        &[("Content-Type", "application/json")],
        body.as_bytes(),
        LOCAL_ADDR,
    )
    .await
}

async fn assert_local_only(state: &Arc<LogviewState>, method: &str, path: &str, body: &[u8]) {
    let non_local = router_call(state.clone(), method, path, &[], body, "10.0.0.5:1234").await;
    assert_eq!(
        non_local.status,
        403,
        "non-local {method} {path} must be 403, got {} ({})",
        non_local.status,
        non_local.text()
    );
    assert_eq!(non_local.text(), "forbidden (local only)\n");
    assert_eq!(
        non_local.header("Content-Type").as_deref(),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(
        non_local.header("X-Content-Type-Options").as_deref(),
        Some("nosniff")
    );

    let no_connect_info = router_call(state.clone(), method, path, &[], body, "").await;
    assert_eq!(
        no_connect_info.status, 403,
        "missing ConnectInfo {method} {path} must be 403"
    );
    assert_eq!(no_connect_info.text(), "forbidden (local only)\n");
}

fn assert_json_ok_headers(r: &RespOut, no_store: bool) {
    assert_eq!(r.status, 200, "status={} body={}", r.status, r.text());
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("application/json; charset=utf-8")
    );
    if no_store {
        assert_eq!(r.header("Cache-Control").as_deref(), Some("no-store"));
    } else {
        assert_eq!(
            r.header("Cache-Control"),
            None,
            "no Cache-Control on {}",
            r.text()
        );
    }
}

fn assert_text_200_headers(r: &RespOut, side: &str) {
    assert_eq!(r.status, 200, "status={} body={}", r.status, r.text());
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(r.header("Cache-Control").as_deref(), Some("no-store"));
    assert_eq!(r.header("X-Proxy429-Side").as_deref(), Some(side));
}

// endpoint::GET /__config — Go logview.go:96-101 (POST -> ConfigPostHandler, any other method -> configGetHandler),
// config.go:16-35 (configGetHandler fields path/content/exists, Content-Type + Cache-Control: no-store).
#[tokio::test]
async fn endpoint_get_config_contract() {
    let rig = new_rig();
    let cur = rig.config.current_config_path();
    let content = "{\n  \"upstream\": \"http://127.0.0.1:9\"\n}\n";
    std::fs::write(&cur, content.as_bytes()).unwrap();

    let r = rc(&rig.state, "GET", "/__config", b"").await;
    assert_json_ok_headers(&r, true);
    assert!(r.text().ends_with('\n'));
    let j = r.json();
    assert_eq!(j["exists"], json!(true));
    assert_eq!(j["content"], json!(content));
    assert_eq!(j["path"], json!(cur.to_string_lossy().into_owned()));

    // Missing file branch: exists=false, content="", still 200 with no-store.
    let missing = rig.temp.path().join("missing-config.json");
    rig.config.set_current_path(&missing);
    let rm = rc(&rig.state, "GET", "/__config", b"").await;
    assert_json_ok_headers(&rm, true);
    let jm = rm.json();
    assert_eq!(jm["exists"], json!(false));
    assert_eq!(jm["content"], json!(""));
    assert_eq!(jm["path"], json!(missing.to_string_lossy().into_owned()));

    // Method rule (logview.go:97): any non-POST method routes to configGetHandler.
    std::fs::write(&missing, content.as_bytes()).unwrap();
    for method in ["PUT", "DELETE", "PATCH"] {
        let other = rc(&rig.state, method, "/__config", br#"{"ignored":1}"#).await;
        assert_json_ok_headers(&other, true);
        assert_eq!(other.json()["exists"], json!(true));
        assert_eq!(other.json()["content"], json!(content));
    }

    assert_local_only(&rig.state, "GET", "/__config", b"").await;
}

// endpoint::GET /__flight — Go status.go:290-366 (FlightHandler), internal/proxy/dualside_test.go:73-179,
// internal/proxy/flight_content_test.go:120-171, pickFlightSide up/down fallback (status.go:277-288).
#[tokio::test]
async fn endpoint_get_flight_contract() {
    let rig = new_rig();
    rig.recorder.full_store.store(true, Ordering::SeqCst);

    let dual = Flight::new(1, SystemTime::now());
    dual.set_req_body(br#"{"up":1}"#);
    dual.set_req_down(br#"{"down":1}"#);
    dual.append_content(b"UP-SSE");
    dual.append_content_down(b"DOWN-JSON");
    rig.recorder.register(dual.clone());

    let up_only = Flight::new(2, SystemTime::now());
    up_only.set_req_body(br#"{"up":2}"#);
    up_only.append_content(b"UP-ONLY");
    rig.recorder.register(up_only.clone());

    let down_only = Flight::new(3, SystemTime::now());
    down_only.append_content_down(b"DOWN-ONLY");
    rig.recorder.register(down_only.clone());

    let cases = [
        (1u64, "", false, "up", "UP-SSE"),
        (1, "up", false, "up", "UP-SSE"),
        (1, "down", false, "down", "DOWN-JSON"),
        (2, "", false, "up", "UP-ONLY"),
        (2, "down", false, "up", "UP-ONLY"),
        (3, "up", false, "down", "DOWN-ONLY"),
        (1, "down", true, "down", "DOWN-JSON"),
        (1, "up", true, "up", "UP-SSE"),
        (2, "down", true, "up", "UP-ONLY"),
    ];
    for (id, side, full, want_side, want_body) in cases {
        let mut url = format!("/__flight?id={id}");
        if full {
            url.push_str("&full=1");
        }
        if !side.is_empty() {
            url.push_str(&format!("&side={side}"));
        }
        let r = rc(&rig.state, "GET", &url, b"").await;
        assert_text_200_headers(&r, want_side);
        assert_eq!(
            r.text(),
            want_body,
            "case id={id} side={side} full={full} body mismatch"
        );
    }

    // Archive both dual and upOnly to finished: side/fallback rules stay identical (dualside_test.go:132-146).
    rig.recorder.add_finished(&dual);
    rig.recorder.add_finished(&up_only);
    rig.recorder.flights.unregister(1);
    rig.recorder.flights.unregister(2);

    let r = rc(&rig.state, "GET", "/__flight?id=1&side=down", b"").await;
    assert_text_200_headers(&r, "down");
    assert_eq!(r.body, b"DOWN-JSON");

    let r = rc(&rig.state, "GET", "/__flight?id=2&side=down", b"").await;
    assert_text_200_headers(&r, "up");
    assert_eq!(r.body, b"UP-ONLY");

    let r = rc(&rig.state, "GET", "/__flight?id=1&full=1&side=down", b"").await;
    assert_text_200_headers(&r, "down");
    assert_eq!(r.body, b"DOWN-JSON");

    // Error branches and method rule.
    for bad in ["/__flight?id=abc", "/__flight", "/__flight?id=-1"] {
        let r = rc(&rig.state, "GET", bad, b"").await;
        assert_eq!(r.status, 400, "{bad} must be 400");
        assert_eq!(r.text(), "invalid id\n");
        assert_eq!(
            r.header("Content-Type").as_deref(),
            Some("text/plain; charset=utf-8")
        );
    }
    let r404 = rc(&rig.state, "GET", "/__flight?id=999999", b"").await;
    assert_eq!(r404.status, 404);
    assert_eq!(r404.text(), "stream already finished or does not exist\n");

    let no_content = Flight::new(4, SystemTime::now());
    rig.recorder.register(no_content);
    let r_nf = rc(&rig.state, "GET", "/__flight?id=4&full=1", b"").await;
    assert_eq!(r_nf.status, 404);
    assert_eq!(r_nf.text(), "no full output recorded for this stream\n");

    rig.recorder.full_store.store(false, Ordering::SeqCst);
    let r_off = rc(&rig.state, "GET", "/__flight?id=3&full=1", b"").await;
    assert_eq!(r_off.status, 403);
    assert_eq!(r_off.text(), "full store is off\n");
    rig.recorder.full_store.store(true, Ordering::SeqCst);

    // status.go:290 has no method check: non-GET methods are served too.
    let post = rc(&rig.state, "POST", "/__flight?id=3&side=down", b"").await;
    assert_text_200_headers(&post, "down");
    assert_eq!(post.text(), "DOWN-ONLY");

    assert_local_only(&rig.state, "GET", "/__flight?id=3", b"").await;
}

// endpoint::GET /__flightreq — Go status.go:369-407 (FlightReqHandler),
// internal/proxy/flight_content_test.go:51-99, internal/proxy/dualside_test.go:51-68,123-131.
#[tokio::test]
async fn endpoint_get_flightreq_contract() {
    let rig = new_rig();
    let want = r#"{"model":"x","messages":[{"role":"user","content":"你好"}]}"#;

    let in_flight = Flight::new(11, SystemTime::now());
    in_flight.set_req_body(want.as_bytes());
    in_flight.set_req_down(br#"{"down":"orig"}"#);
    rig.recorder.register(in_flight.clone());

    let r = rc(&rig.state, "GET", "/__flightreq?id=11", b"").await;
    assert_text_200_headers(&r, "up");
    assert_eq!(r.body, want.as_bytes(), "verbatim request body bytes");

    let rd = rc(&rig.state, "GET", "/__flightreq?id=11&side=down", b"").await;
    assert_text_200_headers(&rd, "down");
    assert_eq!(rd.body, br#"{"down":"orig"}"#);

    let up_only = Flight::new(12, SystemTime::now());
    up_only.set_req_body(br#"{"up":2}"#);
    rig.recorder.register(up_only);
    let r_fb = rc(&rig.state, "GET", "/__flightreq?id=12&side=down", b"").await;
    assert_text_200_headers(&r_fb, "up");
    assert_eq!(r_fb.body, br#"{"up":2}"#);

    // After archiving to finished, body remains queryable (flight_content_test.go:82-91).
    rig.recorder.add_finished(&in_flight);
    rig.recorder.flights.unregister(11);
    let r_fin = rc(&rig.state, "GET", "/__flightreq?id=11", b"").await;
    assert_text_200_headers(&r_fin, "up");
    assert_eq!(r_fin.body, want.as_bytes());

    let r_fin_down = rc(&rig.state, "GET", "/__flightreq?id=11&side=down", b"").await;
    assert_text_200_headers(&r_fin_down, "down");
    assert_eq!(r_fin_down.body, br#"{"down":"orig"}"#);

    // Unknown id, missing id, invalid id, flight with no recorded request body.
    for unknown in ["/__flightreq?id=999999", "/__flightreq"] {
        let r = rc(&rig.state, "GET", unknown, b"").await;
        assert_eq!(
            r.status,
            if unknown.ends_with("999999") {
                404
            } else {
                400
            }
        );
    }
    let r_404 = rc(&rig.state, "GET", "/__flightreq?id=999999", b"").await;
    assert_eq!(r_404.status, 404);
    assert_eq!(
        r_404.text(),
        "stream does not exist or no request body recorded\n"
    );

    let r_bad = rc(&rig.state, "GET", "/__flightreq?id=abc", b"").await;
    assert_eq!(r_bad.status, 400);
    assert_eq!(r_bad.text(), "invalid id\n");

    let empty_f = Flight::new(13, SystemTime::now());
    rig.recorder.register(empty_f);
    let r_empty = rc(&rig.state, "GET", "/__flightreq?id=13", b"").await;
    assert_eq!(r_empty.status, 404);
    assert_eq!(
        r_empty.text(),
        "stream does not exist or no request body recorded\n"
    );

    // status.go:369 has no method check.
    let post = rc(&rig.state, "POST", "/__flightreq?id=12", b"").await;
    assert_text_200_headers(&post, "up");
    assert_eq!(post.body, br#"{"up":2}"#);

    assert_local_only(&rig.state, "GET", "/__flightreq?id=12", b"").await;
}

// endpoint::GET /__lineage — Go status.go:575-670 (LineageHandler).
#[tokio::test]
async fn endpoint_get_lineage_contract() {
    let rig = new_rig();
    rig.recorder.finished.replace_rows_for_test(vec![
        FinishedFlight {
            id: 1,
            real_model: "m1".to_string(),
            cache_read: 10,
            cache_creation: 2,
            in_tokens: 3,
            out_tokens: 4,
            ..Default::default()
        },
        FinishedFlight {
            id: 2,
            last_flight: 1,
            real_model: "m1".to_string(),
            cache_read: 20,
            cache_creation: 5,
            in_tokens: 6,
            out_tokens: 8,
            ..Default::default()
        },
    ]);
    let live = Flight::new(3, SystemTime::now());
    live.set_models("ignored-orig", "m2");
    live.set_last_flight(2);
    live.note_live_usage(5, 15, 3, 7, true);
    rig.recorder.register(live);

    let r = rc(&rig.state, "GET", "/__lineage?id=3", b"").await;
    assert_json_ok_headers(&r, true);
    let j = r.json();
    assert_eq!(j["id"], json!(3));
    assert_eq!(j["ids"], json!([1, 2, 3]));
    assert_eq!(j["count"], json!(3));
    assert_eq!(j["partial"], json!(false));
    assert_eq!(j["missing"], json!(0));
    assert_eq!(
        j["models"],
        json!([
            {"model": "m1", "cacheRead": 30, "cacheCreation": 7, "input": 9, "output": 12},
            {"model": "m2", "cacheRead": 15, "cacheCreation": 3, "input": 5, "output": 7}
        ])
    );

    let r2 = rc(&rig.state, "GET", "/__lineage?id=2", b"").await;
    assert_json_ok_headers(&r2, true);
    let j2 = r2.json();
    assert_eq!(j2["count"], json!(2));
    assert_eq!(j2["ids"], json!([1, 2]));
    assert_eq!(
        j2["models"],
        json!([{"model": "m1", "cacheRead": 30, "cacheCreation": 7, "input": 9, "output": 12}])
    );

    for bad in ["/__lineage?id=abc", "/__lineage?id=0", "/__lineage"] {
        let rb = rc(&rig.state, "GET", bad, b"").await;
        assert_eq!(rb.status, 400, "{bad} must be 400");
        assert_eq!(rb.text(), "bad id\n");
    }

    // status.go:575 has no method check.
    let post = rc(&rig.state, "POST", "/__lineage?id=1", b"").await;
    assert_json_ok_headers(&post, true);
    assert_eq!(post.json()["count"], json!(1));

    assert_local_only(&rig.state, "GET", "/__lineage?id=3", b"").await;
}

// endpoint::GET /__logs — Go logview.go:128-145 (logViewerHandler: HTML, no-store, __DOC_BODY__ and __VERSION__ substituted).
#[tokio::test]
async fn endpoint_get_logs_contract() {
    let rig = new_rig();
    rig.set_version("release v2026.10.12.1");

    rig.platform.apply_ui_lang("zh");
    let r_zh = rc(&rig.state, "GET", "/__logs", b"").await;
    assert_eq!(r_zh.status, 200);
    assert_eq!(
        r_zh.header("Content-Type").as_deref(),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(r_zh.header("Cache-Control").as_deref(), Some("no-store"));
    let zh_body = r_zh.text();
    assert!(zh_body.contains(r#"<html lang="zh">"#));
    assert!(
        zh_body.contains(r#"<section class="docSec" id="doc-quickstart" data-group="开始使用">"#)
    );
    assert!(zh_body.contains(">release v2026.10.12.1<"));
    assert!(!zh_body.contains("__DOC_BODY__"));
    assert!(!zh_body.contains("__VERSION__"));

    rig.platform.apply_ui_lang("en");
    let r_en = rc(&rig.state, "GET", "/__logs", b"").await;
    assert_eq!(r_en.status, 200);
    assert_eq!(
        r_en.header("Content-Type").as_deref(),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(r_en.header("Cache-Control").as_deref(), Some("no-store"));
    let en_body = r_en.text();
    assert!(en_body.contains(r#"<html lang="en">"#));
    assert!(en_body.contains("<title>Proxy429 Console</title>"));
    assert!(en_body.contains(">release v2026.10.12.1<"));
    assert!(!en_body.contains("__DOC_BODY__"));
    assert!(!en_body.contains("__VERSION__"));

    // logview.go:128 has no method check.
    let post = rc(&rig.state, "POST", "/__logs", b"").await;
    assert_eq!(post.status, 200);
    assert!(post.text().contains(r#"<html lang="en">"#));

    assert_local_only(&rig.state, "GET", "/__logs", b"").await;
}

// endpoint::GET /__logs/data — Go status.go LogDataHandler (JSON no-store, nil/empty slice contract, live fields).
#[tokio::test]
async fn endpoint_get_logs_data_contract() {
    let rig = new_rig();
    let r = rc(&rig.state, "GET", "/__logs/data", b"").await;
    assert_json_ok_headers(&r, true);
    let d = r.json();
    assert_eq!(d["version"], json!("v1.2.3-test"));
    assert_eq!(d["currentCfg"], json!("config.json"));
    assert!(d["lines"].is_null(), "empty LogRing.Window -> null lines");
    assert!(d["modelStats"].is_null(), "empty modelStats -> null");
    assert!(d["cacheObs"].is_null(), "empty cacheObs -> null");
    assert_eq!(d["flights"], json!([]), "empty flights normalized to []");
    assert_eq!(d["heat"].as_array().map(Vec::len), Some(HEAT_SLOTS));
    assert_eq!(d["active"], json!(0));
    assert_eq!(d["finishedCap"], json!(rig.recorder.finished.cap_value()));

    rig.recorder.logs.append("hello console line 1\n");
    rig.recorder.logs.append("hello console line 2\n");
    rig.recorder.stats.with_inner_mut(|g| {
        g.active = 3;
        g.cache_read = 42;
    });
    let r2 = rc(&rig.state, "GET", "/__logs/data", b"").await;
    assert_json_ok_headers(&r2, true);
    let d2 = r2.json();
    assert_eq!(
        d2["lines"],
        json!(["hello console line 1\n", "hello console line 2\n"])
    );
    assert_eq!(d2["active"], json!(3));
    assert_eq!(d2["cacheRead"], json!(42));

    // status.go LogDataHandler has no method check.
    let post = rc(&rig.state, "POST", "/__logs/data", b"").await;
    assert_json_ok_headers(&post, true);
    assert_eq!(post.json()["version"], json!("v1.2.3-test"));

    assert_local_only(&rig.state, "GET", "/__logs/data", b"").await;
}

// endpoint::GET /__recentflights — Go status.go RecentFlightsHandler (JSON no-store, newest-first list).
#[tokio::test]
async fn endpoint_get_recentflights_contract() {
    let rig = new_rig();
    let r = rc(&rig.state, "GET", "/__recentflights", b"").await;
    assert_json_ok_headers(&r, true);
    assert_eq!(r.text(), "{\"list\":[]}\n");

    rig.recorder.finished.replace_rows_for_test(vec![
        FinishedFlight {
            id: 1,
            model: "first".to_string(),
            status: 200,
            ..Default::default()
        },
        FinishedFlight {
            id: 2,
            model: "second".to_string(),
            status: 429,
            no_stop: true,
            ..Default::default()
        },
    ]);
    let r2 = rc(&rig.state, "GET", "/__recentflights", b"").await;
    assert_json_ok_headers(&r2, true);
    let list = r2.json()["list"].as_array().unwrap().clone();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["id"], json!(2));
    assert_eq!(list[0]["model"], json!("second"));
    assert_eq!(list[0]["status"], json!(429));
    assert_eq!(list[0]["noStop"], json!(true));
    assert_eq!(list[1]["id"], json!(1));
    assert_eq!(list[1]["model"], json!("first"));
    assert_eq!(list[1]["noStop"], json!(false));

    // status.go RecentFlightsHandler has no method check.
    let post = rc(&rig.state, "POST", "/__recentflights", b"").await;
    assert_json_ok_headers(&post, true);
    assert_eq!(post.json()["list"].as_array().map(Vec::len), Some(2));

    assert_local_only(&rig.state, "GET", "/__recentflights", b"").await;
}

// endpoint::GET /__uilang — Go logview.go:153-189 (GET branch returns lang/ok/source, Content-Type only).
#[tokio::test]
async fn endpoint_get_uilang_contract() {
    let rig = new_rig();
    let r0 = rc(&rig.state, "GET", "/__uilang", b"").await;
    assert_json_ok_headers(&r0, false);
    assert_eq!(
        r0.text(),
        "{\"lang\":\"en\",\"ok\":true,\"source\":\"system\"}\n"
    );

    let w = rc_json(&rig.state, "POST", "/__uilang", r#"{"lang":"zh"}"#).await;
    assert_eq!(w.status, 200);
    let r1 = rc(&rig.state, "GET", "/__uilang", b"").await;
    assert_json_ok_headers(&r1, false);
    assert_eq!(
        r1.text(),
        "{\"lang\":\"zh\",\"ok\":true,\"source\":\"program\"}\n"
    );

    let w_empty = rc_json(&rig.state, "POST", "/__uilang", r#"{"lang":""}"#).await;
    assert_eq!(w_empty.status, 200);
    let r2 = rc(&rig.state, "GET", "/__uilang", b"").await;
    assert_json_ok_headers(&r2, false);
    assert_eq!(
        r2.text(),
        "{\"lang\":\"en\",\"ok\":true,\"source\":\"system\"}\n"
    );

    // Non-GET non-POST -> 405 method not allowed (logview.go:166-168).
    let r_put = rc(&rig.state, "PUT", "/__uilang", br#"{"lang":"en"}"#).await;
    assert_eq!(r_put.status, 405);
    assert_eq!(r_put.text(), "method not allowed\n");

    assert_local_only(&rig.state, "GET", "/__uilang", b"").await;
}

// endpoint::POST /__clearlogs — Go status.go:258-270 (clearLogsHandler).
#[tokio::test]
async fn endpoint_post_clearlogs_contract() {
    let rig = new_rig();
    rig.recorder.logs.append("to be cleared 1\n");
    rig.recorder.logs.append("to be cleared 2\n");
    assert!(rig.recorder.logs.len() >= 2);

    let r = rc(&rig.state, "POST", "/__clearlogs", b"").await;
    assert_json_ok_headers(&r, false);
    assert_eq!(r.text(), "{\"ok\":true}\n");
    assert_eq!(rig.recorder.logs.len(), 0);
    assert!(rig
        .recorder
        .logs
        .window(0, p429_recorder::MAX_LOG_BUF)
        .is_empty());
    assert!(rc(&rig.state, "GET", "/__logs/data", b"").await.json()["lines"].is_null());

    // Refill and verify non-POST and non-local callers do NOT clear the ring.
    rig.recorder.logs.append("keep me\n");
    for method in ["GET", "PUT", "DELETE"] {
        let rm = rc(&rig.state, method, "/__clearlogs", b"").await;
        assert_eq!(rm.status, 405);
        assert_eq!(rm.text(), "method not allowed\n");
        assert_eq!(
            rm.header("Content-Type").as_deref(),
            Some("text/plain; charset=utf-8")
        );
    }
    assert_local_only(&rig.state, "POST", "/__clearlogs", b"").await;
    assert_eq!(
        rig.recorder.logs.window(0, p429_recorder::MAX_LOG_BUF),
        vec!["keep me\n".to_string()]
    );
}

// endpoint::POST /__config — Go logview.go:96-101 and config.go:40-81 (ConfigPostHandler),
// internal/proxy/tray_test.go:261-330 (tray callback rules + removed key rejection without touching disk).
#[tokio::test]
async fn endpoint_post_config_contract() {
    let rig = new_rig();
    let cur = rig.config.current_config_path();
    let good = br#"{"upstream":"http://127.0.0.1:1"}"#;

    // Existing file: saves raw bytes, reloads once, no tray notification, no Cache-Control.
    let r1 = router_call(
        rig.state.clone(),
        "POST",
        "/__config",
        &[("Content-Type", "application/json")],
        good,
        LOCAL_ADDR,
    )
    .await;
    assert_json_ok_headers(&r1, false);
    assert_eq!(r1.text(), "{\"ok\":true}\n");
    assert_eq!(std::fs::read(&cur).unwrap(), good);
    assert_eq!(rig.reload_call_count(), 1);
    assert_eq!(rig.tray_changed_call_count(), 0);

    // Removed key rejected with config_key_notice_en message, file never written, no reload.
    let before_removed = std::fs::read(&cur).unwrap();
    let bad_removed = br#"{"upstream":"http://127.0.0.1:1","translateNone2Low":true}"#;
    let rr = router_call(
        rig.state.clone(),
        "POST",
        "/__config",
        &[],
        bad_removed,
        LOCAL_ADDR,
    )
    .await;
    assert_eq!(rr.status, 400);
    assert_eq!(
        rr.header("Content-Type").as_deref(),
        Some("text/plain; charset=utf-8")
    );
    let body = rr.text();
    assert!(
        body.contains(r#"config key "translateNone2Low" was removed"#),
        "{body}"
    );
    assert!(body.contains("convertOff2Low"), "{body}");
    assert_eq!(
        body,
        format!(
            "invalid config; not saved: {}\n",
            p429_config::config_key_notice_en("translateNone2Low")
        )
    );
    assert_eq!(std::fs::read(&cur).unwrap(), before_removed);
    assert_eq!(rig.reload_call_count(), 1);

    // Invalid JSON syntax -> 400 "invalid config; not saved: ...\n", file untouched.
    let rj = rc(&rig.state, "POST", "/__config", br#"{"upstream":"#).await;
    assert_eq!(rj.status, 400);
    assert!(
        rj.text().starts_with("invalid config; not saved: "),
        "{}",
        rj.text()
    );
    assert!(rj.text().ends_with('\n'));
    assert_eq!(std::fs::read(&cur).unwrap(), before_removed);
    assert_eq!(rig.reload_call_count(), 1);

    // Reload failure after successful write -> 500 "saved but reload failed: ...\n", file written, tray not called.
    rig.set_reload_err(Some("boom".to_string()));
    let good2 = br#"{"upstream":"http://127.0.0.1:2"}"#;
    let rerr = rc(&rig.state, "POST", "/__config", good2).await;
    assert_eq!(rerr.status, 500);
    assert_eq!(rerr.text(), "saved but reload failed: boom\n");
    assert_eq!(std::fs::read(&cur).unwrap(), good2);
    assert_eq!(rig.reload_call_count(), 2);
    assert_eq!(rig.tray_changed_call_count(), 0);
    rig.set_reload_err(None);

    // Missing target file -> creating it triggers tray_cfg_changed once (tray_test.go:281-292).
    let created = rig.temp.path().join("created-by-post.json");
    assert!(!created.exists());
    rig.config.set_current_path(&created);
    let rc_new = rc(&rig.state, "POST", "/__config", good).await;
    assert_json_ok_headers(&rc_new, false);
    assert_eq!(rc_new.text(), "{\"ok\":true}\n");
    assert_eq!(std::fs::read(&created).unwrap(), good);
    assert_eq!(rig.tray_changed_call_count(), 1);
    assert_eq!(rig.reload_call_count(), 3);

    // Non-POST method on /__config dispatches to configGetHandler (logview.go:97-100) and never writes body.
    let r_put = rc(
        &rig.state,
        "PUT",
        "/__config",
        br#"{"upstream":"http://other"}"#,
    )
    .await;
    assert_json_ok_headers(&r_put, true);
    assert_eq!(r_put.json()["exists"], json!(true));
    assert_eq!(std::fs::read(&created).unwrap(), good);
    assert_eq!(rig.reload_call_count(), 3);

    assert_local_only(&rig.state, "POST", "/__config", good).await;
    assert_eq!(std::fs::read(&created).unwrap(), good);
}

// endpoint::POST /__finishedcap — Go status.go:679-708 (finishedCapHandler).
#[tokio::test]
async fn endpoint_post_finishedcap_contract() {
    let rig = new_rig();
    for i in 1u64..=5 {
        rig.recorder.finished.append_row_for_test(FinishedFlight {
            id: i,
            ..Default::default()
        });
    }

    let r = rc_json(&rig.state, "POST", "/__finishedcap", r#"{"n":2}"#).await;
    assert_json_ok_headers(&r, false);
    assert_eq!(r.text(), "{\"n\":2,\"ok\":true}\n");
    assert_eq!(rig.recorder.finished.cap_value(), 2);
    let kept: Vec<u64> = rig
        .recorder
        .finished
        .snapshot()
        .iter()
        .map(|ff| ff.id)
        .collect();
    assert_eq!(kept, vec![4, 5], "TrimFinishedLocked keeps newest N rows");

    let r_hi = rc_json(&rig.state, "POST", "/__finishedcap", r#"{"n":500}"#).await;
    assert_json_ok_headers(&r_hi, false);
    assert_eq!(r_hi.text(), "{\"n\":200,\"ok\":true}\n");
    assert_eq!(rig.recorder.finished.cap_value(), 200);

    let r_lo = rc_json(&rig.state, "POST", "/__finishedcap", r#"{"n":-5}"#).await;
    assert_json_ok_headers(&r_lo, false);
    assert_eq!(r_lo.text(), "{\"n\":0,\"ok\":true}\n");
    assert_eq!(rig.recorder.finished.cap_value(), 0);

    let r_frac = rc_json(&rig.state, "POST", "/__finishedcap", r#"{"n":1.5}"#).await;
    assert_eq!(r_frac.status, 400);
    assert_eq!(
        r_frac.text(),
        "invalid JSON: json: cannot unmarshal number 1.5 into Go struct field .n of type int\n"
    );

    let r_str = rc_json(&rig.state, "POST", "/__finishedcap", r#"{"n":"5"}"#).await;
    assert_eq!(r_str.status, 400);
    assert_eq!(
        r_str.text(),
        "invalid JSON: json: cannot unmarshal string into Go struct field .n of type int\n"
    );

    let r_eof = rc(&rig.state, "POST", "/__finishedcap", b"").await;
    assert_eq!(r_eof.status, 400);
    assert_eq!(r_eof.text(), "invalid JSON: EOF\n");

    let r_get = rc(&rig.state, "GET", "/__finishedcap", b"").await;
    assert_eq!(r_get.status, 405);
    assert_eq!(r_get.text(), "method not allowed\n");

    assert_local_only(&rig.state, "POST", "/__finishedcap", br#"{"n":10}"#).await;
}

// endpoint::POST /__hijackdismiss — Go status.go:714-731 (hijackDismissHandler) and api_test.go:658-675.
#[tokio::test]
async fn endpoint_post_hijackdismiss_contract() {
    let rig = new_rig();

    let r_get = rc(&rig.state, "GET", "/__hijackdismiss", b"").await;
    assert_eq!(r_get.status, 405);
    assert_eq!(r_get.text(), "method not allowed\n");

    assert_local_only(&rig.state, "POST", "/__hijackdismiss", b"").await;

    let r_none = rc(&rig.state, "POST", "/__hijackdismiss", b"").await;
    assert_eq!(r_none.status, 409);
    assert_eq!(r_none.text(), "no system-proxy note to dismiss\n");
    assert_eq!(
        r_none.header("Content-Type").as_deref(),
        Some("text/plain; charset=utf-8")
    );
    assert!(!rig.platform.proxy_hijack_dismissed());

    arm_proxy_hijack_risk(&rig.platform, "127.0.0.1:7890").await;
    assert!(rig.platform.proxy_hijack_risk());
    let ld = rc(&rig.state, "GET", "/__logs/data", b"").await.json();
    assert_eq!(ld["hijackRisk"], json!(true));
    assert_eq!(ld["hijackDetail"], json!("127.0.0.1:7890"));

    let r_ok = rc(&rig.state, "POST", "/__hijackdismiss", b"").await;
    assert_json_ok_headers(&r_ok, false);
    assert_eq!(r_ok.text(), "{\"ok\":true}\n");
    assert!(rig.platform.proxy_hijack_dismissed());
    assert!(
        rig.platform.proxy_hijack_risk(),
        "risk flag itself stays armed, dismissal hides banner"
    );
    let ld_after = rc(&rig.state, "GET", "/__logs/data", b"").await;
    assert!(
        !ld_after.text().contains("hijackRisk"),
        "{}",
        ld_after.text()
    );
}

// endpoint::POST /__lazyapply — Go preview.go:16-36 and preview_test.go:14-61.
#[tokio::test]
async fn endpoint_post_lazyapply_contract() {
    let rig = new_rig();
    let cfg_path = rig.config.current_config_path();
    let cfg_before = std::fs::read(&cfg_path).unwrap();

    const VALID: &str = r#"{"upstream":"http://u","lazyApply":{"text_only":true},"routes":[{"pattern":"a","url":"http://a"}]}"#;
    let r = router_call(
        rig.state.clone(),
        "POST",
        LAZY_PREVIEW_PATH,
        &[("Content-Type", "application/json")],
        VALID.as_bytes(),
        LOCAL_ADDR,
    )
    .await;
    assert_json_ok_headers(&r, true);
    assert!(r.text().contains(r#""text_only":true"#), "{}", r.text());
    assert!(p429_config::materialize_lazy_apply(&r.body).is_ok());

    for method in ["GET", "PUT", "DELETE"] {
        let rm = rc(&rig.state, method, "/__lazyapply", b"").await;
        assert_eq!(rm.status, 405, "{method} must be 405");
        assert_eq!(rm.header("Allow").as_deref(), Some("POST"));
        assert_eq!(rm.text(), "POST only\n");
        assert_eq!(
            rm.header("Content-Type").as_deref(),
            Some("text/plain; charset=utf-8")
        );
    }

    let r_bad = rc(&rig.state, "POST", "/__lazyapply", br#"{"upstream":"#).await;
    assert_eq!(r_bad.status, 400);
    assert!(
        r_bad.text().starts_with("invalid config: "),
        "{}",
        r_bad.text()
    );
    assert!(r_bad.text().ends_with('\n'));

    let no_lazy = r#"{"upstream":"http://u"}"#;
    let r_nl = rc(&rig.state, "POST", "/__lazyapply", no_lazy.as_bytes()).await;
    assert_json_ok_headers(&r_nl, true);
    assert_eq!(r_nl.text(), no_lazy);
    assert!(r_nl.json().get("lazyApply").is_none());

    assert_local_only(&rig.state, "POST", "/__lazyapply", VALID.as_bytes()).await;
    assert_eq!(std::fs::read(&cfg_path).unwrap(), cfg_before);
    assert_eq!(rig.reload_call_count(), 0);
}

// endpoint::POST /__reload — Go config.go:83-94 (reloadHandler: local-only, no method check, reload callback, 500 on failure).
#[tokio::test]
async fn endpoint_post_reload_contract() {
    let rig = new_rig();
    let cfg_path = rig.config.current_config_path();
    let before = std::fs::read(&cfg_path).unwrap();

    let r = rc(&rig.state, "POST", "/__reload", b"").await;
    assert_json_ok_headers(&r, false);
    assert_eq!(r.text(), "{\"ok\":true}\n");
    assert_eq!(rig.reload_call_count(), 1);
    assert_eq!(std::fs::read(&cfg_path).unwrap(), before);

    // config.go:83 has NO method check: GET also triggers reloadConfig (config.go:23 comment says POST only, code accepts all).
    let r_get = rc(&rig.state, "GET", "/__reload", b"").await;
    assert_json_ok_headers(&r_get, false);
    assert_eq!(r_get.text(), "{\"ok\":true}\n");
    assert_eq!(rig.reload_call_count(), 2);

    rig.set_reload_err(Some("read failed".to_string()));
    let r_err = rc(&rig.state, "POST", "/__reload", b"").await;
    assert_eq!(r_err.status, 500);
    assert_eq!(r_err.text(), "reload failed: read failed\n");
    assert_eq!(
        r_err.header("Content-Type").as_deref(),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(rig.reload_call_count(), 3);
    rig.set_reload_err(None);

    assert_local_only(&rig.state, "POST", "/__reload", b"").await;
    assert_eq!(rig.reload_call_count(), 3);
    assert_eq!(std::fs::read(&cfg_path).unwrap(), before);
}

// endpoint::POST /__resetstats — Go status.go:242-255 (resetStatsHandler).
#[tokio::test]
async fn endpoint_post_resetstats_contract() {
    let rig = new_rig();
    rig.recorder
        .stats
        .classifier_hits
        .store(12, Ordering::SeqCst);
    rig.recorder.stats.with_inner_mut(|g| {
        g.cache_read = 777;
        g.input_tokens = 888;
    });
    rig.recorder.finished.append_row_for_test(FinishedFlight {
        id: 7,
        ..Default::default()
    });

    let r_get = rc(&rig.state, "GET", "/__resetstats", b"").await;
    assert_eq!(r_get.status, 405);
    assert_eq!(r_get.text(), "method not allowed\n");
    assert_eq!(rig.clear_stats_call_count(), 0);
    assert_eq!(
        rig.recorder.stats.classifier_hits.load(Ordering::SeqCst),
        12
    );

    assert_local_only(&rig.state, "POST", "/__resetstats", b"").await;
    assert_eq!(rig.clear_stats_call_count(), 0);
    assert_eq!(
        rig.recorder.stats.classifier_hits.load(Ordering::SeqCst),
        12
    );

    let r = rc(&rig.state, "POST", "/__resetstats", b"").await;
    assert_json_ok_headers(&r, false);
    assert_eq!(r.text(), "{\"ok\":true}\n");
    assert_eq!(rig.clear_stats_call_count(), 1);
    assert_eq!(rig.recorder.stats.classifier_hits.load(Ordering::SeqCst), 0);
    assert_eq!(rig.recorder.stats.snapshot().cache_read, 0);
    assert_eq!(rig.recorder.stats.snapshot().input_tokens, 0);
    assert!(rig.recorder.finished.snapshot().is_empty());
}

// endpoint::POST /__uilang — Go logview.go:153-189 (POST branch: validation, program-settings.txt write, hot apply, no reload).
#[tokio::test]
async fn endpoint_post_uilang_contract() {
    let rig = new_rig();
    let cfg_path = rig.config.current_config_path();
    let cfg_before = std::fs::read(&cfg_path).unwrap();
    let ps_path = rig.config.program_settings_path();
    assert!(ps_path.starts_with(rig.temp.path()));

    let r_zh = rc_json(&rig.state, "POST", "/__uilang", r#"{"lang":"zh"}"#).await;
    assert_json_ok_headers(&r_zh, false);
    assert_eq!(r_zh.text(), "{\"lang\":\"zh\",\"ok\":true}\n");
    assert_eq!(rig.config.read_program_setting("ui-lang"), "zh");
    assert_eq!(rig.platform.current_ui_lang(), "zh");
    assert_eq!(std::fs::read(&cfg_path).unwrap(), cfg_before);
    assert_eq!(rig.reload_call_count(), 0);
    assert_eq!(rig.tray_changed_call_count(), 0);

    // Switch back to en.
    let r_en = rc_json(&rig.state, "POST", "/__uilang", r#"{"lang":"en"}"#).await;
    assert_json_ok_headers(&r_en, false);
    assert_eq!(r_en.text(), "{\"lang\":\"en\",\"ok\":true}\n");
    assert_eq!(rig.config.read_program_setting("ui-lang"), "en");
    assert_eq!(rig.platform.current_ui_lang(), "en");

    // Invalid language value -> 400 exact message, program-settings unchanged.
    let before_ps = std::fs::read(&ps_path).unwrap();
    let r_fr = rc_json(&rig.state, "POST", "/__uilang", r#"{"lang":"fr"}"#).await;
    assert_eq!(r_fr.status, 400);
    assert_eq!(
        r_fr.text(),
        "lang must be zh / en / empty (follow system)\n"
    );
    assert_eq!(std::fs::read(&ps_path).unwrap(), before_ps);
    assert_eq!(rig.platform.current_ui_lang(), "en");

    // JSON parse / type errors -> 400 "failed to parse JSON: ...\n".
    let r_eof = rc(&rig.state, "POST", "/__uilang", b"").await;
    assert_eq!(r_eof.status, 400);
    assert_eq!(r_eof.text(), "failed to parse JSON: EOF\n");

    let r_trunc = rc(&rig.state, "POST", "/__uilang", br#"{"lang":"#).await;
    assert_eq!(r_trunc.status, 400);
    assert_eq!(r_trunc.text(), "failed to parse JSON: unexpected EOF\n");

    let r_type = rc_json(&rig.state, "POST", "/__uilang", r#"{"lang":123}"#).await;
    assert_eq!(r_type.status, 400);
    assert_eq!(
        r_type.text(),
        "failed to parse JSON: json: cannot unmarshal number into Go struct field .lang of type string\n"
    );
    assert_eq!(std::fs::read(&ps_path).unwrap(), before_ps);

    // Wrong HTTP method -> 405 method not allowed (logview.go:166-168).
    let r_put = rc(&rig.state, "PUT", "/__uilang", br#"{"lang":"zh"}"#).await;
    assert_eq!(r_put.status, 405);
    assert_eq!(r_put.text(), "method not allowed\n");

    assert_local_only(&rig.state, "POST", "/__uilang", br#"{"lang":"zh"}"#).await;
    assert_eq!(std::fs::read(&ps_path).unwrap(), before_ps);
    assert_eq!(std::fs::read(&cfg_path).unwrap(), cfg_before);

    // Empty string deletes the key and re-applies system language via rig detector ("en").
    let r_empty = rc_json(&rig.state, "POST", "/__uilang", r#"{"lang":""}"#).await;
    assert_json_ok_headers(&r_empty, false);
    assert_eq!(r_empty.text(), "{\"lang\":\"en\",\"ok\":true}\n");
    assert_eq!(rig.config.read_program_setting("ui-lang"), "");
    assert_eq!(rig.platform.current_ui_lang(), "en");
}
