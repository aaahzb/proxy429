//! `p429-recorder`: Rust port of Go `proxy429/internal/recorder`.
//!
//! Public API lives at the crate root (and in the named modules). Internal Go helpers
//! needed by differential/golden tests are re-exported in [`test_internals`] and documented
//! with exact signatures in `crates/recorder/tests/API_SURFACE.md`.

#![deny(clippy::await_holding_lock)]

pub mod cacheobs;
pub mod flight;
pub(crate) mod gojson;
pub mod heat;
pub mod lineage;
pub mod logring;
pub mod sse_stats;
pub mod stats;

pub use cacheobs::{
    classify_cache_observation, conv_key_of, fmt_cache_age, obs_key_of, CacheObsEntry,
    CacheObsKind, CacheObsRow, CACHE_OBS_MAX_KEY_LEN, CACHE_OBS_MIN_TOKENS, OBS_ALIVE, OBS_DEAD,
    OBS_NONE,
};
pub use flight::{
    find_req_body, mark_client_gone, stage_color, ArchivedLineage, FinishedFlight, FinishedStore,
    Flight, FlightInner, FlightLightSnapshot, FlightRegistry, FlightSnapshot,
    CLS_CACHE_AGE_UNFROZEN, CLS_CHAIN_CONV_PREFIX, COUNT_TOKENS_PATH, DEFAULT_CACHE_TTL_SECS,
    FLIGHT_CONTENT_CAP, LINEAGE_ARCHIVE_CAP, ROUTE_CLASSIFIER, ROUTE_FAST, ROUTE_MULTIMODAL,
    ROUTE_PASSTHROUGH, ROUTE_PATTERN, ROUTE_SEARCH, STAGE_ATTEMPT, STAGE_FORWARD, STAGE_REQUEST,
    STAGE_ROUTE,
};
pub use heat::{HeatMap, HeatSlot, HEAT_SLOTS, HEAT_SLOT_SECS};
pub use lineage::{
    compute_anonymous_lineage, compute_lineage, ANON_CONV_PREFIX, LINEAGE_HASH_CAP,
    LINEAGE_TAIL_CAP,
};
pub use logring::{LogBuf, LogBufAppender, LogRing, LogRingInner, Logger, MAX_LOG_BUF};
pub use sse_stats::{
    is_empty_args_json, is_empty_args_json_bytes, parse_non_stream_usage,
    parse_responses_stream_stats, parse_responses_stream_stats_opt, parse_responses_tool_done,
    parse_responses_tool_name, parse_responses_tool_start, parse_sse_stats, parse_sse_stats_opt,
    parse_tool_args_delta, parse_tool_block_stop, parse_tool_call_name, parse_tool_call_start,
    rollback_usage_stats, OpenToolCall, ToolCallStart, UsageAccumulator,
};
pub use stats::{
    cache_hit_rate, compact_result, fmt_first_byte, fmt_ms, fmt_tokens, fmt_tps, human_bytes,
    human_num, LiveStats, LiveStatsSnapshot, ModelUsage, ModelUsageEntry, SamplesInner, StatsInner,
    ThroughputSample,
};

use parking_lot::Mutex;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use stats::unix_secs_of;

fn cls_timeline_t_ns(forward_ns: i64, stage: i32, start: SystemTime) -> Option<i64> {
    if forward_ns > 0 {
        return Some(forward_ns);
    }
    if stage >= STAGE_FORWARD && start != UNIX_EPOCH {
        return Some(stats::unix_nanos_of(start));
    }
    None
}

/// Top-level recorder aggregate shared by `proxy` (`AppState.recorder`) and `logview`.
///
/// `finished` is `Arc<FinishedStore>` so `Arc::downgrade(&rec.finished)` wires each flight's
/// `finished_ref` for `FlightTap::refresh_archived_down` and `FlightRegistry::register` without
/// extra reference-count plumbing. `Deref` on `Arc<FinishedStore>` keeps `rec.finished.add_finished(&f)`,
/// `rec.finished.snapshot()`, and `rec.finished.trim_finished_locked()` source-compatible with a
/// by-value field.
pub struct RecorderState {
    pub flights: FlightRegistry,
    pub finished: Arc<FinishedStore>,
    pub stats: LiveStats,
    pub heat: HeatMap,
    pub logs: LogRing,
    pub full_store: AtomicBool,
    pub log_file: Mutex<Option<File>>,
    pub default_cache_ttl_secs: i64,
    cache_obs_clock: Mutex<Option<SystemTime>>,
    cls_chain: Mutex<HashMap<String, VecDeque<u64>>>,
}

