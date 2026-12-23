use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use p429_pipeline::FlightTap;
use p429_recorder::test_internals::fmt_obs_dur;
use p429_recorder::{
    classify_cache_observation, conv_key_of, find_req_body, fmt_cache_age, fmt_tokens,
    mark_client_gone, obs_key_of, stage_color, ArchivedLineage, CacheObsEntry, CacheObsKind,
    CacheObsRow, FinishedFlight, Flight, FlightRegistry, RecorderState, CACHE_OBS_MAX_KEY_LEN,
    DEFAULT_CACHE_TTL_SECS, FLIGHT_CONTENT_CAP, LINEAGE_ARCHIVE_CAP, STAGE_ATTEMPT, STAGE_FORWARD,
};

#[test]
fn flight_content_cap_and_newline_boundary_alignment() {
    assert_eq!(FLIGHT_CONTENT_CAP, 256 * 1024);
    let f = Flight::new(1, SystemTime::now());
    assert!(!f.has_full_content());

    // Window of last CAP bytes starts 12 'p' bytes before the first "\n\n" (at S=CAP+988).
    let cap = FLIGHT_CONTENT_CAP;
    let l = 1000usize;
    let q = cap - 20;
    let mut raw = vec![b'p'; l];
    raw.extend_from_slice(b"\n\nMARKER");
    raw.extend(std::iter::repeat(b'q').take(q));
    assert_eq!(raw.len() - cap, 988);
    f.append_content(&raw);
    let c = f.snapshot_content();
    let mut expected = b"MARKER".to_vec();
    expected.extend(std::iter::repeat(b'q').take(q));
    assert_eq!(
        c, expected,
        "tail aligns after first \\n\\n inside cut window"
    );
    assert_eq!(c.len(), cap - 14);
    assert_eq!(
        f.snapshot_full_content(),
        raw,
        "full copy keeps every byte uncapped"
    );
    assert!(f.has_full_content());

    // Cut window with NO "\n\n" keeps the full last CAP bytes even mid-line.
    let g = Flight::new(2, SystemTime::now());
    let plain = vec![b'x'; cap + 500];
    g.append_content(&plain);
    assert_eq!(g.snapshot_content(), vec![b'x'; cap]);

    // Downstream side mirrors upstream side and tracks down flags independently.
    let d = Flight::new(3, SystemTime::now());
    assert!(!d.has_content_down());
    assert!(!d.has_full_content_down());
    assert_eq!(d.snapshot_content_down(), Vec::<u8>::new());
    assert!(d.snapshot_content_down_opt().is_none());
    d.append_content_down(&raw);
    assert!(d.has_content_down());
    assert!(d.has_full_content_down());
    assert_eq!(d.snapshot_full_content_down(), raw);
    assert_eq!(d.snapshot_content_down(), expected);
}

#[test]
fn flight_full_store_transitions_and_req_truncation() {
    // Full store ON: no truncation, full buffers recorded.
    let f = Flight::new(1, SystemTime::now());
    assert!(f.full_store_enabled());
    let big: Vec<u8> = (0..FLIGHT_CONTENT_CAP + 100)
        .map(|i| (i % 251) as u8)
        .collect();
    f.set_req_body(&big);
    assert!(!f.req_trunc());
    assert_eq!(f.snapshot_req_body(), big);
    assert!(f.has_req_body());
    f.set_req_down(&big);
    assert!(!f.req_down_trunc());
    assert!(f.has_req_down());
    assert!(f.req_down_len_nonnull());
    assert_eq!(f.snapshot_req_down_opt(), Some(big.clone()));

    // full_store toggled off mid-stream AFTER bytes already recorded -> full_partial drops partial full copy.
    f.append_content(b"before-off");
    assert!(f.has_full_content());
    assert_eq!(f.snapshot_full_content(), b"before-off");
    f.set_full_store(false);
    f.append_content(b"after-off");
    assert!(
        !f.has_full_content(),
        "flap off-on loses complete full copy"
    );
    assert_eq!(f.snapshot_full_content(), Vec::<u8>::new());
    assert!(f.snapshot_full_content_opt().is_none());
    assert!(f.snapshot().full_partial);
    f.set_full_store(true);
    f.append_content(b"after-on-again");
    assert!(
        !f.has_full_content(),
        "once full_partial, turning full_store back on does not resume full copy"
    );
    assert!(
        f.snapshot_content().ends_with(b"after-on-again"),
        "capped tail still records"
    );

    // Fresh flight opened with full_store OFF from the start.
    let g = Flight::new(2, SystemTime::now());
    g.set_full_store(false);
    g.set_req_body(&big);
    assert!(g.req_trunc());
    assert_eq!(g.snapshot_req_body(), big[..FLIGHT_CONTENT_CAP].to_vec());
    g.set_req_down(&big);
    assert!(g.req_down_trunc());
    assert_eq!(g.snapshot_req_down(), big[..FLIGHT_CONTENT_CAP].to_vec());
    g.append_content(b"abc");
    assert!(!g.has_full_content());
    g.append_content_down(b"def");
    assert!(!g.has_full_content_down());
    assert!(g.snapshot().full_partial_down);

    // Exact cap boundary is NOT truncated (strict `>`).
    let h = Flight::new(3, SystemTime::now());
    h.set_full_store(false);
    let exact = vec![b'z'; FLIGHT_CONTENT_CAP];
    h.set_req_body(&exact);
    assert!(!h.req_trunc());
    assert_eq!(h.snapshot_req_body(), exact);
    // set_req_body_opt(None) clears body and truncation flag (Go SetReqBody(nil)).
    h.set_req_body_opt(None);
    assert!(!h.has_req_body());
    assert!(!h.req_trunc());
}

#[test]
fn flight_model_real_model_display_effort_and_responses_raw() {
    let f = Flight::new(1, SystemTime::now());
    assert_eq!(f.real_model(), "");
    assert_eq!(f.model_display(), "");
    f.set_models("orig", "");
    assert_eq!(f.model_display(), "orig");
    assert_eq!(f.real_model(), "orig");
    f.set_effort("high");
    assert_eq!(f.model_display(), "orig [high]");
    assert_eq!(f.real_model(), "orig");
    f.set_target_model("target");
    assert_eq!(f.model_display(), "orig -> [high] target");
    assert_eq!(f.real_model(), "target");
    f.set_compact_effort("medium");
    assert_eq!(f.compact_effort_value(), "medium");
    assert_eq!(
        f.model_display(),
        "orig -> [medium] target",
        "compactEffort beats route effort"
    );
    f.set_target_model("orig");
    assert_eq!(
        f.model_display(),
        "orig [medium]",
        "same target omits arrow, appends compact effort"
    );
    f.set_effort("");
    assert_eq!(f.model_display(), "orig [medium]");
    f.set_compact_effort("");
    f.set_target_model("target");
    f.set_upstream_model("returned-upstream");
    assert_eq!(f.real_model(), "returned-upstream");
    f.set_translated("responses-raw");
    assert!(f.responses_raw());
    f.set_translated("responses");
    assert!(!f.responses_raw());

    // AddFinished model composition appends " -> upstreamModel" when upstream differs from target & orig.
    let rec = RecorderState::new();
    rec.finished.add_finished(&f);
    let rows = rec.finished.snapshot();
    assert_eq!(rows[0].model, "orig -> target -> returned-upstream");
    assert_eq!(rows[0].upstream_model, "returned-upstream");
    assert_eq!(rows[0].real_model, "returned-upstream");

    // Bare orig only when upstream differs from orig appends -> upstream too.
    let g = Flight::new(2, SystemTime::now());
    g.set_models("orig", "target");
    g.set_upstream_model("third-model");
    rec.finished.add_finished(&g);
    assert_eq!(
        rec.finished.snapshot()[1].model,
        "orig -> target -> third-model"
    );
}

#[test]
fn flight_tool_calls_tag_matches_go_format() {
    let f = Flight::default();
    assert_eq!(f.tool_calls_tag(), "");
    f.note_tool_call("");
    f.note_tool_call("Bash");
    f.note_tool_call("Read");
    f.note_tool_call("Bash");
    f.note_tool_call("Bash");
    assert_eq!(f.tool_calls_tag(), "[Bash*3][Read*1]");
    f.note_tool_call_empty("Read");
    f.note_tool_call_empty("Bash");
    f.note_tool_call_empty("Nobody");
    assert_eq!(f.tool_calls_tag(), "[Bash*3][Read*0]");
    f.note_tool_call("Read"); // Read now has 2 calls -> raw count *2 even with one empty mark
    assert_eq!(f.tool_calls_tag(), "[Bash*3][Read*2]");
}

