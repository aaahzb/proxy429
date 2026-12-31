//! Status, log, flight-content, recent-flights, lineage and finished-cap handlers
//! (`internal/logview/status.go`).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use p429_pipeline::{http_plain_error, ProxyRequest, ProxyResponse};
use p429_platform::is_local_remote;
use p429_recorder::{
    cache_hit_rate, compact_result, fmt_cache_age, fmt_first_byte, fmt_ms, fmt_tokens, fmt_tps,
    ArchivedLineage, FinishedFlight, Flight, FlightInner, STAGE_FORWARD,
};
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize};

use crate::gojson::{decode_n_body, go_json_encode, go_query_get, parse_u64_base10};
use crate::logview::{go_filepath_base, json_response, LogviewState};

fn is_false(b: &bool) -> bool {
    !*b
}

type SidePair = (Option<Vec<u8>>, Option<Vec<u8>>);

fn is_zero_i64(n: &i64) -> bool {
    *n == 0
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FlightInfo {
    #[serde(rename = "id", default)]
    pub id: u64,
    #[serde(rename = "model", default)]
    pub model: String,
    #[serde(rename = "phase", default)]
    pub phase: i64,
    #[serde(rename = "bytes", default)]
    pub bytes: i64,
    #[serde(rename = "status", default)]
    pub status: i64,
    #[serde(rename = "stage", default)]
    pub stage: i32,
    #[serde(rename = "attempt", default)]
    pub attempt: i32,
    #[serde(rename = "attemptMs", default)]
    pub attempt_ms: i64,
    #[serde(rename = "routeReason", default)]
    pub route_reason: i32,
    #[serde(rename = "translated", default)]
    pub translated: String,
    #[serde(rename = "countTokens", default, skip_serializing_if = "is_false")]
    pub count_tokens: bool,
    #[serde(
        rename = "searchPrompt",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub search_prompt: String,
    #[serde(rename = "searchMarker", default, skip_serializing_if = "is_false")]
    pub search_marker: bool,
    #[serde(rename = "compaction", default, skip_serializing_if = "is_false")]
    pub compaction: bool,
    #[serde(rename = "titleRefresh", default, skip_serializing_if = "is_false")]
    pub title_refresh: bool,
    #[serde(
        rename = "searchLevel",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub search_level: String,
    #[serde(
        rename = "thinkFrom",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub think_from: String,
    #[serde(rename = "thinkTo", default, skip_serializing_if = "String::is_empty")]
    pub think_to: String,
    #[serde(
        rename = "tokenCapDrop",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub token_cap_drop: String,
    #[serde(rename = "reqTrunc", default, skip_serializing_if = "is_false")]
    pub req_trunc: bool,
    #[serde(rename = "hasFull", default, skip_serializing_if = "is_false")]
    pub has_full: bool,
    #[serde(rename = "stageMs", default)]
    pub stage_ms: i64,
    #[serde(rename = "tools", default, skip_serializing_if = "String::is_empty")]
    pub tools: String,
    #[serde(rename = "stripped", default, skip_serializing_if = "is_zero_i64")]
    pub stripped: i64,
    #[serde(rename = "think", default, skip_serializing_if = "String::is_empty")]
    pub think: String,
    #[serde(rename = "reqDown", default, skip_serializing_if = "is_false")]
    pub req_down: bool,
    #[serde(rename = "respDown", default, skip_serializing_if = "is_false")]
    pub resp_down: bool,
    #[serde(rename = "reqDownTrunc", default, skip_serializing_if = "is_false")]
    pub req_down_trunc: bool,
    #[serde(rename = "hasFullDown", default, skip_serializing_if = "is_false")]
    pub has_full_down: bool,
    #[serde(rename = "last", default, skip_serializing_if = "is_zero_u64")]
    pub last: u64,
    #[serde(rename = "tokens", default)]
    pub tokens: String,
    #[serde(rename = "total", default)]
    pub total: String,
    #[serde(rename = "cacheAge", default, skip_serializing_if = "String::is_empty")]
    pub cache_age: String,
    #[serde(
        rename = "realModel",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub real_model: String,
    #[serde(
        rename = "origModel",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub orig_model: String,
    #[serde(
        rename = "targetModel",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub target_model: String,
    #[serde(
        rename = "upstreamModel",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub upstream_model: String,
    #[serde(rename = "cacheRead", default)]
    pub cache_read: i64,
    #[serde(rename = "cacheCreation", default)]
    pub cache_creation: i64,
    #[serde(rename = "inTokens", default)]
    pub in_tokens: i64,
    #[serde(rename = "outTokens", default)]
    pub out_tokens: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LogData {
    #[serde(rename = "lines", default)]
    pub lines: Option<Vec<String>>,
    #[serde(rename = "active", default)]
    pub active: i64,
    #[serde(rename = "waiting", default)]
    pub waiting: i64,
    #[serde(rename = "version", default)]
    pub version: String,
    #[serde(rename = "cacheRead", default)]
    pub cache_read: i64,
    #[serde(rename = "cacheCreation", default)]
    pub cache_creation: i64,
    #[serde(rename = "inputTokens", default)]
    pub input_tokens: i64,
    #[serde(rename = "outputTokens", default)]
    pub output_tokens: i64,
    #[serde(rename = "modelStats", default)]
    pub model_stats: Option<Vec<p429_recorder::ModelUsageEntry>>,
    #[serde(rename = "cacheObs", default)]
    pub cache_obs: Option<Vec<p429_recorder::CacheObsRow>>,
    #[serde(rename = "bytesUp", default)]
    pub bytes_up: i64,
    #[serde(rename = "bytesDown", default)]
    pub bytes_down: i64,
    #[serde(rename = "heatBase", default)]
    pub heat_base: i64,
    #[serde(rename = "heat", default)]
    pub heat: Vec<[i64; 5]>,
    #[serde(rename = "retries", default)]
    pub retries: i64,
    #[serde(rename = "classifiers", default)]
    pub classifiers: i64,
    #[serde(rename = "avgFirstByte", default)]
    pub avg_first_byte: f64,
    #[serde(rename = "tps", default)]
    pub tps: f64,
    #[serde(rename = "flights", default)]
    pub flights: Vec<FlightInfo>,
    #[serde(rename = "currentCfg", default)]
    pub current_cfg: String,
    #[serde(rename = "finishedCap", default)]
    pub finished_cap: i32,
    #[serde(rename = "fullStore", default)]
    pub full_store: bool,
    #[serde(rename = "hijackRisk", default, skip_serializing_if = "is_false")]
    pub hijack_risk: bool,
    #[serde(
        rename = "hijackDetail",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub hijack_detail: String,
    #[serde(
        rename = "configError",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub config_error: String,
    #[serde(rename = "classifierNoThink", default)]
    pub classifier_no_think: i64,
    #[serde(rename = "classifiersCC", default)]
    pub classifiers_cc: i64,
    #[serde(rename = "classifiersCodex", default)]
    pub classifiers_codex: i64,
    #[serde(rename = "classifiersGrok", default)]
    pub classifiers_grok: i64,
    #[serde(rename = "classifierRewritesCC", default)]
    pub classifier_rewrites_cc: i64,
    #[serde(rename = "classifierRewritesCodex", default)]
    pub classifier_rewrites_codex: i64,
    #[serde(rename = "classifierRewritesGrok", default)]
    pub classifier_rewrites_grok: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineageUsageRow {
    pub id: u64,
    pub last: u64,
    pub model: String,
    pub cache_read: i64,
    pub cache_creation: i64,
    pub in_tokens: i64,
    pub out_tokens: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheAgeChild {
    pub start: SystemTime,
    pub finalized: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageModelTotal {
    #[serde(rename = "model")]
    pub model: String,
    #[serde(rename = "cacheRead")]
    pub cache_read: i64,
    #[serde(rename = "cacheCreation")]
    pub cache_creation: i64,
    #[serde(rename = "input")]
    pub input: i64,
    #[serde(rename = "output")]
    pub output: i64,
}

/// Outer Go `map[string]any` (`id`, `ids`, `count`, `partial`, `missing`, `models`): serialized
/// with sorted map keys while `models` items keep `lineageModelTotal` struct field order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineageResponse {
    pub id: u64,
    pub ids: Vec<u64>,
    pub count: usize,
    pub partial: bool,
    pub missing: u64,
    pub models: Vec<LineageModelTotal>,
}

impl Serialize for LineageResponse {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut m = serializer.serialize_map(Some(6))?;
        m.serialize_entry("count", &self.count)?;
        m.serialize_entry("id", &self.id)?;
        m.serialize_entry("ids", &self.ids)?;
        m.serialize_entry("missing", &self.missing)?;
        m.serialize_entry("models", &self.models)?;
        m.serialize_entry("partial", &self.partial)?;
        m.end()
    }
}

pub fn system_time_diff_ns(later: SystemTime, earlier: SystemTime) -> i64 {
    match later.duration_since(earlier) {
        Ok(d) => d.as_nanos().min(i64::MAX as u128) as i64,
        Err(e) => -((e.duration().as_nanos().min(i64::MAX as u128)) as i64),
    }
}

fn time_is_zero(t: SystemTime) -> bool {
    t == UNIX_EPOCH
}

fn format_hms_local(t: SystemTime) -> String {
    if time_is_zero(t) {
        return "00:00:00".to_string();
    }
    let dt: chrono::DateTime<chrono::Local> = t.into();
    dt.format("%H:%M:%S").to_string()
}

pub fn now_unix_secs() -> i64 {
    system_time_diff_ns(SystemTime::now(), UNIX_EPOCH) / 1_000_000_000
}

pub fn pick_flight_side(side: &str, up: &[u8], down: &[u8]) -> (Vec<u8>, String) {
    if side == "down" {
        if !down.is_empty() {
            return (down.to_vec(), "down".to_string());
        }
        return (up.to_vec(), "up".to_string());
    }
    if !up.is_empty() {
        return (up.to_vec(), "up".to_string());
    }
    (down.to_vec(), "down".to_string())
}

/// Preserves Go nil vs empty slice (`Option` = Go slice nil-ness) for `body == nil` checks.
pub fn pick_flight_side_opt(
    side: &str,
    up: Option<Vec<u8>>,
    down: Option<Vec<u8>>,
) -> (Option<Vec<u8>>, String) {
    if side == "down" {
        if down.as_ref().map(|d| !d.is_empty()).unwrap_or(false) {
            return (down, "down".to_string());
        }
        return (up, "up".to_string());
    }
    if up.as_ref().map(|u| !u.is_empty()).unwrap_or(false) {
        return (up, "up".to_string());
    }
    (down, "down".to_string())
}

pub fn is_cache_side_flight(f: &Flight) -> bool {
    let (ct, sm) = f.with_inner(|i: &mut FlightInner| (i.count_tokens, i.search_marker));
    f.title_refresh.load(Ordering::SeqCst) || f.compaction.load(Ordering::SeqCst) || ct || sm
}

pub fn is_cache_side_row(ff: &FinishedFlight) -> bool {
    ff.title_refresh || ff.compaction || ff.count_tokens || ff.search_marker
}

fn cache_age_tracked_row(ff: &FinishedFlight) -> bool {
    ff.stage >= STAGE_FORWARD && !time_is_zero(ff.start) && !is_cache_side_row(ff)
}

struct ClsRefreshRow {
    id: u64,
    t_ns: i64,
    archived: bool,
    frozen: i64,
}

fn ns_from_system_time(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos().min(i64::MAX as u128) as i64,
        Err(e) => -(e.duration().as_nanos().min(i64::MAX as u128) as i64),
    }
}

fn cls_finished_t_ns(ff: &FinishedFlight) -> Option<i64> {
    if ff.forward_ns > 0 {
        Some(ff.forward_ns)
    } else if ff.stage >= STAGE_FORWARD && !time_is_zero(ff.start) {
        Some(ns_from_system_time(ff.start))
    } else {
        None
    }
}

fn compute_cls_chain_cache_ages(
    active: &[std::sync::Arc<Flight>],
    finished: &[FinishedFlight],
    archive: &[ArchivedLineage],
    now: SystemTime,
) -> HashMap<u64, (String, bool)> {
    let now_ns = ns_from_system_time(now);
    let mut groups: HashMap<String, Vec<ClsRefreshRow>> = HashMap::new();
    let mut seen: HashSet<u64> = HashSet::new();
    for ff in finished {
        if !ff
            .conv_key
            .starts_with(p429_recorder::CLS_CHAIN_CONV_PREFIX)
            || is_cache_side_row(ff)
        {
            continue;
        }
        let Some(t_ns) = cls_finished_t_ns(ff) else {
            continue;
        };
        seen.insert(ff.id);
        groups
            .entry(ff.conv_key.clone())
            .or_default()
            .push(ClsRefreshRow {
                id: ff.id,
                t_ns,
                archived: true,
                frozen: ff.cls_frozen_gap_ns,
            });
    }
    for a in archive {
        if seen.contains(&a.id)
            || !a.conv_key.starts_with(p429_recorder::CLS_CHAIN_CONV_PREFIX)
            || a.forward_ns <= 0
        {
            continue;
        }
        seen.insert(a.id);
        groups
            .entry(a.conv_key.clone())
            .or_default()
            .push(ClsRefreshRow {
                id: a.id,
                t_ns: a.forward_ns,
                archived: true,
                frozen: p429_recorder::CLS_CACHE_AGE_UNFROZEN,
            });
    }
    for f in active {
        if seen.contains(&f.id) || is_cache_side_flight(f) || time_is_zero(f.start) {
            continue;
        }
        let ck = f.conv_key();
        if !ck.starts_with(p429_recorder::CLS_CHAIN_CONV_PREFIX) {
            continue;
        }
        let fwd = f.forward_ns.load(Ordering::SeqCst);
        let t_ns = if fwd > 0 {
            fwd
        } else if f.stage.load(Ordering::SeqCst) == STAGE_FORWARD {
            ns_from_system_time(f.start)
        } else {
            continue;
        };
        seen.insert(f.id);
        groups.entry(ck).or_default().push(ClsRefreshRow {
            id: f.id,
            t_ns,
            archived: false,
            frozen: f.cls_frozen_gap_ns.load(Ordering::SeqCst),
        });
    }

    let mut out: HashMap<u64, (String, bool)> = HashMap::new();
    for (_ck, mut r) in groups {
        r.sort_by_key(|x| (x.t_ns, x.id));
        let n = r.len();
        for i in 0..n {
            if r[i].frozen >= 0 {
                out.insert(r[i].id, (format!("[{}]", fmt_cache_age(r[i].frozen)), true));
            } else if i + 1 < n {
                let gap = (r[i + 1].t_ns - r[i].t_ns).max(0);
                out.insert(
                    r[i].id,
                    (format!("[{}]", fmt_cache_age(gap)), r[i + 1].archived),
                );
            } else if r[i].archived {
                let age = (now_ns - r[i].t_ns).max(0);
                out.insert(r[i].id, (fmt_cache_age(age), false));
            } else if i > 0 {
                let gap = (r[i].t_ns - r[i - 1].t_ns).max(0);
                out.insert(r[i].id, (format!("[{}]", fmt_cache_age(gap)), false));
            } else {
                let age = (now_ns - r[i].t_ns).max(0);
                out.insert(r[i].id, (fmt_cache_age(age), false));
            }
        }
    }
    out
}

pub async fn handle_log_data(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let deps = state.deps();
    let cur_cfg_path = state.config.current_config_path();
    let mut d = LogData {
        lines: None,
        version: deps.version,
        current_cfg: go_filepath_base(&cur_cfg_path),
        finished_cap: state.recorder.finished.cap_value(),
        full_store: state.recorder.full_store.load(Ordering::SeqCst),
        heat_base: 0,
        ..LogData::default()
    };
    let lines = state.recorder.logs.window(0, p429_recorder::MAX_LOG_BUF);
    if !lines.is_empty() {
        d.lines = Some(lines);
    }
    if state.platform.proxy_hijack_risk() && !state.platform.proxy_hijack_dismissed() {
        d.hijack_risk = true;
        d.hijack_detail = state.platform.proxy_hijack_detail();
    }
    d.config_error = state.config.config_load_error();
    let s = state.recorder.stats.snapshot();
    d.active = s.active;
    d.waiting = s.waiting;
    d.cache_read = s.cache_read;
    d.cache_creation = s.cache_creation;
    d.input_tokens = s.input_tokens;
    d.output_tokens = s.output_tokens;
    let ms = state.recorder.stats.snapshot_model_stats();
    if !ms.is_empty() {
        d.model_stats = Some(ms);
    }
    let co = state.recorder.snapshot_cache_obs();
    if !co.is_empty() {
        d.cache_obs = Some(co);
    }
    let (heat_base, heat) = state.recorder.heat.snapshot(now_unix_secs());
    d.heat_base = heat_base;
    d.heat = heat;
    d.bytes_up = s.bytes_up;
    d.bytes_down = s.bytes_down;
    d.retries = s.status_retries;
    d.classifiers = s.classifier_hits;
    d.classifier_no_think = s.classifier_rewrites;
    d.classifiers_cc = s.classifier_hits_cc;
    d.classifiers_codex = s.classifier_hits_codex;
    d.classifiers_grok = s.classifier_hits_grok;
    d.classifier_rewrites_cc = s.classifier_rewrites_cc;
    d.classifier_rewrites_codex = s.classifier_rewrites_codex;
    d.classifier_rewrites_grok = s.classifier_rewrites_grok;
    let (avg_fb, tps) = state.recorder.stats.recent_latency();
    d.avg_first_byte = avg_fb;
    d.tps = tps;

    let now = SystemTime::now();
    state.recorder.sync_cls_cache_freeze();
    let flights = state.recorder.flights.snapshot();
    let mut active_by_id: HashMap<u64, &Flight> = HashMap::with_capacity(flights.len());
    for f in &flights {
        active_by_id.insert(f.id, f.as_ref());
    }
    let (cls_ages, finished_by_id): (
        HashMap<u64, (String, bool)>,
        HashMap<u64, (String, SystemTime)>,
    ) = state
        .recorder
        .finished
        .with_rows_and_archive(|rows, archive| {
            let ages = compute_cls_chain_cache_ages(&flights, rows, archive, now);
            let by_id = rows
                .iter()
                .map(|ff| (ff.id, (ff.conv_key.clone(), ff.start)))
                .collect();
            (ages, by_id)
        });
    for f in &flights {
        let ls = f.light_snapshot();
        let model = ls.model.clone();
        let total_ms = if !time_is_zero(f.start) {
            system_time_diff_ns(now, f.start) / 1_000_000
        } else {
            0
        };
        let stage = f.stage.load(Ordering::SeqCst);
        let (live_in, live_in_seen, live_out, live_out_seen) = f.live_tokens();
        let (live_cr, live_cc) = f.live_cache_split();
        let mut live_miss_in = 0i64;
        if live_in_seen && live_in >= live_cr + live_cc {
            live_miss_in = live_in - live_cr - live_cc;
        }
        let live_out_tokens = if live_out_seen { live_out } else { 0 };
        let mut live_real_model = ls.target_model.clone();
        if live_real_model.is_empty() {
            live_real_model = ls.orig_model.clone();
        }
        let mut cache_age = String::new();
        let cache_side = f.title_refresh.load(Ordering::SeqCst)
            || f.compaction.load(Ordering::SeqCst)
            || ls.count_tokens
            || ls.search_marker;
        if let Some((age, _)) = cls_ages.get(&f.id) {
            cache_age = age.clone();
        } else if !cache_side && !time_is_zero(f.start) {
            let mut frozen_start: Option<SystemTime> = None;
            if stage == STAGE_FORWARD && ls.last_flight != 0 {
                let k = &ls.conv_key;
                if !k.is_empty() {
                    if let Some(p) = active_by_id.get(&ls.last_flight) {
                        let pk = p.conv_key();
                        if !pk.is_empty() && &pk == k && !time_is_zero(p.start) && p.start < f.start
                        {
                            frozen_start = Some(p.start);
                        }
                    } else if let Some((pk, pstart)) = finished_by_id.get(&ls.last_flight) {
                        if !pk.is_empty() && pk == k && !time_is_zero(*pstart) && *pstart < f.start
                        {
                            frozen_start = Some(*pstart);
                        }
                    }
                }
            }
            cache_age = match frozen_start {
                Some(ps) => {
                    format!(
                        "[{}]",
                        fmt_cache_age(system_time_diff_ns(f.start, ps).max(0))
                    )
                }
                None => fmt_cache_age(system_time_diff_ns(now, f.start).max(0)),
            };
        }
        d.flights.push(FlightInfo {
            id: f.id,
            model,
            phase: f.phase.load(Ordering::SeqCst) as i64,
            bytes: f.bytes.load(Ordering::SeqCst),
            status: ls.status as i64,
            stage,
            attempt: f.attempt.load(Ordering::SeqCst),
            attempt_ms: f.attempt_ms(),
            route_reason: f.route_reason.load(Ordering::SeqCst),
            translated: ls.translated,
            count_tokens: ls.count_tokens,
            search_prompt: ls.search_prompt,
            search_marker: ls.search_marker,
            compaction: f.compaction.load(Ordering::SeqCst),
            title_refresh: f.title_refresh.load(Ordering::SeqCst),
            search_level: ls.search_level,
            think_from: ls.think_from,
            think_to: ls.think_to,
            token_cap_drop: ls.token_cap_drop,
            req_trunc: ls.req_trunc,
            has_full: ls.has_full,
            stage_ms: f.stage_ms(),
            tools: ls.tools,
            stripped: f.search_stripped.load(Ordering::SeqCst) as i64,
            think: ls.think,
            req_down: ls.req_down,
            resp_down: ls.resp_down,
            req_down_trunc: ls.req_down_trunc,
            has_full_down: ls.has_full_down,
            last: ls.last_flight,
            tokens: fmt_tokens(live_in, live_in_seen, live_out, live_out_seen),
            total: fmt_ms(total_ms),
            cache_age,
            real_model: live_real_model,
            cache_read: live_cr,
            cache_creation: live_cc,
            in_tokens: live_miss_in,
            out_tokens: live_out_tokens,
            orig_model: ls.orig_model,
            target_model: ls.target_model,
            upstream_model: ls.upstream_model,
        });
    }
    // d.flights stays Vec (empty serializes as `[]`, matching status.go:231-233).
    json_response(go_json_encode(&d), true)
}

pub async fn handle_reset_stats(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    (state.deps().clear_stats)();
    state.recorder.log_line("[stats] cleared");
    json_response(go_json_encode(&serde_json::json!({"ok": true})), false)
}

pub async fn handle_clear_logs(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    state.recorder.logs.clear();
    json_response(go_json_encode(&serde_json::json!({"ok": true})), false)
}

fn text_side_response(bytes: Vec<u8>, served: &str) -> ProxyResponse {
    let mut r = ProxyResponse::from_parts(200, http::HeaderMap::new(), bytes);
    r.headers.insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r.headers.insert(
        http::header::CACHE_CONTROL,
        http::HeaderValue::from_static("no-store"),
    );
    if let Ok(v) = http::HeaderValue::from_str(served) {
        r.headers
            .insert(http::header::HeaderName::from_static("x-proxy429-side"), v);
    }
    r
}

pub async fn handle_flight(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let q = req.raw_query();
    let Some(id) = parse_u64_base10(&go_query_get(q, "id")) else {
        return http_plain_error(400, "invalid id");
    };
    let side = go_query_get(q, "side");
    if go_query_get(q, "full") == "1" {
        if !state.recorder.full_store.load(Ordering::SeqCst) {
            return http_plain_error(403, "full store is off");
        }
        let (up, down) = if let Some(f) = state.recorder.flights.get(id) {
            (
                f.snapshot_full_content_opt(),
                f.snapshot_full_content_down_opt(),
            )
        } else {
            state.recorder.finished.with_rows(|rows| {
                let mut found: (Option<Vec<u8>>, Option<Vec<u8>>) = (None, None);
                for ff in rows {
                    if ff.id == id {
                        found = (ff.full_content.clone(), ff.full_content_down.clone());
                        break;
                    }
                }
                found
            })
        };
        let (full, served) = pick_flight_side_opt(&side, up, down);
        let Some(bytes) = full else {
            return http_plain_error(404, "no full output recorded for this stream");
        };
        if bytes.is_empty() {
            return http_plain_error(404, "no full output recorded for this stream");
        }
        return text_side_response(bytes, &served);
    }

    if let Some(f) = state.recorder.flights.get(id) {
        let up = Some(f.snapshot_content());
        let down = f.snapshot_content_down_opt();
        let (content, served) = pick_flight_side_opt(&side, up, down);
        return text_side_response(content.unwrap_or_default(), &served);
    }
    let found_row: Option<SidePair> = state.recorder.finished.with_rows(|rows| {
        let mut found_row: Option<SidePair> = None;
        for ff in rows {
            if ff.id == id {
                let up = if ff.content.is_empty() {
                    None
                } else {
                    Some(ff.content.clone())
                };
                let down = if ff.content_down.is_empty() {
                    None
                } else {
                    Some(ff.content_down.clone())
                };
                found_row = Some((up, down));
                break;
            }
        }
        found_row
    });
    match found_row {
        Some((up, down)) if !(up.is_none() && down.is_none()) => {
            let (content, served) = pick_flight_side_opt(&side, up, down);
            text_side_response(content.unwrap_or_default(), &served)
        }
        _ => http_plain_error(404, "stream already finished or does not exist"),
    }
}

pub async fn handle_flight_req(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let q = req.raw_query();
    let Some(id) = parse_u64_base10(&go_query_get(q, "id")) else {
        return http_plain_error(400, "invalid id");
    };
    let (up, down) = if let Some(f) = state.recorder.flights.get(id) {
        (f.snapshot_req_body_opt(), f.snapshot_req_down_opt())
    } else {
        state.recorder.finished.with_rows(|rows| {
            let mut found: (Option<Vec<u8>>, Option<Vec<u8>>) = (None, None);
            for ff in rows {
                if ff.id == id {
                    found = (ff.req_body.clone(), ff.req_down.clone());
                    break;
                }
            }
            found
        })
    };
    let side = go_query_get(q, "side");
    let (body, served) = pick_flight_side_opt(&side, up, down);
    match body {
        Some(bytes) => text_side_response(bytes, &served),
        None => http_plain_error(404, "stream does not exist or no request body recorded"),
    }
}

pub async fn handle_recent_flights(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let active = state.recorder.flights.snapshot();
    state.recorder.sync_cls_cache_freeze();
    let now = SystemTime::now();

    let mut active_cands: Vec<(u64, String, SystemTime)> = Vec::new();
    for f in &active {
        if f.stage.load(Ordering::SeqCst) != STAGE_FORWARD
            || is_cache_side_flight(f)
            || time_is_zero(f.start)
        {
            continue;
        }
        let ck = f.conv_key();
        if ck.starts_with(p429_recorder::CLS_CHAIN_CONV_PREFIX) {
            continue;
        }
        let last_flight = f.last_flight();
        if last_flight != 0 && !ck.is_empty() {
            active_cands.push((last_flight, ck, f.start));
        }
    }

    let out: Vec<serde_json::Value> =
        state
            .recorder
            .finished
            .with_rows_and_archive(|finished, archive| {
                let cls_ages = compute_cls_chain_cache_ages(&active, finished, archive, now);
                let mut by_id: HashMap<u64, usize> = HashMap::with_capacity(finished.len());
                for (i, ff) in finished.iter().enumerate() {
                    if !ff.conv_key.is_empty() && cache_age_tracked_row(ff) {
                        by_id.insert(ff.id, i);
                    }
                }
                let mut successor: HashMap<u64, CacheAgeChild> = HashMap::new();
                let consider = |successor: &mut HashMap<u64, CacheAgeChild>,
                                parent_idx: usize,
                                child_start: SystemTime,
                                finalized: bool| {
                    let p = &finished[parent_idx];
                    if !cache_age_tracked_row(p)
                        || time_is_zero(child_start)
                        || child_start <= p.start
                    {
                        return;
                    }
                    match successor.get(&p.id) {
                        Some(cur) if child_start >= cur.start => {}
                        _ => {
                            successor.insert(
                                p.id,
                                CacheAgeChild {
                                    start: child_start,
                                    finalized,
                                },
                            );
                        }
                    }
                };

                for c in finished {
                    if c.conv_key.starts_with(p429_recorder::CLS_CHAIN_CONV_PREFIX) {
                        continue;
                    }
                    if c.last_flight == 0 || c.conv_key.is_empty() || !cache_age_tracked_row(c) {
                        continue;
                    }
                    if let Some(&p_idx) = by_id.get(&c.last_flight) {
                        if finished[p_idx].conv_key == c.conv_key {
                            consider(&mut successor, p_idx, c.start, true);
                        }
                    }
                }
                for (last_flight, ck, start) in &active_cands {
                    if let Some(&p_idx) = by_id.get(last_flight) {
                        if finished[p_idx].conv_key == *ck {
                            consider(&mut successor, p_idx, *start, false);
                        }
                    }
                }

                let mut out: Vec<serde_json::Value> = Vec::with_capacity(finished.len());
                for i in (0..finished.len()).rev() {
                    let ff = &finished[i];
                    let mut cache_age = "-".to_string();
                    let mut cache_age_final = false;
                    if ff
                        .conv_key
                        .starts_with(p429_recorder::CLS_CHAIN_CONV_PREFIX)
                    {
                        if let Some((age, fin_flag)) = cls_ages.get(&ff.id) {
                            cache_age = age.clone();
                            cache_age_final = *fin_flag;
                        }
                    } else if cache_age_tracked_row(ff) {
                        if let Some(succ) = successor.get(&ff.id) {
                            cache_age = format!(
                                "[{}]",
                                fmt_cache_age(system_time_diff_ns(succ.start, ff.start).max(0))
                            );
                            cache_age_final = succ.finalized;
                        } else {
                            cache_age = fmt_cache_age(system_time_diff_ns(now, ff.start).max(0));
                        }
                    }
                    let (mut compact_pct, mut compact_save) = (String::new(), String::new());
                    if ff.compaction {
                        let (pct, save) = compact_result(
                            ff.in_tokens,
                            ff.cache_read,
                            ff.cache_creation,
                            ff.out_tokens,
                        );
                        compact_pct = pct;
                        compact_save = save;
                    }
                    let mut m = serde_json::Map::with_capacity(47);
                    m.insert("id".into(), serde_json::to_value(ff.id).unwrap());
                    m.insert("model".into(), serde_json::to_value(&ff.model).unwrap());
                    if !ff.orig_model.is_empty() {
                        m.insert(
                            "origModel".into(),
                            serde_json::to_value(&ff.orig_model).unwrap(),
                        );
                    }
                    if !ff.target_model.is_empty() {
                        m.insert(
                            "targetModel".into(),
                            serde_json::to_value(&ff.target_model).unwrap(),
                        );
                    }
                    if !ff.upstream_model.is_empty() {
                        m.insert(
                            "upstreamModel".into(),
                            serde_json::to_value(&ff.upstream_model).unwrap(),
                        );
                    }
                    m.insert(
                        "routeReason".into(),
                        serde_json::to_value(ff.route_reason).unwrap(),
                    );
                    m.insert(
                        "translated".into(),
                        serde_json::to_value(&ff.translated).unwrap(),
                    );
                    m.insert(
                        "countTokens".into(),
                        serde_json::to_value(ff.count_tokens).unwrap(),
                    );
                    m.insert("think".into(), serde_json::to_value(&ff.think).unwrap());
                    m.insert("last".into(), serde_json::to_value(ff.last_flight).unwrap());
                    m.insert("status".into(), serde_json::to_value(ff.status).unwrap());
                    m.insert("gaveUp".into(), serde_json::to_value(ff.gave_up).unwrap());
                    m.insert("noStop".into(), serde_json::to_value(ff.no_stop).unwrap());
                    m.insert(
                        "searchGuard".into(),
                        serde_json::to_value(ff.search_guard).unwrap(),
                    );
                    m.insert(
                        "attempts".into(),
                        serde_json::to_value(ff.attempts).unwrap(),
                    );
                    m.insert("bytes".into(), serde_json::to_value(ff.bytes).unwrap());
                    m.insert(
                        "tokens".into(),
                        serde_json::to_value(fmt_tokens(
                            ff.tok_in,
                            ff.tok_in_seen,
                            ff.tok_out,
                            ff.tok_out_seen,
                        ))
                        .unwrap(),
                    );
                    m.insert(
                        "total".into(),
                        serde_json::to_value(fmt_ms(ff.total_ms)).unwrap(),
                    );
                    m.insert("stage".into(), serde_json::to_value(ff.stage).unwrap());
                    m.insert(
                        "ended".into(),
                        serde_json::to_value(format_hms_local(ff.ended)).unwrap(),
                    );
                    m.insert(
                        "hitRate".into(),
                        serde_json::to_value(cache_hit_rate(
                            ff.cache_read,
                            ff.in_tokens,
                            ff.cache_creation,
                        ))
                        .unwrap(),
                    );
                    m.insert("cacheAge".into(), serde_json::to_value(&cache_age).unwrap());
                    m.insert(
                        "cacheAgeFinal".into(),
                        serde_json::to_value(cache_age_final).unwrap(),
                    );
                    m.insert(
                        "cacheRead".into(),
                        serde_json::to_value(ff.cache_read).unwrap(),
                    );
                    m.insert(
                        "cacheCreation".into(),
                        serde_json::to_value(ff.cache_creation).unwrap(),
                    );
                    m.insert(
                        "inTokens".into(),
                        serde_json::to_value(ff.in_tokens).unwrap(),
                    );
                    m.insert(
                        "outTokens".into(),
                        serde_json::to_value(ff.out_tokens).unwrap(),
                    );
                    m.insert(
                        "realModel".into(),
                        serde_json::to_value(&ff.real_model).unwrap(),
                    );
                    m.insert(
                        "firstByte".into(),
                        serde_json::to_value(fmt_first_byte(ff.first_byte_ms)).unwrap(),
                    );
                    m.insert("tps".into(), serde_json::to_value(fmt_tps(ff.tps)).unwrap());
                    m.insert(
                        "searchPrompt".into(),
                        serde_json::to_value(&ff.search_prompt).unwrap(),
                    );
                    m.insert(
                        "searchMarker".into(),
                        serde_json::to_value(ff.search_marker).unwrap(),
                    );
                    m.insert(
                        "compaction".into(),
                        serde_json::to_value(ff.compaction).unwrap(),
                    );
                    m.insert(
                        "titleRefresh".into(),
                        serde_json::to_value(ff.title_refresh).unwrap(),
                    );
                    m.insert(
                        "compactSave".into(),
                        serde_json::to_value(&compact_save).unwrap(),
                    );
                    m.insert(
                        "compactSavePct".into(),
                        serde_json::to_value(&compact_pct).unwrap(),
                    );
                    m.insert(
                        "searchLevel".into(),
                        serde_json::to_value(&ff.search_level).unwrap(),
                    );
                    m.insert(
                        "thinkFrom".into(),
                        serde_json::to_value(&ff.think_from).unwrap(),
                    );
                    m.insert(
                        "thinkTo".into(),
                        serde_json::to_value(&ff.think_to).unwrap(),
                    );
                    m.insert(
                        "tokenCapDrop".into(),
                        serde_json::to_value(&ff.token_cap_drop).unwrap(),
                    );
                    m.insert("tools".into(), serde_json::to_value(&ff.tools).unwrap());
                    m.insert(
                        "stripped".into(),
                        serde_json::to_value(ff.search_stripped).unwrap(),
                    );
                    m.insert(
                        "reqTrunc".into(),
                        serde_json::to_value(ff.req_truncated).unwrap(),
                    );
                    m.insert(
                        "hasFull".into(),
                        serde_json::to_value(ff.full_content.is_some()).unwrap(),
                    );
                    m.insert(
                        "reqDown".into(),
                        serde_json::to_value(ff.req_down.is_some()).unwrap(),
                    );
                    m.insert(
                        "respDown".into(),
                        serde_json::to_value(!ff.content_down.is_empty()).unwrap(),
                    );
                    m.insert(
                        "reqDownTrunc".into(),
                        serde_json::to_value(ff.req_down_truncated).unwrap(),
                    );
                    m.insert(
                        "hasFullDown".into(),
                        serde_json::to_value(ff.full_content_down.is_some()).unwrap(),
                    );
                    out.push(serde_json::Value::Object(m));
                }
                out
            });
    let mut root = serde_json::Map::new();
    root.insert("list".to_string(), serde_json::Value::Array(out));
    json_response(go_json_encode(&serde_json::Value::Object(root)), true)
}

pub async fn handle_lineage(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let id = match parse_u64_base10(&go_query_get(req.raw_query(), "id")) {
        Some(v) if v != 0 => v,
        _ => return http_plain_error(400, "bad id"),
    };
    let mut rows: HashMap<u64, LineageUsageRow> = HashMap::new();
    for f in state.recorder.flights.snapshot() {
        let ls = f.light_snapshot();
        let (total_in, in_seen, mut out, out_seen) = f.live_tokens();
        let (cr, cc) = f.live_cache_split();
        let mut miss = 0i64;
        if in_seen && total_in >= cr + cc {
            miss = total_in - cr - cc;
        }
        if !out_seen {
            out = 0;
        }
        let mut model = ls.target_model;
        if model.is_empty() {
            model = ls.orig_model;
        }
        rows.insert(
            f.id,
            LineageUsageRow {
                id: f.id,
                last: ls.last_flight,
                model,
                cache_read: cr,
                cache_creation: cc,
                in_tokens: miss,
                out_tokens: out,
            },
        );
    }
    state.recorder.finished.with_rows(|finished| {
        for ff in finished {
            if rows.contains_key(&ff.id) {
                continue;
            }
            rows.insert(
                ff.id,
                LineageUsageRow {
                    id: ff.id,
                    last: ff.last_flight,
                    model: ff.real_model.clone(),
                    cache_read: ff.cache_read,
                    cache_creation: ff.cache_creation,
                    in_tokens: ff.in_tokens,
                    out_tokens: ff.out_tokens,
                },
            );
        }
    });
    state.recorder.finished.with_archive(|archive| {
        for a in archive {
            if rows.contains_key(&a.id) {
                continue;
            }
            rows.insert(
                a.id,
                LineageUsageRow {
                    id: a.id,
                    last: a.last_flight,
                    model: a.real_model.clone(),
                    cache_read: a.cache_read,
                    cache_creation: a.cache_creation,
                    in_tokens: a.in_tokens,
                    out_tokens: a.out_tokens,
                },
            );
        }
    });

    let mut chain: Vec<u64> = Vec::new();
    let mut missing: u64 = 0;
    let mut seen: HashSet<u64> = HashSet::new();
    let mut cur = id;
    while cur != 0 {
        if seen.contains(&cur) {
            break;
        }
        let Some(row) = rows.get(&cur) else {
            missing = cur;
            break;
        };
        seen.insert(cur);
        chain.push(cur);
        cur = row.last;
    }
    chain.reverse();

    let mut by_model: HashMap<String, usize> = HashMap::new();
    let mut models: Vec<LineageModelTotal> = Vec::new();
    for cid in &chain {
        let row = &rows[cid];
        let model = if row.model.is_empty() {
            "-"
        } else {
            &row.model
        };
        let idx = match by_model.get(model) {
            Some(&idx) => idx,
            None => {
                let idx = models.len();
                models.push(LineageModelTotal {
                    model: model.to_string(),
                    ..LineageModelTotal::default()
                });
                by_model.insert(model.to_string(), idx);
                idx
            }
        };
        let m = &mut models[idx];
        m.cache_read = m.cache_read.wrapping_add(row.cache_read);
        m.cache_creation = m.cache_creation.wrapping_add(row.cache_creation);
        m.input = m.input.wrapping_add(row.in_tokens);
        m.output = m.output.wrapping_add(row.out_tokens);
    }

    let resp = LineageResponse {
        id,
        ids: chain.clone(),
        count: chain.len(),
        partial: missing != 0,
        missing,
        models,
    };
    json_response(go_json_encode(&resp), true)
}

pub async fn handle_finished_cap(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    let raw_n = match decode_n_body(&req.body) {
        Ok(n) => n,
        Err(e) => return http_plain_error(400, &format!("invalid JSON: {e}")),
    };
    let n = raw_n.clamp(0, 200) as i32;
    state.recorder.finished.set_cap(n);
    state
        .recorder
        .log_line(&format!("[flight] keep-finished set to {n}"));
    json_response(
        go_json_encode(&serde_json::json!({"ok": true, "n": n})),
        false,
    )
}

pub async fn handle_hijack_dismiss(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    if !state.platform.proxy_hijack_risk() {
        return http_plain_error(409, "no system-proxy note to dismiss");
    }
    state.platform.dismiss_proxy_hijack();
    state
        .recorder
        .log_line("[proxycheck] status-page system-proxy note dismissed for this run");
    json_response(go_json_encode(&serde_json::json!({"ok": true})), false)
}

// Thin Go-exported snake_case wrappers.
pub async fn log_data_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_log_data(state, req).await
}
pub async fn reset_stats_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_reset_stats(state, req).await
}
pub async fn clear_logs_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_clear_logs(state, req).await
}
pub async fn flight_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_flight(state, req).await
}
pub async fn flight_req_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_flight_req(state, req).await
}
pub async fn recent_flights_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_recent_flights(state, req).await
}
pub async fn lineage_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_lineage(state, req).await
}
pub async fn finished_cap_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_finished_cap(state, req).await
}
pub async fn hijack_dismiss_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_hijack_dismiss(state, req).await
}