impl Default for RecorderState {
    fn default() -> Self {
        Self::new()
    }
}

impl RecorderState {
    pub fn new() -> Self {
        let finished = Arc::new(FinishedStore::new());
        let flights = FlightRegistry::new();
        *flights.finished_ref.write() = Some(Arc::downgrade(&finished));
        Self {
            flights,
            finished,
            stats: LiveStats::default(),
            heat: HeatMap::default(),
            logs: LogRing::default(),
            full_store: AtomicBool::new(true),
            log_file: Mutex::new(None),
            default_cache_ttl_secs: DEFAULT_CACHE_TTL_SECS,
            cache_obs_clock: Mutex::new(None),
            cls_chain: Mutex::new(HashMap::new()),
        }
    }

    pub fn into_shared(self) -> Arc<Self> {
        Arc::new(self)
    }

    /// Allocates the next flight ID (`next_id` starting at 1), sets `start = now` and
    /// `stage_start = start` unix nanos, applies `self.full_store` to the flight's per-flight
    /// `full_store` flag, and wires `finished_ref`. Does NOT insert into `self.flights`
    /// (call `self.flights.register(f.clone())` or `self.register(f.clone())` to publish it,
    /// matching `07-recorder.md` and `09-proxy.md`).
    pub fn new_flight(&self) -> Arc<Flight> {
        let id = self.flights.next_id();
        let f = Flight::new(id, SystemTime::now());
        f.set_full_store(self.full_store.load(Ordering::SeqCst));
        *f.finished_ref.write() = Arc::downgrade(&self.finished);
        f
    }

    /// Registers an existing flight in `flights` and wires its `finished_ref` to this
    /// state's store. Leaves the flight's per-flight `full_store` flag untouched.
    pub fn register(&self, f: Arc<Flight>) {
        *f.finished_ref.write() = Arc::downgrade(&self.finished);
        self.flights.register(f);
    }

    pub fn link_classifier_chain(&self, f: &Flight, upstream_key: &str) {
        if f.title_refresh.load(Ordering::SeqCst)
            || f.compaction.load(Ordering::SeqCst)
            || f.with_inner(|i| i.count_tokens || i.search_marker)
        {
            return;
        }
        let cid = format!("{CLS_CHAIN_CONV_PREFIX}{upstream_key}");
        let ck = conv_key_of(&cid, "classifier");

        let mut chains = self.cls_chain.lock();
        f.set_conv_id(&cid);
        f.set_conv_anchor("classifier");
        let active_snap = self.flights.snapshot();
        let mut fin = self.finished.inner.lock();
        let mut present: HashSet<u64> = HashSet::new();
        for ff in &fin.finished {
            if ff.conv_key == ck {
                present.insert(ff.id);
            }
        }
        for af in &active_snap {
            if af.conv_key() == ck {
                present.insert(af.id);
            }
        }
        let archive_ids: HashSet<u64> = fin.archive.iter().map(|a| a.id).collect();
        let prev_id = {
            let hist = chains.entry(ck.clone()).or_default();
            hist.retain(|id| present.contains(id) || archive_ids.contains(id));
            for &id in &present {
                if id != f.id && !hist.contains(&id) {
                    hist.push_back(id);
                }
            }
            hist.iter()
                .filter(|&&id| id < f.id)
                .max()
                .copied()
                .unwrap_or(0)
        };
        f.set_last_flight(prev_id);

        let hist_ids: HashSet<u64> = chains
            .get(&ck)
            .map(|h| h.iter().copied().collect())
            .unwrap_or_default();
        for ff in fin.finished.iter_mut() {
            if ff.id > f.id
                && (ff.conv_key == ck || hist_ids.contains(&ff.id))
                && ff.last_flight == prev_id
            {
                ff.last_flight = f.id;
            }
        }
        for a in fin.archive.iter_mut() {
            if a.id > f.id && a.last_flight == prev_id && hist_ids.contains(&a.id) {
                a.last_flight = f.id;
            }
        }
        drop(fin);
        for af in active_snap {
            if af.id > f.id
                && (af.conv_key() == ck || hist_ids.contains(&af.id))
                && af.last_flight() == prev_id
            {
                af.set_last_flight(f.id);
            }
        }

        let hist = chains.entry(ck.clone()).or_default();
        if !hist.contains(&f.id) {
            hist.push_back(f.id);
        }
        while hist.len() > 4096 {
            hist.pop_front();
        }
    }