#[test]
fn flight_stage_color_timing_and_attempt_ms() {
    assert_eq!(stage_color(0), 0);
    assert_eq!(stage_color(1), 1);
    assert_eq!(stage_color(2), 1);
    assert_eq!(stage_color(3), 2);
    assert_eq!(stage_color(99), 2);
    assert_eq!(stage_color(-1), 0);

    let f = Flight::new(1, SystemTime::now());
    f.stage_start
        .store(1_000_000_000, std::sync::atomic::Ordering::SeqCst);
    assert!(f.stage_ms() > 1_000_000, "elapsed ms from stage_start");

    // Same color transition stage 1 -> stage 2 must NOT reset stage_start.
    f.set_stage(1);
    let s1 = f.stage_start.load(std::sync::atomic::Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(5));
    f.set_stage(2);
    assert_eq!(f.stage_start.load(std::sync::atomic::Ordering::SeqCst), s1);
    assert_eq!(f.stage.load(std::sync::atomic::Ordering::SeqCst), 2);
    // Color change 2 (yellow) -> 3 (green) resets stage_start.
    std::thread::sleep(Duration::from_millis(5));
    f.set_stage(3);
    assert!(f.stage_start.load(std::sync::atomic::Ordering::SeqCst) > s1);

    // AttemptMs: -1 when attempt_start == 0, non-negative elapsed ms otherwise.
    assert_eq!(f.attempt_ms(), -1);
    f.attempt_start
        .store(1, std::sync::atomic::Ordering::SeqCst);
    assert!(f.attempt_ms() > 0);
}

#[test]
fn mark_client_gone_rules() {
    let f = Flight::new(1, SystemTime::now());
    f.set_status(200);
    mark_client_gone(&f, false);
    assert_eq!(
        f.status(),
        499,
        "status 200 not delivered -> 499 even without client cancel"
    );

    let g = Flight::new(2, SystemTime::now());
    g.set_status(200);
    g.delivered.store(true, std::sync::atomic::Ordering::SeqCst);
    g.mark_client_gone(true);
    assert_eq!(g.status(), 200, "delivered stream keeps 200");

    let h = Flight::new(3, SystemTime::now());
    mark_client_gone(&h, true);
    assert_eq!(h.status(), 499, "status 0 + client cancelled -> 499");
    mark_client_gone(&h, false);
    assert_eq!(h.status(), 499, "non-200 stays unchanged");

    let k = Flight::new(4, SystemTime::now());
    mark_client_gone(&k, false);
    assert_eq!(k.status(), 0, "status 0 without client cancel unchanged");
    k.set_status(503);
    mark_client_gone(&k, true);
    assert_eq!(k.status(), 503);
}

#[test]
fn flight_tap_down_tap_backfills_archived_row() {
    let rec = RecorderState::new();
    let f = rec.new_flight();
    assert_eq!(f.id, 1);
    rec.flights.register(f.clone());
    f.append_content_down(b"early-down");
    f.set_search_guard(false);
    rec.add_finished(&f);
    assert_eq!(rec.finished.snapshot().len(), 1);

    // Simulate tw.finish writing the downstream tail AFTER archiving.
    let tap: Arc<dyn FlightTap> = f.clone();
    tap.append_content_down(b"+tw-finish-tail");
    f.set_search_guard(true);
    tap.refresh_archived_down();

    let row = &rec.finished.snapshot()[0];
    assert_eq!(row.content_down, b"early-down+tw-finish-tail".to_vec());
    assert_eq!(
        row.full_content_down.as_deref(),
        Some(b"early-down+tw-finish-tail".as_slice())
    );
    assert!(row.search_guard);

    // Bare Flight::new has empty Weak finished_ref -> refresh is a safe no-op, never panics.
    let bare = Flight::new(99, SystemTime::now());
    bare.append_content_down(b"x");
    bare.refresh_archived_down();

    // After clear_stats_data, refresh is a no-op on missing row.
    rec.finished.clear_stats_data();
    tap.refresh_archived_down();
    assert!(rec.finished.is_empty());
}

#[test]
fn find_req_body_prefers_in_flight_then_newest_finished_and_shape_helpers() {
    let rec = RecorderState::new();
    let f1 = Flight::new(10, SystemTime::now());
    f1.set_req_body(b"finished-old-body");
    f1.set_translated("responses");
    rec.finished.add_finished(&f1);
    let f2 = Flight::new(10, SystemTime::now());
    f2.set_req_body(b"inflight-body");
    f2.set_translated("");
    rec.flights.register(f2.clone());
    assert_eq!(
        find_req_body(&rec.flights, &rec.finished, 10),
        (b"inflight-body".to_vec(), String::new())
    );
    assert_eq!(
        rec.find_req_body(10),
        Some((b"inflight-body".to_vec(), String::new()))
    );

    // Finished newest-first when two finished rows share ID and none in-flight.
    rec.flights.unregister(10);
    let f3 = Flight::new(10, SystemTime::now());
    f3.set_req_body(b"finished-newer-body");
    f3.set_translated("chat");
    rec.finished.add_finished(&f3);
    assert_eq!(
        rec.find_req_body(10),
        Some((b"finished-newer-body".to_vec(), "chat".to_string()))
    );
    assert_eq!(rec.find_req_body(9999), None);
    assert_eq!(
        find_req_body(&rec.flights, &rec.finished, 9999),
        (Vec::new(), String::new())
    );

    // Registry snapshot sorted by id ascending.
    rec.flights.register(Flight::new(30, SystemTime::now()));
    rec.flights.register(Flight::new(5, SystemTime::now()));
    let ids: Vec<u64> = rec.flights.snapshot().iter().map(|f| f.id).collect();
    assert_eq!(ids, vec![5, 30]);
    let reg = FlightRegistry::new();
    assert_eq!(reg.next_id(), 1);
    assert_eq!(reg.next_id(), 2);
}

fn trim_row(id: u64, key: &str, start: SystemTime) -> FinishedFlight {
    FinishedFlight {
        id,
        conv_key: key.to_string(),
        start,
        ..Default::default()
    }
}

#[test]
fn trim_finished_all_go_cache_ttl_subtests() {
    let store = p429_recorder::FinishedStore::new();
    let now = SystemTime::now();
    let fresh = now;
    let stale = now - Duration::from_secs(3600);

    // Subtest 1: 14 rows cap 10, oldest row (index 0) protected S2, non-compensating leaves 11.
    let mut rows = vec![trim_row(0, "S2|route:a", fresh)];
    for i in 1..=13u64 {
        rows.push(trim_row(i, "S1|route:b", fresh));
    }
    store.replace_rows_for_test(rows);
    store.set_cap_only(10);
    store.trim_with_now(DEFAULT_CACHE_TTL_SECS, now);
    let got = store.snapshot();
    assert_eq!(got.len(), 11);
    assert_eq!(got[0].conv_key, "S2|route:a");
    let kept_ids: Vec<u64> = got[1..].iter().map(|r| r.id).collect();
    assert_eq!(kept_ids, (4u64..=13u64).collect::<Vec<_>>());

    // Subtest 2: superseded same-key row in window not protected.
    store.replace_rows_for_test(vec![trim_row(0, "K|r", fresh), trim_row(1, "K|r", fresh)]);
    store.set_cap_only(1);
    store.trim_with_now(DEFAULT_CACHE_TTL_SECS, now);
    let got = store.snapshot();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id, 1);

    // Subtest 3: row outside protection window not protected.
    store.replace_rows_for_test(vec![trim_row(0, "K|r", stale), trim_row(1, "", fresh)]);
    store.set_cap_only(1);
    store.trim_with_now(DEFAULT_CACHE_TTL_SECS, now);
    let got = store.snapshot();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id, 1);

    // Subtest 4: keyless row not protected.
    store.replace_rows_for_test(vec![trim_row(0, "", fresh), trim_row(1, "K|r", fresh)]);
    store.set_cap_only(1);
    store.trim_with_now(DEFAULT_CACHE_TTL_SECS, now);
    let got = store.snapshot();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id, 1);

    // Subtest 5: len <= cap does nothing even if protected logic irrelevant.
    store.replace_rows_for_test(vec![trim_row(0, "", stale), trim_row(1, "K|r", stale)]);
    store.set_cap_only(10);
    store.trim_with_now(DEFAULT_CACHE_TTL_SECS, now);
    assert_eq!(store.len(), 2);

    // Subtest 6: window all unprotected degenerates to FIFO.
    store.replace_rows_for_test(vec![
        trim_row(0, "", stale),
        trim_row(1, "K|r", stale),
        trim_row(2, "K|r", fresh),
        trim_row(3, "", stale),
    ]);
    store.set_cap_only(2);
    store.trim_with_now(DEFAULT_CACHE_TTL_SECS, now);
    let ids: Vec<u64> = store.snapshot().iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![2, 3]);

    // Exact TTL boundary: start + 300s == now is NOT protected (`now.Before` strict).
    store.replace_rows_for_test(vec![
        trim_row(0, "K|r", now - Duration::from_secs(300)),
        trim_row(1, "", now),
    ]);
    store.set_cap_only(1);
    store.trim_with_now(300, now);
    assert_eq!(
        store.snapshot()[0].id,
        1,
        "exact 300s boundary is outside strict window"
    );

    // set_cap stores cap and trims immediately.
    store.set_cap(0);
    assert_eq!(store.cap_value(), 0);
}

