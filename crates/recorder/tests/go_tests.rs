use std::time::{Duration, SystemTime};

use p429_recorder::test_internals::append_lineage_archive_locked;
use p429_recorder::{
    compact_result, fmt_tokens, ArchivedLineage, FinishedFlight, Flight, RecorderState,
    LINEAGE_ARCHIVE_CAP,
};

struct CompactCase {
    name: &'static str,
    input: i64,
    cr: i64,
    cc: i64,
    out: i64,
    pct: &'static str,
    detail: &'static str,
}

const COMPACT_CASES: &[CompactCase] = &[
    CompactCase {
        name: "170k example",
        input: 1000,
        cr: 169000,
        cc: 0,
        out: 20000,
        pct: "88%",
        detail: "170k->20k, 88%",
    },
    CompactCase {
        name: "sub-thousand plain numbers",
        input: 500,
        cr: 0,
        cc: 0,
        out: 100,
        pct: "80%",
        detail: "500->100, 80%",
    },
    CompactCase {
        name: "thousands with one decimal",
        input: 2000,
        cr: 0,
        cc: 0,
        out: 500,
        pct: "75%",
        detail: "2.0k->500, 75%",
    },
    CompactCase {
        name: "ten thousands without decimals",
        input: 10000,
        cr: 0,
        cc: 0,
        out: 1000,
        pct: "90%",
        detail: "10k->1.0k, 90%",
    },
    CompactCase {
        name: "millions",
        input: 2000000,
        cr: 0,
        cc: 0,
        out: 200000,
        pct: "90%",
        detail: "2.0M->200k, 90%",
    },
    CompactCase {
        name: "cache creation counts as context",
        input: 0,
        cr: 1000,
        cc: 9000,
        out: 1000,
        pct: "90%",
        detail: "10k->1.0k, 90%",
    },
    CompactCase {
        name: "summary larger than context floors at 0",
        input: 2000,
        cr: 0,
        cc: 0,
        out: 3000,
        pct: "0%",
        detail: "2.0k->3.0k, 0%",
    },
    CompactCase {
        name: "no total",
        input: 0,
        cr: 0,
        cc: 0,
        out: 0,
        pct: "",
        detail: "",
    },
    CompactCase {
        name: "no output",
        input: 1000,
        cr: 0,
        cc: 0,
        out: 0,
        pct: "",
        detail: "",
    },
];

fn assert_compact_case(idx: usize) {
    let tc = &COMPACT_CASES[idx];
    let (pct, detail) = compact_result(tc.input, tc.cr, tc.cc, tc.out);
    assert_eq!(
        (pct.as_str(), detail.as_str()),
        (tc.pct, tc.detail),
        "CompactResult({}, {}, {}, {}) mismatch for subtest {}",
        tc.input,
        tc.cr,
        tc.cc,
        tc.out,
        tc.name
    );
}

struct FmtTokensCase {
    name: &'static str,
    input: i64,
    in_seen: bool,
    out: i64,
    out_seen: bool,
    want: &'static str,
}

const FMT_TOKENS_CASES: &[FmtTokensCase] = &[
    FmtTokensCase {
        name: "cancelled before usage delta",
        input: 107000,
        in_seen: true,
        out: 0,
        out_seen: false,
        want: "107k/-",
    },
    FmtTokensCase {
        name: "completed",
        input: 107000,
        in_seen: true,
        out: 4,
        out_seen: true,
        want: "107k/4",
    },
    FmtTokensCase {
        name: "neither known",
        input: 0,
        in_seen: false,
        out: 0,
        out_seen: false,
        want: "-",
    },
    FmtTokensCase {
        name: "output only",
        input: 0,
        in_seen: false,
        out: 7,
        out_seen: true,
        want: "-/7",
    },
    FmtTokensCase {
        name: "real zero output",
        input: 18,
        in_seen: true,
        out: 0,
        out_seen: true,
        want: "18/0",
    },
    FmtTokensCase {
        name: "input cache total",
        input: 1000,
        in_seen: true,
        out: 1200000,
        out_seen: true,
        want: "1.0k/1.2M",
    },
    FmtTokensCase {
        name: "ten thousands drop decimals",
        input: 107000,
        in_seen: true,
        out: 10000,
        out_seen: true,
        want: "107k/10k",
    },
    FmtTokensCase {
        name: "million boundary rounds up",
        input: 999500,
        in_seen: true,
        out: 0,
        out_seen: false,
        want: "1.0M/-",
    },
    FmtTokensCase {
        name: "just below the million boundary",
        input: 999499,
        in_seen: true,
        out: 0,
        out_seen: false,
        want: "999k/-",
    },
    FmtTokensCase {
        name: "ten-thousand boundary drops decimals",
        input: 9950,
        in_seen: true,
        out: 0,
        out_seen: false,
        want: "10k/-",
    },
    FmtTokensCase {
        name: "just below ten thousand keeps one decimal",
        input: 9949,
        in_seen: true,
        out: 0,
        out_seen: false,
        want: "9.9k/-",
    },
];