    pub fn finalize_flight(&self, f: &Flight) {
        if f.conv_id().starts_with(CLS_CHAIN_CONV_PREFIX) {
            let msg = {
                let _guard = self.cls_chain.lock();
                let msg = self.add_finished_core(f);
                self.flights.unregister(f.id);
                msg
            };
            self.log_line(&msg);
        } else {
            self.flights.unregister(f.id);
            self.add_finished(f);
        }
    }

    fn add_finished_core(&self, f: &Flight) -> String {
        let now = self.cache_obs_now();
        let (id, content_len, stage, count_tokens, out_tokens, in_tokens) = self
            .finished
            .add_finished_with_now(f, now, self.default_cache_ttl_secs);
        if !count_tokens {
            self.heat
                .add(unix_secs_of(now), 1, out_tokens, in_tokens, 0, 0);
        }
        if f.conv_id().starts_with(CLS_CHAIN_CONV_PREFIX) {
            self.sync_cls_cache_freeze();
        }
        format!("[flight] #{id} archived {content_len} bytes stage={stage}")
    }

    /// Freezes the bracket of every classifier timeline row whose immediate refresh successor
    /// has already archived. Once frozen, the gap is persisted on the row itself so later
    /// `finishedCap` trimming or archive eviction can never change it.
    pub fn sync_cls_cache_freeze(&self) {
        enum Loc {
            Fin(usize),
            Active(Arc<Flight>),
            ArchiveOnly,
        }
        struct Entry {
            ck: String,
            t_ns: i64,
            id: u64,
            archived: bool,
            frozen: i64,
            loc: Loc,
        }
        let active = self.flights.snapshot();
        let mut inner = self.finished.inner.lock();
        let mut entries: Vec<Entry> = Vec::new();
        let mut fin_ids: HashSet<u64> = HashSet::new();
        for (idx, ff) in inner.finished.iter().enumerate() {
            fin_ids.insert(ff.id);
            if !ff.conv_key.starts_with(CLS_CHAIN_CONV_PREFIX)
                || ff.title_refresh
                || ff.compaction
                || ff.count_tokens
                || ff.search_marker
            {
                continue;
            }
            let Some(t_ns) = cls_timeline_t_ns(ff.forward_ns, ff.stage, ff.start) else {
                continue;
            };
            entries.push(Entry {
                ck: ff.conv_key.clone(),
                t_ns,
                id: ff.id,
                archived: true,
                frozen: ff.cls_frozen_gap_ns,
                loc: Loc::Fin(idx),
            });
        }
        let mut seen_ids = fin_ids;
        for a in &inner.archive {
            if seen_ids.contains(&a.id) {
                continue;
            }
            if !a.conv_key.starts_with(CLS_CHAIN_CONV_PREFIX) || a.forward_ns <= 0 {
                continue;
            }
            seen_ids.insert(a.id);
            entries.push(Entry {
                ck: a.conv_key.clone(),
                t_ns: a.forward_ns,
                id: a.id,
                archived: true,
                frozen: CLS_CACHE_AGE_UNFROZEN,
                loc: Loc::ArchiveOnly,
            });
        }
        for f in &active {
            if seen_ids.contains(&f.id) {
                continue;
            }
            seen_ids.insert(f.id);
            let (ct, sm) = f.with_inner(|i| (i.count_tokens, i.search_marker));
            if f.title_refresh.load(Ordering::SeqCst)
                || f.compaction.load(Ordering::SeqCst)
                || ct
                || sm
            {
                continue;
            }
            let ck = f.conv_key();
            if !ck.starts_with(CLS_CHAIN_CONV_PREFIX) {
                continue;
            }
            let Some(t_ns) = cls_timeline_t_ns(
                f.forward_ns.load(Ordering::SeqCst),
                f.stage.load(Ordering::SeqCst),
                f.start,
            ) else {
                continue;
            };
            let frozen = f.cls_frozen_gap_ns.load(Ordering::SeqCst);
            entries.push(Entry {
                ck,
                t_ns,
                id: f.id,
                archived: false,
                frozen,
                loc: Loc::Active(f.clone()),
            });
        }
        entries.sort_by(|a, b| {
            a.ck.cmp(&b.ck)
                .then(a.t_ns.cmp(&b.t_ns))
                .then(a.id.cmp(&b.id))
        });
        for i in 0..entries.len().saturating_sub(1) {
            if entries[i].ck != entries[i + 1].ck
                || !entries[i + 1].archived
                || entries[i].frozen != CLS_CACHE_AGE_UNFROZEN
            {
                continue;
            }
            let gap = (entries[i + 1].t_ns - entries[i].t_ns).max(0);
            match &entries[i].loc {
                Loc::Fin(idx) => inner.finished[*idx].cls_frozen_gap_ns = gap,
                Loc::Active(f) => {
                    let _ = f.cls_frozen_gap_ns.compare_exchange(
                        CLS_CACHE_AGE_UNFROZEN,
                        gap,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    );
                }
                Loc::ArchiveOnly => {}
            }
        }
    }