#[test]
fn add_finished_499_yellow_vs_green_anchor_rules() {
    // Yellow-light 499 (stage < 3) clears conv_key & obs_key, does not steal anchor from #1.
    let rec = RecorderState::new();
    let now = SystemTime::now();
    let mk = |id: u64, status: u16, stage: i32| {
        let f = Flight::new(id, now);
        f.set_conv_id("s1");
        f.set_conv_anchor("route:a");
        f.set_upstream_key("https://up|m");
        f.set_status(status);
        f.stage.store(stage, std::sync::atomic::Ordering::SeqCst);
        f
    };
    rec.finished.set_cap_only(200);
    rec.add_finished(&mk(1, 200, 3));
    rec.add_finished(&mk(2, 499, 2));
    let rows = rec.finished.snapshot();
    assert_eq!(rows[1].conv_key, "");
    assert_eq!(rows[1].obs_key, "");
    rec.finished.set_cap_only(1);
    rec.finished.trim_finished_locked();
    assert_eq!(
        rec.finished.len(),
        2,
        "yellow 499 does not steal anchor, #1 stays protected"
    );
    assert_eq!(rec.finished.snapshot()[0].id, 1);

    // Green-light 499 (stage >= 3) keeps conv_key & obs_key and refreshes anchor.
    let rec2 = RecorderState::new();
    rec2.finished.set_cap_only(200);
    rec2.add_finished(&mk(1, 200, 3));
    rec2.add_finished(&mk(3, 499, 3));
    let rows = rec2.finished.snapshot();
    assert_eq!(rows[1].conv_key, "s1|route:a");
    assert_eq!(rows[1].obs_key, "s1|https://up|m");
    rec2.finished.set_cap_only(1);
    rec2.finished.trim_finished_locked();
    assert_eq!(rec2.finished.len(), 1);
    assert_eq!(rec2.finished.snapshot()[0].id, 3);

    assert_eq!(conv_key_of("", "a"), "");
    assert_eq!(conv_key_of("sid", ""), "sid|");
    assert_eq!(
        conv_key_of("sid-1", "route:claude-*"),
        "sid-1|route:claude-*"
    );
    assert_eq!(obs_key_of("", "u"), "");
    assert_eq!(obs_key_of("s", ""), "");
    assert_eq!(
        obs_key_of("sid-1", "https://api.x.com|model-a"),
        "sid-1|https://api.x.com|model-a"
    );
    let long = "x".repeat(600);
    assert_eq!(obs_key_of(&long, "u").len(), CACHE_OBS_MAX_KEY_LEN);
    // Multibyte truncation never panics and produces valid UTF-8.
    let multibyte = "汉".repeat(200);
    let ok = obs_key_of(&multibyte, "模型");
    assert!(ok.len() >= 512);
    let _: &str = &ok;
}

#[test]
fn classify_cache_observation_boundaries() {
    use p429_recorder::{OBS_ALIVE, OBS_DEAD, OBS_NONE};
    let sec = 1_000_000_000i64;
    let min = 60 * sec;
    let cases: &[(i64, i64, i64, i64, i64, i32)] = &[
        (2000, 5000, 100, 0, 5 * min, OBS_ALIVE),
        (2000, 1900, 100, 0, 3 * min, OBS_ALIVE),
        (2000, 1880, 120, 0, 3 * min, OBS_NONE),
        (1000, 1200, 800, 0, 5 * min, OBS_NONE),
        (1000, 0, 3000, 0, 8 * min, OBS_DEAD),
        (1000, 400, 1600, 0, 8 * min, OBS_DEAD),
        (1000, 1000, 1000, 0, 8 * min, OBS_NONE),
        (0, 0, 3000, 0, 8 * min, OBS_NONE),
        (1000, 950, 50, 0, 5 * min, OBS_NONE),
        (1000, 5000, 100, 0, 0, OBS_NONE),
        (1000, 5000, 100, 0, -min, OBS_NONE),
        (1000, 0, 500, 0, 8 * min, OBS_NONE),
    ];
    for &(prev, cr, input, cc, iv, want) in cases {
        let (k, out_iv) = classify_cache_observation(prev, cr, input, cc, iv);
        assert_eq!(k, want, "case {prev},{cr},{input},{cc},{iv}");
        if k != OBS_NONE {
            assert_eq!(out_iv, iv);
        } else {
            assert_eq!(out_iv, 0);
        }
    }
}

