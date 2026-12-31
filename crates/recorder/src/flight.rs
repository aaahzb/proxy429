//! In-flight streams, finished stream store, caps, trimming, and archival
//! (`internal/recorder/flight.go`).

use p429_pipeline::{FlightTap, SearchReplayCtx};
use parking_lot::{Mutex, RwLock};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::cacheobs::{
    classify_cache_observation, conv_key_of, obs_key_of, record_cache_obs_into, CacheObsKind,
};
use crate::stats::{duration_ms_signed, now_unix_nanos, system_time_diff_ns, unix_nanos_of};

pub const FLIGHT_CONTENT_CAP: usize = 256 * 1024;
pub const STAGE_REQUEST: i32 = 0;
pub const STAGE_ROUTE: i32 = 1;
pub const STAGE_ATTEMPT: i32 = 2;
pub const STAGE_FORWARD: i32 = 3;
pub const CLS_CHAIN_CONV_PREFIX: &str = "\u{0}cls|";

pub const ROUTE_PASSTHROUGH: i32 = 0;
pub const ROUTE_PATTERN: i32 = 1;
pub const ROUTE_CLASSIFIER: i32 = 2;
pub const ROUTE_FAST: i32 = 3;
pub const ROUTE_MULTIMODAL: i32 = 4;
pub const ROUTE_SEARCH: i32 = 5;

pub const LINEAGE_ARCHIVE_CAP: usize = 4096;
pub const DEFAULT_CACHE_TTL_SECS: i64 = 300;
pub const COUNT_TOKENS_PATH: &str = "/v1/messages/count_tokens";
/// Sentinel for a classifier cache-age bracket that has not frozen yet.
pub const CLS_CACHE_AGE_UNFROZEN: i64 = -1;

pub fn stage_color(s: i32) -> i32 {
    if s >= STAGE_FORWARD {
        2
    } else if s >= STAGE_ROUTE {
        1
    } else {
        0
    }
}

fn go_append(dst: &mut Option<Vec<u8>>, data: &[u8]) {
    if data.is_empty() {
        return;
    }
    dst.get_or_insert_with(Vec::new).extend_from_slice(data);
}

fn capped_tail_append(buf: &mut Vec<u8>, data: &[u8]) {
    if !data.is_empty() {
        buf.extend_from_slice(data);
    }
    if buf.len() > FLIGHT_CONTENT_CAP {
        let cut = buf.len() - FLIGHT_CONTENT_CAP;
        buf.drain(..cut);
        if let Some(pos) = crate::gojson::index_subslice(buf, b"\n\n", 0) {
            buf.drain(..pos + 2);
        }
    }
}

pub(crate) fn real_model_from(
    upstream_model: &str,
    target_model: &str,
    orig_model: &str,
) -> String {
    if !upstream_model.is_empty() {
        upstream_model.to_string()
    } else if !target_model.is_empty() {
        target_model.to_string()
    } else {
        orig_model.to_string()
    }
}

pub(crate) fn model_display_from(
    orig_model: &str,
    target_model: &str,
    effort: &str,
    compact_effort: &str,
) -> String {
    let effort = if !compact_effort.is_empty() {
        compact_effort
    } else {
        effort
    };
    let mut model = orig_model.to_string();
    if !target_model.is_empty() && target_model != orig_model {
        model.push_str(" -> ");
        if !effort.is_empty() {
            model.push('[');
            model.push_str(effort);
            model.push_str("] ");
        }
        model.push_str(target_model);
    } else if !effort.is_empty() && !model.is_empty() {
        model.push_str(" [");
        model.push_str(effort);
        model.push(']');
    }
    model
}

pub(crate) fn tool_calls_tag_from(
    tool_names: &[String],
    tool_calls: &BTreeMap<String, i64>,
    tool_empty: &BTreeMap<String, i64>,
) -> String {
    let mut b = String::new();
    for n in tool_names {
        let c = tool_calls.get(n).copied().unwrap_or(0);
        let suffix = if c > 1 {
            c
        } else if tool_empty.get(n).copied().unwrap_or(0) > 0 {
            0
        } else {
            1
        };
        b.push('[');
        b.push_str(n);
        b.push('*');
        b.push_str(&suffix.to_string());
        b.push(']');
    }
    b
}

#[derive(Debug, Default)]
pub struct FlightInner {
    pub status: u16,
    pub gave_up: bool,
    pub orig_model: String,
    pub target_model: String,
    pub upstream_model: String,
    pub in_tokens: i64,
    pub cache_read: i64,
    pub cache_creation: i64,
    pub out_tokens: i64,
    pub first_byte_ms: i64,
    pub tps: f64,
    pub search_prompt: String,
    pub search_marker: bool,
    pub search_level: String,
    pub think_from: String,
    pub think_to: String,
    pub token_cap_drop: String,
    pub effort: String,
    pub search_guard_armed: bool,
    pub search_guard: bool,
    pub translated: String,
    pub count_tokens: bool,
    pub no_stop: bool,
    pub conv_id: String,
    pub conv_anchor: String,
    pub upstream_key: String,
    pub think: String,
    pub last_flight: u64,
    pub msg_hashes: Vec<u64>,
    pub msg_tail: Vec<u8>,
    pub search_replay: Option<SearchReplayCtx>,
    pub content: Vec<u8>,
    pub req_body: Option<Vec<u8>>,
    pub full_content: Option<Vec<u8>>,
    pub full_partial: bool,
    pub req_truncated: bool,
    pub req_down: Option<Vec<u8>>,
    pub req_down_truncated: bool,
    pub content_down: Vec<u8>,
    pub full_content_down: Option<Vec<u8>>,
    pub full_partial_down: bool,
    pub tool_names: Vec<String>,
    pub tool_calls: BTreeMap<String, i64>,
    pub tool_empty: BTreeMap<String, i64>,
}

#[derive(Clone, Debug)]
pub struct FlightSnapshot {
    pub id: u64,
    pub start: SystemTime,
    pub phase: i32,
    pub bytes: i64,
    pub model_logged: bool,
    pub stage: i32,
    pub stage_start: i64,
    pub attempt: i32,
    pub attempt_start: i64,
    pub route_reason: i32,
    pub delivered: bool,
    pub tok_in: i64,
    pub tok_out: i64,
    pub tok_cache_read: i64,
    pub tok_cache_creation: i64,
    pub compaction: bool,
    pub title_refresh: bool,
    pub search_stripped: i32,
    pub strip_thinking: bool,
    pub compact_effort: String,
    pub status: u16,
    pub gave_up: bool,
    pub orig_model: String,
    pub target_model: String,
    pub upstream_model: String,
    pub in_tokens: i64,
    pub cache_read: i64,
    pub cache_creation: i64,
    pub out_tokens: i64,
    pub first_byte_ms: i64,
    pub tps: f64,
    pub search_prompt: String,
    pub search_marker: bool,
    pub search_level: String,
    pub think_from: String,
    pub think_to: String,
    pub token_cap_drop: String,
    pub effort: String,
    pub search_guard_armed: bool,
    pub search_guard: bool,
    pub translated: String,
    pub count_tokens: bool,
    pub no_stop: bool,
    pub conv_id: String,
    pub conv_anchor: String,
    pub upstream_key: String,
    pub think: String,
    pub last_flight: u64,
    pub msg_hashes: Vec<u64>,
    pub msg_tail: Vec<u8>,
    pub search_replay: Option<SearchReplayCtx>,
    pub content: Vec<u8>,
    pub req_body: Option<Vec<u8>>,
    pub full_content: Option<Vec<u8>>,
    pub full_partial: bool,
    pub req_truncated: bool,
    pub req_down: Option<Vec<u8>>,
    pub req_down_truncated: bool,
    pub content_down: Vec<u8>,
    pub full_content_down: Option<Vec<u8>>,
    pub full_partial_down: bool,
    pub tool_names: Vec<String>,
    pub tool_calls: BTreeMap<String, i64>,
    pub tool_empty: BTreeMap<String, i64>,
}