    /// Full Go `AddFinished` (`flight.go:723`): store pairing/lineage archive/trim PLUS
    /// heatmap activity (skipped for `count_tokens`) and `[flight] #N archived ...` log line.
    pub fn add_finished(&self, f: &Flight) {
        let msg = self.add_finished_core(f);
        self.log_line(&msg);
    }

    pub fn refresh_archived_down(&self, f: &Flight) {
        self.finished.refresh_archived_down(f);
    }

    /// In-flight first, then finished newest-first. Returns `Some((body, translated))` when
    /// the flight ID exists in either pool (`body` empty vec when unrecorded), `None` when
    /// the ID is absent from both.
    pub fn find_req_body(&self, id: u64) -> Option<(Vec<u8>, String)> {
        if let Some(r) = self.flights.find_req_body(id) {
            return Some(r);
        }
        self.finished.find_req_body(id)
    }

    /// Exact Go `FindReqBody` tuple shape (`("", "")`-equivalent `("", vec![])` when absent).
    pub fn find_req_body_go(&self, id: u64) -> (Vec<u8>, String) {
        find_req_body(&self.flights, &self.finished, id)
    }

    pub fn compute_lineage(&self, f: &Flight, body: &[u8]) {
        compute_lineage(&self.finished, &self.flights, f, body);
    }

    pub fn compute_anonymous_lineage(&self, f: &Flight, body: &[u8]) {
        compute_anonymous_lineage(&self.finished, &self.flights, f, body);
    }

    pub fn snapshot_cache_obs(&self) -> Vec<CacheObsRow> {
        self.finished.snapshot_cache_obs(self.cache_obs_now())
    }

    pub fn snapshot_cache_obs_at(&self, now: SystemTime) -> Vec<CacheObsRow> {
        self.finished.snapshot_cache_obs(now)
    }

    pub(crate) fn cache_obs_now(&self) -> SystemTime {
        let g = self.cache_obs_clock.lock();
        match *g {
            Some(t) => t,
            None => SystemTime::now(),
        }
    }