#[test]
fn record_cache_obs_and_snapshot_cache_obs_exact_go_cases() {
    // Port of proxy TestRecordCacheObsLocked with explicit clock.
    let mut map: BTreeMap<String, CacheObsEntry> = BTreeMap::new();
    let t0 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let min_ns = 60 * 1_000_000_000i64;
    let stale = t0 - Duration::from_secs(3600);

    p429_recorder::test_internals::record_cache_obs_locked(
        &mut map,
        "u|m",
        CacheObsKind::Alive,
        5 * min_ns,
        t0,
    );
    assert_eq!(map["u|m"].alive_at, Some(t0));

    map.get_mut("u|m").unwrap().alive_at = Some(stale);
    p429_recorder::test_internals::record_cache_obs_locked(
        &mut map,
        "u|m",
        CacheObsKind::Alive,
        3 * min_ns,
        t0 + Duration::from_secs(10),
    );
    assert_eq!(
        map["u|m"].alive_at,
        Some(stale),
        "smaller alive leaves formation clock"
    );
    p429_recorder::test_internals::record_cache_obs_locked(
        &mut map,
        "u|m",
        CacheObsKind::Alive,
        9 * min_ns,
        t0 + Duration::from_secs(20),
    );
    assert_eq!(
        map["u|m"].alive_at,
        Some(t0 + Duration::from_secs(20)),
        "larger alive resets clock"
    );

    p429_recorder::test_internals::record_cache_obs_locked(
        &mut map,
        "u|m",
        CacheObsKind::Dead,
        20 * min_ns,
        t0 + Duration::from_secs(30),
    );
    p429_recorder::test_internals::record_cache_obs_locked(
        &mut map,
        "u|m",
        CacheObsKind::Dead,
        30 * min_ns,
        t0 + Duration::from_secs(40),
    );
    p429_recorder::test_internals::record_cache_obs_locked(
        &mut map,
        "u2|m2",
        CacheObsKind::Alive,
        1 * min_ns,
        t0,
    );
    {
        let e = &map["u|m"];
        assert_eq!(e.alive_max_ns, 9 * min_ns);
        assert_eq!(e.dead_min_ns, 20 * min_ns);
        assert_eq!(e.samples, 5);
    }
    assert_eq!(map["u2|m2"].alive_max_ns, 1 * min_ns);
    assert_eq!(map["u2|m2"].samples, 1);

    map.get_mut("u|m").unwrap().alive_at = Some(stale);
    p429_recorder::test_internals::record_cache_obs_locked(
        &mut map,
        "u|m",
        CacheObsKind::Alive,
        25 * min_ns,
        t0 + Duration::from_secs(100),
    );
    {
        let e = &map["u|m"];
        assert_eq!(e.alive_max_ns, 25 * min_ns);
        assert_eq!(e.dead_min_ns, 0);
        assert_eq!(e.dead_at, None);
        assert_eq!(e.samples, 1);
        assert_eq!(e.alive_at, Some(t0 + Duration::from_secs(100)));
    }

    map.get_mut("u|m").unwrap().alive_at = Some(stale);
    p429_recorder::test_internals::record_cache_obs_locked(
        &mut map,
        "u|m",
        CacheObsKind::Dead,
        40 * min_ns,
        t0 + Duration::from_secs(110),
    );
    {
        let e = &map["u|m"];
        assert_eq!(e.alive_max_ns, 25 * min_ns);
        assert_eq!(e.dead_min_ns, 40 * min_ns);
        assert_eq!(e.samples, 2);
        assert_eq!(e.alive_at, Some(stale));
        assert_eq!(e.dead_at, Some(t0 + Duration::from_secs(110)));
    }

    map.get_mut("u|m").unwrap().dead_at = Some(stale);
    p429_recorder::test_internals::record_cache_obs_locked(
        &mut map,
        "u|m",
        CacheObsKind::Dead,
        10 * min_ns,
        t0 + Duration::from_secs(120),
    );
    {
        let e = &map["u|m"];
        assert_eq!(e.alive_max_ns, 0);
        assert_eq!(e.alive_at, None);
        assert_eq!(e.dead_min_ns, 10 * min_ns);
        assert_eq!(e.samples, 1);
        assert_eq!(e.dead_at, Some(t0 + Duration::from_secs(120)));
    }

    // Snapshot formatting & sorting exact port of TestSnapshotCacheObs.
    let store = p429_recorder::FinishedStore::new();
    assert_eq!(store.snapshot_cache_obs(t0), Vec::<CacheObsRow>::new());
    let mut seed = BTreeMap::new();
    seed.insert(
        "https://api.kimi.com/coding|k3-256k".to_string(),
        CacheObsEntry {
            alive_max_ns: 23 * min_ns + 30 * 1_000_000_000,
            dead_min_ns: 41 * min_ns + 5 * 1_000_000_000,
            samples: 12,
            alive_at: None,
            dead_at: None,
        },
    );
    seed.insert(
        "http://a.com|m".to_string(),
        CacheObsEntry {
            alive_max_ns: 102 * min_ns,
            samples: 3,
            ..Default::default()
        },
    );
    seed.insert(
        "https://b.com|d".to_string(),
        CacheObsEntry {
            dead_min_ns: 7 * min_ns + 9 * 1_000_000_000,
            samples: 2,
            ..Default::default()
        },
    );
    store.replace_cache_obs_for_test(seed);
    let got = store.snapshot_cache_obs(t0);
    let want = vec![
        CacheObsRow {
            url: "a.com".into(),
            model: "m".into(),
            alive: "1:42:00".into(),
            dead: "".into(),
            samples: 3,
            alive_age: "".into(),
            dead_age: "".into(),
        },
        CacheObsRow {
            url: "api.kimi.com/coding".into(),
            model: "k3-256k".into(),
            alive: "23:30".into(),
            dead: "41:05".into(),
            samples: 12,
            alive_age: "".into(),
            dead_age: "".into(),
        },
        CacheObsRow {
            url: "b.com".into(),
            model: "d".into(),
            alive: "".into(),
            dead: "07:09".into(),
            samples: 2,
            alive_age: "".into(),
            dead_age: "".into(),
        },
    ];
    assert_eq!(got, want);

    // DeadAt 90s ago, AliveAt set but no AliveMax -> AliveAge must stay "".
    let mut m2 = store.cache_obs_snapshot_entries();
    let b = m2.get_mut("https://b.com|d").unwrap();
    b.dead_at = Some(t0 - Duration::from_secs(90));
    b.alive_at = Some(t0 - Duration::from_secs(180));
    store.replace_cache_obs_for_test(m2);
    let got2 = store.snapshot_cache_obs(t0);
    assert_eq!(got2[2].dead_age, "1:30");
    assert_eq!(got2[2].alive_age, "");
    assert_eq!(got2[0].alive_age, "");
    assert_eq!(got2[1].alive_age, "");

    // Cut helper details and fmt_obs_dur / fmt_cache_age.
    assert_eq!(fmt_obs_dur(0), "00:00");
    assert_eq!(fmt_obs_dur(30 * 1_000_000_000), "00:30");
    assert_eq!(fmt_cache_age(3_665 * 1_000_000_000), "1:01:05");
    assert_eq!(fmt_cache_age(75 * 1_000_000_000), "1:15");

    // strings.Cut semantics: model is everything after FIRST '|', url has scheme stripped once.
    let mut m3 = BTreeMap::new();
    m3.insert(
        "https://http://h|mod|extra".to_string(),
        CacheObsEntry {
            alive_max_ns: 60_000_000_000,
            samples: 1,
            ..Default::default()
        },
    );
    store.replace_cache_obs_for_test(m3);
    let r3 = store.snapshot_cache_obs(t0);
    assert_eq!(
        r3[0].url, "h",
        "sequential TrimPrefix https:// then http:// on updated url"
    );
    assert_eq!(
        r3[0].model, "mod|extra",
        "model is everything after first '|'"
    );
    assert_eq!(r3[0].alive, "01:00");
}

#[test]
fn cache_obs_pairing_across_consecutive_finished_flights() {
    let rec = RecorderState::new();
    let base = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    rec.set_cache_obs_clock_for_test(base);

    // Session s1 on upstream https://u1|m1.
    let mk =
        |id: u64, conv: &str, up_key: &str, start_offset_s: u64, in_tok: i64, cr: i64, cc: i64| {
            let f = Flight::new(
                id,
                base - Duration::from_secs(7200) + Duration::from_secs(start_offset_s),
            );
            f.set_conv_id(conv);
            f.set_upstream_key(up_key);
            f.set_usage_totals(in_tok, cr, cc, 10);
            f
        };

    // Flight 1: cache_read=2000, later flight 2 at +5min hits 100% -> alive lower bound 5min.
    let f1 = mk(1, "s1", "https://u1|m1", 0, 0, 2000, 0);
    rec.add_finished(&f1);
    assert!(
        rec.snapshot_cache_obs().is_empty(),
        "single flight has no pair yet"
    );

    let f2 = mk(2, "s1", "https://u1|m1", 300, 0, 2000, 0);
    rec.set_cache_obs_clock_for_test(base + Duration::from_secs(10));
    rec.add_finished(&f2);
    let rows = rec.snapshot_cache_obs();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].url, "u1");
    assert_eq!(rows[0].model, "m1");
    assert_eq!(rows[0].alive, "05:00");
    assert_eq!(rows[0].dead, "");
    assert_eq!(rows[0].samples, 1);
    assert_eq!(
        rows[0].alive_age, "0:00",
        "bound formed at clock t=base+10, now still base+10 -> age 0"
    );

    // Advance observation clock by 40s and add a supporting smaller alive (6min? larger -> resets clock;
    // use 4min smaller -> alive_max stays 5min, age clock NOT reset).
    let f3 = mk(3, "s1", "https://u1|m1", 600, 0, 2000, 0); // start gap from f2 (300) = 300s (5min equal -> not > max)
    rec.set_cache_obs_clock_for_test(base + Duration::from_secs(50));
    rec.add_finished(&f3);
    let rows = rec.snapshot_cache_obs();
    assert_eq!(rows[0].alive, "05:00");
    assert_eq!(rows[0].samples, 2);
    assert_eq!(
        rows[0].alive_age, "0:40",
        "40s since bound formed, unchanged value keeps age clock"
    );

    // Cross-session same upstream_key does NOT pair on obs_key, but accumulates into same map key when paired.
    let other_sess = mk(4, "s2-other", "https://u1|m1", 700, 200, 2000, 0);
    rec.add_finished(&other_sess);
    let rows = rec.snapshot_cache_obs();
    assert_eq!(
        rows[0].samples, 2,
        "different conv_id has no prev with its obs_key"
    );

    // Middle-band observation (60% hit) on a FOLLOW-ON in s1 breaks pairing scan immediately even if
    // an older s1 row would have formed a dead observation: flight.go:812 `break` runs regardless of kind.
    // Construct: f3 cr=2000; f4 same obs_key with cur_cr=0 but PREV cr=0 so death can't trigger?
    // Simpler explicit break test: fA prev has cr=2000, fB middle band (prev_cr>0, rate 60% => ObsNone) breaks,
    // then fC dead with cr=0 pairs with fB (cr>0? fB cr is middle >0 so fC pairs with fB!). To isolate scan break,
    // seed two finished rows with same obs_key manually: newest prev has cr=0 (no death), older prev has cr=5000,
    // cur has cr=0 -> scanning newest prev finds kind None and MUST break (not fall through to older cr=5000 prev).
    let rec_break = RecorderState::new();
    rec_break.set_cache_obs_clock_for_test(base);
    let older = FinishedFlight {
        id: 1,
        conv_id: "s".into(),
        obs_key: "s|https://u|m".into(),
        upstream_key: "https://u|m".into(),
        cache_read: 5000,
        start: base - Duration::from_secs(1000),
        ..Default::default()
    };
    let newest = FinishedFlight {
        id: 2,
        conv_id: "s".into(),
        obs_key: "s|https://u|m".into(),
        upstream_key: "https://u|m".into(),
        cache_read: 0,
        start: base - Duration::from_secs(500),
        ..Default::default()
    };
    rec_break
        .finished
        .replace_rows_for_test(vec![older, newest]);
    let cur = Flight::new(3, base - Duration::from_secs(100));
    cur.set_conv_id("s");
    cur.set_upstream_key("https://u|m");
    cur.set_usage_totals(2000, 0, 0, 5);
    rec_break.add_finished(&cur);
    assert!(
        rec_break.snapshot_cache_obs().is_empty(),
        "scan must break on newest same-obs_key row even when its kind is ObsNone"
    );

    // Contrast: without the middle cr=0 row, cur pairs with cr=5000 older row and records Dead.
    let rec_pos = RecorderState::new();
    rec_pos.set_cache_obs_clock_for_test(base);
    rec_pos.finished.replace_rows_for_test(vec![FinishedFlight {
        id: 1,
        conv_id: "s".into(),
        obs_key: "s|https://u|m".into(),
        upstream_key: "https://u|m".into(),
        cache_read: 5000,
        start: base - Duration::from_secs(1000),
        ..Default::default()
    }]);
    let cur2 = Flight::new(3, base - Duration::from_secs(100));
    cur2.set_conv_id("s");
    cur2.set_upstream_key("https://u|m");
    cur2.set_usage_totals(2000, 0, 0, 5);
    rec_pos.add_finished(&cur2);
    let rows_pos = rec_pos.snapshot_cache_obs();
    assert_eq!(rows_pos.len(), 1);
    assert_eq!(rows_pos[0].dead, "15:00");
    assert_eq!(rows_pos[0].alive, "");
    assert_eq!(rows_pos[0].samples, 1);

    // Yellow-light 499 clears obs_key so it never pairs nor becomes prev (since its obsKey stored as "").
    let rec_499 = RecorderState::new();
    rec_499.set_cache_obs_clock_for_test(base);
    let p1 = mk(1, "s", "https://u|m", 0, 0, 2000, 0);
    rec_499.add_finished(&p1);
    let p2 = mk(2, "s", "https://u|m", 100, 2000, 0, 0);
    p2.set_status(499);
    p2.stage.store(2, std::sync::atomic::Ordering::SeqCst);
    rec_499.add_finished(&p2);
    assert!(
        rec_499.snapshot_cache_obs().is_empty(),
        "yellow 499 does not pair"
    );
    let p3 = mk(3, "s", "https://u|m", 1000, 0, 2000, 0);
    rec_499.add_finished(&p3);
    let rows_499 = rec_499.snapshot_cache_obs();
    assert_eq!(
        rows_499.len(),
        1,
        "#3 pairs with #1 (skips obs-less #2), interval 1000s"
    );
    assert_eq!(rows_499[0].alive, "16:40");

    rec.clear_cache_obs_clock_for_test();
}

