mod support;

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use p429_logview as lv;
use p429_recorder::{ArchivedLineage, FinishedFlight, STAGE_FORWARD};
use support::script_harness as sh;
use support::*;

fn write_lf(path: &Path, s: &str) {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).unwrap();
    }
    std::fs::write(path, s.as_bytes()).unwrap();
}

fn assert_no_han_in_en(en: &str) {
    let body = strip_en_page_exemptions(en);
    if let Some((idx, ch)) = body
        .chars()
        .enumerate()
        .find(|(_, c)| ('\u{4e00}'..='\u{9fff}').contains(c))
    {
        // Byte position lookup for context display
        let mut byte_pos = 0usize;
        for (i, c) in body.chars().enumerate() {
            if i == idx {
                break;
            }
            byte_pos += c.len_utf8();
        }
        let b = body.as_bytes();
        let lo = byte_pos.saturating_sub(60);
        let hi = (byte_pos + ch.len_utf8() + 60).min(b.len());
        panic!(
            "Han character {ch:?} leaked in English page: {:?}",
            String::from_utf8_lossy(&b[lo..hi])
        );
    }
}

#[tokio::test]
async fn smoke_rig_config_switch_and_uilang() {
    let rig = new_rig();
    assert_eq!(rig.temp.config_path, rig.config.current_config_path());
    assert!(rig.config.current().is_some());
    assert_eq!(rig.recorder.heat.path(), Some(rig.temp.heat_file.clone()));
    assert!(rig
        .recorder
        .heat
        .path()
        .unwrap()
        .starts_with(rig.temp.path()));
    let (_, warns) = p429_config::parse_config(DEFAULT_RIG_CONFIG_JSON.as_bytes()).unwrap();
    assert!(
        warns.is_empty(),
        "default rig config must have 0 warnings: {warns:?}"
    );
    assert_eq!(rig.state.deps().version, "v1.2.3-test");
    rig.set_version("beta cd66927-2100");

    let page = call_local(&rig.state, "GET", "/__logs", &[]).await;
    assert_eq!(page.status, 200);
    assert_eq!(
        page.header("Content-Type").as_deref(),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(page.header("Cache-Control").as_deref(), Some("no-store"));
    assert!(page.text().contains(">beta cd66927-2100<"));
    assert!(!page.text().contains("__VERSION__"));
    assert!(!page.text().contains("__DOC_BODY__"));

    for rem in ["10.0.0.5:1234", "192.0.2.1:1234", "", "127.0.0.1"] {
        let r = call_handle(&rig.state, "GET", "/__logs", &[], &[], rem).await;
        assert_eq!(r.status, 403, "remote {rem:?}");
        assert_eq!(r.text(), "forbidden (local only)\n");
        assert_eq!(
            r.header("Content-Type").as_deref(),
            Some("text/plain; charset=utf-8")
        );
        assert_eq!(
            r.header("X-Content-Type-Options").as_deref(),
            Some("nosniff")
        );
    }

    assert_eq!(lv::ALL_ROUTE_PATHS.len(), 25);
    let mut set = std::collections::BTreeSet::new();
    for p in lv::ALL_ROUTE_PATHS {
        assert!(set.insert(p), "duplicate route path {p}");
        assert!(p.starts_with("/__"));
        let r1 = call_handle(&rig.state, "GET", p, &[], &[], "10.0.0.5:1234").await;
        let r2 = call_handle(&rig.state, "POST", p, &[], b"{}", "10.0.0.5:1234").await;
        assert_eq!(
            r1.status, 403,
            "GET {p} non-local via handle_http must be 403"
        );
        assert_eq!(
            r2.status, 403,
            "POST {p} non-local via handle_http must be 403"
        );
        let rr1 = router_call(rig.state.clone(), "GET", p, &[], &[], "10.0.0.5:1234").await;
        let rr2 = router_call(rig.state.clone(), "POST", p, &[], &[], "").await;
        assert_eq!(
            rr1.status, 403,
            "GET {p} non-local via router must be 403 (proves route mounted)"
        );
        assert_eq!(
            rr2.status, 403,
            "POST {p} missing ConnectInfo via router must be 403"
        );

        let dispatch_rig = new_rig();
        let l1 = call_local(&dispatch_rig.state, "GET", p, &[]).await;
        assert_ne!(
            l1.status, 404,
            "handle_proxy must dispatch local GET {p} to a real handler, got 404"
        );
        let l2 = router_call(
            dispatch_rig.state.clone(),
            "GET",
            p,
            &[],
            &[],
            "127.0.0.1:50000",
        )
        .await;
        assert_ne!(
            l2.status, 404,
            "router must mount local GET {p} to a real handler, got 404"
        );
    }

    let via_router_local = router_call(
        rig.state.clone(),
        "GET",
        "/__logs",
        &[],
        &[],
        "127.0.0.1:50000",
    )
    .await;
    assert_eq!(via_router_local.status, 200);
    let slash = router_call(
        rig.state.clone(),
        "GET",
        "/__config/",
        &[],
        &[],
        "127.0.0.1:50000",
    )
    .await;
    assert_eq!(
        slash.status, 404,
        "standalone router must not match /__config/ trailing slash"
    );
    assert_eq!(slash.body.len(), 0, "axum default 404 body is empty");
    let proxy_404 = call_local(&rig.state, "GET", "/__config/", &[]).await;
    assert_eq!(proxy_404.status, 404);
    assert_eq!(proxy_404.text(), "404 page not found\n");
    let unknown = call_local(&rig.state, "GET", "/nope", &[]).await;
    assert_eq!(unknown.status, 404);

    // reload handler accepts any method per Go config.go:83
    let r = call_local(&rig.state, "GET", "/__reload", &[]).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.text(), "{\"ok\":true}\n");
    assert_eq!(rig.reload_call_count(), 1);
    assert_eq!(r.header("Cache-Control"), None);

    // ConfigPost: existing file -> no tray notification; missing file -> tray notification
    let good = br#"{"upstream":"http://127.0.0.1:1"}"#;
    let r = call_handle(&rig.state, "POST", "/__config", &[], good, "127.0.0.1:1234").await;
    assert_eq!(r.status, 200, "config post: {}", r.text());
    assert_eq!(r.text(), "{\"ok\":true}\n");
    assert_eq!(std::fs::read(&rig.temp.config_path).unwrap(), good);
    assert_eq!(rig.reload_call_count(), 2);
    assert_eq!(rig.tray_changed_call_count(), 0);

    std::fs::remove_file(&rig.temp.config_path).unwrap();
    let r = call_handle(&rig.state, "POST", "/__config", &[], good, "127.0.0.1:1234").await;
    assert_eq!(r.status, 200);
    assert_eq!(rig.tray_changed_call_count(), 1);

    // Removed key rejected before touching disk (tray_test.go:308 behavior)
    let before_bytes = std::fs::read(&rig.temp.config_path).unwrap();
    let bad = br#"{"upstream":"http://127.0.0.1:1","translateNone2Low":true}"#;
    let r = call_handle(&rig.state, "POST", "/__config", &[], bad, "127.0.0.1:1234").await;
    assert_eq!(r.status, 400);
    assert!(r.text().contains("invalid config; not saved: "));
    assert!(
        r.text()
            .contains("config key \"translateNone2Low\" was removed"),
        "{}",
        r.text()
    );
    assert!(r.text().contains("convertOff2Low"));
    assert_eq!(std::fs::read(&rig.temp.config_path).unwrap(), before_bytes);

    rig.set_reload_err(Some("boom".to_string()));
    let r = call_local(&rig.state, "POST", "/__config", good).await;
    assert_eq!(r.status, 500);
    assert_eq!(r.text(), "saved but reload failed: boom\n");
    rig.set_reload_err(None);

    // Config GET and Configs
    let cfg_get = call_local(&rig.state, "GET", "/__config", &[]).await;
    assert_eq!(cfg_get.status, 200);
    assert_eq!(cfg_get.header("Cache-Control").as_deref(), Some("no-store"));
    let j = cfg_get.json();
    assert_eq!(j["exists"], true);
    assert_eq!(j["content"], String::from_utf8_lossy(good).into_owned());
    // Non-POST method routes to configGet per Go logview.go:96-101
    let put_cfg = call_local(&rig.state, "PUT", "/__config", &[]).await;
    assert_eq!(put_cfg.status, 200);
    assert_eq!(put_cfg.json()["exists"], true);

    let configs = call_local(&rig.state, "GET", "/__configs", &[]).await;
    assert_eq!(configs.status, 200);
    assert!(configs.json()["files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "config.json"));

    // Switch handler
    rig.temp
        .write_named("other.json", r#"{"upstream":"http://127.0.0.1:2"}"#);
    let r = call_json(
        &rig.state,
        "POST",
        "/__switch",
        r#"{"name":"other.json"}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.text(), "{\"current\":\"other.json\",\"ok\":true}\n");
    assert_eq!(r.header("Cache-Control"), None);
    assert_eq!(rig.switched_paths().len(), 1);
    assert!(rig.switched_paths()[0].ends_with("other.json"));
    for bad_name in ["", "../x.json", "a/b.json", "a\\b.json", "..json"] {
        let body = serde_json::json!({"name": bad_name}).to_string();
        let r = call_json(&rig.state, "POST", "/__switch", &body, "127.0.0.1:1").await;
        assert_eq!(r.status, 400, "name {bad_name:?} must 400");
        assert_eq!(r.text(), "invalid config file name\n");
    }
    assert_eq!(
        call_local(&rig.state, "GET", "/__switch", &[]).await.status,
        405
    );
    assert_eq!(
        call_local(&rig.state, "POST", "/__switch", &[])
            .await
            .text(),
        "parse failed: EOF\n"
    );
    rig.set_switch_err(Some("nope".to_string()));
    let r = call_json(
        &rig.state,
        "POST",
        "/__switch",
        r#"{"name":"other.json"}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(r.status, 500);
    assert_eq!(r.text(), "switch failed: nope\n");
    rig.set_switch_err(None);

    // NewConfig / Rename / Del
    let n = call_json(
        &rig.state,
        "POST",
        "/__newconfig",
        r#"{"name":"work"}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(n.status, 200, "newconfig: {}", n.text());
    assert_eq!(
        std::fs::read(rig.temp.path().join("work.json")).unwrap(),
        p429_config::config_example_bytes()
    );
    let n2 = call_json(
        &rig.state,
        "POST",
        "/__newconfig",
        r#"{"name":"work.json"}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(n2.status, 409);
    assert_eq!(n2.text(), "file already exists: work.json\n");

    let tray_before = rig.tray_changed_call_count();
    let rn = call_json(
        &rig.state,
        "POST",
        "/__renameconfig",
        r#"{"old":"work.json","new":"renamed"}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(rn.status, 200, "rename: {}", rn.text());
    assert!(rig.temp.path().join("renamed.json").exists());
    assert!(!rig.temp.path().join("work.json").exists());
    assert_eq!(rig.tray_changed_call_count(), tray_before + 1);

    let active = rig.config.current_config_path();
    let act_name = active.file_name().unwrap().to_str().unwrap();
    let del_active = call_json(
        &rig.state,
        "POST",
        "/__delconfig",
        &serde_json::json!({"name": act_name}).to_string(),
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(del_active.status, 400);
    assert_eq!(
        del_active.text(),
        "cannot delete the active config; switch to another config first\n"
    );
    let del_other = call_json(
        &rig.state,
        "POST",
        "/__delconfig",
        r#"{"name":"renamed.json"}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(del_other.status, 200);

    // rename active config updates current path + active-config.txt (tray_test.go:225)
    let before_path = rig.config.current_config_path();
    let r = call_json(
        &rig.state,
        "POST",
        "/__renameconfig",
        r#"{"old":"config.json","new":"active2"}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(
        rig.config.current_config_path(),
        rig.temp.path().join("active2.json")
    );
    assert!(rig
        .config
        .read_active_config_state()
        .ends_with("active2.json"));
    assert_ne!(before_path, rig.config.current_config_path());

    // Reset stats & clear logs
    rig.recorder.logs.append("hello log line\n");
    let r = call_local(&rig.state, "POST", "/__clearlogs", &[]).await;
    assert_eq!(r.status, 200);
    assert_eq!(rig.recorder.logs.len(), 0);
    assert_eq!(
        call_local(&rig.state, "GET", "/__clearlogs", &[])
            .await
            .status,
        405
    );

    rig.recorder
        .stats
        .classifier_hits
        .store(7, Ordering::SeqCst);
    let r = call_local(&rig.state, "POST", "/__resetstats", &[]).await;
    assert_eq!(r.status, 200);
    assert_eq!(rig.clear_stats_call_count(), 1);
    assert_eq!(rig.recorder.stats.classifier_hits.load(Ordering::SeqCst), 0);

    // LazyApply preview (preview_test.go)
    let valid = r#"{"upstream":"http://u","lazyApply":{"text_only":true},"routes":[{"pattern":"a","url":"http://a"}]}"#;
    let r = call_local(&rig.state, "POST", "/__lazyapply", valid.as_bytes()).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("Cache-Control").as_deref(), Some("no-store"));
    assert!(r.text().contains("\"text_only\":true"), "{}", r.text());
    assert!(p429_config::materialize_lazy_apply(&r.body).is_ok());
    let g = call_local(&rig.state, "GET", "/__lazyapply", b"").await;
    assert_eq!(g.status, 405);
    assert_eq!(g.header("Allow").as_deref(), Some("POST"));
    assert_eq!(g.text(), "POST only\n");
    assert_eq!(
        call_handle(
            &rig.state,
            "POST",
            "/__lazyapply",
            &[],
            valid.as_bytes(),
            "192.168.1.5:1"
        )
        .await
        .status,
        403
    );
    let badp = call_local(&rig.state, "POST", "/__lazyapply", br#"{"upstream":"#).await;
    assert_eq!(badp.status, 400);
    assert!(badp.text().contains("invalid config"));
    let nolazy = call_local(
        &rig.state,
        "POST",
        "/__lazyapply",
        br#"{"upstream":"http://u"}"#,
    )
    .await;
    assert_eq!(nolazy.status, 200);
    assert_eq!(nolazy.text(), r#"{"upstream":"http://u"}"#);
    assert!(nolazy.json().get("lazyApply").is_none());

    // UI lang handler (lang_test.go TestUILangHandlerWritesProgramSettings)
    rig.set_version("v1.2.3-test");
    let orig_cfg_bytes = std::fs::read(&rig.config.current_config_path()).unwrap();
    let g0 = call_local(&rig.state, "GET", "/__uilang", &[]).await;
    assert_eq!(g0.status, 200);
    assert_eq!(
        g0.text(),
        "{\"lang\":\"en\",\"ok\":true,\"source\":\"system\"}\n"
    );
    assert_eq!(
        g0.header("Content-Type").as_deref(),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(g0.header("Cache-Control"), None);

    let w = call_json(
        &rig.state,
        "POST",
        "/__uilang",
        r#"{"lang":"en"}"#,
        "127.0.0.1:12345",
    )
    .await;
    assert_eq!(w.status, 200);
    assert_eq!(w.text(), "{\"lang\":\"en\",\"ok\":true}\n");
    assert_eq!(rig.config.read_program_setting("ui-lang"), "en");
    assert_eq!(
        std::fs::read(&rig.config.current_config_path()).unwrap(),
        orig_cfg_bytes
    );

    rig.platform.apply_ui_lang("zh");
    let g1 = call_local(&rig.state, "GET", "/__uilang", &[]).await;
    assert_eq!(g1.json()["source"], "program");
    let zh_page = call_local(&rig.state, "GET", "/__logs", &[]).await;
    assert!(zh_page
        .text()
        .contains(r#"<section class="docSec" id="doc-quickstart" data-group="开始使用">"#));
    assert!(!zh_page.text().contains("__DOC_BODY__"));

    let w_empty = call_json(
        &rig.state,
        "POST",
        "/__uilang",
        r#"{"lang":""}"#,
        "127.0.0.1:12345",
    )
    .await;
    assert_eq!(w_empty.status, 200);
    assert_eq!(rig.config.read_program_setting("ui-lang"), "");
    assert_eq!(rig.platform.current_ui_lang(), "en");

    let before_ps = std::fs::read(&rig.temp.program_settings).unwrap();
    assert_eq!(
        call_json(
            &rig.state,
            "POST",
            "/__uilang",
            r#"{"lang":"fr"}"#,
            "127.0.0.1:12345"
        )
        .await
        .status,
        400
    );
    assert_eq!(
        std::fs::read(&rig.temp.program_settings).unwrap(),
        before_ps
    );
    assert_eq!(
        call_local(&rig.state, "PUT", "/__uilang", b"{}")
            .await
            .status,
        405
    );
    let eof = call_json(&rig.state, "POST", "/__uilang", "", "127.0.0.1:12345").await;
    assert_eq!(eof.status, 400);
    assert_eq!(eof.text(), "failed to parse JSON: EOF\n");
    let trunc = call_json(
        &rig.state,
        "POST",
        "/__uilang",
        r#"{"lang":"#,
        "127.0.0.1:12345",
    )
    .await;
    assert_eq!(trunc.text(), "failed to parse JSON: unexpected EOF\n");
}

#[tokio::test]
async fn smoke_status_flights_recent_lineage_and_hijack() {
    let rig = new_rig();
    // Empty ring/stats nil-vs-empty slice contract
    let d0 = call_local(&rig.state, "GET", "/__logs/data", &[])
        .await
        .json();
    assert!(
        d0["lines"].is_null(),
        "Go LogBuf.Window returns nil -> null: {}",
        d0["lines"]
    );
    assert!(
        d0["modelStats"].is_null(),
        "Go SnapshotModelStats returns nil -> null"
    );
    assert!(
        d0["cacheObs"].is_null(),
        "Go SnapshotCacheObs returns nil -> null"
    );
    assert_eq!(
        d0["flights"],
        serde_json::json!([]),
        "status.go:231 normalizes nil flights to []"
    );

    // Heat (api_test.go TestLogDataHeat)
    rig.recorder.heat.reset_for_test();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    rig.recorder.heat.add(now, 3, 30, 300, 3000, 30000);
    let hd = call_local(&rig.state, "GET", "/__logs/data", &[])
        .await
        .json();
    assert_eq!(hd["heatBase"], serde_json::json!(now / 900 - 192 + 1));
    assert_eq!(hd["heat"].as_array().unwrap().len(), 192);
    assert_eq!(
        hd["heat"][191],
        serde_json::json!([3, 30, 300, 3000, 30000])
    );

    // Classifier counters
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
    let cd = call_local(&rig.state, "GET", "/__logs/data", &[])
        .await
        .json();
    for (k, v) in [
        ("classifiers", 9),
        ("classifierNoThink", 6),
        ("classifiersCC", 3),
        ("classifierRewritesCC", 1),
        ("classifiersCodex", 2),
        ("classifierRewritesCodex", 2),
        ("classifiersGrok", 4),
        ("classifierRewritesGrok", 3),
    ] {
        assert_eq!(cd[k], serde_json::json!(v), "counter {k}");
    }

    // RecentFlights compaction & tokens
    rig.recorder.finished.replace_rows_for_test(vec![
        FinishedFlight {
            id: 1,
            compaction: true,
            in_tokens: 1000,
            cache_read: 169000,
            out_tokens: 20000,
            tok_in: 107000,
            tok_in_seen: true,
            bytes: 394000,
            ..FinishedFlight::default()
        },
        FinishedFlight {
            id: 2,
            compaction: true,
            ..FinishedFlight::default()
        },
        FinishedFlight {
            id: 3,
            in_tokens: 1000,
            cache_read: 169000,
            out_tokens: 20000,
            tok_in: 18,
            tok_in_seen: true,
            tok_out: 10,
            tok_out_seen: true,
            ..FinishedFlight::default()
        },
    ]);
    let rf = call_local(&rig.state, "GET", "/__recentflights", &[]).await;
    assert_eq!(rf.status, 200);
    assert_eq!(rf.header("Cache-Control").as_deref(), Some("no-store"));
    let rj = rf.json();
    let list = rj["list"].as_array().unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(list[0]["id"], 3);
    assert_eq!(list[0]["compaction"], false);
    assert_eq!(list[0]["tokens"], "18/10");
    assert_eq!(list[1]["compaction"], true);
    assert_eq!(list[1]["compactSave"], "");
    assert_eq!(list[2]["compactSave"], "170k->20k, 88%");
    assert_eq!(list[2]["compactSavePct"], "88%");
    assert_eq!(list[2]["tokens"], "107k/-");

    let t0 = SystemTime::now();
    let p = FinishedFlight {
        id: 100,
        conv_key: "s1|route:a".to_string(),
        start: t0 - Duration::from_secs(180),
        stage: STAGE_FORWARD,
        real_model: "deepseek-flash".to_string(),
        cache_read: 900,
        cache_creation: 100,
        in_tokens: 20,
        out_tokens: 30,
        ..FinishedFlight::default()
    };
    rig.recorder.finished.replace_rows_for_test(vec![p]);
    let fwd = p429_recorder::Flight::new(101, t0 - Duration::from_secs(40));
    fwd.set_models("", "deepseek-flash");
    fwd.set_conv_id("s1");
    fwd.set_conv_anchor("route:a");
    fwd.set_last_flight(100);
    fwd.stage.store(STAGE_FORWARD, Ordering::SeqCst);
    fwd.note_live_usage(10, 90, 5, 7, true);
    rig.recorder.register(fwd);

    let blank = p429_recorder::Flight::new(102, UNIX_EPOCH);
    rig.recorder.register(blank);

    let ld = call_local(&rig.state, "GET", "/__logs/data", &[])
        .await
        .json();
    let fl = ld["flights"].as_array().unwrap();
    let f101 = fl.iter().find(|x| x["id"] == 101).unwrap();
    assert_eq!(f101["tokens"], "105/7");
    assert_eq!(f101["realModel"], "deepseek-flash");
    assert_eq!(f101["cacheRead"], 90);
    assert_eq!(f101["cacheCreation"], 5);
    assert_eq!(f101["inTokens"], 10);
    assert_eq!(f101["outTokens"], 7);
    assert_eq!(f101["cacheAge"], "[2:20]", "frozen cache age: {}", f101);
    let f102 = fl.iter().find(|x| x["id"] == 102).unwrap();
    assert_eq!(f102["tokens"], "-");
    assert_eq!(f102["total"], "-");

    let rf2 = call_local(&rig.state, "GET", "/__recentflights", &[])
        .await
        .json();
    let row100 = rf2["list"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == 100)
        .unwrap();
    assert_eq!(row100["cacheAge"], f101["cacheAge"]);
    assert_eq!(row100["cacheAgeFinal"], false);
    assert_eq!(row100["realModel"], "deepseek-flash");

    // Lineage archive chain across finished cap (api_test.go TestLineageHandlerSumsWholeSeries)
    let rig2 = new_rig();
    for i in 1u64..=30 {
        rig2.recorder.finished.append_archive_row(ArchivedLineage {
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
    let live = p429_recorder::Flight::new(31, SystemTime::now());
    live.set_models("grok-4.6", "deepseek-flash");
    live.set_last_flight(30);
    live.note_live_usage(5, 100, 10, 7, true);
    rig2.recorder.register(live);

    let l31 = call_local(&rig2.state, "GET", "/__lineage?id=31", &[]).await;
    assert_eq!(l31.status, 200);
    assert_eq!(l31.header("Cache-Control").as_deref(), Some("no-store"));
    let lj: serde_json::Value = l31.json();
    assert_eq!(lj["id"], 31);
    assert_eq!(lj["count"], 31);
    assert_eq!(lj["partial"], false);
    assert_eq!(lj["missing"], 0);
    assert_eq!(lj["ids"].as_array().unwrap().len(), 31);
    assert_eq!(lj["ids"][0], 1);
    assert_eq!(lj["ids"][30], 31);
    assert_eq!(
        lj["models"][0],
        serde_json::json!({"model":"deepseek-flash","cacheRead":565,"cacheCreation":40,"input":65,"output":97})
    );
    let l1 = call_local(&rig2.state, "GET", "/__lineage?id=1", &[])
        .await
        .json();
    assert_eq!(l1["count"], 1);
    assert_eq!(l1["partial"], false);
    rig2.recorder.finished.append_archive_row(ArchivedLineage {
        id: 500,
        last_flight: 499,
        real_model: "m".to_string(),
        ..ArchivedLineage::default()
    });
    let l500 = call_local(&rig2.state, "GET", "/__lineage?id=500", &[])
        .await
        .json();
    assert_eq!(l500["partial"], true);
    assert_eq!(l500["missing"], 499);
    assert_eq!(l500["ids"], serde_json::json!([500]));
    let l9999 = call_local(&rig2.state, "GET", "/__lineage?id=9999", &[])
        .await
        .json();
    assert_eq!(l9999["partial"], true);
    assert_eq!(l9999["missing"], 9999);
    assert_eq!(l9999["ids"], serde_json::json!([]));
    assert_eq!(l9999["models"], serde_json::json!([]));
    assert_eq!(
        call_local(&rig2.state, "GET", "/__lineage?id=abc", &[])
            .await
            .status,
        400
    );
    assert_eq!(
        call_local(&rig2.state, "GET", "/__lineage?id=0", &[])
            .await
            .text(),
        "bad id\n"
    );
    let raw_l = call_local(&rig2.state, "GET", "/__lineage?id=1", &[])
        .await
        .text();
    let pos_model = raw_l.find("\"model\"").unwrap();
    let pos_cr = raw_l.find("\"cacheRead\"").unwrap();
    assert!(
        pos_model < pos_cr,
        "lineageModelTotal struct order preserved: {raw_l}"
    );
    assert!(
        raw_l.starts_with("{\"count\":"),
        "outer map sorted keys: {raw_l}"
    );

    // ConfigError banner
    rig.config
        .set_config_load_error("work.json: lazyApply: unknown field");
    let ce = call_local(&rig.state, "GET", "/__logs/data", &[])
        .await
        .json();
    assert_eq!(ce["configError"], "work.json: lazyApply: unknown field");
    rig.config.set_config_load_error("");
    let ce_ok = call_local(&rig.state, "GET", "/__logs/data", &[]).await;
    assert!(!ce_ok.text().contains("configError"));

    // Dual-side flight endpoints (dualside_test.go / flight_content_test.go behavior)
    let rigf = new_rig();
    let dual = p429_recorder::Flight::new(5001, SystemTime::now());
    dual.set_req_body(br#"{"up":1}"#);
    dual.set_req_down(br#"{"down":1}"#);
    dual.append_content(b"UP-SSE");
    dual.append_content_down(b"DOWN-JSON");
    rigf.recorder.register(dual.clone());

    let r = call_local(&rigf.state, "GET", "/__flight?id=5001&side=down", &[]).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("X-Proxy429-Side").as_deref(), Some("down"));
    assert_eq!(r.body, b"DOWN-JSON");

    let req_down = call_local(&rigf.state, "GET", "/__flightreq?id=5001&side=down", &[]).await;
    assert_eq!(req_down.status, 200);
    assert_eq!(req_down.header("X-Proxy429-Side").as_deref(), Some("down"));
    assert_eq!(req_down.body, br#"{"down":1}"#);

    let full_down = call_local(
        &rigf.state,
        "GET",
        "/__flight?id=5001&full=1&side=down",
        &[],
    )
    .await;
    assert_eq!(full_down.status, 200);
    assert_eq!(full_down.header("X-Proxy429-Side").as_deref(), Some("down"));
    assert_eq!(full_down.body, b"DOWN-JSON");

    rigf.recorder.add_finished(&dual);
    rigf.recorder.flights.unregister(5001);
    let fin_down = call_local(&rigf.state, "GET", "/__flight?id=5001&side=down", &[]).await;
    assert_eq!(fin_down.status, 200);
    assert_eq!(fin_down.body, b"DOWN-JSON");

    assert_eq!(
        call_local(&rigf.state, "GET", "/__flight?id=999999", &[])
            .await
            .status,
        404
    );
    assert_eq!(
        call_local(&rigf.state, "GET", "/__flight?id=abc", &[])
            .await
            .text(),
        "invalid id\n"
    );
    assert_eq!(
        call_local(&rigf.state, "GET", "/__flightreq?id=999999", &[])
            .await
            .status,
        404
    );
    assert_eq!(
        call_local(&rigf.state, "GET", "/__flightreq?id=abc", &[])
            .await
            .text(),
        "invalid id\n"
    );

    rigf.recorder.full_store.store(false, Ordering::SeqCst);
    let fs_off = call_local(&rigf.state, "GET", "/__flight?id=5001&full=1", &[]).await;
    assert_eq!(fs_off.status, 403);
    assert_eq!(fs_off.text(), "full store is off\n");
    rigf.recorder.full_store.store(true, Ordering::SeqCst);

    // finishedCap clamp & method check
    assert_eq!(
        call_local(&rig.state, "GET", "/__finishedcap", &[])
            .await
            .status,
        405
    );
    let fc = call_json(
        &rig.state,
        "POST",
        "/__finishedcap",
        r#"{"n":500}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(fc.status, 200);
    assert_eq!(fc.text(), "{\"n\":200,\"ok\":true}\n");
    assert_eq!(rig.recorder.finished.cap_value(), 200);
    let fc2 = call_json(
        &rig.state,
        "POST",
        "/__finishedcap",
        r#"{"n":-5}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(fc2.json()["n"], 0);
    let fcbad = call_json(
        &rig.state,
        "POST",
        "/__finishedcap",
        r#"{"n":1.5}"#,
        "127.0.0.1:1",
    )
    .await;
    assert_eq!(fcbad.status, 400);
    assert_eq!(
        fcbad.text(),
        "invalid JSON: json: cannot unmarshal number 1.5 into Go struct field .n of type int\n"
    );

    // Hijack dismiss: refuses without risk, works with armed risk (parallel-safe fake probe)
    assert_eq!(
        call_handle(
            &rig.state,
            "POST",
            "/__hijackdismiss",
            &[],
            &[],
            "10.0.0.9:1"
        )
        .await
        .status,
        403
    );
    assert_eq!(
        call_local(&rig.state, "GET", "/__hijackdismiss", &[])
            .await
            .status,
        405
    );
    assert_eq!(
        call_local(&rig.state, "POST", "/__hijackdismiss", &[])
            .await
            .status,
        409
    );
    arm_proxy_hijack_risk(&rig.platform, "10.10.1.105:8118").await;
    assert!(rig.platform.proxy_hijack_risk());
    let with_risk = call_local(&rig.state, "GET", "/__logs/data", &[])
        .await
        .json();
    assert_eq!(with_risk["hijackRisk"], true);
    assert_eq!(with_risk["hijackDetail"], "10.10.1.105:8118");
    let dis = call_local(&rig.state, "POST", "/__hijackdismiss", &[]).await;
    assert_eq!(dis.status, 200);
    assert_eq!(dis.text(), "{\"ok\":true}\n");
    assert!(rig.platform.proxy_hijack_dismissed());
    let after_dis = call_local(&rig.state, "GET", "/__logs/data", &[]).await;
    assert!(!after_dis.text().contains("hijackRisk"));
}

#[test]
fn test_msys_sh_available_on_host() {
    let found = p429_testkit::find_msys_sh();
    assert!(
        found.is_some(),
        "find_msys_sh() must find MSYS sh.exe on this machine"
    );
    assert!(found.unwrap().is_file());
    sh::test_msys_sh_available();
}

#[tokio::test]
async fn smoke_pure_helpers_and_gojson() {
    assert_eq!(lv::valid_config_name(" foo "), Some("foo.json".to_string()));
    assert_eq!(
        lv::valid_config_name("foo.json"),
        Some("foo.json".to_string())
    );
    assert_eq!(lv::valid_config_name("../x"), None);
    assert_eq!(lv::valid_config_name("a\\b"), None);
    assert_eq!(lv::valid_config_name("   "), None);
    assert_eq!(
        lv::valid_config_name_bool("x"),
        ("x.json".to_string(), true)
    );
    assert_eq!(lv::valid_config_name_bool(".."), (String::new(), false));

    assert_eq!(lv::setup_window_query("", "", ""), "");
    assert_eq!(
        lv::setup_window_query("4095", "", ""),
        "ctx parameter must be an integer in 4096..2000000"
    );
    assert_eq!(
        lv::setup_window_query("", "0", ""),
        "compact parameter must be an integer in 1..99"
    );
    assert_eq!(
        lv::setup_window_query("", "", "keep"),
        "action parameter must be restore"
    );
    assert_eq!(lv::legacy_setup_action("", "__restore__"), "restore");
    assert_eq!(lv::legacy_setup_action("restore", "m"), "restore");
    assert_eq!(lv::legacy_setup_action("", "gpt-other"), "");

    assert_eq!(
        lv::bake_script_anchors(b"A='' B=''", &["A=''", "B=''"], &["x", ""]),
        b"A='x' B=''"
    );

    assert_eq!(
        lv::pick_flight_side("down", b"u", b"d"),
        (b"d".to_vec(), "down".to_string())
    );
    assert_eq!(
        lv::pick_flight_side("down", b"u", b""),
        (b"u".to_vec(), "up".to_string())
    );
    assert_eq!(
        lv::pick_flight_side("up", b"", b"d"),
        (b"d".to_vec(), "down".to_string())
    );
    assert_eq!(
        lv::pick_flight_side("up", b"u", b"d"),
        (b"u".to_vec(), "up".to_string())
    );

    let b1 = p429_logview::status::FlightInfo {
        id: 80,
        last: 73,
        ..Default::default()
    };
    let s1 = String::from_utf8(lv::go_json_marshal(&b1)).unwrap();
    assert!(s1.contains("\"last\":73"));
    let b2 = p429_logview::status::FlightInfo {
        id: 80,
        ..Default::default()
    };
    assert!(!String::from_utf8(lv::go_json_marshal(&b2))
        .unwrap()
        .contains("last"));
    assert!(String::from_utf8(lv::go_json_marshal(&b2))
        .unwrap()
        .contains("\"tokens\":\"\""));

    // Script handler baking via HTTP helpers & byte hygiene
    let rig = new_rig();
    let b_ps1 = call_local(&rig.state, "GET", "/__claudesetup.ps1?base=http://127.0.0.1:8080&ctx=131072&compact=90&action=restore&model=zzlegacy", &[]).await;
    assert_eq!(b_ps1.status, 200);
    assert_eq!(
        b_ps1.header("Content-Type").as_deref(),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(b_ps1.header("Cache-Control").as_deref(), Some("no-store"));
    assert!(!b_ps1.body.starts_with(&[0xEF, 0xBB, 0xBF]));
    let t1 = b_ps1.text();
    assert!(t1.contains("$BAKED_BASE_URL = 'http://127.0.0.1:8080'"));
    assert!(t1.contains("$BAKED_CONTEXT_WINDOW = '131072'"));
    assert!(t1.contains("$BAKED_COMPACT_PERCENT = '90'"));
    assert!(t1.contains("$BAKED_ACTION = 'restore'"));
    assert!(!t1.contains("zzlegacy"));

    let legacy_restore =
        call_local(&rig.state, "GET", "/__codexsetup.sh?model=__restore__", &[]).await;
    assert_eq!(legacy_restore.status, 200);
    assert!(legacy_restore.text().contains("BAKED_ACTION='restore'"));
    assert!(!legacy_restore.text().contains('\r'));

    let g_cache = call_local(&rig.state, "GET", "/__groksetup.ps1?cache=2", &[]).await;
    assert_eq!(g_cache.status, 400);
    assert_eq!(g_cache.text(), "cache parameter must be 0 or 1\n");
    assert_eq!(
        call_local(&rig.state, "GET", "/__groksetup.ps1?base=http://x%27y", &[])
            .await
            .status,
        400
    );
    assert_eq!(
        call_local(&rig.state, "GET", "/__groksetup.ps1?base=javascript:x", &[])
            .await
            .status,
        400
    );
    assert_eq!(
        call_local(&rig.state, "GET", "/__groksetup.ps1?ctx=12345678", &[])
            .await
            .status,
        400
    );
    assert_eq!(
        call_local(&rig.state, "GET", "/__codexsetup.ps1", &[])
            .await
            .status,
        200
    );
    assert_eq!(
        call_local(&rig.state, "GET", "/__claudesetup.ps1", &[])
            .await
            .status,
        200
    );
    assert_eq!(
        call_local(&rig.state, "GET", "/__groksetup.ps1", &[])
            .await
            .status,
        200
    );

    // Custom template byte hygiene through real script logic
    let crlf = String::from_utf8_lossy(lv::CLAUDE_SH_TEMPLATE).replace('\n', "\r\n");
    let (code, body) = sh::serve_custom_script(
        lv::ScriptKind::Claude,
        crlf.as_bytes(),
        &lv::CLAUDE_SH_ANCHORS,
        true,
        "/__claudesetup.sh",
        "127.0.0.1:43210",
    )
    .await;
    assert_eq!(code, 200);
    assert!(!body.contains(&b'\r'));
    let mut bom_tpl = vec![0xEF, 0xBB, 0xBF];
    bom_tpl.extend_from_slice(lv::CLAUDE_PS1_TEMPLATE);
    let (code2, body2) = sh::serve_custom_script(
        lv::ScriptKind::Claude,
        &bom_tpl,
        &lv::CLAUDE_PS1_ANCHORS,
        false,
        "/__claudesetup.ps1",
        "127.0.0.1:43210",
    )
    .await;
    assert_eq!(code2, 200);
    assert!(!body2.starts_with(&[0xEF, 0xBB, 0xBF]));
    let (code3, _) = sh::serve_custom_script(
        lv::ScriptKind::Claude,
        lv::CLAUDE_PS1_TEMPLATE,
        &lv::CLAUDE_PS1_ANCHORS,
        false,
        "/__claudesetup.ps1",
        "192.0.2.1:1234",
    )
    .await;
    assert_eq!(code3, 403);
}

#[tokio::test]
async fn smoke_doc_en_source_and_node() {
    let doc_dir = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/console-doc"
    ));
    let (zh, en) = p429_docgen::load(doc_dir).expect("docgen load");
    assert_eq!(
        zh,
        lv::LOG_VIEWER_DOC_ZH,
        "LOG_VIEWER_DOC_ZH must equal docgen-loaded fragment"
    );
    assert_eq!(
        en,
        lv::LOG_VIEWER_DOC_EN,
        "LOG_VIEWER_DOC_EN must equal docgen-loaded fragment"
    );

    assert!(lv::LOG_VIEWER_HTML.contains("__DOC_BODY__"));
    assert!(lv::LOG_VIEWER_HTML.contains("__VERSION__"));
    assert!(!lv::LOG_VIEWER_HTML.contains('\r'));

    let en_page = lv::render_log_viewer_en(lv::LOG_VIEWER_HTML);
    assert!(en_page.contains("<html lang=\"en\">"));
    assert!(en_page.contains("<title>Proxy429 Console</title>"));
    assert!(en_page.contains(r#"data-tab="status">Status</div>"#));
    assert!(en_page.contains("<th>token in/out"));
    assert_eq!(en_page.matches("<th>token in/out").count(), 1);
    assert!(en_page.contains("the parentheses carry that stream's byte count"));
    assert_no_han_in_en(&en_page);

    // JS quote safety (lang_test.go TestRenderLogViewerENJSQuoteSafety)
    let ranges = script_ranges(lv::LOG_VIEWER_HTML);
    for pair in lv::en_html_repl() {
        let key = &pair[0];
        let val = &pair[1];
        let in_script = lv::LOG_VIEWER_HTML
            .match_indices(key.as_str())
            .any(|(pos, _)| ranges.iter().any(|(s, e)| pos >= *s && pos < *e));
        if in_script {
            assert_eq!(
                key.matches('\'').count(),
                val.matches('\'').count(),
                "JS quote mismatch for {key:?}"
            );
        }
    }

    // Doc section parity & chrome (doc_test.go)
    let zh_secs = doc_sections(lv::LOG_VIEWER_DOC_ZH);
    let en_secs = doc_sections(lv::LOG_VIEWER_DOC_EN);
    assert!(zh_secs.len() >= 10 && zh_secs.len() == en_secs.len());
    for (z, e) in zh_secs.iter().zip(en_secs.iter()) {
        assert_eq!(z.0, e.0, "section id mismatch");
    }
    assert!(equal_ints(&group_shape(&zh_secs), &group_shape(&en_secs)));
    assert_eq!(lv::LOG_VIEWER_DOC_ZH.matches("<h3>").count(), zh_secs.len());
    assert_eq!(lv::LOG_VIEWER_DOC_EN.matches("<h3>").count(), en_secs.len());
    assert!(
        !lv::LOG_VIEWER_DOC_EN
            .chars()
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
        "LOG_VIEWER_DOC_EN has Han text"
    );

    // Pure ASCII contract on all 6 templates
    for (name, b) in [
        ("claude-setup.ps1", lv::CLAUDE_PS1_TEMPLATE),
        ("claude-setup.sh", lv::CLAUDE_SH_TEMPLATE),
        ("codex-setup.ps1", lv::CODEX_PS1_TEMPLATE),
        ("codex-setup.sh", lv::CODEX_SH_TEMPLATE),
        ("grok-setup.ps1", lv::GROK_PS1_TEMPLATE),
        ("grok-setup.sh", lv::GROK_SH_TEMPLATE),
    ] {
        assert_pure_ascii(name, b);
    }

    // Anchors appear exactly once in embedded templates
    for a in lv::CODEX_PS1_ANCHORS {
        assert_eq!(count_subslice(lv::CODEX_PS1_TEMPLATE, a.as_bytes()), 1);
    }
    for a in lv::CLAUDE_SH_ANCHORS {
        assert_eq!(count_subslice(lv::CLAUDE_SH_TEMPLATE, a.as_bytes()), 1);
    }
    for a in lv::GROK_SH_ANCHORS {
        assert_eq!(count_subslice(lv::GROK_SH_TEMPLATE, a.as_bytes()), 1);
    }

    // go_source_text mapping & verbatim prohibition comments in all required Rust files
    for f in [
        "codex.go",
        "grok.go",
        "claude.go",
        "logview.go",
        "config.go",
        "status.go",
        "preview.go",
        "page.go",
        "doc.go",
        "scripts.go",
    ] {
        assert!(!go_source_text(f).is_empty(), "go_source_text({f}) empty");
    }
    assert_eq!(go_source_text("unknown.go"), "");
    assert!(go_source_text_opt("unknown.go").is_none());
    for f in ["codex.go", "grok.go", "claude.go", "logview.go"] {
        let txt = go_source_text(f);
        assert!(
            txt.contains("// 严禁把模型名字显式写到编程工具的配置里！"),
            "{f} missing verbatim ZH prohibition comment"
        );
        assert!(
            txt.contains(
                "// NEVER write any model name explicitly into a coding tool's configuration."
            ),
            "{f} missing verbatim EN prohibition comment"
        );
    }
    for src in [
        include_str!("../src/lib.rs"),
        include_str!("../src/scripts.rs"),
    ] {
        assert!(src.contains("// 严禁把模型名字显式写到编程工具的配置里！"));
        assert!(src.contains(
            "// NEVER write any model name explicitly into a coding tool's configuration."
        ));
    }
    assert!(go_source_text("page.go").contains("function parseSSEHTML("));

    // node execution: extraction + node --check on English page script blocks (lang_test.go)
    let node = p429_testkit::node_exe().expect("node.exe on host");
    let f_parse = js_extract(lv::LOG_VIEWER_HTML, "parseSSEHTML")
        .expect("parseSSEHTML extracted via Go extractJSFunc");
    assert!(f_parse.starts_with("function parseSSEHTML("));
    assert_eq!(
        js_extract_aware(lv::LOG_VIEWER_HTML, "parseSSEHTML").as_deref(),
        Some(f_parse.as_str()),
        "Go extractJSFunc and testkit aware extractor agree on parseSSEHTML"
    );

    let dir = tempfile::tempdir().unwrap();
    let env = p429_testkit::child_env_base(&[]);
    for (i, (s, e)) in script_ranges(&en_page).into_iter().enumerate() {
        let f = dir.path().join(format!("script{i}.js"));
        std::fs::write(&f, &en_page.as_bytes()[s..e]).unwrap();
        let args = [
            std::ffi::OsString::from("--check"),
            std::ffi::OsString::from(f.as_os_str()),
        ];
        let out = p429_testkit::run_command_timeout(
            node.as_os_str(),
            &args,
            &env,
            None,
            &[],
            Duration::from_secs(30),
        )
        .await
        .expect("run node --check");
        assert!(
            out.status.success(),
            "node --check failed on script {i}:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert!(
        js_extract(
            "function foo(){ return '{'; } function bar(){ return 1; }",
            "bar"
        ) == Some("function bar(){ return 1; }".to_string())
    );
}

#[tokio::test]
async fn smoke_real_http_server_and_python_toml() {
    let rig = new_rig();
    let (base, handle) = sh::start_script_server(rig.state.clone()).await;
    let r = http_get_base(
        &base,
        "/__codexsetup.ps1?ctx=131072&compact=90&base=http://127.0.0.1:8081/v1",
    )
    .await;
    assert_eq!(r.status, 200, "real TCP script fetch failed: {}", r.text());
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("text/plain; charset=utf-8")
    );
    assert!(r.text().contains("$BAKED_CONTEXT_WINDOW = '131072'"));
    assert!(r
        .text()
        .contains("$BAKED_BASE_URL = 'http://127.0.0.1:8081/v1'"));

    let html = http_get_base(&base, "/__logs").await;
    assert_eq!(
        html.status, 200,
        "ConnectInfo must be populated from real TCP peer"
    );
    handle.abort();

    let sample = r#"version = 1
[endpoints]
xai_api_base_url = "http://127.0.0.1:8081/v1"

[compaction.pruning]
retained = "after_request"

[model."grok-4.6"]
context_window = 500000
"#;
    assert!(sh::assert_valid_toml(sample).await.is_ok());
    assert_eq!(
        sh::python_toml_eval(sample, "t['model']['grok-4.6']['context_window']")
            .await
            .unwrap(),
        "500000"
    );
    assert_eq!(
        sh::python_toml_eval(sample, "t['compaction']['pruning']['retained']")
            .await
            .unwrap(),
        "after_request"
    );
    assert!(sh::assert_valid_toml("x = [unclosed\n").await.is_err());
    let v = python_toml_argv_exists();
    assert!(v, "toml_python_argv available");
}

fn python_toml_argv_exists() -> bool {
    !sh::python_toml_argv().is_empty()
}

#[tokio::test]
async fn smoke_grok_sh_xai_api_key_full_lifecycle() {
    // Full port of grok_script_test.go:712-859 (go_baseline_skipped=true on Go baseline; MUST run on MSYS).
    sh::test_msys_sh_available();
    let stub_holder = tempfile::tempdir().unwrap();
    let (stub_native, stub_msys) = sh::write_grok_stub(stub_holder.path(), false);
    let q = "?base=http://127.0.0.1:8081/v1";
    let rc_name = sh::bash_rc_name();
    let block_open = "# >>> proxy429 grok build setup >>>";

    let rig = new_rig();
    let run_one = |home: &Path, grok_home: &Path, query: &str, stdin: &[u8]| {
        let state = rig.state.clone();
        let target = format!("/__groksetup.sh{query}");
        let home = home.to_path_buf();
        let grok_home = grok_home.to_path_buf();
        let stub_native = stub_native.clone();
        let stub_msys = stub_msys.clone();
        let stdin_v = stdin.to_vec();
        async move {
            let body = sh::fetch_baked_script(&state, &target).await;
            assert_eq!(body.status, 200, "bake grok sh failed: {}", body.text());
            let dir = tempfile::tempdir().unwrap();
            let script_path = dir.path().join("grok-setup-baked.sh");
            std::fs::write(&script_path, &body.body).unwrap();
            let env = p429_testkit::script_child_env(
                Some(&home),
                &[&stub_native],
                &[
                    ("HOME", &sh::msys_forward_path(&home)),
                    ("GROK_HOME", &sh::msys_forward_path(&grok_home)),
                    ("SHELL", "/bin/bash"),
                    ("XAI_API_KEY", ""),
                    ("PATH", &format!("{stub_msys}:/usr/local/bin:/usr/bin:/bin")),
                ],
            );
            let out = sh::run_sh_with_stdin(&script_path, &[], &env, None, &stdin_v, 120)
                .await
                .expect("grok sh run completed");
            assert!(
                out.status.success(),
                "grok sh failed:\n{}",
                sh::combined_output(&out)
            );
            sh::combined_output(&out)
        }
    };
    let new_home = || {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let grok_home = home.join("grokhome");
        std::fs::create_dir_all(&grok_home).unwrap();
        (dir, home, grok_home)
    };

    // 1) install -> rerun -> restore
    let (_dir1, home1, gh1) = new_home();
    let rc1 = home1.join(rc_name);
    write_lf(&rc1, "# user line\nexport FOO=1\n");
    let home_ms1 = sh::msys_forward_path(&home1);
    let out1 = run_one(&home1, &gh1, q, b"").await;
    let rct1 = read_file_str(&rc1);
    assert_eq!(rct1.matches(block_open).count(), 1, "{rct1}");
    for want in [
        "# user line",
        "export FOO=1",
        "export XAI_API_KEY='proxy429'",
    ] {
        assert!(rct1.contains(want), "rc missing {want}:\n{rct1}");
    }
    assert!(
        out1.contains("XAI_API_KEY placeholder written to"),
        "{out1}"
    );
    assert_eq!(
        read_file_str(&gh1.join("backup-proxy429").join("xai-api-key-created")),
        format!("rc_file={home_ms1}/{rc_name}\n")
    );

    run_one(&home1, &gh1, q, b"").await;
    assert_eq!(read_file_str(&rc1).matches(block_open).count(), 1);

    run_one(&home1, &gh1, "?action=restore", b"y\n").await;
    let rc_after = read_file_str(&rc1);
    assert!(
        !rc_after.contains(block_open) && !rc_after.contains("XAI_API_KEY"),
        "{rc_after}"
    );
    assert!(rc_after.contains("export FOO=1") && rc_after.contains("# user line"));
    assert!(!gh1.join("backup-proxy429").exists());

    // 2) pre-existing XAI_API_KEY exported by startup file is never overridden
    let (_dir2, home2, gh2) = new_home();
    let rc2 = home2.join(rc_name);
    write_lf(&rc2, "export XAI_API_KEY='sk-real'\n");
    let out2 = run_one(&home2, &gh2, q, b"").await;
    assert!(!read_file_str(&rc2).contains(block_open));
    assert!(out2.contains("already exported by"), "{out2}");
    assert!(!read_file_str(&rc2).contains("# >>> proxy429 grok auto-review prompt type >>>"));
    assert!(!read_file_str(&rc2).contains("GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE"));
    assert!(
        read_file_str(&gh2.join("config.toml")).contains(r#"prompt_type = "bare_instructions""#)
    );

    // 3) user-edited block is left in place by rerun and restore
    let (_dir3, home3, gh3) = new_home();
    let rc3 = home3.join(rc_name);
    run_one(&home3, &gh3, q, b"").await;
    let edited = read_file_str(&rc3).replacen(
        "export XAI_API_KEY='proxy429'",
        "export XAI_API_KEY='sk-user'",
        1,
    );
    write_lf(&rc3, &edited);
    let out3 = run_one(&home3, &gh3, q, b"").await;
    assert!(out3.contains("edited since installation"), "{out3}");
    run_one(&home3, &gh3, "?action=restore", b"y\n").await;
    let rc3_after = read_file_str(&rc3);
    assert!(
        rc3_after.contains(block_open) && rc3_after.contains("sk-user"),
        "{rc3_after}"
    );
}

#[tokio::test]
async fn smoke_msys_stubs_and_sh_lifecycles() {
    sh::test_msys_sh_available();
    let sh_path = sh::msys_sh();
    assert!(
        sh_path.is_file(),
        "MSYS/POSIX shell must exist: {}",
        sh_path.display()
    );
    if cfg!(windows) {
        let lower = sh_path.to_string_lossy().to_lowercase();
        assert!(
            !lower.contains(r"\windows\system32\") && !lower.contains(r"\windows\syswow64\"),
            "shell must never be a WSL launcher stub: {}",
            sh_path.display()
        );
    }

    // 1) bash & sleep stubs resolve from stub dir (never WSL bash) and timed wait works
    let work = tempfile::tempdir().unwrap();
    let stub = work.path().join("stub");
    sh::write_sh_stubs(&stub).unwrap();
    let cwd = work.path().to_path_buf();
    let env = sh::sh_child_env(&work.path(), &[&stub], &[]);
    let out = sh::run_sh_c(
        "command -v bash; command -v sleep; bash -c 'uname -s'",
        &env,
        &cwd,
        30,
    )
    .await;
    assert!(
        out.status.success(),
        "stub check failed: {}",
        sh::combined_output(&out)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let expected_bash = format!("{}/bash", sh::msys_forward_path(&stub));
    let expected_sleep = format!("{}/sleep", sh::msys_forward_path(&stub));
    assert!(
        stdout.lines().any(|l| l.trim() == expected_bash),
        "bash must resolve to stub {expected_bash}, got:\n{stdout}"
    );
    assert!(
        stdout.lines().any(|l| l.trim() == expected_sleep),
        "sleep must resolve to stub {expected_sleep}, got:\n{stdout}"
    );
    assert!(
        !stdout.contains("system32/bash"),
        "WSL bash must never be used:\n{stdout}"
    );

    let t0 = Instant::now();
    let slp = sh::run_sh_c("sleep 0.3", &env, &cwd, 10).await;
    let elapsed = t0.elapsed();
    assert!(
        slp.status.success(),
        "sleep stub failed: {}",
        sh::combined_output(&slp)
    );
    assert!(
        elapsed >= Duration::from_millis(250) && elapsed < Duration::from_secs(5),
        "sleep 0.3 elapsed {elapsed:?}"
    );

    // 2) Full TestClaudeScriptSHLifecycle via MSYS sh.exe (Go skipped this on baseline!)
    let home = work.path().join("claude-home");
    std::fs::create_dir_all(&home).unwrap();
    let rc_name = sh::bash_rc_name();
    let rc_path = home.join(rc_name);
    write_lf(&rc_path, "# user line\nexport FOO=1\n");
    let sh_bake_rig = new_rig();
    let script1 = bake_claude_sh(
        &sh_bake_rig.state,
        "?base=http://127.0.0.1:8080&ctx=131072&compact=90",
    )
    .await;
    let sp = work.path().join("claude-baked.sh");
    std::fs::write(&sp, &script1).unwrap();
    let run_env = sh::sh_child_env(
        &home,
        &[&stub],
        &[
            ("SHELL", "/bin/bash"),
            ("CLAUDE_CONFIG_DIR", ""),
            ("ANTHROPIC_MODEL", ""),
            ("ANTHROPIC_API_KEY", ""),
        ],
    );
    let o1 = sh::run_sh_with_stdin(&sp, &[], &run_env, None, b"", 60)
        .await
        .unwrap();
    assert!(
        o1.status.success(),
        "claude sh install failed:\n{}",
        sh::combined_output(&o1)
    );
    let rc_text = read_file_str(&rc_path);
    let block_open = "# >>> proxy429 claude code setup >>>";
    assert_eq!(rc_text.matches(block_open).count(), 1);
    for want in [
        "export FOO=1",
        "export ANTHROPIC_BASE_URL='http://127.0.0.1:8080'",
        "export ANTHROPIC_AUTH_TOKEN='proxy429'",
        "export CLAUDE_CODE_AUTO_COMPACT_WINDOW='117964'",
    ] {
        assert!(rc_text.contains(want), "missing {want} in:\n{rc_text}");
    }
    assert!(!rc_text.contains("ANTHROPIC_MODEL"));
    assert!(sh::combined_output(&o1).contains("CLAUDE_CODE_AUTO_COMPACT_WINDOW=117964"));
    let manifest_path = home
        .join(".claude")
        .join("backup-proxy429")
        .join("manifest.txt");
    let want_manifest = format!(
        "format=rc-v1\nrc_file={}/{}\n",
        sh::msys_forward_path(&home),
        rc_name
    );
    assert_eq!(read_file_str(&manifest_path), want_manifest);

    // refresh
    let script2 = bake_claude_sh(
        &sh_bake_rig.state,
        "?base=http://127.0.0.1:8080&ctx=200000&compact=85",
    )
    .await;
    std::fs::write(&sp, &script2).unwrap();
    let o2 = sh::run_sh_with_stdin(&sp, &[], &run_env, None, b"", 60)
        .await
        .unwrap();
    assert!(o2.status.success());
    let rc_text2 = read_file_str(&rc_path);
    assert_eq!(rc_text2.matches(block_open).count(), 1);
    assert!(rc_text2.contains("export CLAUDE_CODE_AUTO_COMPACT_WINDOW='170000'"));
    assert!(!rc_text2.contains("117964"));

    // restore
    let script3 = bake_claude_sh(&sh_bake_rig.state, "?action=restore").await;
    std::fs::write(&sp, &script3).unwrap();
    let o3 = sh::run_sh_with_stdin(&sp, &[], &run_env, None, b"y\n", 60)
        .await
        .unwrap();
    assert!(
        o3.status.success(),
        "claude sh restore failed:\n{}",
        sh::combined_output(&o3)
    );
    assert_eq!(read_file_str(&rc_path), "# user line\nexport FOO=1\n");
    assert!(!home.join(".claude").join("backup-proxy429").exists());

    // 3) Grok SH XaiApiKey lifecycle essentials (other Go-skipped test) via MSYS sh.exe
    let (gstub, _) = sh::write_grok_stub(work.path(), false);
    let ghome = work.path().join("grok-home");
    let ggrok = ghome.join("grokhome");
    std::fs::create_dir_all(&ggrok).unwrap();
    let grc_name = sh::bash_rc_name();
    let grc_path = ghome.join(grc_name);
    write_lf(&grc_path, "# user line\nexport FOO=1\n");
    let rig_g = new_rig();
    let bake_g = |q: &str| {
        let st = rig_g.state.clone();
        let q = q.to_string();
        async move {
            sh::fetch_baked_script(&st, &format!("/__groksetup.sh{q}"))
                .await
                .body
        }
    };
    let gi = bake_g("?base=http://127.0.0.1:8081/v1").await;
    std::fs::write(work.path().join("grok-baked.sh"), &gi).unwrap();
    let g_env = sh::sh_child_env(
        &ghome,
        &[&gstub],
        &[
            ("HOME", sh::msys_forward_path(&ghome).as_str()),
            ("GROK_HOME", sh::msys_forward_path(&ggrok).as_str()),
            ("SHELL", "/bin/bash"),
            ("XAI_API_KEY", ""),
        ],
    );
    let g1 = sh::run_sh_with_stdin(
        &work.path().join("grok-baked.sh"),
        &[],
        &g_env,
        None,
        b"",
        60,
    )
    .await
    .unwrap();
    assert!(
        g1.status.success(),
        "grok sh install failed:\n{}",
        sh::combined_output(&g1)
    );
    let grc = read_file_str(&grc_path);
    assert_eq!(
        grc.matches("# >>> proxy429 grok build setup >>>").count(),
        1
    );
    assert!(grc.contains("export XAI_API_KEY='proxy429'"));
    assert!(grc.contains("export FOO=1"));
    let marker = ggrok.join("backup-proxy429").join("xai-api-key-created");
    assert_eq!(
        read_file_str(&marker),
        format!("rc_file={}/{}\n", sh::msys_forward_path(&ghome), grc_name)
    );
    let gr = bake_g("?action=restore").await;
    std::fs::write(work.path().join("grok-restore.sh"), &gr).unwrap();
    let g2 = sh::run_sh_with_stdin(
        &work.path().join("grok-restore.sh"),
        &[],
        &g_env,
        None,
        b"y\n",
        60,
    )
    .await
    .unwrap();
    assert!(
        g2.status.success(),
        "grok sh restore failed:\n{}",
        sh::combined_output(&g2)
    );
    assert_eq!(read_file_str(&grc_path), "# user line\nexport FOO=1\n");
}

async fn bake_claude_sh(state: &p429_logview::LogviewState, q: &str) -> Vec<u8> {
    let r = sh::fetch_baked_script(state, &format!("/__claudesetup.sh{q}")).await;
    assert_eq!(r.status, 200, "bake claude sh failed: {}", r.text());
    r.body
}

fn read_file_str(p: &Path) -> String {
    String::from_utf8_lossy(
        &std::fs::read(p).unwrap_or_else(|e| panic!("read {}: {e}", p.display())),
    )
    .into_owned()
}

#[tokio::test]
async fn smoke_ps1_lifecycles_and_grok_runner() {
    let work = tempfile::tempdir().unwrap();
    let rig = new_rig();
    // .ps1 lifecycle execution is Windows-only; Go skips it on Linux/macOS too.
    if sh::powershell_available() {
        // 1) Claude .ps1 full lifecycle with C# [Environment]:: shim (claude_script_test.go:126)
        let chome = work.path().join("claude-home");
        let cenv = work.path().join("env-dir");
        std::fs::create_dir_all(&chome).unwrap();
        std::fs::create_dir_all(&cenv).unwrap();
        sh::seed_user_env(&cenv, "ANTHROPIC_BASE_URL", "http://old:1234");
        sh::seed_user_env(&cenv, "ANTHROPIC_AUTH_TOKEN", "real-key-TEST-ONLY");
        sh::seed_user_env(&cenv, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", "111");
        sh::seed_user_env(&cenv, "ANTHROPIC_MODEL", "claude-opus-pin");

        let b1 = sh::fetch_baked_script(
            &rig.state,
            "/__claudesetup.ps1?base=http://127.0.0.1:8080&ctx=131072&compact=90",
        )
        .await;
        assert_eq!(b1.status, 200);
        let out1 = sh::must_run_claude_ps1(&b1.body, &chome, &cenv, "").await;
        let manifest = chome.join("backup-proxy429").join("manifest.txt");
        let want_manifest = "format=env-v2\nprev_base_url=http://old:1234\nwrote_base_url=http://127.0.0.1:8080\nprev_auth_token=real-key-TEST-ONLY\nwrote_auth_token=proxy429\nprev_auto_compact_window=111\nwrote_auto_compact_window=117964\n";
        assert_eq!(read_file_str(&manifest), want_manifest);
        assert_eq!(
            sh::read_user_env(&cenv, "ANTHROPIC_BASE_URL").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(
            sh::read_user_env(&cenv, "CLAUDE_CODE_AUTO_COMPACT_WINDOW").as_deref(),
            Some("117964")
        );
        assert_eq!(
            sh::read_user_env(&cenv, "ANTHROPIC_MODEL").as_deref(),
            Some("claude-opus-pin")
        );
        assert!(out1.contains("CLAUDE_CODE_AUTO_COMPACT_WINDOW=117964"));
        assert!(out1.contains("ANTHROPIC_MODEL is set"));

        let b_restore =
            sh::fetch_baked_script(&rig.state, "/__claudesetup.ps1?action=restore").await;
        let out3 = sh::must_run_claude_ps1(&b_restore.body, &chome, &cenv, "y\n").await;
        assert_eq!(
            sh::read_user_env(&cenv, "ANTHROPIC_BASE_URL").as_deref(),
            Some("http://old:1234")
        );
        assert_eq!(
            sh::read_user_env(&cenv, "ANTHROPIC_AUTH_TOKEN").as_deref(),
            Some("real-key-TEST-ONLY")
        );
        assert_eq!(
            sh::read_user_env(&cenv, "CLAUDE_CODE_AUTO_COMPACT_WINDOW").as_deref(),
            Some("111")
        );
        assert!(!chome.join("backup-proxy429").exists());
        assert!(out3.contains("ANTHROPIC_BASE_URL restored to 'http://old:1234'"));
        assert!(out3.contains("(hidden)"));
        assert!(!out3.contains("real-key-TEST-ONLY"));

        // 2) Codex .ps1 lifecycle via run_ps1_file and run_codex_ps1
        let xhome = work.path().join("codex-home");
        std::fs::create_dir_all(&xhome).unwrap();
        write_lf(&xhome.join("config.toml"), sh::RICH_SEED);
        let inst = sh::fetch_baked_script(
            &rig.state,
            &format!("/__codexsetup.ps1{}", sh::CODEX_INSTALL_Q),
        )
        .await;
        let cdir = work.path().join("ps1-run");
        std::fs::create_dir_all(&cdir).unwrap();
        let sp1 = cdir.join("codex-install.ps1");
        std::fs::write(&sp1, &inst.body).unwrap();
        let env = sh::ps_child_env(
            cdir.as_path(),
            &[],
            &[
                ("CODEX_HOME", xhome.to_str().unwrap()),
                ("PROXY429_SKIP_PROXY_FIX", "1"),
            ],
        );
        let p_out = sh::run_ps1_file(&sp1, &[], &env, cdir.as_path(), 60).await;
        assert!(
            p_out.status.success(),
            "run_ps1_file codex install failed:\n{}",
            sh::combined_output(&p_out)
        );
        let cfg_text = read_file_str(&xhome.join("config.toml"));
        sh::assert_keep_rebuilt(&cfg_text, 131072, 117964);
        sh::assert_valid_toml(&cfg_text).await.unwrap();

        let rest = sh::fetch_baked_script(
            &rig.state,
            &format!("/__codexsetup.ps1{}", sh::CODEX_RESTORE_Q),
        )
        .await;
        let (out_r, ok_r) = sh::run_codex_ps1(&rest.body, &xhome, "y\n").await;
        assert!(ok_r, "codex restore failed: {out_r}");
        assert_eq!(read_file_str(&xhome.join("config.toml")), sh::RICH_SEED);
        assert!(!xhome.join("backup-proxy429").exists());
    } else {
        eprintln!(
            "SKIP smoke_ps1_lifecycles: PowerShell not available on this host (Windows-only)"
        );
    }

    // 3) Grok case runner smoke across ps1 + sh variants (concurrent to stay fast)
    let names = [
        "fresh-install-addresses-only",
        "v1-migration-cleanup",
        "multiline-backup-value-not-restored",
        "conflict-top-level-dotted-key",
        "cache-off-on-off-round-trip",
        "enumeration-failure-skips-model-windows",
    ];
    let mut futs = Vec::new();
    for name in names {
        let st = rig.state.clone();
        futs.push(tokio::spawn(async move {
            sh::run_grok_case_both_variants(&st, name).await;
        }));
    }
    for f in futs {
        f.await.expect("grok smoke case task did not panic");
    }
}

#[tokio::test]
async fn logview_console_csrf_guard_blocks_cross_site_browser_headers() {
    let rig = new_rig();
    let ok = call_handle(&rig.state, "GET", "/__reload", &[], &[], "127.0.0.1:50000").await;
    assert_eq!(ok.status, 200, "plain local GET /__reload must stay 200");
    assert_eq!(rig.reload_call_count(), 1);

    for hdrs in [
        &[("Sec-Fetch-Site", "cross-site")][..],
        &[("Sec-Fetch-Site", "same-site")][..],
        &[("Origin", "https://evil.example")][..],
        &[("Origin", "null")][..],
        &[("Referer", "https://evil.example/page")][..],
        &[("Origin", "http://127.0.0.1.evil.example:8080")][..],
    ] {
        let r = call_handle(&rig.state, "GET", "/__reload", hdrs, &[], "127.0.0.1:50000").await;
        assert_eq!(
            r.status, 403,
            "cross-site /__reload must be 403 for {hdrs:?}"
        );
        assert_eq!(
            rig.reload_call_count(),
            1,
            "cross-site /__reload must not reload"
        );
        let r_ax = router_call(
            rig.state.clone(),
            "GET",
            "/__reload",
            hdrs,
            &[],
            "127.0.0.1:50000",
        )
        .await;
        assert_eq!(
            r_ax.status, 403,
            "axum cross-site /__reload must be 403 for {hdrs:?}"
        );
        assert_eq!(rig.reload_call_count(), 1);
    }

    let cfg_before = std::fs::read(&rig.temp.config_path).unwrap();
    let cfg_str = String::from_utf8(cfg_before.clone()).unwrap();
    for hdrs in [
        &[
            ("Content-Type", "text/plain"),
            ("Origin", "https://evil.example"),
        ][..],
        &[
            ("Content-Type", "text/plain"),
            ("Sec-Fetch-Site", "cross-site"),
        ][..],
    ] {
        let r = call_handle(
            &rig.state,
            "POST",
            "/__config",
            hdrs,
            cfg_str.as_bytes(),
            "127.0.0.1:50000",
        )
        .await;
        assert_eq!(r.status, 403, "cross-site POST /__config must be 403");
        assert_eq!(std::fs::read(&rig.temp.config_path).unwrap(), cfg_before);
        assert_eq!(rig.reload_call_count(), 1);
    }

    for hdrs in [
        &[
            ("Origin", "http://127.0.0.1:8080"),
            ("Sec-Fetch-Site", "same-origin"),
        ][..],
        &[("Origin", "http://localhost:18080")][..],
        &[("Origin", "http://[::1]:8080")][..],
        &[("Sec-Fetch-Site", "none")][..],
        &[("Origin", "")][..],
    ] {
        let r = call_handle(&rig.state, "GET", "/__reload", hdrs, &[], "127.0.0.1:50000").await;
        assert_eq!(
            r.status, 200,
            "loopback console origin must be allowed for {hdrs:?}"
        );
    }
}