impl Default for FlightSnapshot {
    fn default() -> Self {
        Self {
            id: Default::default(),
            start: UNIX_EPOCH,
            phase: Default::default(),
            bytes: Default::default(),
            model_logged: Default::default(),
            stage: Default::default(),
            stage_start: Default::default(),
            attempt: Default::default(),
            attempt_start: Default::default(),
            route_reason: Default::default(),
            delivered: Default::default(),
            tok_in: Default::default(),
            tok_out: Default::default(),
            tok_cache_read: Default::default(),
            tok_cache_creation: Default::default(),
            compaction: Default::default(),
            title_refresh: Default::default(),
            search_stripped: Default::default(),
            strip_thinking: Default::default(),
            compact_effort: Default::default(),
            status: Default::default(),
            gave_up: Default::default(),
            orig_model: Default::default(),
            target_model: Default::default(),
            upstream_model: Default::default(),
            in_tokens: Default::default(),
            cache_read: Default::default(),
            cache_creation: Default::default(),
            out_tokens: Default::default(),
            first_byte_ms: Default::default(),
            tps: Default::default(),
            search_prompt: Default::default(),
            search_marker: Default::default(),
            search_level: Default::default(),
            think_from: Default::default(),
            think_to: Default::default(),
            token_cap_drop: Default::default(),
            effort: Default::default(),
            search_guard_armed: Default::default(),
            search_guard: Default::default(),
            translated: Default::default(),
            count_tokens: Default::default(),
            no_stop: Default::default(),
            conv_id: Default::default(),
            conv_anchor: Default::default(),
            upstream_key: Default::default(),
            think: Default::default(),
            last_flight: Default::default(),
            msg_hashes: Default::default(),
            msg_tail: Default::default(),
            search_replay: Default::default(),
            content: Default::default(),
            req_body: Default::default(),
            full_content: Default::default(),
            full_partial: Default::default(),
            req_truncated: Default::default(),
            req_down: Default::default(),
            req_down_truncated: Default::default(),
            content_down: Default::default(),
            full_content_down: Default::default(),
            full_partial_down: Default::default(),
            tool_names: Default::default(),
            tool_calls: Default::default(),
            tool_empty: Default::default(),
        }
    }
}

/// Small display-only copy of a live flight for the 500 ms console poll: same metadata as
/// [`FlightSnapshot`] minus every heavy payload (content/request buffers, lineage hashes, tool maps).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlightLightSnapshot {
    pub model: String,
    pub status: u16,
    pub translated: String,
    pub count_tokens: bool,
    pub search_prompt: String,
    pub search_marker: bool,
    pub search_level: String,
    pub think_from: String,
    pub think_to: String,
    pub token_cap_drop: String,
    pub think: String,
    pub last_flight: u64,
    pub orig_model: String,
    pub target_model: String,
    pub upstream_model: String,
    pub conv_key: String,
    pub tools: String,
    pub req_trunc: bool,
    pub has_full: bool,
    pub req_down: bool,
    pub resp_down: bool,
    pub req_down_trunc: bool,
    pub has_full_down: bool,
}

pub struct Flight {
    pub id: u64,
    pub start: SystemTime,
    pub phase: AtomicI32,
    pub bytes: AtomicI64,
    pub model_logged: AtomicBool,
    pub stage: AtomicI32,
    pub stage_start: AtomicI64,
    pub forward_ns: AtomicI64,
    pub cls_frozen_gap_ns: AtomicI64,
    pub attempt: AtomicI32,
    pub attempt_start: AtomicI64,
    pub route_reason: AtomicI32,
    pub delivered: AtomicBool,
    pub tok_in: AtomicI64,
    pub tok_out: AtomicI64,
    pub tok_cache_read: AtomicI64,
    pub tok_cache_creation: AtomicI64,
    pub compaction: AtomicBool,
    pub title_refresh: AtomicBool,
    pub search_stripped: AtomicI32,
    pub strip_thinking: AtomicBool,
    compact_effort: RwLock<String>,
    inner: Mutex<FlightInner>,
    full_store: AtomicBool,
    pub(crate) finished_ref: RwLock<Weak<FinishedStore>>,
}

impl Default for Flight {
    fn default() -> Self {
        Self::bare(0, SystemTime::now())
    }
}

impl Flight {
    fn bare(id: u64, start: SystemTime) -> Self {
        Self {
            id,
            start,
            phase: AtomicI32::new(0),
            bytes: AtomicI64::new(0),
            model_logged: AtomicBool::new(false),
            stage: AtomicI32::new(STAGE_REQUEST),
            stage_start: AtomicI64::new(unix_nanos_of(start)),
            forward_ns: AtomicI64::new(0),
            cls_frozen_gap_ns: AtomicI64::new(CLS_CACHE_AGE_UNFROZEN),
            attempt: AtomicI32::new(0),
            attempt_start: AtomicI64::new(0),
            route_reason: AtomicI32::new(ROUTE_PASSTHROUGH),
            delivered: AtomicBool::new(false),
            tok_in: AtomicI64::new(0),
            tok_out: AtomicI64::new(0),
            tok_cache_read: AtomicI64::new(0),
            tok_cache_creation: AtomicI64::new(0),
            compaction: AtomicBool::new(false),
            title_refresh: AtomicBool::new(false),
            search_stripped: AtomicI32::new(0),
            strip_thinking: AtomicBool::new(false),
            compact_effort: RwLock::new(String::new()),
            inner: Mutex::new(FlightInner::default()),
            full_store: AtomicBool::new(true),
            finished_ref: RwLock::new(Weak::new()),
        }
    }

    pub fn new(id: u64, start: SystemTime) -> Arc<Self> {
        Arc::new(Self::bare(id, start))
    }

    pub fn with_inner<R>(&self, f: impl FnOnce(&mut FlightInner) -> R) -> R {
        let mut g = self.inner.lock();
        f(&mut g)
    }