#[test]
fn store_add_finished_has_no_heat_or_log_side_effects_but_recorder_add_does() {
    let rec = RecorderState::new();
    let f = Flight::new(1, SystemTime::now());
    f.set_usage_totals(120, 50, 10, 42);
    rec.finished.add_finished(&f);
    assert_eq!(rec.finished.len(), 1);
    assert!(rec.heat.slots_array().iter().all(|s| s.slot == 0));
    assert!(
        rec.logs.is_empty(),
        "FinishedStore::add_finished does not write log ring"
    );

    let f2 = Flight::new(2, SystemTime::now());
    f2.set_usage_totals(120, 50, 10, 42);
    rec.add_finished(&f2);
    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert_eq!(
        rec.heat.at(now_sec),
        [1, 42, 120, 0, 0],
        "[req,out,in,up,down]"
    );
    assert_eq!(rec.logs.len(), 1);
    assert!(rec.logs.window(0, 1)[0].contains("[flight] #2 archived 0 bytes stage=0"));

    // count_tokens excluded from heat but included in finished/archive.
    let ct = Flight::new(3, SystemTime::now());
    ct.set_count_tokens(true);
    ct.set_usage_totals(99, 0, 0, 0);
    rec.add_finished(&ct);
    assert_eq!(
        rec.heat.at(now_sec),
        [1, 42, 120, 0, 0],
        "count_tokens adds no heat req"
    );
    assert_eq!(rec.finished.len(), 3);

    // 499 interrupted streams DO count toward heat (`flight.go:835`).
    let gone = Flight::new(4, SystemTime::now());
    gone.set_status(499);
    rec.add_finished(&gone);
    assert_eq!(
        rec.heat.at(now_sec)[0],
        2,
        "499 stream increments req count"
    );
}

#[test]
fn clear_stats_and_reset_all_for_test_semantics() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("config.json");
    std::fs::write(&cfg, b"{}").unwrap();
    let rec = RecorderState::new();
    rec.set_heat_dir_from_config_path(&cfg);
    assert_eq!(rec.heat.path(), Some(dir.path().join("heatmap.dat")));

    rec.stats.add_active(2);
    rec.stats.add_waiting(3);
    rec.stats.add_token_totals(100, 20, 5, 50);
    rec.stats
        .bytes_up
        .store(11, std::sync::atomic::Ordering::SeqCst);
    rec.stats
        .bytes_down
        .store(22, std::sync::atomic::Ordering::SeqCst);
    rec.stats
        .status_retries
        .store(4, std::sync::atomic::Ordering::SeqCst);
    rec.stats
        .classifier_hits
        .store(6, std::sync::atomic::Ordering::SeqCst);
    rec.stats
        .classifier_rewrites_grok
        .store(7, std::sync::atomic::Ordering::SeqCst);
    rec.stats.reset_sample_cap(5);
    rec.stats.push_first_byte(123);
    rec.stats.add_model_usage("m", 1, 2, 3, 4);
    rec.flights.register(Flight::new(99, SystemTime::now()));
    let live_f = Flight::new(1, SystemTime::now());
    live_f.set_usage_totals(10, 10, 0, 5);
    rec.add_finished(&live_f);
    rec.logs.append("keep-log\n");
    let logs_before_clear = rec.logs.len();
    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert_ne!(rec.heat.at(now_sec), [0; 5]);

    rec.clear_stats(10);
    let snap = rec.stats.snapshot();
    assert_eq!(snap.active, 2, "active untouched by clearStats");
    assert_eq!(snap.waiting, 3, "waiting untouched by clearStats");
    assert_eq!(snap.input_tokens, 0);
    assert_eq!(snap.cache_read, 0);
    assert_eq!(snap.cache_creation, 0);
    assert_eq!(snap.output_tokens, 0);
    assert_eq!(snap.bytes_up, 0);
    assert_eq!(snap.bytes_down, 0);
    assert_eq!(snap.status_retries, 0);
    assert_eq!(snap.classifier_hits, 0);
    assert_eq!(
        snap.classifier_rewrites_grok, 7,
        "main.go clearStats omits ClassifierRewritesGrok (main.go:94-103) — exact quirk preserved"
    );
    assert!(snap.model_stats.is_empty());
    assert_eq!(rec.stats.recent_latency(), (0.0, 0.0));
    assert_eq!(rec.stats.sample_cap(), 10);
    assert_eq!(rec.finished.len(), 0);
    assert_eq!(rec.finished.archive_snapshot().len(), 0);
    assert!(rec.snapshot_cache_obs().is_empty());
    assert_eq!(rec.heat.at(now_sec), [0; 5]);
    assert!(
        rec.flights.get(99).is_some(),
        "in-flight map untouched by clear_stats"
    );
    assert_eq!(
        rec.logs.len(),
        logs_before_clear,
        "log ring untouched by clear_stats"
    );
    let heat_file = std::fs::read(dir.path().join("heatmap.dat")).unwrap();
    assert_eq!(heat_file, b"{\"v\":2,\"slots\":null}");

    // zero_all_for_test zeroes everything including active/waiting/classifier_rewrites_grok.
    rec.stats.zero_all_for_test();
    let s2 = rec.stats.snapshot();
    assert_eq!(
        (s2.active, s2.waiting, s2.classifier_rewrites_grok),
        (0, 0, 0)
    );

    // reset_all_for_test gives pristine recorder state while preserving disk path bindings.
    rec.flights
        .next_id
        .store(500, std::sync::atomic::Ordering::SeqCst);
    rec.logs.append("x");
    rec.reset_all_for_test();
    assert_eq!(rec.flights.len(), 0);
    assert_eq!(rec.flights.next_id(), 1);
    assert_eq!(rec.logs.len(), 0);
    assert_eq!(rec.finished.cap_value(), 15);
    assert_eq!(rec.finished.len(), 0);
    assert_eq!(rec.stats.sample_cap(), 0);
    assert_eq!(rec.heat.path(), Some(dir.path().join("heatmap.dat")));
    assert_eq!(rec.default_cache_ttl_secs, DEFAULT_CACHE_TTL_SECS);
}

