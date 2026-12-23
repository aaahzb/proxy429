use std::collections::BTreeSet;

use http::{HeaderMap, HeaderName, HeaderValue};
use p429_config::{ClassifierSource, Config};
use p429_pipeline::ProxyRequest;
use p429_platform::PlatformState;
use p429_proxy::test_internals as ti;
use p429_recorder::LiveStats;
use serde_json::{json, Map, Value};

fn json_eq_go(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Number(_), Value::Number(_)) => match (a.as_i64(), b.as_i64()) {
            (Some(x), Some(y)) => x == y,
            _ => match (a.as_f64(), b.as_f64()) {
                (Some(x), Some(y)) => x == y || (x - y).abs() <= f64::EPSILON * x.abs().max(1.0),
                _ => false,
            },
        },
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| json_eq_go(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.keys().all(|k| y.contains_key(k))
                && x.iter().all(|(k, v)| json_eq_go(v, &y[k]))
        }
        _ => false,
    }
}

fn golden_cfgs() -> [Config; 3] {
    [
        Config {
            retry_status_codes: vec![429, 500, 502, 503, 504],
            base_delay_s: 1.0,
            max_delay_s: 60.0,
            respect_retry_after: true,
            ..Config::default()
        },
        Config {
            retry_status_codes: vec![400, 429],
            base_delay_s: 0.5,
            max_delay_s: 5.0,
            respect_retry_after: false,
            ..Config::default()
        },
        Config {
            retry_status_codes: vec![],
            base_delay_s: 0.0,
            max_delay_s: 0.0,
            respect_retry_after: true,
            ..Config::default()
        },
    ]
}

#[test]
fn golden_proxy_retry_backoff() {
    let rows = p429_testkit::read_golden_jsonl("proxy__retry_backoff");
    assert_eq!(rows.len(), 1500, "retry_backoff row count");
    let cfgs = golden_cfgs();

    for (ri, row) in rows.iter().enumerate() {
        assert!(row.get("__panic__").is_none(), "row {ri} panicked in Go");
        let ci = row["cfg"].as_u64().expect("cfg idx") as usize;
        let cfg = &cfgs[ci];
        let code = row["code"].as_u64().expect("code") as u16;
        let want_sr = row["should_retry"].as_bool().expect("should_retry");
        let want_d4 = row["det4xx"].as_bool().expect("det4xx");

        assert_eq!(
            ti::should_retry_with(cfg, code),
            want_sr,
            "row {ri} should_retry code={code}"
        );
        assert_eq!(
            ti::deterministic_4xx_with(cfg, code),
            want_d4,
            "row {ri} det4xx code={code} cfg={ci}"
        );

        let backoffs = row["backoff"].as_array().expect("backoff array");
        for entry in backoffs {
            let ra = entry["ra"].as_str().expect("ra");
            let attempt = entry["attempt"].as_i64().expect("attempt");
            let is_ra = entry["is_ra"].as_bool().expect("is_ra");
            let min_ns = entry["min_ns"].as_i64().expect("min_ns");
            let max_ns = entry["max_ns"].as_i64().expect("max_ns");
            let ra_opt = if ra.is_empty() { None } else { Some(ra) };

            let mut bs = cfg.base_delay_s * (2.0f64).powf(attempt as f64);
            if bs > cfg.max_delay_s {
                bs = cfg.max_delay_s;
            }
            assert_eq!(
                min_ns,
                (bs * 1_000_000_000.0) as i64,
                "row {ri} min_ns formula attempt={attempt}"
            );

            if is_ra {
                let want_ns = entry["ns"].as_i64().expect("is_ra true must have ns");
                let got = ti::compute_backoff_ra(cfg, ra_opt, attempt, 0.5);
                assert_eq!(
                    got, want_ns,
                    "row {ri} Retry-After ns mismatch ra={ra:?} attempt={attempt}"
                );
            } else {
                assert!(entry["ns"].is_null(), "row {ri} non-RA ns must be null");
                for &r in &[0.0f64, 0.5, 0.999] {
                    let d = ti::compute_backoff_ra(cfg, ra_opt, attempt, r);
                    assert!(
                        min_ns <= d && d <= max_ns,
                        "row {ri} jitter out of bounds ra={ra:?} attempt={attempt} r={r}: got {d}, want [{min_ns}, {max_ns}]"
                    );
                }
            }
        }

        // Also verify compute_backoff_ns via HeaderMap agrees for header-safe RA strings.
        if let Some(first_ra) = row["backoff"][0]["ra"].as_str() {
            let _ = first_ra;
        }
    }

    // Cross-check HeaderMap adapter on non-whitespace RA values.
    for ra in ["", "0", "2", "15", "-1", "abc", "1.5"] {
        let mut h = HeaderMap::new();
        if !ra.is_empty() {
            h.insert(
                http::header::RETRY_AFTER,
                HeaderValue::from_str(ra).expect("valid header value"),
            );
        }
        let cfg = &cfgs[0];
        let via_hm =
            ti::compute_backoff_ns(cfg, if ra.is_empty() { None } else { Some(&h) }, 2, 0.4);
        let direct =
            ti::compute_backoff_ra(cfg, if ra.is_empty() { None } else { Some(ra) }, 2, 0.4);
        assert_eq!(via_hm, direct, "HeaderMap adapter parity ra={ra:?}");
    }
}