    pub fn snapshot(&self) -> FlightSnapshot {
        let compact_effort = self.compact_effort_value();
        let g = self.inner.lock();
        FlightSnapshot {
            id: self.id,
            start: self.start,
            phase: self.phase.load(Ordering::SeqCst),
            bytes: self.bytes.load(Ordering::SeqCst),
            model_logged: self.model_logged.load(Ordering::SeqCst),
            stage: self.stage.load(Ordering::SeqCst),
            stage_start: self.stage_start.load(Ordering::SeqCst),
            attempt: self.attempt.load(Ordering::SeqCst),
            attempt_start: self.attempt_start.load(Ordering::SeqCst),
            route_reason: self.route_reason.load(Ordering::SeqCst),
            delivered: self.delivered.load(Ordering::SeqCst),
            tok_in: self.tok_in.load(Ordering::SeqCst),
            tok_out: self.tok_out.load(Ordering::SeqCst),
            tok_cache_read: self.tok_cache_read.load(Ordering::SeqCst),
            tok_cache_creation: self.tok_cache_creation.load(Ordering::SeqCst),
            compaction: self.compaction.load(Ordering::SeqCst),
            title_refresh: self.title_refresh.load(Ordering::SeqCst),
            search_stripped: self.search_stripped.load(Ordering::SeqCst),
            strip_thinking: self.strip_thinking.load(Ordering::SeqCst),
            compact_effort,
            status: g.status,
            gave_up: g.gave_up,
            orig_model: g.orig_model.clone(),
            target_model: g.target_model.clone(),
            upstream_model: g.upstream_model.clone(),
            in_tokens: g.in_tokens,
            cache_read: g.cache_read,
            cache_creation: g.cache_creation,
            out_tokens: g.out_tokens,
            first_byte_ms: g.first_byte_ms,
            tps: g.tps,
            search_prompt: g.search_prompt.clone(),
            search_marker: g.search_marker,
            search_level: g.search_level.clone(),
            think_from: g.think_from.clone(),
            think_to: g.think_to.clone(),
            token_cap_drop: g.token_cap_drop.clone(),
            effort: g.effort.clone(),
            search_guard_armed: g.search_guard_armed,
            search_guard: g.search_guard,
            translated: g.translated.clone(),
            count_tokens: g.count_tokens,
            no_stop: g.no_stop,
            conv_id: g.conv_id.clone(),
            conv_anchor: g.conv_anchor.clone(),
            upstream_key: g.upstream_key.clone(),
            think: g.think.clone(),
            last_flight: g.last_flight,
            msg_hashes: g.msg_hashes.clone(),
            msg_tail: g.msg_tail.clone(),
            search_replay: g.search_replay.clone(),
            content: g.content.clone(),
            req_body: g.req_body.clone(),
            full_content: g.full_content.clone(),
            full_partial: g.full_partial,
            req_truncated: g.req_truncated,
            req_down: g.req_down.clone(),
            req_down_truncated: g.req_down_truncated,
            content_down: g.content_down.clone(),
            full_content_down: g.full_content_down.clone(),
            full_partial_down: g.full_partial_down,
            tool_names: g.tool_names.clone(),
            tool_calls: g.tool_calls.clone(),
            tool_empty: g.tool_empty.clone(),
        }
    }

    /// Metadata-only snapshot for hot polling paths (console `/__logs/data`, `/__lineage`): skips
    /// cloning content/request bodies and lineage buffers under one brief lock.
    pub fn light_snapshot(&self) -> FlightLightSnapshot {
        let ce = self.compact_effort_value();
        let g = self.inner.lock();
        FlightLightSnapshot {
            model: model_display_from(&g.orig_model, &g.target_model, &g.effort, &ce),
            status: g.status,
            translated: g.translated.clone(),
            count_tokens: g.count_tokens,
            search_prompt: g.search_prompt.clone(),
            search_marker: g.search_marker,
            search_level: g.search_level.clone(),
            think_from: g.think_from.clone(),
            think_to: g.think_to.clone(),
            token_cap_drop: g.token_cap_drop.clone(),
            think: g.think.clone(),
            last_flight: g.last_flight,
            orig_model: g.orig_model.clone(),
            target_model: g.target_model.clone(),
            upstream_model: g.upstream_model.clone(),
            conv_key: conv_key_of(&g.conv_id, &g.conv_anchor),
            tools: tool_calls_tag_from(&g.tool_names, &g.tool_calls, &g.tool_empty),
            req_trunc: g.req_truncated,
            has_full: g.full_content.is_some(),
            req_down: g.req_down.is_some(),
            resp_down: !g.content_down.is_empty(),
            req_down_trunc: g.req_down_truncated,
            has_full_down: g.full_content_down.is_some(),
        }
    }

    pub fn set_compact_effort(&self, level: &str) {
        *self.compact_effort.write() = level.to_string();
    }

    pub fn compact_effort_value(&self) -> String {
        self.compact_effort.read().clone()
    }

    pub fn note_live_usage(
        &self,
        input: i64,
        cache_read: i64,
        cache_creation: i64,
        out: i64,
        delta_seen: bool,
    ) {
        let total = input.wrapping_add(cache_read).wrapping_add(cache_creation);
        if total > 0 {
            self.tok_in
                .store(total.wrapping_shl(1) | 1, Ordering::SeqCst);
            self.tok_cache_read.store(cache_read, Ordering::SeqCst);
            self.tok_cache_creation
                .store(cache_creation, Ordering::SeqCst);
        }
        if delta_seen {
            self.tok_out
                .store(out.wrapping_shl(1) | 1, Ordering::SeqCst);
        }
    }

    pub fn live_cache_split(&self) -> (i64, i64) {
        if self.tok_in.load(Ordering::SeqCst) & 1 == 0 {
            return (0, 0);
        }
        (
            self.tok_cache_read.load(Ordering::SeqCst),
            self.tok_cache_creation.load(Ordering::SeqCst),
        )
    }

    pub fn live_tokens(&self) -> (i64, bool, i64, bool) {
        let p = self.tok_in.load(Ordering::SeqCst);
        let (input, in_seen) = if p & 1 == 1 {
            (p >> 1, true)
        } else {
            (0, false)
        };
        let p = self.tok_out.load(Ordering::SeqCst);
        let (out, out_seen) = if p & 1 == 1 {
            (p >> 1, true)
        } else {
            (0, false)
        };
        (input, in_seen, out, out_seen)
    }

    pub fn reset_live_usage(&self) {
        self.tok_in.store(0, Ordering::SeqCst);
        self.tok_out.store(0, Ordering::SeqCst);
        self.tok_cache_read.store(0, Ordering::SeqCst);
        self.tok_cache_creation.store(0, Ordering::SeqCst);
    }

    pub fn real_model(&self) -> String {
        self.with_inner(|i| real_model_from(&i.upstream_model, &i.target_model, &i.orig_model))
    }

    pub fn model_display(&self) -> String {
        let ce = self.compact_effort_value();
        self.with_inner(|i| model_display_from(&i.orig_model, &i.target_model, &i.effort, &ce))
    }