    /// Pins the `now` clock used by `RecorderState::add_finished` (cache observation formation
    /// timestamps and `ended`), `RecorderState::snapshot_cache_obs`, and `trim_finished` so
    /// tests get deterministic ages. Call `clear_cache_obs_clock_for_test` to restore wall clock.
    pub fn set_cache_obs_clock_for_test(&self, now: SystemTime) {
        *self.cache_obs_clock.lock() = Some(now);
    }

    pub fn clear_cache_obs_clock_for_test(&self) {
        *self.cache_obs_clock.lock() = None;
    }

    pub fn trim_finished(&self) {
        self.finished
            .trim_with_now(self.default_cache_ttl_secs, self.cache_obs_now());
    }

    pub fn set_finished_cap(&self, n: i32) {
        self.finished.cap.store(n, Ordering::SeqCst);
        self.trim_finished();
    }

    /// `main.go` `clearStats` (`main.go:86-111`): resets stats counters (leaving `active` and
    /// `waiting` and flight numbering/in-flight map untouched), finished + lineage archive +
    /// cache observations, and zeroes the heatmap and saves it. `recent_sample_window <= 0`
    /// disables samples (`sample_cap = 0`).
    pub fn clear_stats(&self, recent_sample_window: i64) {
        let window = if recent_sample_window > 0 {
            recent_sample_window as usize
        } else {
            0
        };
        self.stats.reset_counters(window);
        {
            let mut chains = self.cls_chain.lock();
            self.finished.clear_stats_data();
            chains.clear();
        }
        self.heat.clear();
        let _ = self.heat.save();
    }

    pub fn set_heat_dir_from_config_path(&self, cfg_path: &Path) {
        self.heat.set_from_config_path(cfg_path);
    }

    /// Opens `path` with create+append and stores it in `log_file`. On empty path or open
    /// error stores `None` and logs via `log::warn!`.
    pub fn set_log_file(&self, path: &Path) {
        if path.as_os_str().is_empty() {
            *self.log_file.lock() = None;
            log::warn!("[log] log_file path is empty; disabling file log");
            return;
        }
        match OpenOptions::new().create(true).append(true).open(path) {
            Ok(f) => {
                *self.log_file.lock() = Some(f);
            }
            Err(e) => {
                *self.log_file.lock() = None;
                log::warn!("[log] failed to open log file {}: {}", path.display(), e);
            }
        }
    }

    pub fn clear_log_file(&self) {
        *self.log_file.lock() = None;
    }

    /// Formats `YYYY/MM/DD HH:MM:SS <msg>\n` and appends to `logs`, stderr, and `log_file` (when set).
    pub fn log_line(&self, msg: &str) {
        self.log_line_with_stderr(msg, true);
    }

    pub fn log_line_with_stderr(&self, msg: &str, stderr: bool) {
        let line = format!(
            "{} {}\n",
            chrono::Local::now().format("%Y/%m/%d %H:%M:%S"),
            msg
        );
        self.write_log_formatted(&line, stderr);
    }

    /// Appends an already formatted line verbatim (used when an external logger already added a timestamp).
    pub fn log_raw(&self, line: &str, stderr: bool) {
        self.write_log_formatted(line, stderr);
    }

    fn write_log_formatted(&self, line: &str, stderr: bool) {
        self.logs.append(line);
        if stderr {
            let _ = std::io::stderr().write_all(line.as_bytes());
        }
        if let Some(f) = self.log_file.lock().as_mut() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }

    /// Clean-slate reset for isolated tests (equivalent of Go `proxy`'s test `resetStats` plus
    /// log ring, heat slots/dirty, cap 15, and clock override reset). Keeps configured
    /// `log_file` and `heat` file path bindings.
    pub fn reset_all_for_test(&self) {
        let mut chains = self.cls_chain.lock();
        self.stats.zero_all_for_test();
        self.flights.clear_and_reset_ids();
        self.logs.clear();
        self.finished.clear_stats_data();
        chains.clear();
        drop(chains);
        self.finished.cap.store(15, Ordering::SeqCst);
        self.finished
            .default_cache_ttl_secs
            .store(DEFAULT_CACHE_TTL_SECS, Ordering::SeqCst);
        self.heat.reset_for_test();
        self.full_store.store(true, Ordering::SeqCst);
        *self.cache_obs_clock.lock() = None;
    }
}