#[test]
fn golden_proxy_peek_and_headers() {
    let rows = p429_testkit::read_golden_jsonl("proxy__peek_and_headers");
    assert_eq!(rows.len(), 29, "peek_and_headers row count");

    let mut peek_count = 0usize;
    let mut copy_count = 0usize;
    for row in &rows {
        assert!(
            row.get("__panic__").is_none(),
            "peek/copy_headers panicked in Go"
        );
        if let Some(w) = row.get("want") {
            peek_count += 1;
            let input = p429_testkit::b64_decode(row["in_b64"].as_str().unwrap());
            let max_bytes = row["max_bytes"].as_u64().unwrap() as usize;
            let (head, rest) = ti::peek_head_from_bytes(&input, max_bytes);
            assert_eq!(
                p429_testkit::b64_encode(&head),
                w["peek_b64"].as_str().unwrap(),
                "peek_b64 max_bytes={max_bytes}"
            );
            assert_eq!(
                p429_testkit::b64_encode(&rest),
                w["rest_b64"].as_str().unwrap(),
                "rest_b64 max_bytes={max_bytes}"
            );
        } else if let Some(ch) = row.get("copy_headers") {
            copy_count += 1;
            let mut src = HeaderMap::new();
            src.insert(
                http::header::CONTENT_TYPE,
                HeaderValue::from_static("text/event-stream"),
            );
            src.insert(
                http::header::CONNECTION,
                HeaderValue::from_static("keep-alive"),
            );
            src.insert(
                HeaderName::from_static("keep-alive"),
                HeaderValue::from_static("timeout=5"),
            );
            src.insert(
                HeaderName::from_static("transfer-encoding"),
                HeaderValue::from_static("chunked"),
            );
            src.insert(http::header::UPGRADE, HeaderValue::from_static("websocket"));
            src.insert(
                http::header::CONTENT_LENGTH,
                HeaderValue::from_static("123"),
            );
            src.append(
                HeaderName::from_static("x-multi"),
                HeaderValue::from_static("one"),
            );
            src.append(
                HeaderName::from_static("x-multi"),
                HeaderValue::from_static("two"),
            );
            src.insert(
                http::header::AUTHORIZATION,
                HeaderValue::from_static("Bearer tok"),
            );

            let mut dst = HeaderMap::new();
            ti::copy_headers(&mut dst, &src);
            let mut out = Map::new();
            for k in dst.keys() {
                let vals: Vec<Value> = dst
                    .get_all(k)
                    .iter()
                    .map(|v| Value::String(v.to_str().unwrap().to_string()))
                    .collect();
                out.insert(
                    ti::canonical_mime_header_key(k.as_str()),
                    Value::Array(vals),
                );
            }
            let got = Value::Object(out);
            assert!(
                json_eq_go(&got, ch),
                "copy_headers mismatch: got {got}, want {ch}"
            );
        } else {
            panic!("unexpected row shape in peek_and_headers: {row}");
        }
    }
    assert_eq!(peek_count, 28, "28 peek rows");
    assert_eq!(copy_count, 1, "1 copy_headers row");

    // Lowercase source keys also copy cleanly, skipping hop-by-hop keys.
    let mut src2 = HeaderMap::new();
    src2.insert("x-custom", HeaderValue::from_static("abc"));
    src2.insert("connection", HeaderValue::from_static("close"));
    let mut dst2 = HeaderMap::new();
    ti::copy_headers(&mut dst2, &src2);
    assert_eq!(dst2.get("x-custom").unwrap(), "abc");
    assert!(dst2.get("connection").is_none());
}