#[test]
fn recorder_custom_default_cache_ttl_secs_used_by_add_finished_and_trim() {
    let mut rec = RecorderState::new();
    rec.default_cache_ttl_secs = 30; // custom short protection window
    let base = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    rec.set_cache_obs_clock_for_test(base);
    let mut r0 = FinishedFlight {
        id: 1,
        conv_key: "k".into(),
        start: base - Duration::from_secs(40),
        ..Default::default()
    };
    r0.upstream_key = "u".into();
    let r1 = FinishedFlight {
        id: 2,
        start: base,
        ..Default::default()
    };
    rec.finished
        .replace_all_for_test(vec![r0, r1], Vec::<ArchivedLineage>::new());
    rec.finished.set_cap_only(1);
    rec.trim_finished();
    assert_eq!(
        rec.finished.snapshot()[0].id,
        2,
        "40s > custom 30s TTL so old anchor evicted"
    );

    // Inside 30s window it IS protected (leaving 2 rows non-compensatingly).
    rec.finished.replace_all_for_test(
        vec![
            FinishedFlight {
                id: 1,
                conv_key: "k".into(),
                start: base - Duration::from_secs(20),
                ..Default::default()
            },
            FinishedFlight {
                id: 2,
                start: base,
                ..Default::default()
            },
        ],
        Vec::new(),
    );
    rec.trim_finished();
    assert_eq!(rec.finished.len(), 2);
}

#[test]
fn lineage_archive_4096_and_finished_cap_independence() {
    let store = p429_recorder::FinishedStore::new();
    store.set_cap(2);
    for i in 1u64..=20 {
        let f = Flight::new(i, SystemTime::now());
        f.set_last_flight(i.saturating_sub(1));
        f.set_usage_totals(i as i64, 1, 2, 3);
        store.add_finished(&f);
    }
    assert_eq!(store.len(), 2);
    assert_eq!(store.archive_snapshot().len(), 20);
    assert_eq!(store.archive_snapshot()[0].id, 1);
    assert_eq!(store.archive_snapshot().last().unwrap().id, 20);
    assert_eq!(store.len(), 2);
    assert_eq!(LINEAGE_ARCHIVE_CAP, 4096);
}

#[test]
fn flight_snapshot_fields_and_default_struct_update_compatibility() {
    let f = Flight::new(7, SystemTime::now());
    f.set_models("a", "b");
    f.set_usage_totals(1, 2, 3, 4);
    f.bytes.store(99, std::sync::atomic::Ordering::SeqCst);
    f.phase.store(1, std::sync::atomic::Ordering::SeqCst);
    let s = f.snapshot();
    assert_eq!(s.id, 7);
    assert_eq!((s.orig_model.as_str(), s.target_model.as_str()), ("a", "b"));
    assert_eq!(
        (s.in_tokens, s.cache_read, s.cache_creation, s.out_tokens),
        (1, 2, 3, 4)
    );
    assert_eq!(s.bytes, 99);
    assert_eq!(s.phase, 1);

    let row = FinishedFlight {
        id: 1,
        no_stop: true,
        ..Default::default()
    };
    assert!(row.no_stop);
    assert_eq!(row.status, 0);
    let tag = fmt_tokens(row.tok_in, row.tok_in_seen, row.tok_out, row.tok_out_seen);
    assert_eq!(tag, "-");
}

#[test]
fn flight_light_snapshot_matches_snapshot_and_finished_with_rows_borrows() {
    let f = Flight::new(11, SystemTime::now());
    f.set_models("grok-4.6", "deepseek-flash");
    f.set_effort("max");
    f.set_compact_effort("high");
    f.set_conv_id("conv-1");
    f.set_conv_anchor("route:*grok*");
    f.set_translated("responses");
    f.set_status(200);
    f.set_count_tokens(true);
    f.set_search_marker(true);
    f.set_search_prompt("prompt");
    f.set_search_level("mid");
    f.set_think("adaptive");
    f.set_think_rewrite("off", "low");
    f.set_last_flight(9);
    f.set_req_body(b"request-body");
    f.set_req_down(b"down-body");
    f.append_content(b"content");
    f.append_content_down(b"content-down");
    f.set_stage(p429_recorder::STAGE_FORWARD);
    f.note_tool_call("bash");
    f.note_tool_call_empty("bash");
    let s = f.snapshot();
    let l: p429_recorder::FlightLightSnapshot = f.light_snapshot();
    assert_eq!(l.model, f.model_display());
    assert_eq!(l.model, "grok-4.6 -> [high] deepseek-flash");
    assert_eq!(l.status, s.status);
    assert_eq!(l.translated, s.translated);
    assert_eq!(l.count_tokens, s.count_tokens);
    assert_eq!(l.search_prompt, s.search_prompt);
    assert_eq!(l.search_marker, s.search_marker);
    assert_eq!(l.search_level, s.search_level);
    assert_eq!(l.think_from, s.think_from);
    assert_eq!(l.think_to, s.think_to);
    assert_eq!(l.think, s.think);
    assert_eq!(l.last_flight, s.last_flight);
    assert_eq!(l.orig_model, s.orig_model);
    assert_eq!(l.target_model, s.target_model);
    assert_eq!(l.conv_key, f.conv_key());
    assert_eq!(l.tools, f.tool_calls_tag());
    assert_eq!(l.req_trunc, s.req_truncated);
    assert_eq!(l.has_full, s.full_content.is_some());
    assert_eq!(l.req_down, s.req_down.is_some());
    assert_eq!(l.resp_down, !s.content_down.is_empty());
    assert_eq!(l.req_down_trunc, s.req_down_truncated);
    assert_eq!(l.has_full_down, s.full_content_down.is_some());

    let rec = RecorderState::new();
    rec.finished.append_row_for_test(FinishedFlight {
        id: 42,
        model: "m".into(),
        full_content: Some(vec![b'x'; 4096]),
        content: vec![b'y'; 64],
        ..Default::default()
    });
    let seen = rec.finished.with_rows(|rows| {
        rows.iter()
            .map(|r| (r.id, r.full_content.as_ref().map(|v| v.len())))
            .collect::<Vec<_>>()
    });
    assert_eq!(seen, vec![(42, Some(4096))]);
    assert_eq!(rec.finished.with_rows(|rows| rows[0].content.len()), 64);
    rec.finished.append_archive_row(ArchivedLineage {
        id: 7,
        real_model: "rm".into(),
        ..Default::default()
    });
    let arch = rec
        .finished
        .with_archive(|rows| rows.iter().map(|r| r.id).collect::<Vec<_>>());
    assert_eq!(arch, vec![7]);
}