    pub fn responses_raw(&self) -> bool {
        self.with_inner(|i| i.translated == "responses-raw")
    }

    pub fn note_tool_call(&self, name: &str) {
        if name.is_empty() {
            return;
        }
        self.with_inner(|i| {
            if i.tool_calls.get(name).copied().unwrap_or(0) == 0 {
                i.tool_names.push(name.to_string());
            }
            *i.tool_calls.entry(name.to_string()).or_insert(0) += 1;
        });
    }

    pub fn note_tool_call_empty(&self, name: &str) {
        self.with_inner(|i| {
            if i.tool_calls.get(name).copied().unwrap_or(0) > 0 {
                *i.tool_empty.entry(name.to_string()).or_insert(0) += 1;
            }
        });
    }

    pub fn tool_calls_tag(&self) -> String {
        self.with_inner(|i| tool_calls_tag_from(&i.tool_names, &i.tool_calls, &i.tool_empty))
    }

    pub fn set_stage(&self, s: i32) {
        let prev = self.stage.load(Ordering::SeqCst);
        if s == STAGE_FORWARD && prev != STAGE_FORWARD {
            let now_ns = now_unix_nanos();
            let _ = self
                .forward_ns
                .compare_exchange(0, now_ns, Ordering::SeqCst, Ordering::SeqCst);
        }
        if stage_color(s) != stage_color(prev) {
            self.stage_start.store(now_unix_nanos(), Ordering::SeqCst);
        }
        self.stage.store(s, Ordering::SeqCst);
    }

    pub fn stage_ms(&self) -> i64 {
        now_unix_nanos().wrapping_sub(self.stage_start.load(Ordering::SeqCst)) / 1_000_000
    }

    pub fn attempt_ms(&self) -> i64 {
        let t = self.attempt_start.load(Ordering::SeqCst);
        if t == 0 {
            -1
        } else {
            now_unix_nanos().wrapping_sub(t) / 1_000_000
        }
    }

    pub fn full_store_enabled(&self) -> bool {
        self.full_store.load(Ordering::SeqCst)
    }

    pub fn set_full_store(&self, on: bool) {
        self.full_store.store(on, Ordering::SeqCst);
    }

    pub fn append_content(&self, data: &[u8]) {
        let full_store = self.full_store.load(Ordering::SeqCst);
        self.with_inner(|i| {
            if full_store {
                if !i.full_partial {
                    go_append(&mut i.full_content, data);
                }
            } else if !i.full_partial {
                i.full_partial = true;
                i.full_content = None;
            }
            capped_tail_append(&mut i.content, data);
        });
    }

    pub fn append_content_down(&self, data: &[u8]) {
        let full_store = self.full_store.load(Ordering::SeqCst);
        self.with_inner(|i| {
            if full_store {
                if !i.full_partial_down {
                    go_append(&mut i.full_content_down, data);
                }
            } else if !i.full_partial_down {
                i.full_partial_down = true;
                i.full_content_down = None;
            }
            capped_tail_append(&mut i.content_down, data);
        });
    }

    pub fn set_req_body(&self, b: &[u8]) {
        self.set_req_body_opt(Some(b));
    }

    pub fn set_req_body_opt(&self, b: Option<&[u8]>) {
        let full_store = self.full_store.load(Ordering::SeqCst);
        let (stored, truncated) = match b {
            Some(bytes) if !full_store && bytes.len() > FLIGHT_CONTENT_CAP => {
                (Some(bytes[..FLIGHT_CONTENT_CAP].to_vec()), true)
            }
            Some(bytes) => (Some(bytes.to_vec()), false),
            None => (None, false),
        };
        self.with_inner(|i| {
            i.req_body = stored;
            i.req_truncated = truncated;
        });
    }

    pub fn set_req_down(&self, b: &[u8]) {
        self.set_req_down_opt(Some(b));
    }

    pub fn set_req_down_opt(&self, b: Option<&[u8]>) {
        let full_store = self.full_store.load(Ordering::SeqCst);
        let (stored, truncated) = match b {
            Some(bytes) if !full_store && bytes.len() > FLIGHT_CONTENT_CAP => {
                (Some(bytes[..FLIGHT_CONTENT_CAP].to_vec()), true)
            }
            Some(bytes) => (Some(bytes.to_vec()), false),
            None => (None, false),
        };
        self.with_inner(|i| {
            i.req_down = stored;
            i.req_down_truncated = truncated;
        });
    }

    pub fn snapshot_content(&self) -> Vec<u8> {
        self.inner.lock().content.clone()
    }

    pub fn snapshot_req_body(&self) -> Vec<u8> {
        self.inner.lock().req_body.clone().unwrap_or_default()
    }

    pub fn snapshot_req_body_opt(&self) -> Option<Vec<u8>> {
        self.inner.lock().req_body.clone()
    }

    pub fn snapshot_full_content(&self) -> Vec<u8> {
        self.inner.lock().full_content.clone().unwrap_or_default()
    }

    pub fn snapshot_full_content_opt(&self) -> Option<Vec<u8>> {
        self.inner.lock().full_content.clone()
    }

    pub fn snapshot_content_down(&self) -> Vec<u8> {
        self.inner.lock().content_down.clone()
    }

    /// Exact Go `SnapshotContentDown`: returns `None` when `content_down` is empty.
    pub fn snapshot_content_down_opt(&self) -> Option<Vec<u8>> {
        let g = self.inner.lock();
        if g.content_down.is_empty() {
            None
        } else {
            Some(g.content_down.clone())
        }
    }

    pub fn snapshot_req_down(&self) -> Vec<u8> {
        self.inner.lock().req_down.clone().unwrap_or_default()
    }

    pub fn snapshot_req_down_opt(&self) -> Option<Vec<u8>> {
        self.inner.lock().req_down.clone()
    }

    pub fn snapshot_full_content_down(&self) -> Vec<u8> {
        self.inner
            .lock()
            .full_content_down
            .clone()
            .unwrap_or_default()
    }

    pub fn snapshot_full_content_down_opt(&self) -> Option<Vec<u8>> {
        self.inner.lock().full_content_down.clone()
    }

    pub fn req_trunc(&self) -> bool {
        self.inner.lock().req_truncated
    }

    pub fn has_req_body(&self) -> bool {
        self.inner.lock().req_body.is_some()
    }

    pub fn has_req_down(&self) -> bool {
        self.inner.lock().req_down.is_some()
    }

    pub fn has_content_down(&self) -> bool {
        !self.inner.lock().content_down.is_empty()
    }

    pub fn req_down_trunc(&self) -> bool {
        self.inner.lock().req_down_truncated
    }

    pub fn has_full_content_down(&self) -> bool {
        self.inner.lock().full_content_down.is_some()
    }

    pub fn has_full_content(&self) -> bool {
        self.inner.lock().full_content.is_some()
    }

    pub fn req_down_len_nonnull(&self) -> bool {
        self.inner.lock().req_down.is_some()
    }