/// Internal helpers exposed for golden and integration tests (mirrors unexported Go helpers).
/// Every item here is also listed with its exact signature in `tests/API_SURFACE.md`.
#[doc(hidden)]
pub mod test_internals {
    use std::collections::BTreeMap;
    use std::time::SystemTime;

    pub use crate::cacheobs::fmt_obs_dur;
    pub use crate::flight::stage_color;
    pub use crate::lineage::{ANON_CONV_PREFIX, LINEAGE_HASH_CAP, LINEAGE_TAIL_CAP};
    pub use crate::sse_stats::{
        is_empty_args_json_bytes, parse_responses_stream_stats_opt, parse_sse_stats_opt,
    };

    pub const DEFAULT_CACHE_TTL_SECS: i64 = crate::flight::DEFAULT_CACHE_TTL_SECS;

    pub fn strip_cache_control(b: &[u8]) -> Vec<u8> {
        crate::lineage::strip_cache_control(b)
    }

    pub fn strip_cc(b: &[u8]) -> Vec<u8> {
        strip_cache_control(b)
    }

    /// Returns logical slice length `n` while mutating `buf`'s backing bytes in place and
    /// keeping `buf.len()` unchanged (Go slice-header aliasing of `stripCacheControl`).
    pub fn strip_cache_control_inplace_sim(buf: &mut Vec<u8>) -> usize {
        crate::lineage::strip_cache_control_inplace_sim(buf)
    }

    pub fn strip_volatile_env_blocks(b: &[u8]) -> Vec<u8> {
        crate::lineage::strip_volatile_env_blocks(b)
    }

    pub fn strip_vol(b: &[u8]) -> Vec<u8> {
        strip_volatile_env_blocks(b)
    }

    pub fn strip_git_status_body(b: &[u8]) -> Vec<u8> {
        crate::lineage::strip_git_status_body(b)
    }

    pub fn strip_git(b: &[u8]) -> Vec<u8> {
        strip_git_status_body(b)
    }

    pub fn strip_date_stamp_value(b: &[u8]) -> Vec<u8> {
        crate::lineage::strip_date_stamp_value(b)
    }

    pub fn strip_date(b: &[u8]) -> Vec<u8> {
        strip_date_stamp_value(b)
    }

    pub fn common_prefix_len(a: &[u8], b: &[u8]) -> usize {
        crate::lineage::common_prefix_len(a, b)
    }

    pub fn prefix_len(a: &[u8], b: &[u8]) -> usize {
        common_prefix_len(a, b)
    }

    pub fn hash_lineage(body: &[u8]) -> (Vec<Vec<u8>>, Vec<u64>) {
        crate::lineage::hash_lineage(body)
    }

    pub fn hash_elems(body: &[u8]) -> (Vec<Vec<u8>>, Vec<u64>) {
        hash_lineage(body)
    }

    pub fn extract_reply_signatures(content: &[u8]) -> Vec<String> {
        crate::lineage::extract_reply_signatures(content)
    }

    pub fn assistant_element_signatures(elem: &[u8]) -> Vec<String> {
        crate::lineage::assistant_element_signatures(elem)
    }

    pub fn record_cache_obs_locked(
        map: &mut BTreeMap<String, crate::cacheobs::CacheObsEntry>,
        key: &str,
        kind: crate::cacheobs::CacheObsKind,
        interval_ns: i64,
        now: SystemTime,
    ) {
        crate::cacheobs::record_cache_obs_into(map, key, kind, interval_ns, now);
    }

    pub fn append_lineage_archive_locked(
        archive: &mut Vec<crate::flight::ArchivedLineage>,
        row: crate::flight::ArchivedLineage,
    ) {
        crate::flight::append_lineage_archive_into(archive, row);
    }

    pub fn go_trim_space(b: &[u8]) -> &[u8] {
        crate::gojson::trim_go_space(b)
    }

    pub fn go_json_validate(b: &[u8]) -> bool {
        crate::gojson::validate(b)
    }
}