#[test]
fn cls_chain_internal_conv_id_does_not_pollute_cache_obs_or_trim_protection() {
    let rec = RecorderState::new();
    let t0 = SystemTime::now();

    for (id, up) in [(1u64, "http://cls-a|m1"), (2u64, "http://cls-a|m1")] {
        let f = Flight::new(id, t0 + Duration::from_secs(id * 20));
        f.set_stage(STAGE_FORWARD);
        f.set_status(200);
        f.set_conv_id(&format!("\u{0}cls|{up}"));
        f.set_conv_anchor("classifier");
        f.set_upstream_key(up);
        f.set_usage_totals(100, 2900, 0, 40);
        rec.add_finished(&f);
    }

    let frows = rec.finished.snapshot();
    assert!(
        frows.iter().all(|ff| ff.obs_key.is_empty()),
        "internal classifier chain rows must keep obs_key empty like session-less rows always did: {:?}",
        frows.iter().map(|ff| &ff.obs_key).collect::<Vec<_>>()
    );
    assert!(
        rec.snapshot_cache_obs().is_empty(),
        "session-less classifier rows must not emit measured-TTL cache observations, got {:?}",
        rec.snapshot_cache_obs()
    );

    let rec2 = RecorderState::new();
    rec2.finished.set_cap_only(1);
    for (id, up) in [(1u64, "http://cls-a|m1"), (2u64, "http://cls-b|m2")] {
        let f = Flight::new(id, t0 + Duration::from_secs(id));
        f.set_stage(STAGE_FORWARD);
        f.set_status(200);
        f.set_conv_id(&format!("\u{0}cls|{up}"));
        f.set_conv_anchor("classifier");
        f.set_upstream_key(up);
        rec2.add_finished(&f);
    }
    let kept = rec2.finished.snapshot();
    assert_eq!(
        kept.len(),
        1,
        "session-less classifiers must not get per-session finishedCap TTL protection (cap=1, want 1 kept, got {})",
        kept.len()
    );
    assert_eq!(kept[0].id, 2, "cap=1 keeps newest finished row #2");
}

#[test]
fn cls_chain_concurrent_link_and_finalize_invariants() {
    let rec = Arc::new(RecorderState::new());
    rec.finished.set_cap_only(500);
    let threads = 8usize;
    let per_thread = 50usize;

    std::thread::scope(|s| {
        for t in 0..threads {
            let rec = rec.clone();
            s.spawn(move || {
                for i in 0..per_thread {
                    let f = rec.new_flight();
                    rec.register(f.clone());
                    if (t + i) % 11 == 0 {
                        f.set_conv_id("user-session-kept");
                        f.set_stage(STAGE_FORWARD);
                        rec.finalize_flight(&f);
                        continue;
                    }
                    if (t + i) % 9 == 0 {
                        f.title_refresh.store(true, Ordering::SeqCst);
                    }
                    let mode = (t + i) % 5;
                    if mode != 2 {
                        f.set_stage(STAGE_FORWARD);
                        f.set_status(200);
                    } else {
                        f.set_stage(STAGE_ATTEMPT);
                        f.set_status(503);
                    }
                    rec.link_classifier_chain(&f, "http://cls-up|m");
                    std::thread::yield_now();
                    match mode {
                        0 => {
                            rec.finalize_flight(&f);
                        }
                        1 => {
                            f.set_status(200);
                            rec.finalize_flight(&f);
                        }
                        _ => {
                            std::thread::sleep(Duration::from_millis(1));
                            if mode == 3 {
                                rec.finalize_flight(&f);
                            }
                        }
                    }
                }
            });
        }
    });

    for f in rec.flights.snapshot() {
        rec.finalize_flight(&f);
    }

    let mut nodes: std::collections::HashMap<u64, (String, i32, SystemTime, u64, bool)> =
        std::collections::HashMap::new();
    rec.finished.with_rows(|rows| {
        for ff in rows {
            let side = ff.title_refresh || ff.compaction || ff.count_tokens || ff.search_marker;
            nodes.insert(
                ff.id,
                (
                    ff.conv_key.clone(),
                    ff.stage,
                    ff.start,
                    ff.last_flight,
                    side,
                ),
            );
        }
    });
    for af in rec.flights.snapshot() {
        let ls = af.light_snapshot();
        nodes.insert(
            af.id,
            (
                ls.conv_key.clone(),
                af.stage.load(std::sync::atomic::Ordering::SeqCst),
                af.start,
                af.last_flight(),
                ls.count_tokens || ls.search_marker,
            ),
        );
    }

    let mut chain_count = 0usize;
    let mut in_degree: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
    for (&id, (ck, _stage, _start, last, side)) in &nodes {
        if ck.starts_with("\u{0}cls|") {
            chain_count += 1;
            assert!(!side, "chain member #{id} must not be a side call");
            if *last != 0 {
                *in_degree.entry(*last).or_insert(0) += 1;
                assert!(
                    *last < id,
                    "#{id} must link to a strictly smaller id, got last={last}"
                );
                let (pck, _, _, _, pside) = nodes.get(last).unwrap_or_else(|| {
                    panic!("#{id} last_flight {last} missing from both finished and active")
                });
                assert_eq!(pck, ck, "#{id} chain parent conv_key mismatch");
                assert!(!pside, "#{id} parent #{last} is a side call");
            }
        }
        let mut seen = std::collections::HashSet::new();
        let mut cur = *last;
        while cur != 0 {
            assert!(
                seen.insert(cur),
                "cycle detected walking last chain from #{id}"
            );
            let Some((_, _, _, plast, _)) = nodes.get(&cur) else {
                break;
            };
            cur = *plast;
        }
    }
    for (pid, deg) in &in_degree {
        assert!(
            *deg <= 1,
            "chain fork detected: node #{pid} has {deg} direct children pointing last_flight to it"
        );
    }
    assert!(
        chain_count >= 100,
        "expected a large linked population, got {chain_count}"
    );
}

#[test]
fn cls_chain_permutations_all_converge_to_single_linear_chain() {
    let permutations: Vec<Vec<u64>> = vec![
        vec![1, 2, 3],
        vec![1, 3, 2],
        vec![2, 1, 3],
        vec![2, 3, 1],
        vec![3, 1, 2],
        vec![3, 2, 1],
    ];
    for perm in permutations {
        let rec = RecorderState::new();
        rec.finished.set_cap_only(50);
        let t0 = SystemTime::now();
        let mut flights = std::collections::HashMap::new();
        for id in 1..=3u64 {
            let f = Flight::new(id, t0 + Duration::from_millis(id * 10));
            f.set_stage(STAGE_FORWARD);
            f.set_status(200);
            flights.insert(id, f);
        }
        for &id in &perm {
            let f = &flights[&id];
            rec.register(f.clone());
            rec.link_classifier_chain(f, "http://cls-perm|m");
        }
        let mut last_by_id = std::collections::BTreeMap::new();
        for (&id, f) in &flights {
            last_by_id.insert(id, f.last_flight());
        }
        assert_eq!(
            last_by_id.values().copied().collect::<Vec<_>>(),
            vec![0, 1, 2],
            "lock order {perm:?} must converge to linear chain last=[0,1,2], got {last_by_id:?}"
        );
        assert_eq!(
            flights.values().filter(|f| f.last_flight() == 0).count(),
            1,
            "exactly one root for {perm:?}"
        );
    }

    for seed in 0..200u64 {
        let rec = RecorderState::new();
        rec.finished.set_cap_only(50);
        let n = 30u64;
        let mut order: Vec<u64> = (1..=n).collect();
        let mut s = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        for i in (1..order.len()).rev() {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
            let j = (s >> 33) as usize % (i + 1);
            order.swap(i, j);
        }
        let t0 = SystemTime::now();
        let mut flights = std::collections::HashMap::new();
        for id in 1..=n {
            let f = Flight::new(id, t0 + Duration::from_millis(id * 10));
            f.set_stage(STAGE_FORWARD);
            f.set_status(200);
            flights.insert(id, f);
        }
        for &id in &order {
            let f = &flights[&id];
            rec.register(f.clone());
            rec.link_classifier_chain(f, "http://cls-perm|m");
        }
        let last_vec: Vec<u64> = (1..=n).map(|id| flights[&id].last_flight()).collect();
        let want: Vec<u64> = (0..n).collect();
        assert_eq!(
            last_vec, want,
            "seed {seed} order {order:?} must converge to linear chain"
        );
    }

    // Also verify clear_stats clears chain history so post-clear rows start a fresh chain.
    let rec = RecorderState::new();
    let t0 = SystemTime::now();
    for id in 1..=2u64 {
        let f = Flight::new(id, t0 + Duration::from_secs(id));
        f.set_stage(STAGE_FORWARD);
        f.set_status(200);
        rec.link_classifier_chain(&f, "http://cls-perm|m");
        rec.finalize_flight(&f);
    }
    rec.clear_stats(20);
    for id in 3..=4u64 {
        let f = Flight::new(id, t0 + Duration::from_secs(id));
        f.set_stage(STAGE_FORWARD);
        f.set_status(200);
        rec.link_classifier_chain(&f, "http://cls-perm|m");
        rec.finalize_flight(&f);
    }
    rec.finished.with_rows(|rows| {
        let l3 = rows.iter().find(|r| r.id == 3).map(|r| r.last_flight);
        let l4 = rows.iter().find(|r| r.id == 4).map(|r| r.last_flight);
        assert_eq!(
            l3,
            Some(0),
            "after clear_stats #3 must start a new chain root (last=0), got {l3:?}"
        );
        assert_eq!(
            l4,
            Some(3),
            "after clear_stats #4 must link to #3 (last=3), got {l4:?}"
        );
    });
}