    pub fn conv_key(&self) -> String {
        self.with_inner(|i| conv_key_of(&i.conv_id, &i.conv_anchor))
    }

    pub fn obs_key(&self) -> String {
        self.with_inner(|i| obs_key_of(&i.conv_id, &i.upstream_key))
    }

    pub fn reply_signatures(&self) -> Vec<String> {
        self.with_inner(|i| {
            let src: &[u8] = match &i.full_content {
                Some(full) if !full.is_empty() => full.as_slice(),
                _ => i.content.as_slice(),
            };
            crate::lineage::extract_reply_signatures(src)
        })
    }

    pub fn mark_client_gone(&self, client_cancelled: bool) {
        mark_client_gone(self, client_cancelled);
    }

    pub fn set_status(&self, status: u16) {
        self.with_inner(|i| i.status = status);
    }

    pub fn status(&self) -> u16 {
        self.inner.lock().status
    }

    pub fn set_gave_up(&self, v: bool) {
        self.with_inner(|i| i.gave_up = v);
    }

    pub fn set_no_stop(&self, v: bool) {
        self.with_inner(|i| i.no_stop = v);
    }

    pub fn set_count_tokens(&self, v: bool) {
        self.with_inner(|i| i.count_tokens = v);
    }

    pub fn count_tokens(&self) -> bool {
        self.inner.lock().count_tokens
    }

    pub fn set_search_guard(&self, v: bool) {
        self.with_inner(|i| i.search_guard = v);
    }

    pub fn set_search_guard_armed(&self, v: bool) {
        self.with_inner(|i| i.search_guard_armed = v);
    }

    pub fn set_search_marker(&self, v: bool) {
        self.with_inner(|i| i.search_marker = v);
    }

    pub fn set_token_cap_drop(&self, v: &str) {
        self.with_inner(|i| i.token_cap_drop = v.to_string());
    }

    pub fn set_search_prompt(&self, s: &str) {
        self.with_inner(|i| i.search_prompt = s.to_string());
    }

    pub fn set_search_level(&self, s: &str) {
        self.with_inner(|i| i.search_level = s.to_string());
    }

    pub fn set_translated(&self, s: &str) {
        self.with_inner(|i| i.translated = s.to_string());
    }

    pub fn translated(&self) -> String {
        self.inner.lock().translated.clone()
    }

    pub fn set_conv_id(&self, s: &str) {
        self.with_inner(|i| i.conv_id = s.to_string());
    }

    pub fn conv_id(&self) -> String {
        self.inner.lock().conv_id.clone()
    }

    pub fn set_conv_anchor(&self, s: &str) {
        self.with_inner(|i| i.conv_anchor = s.to_string());
    }

    pub fn set_upstream_key(&self, s: &str) {
        self.with_inner(|i| i.upstream_key = s.to_string());
    }

    pub fn set_think(&self, s: &str) {
        self.with_inner(|i| i.think = s.to_string());
    }

    pub fn set_effort(&self, s: &str) {
        self.with_inner(|i| i.effort = s.to_string());
    }

    pub fn set_orig_model(&self, s: &str) {
        self.with_inner(|i| i.orig_model = s.to_string());
    }

    pub fn set_target_model(&self, s: &str) {
        self.with_inner(|i| i.target_model = s.to_string());
    }

    pub fn set_upstream_model(&self, s: &str) {
        self.with_inner(|i| i.upstream_model = s.to_string());
    }

    pub fn set_models(&self, orig: &str, target: &str) {
        self.with_inner(|i| {
            i.orig_model = orig.to_string();
            i.target_model = target.to_string();
        });
    }

    pub fn set_usage_totals(&self, input: i64, cr: i64, cc: i64, out: i64) {
        self.with_inner(|i| {
            i.in_tokens = input;
            i.cache_read = cr;
            i.cache_creation = cc;
            i.out_tokens = out;
        });
    }

    pub fn usage_totals(&self) -> (i64, i64, i64, i64) {
        self.with_inner(|i| (i.in_tokens, i.cache_read, i.cache_creation, i.out_tokens))
    }

    pub fn note_first_byte(&self, ms: i64) {
        self.with_inner(|i| i.first_byte_ms = ms);
    }

    pub fn set_tps(&self, tps: f64) {
        self.with_inner(|i| i.tps = tps);
    }

    pub fn set_think_rewrite(&self, from: &str, to: &str) {
        self.with_inner(|i| {
            i.think_from = from.to_string();
            i.think_to = to.to_string();
        });
    }

    pub fn add_search_stripped(&self, n: i32) {
        self.search_stripped.fetch_add(n, Ordering::SeqCst);
    }

    pub fn set_search_replay(&self, ctx: Option<SearchReplayCtx>) {
        self.with_inner(|i| i.search_replay = ctx);
    }

    pub fn search_replay_snapshot(&self) -> Option<SearchReplayCtx> {
        self.inner.lock().search_replay.clone()
    }

    pub fn set_last_flight(&self, id: u64) {
        self.with_inner(|i| i.last_flight = id);
    }

    pub fn last_flight(&self) -> u64 {
        self.inner.lock().last_flight
    }

    pub fn msg_tail(&self) -> Vec<u8> {
        self.inner.lock().msg_tail.clone()
    }

    pub fn msg_hashes(&self) -> Vec<u64> {
        self.inner.lock().msg_hashes.clone()
    }

    pub fn refresh_archived_down(&self) {
        if let Some(store) = self.finished_ref.read().upgrade() {
            store.refresh_archived_down(self);
        }
    }
}

impl FlightTap for Flight {
    fn append_content_down(&self, data: &[u8]) {
        Flight::append_content_down(self, data);
    }

    fn refresh_archived_down(&self) {
        Flight::refresh_archived_down(self);
    }
}

pub struct FlightRegistry {
    pub next_id: AtomicU64,
    pub(crate) map: RwLock<HashMap<u64, Arc<Flight>>>,
    pub(crate) finished_ref: RwLock<Option<Weak<FinishedStore>>>,
}