fn assert_fmt_tokens_case(idx: usize) {
    let tc = &FMT_TOKENS_CASES[idx];
    assert_eq!(
        fmt_tokens(tc.input, tc.in_seen, tc.out, tc.out_seen),
        tc.want,
        "FmtTokens({},{},{},{}) mismatch for subtest {}",
        tc.input,
        tc.in_seen,
        tc.out,
        tc.out_seen,
        tc.name
    );
}

fn ids_of(rows: &[FinishedFlight]) -> String {
    rows.iter()
        .map(|f| f.id.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

#[test]
fn go_test_append_lineage_archive_locked_caps() {
    let mut archive: Vec<ArchivedLineage> = (0..LINEAGE_ARCHIVE_CAP)
        .map(|i| ArchivedLineage {
            id: (i + 1) as u64,
            ..Default::default()
        })
        .collect();
    append_lineage_archive_locked(
        &mut archive,
        ArchivedLineage {
            id: (LINEAGE_ARCHIVE_CAP + 1) as u64,
            ..Default::default()
        },
    );
    assert_eq!(archive.len(), LINEAGE_ARCHIVE_CAP);
    assert_eq!(archive[0].id, 2);
    assert_eq!(
        archive[LINEAGE_ARCHIVE_CAP - 1].id as usize,
        LINEAGE_ARCHIVE_CAP + 1
    );

    // Also verify the store-level archive append path enforces the same FIFO cap.
    let store = p429_recorder::FinishedStore::new();
    store.replace_all_for_test(Vec::new(), archive);
    store.append_archive_row(ArchivedLineage {
        id: (LINEAGE_ARCHIVE_CAP + 2) as u64,
        ..Default::default()
    });
    let got = store.archive_snapshot();
    assert_eq!(got.len(), LINEAGE_ARCHIVE_CAP);
    assert_eq!(got[0].id, 3);
    assert_eq!(
        got[LINEAGE_ARCHIVE_CAP - 1].id as usize,
        LINEAGE_ARCHIVE_CAP + 2
    );
}

#[test]
fn go_test_lineage_archive_keeps_beyond_finished_cap() {
    let rec = RecorderState::new();
    rec.finished.set_cap(1);

    for i in 1u64..=3 {
        let f = Flight::new(i, SystemTime::now());
        f.set_models("client-model", "up-model");
        f.set_last_flight(i - 1);
        f.set_usage_totals((10 + i) as i64, (20 + i) as i64, 3, 4);
        rec.add_finished(&f);
    }
    let fin = rec.finished.snapshot();
    assert_eq!(fin.len(), 1, "Finished should keep only 1 row");
    let arch = rec.finished.archive_snapshot();
    assert_eq!(arch.len(), 3, "LineageArchive should keep all 3 rows");
    let a = &arch[2];
    assert_eq!(a.id, 3);
    assert_eq!(a.last_flight, 2);
    assert_eq!(a.real_model, "up-model");
    assert_eq!(a.cache_read, 23);
    assert_eq!(a.cache_creation, 3);
    assert_eq!(a.in_tokens, 13);
    assert_eq!(a.out_tokens, 4);
}

fn finished_cap_setup() -> RecorderState {
    let rec = RecorderState::new();
    rec.finished.set_cap_only(15);
    rec
}

fn finished_cap_part1(rec: &RecorderState) {
    let now = SystemTime::now();
    for i in 1u64..=3 {
        rec.flights.register(Flight::new(i, now));
    }
    let stale = now - Duration::from_secs(3600);
    let rows: Vec<FinishedFlight> = (10u64..30u64)
        .map(|i| FinishedFlight {
            id: i,
            start: stale,
            ..Default::default()
        })
        .collect();
    rec.finished.replace_rows_for_test(rows);
    rec.finished.trim_finished_locked();

    assert_eq!(
        rec.finished.len(),
        15,
        "finished keeps 15 rows despite 3 in-flight"
    );
    assert_eq!(rec.flights.snapshot().len(), 3, "in-flight still has 3");
    assert_eq!(
        rec.finished.snapshot()[0].id,
        15,
        "oldest 5 ids 10..14 evicted"
    );
}

fn finished_cap_part2(rec: &RecorderState) {
    let before = rec.finished.len();
    let now = SystemTime::now();
    for i in 100u64..110u64 {
        rec.flights.register(Flight::new(i, now));
    }
    assert_eq!(
        rec.finished.len(),
        before,
        "registering in-flight must not trim finished"
    );
    assert_eq!(rec.flights.snapshot().len(), 13, "in-flight has 13");
}

fn finished_cap_part3(rec: &RecorderState) {
    rec.flights.unregister(1);
    rec.finished.append_row_for_test(FinishedFlight {
        id: 1,
        start: SystemTime::now(),
        ..Default::default()
    });
    rec.finished.trim_finished_locked();
    let fin = rec.finished.snapshot();
    assert_eq!(
        fin.len(),
        15,
        "archive one and evict one keeps 15, got {:?}",
        ids_of(&fin)
    );
    assert_eq!(
        fin.last().unwrap().id,
        1,
        "newest archived at tail, seq {}",
        ids_of(&fin)
    );
    assert_eq!(rec.flights.snapshot().len(), 12, "in-flight now 12");
}

#[test]
fn go_test_finished_cap_excludes_in_flight() {
    let rec = finished_cap_setup();
    finished_cap_part1(&rec);
    finished_cap_part2(&rec);
    finished_cap_part3(&rec);
}

#[test]
fn go_test_compact_result() {
    for i in 0..COMPACT_CASES.len() {
        assert_compact_case(i);
    }
}

#[test]
fn go_test_fmt_tokens() {
    for i in 0..FMT_TOKENS_CASES.len() {
        assert_fmt_tokens_case(i);
    }
}

#[test]
fn go_test_note_live_usage() {
    let f = Flight::default();
    assert_eq!(fmt_tokens_values(&f), "-");
    f.note_live_usage(0, 0, 0, 1, false);
    assert_eq!(fmt_tokens_values(&f), "-");
    f.note_live_usage(10, 5, 3, 1, false);
    assert_eq!(fmt_tokens_values(&f), "18/-");
    f.note_live_usage(10, 5, 3, 0, true);
    assert_eq!(fmt_tokens_values(&f), "18/0");
    f.reset_live_usage();
    assert_eq!(fmt_tokens_values(&f), "-");
    f.note_live_usage(0, 0, 0, 20, true);
    assert_eq!(fmt_tokens_values(&f), "-/20");
}

fn fmt_tokens_values(f: &Flight) -> String {
    let (input, in_seen, out, out_seen) = f.live_tokens();
    fmt_tokens(input, in_seen, out, out_seen)
}

#[test]
fn go_test_note_live_usage_cache_split() {
    let f = Flight::default();
    assert_eq!(f.live_cache_split(), (0, 0));
    f.note_live_usage(0, 0, 0, 5, false);
    assert_eq!(f.live_cache_split(), (0, 0));
    f.note_live_usage(10, 90, 5, 1, false);
    assert_eq!(f.live_cache_split(), (90, 5));
    f.note_live_usage(20, 150, 0, 2, true);
    assert_eq!(f.live_cache_split(), (150, 0));
    f.reset_live_usage();
    assert_eq!(f.live_cache_split(), (0, 0));
}

// 23 individually named tests, one per manifest `go_subtests` string.

#[test]
fn go_sub_compact_170k_example() {
    assert_compact_case(0);
}
#[test]
fn go_sub_compact_sub_thousand_plain_numbers() {
    assert_compact_case(1);
}
#[test]
fn go_sub_compact_thousands_with_one_decimal() {
    assert_compact_case(2);
}
#[test]
fn go_sub_compact_ten_thousands_without_decimals() {
    assert_compact_case(3);
}
#[test]
fn go_sub_compact_millions() {
    assert_compact_case(4);
}
#[test]
fn go_sub_compact_cache_creation_counts_as_context() {
    assert_compact_case(5);
}
#[test]
fn go_sub_compact_summary_larger_floors_at_0() {
    assert_compact_case(6);
}
#[test]
fn go_sub_compact_no_total() {
    assert_compact_case(7);
}
#[test]
fn go_sub_compact_no_output() {
    assert_compact_case(8);
}
#[test]
fn go_sub_fmt_tokens_cancelled_before_usage_delta() {
    assert_fmt_tokens_case(0);
}
#[test]
fn go_sub_fmt_tokens_completed() {
    assert_fmt_tokens_case(1);
}
#[test]
fn go_sub_fmt_tokens_neither_known() {
    assert_fmt_tokens_case(2);
}
#[test]
fn go_sub_fmt_tokens_output_only() {
    assert_fmt_tokens_case(3);
}
#[test]
fn go_sub_fmt_tokens_real_zero_output() {
    assert_fmt_tokens_case(4);
}
#[test]
fn go_sub_fmt_tokens_input_cache_total() {
    assert_fmt_tokens_case(5);
}
#[test]
fn go_sub_fmt_tokens_ten_thousands_drop_decimals() {
    assert_fmt_tokens_case(6);
}
#[test]
fn go_sub_fmt_tokens_million_boundary_rounds_up() {
    assert_fmt_tokens_case(7);
}
#[test]
fn go_sub_fmt_tokens_just_below_million_boundary() {
    assert_fmt_tokens_case(8);
}
#[test]
fn go_sub_fmt_tokens_ten_thousand_boundary_drops_decimals() {
    assert_fmt_tokens_case(9);
}
#[test]
fn go_sub_fmt_tokens_just_below_ten_thousand_keeps_one_decimal() {
    assert_fmt_tokens_case(10);
}
#[test]
fn go_sub_finished_cap_3_inflight_20_finished_keeps_15() {
    let rec = finished_cap_setup();
    finished_cap_part1(&rec);
}
#[test]
fn go_sub_finished_cap_new_stream_does_not_trim_finished() {
    let rec = finished_cap_setup();
    finished_cap_part1(&rec);
    finished_cap_part2(&rec);
}
#[test]
fn go_sub_finished_cap_in_flight_enters_finished_after_archive() {
    let rec = finished_cap_setup();
    finished_cap_part1(&rec);
    finished_cap_part2(&rec);
    finished_cap_part3(&rec);
}