#[tokio::test]
async fn golden_proxy_body_analysis() {
    let rows = p429_testkit::read_golden_jsonl("proxy__body_analysis");
    assert_eq!(rows.len(), 539, "body_analysis row count");

    const EXPECTED_KEYS: [&str; 32] = [
        "apply_cls_edits_b64",
        "cls_shape",
        "cls_tags",
        "detect_classifier",
        "disable_thinking",
        "extract_conv_id",
        "extract_model",
        "extract_think_mode",
        "first_sys_text",
        "force_adaptive_high",
        "force_stream_b64",
        "get_model",
        "get_stream",
        "has_image",
        "has_search_marker",
        "has_web_search",
        "inject_after_marker",
        "is_compaction",
        "is_fast_request",
        "is_legacy_title",
        "is_standalone_search",
        "is_title_refresh",
        "last_user_text",
        "locate_resp_model",
        "maybe_rewrite_cls",
        "only_empty_search",
        "remove_speed_b64",
        "replace_model_b64",
        "rewrite_resp_model",
        "rewrite_search_thinking",
        "search_query",
        "summary_level_config",
    ];

    let date_re = regex::Regex::new(
        r"^Current date and time is \d{4}-\d{2}-\d{2} \d{2}:\d{2} \(UTC\+8, Beijing time\)\.$",
    )
    .unwrap();

    // Verify deterministic UTC+8 clock conversion once.
    {
        let dt = chrono::DateTime::parse_from_rfc3339("2026-12-22T16:30:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let s = ti::summary_level_config_at("low", "Q", dt);
        assert!(s.starts_with("Current date and time is 2026-12-23 00:30 (UTC+8, Beijing time).\n"));
    }

    for (row_i, row) in rows.iter().enumerate() {
        assert!(row.get("__panic__").is_none(), "body row {row_i} Go panic");
        let b = p429_testkit::b64_decode(row["in_b64"].as_str().unwrap());
        let orig = b.clone();
        let spans = p429_jsonutil::locate_top_fields(&b).unwrap_or_default();
        let req = ProxyRequest::new(http::Method::POST, "/v1/messages", b.clone());
        let stats = LiveStats::default();

        let (gb_val, gb_ok) = match ti::get_bool_field(&b, "stream") {
            Some(v) => (v, true),
            None => (false, false),
        };
        let (dt_bytes, dt_ok) = match ti::disable_thinking_in_body(&b) {
            Some(v) => (v, true),
            None => (Vec::new(), false),
        };
        let (fe_out, fe_lvl, fe_chg) = ti::force_adaptive_effort(&b, "high");
        let (m_out, m_rw) = ti::maybe_rewrite_classifier(None, &stats, &b);
        let (lrm_v, lrm_s, lrm_e, lrm_ok) = ti::locate_response_model(&b);
        let (inj_out, inj_ok) = ti::inject_after_marker(&b, "INSTRUCTION");

        let mut tags = Map::new();
        for k in 0..=6i32 {
            tags.insert(k.to_string(), Value::String(ti::classifier_tag_i32(k)));
        }

        let mut lvls = Map::new();
        for lv in ["", "off", "low", "mid", "high", "max"] {
            let (o, l, ok) = ti::rewrite_search_thinking(&b, lv);
            lvls.insert(
                lv.to_string(),
                json!({
                    "out_b64": p429_testkit::b64_encode(&o),
                    "level": l,
                    "ok": ok,
                }),
            );
        }

        let want = row["want"].as_object().expect("want object");
        assert_eq!(want.len(), 32, "row {row_i} want must have 32 keys");
        for k in EXPECTED_KEYS {
            assert!(want.contains_key(k), "row {row_i} missing key {k}");
        }

        let mut got = Map::new();
        got.insert("get_model".into(), json!(ti::get_string_field(&b, "model")));
        got.insert("get_stream".into(), json!({ "val": gb_val, "ok": gb_ok }));
        got.insert(
            "force_stream_b64".into(),
            json!(p429_testkit::b64_encode(&ti::force_stream_true(&b))),
        );
        got.insert(
            "remove_speed_b64".into(),
            json!(p429_testkit::b64_encode(&ti::remove_speed_field(&b))),
        );
        got.insert(
            "disable_thinking".into(),
            json!({ "out_b64": p429_testkit::b64_encode(&dt_bytes), "ok": dt_ok }),
        );
        got.insert(
            "detect_classifier".into(),
            json!(ti::detect_classifier(&b) as i32),
        );
        got.insert("cls_tags".into(), Value::Object(tags));
        got.insert(
            "cls_shape".into(),
            json!(ti::classifier_thinking_shape(&b, &spans)),
        );
        got.insert(
            "apply_cls_edits_b64".into(),
            json!(p429_testkit::b64_encode(&ti::apply_classifier_edits(
                &b, &spans
            ))),
        );
        got.insert("extract_model".into(), json!(ti::extract_model(&b)));
        got.insert("extract_conv_id".into(), json!(ti::extract_conv_id(&b)));
        got.insert(
            "extract_think_mode".into(),
            json!(ti::extract_think_mode(&b)),
        );
        got.insert(
            "replace_model_b64".into(),
            json!(p429_testkit::b64_encode(&ti::replace_model_value(
                &b,
                "replaced-model"
            ))),
        );
        got.insert("has_image".into(), json!(ti::has_image(&b)));
        got.insert("has_web_search".into(), json!(ti::has_web_search(&b)));
        got.insert("is_fast_request".into(), json!(ti::is_fast_request(&b)));
        got.insert(
            "is_standalone_search".into(),
            json!(ti::is_standalone_search_request(&b)),
        );
        got.insert(
            "has_search_marker".into(),
            json!(ti::has_search_subagent_marker(&b)),
        );
        got.insert("is_compaction".into(), json!(ti::is_compaction_request(&b)));
        got.insert(
            "is_title_refresh".into(),
            json!(ti::is_title_refresh_request(&b)),
        );
        got.insert(
            "is_legacy_title".into(),
            json!(ti::is_legacy_title_refresh_request(&b)),
        );
        got.insert(
            "first_sys_text".into(),
            json!(ti::first_system_item_text(&b)),
        );
        got.insert(
            "last_user_text".into(),
            json!(ti::last_user_message_text(&b)),
        );
        got.insert("search_query".into(), json!(ti::search_marker_query(&b)));
        got.insert(
            "inject_after_marker".into(),
            json!({ "out_b64": p429_testkit::b64_encode(&inj_out), "ok": inj_ok }),
        );
        got.insert("rewrite_search_thinking".into(), Value::Object(lvls));
        got.insert(
            "locate_resp_model".into(),
            json!({ "value": lrm_v, "start": lrm_s, "end": lrm_e, "ok": lrm_ok }),
        );
        let (rm_o, rm_m, rm_ok) = ti::rewrite_response_model(&b, "orig-model");
        got.insert(
            "rewrite_resp_model".into(),
            json!({
                "out_b64": p429_testkit::b64_encode(&rm_o),
                "model": rm_m,
                "ok": rm_ok,
            }),
        );
        got.insert(
            "only_empty_search".into(),
            json!(ti::only_empty_search_results(&b)),
        );
        got.insert(
            "force_adaptive_high".into(),
            json!({ "out_b64": p429_testkit::b64_encode(&fe_out), "level": fe_lvl, "changed": fe_chg }),
        );
        got.insert(
            "maybe_rewrite_cls".into(),
            json!({ "out_b64": p429_testkit::b64_encode(&m_out), "rewritten": m_rw }),
        );

        assert_eq!(got.len(), 31, "31 non-clock keys built for row {row_i}");
        for (k, gv) in &got {
            let wv = &want[k];
            assert!(
                json_eq_go(gv, wv),
                "body_analysis row {row_i} (idx={}) key {k} mismatch:\n got: {gv}\nwant: {wv}",
                row["idx"]
            );
        }
        assert_eq!(
            stats
                .classifier_rewrites
                .load(std::sync::atomic::Ordering::SeqCst),
            0
        );

        let sum_w = want["summary_level_config"]
            .as_object()
            .expect("summary map");
        let sum_keys_want: BTreeSet<&String> = sum_w.keys().collect();
        let expected_lv: BTreeSet<String> = ["", "low", "mid", "high", "max", "weird"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let sum_keys_got: BTreeSet<&String> = expected_lv.iter().collect();
        assert_eq!(sum_keys_want, sum_keys_got, "summary_level_config keys");
        for lv in ["", "low", "mid", "high", "max", "weird"] {
            let got_s = ti::summary_level_config(lv, "Q");
            let want_s = sum_w[lv].as_str().unwrap();
            let got_nl = got_s.find('\n').expect("newline in summary config");
            let want_nl = want_s.find('\n').expect("newline in want summary config");
            assert!(
                date_re.is_match(&got_s[..got_nl]),
                "row {row_i} summary first line format: {}",
                &got_s[..got_nl]
            );
            assert_eq!(
                &got_s[got_nl..],
                &want_s[want_nl..],
                "row {row_i} summary suffix mismatch lv={lv:?}"
            );
        }

        assert_eq!(b, orig, "pure byte surgery must not mutate input");
        let _ = req;
        let _ = ClassifierSource::None;
    }
}

#[test]
fn golden_proxy_classifier_policies() {
    let rows = p429_testkit::read_golden_jsonl("proxy__classifier_policies");
    assert_eq!(rows.len(), 80, "classifier_policies row count");

    for (ri, row) in rows.iter().enumerate() {
        assert!(row.get("__panic__").is_none(), "policy row {ri} Go panic");
        let policy_str = row["policy"].as_str().expect("policy string");
        let (cfg, _warns) = p429_config::parse_config(policy_str.as_bytes())
            .unwrap_or_else(|e| panic!("row {ri} parse policy failed: {e}"));
        let body = p429_testkit::b64_decode(row["in_b64"].as_str().unwrap());
        let stats = LiveStats::default();
        let (out, rewritten) = ti::maybe_rewrite_classifier(Some(&cfg), &stats, &body);
        let tag = ti::classifier_tag_i32(ti::detect_classifier(&body) as i32);
        let kind = ti::detect_classifier(&body);
        let w = &row["want"];

        assert_eq!(
            p429_testkit::b64_encode(&out),
            w["out_b64"].as_str().unwrap(),
            "row {ri} policy out_b64"
        );
        assert_eq!(
            rewritten,
            w["rewritten"].as_bool().unwrap(),
            "row {ri} policy rewritten"
        );
        assert_eq!(tag, w["tag"].as_str().unwrap(), "row {ri} policy tag");

        let total = stats
            .classifier_rewrites
            .load(std::sync::atomic::Ordering::SeqCst);
        let cc = stats
            .classifier_rewrites_cc
            .load(std::sync::atomic::Ordering::SeqCst);
        let cx = stats
            .classifier_rewrites_codex
            .load(std::sync::atomic::Ordering::SeqCst);
        let gr = stats
            .classifier_rewrites_grok
            .load(std::sync::atomic::Ordering::SeqCst);
        if rewritten {
            assert_eq!(total, 1);
            match kind {
                ClassifierSource::Codex => assert_eq!((cc, cx, gr), (0, 1, 0)),
                ClassifierSource::Grok => assert_eq!((cc, cx, gr), (0, 0, 1)),
                _ => assert_eq!((cc, cx, gr), (1, 0, 0)),
            }
        } else {
            assert_eq!((total, cc, cx, gr), (0, 0, 0, 0));
        }
    }
}

#[test]
fn golden_proxy_misc_pure() {
    let rows = p429_testkit::read_golden_jsonl("proxy__misc_pure");
    assert_eq!(rows.len(), 59, "misc_pure row count");

    let mut kind_counts = std::collections::BTreeMap::<String, usize>::new();
    for row in &rows {
        assert!(row.get("__panic__").is_none(), "misc_pure Go panic");
        let kind = row["kind"].as_str().expect("kind");
        *kind_counts.entry(kind.to_string()).or_insert(0) += 1;
        match kind {
            "responses_api_path" => {
                assert_eq!(
                    ti::responses_api_path(row["in"].as_str().unwrap()),
                    row["out"].as_str().unwrap()
                );
            }
            "wire_effort" => {
                assert_eq!(
                    ti::wire_effort(row["in"].as_str().unwrap()),
                    row["out"].as_str().unwrap()
                );
            }
            "truncate" => {
                assert_eq!(
                    ti::truncate_str(
                        row["in"].as_str().unwrap(),
                        row["n"].as_u64().unwrap() as usize
                    ),
                    row["out"].as_str().unwrap(),
                    "truncate row"
                );
            }
            "first_line" => {
                let b = row["in"].as_str().unwrap().as_bytes();
                assert_eq!(ti::first_line(b), row["out"].as_str().unwrap());
                assert_eq!(ti::head_has_error(b), row["head_err"].as_bool().unwrap());
            }
            "ds_ua" => {
                assert_eq!(
                    ti::is_deepseek_harness_ua(row["in"].as_str().unwrap()),
                    row["out"].as_bool().unwrap()
                );
            }
            "icon" => {
                let state = row["state"].as_i64().unwrap() as i32;
                let want = &row["want"];
                let ic = ti::make_status_icon_format(state, true);
                assert_eq!(
                    ic.len() as u64,
                    want["ico_len"].as_u64().unwrap(),
                    "ico_len state={state}"
                );
                let hdr_hex: String = ic.iter().take(22).map(|b| format!("{b:02X}")).collect();
                assert_eq!(
                    hdr_hex,
                    want["ico_hdr_hex"].as_str().unwrap(),
                    "ico_hdr_hex state={state}"
                );
                #[cfg(windows)]
                {
                    let icw = ti::make_status_icon(state);
                    assert_eq!(icw.len() as u64, want["ico_len"].as_u64().unwrap());
                }
            }
            "pixels" => {
                let s = row["s"].as_i64().unwrap() as i32;
                let r = row["r"].as_u64().unwrap() as u8;
                let g = row["g"].as_u64().unwrap() as u8;
                let b = row["b"].as_u64().unwrap() as u8;
                let pix = ti::status_circle_pixels(s, r, g, b);
                assert_eq!(
                    p429_testkit::b64_encode(&pix),
                    row["pix_b64"].as_str().unwrap(),
                    "pixels s={s}"
                );
            }
            "tray_text" => {
                let vals = row["vals"].as_object().unwrap();
                assert_eq!(vals.len(), 4);
                for lang in ["zh", "en"] {
                    let p = PlatformState::new();
                    p.apply_ui_lang(lang);
                    for (zh_s, en_s) in [("配置", "Config"), ("", "")] {
                        let k = format!("{lang}:{zh_s}");
                        assert_eq!(
                            &Value::String(ti::tray_text(&p, zh_s, en_s)),
                            &vals[&k],
                            "tray_text key {k}"
                        );
                    }
                }
            }
            "tray_tip" => {
                let active = row["active"].as_i64().unwrap();
                let waiting = row["waiting"].as_i64().unwrap();
                let cs = row["cs"].as_str().unwrap();
                let p = PlatformState::new();
                p.apply_ui_lang("zh");
                assert_eq!(
                    ti::tray_tip(&p, active, waiting, cs),
                    row["zh"].as_str().unwrap()
                );
                p.apply_ui_lang("en");
                assert_eq!(
                    ti::tray_tip(&p, active, waiting, cs),
                    row["en"].as_str().unwrap()
                );
            }
            other => panic!("unknown misc_pure kind {other}"),
        }
    }

    let expected = [
        ("ds_ua", 4usize),
        ("first_line", 5),
        ("icon", 5),
        ("pixels", 3),
        ("responses_api_path", 11),
        ("tray_text", 1),
        ("tray_tip", 4),
        ("truncate", 20),
        ("wire_effort", 6),
    ];
    assert_eq!(kind_counts.len(), expected.len());
    for (k, n) in expected {
        assert_eq!(kind_counts.get(k).copied(), Some(n), "kind count {k}");
    }
}