impl Default for FlightRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl FlightRegistry {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(0),
            map: RwLock::new(HashMap::new()),
            finished_ref: RwLock::new(None),
        }
    }

    /// Equivalent of `Flights.NextID.Add(1)`: returns 1 on the first call from a fresh registry.
    pub fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::SeqCst).wrapping_add(1)
    }

    pub fn register(&self, f: Arc<Flight>) {
        if let Some(w) = self.finished_ref.read().clone() {
            *f.finished_ref.write() = w;
        }
        self.map.write().insert(f.id, f);
    }

    pub fn unregister(&self, id: u64) {
        self.map.write().remove(&id);
    }

    pub fn get(&self, id: u64) -> Option<Arc<Flight>> {
        self.map.read().get(&id).cloned()
    }

    /// Clones `Arc<Flight>` handles under the map lock, drops it, then sorts by id ascending.
    pub fn snapshot(&self) -> Vec<Arc<Flight>> {
        let mut out: Vec<Arc<Flight>> = {
            let m = self.map.read();
            m.values().cloned().collect()
        };
        out.sort_by_key(|f| f.id);
        out
    }

    pub fn len(&self) -> usize {
        self.map.read().len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.read().is_empty()
    }

    pub fn clear(&self) {
        self.map.write().clear();
    }

    pub fn clear_and_reset_ids(&self) {
        self.map.write().clear();
        self.next_id.store(0, Ordering::SeqCst);
    }

    pub fn find_req_body(&self, id: u64) -> Option<(Vec<u8>, String)> {
        let f = self.get(id)?;
        Some(f.with_inner(|i| (i.req_body.clone().unwrap_or_default(), i.translated.clone())))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FinishedFlight {
    pub id: u64,
    pub model: String,
    pub upstream_model: String,
    pub orig_model: String,
    pub target_model: String,
    pub route_reason: i32,
    pub status: u16,
    pub gave_up: bool,
    pub no_stop: bool,
    pub search_guard: bool,
    pub attempts: i32,
    pub bytes: i64,
    pub stage: i32,
    pub ended: SystemTime,
    pub total_ms: i64,
    pub content: Vec<u8>,
    pub req_body: Option<Vec<u8>>,
    pub full_content: Option<Vec<u8>>,
    pub req_truncated: bool,
    pub req_down: Option<Vec<u8>>,
    pub req_down_truncated: bool,
    pub content_down: Vec<u8>,
    pub full_content_down: Option<Vec<u8>>,
    pub in_tokens: i64,
    pub cache_read: i64,
    pub cache_creation: i64,
    pub out_tokens: i64,
    pub tok_in: i64,
    pub tok_in_seen: bool,
    pub tok_out: i64,
    pub tok_out_seen: bool,
    pub first_byte_ms: i64,
    pub tps: f64,
    pub search_prompt: String,
    pub search_marker: bool,
    pub compaction: bool,
    pub title_refresh: bool,
    pub search_level: String,
    pub think_from: String,
    pub think_to: String,
    pub token_cap_drop: String,
    pub translated: String,
    pub count_tokens: bool,
    pub tools: String,
    pub search_stripped: i32,
    pub conv_key: String,
    pub real_model: String,
    pub start: SystemTime,
    pub obs_key: String,
    pub upstream_key: String,
    pub think: String,
    pub conv_id: String,
    pub msg_hashes: Vec<u64>,
    pub reply_sigs: Vec<String>,
    pub msg_tail: Vec<u8>,
    pub last_flight: u64,
    pub forward_ns: i64,
    pub cls_frozen_gap_ns: i64,
}

impl Default for FinishedFlight {
    fn default() -> Self {
        Self {
            id: Default::default(),
            model: Default::default(),
            upstream_model: Default::default(),
            orig_model: Default::default(),
            target_model: Default::default(),
            route_reason: Default::default(),
            status: Default::default(),
            gave_up: Default::default(),
            no_stop: Default::default(),
            search_guard: Default::default(),
            attempts: Default::default(),
            bytes: Default::default(),
            stage: Default::default(),
            ended: UNIX_EPOCH,
            total_ms: Default::default(),
            content: Default::default(),
            req_body: Default::default(),
            full_content: Default::default(),
            req_truncated: Default::default(),
            req_down: Default::default(),
            req_down_truncated: Default::default(),
            content_down: Default::default(),
            full_content_down: Default::default(),
            in_tokens: Default::default(),
            cache_read: Default::default(),
            cache_creation: Default::default(),
            out_tokens: Default::default(),
            tok_in: Default::default(),
            tok_in_seen: Default::default(),
            tok_out: Default::default(),
            tok_out_seen: Default::default(),
            first_byte_ms: Default::default(),
            tps: Default::default(),
            search_prompt: Default::default(),
            search_marker: Default::default(),
            compaction: Default::default(),
            title_refresh: Default::default(),
            search_level: Default::default(),
            think_from: Default::default(),
            think_to: Default::default(),
            token_cap_drop: Default::default(),
            translated: Default::default(),
            count_tokens: Default::default(),
            tools: Default::default(),
            search_stripped: Default::default(),
            conv_key: Default::default(),
            real_model: Default::default(),
            start: UNIX_EPOCH,
            obs_key: Default::default(),
            upstream_key: Default::default(),
            think: Default::default(),
            conv_id: Default::default(),
            msg_hashes: Default::default(),
            reply_sigs: Default::default(),
            msg_tail: Default::default(),
            last_flight: Default::default(),
            forward_ns: Default::default(),
            cls_frozen_gap_ns: CLS_CACHE_AGE_UNFROZEN,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArchivedLineage {
    pub id: u64,
    pub last_flight: u64,
    pub real_model: String,
    pub cache_read: i64,
    pub cache_creation: i64,
    pub in_tokens: i64,
    pub out_tokens: i64,
    pub forward_ns: i64,
    pub conv_key: String,
}

#[derive(Default)]
pub struct FinishedInner {
    pub finished: Vec<FinishedFlight>,
    pub archive: Vec<ArchivedLineage>,
    pub cache_obs: BTreeMap<String, crate::cacheobs::CacheObsEntry>,
}

pub struct FinishedStore {
    pub cap: AtomicI32,
    pub default_cache_ttl_secs: AtomicI64,
    pub(crate) inner: Mutex<FinishedInner>,
}

impl Default for FinishedStore {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn append_lineage_archive_into(
    archive: &mut Vec<ArchivedLineage>,
    row: ArchivedLineage,
) {
    archive.push(row);
    if archive.len() > LINEAGE_ARCHIVE_CAP {
        let drop_n = archive.len() - LINEAGE_ARCHIVE_CAP;
        archive.drain(..drop_n);
    }
}

pub(crate) fn trim_finished_inner(
    inner: &mut FinishedInner,
    cap_n: i32,
    ttl_secs: i64,
    now: SystemTime,
) {
    let cap = cap_n as i64;
    let len = inner.finished.len() as i64;
    if len <= cap {
        return;
    }
    let mut latest: HashMap<&str, usize> = HashMap::new();
    for (i, row) in inner.finished.iter().enumerate() {
        if !row.conv_key.is_empty() && !row.conv_key.starts_with(CLS_CHAIN_CONV_PREFIX) {
            latest.insert(row.conv_key.as_str(), i);
        }
    }
    let ttl_ns = ttl_secs.saturating_mul(1_000_000_000);
    let mut protected: HashSet<usize> = HashSet::with_capacity(latest.len());
    for idx in latest.into_values() {
        if system_time_diff_ns(now, inner.finished[idx].start) < ttl_ns {
            protected.insert(idx);
        }
    }
    let window = len - cap;
    let mut i = 0usize;
    inner.finished.retain(|_| {
        let keep = !((i as i64) < window && !protected.contains(&i));
        i += 1;
        keep
    });
}

impl FinishedStore {
    pub fn new() -> Self {
        Self {
            cap: AtomicI32::new(15),
            default_cache_ttl_secs: AtomicI64::new(DEFAULT_CACHE_TTL_SECS),
            inner: Mutex::new(FinishedInner::default()),
        }
    }

    pub fn cap_value(&self) -> i32 {
        self.cap.load(Ordering::SeqCst)
    }

    pub fn ttl_secs(&self) -> i64 {
        self.default_cache_ttl_secs.load(Ordering::SeqCst)
    }

    pub fn set_default_cache_ttl_secs(&self, secs: i64) {
        self.default_cache_ttl_secs.store(secs, Ordering::SeqCst);
    }

    pub fn set_cap(&self, n: i32) {
        self.set_cap_with_ttl(n, self.ttl_secs());
    }

    pub fn set_cap_with_ttl(&self, n: i32, ttl_secs: i64) {
        self.cap.store(n, Ordering::SeqCst);
        self.trim_with_now(ttl_secs, SystemTime::now());
    }

    pub fn set_cap_only(&self, n: i32) {
        self.cap.store(n, Ordering::SeqCst);
    }

    pub fn trim_finished_locked(&self) {
        self.trim_with_now(self.ttl_secs(), SystemTime::now());
    }

    pub fn trim_with_now(&self, ttl_secs: i64, now: SystemTime) {
        let cap_n = self.cap.load(Ordering::SeqCst);
        let mut inner = self.inner.lock();
        trim_finished_inner(&mut inner, cap_n, ttl_secs, now);
    }

    pub fn add_finished(&self, f: &Flight) {
        let _ = self.add_finished_with_now(f, SystemTime::now(), self.ttl_secs());
    }

    pub fn add_finished_at(&self, f: &Flight, now: SystemTime, ttl_secs: i64) {
        let _ = self.add_finished_with_now(f, now, ttl_secs);
    }

    pub(crate) fn add_finished_with_now(
        &self,
        f: &Flight,
        now: SystemTime,
        ttl_secs: i64,
    ) -> (u64, usize, i32, bool, i64, i64) {
        let ce = f.compact_effort_value();
        let snap = f.snapshot();
        let mut model = model_display_from(&snap.orig_model, &snap.target_model, &snap.effort, &ce);
        if !snap.upstream_model.is_empty()
            && snap.upstream_model != snap.target_model
            && snap.upstream_model != snap.orig_model
        {
            model.push_str(" -> ");
            model.push_str(&snap.upstream_model);
        }
        let real_model =
            real_model_from(&snap.upstream_model, &snap.target_model, &snap.orig_model);
        let mut conv_key = conv_key_of(&snap.conv_id, &snap.conv_anchor);
        let mut obs_key = if snap.conv_id.starts_with(CLS_CHAIN_CONV_PREFIX) {
            String::new()
        } else {
            obs_key_of(&snap.conv_id, &snap.upstream_key)
        };
        let full_content = snap.full_content.clone();
        let full_content_bytes = full_content.as_deref().unwrap_or(&[]);
        let reply_sigs = if snap.conv_id.starts_with(crate::lineage::ANON_CONV_PREFIX) {
            let src: &[u8] = if !full_content_bytes.is_empty() {
                full_content_bytes
            } else {
                snap.content.as_slice()
            };
            crate::lineage::extract_reply_signatures(src)
        } else {
            Vec::new()
        };
        let forward_ns = f.forward_ns.load(Ordering::SeqCst);
        if snap.status == 499 && snap.stage < 3 && forward_ns == 0 {
            conv_key.clear();
            obs_key.clear();
        }
        let tok_in_val = snap.tok_in;
        let tok_out_val = snap.tok_out;
        let tok_in_seen = tok_in_val & 1 == 1;
        let tok_out_seen = tok_out_val & 1 == 1;
        let tools = tool_calls_tag_from(&snap.tool_names, &snap.tool_calls, &snap.tool_empty);
        let content_len = snap.content.len();
        let ff = FinishedFlight {
            id: f.id,
            model,
            upstream_model: snap.upstream_model.clone(),
            orig_model: snap.orig_model.clone(),
            target_model: snap.target_model.clone(),
            route_reason: snap.route_reason,
            status: snap.status,
            gave_up: snap.gave_up,
            no_stop: snap.no_stop,
            search_guard: snap.search_guard,
            attempts: snap.attempt,
            bytes: snap.bytes,
            stage: snap.stage,
            ended: now,
            total_ms: duration_ms_signed(now, f.start),
            content: snap.content,
            req_body: snap.req_body,
            full_content,
            req_truncated: snap.req_truncated,
            req_down: snap.req_down,
            req_down_truncated: snap.req_down_truncated,
            content_down: snap.content_down,
            full_content_down: snap.full_content_down,
            in_tokens: snap.in_tokens,
            cache_read: snap.cache_read,
            cache_creation: snap.cache_creation,
            out_tokens: snap.out_tokens,
            tok_in: if tok_in_seen { tok_in_val >> 1 } else { 0 },
            tok_in_seen,
            tok_out: if tok_out_seen { tok_out_val >> 1 } else { 0 },
            tok_out_seen,
            first_byte_ms: snap.first_byte_ms,
            tps: snap.tps,
            search_prompt: snap.search_prompt,
            search_marker: snap.search_marker,
            compaction: snap.compaction,
            title_refresh: snap.title_refresh,
            search_level: snap.search_level,
            think_from: snap.think_from,
            think_to: snap.think_to,
            token_cap_drop: snap.token_cap_drop,
            translated: snap.translated,
            count_tokens: snap.count_tokens,
            tools,
            search_stripped: snap.search_stripped,
            conv_key,
            real_model,
            start: f.start,
            obs_key,
            upstream_key: snap.upstream_key,
            think: snap.think,
            conv_id: snap.conv_id,
            msg_hashes: snap.msg_hashes,
            reply_sigs,
            msg_tail: snap.msg_tail,
            last_flight: snap.last_flight,
            forward_ns,
            cls_frozen_gap_ns: f.cls_frozen_gap_ns.load(Ordering::SeqCst),
        };

        let side_effects = (
            ff.id,
            content_len,
            ff.stage,
            ff.count_tokens,
            ff.out_tokens,
            ff.in_tokens,
        );
        let mut inner = self.inner.lock();
        if !ff.obs_key.is_empty() {
            for prev in inner.finished.iter().rev() {
                if prev.obs_key == ff.obs_key {
                    let iv_ns = system_time_diff_ns(f.start, prev.start);
                    let (kind, iv) = classify_cache_observation(
                        prev.cache_read,
                        ff.cache_read,
                        ff.in_tokens,
                        ff.cache_creation,
                        iv_ns,
                    );
                    if kind != 0 {
                        record_cache_obs_into(
                            &mut inner.cache_obs,
                            &ff.upstream_key,
                            CacheObsKind::from_i32(kind),
                            iv,
                            now,
                        );
                    }
                    break;
                }
            }
        }
        append_lineage_archive_into(
            &mut inner.archive,
            ArchivedLineage {
                id: ff.id,
                last_flight: ff.last_flight,
                real_model: ff.real_model.clone(),
                cache_read: ff.cache_read,
                cache_creation: ff.cache_creation,
                in_tokens: ff.in_tokens,
                out_tokens: ff.out_tokens,
                forward_ns: ff.forward_ns,
                conv_key: ff.conv_key.clone(),
            },
        );
        inner.finished.push(ff);
        let cap_n = self.cap.load(Ordering::SeqCst);
        trim_finished_inner(&mut inner, cap_n, ttl_secs, now);
        drop(inner);
        side_effects
    }

    pub fn refresh_archived_down(&self, f: &Flight) {
        let (content_down, full_content_down, search_guard) = f.with_inner(|i| {
            (
                i.content_down.clone(),
                i.full_content_down.clone(),
                i.search_guard,
            )
        });
        let mut inner = self.inner.lock();
        for row in &mut inner.finished {
            if row.id == f.id {
                row.content_down = content_down;
                row.full_content_down = full_content_down;
                row.search_guard = search_guard;
                return;
            }
        }
    }

    /// Stored order is oldest-first (same as Go `Finished`). Each row is a deep copy.
    pub fn snapshot(&self) -> Vec<FinishedFlight> {
        self.inner.lock().finished.clone()
    }

    /// Borrows the finished rows under the store lock without cloning their payloads. The closure
    /// must stay short and must not call back into this store (parking_lot mutex is not reentrant).
    pub fn with_rows<R>(&self, f: impl FnOnce(&[FinishedFlight]) -> R) -> R {
        let inner = self.inner.lock();
        f(&inner.finished)
    }

    /// Borrows the lineage archive under the store lock without cloning it.
    pub fn with_archive<R>(&self, f: impl FnOnce(&[ArchivedLineage]) -> R) -> R {
        let inner = self.inner.lock();
        f(&inner.archive)
    }

    /// Borrows finished rows and the lineage archive together under one lock without cloning
    /// payloads, so a status poll derives cache ages and output from the same snapshot.
    pub fn with_rows_and_archive<R>(
        &self,
        f: impl FnOnce(&[FinishedFlight], &[ArchivedLineage]) -> R,
    ) -> R {
        let inner = self.inner.lock();
        f(&inner.finished, &inner.archive)
    }

    pub fn len(&self) -> usize {
        self.inner.lock().finished.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.lock().finished.is_empty()
    }

    pub fn archive_snapshot(&self) -> Vec<ArchivedLineage> {
        self.inner.lock().archive.clone()
    }

    pub fn replace_all_for_test(&self, rows: Vec<FinishedFlight>, archive: Vec<ArchivedLineage>) {
        let mut inner = self.inner.lock();
        inner.finished = rows;
        inner.archive = archive;
    }

    pub fn replace_rows_for_test(&self, rows: Vec<FinishedFlight>) {
        self.inner.lock().finished = rows;
    }

    pub fn append_row_for_test(&self, row: FinishedFlight) {
        self.inner.lock().finished.push(row);
    }

    pub fn append_archive_row(&self, row: ArchivedLineage) {
        let mut inner = self.inner.lock();
        append_lineage_archive_into(&mut inner.archive, row);
    }

    pub fn clear_stats_data(&self) {
        let mut inner = self.inner.lock();
        inner.finished.clear();
        inner.archive.clear();
        inner.cache_obs.clear();
    }

    pub fn clear(&self) {
        self.clear_stats_data();
    }

    pub fn cache_obs_snapshot_entries(&self) -> BTreeMap<String, crate::cacheobs::CacheObsEntry> {
        self.inner.lock().cache_obs.clone()
    }

    pub fn replace_cache_obs_for_test(
        &self,
        map: BTreeMap<String, crate::cacheobs::CacheObsEntry>,
    ) {
        self.inner.lock().cache_obs = map;
    }

    pub fn clear_cache_obs(&self) {
        self.inner.lock().cache_obs.clear();
    }

    pub fn record_cache_obs(&self, key: &str, kind: CacheObsKind, interval_ns: i64) {
        self.record_cache_obs_at(key, kind, interval_ns, SystemTime::now());
    }

    pub fn record_cache_obs_at(
        &self,
        key: &str,
        kind: CacheObsKind,
        interval_ns: i64,
        now: SystemTime,
    ) {
        let mut inner = self.inner.lock();
        record_cache_obs_into(&mut inner.cache_obs, key, kind, interval_ns, now);
    }

    pub fn snapshot_cache_obs(&self, now: SystemTime) -> Vec<crate::cacheobs::CacheObsRow> {
        let inner = self.inner.lock();
        crate::cacheobs::snapshot_cache_obs_rows(&inner.cache_obs, now)
    }

    pub fn find_req_body(&self, id: u64) -> Option<(Vec<u8>, String)> {
        let inner = self.inner.lock();
        for row in inner.finished.iter().rev() {
            if row.id == id {
                return Some((
                    row.req_body.clone().unwrap_or_default(),
                    row.translated.clone(),
                ));
            }
        }
        None
    }

    pub(crate) fn lineage_candidates_snapshot(&self) -> Vec<LineageFinishedCandidate> {
        let inner = self.inner.lock();
        inner
            .finished
            .iter()
            .map(|r| LineageFinishedCandidate {
                id: r.id,
                conv_id: r.conv_id.clone(),
                msg_hashes: r.msg_hashes.clone(),
                msg_tail: r.msg_tail.clone(),
                reply_sigs: r.reply_sigs.clone(),
            })
            .collect()
    }
}

pub(crate) struct LineageFinishedCandidate {
    pub id: u64,
    pub conv_id: String,
    pub msg_hashes: Vec<u64>,
    pub msg_tail: Vec<u8>,
    pub reply_sigs: Vec<String>,
}

/// Go `FindReqBody` (`flight.go:417`): in-flight first (returns that flight's body and tag even
/// when its body is empty, never falling through to finished on a same-ID hit), else finished
/// newest-first; returns `(vec![], "")` when the flight ID is absent from both.
pub fn find_req_body(
    flights: &FlightRegistry,
    finished: &FinishedStore,
    id: u64,
) -> (Vec<u8>, String) {
    if let Some(f) = flights.get(id) {
        return f.with_inner(|i| (i.req_body.clone().unwrap_or_default(), i.translated.clone()));
    }
    finished
        .find_req_body(id)
        .unwrap_or_else(|| (Vec::new(), String::new()))
}

/// Go `MarkClientGone` (`flight.go:690`): `delivered` is a no-op; otherwise `status == 200`
/// (stream started but not delivered) OR (`status == 0` and `client_cancelled`) becomes `499`.
pub fn mark_client_gone(f: &Flight, client_cancelled: bool) {
    if f.delivered.load(Ordering::SeqCst) {
        return;
    }
    f.with_inner(|i| {
        if i.status == 200 || (i.status == 0 && client_cancelled) {
            i.status = 499;
        }
    });
}