#[test]
fn cls_chain_late_link_after_trim_keeps_single_linear_chain() {
    let rec = RecorderState::new();
    let b = rec.new_flight();
    rec.register(b.clone());
    let c = rec.new_flight();
    rec.register(c.clone());
    c.set_stage(STAGE_FORWARD);
    c.set_status(200);
    rec.link_classifier_chain(&c, "http://cls-late|m");
    rec.finalize_flight(&c);
    let d = rec.new_flight();
    rec.register(d.clone());
    d.set_stage(STAGE_FORWARD);
    d.set_status(200);
    rec.link_classifier_chain(&d, "http://cls-late|m");
    rec.finalize_flight(&d);

    rec.set_finished_cap(1);
    assert_eq!(
        rec.finished
            .snapshot()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        vec![d.id],
        "cap=1 must evict #{} from finished while the archive keeps it",
        c.id
    );
    rec.set_finished_cap(15);

    b.set_stage(STAGE_FORWARD);
    b.set_status(200);
    rec.link_classifier_chain(&b, "http://cls-late|m");
    assert_eq!(b.last_flight(), 0, "late-linked #{} is the root", b.id);

    rec.finished.with_archive(|arch| {
        let c_row = arch.iter().find(|a| a.id == c.id).expect("#2 archive row");
        let d_row = arch.iter().find(|a| a.id == d.id).expect("#3 archive row");
        assert_eq!(
            c_row.last_flight, 1,
            "trimmed archive row #{} must be relinked under late-linked #{}",
            c.id, b.id
        );
        assert_eq!(d_row.last_flight, c.id);
    });
    rec.finished.with_rows(|rows| {
        let d_row = rows.iter().find(|r| r.id == d.id).expect("#3 finished row");
        assert_eq!(d_row.last_flight, c.id);
    });
    let mut last_by_id = BTreeMap::new();
    last_by_id.insert(b.id, b.last_flight());
    rec.finished.with_rows(|rows| {
        for row in rows {
            last_by_id.insert(row.id, row.last_flight);
        }
    });
    rec.finished.with_archive(|arch| {
        for row in arch {
            last_by_id.insert(row.id, row.last_flight);
        }
    });
    assert_eq!(last_by_id.get(&b.id), Some(&0));
    assert_eq!(last_by_id.get(&c.id), Some(&b.id));
    assert_eq!(last_by_id.get(&d.id), Some(&c.id));
    assert_eq!(
        last_by_id.values().filter(|&&last| last == 0).count(),
        1,
        "trimmed chain must keep exactly one root: {last_by_id:?}"
    );
}

#[test]
fn cls_chain_late_link_relinks_cleared_pre_forward_499_member() {
    let rec = RecorderState::new();
    let up = "http://cls-499-late|m";
    let f = rec.new_flight();
    rec.register(f.clone());
    let c = rec.new_flight();
    rec.register(c.clone());
    c.set_stage(STAGE_ATTEMPT);
    c.set_status(499);
    rec.link_classifier_chain(&c, up);
    rec.finalize_flight(&c);
    let q = rec.new_flight();
    rec.register(q.clone());
    q.set_stage(STAGE_FORWARD);
    q.set_status(200);
    rec.link_classifier_chain(&q, up);
    rec.finalize_flight(&q);

    f.set_stage(STAGE_FORWARD);
    f.set_status(200);
    rec.link_classifier_chain(&f, up);
    rec.finalize_flight(&f);

    assert!(
        rec.finished
            .with_rows(|rows| rows
                .iter()
                .find(|r| r.id == c.id)
                .map(|r| r.conv_key.is_empty()))
            .unwrap_or(false),
        "pre-forward 499 keeps conv_key cleared for cache-age display"
    );
    rec.finished.with_rows(|rows| {
        let c_row = rows.iter().find(|r| r.id == c.id).expect("C finished");
        assert_eq!(
            c_row.last_flight, f.id,
            "late lower-id link must relink the cleared 499 finished row"
        );
        let q_row = rows.iter().find(|r| r.id == q.id).expect("Q finished");
        assert_eq!(q_row.last_flight, c.id);
        let f_row = rows.iter().find(|r| r.id == f.id).expect("F finished");
        assert_eq!(f_row.last_flight, 0);
    });
    rec.finished.with_archive(|arch| {
        let c_a = arch.iter().find(|a| a.id == c.id).expect("C archive");
        assert_eq!(c_a.last_flight, f.id);
    });
}

#[test]
fn cls_chain_reset_stats_with_inflight_keeps_single_chain() {
    let rec = RecorderState::new();
    let f1 = rec.new_flight();
    rec.register(f1.clone());
    rec.link_classifier_chain(&f1, "http://cls-reset|m");
    let f2 = rec.new_flight();
    rec.register(f2.clone());
    rec.link_classifier_chain(&f2, "http://cls-reset|m");
    assert_eq!(f1.last_flight(), 0);
    assert_eq!(f2.last_flight(), f1.id);

    rec.clear_stats(20);
    assert!(rec.finished.is_empty(), "resetstats clears finished rows");

    let f3 = rec.new_flight();
    rec.register(f3.clone());
    rec.link_classifier_chain(&f3, "http://cls-reset|m");
    assert_eq!(
        f3.last_flight(),
        f2.id,
        "new classifier after resetstats must continue the surviving in-flight chain"
    );
    assert_eq!(f1.last_flight(), 0);
    assert_eq!(f2.last_flight(), f1.id);

    for f in [&f1, &f2, &f3] {
        f.set_stage(STAGE_FORWARD);
        f.set_status(200);
        rec.finalize_flight(f);
    }
    rec.finished.with_rows(|rows| {
        let l1 = rows.iter().find(|r| r.id == f1.id).map(|r| r.last_flight);
        let l2 = rows.iter().find(|r| r.id == f2.id).map(|r| r.last_flight);
        let l3 = rows.iter().find(|r| r.id == f3.id).map(|r| r.last_flight);
        assert_eq!(l1, Some(0));
        assert_eq!(l2, Some(f1.id));
        assert_eq!(l3, Some(f2.id));
    });
}

#[test]
fn cls_chain_concurrent_late_links_with_trim_stay_linear() {
    let rec = Arc::new(RecorderState::new());
    rec.finished.set_cap_only(15);
    let up = "http://cls-trim-race|m";
    let threads = 8usize;
    let per_thread = 24usize;

    std::thread::scope(|s| {
        for t in 0..threads {
            let rec = rec.clone();
            s.spawn(move || {
                let mut seed = (t as u64 + 1).wrapping_mul(0x9E3779B97F4A7C15);
                for i in 0..per_thread {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    let f = rec.new_flight();
                    rec.register(f.clone());
                    // Simulate body/route work between id allocation and chain link.
                    let pre_delay = (seed >> 33) % 3;
                    if pre_delay > 0 {
                        std::thread::sleep(Duration::from_micros(200 * pre_delay));
                    }
                    f.set_stage(STAGE_FORWARD);
                    f.set_status(200);
                    rec.link_classifier_chain(&f, up);
                    if (t + i) % 5 == 0 {
                        std::thread::yield_now();
                    }
                    rec.finalize_flight(&f);
                }
            });
        }
    });

    let archive = rec.finished.archive_snapshot();
    let mut last_by_id = BTreeMap::new();
    let mut conv_keys = BTreeMap::new();
    for a in &archive {
        if a.conv_key.starts_with("\u{0}cls|") {
            last_by_id.insert(a.id, a.last_flight);
            conv_keys.insert(a.id, a.conv_key.clone());
        }
    }
    let max_id = *last_by_id.keys().max().unwrap_or(&0);
    assert!(
        last_by_id.len() as u64 >= (threads * per_thread) as u64 - 1,
        "expected archived classifier rows, got {}",
        last_by_id.len()
    );
    for id in 1..=max_id {
        assert!(
            last_by_id.contains_key(&id),
            "archived chain missing node #{id}: {last_by_id:?}"
        );
        let want = if id == 1 { 0 } else { id - 1 };
        assert_eq!(
            last_by_id.get(&id),
            Some(&want),
            "node #{id} must point to #{want}, got {last_by_id:?}"
        );
        if id > 1 {
            assert_eq!(conv_keys.get(&id), conv_keys.get(&(id - 1)));
        }
    }
}
