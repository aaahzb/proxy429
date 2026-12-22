## 7. `p429-recorder` (`crates/recorder/src/{flight,lineage,stats,sse_stats,cacheobs,heat,logring,lib}.rs`) — deps `p429-pipeline`, `p429-jsonutil` (no `config`/`translate`/`reqwest` deps)

Interior mutability & lock order: hot counters atomics on `Flight`; all non-atomic `Flight` fields in ONE `Mutex<FlightInner>` (never poisoned, `parking_lot`, guards never held across `.await`). Store-level locks: `FlightRegistry.map: RwLock<HashMap<u64, Arc<Flight>>>` (copy `Arc<Flight>` vec under lock, release before touching `Flight`), `FinishedStore` has ONE `inner: Mutex<FinishedInner>` holding `finished: Vec<FinishedFlight>`, `archive: Vec<ArchivedLineage>`, `cache_obs: BTreeMap<String, CacheObsEntry>` (mirrors Go sharing `FinishedMu` for Finished + LineageArchive + CacheObsMap!). Methods snapshot `Flight` (`let snap = f.snapshot();`) BEFORE locking `FinishedInner` — exception `refresh_archived_down(f)` snapshots `f.content_down/full_content_down/search_guard` BEFORE locking `FinishedInner`. Therefore lock order is strictly one store lock at a time -> zero lock cycles possible. `Stats` has `inner: Mutex<StatsInner>` (active, waiting, token/model totals) and separate `samples: Mutex<SamplesInner>` (never nest `inner` and `samples` — `recent_latency` locks `samples` only; `add_active` locks `inner`, releases, then calls `on_change` observer outside lock). `HeatMap.inner: Mutex<HeatInner>` and `LogRing.inner: Mutex<LogRingInner>` are leaf locks never nested with others.

```rust
pub const FLIGHT_CONTENT_CAP: usize = 256 * 1024;
pub const STAGE_REQUEST: i32 = 0; pub const STAGE_ROUTE: i32 = 1; pub const STAGE_ATTEMPT: i32 = 2; pub const STAGE_FORWARD: i32 = 3;
pub const ROUTE_PASSTHROUGH: i32 = 0; pub const ROUTE_PATTERN: i32 = 1; pub const ROUTE_CLASSIFIER: i32 = 2; pub const ROUTE_FAST: i32 = 3; pub const ROUTE_MULTIMODAL: i32 = 4; pub const ROUTE_SEARCH: i32 = 5;
pub const HEAT_SLOTS: usize = 192; pub const MAX_LOG_BUF: usize = 500; pub const LINEAGE_ARCHIVE_CAP: usize = 4096;
pub const CACHE_OBS_MAX_KEY_LEN: usize = 512;
pub const COUNT_TOKENS_PATH: &str = "/v1/messages/count_tokens";

pub struct Flight {
    pub id: u64, pub start: std::time::SystemTime, // start immutable after construction
    pub phase: std::sync::atomic::AtomicI32, pub bytes: std::sync::atomic::AtomicI64,
    pub model_logged: std::sync::atomic::AtomicBool, pub stage: std::sync::atomic::AtomicI32,
    pub stage_start: std::sync::atomic::AtomicI64, pub attempt: std::sync::atomic::AtomicI32,
    pub attempt_start: std::sync::atomic::AtomicI64, pub route_reason: std::sync::atomic::AtomicI32,
    pub delivered: std::sync::atomic::AtomicBool, pub tok_in: std::sync::atomic::AtomicI64, pub tok_out: std::sync::atomic::AtomicI64,
    pub tok_cache_read: std::sync::atomic::AtomicI64, pub tok_cache_creation: std::sync::atomic::AtomicI64,
    pub compaction: std::sync::atomic::AtomicBool, pub title_refresh: std::sync::atomic::AtomicBool,
    pub search_stripped: std::sync::atomic::AtomicI32, pub strip_thinking: std::sync::atomic::AtomicBool,
    compact_effort: RwLock<String>, inner: Mutex<FlightInner>,
}
pub struct FlightInner { // fields formerly unguarded by ContentMu PLUS ContentMu fields (single mutex avoids all races):
    pub status: u16, pub gave_up: bool, pub orig_model: String, pub target_model: String, pub upstream_model: String,
    pub in_tokens: i64, pub cache_read: i64, pub cache_creation: i64, pub out_tokens: i64, pub first_byte_ms: i64, pub tps: f64,
    pub search_prompt: String, pub search_marker: bool, pub search_level: String, pub think_from: String, pub think_to: String, pub effort: String,
    pub search_guard_armed: bool, pub search_guard: bool, pub translated: String, pub count_tokens: bool, pub no_stop: bool,
    pub conv_id: String, pub conv_anchor: String, pub upstream_key: String, pub think: String,
    pub last_flight: u64, pub msg_hashes: Vec<u64>, pub msg_tail: Vec<u8>,
    pub search_replay: Option<p429_pipeline::SearchReplayCtx>,
    // contentMu domain:
    pub content: Vec<u8>, pub req_body: Option<Vec<u8>>, pub full_content: Option<Vec<u8>>, pub full_partial: bool, pub req_truncated: bool,
    pub req_down: Option<Vec<u8>>, pub req_down_truncated: bool, pub content_down: Vec<u8>, pub full_content_down: Option<Vec<u8>>, pub full_partial_down: bool,
    pub tool_names: Vec<String>, pub tool_calls: std::collections::BTreeMap<String, i64>, pub tool_empty: std::collections::BTreeMap<String, i64>,
}
#[derive(Clone, Debug, Default)]
pub struct FlightSnapshot {
    pub id: u64, pub start: std::time::SystemTime, pub phase: i32, pub bytes: i64, pub model_logged: bool,
    pub stage: i32, pub stage_start: i64, pub attempt: i32, pub attempt_start: i64, pub route_reason: i32, pub delivered: bool,
    pub tok_in: i64, pub tok_out: i64, pub tok_cache_read: i64, pub tok_cache_creation: i64,
    pub compaction: bool, pub title_refresh: bool, pub search_stripped: i32, pub strip_thinking: bool, pub compact_effort: String,
    pub status: u16, pub gave_up: bool, pub orig_model: String, pub target_model: String, pub upstream_model: String,
    pub in_tokens: i64, pub cache_read: i64, pub cache_creation: i64, pub out_tokens: i64, pub first_byte_ms: i64, pub tps: f64,
    pub search_prompt: String, pub search_marker: bool, pub search_level: String, pub think_from: String, pub think_to: String, pub effort: String,
    pub search_guard_armed: bool, pub search_guard: bool, pub translated: String, pub count_tokens: bool, pub no_stop: bool,
    pub conv_id: String, pub conv_anchor: String, pub upstream_key: String, pub think: String,
    pub last_flight: u64, pub msg_hashes: Vec<u64>, pub msg_tail: Vec<u8>,
    pub search_replay: Option<p429_pipeline::SearchReplayCtx>,
    pub content: Vec<u8>, pub req_body: Option<Vec<u8>>, pub full_content: Option<Vec<u8>>, pub full_partial: bool, pub req_truncated: bool,
    pub req_down: Option<Vec<u8>>, pub req_down_truncated: bool, pub content_down: Vec<u8>, pub full_content_down: Option<Vec<u8>>, pub full_partial_down: bool,
    pub tool_names: Vec<String>, pub tool_calls: std::collections::BTreeMap<String, i64>, pub tool_empty: std::collections::BTreeMap<String, i64>,
}
impl Flight {
    pub fn new(id: u64, start: std::time::SystemTime) -> Arc<Self> { unimplemented!() } // stage_start = start unix nanos (Go handler sets StageStart from Start.UnixNano())
    pub fn with_inner<R>(&self, f: impl FnOnce(&mut FlightInner) -> R) -> R { unimplemented!() }
    pub fn snapshot(&self) -> FlightSnapshot { unimplemented!() }
    pub fn set_compact_effort(&self, level: &str); pub fn compact_effort_value(&self) -> String;
    pub fn note_live_usage(&self, input: i64, cache_read: i64, cache_creation: i64, out: i64, delta_seen: bool); // packed (v<<1|1) atomics; input only if sum>0
    pub fn live_cache_split(&self) -> (i64, i64); pub fn live_tokens(&self) -> (i64, bool, i64, bool); pub fn reset_live_usage(&self);
    pub fn real_model(&self) -> String; pub fn model_display(&self) -> String;
    pub fn responses_raw(&self) -> bool { self.inner.lock().translated == "responses-raw" } // (lock-free atomic not needed)
    pub fn note_tool_call(&self, name: &str); pub fn note_tool_call_empty(&self, name: &str); pub fn tool_calls_tag(&self) -> String;
    pub fn set_stage(&self, s: i32); // resets stage_start ONLY when stage_color(s) != stage_color(current)
    pub fn stage_ms(&self) -> i64; pub fn attempt_ms(&self) -> i64; // -1 when attempt_start==0
    pub fn append_content(&self, data: &[u8]); pub fn append_content_down(&self, data: &[u8]); // cap tail at 256KiB, align forward to next `\n\n` (i+2) if found; full_store handling via set_full_store
    pub fn set_full_store(&self, on: bool) { unimplemented!() } // per-flight override for tests of fullPartial transition (default from RecorderState full_store=true)
    pub fn set_req_body(&self, b: &[u8]); pub fn set_req_down(&self, b: &[u8]);
    pub fn snapshot_content(&self) -> Vec<u8>; pub fn snapshot_req_body(&self) -> Vec<u8>; pub fn snapshot_full_content(&self) -> Vec<u8>;
    pub fn snapshot_content_down(&self) -> Vec<u8>; pub fn snapshot_req_down(&self) -> Vec<u8>; pub fn snapshot_full_content_down(&self) -> Vec<u8>;
    pub fn req_trunc(&self) -> bool; pub fn has_req_down(&self) -> bool; pub fn has_content_down(&self) -> bool; pub fn req_down_trunc(&self) -> bool;
    pub fn has_full_content_down(&self) -> bool; pub fn has_full_content(&self) -> bool; pub fn req_down_len_nonnull(&self) -> bool;
}
impl p429_pipeline::FlightTap for Flight { fn append_content_down(&self, d: &[u8]) { self.append_content_down(d) } fn refresh_archived_down(&self) { unimplemented!() } }
// Note: `refresh_archived_down` on bare Flight needs access to its FinishedStore -> store `finished_ref: std::sync::Weak<FinishedStore>` inside Flight (set by RecorderState.new_flight(id) / register(f)), so FlightTap for Flight calls Weak upgrade -> store.refresh_archived_down(self). Direct `Flight::new` without store has Weak::new() -> refresh no-op (tests calling store.refresh_archived_down(&f) directly always work). Expose RecorderState::new_flight(&self) -> Arc<Flight> (allocates next_id, sets Weak) AND `RecorderState::register(&self, f: Arc<Flight>)`.

pub struct FlightRegistry { pub next_id: std::sync::atomic::AtomicU64, map: RwLock<std::collections::HashMap<u64, Arc<Flight>>> }
impl FlightRegistry { pub fn next_id(&self) -> u64 { unimplemented!() } pub fn register(&self, f: Arc<Flight>) { unimplemented!() } pub fn unregister(&self, id: u64) { unimplemented!() } pub fn get(&self, id: u64) -> Option<Arc<Flight>> { unimplemented!() } pub fn snapshot(&self) -> Vec<Arc<Flight>> { unimplemented!() } /* sorted by id */ pub fn len(&self) -> usize { unimplemented!() } }

#[derive(Clone, Debug)]
pub struct FinishedFlight {
    pub id: u64, pub model: String, pub upstream_model: String, pub route_reason: i32, pub status: u16, pub gave_up: bool, pub no_stop: bool,
    pub search_guard: bool, pub attempts: i32, pub bytes: i64, pub stage: i32, pub ended: std::time::SystemTime, pub total_ms: i64,
    pub content: Vec<u8>, pub req_body: Option<Vec<u8>>, pub full_content: Option<Vec<u8>>, pub req_truncated: bool,
    pub req_down: Option<Vec<u8>>, pub req_down_truncated: bool, pub content_down: Vec<u8>, pub full_content_down: Option<Vec<u8>>,
    pub in_tokens: i64, pub cache_read: i64, pub cache_creation: i64, pub out_tokens: i64, pub tok_in: i64, pub tok_in_seen: bool,
    pub tok_out: i64, pub tok_out_seen: bool, pub first_byte_ms: i64, pub tps: f64, pub search_prompt: String, pub search_marker: bool,
    pub compaction: bool, pub title_refresh: bool, pub search_level: String, pub think_from: String, pub think_to: String, pub translated: String,
    pub count_tokens: bool, pub tools: String, pub search_stripped: i32, pub conv_key: String, pub real_model: String, pub start: std::time::SystemTime,
    pub obs_key: String, pub upstream_key: String, pub think: String, pub conv_id: String, pub msg_hashes: Vec<u64>, pub reply_sigs: Vec<String>,
    pub msg_tail: Vec<u8>, pub last_flight: u64,
}
#[derive(Clone, Debug)]
pub struct ArchivedLineage { pub id: u64, pub last_flight: u64, pub real_model: String, pub cache_read: i64, pub cache_creation: i64, pub in_tokens: i64, pub out_tokens: i64 }
pub struct FinishedStore { pub cap: std::sync::atomic::AtomicI32, inner: Mutex<FinishedInner> } // cap default 15
impl FinishedStore {
    pub fn set_cap(&self, n: i32) { unimplemented!() } // store cap then trim under lock (eviction protection window per Go TrimFinishedLocked, defaultCacheTTL)
    pub fn add_finished(&self, f: &Flight) { unimplemented!() } // pair cache obs with previous same obsKey, append ArchivedLineage (cap 4096), push, TrimFinishedLocked; 499 stage<3 -> convKey/obsKey=""
    pub fn trim_finished_locked(&self) { unimplemented!() } // public wrapper locking inner (tests call directly)
    pub fn refresh_archived_down(&self, f: &Flight) { unimplemented!() } // finds by ID, updates content_down, full_content_down, search_guard
    pub fn snapshot(&self) -> Vec<FinishedFlight> { unimplemented!() } pub fn archive_snapshot(&self) -> Vec<ArchivedLineage> { unimplemented!() }
    pub fn replace_all_for_test(&self, rows: Vec<FinishedFlight>, archive: Vec<ArchivedLineage>) { unimplemented!() } // ports Go tests assigning Finished/LineageArchive directly
    pub fn clear_stats_data(&self) { unimplemented!() } // finished=[], archive=[], cache_obs={}
}

#[derive(Clone, Debug, Default)] pub struct ModelUsage { pub cache_read: i64, pub cache_creation: i64, pub input: i64, pub output: i64, pub retries: i64 }
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ModelUsageEntry { #[serde(rename = "model")] pub model: String, #[serde(rename = "cacheRead")] pub cache_read: i64, #[serde(rename = "cacheCreation")] pub cache_creation: i64, #[serde(rename = "input")] pub input: i64, #[serde(rename = "output")] pub output: i64, #[serde(rename = "retries")] pub retries: i64 }
pub struct StatsInner { pub active: i64, pub waiting: i64, pub cache_read: i64, pub cache_creation: i64, pub input_tokens: i64, pub output_tokens: i64, pub model_stats: std::collections::BTreeMap<String, ModelUsage> }
pub struct LiveStats {
    pub bytes_up: std::sync::atomic::AtomicI64, pub bytes_down: std::sync::atomic::AtomicI64, pub status_retries: std::sync::atomic::AtomicI64,
    pub classifier_rewrites: std::sync::atomic::AtomicI64, pub classifier_hits: std::sync::atomic::AtomicI64,
    pub classifier_hits_cc: std::sync::atomic::AtomicI64, pub classifier_hits_codex: std::sync::atomic::AtomicI64, pub classifier_hits_grok: std::sync::atomic::AtomicI64,
    pub classifier_rewrites_cc: std::sync::atomic::AtomicI64, pub classifier_rewrites_codex: std::sync::atomic::AtomicI64, pub classifier_rewrites_grok: std::sync::atomic::AtomicI64,
    inner: Mutex<StatsInner>, samples: Mutex<SamplesInner>, on_change: RwLock<Option<Arc<dyn Fn() + Send + Sync>>>,
}
impl Default for LiveStats { fn default() -> Self { unimplemented!() } } // sample_cap default 0 (like zero value), reset via reset_sample_cap
impl LiveStats {
    pub fn add_active(&self, delta: i64); pub fn add_waiting(&self, delta: i64); // updates inner, unlocks, invokes on_change outside lock
    pub fn set_on_change(&self, f: Option<Arc<dyn Fn() + Send + Sync>>); pub fn reset_sample_cap(&self, cap: usize);
    pub fn add_model_usage(&self, model: &str, input: i64, cr: i64, cc: i64, out: i64); pub fn add_model_retry(&self, model: &str);
    pub fn snapshot_model_stats(&self) -> Vec<ModelUsageEntry>; // sorted by total tokens desc
    pub fn push_first_byte(&self, first_byte_ms: i64); pub fn push_throughput(&self, stream_ms: i64, output_tokens: i64);
    pub fn recent_latency(&self) -> (f64, f64); // (avg_first_byte_ms, tps); sampleCap<=0 -> (0,0)
    pub fn reset_counters(&self, sample_window: usize) { unimplemented!() } // clearStats: zero inner token/active? Go clearStats zeroes cache/in/out/modelStats, NOT active/waiting! Match main.go clearStats exactly (active/waiting untouched; test resetStats helper in testkit zeroes all)
    pub fn zero_all_for_test(&self); // zeroes every counter incl active/waiting and atomics + samples
}

#[derive(Default)] pub struct UsageAccumulator { pub last_output: i64, pub last_input: i64, pub last_cache_read: i64, pub last_cache_creation: i64, pub saw_delta_usage: bool }
pub fn parse_sse_stats(stats: &LiveStats, line: &[u8], acc: &mut UsageAccumulator) { unimplemented!() }
pub fn parse_responses_stream_stats(stats: &LiveStats, line: &[u8], acc: &mut UsageAccumulator) { unimplemented!() }
pub fn rollback_usage_stats(stats: &LiveStats, input: i64, cr: i64, cc: i64, out: i64) { unimplemented!() }
pub fn parse_non_stream_usage(content: &[u8]) -> Option<(i64, i64, i64, i64)> { unimplemented!() } // (input, cache_read, cache_creation, output)
pub struct ToolCallStart { pub index: i64, pub name: String, pub input: Vec<u8> }
pub fn parse_tool_call_start(line: &[u8]) -> Option<ToolCallStart>; pub fn parse_tool_call_name(line: &[u8]) -> String;
pub fn parse_tool_args_delta(line: &[u8]) -> Option<(i64, String)>; pub fn parse_tool_block_stop(line: &[u8]) -> Option<i64>;
pub fn is_empty_args_json(s: &str) -> bool;
pub fn parse_responses_tool_start(line: &[u8]) -> Option<(String, String)>; // (item_id, name)
pub fn parse_responses_tool_name(line: &[u8]) -> String;
pub fn parse_responses_tool_done(line: &[u8]) -> Option<(String, bool)>; // (item_id, args_empty)
pub struct OpenToolCall { pub name: String, pub has_args: bool, buf: Vec<u8> }
impl OpenToolCall { pub fn new(name: &str, has_args: bool) -> Self; pub fn note_partial(&mut self, p: &str); pub fn args_empty(&self) -> bool; } // cap buf at 64 BYTES via byte slices

pub fn human_num(n: i64) -> String; pub fn compact_result(input: i64, cr: i64, cc: i64, out: i64) -> (String, String);
pub fn fmt_tokens(input: i64, in_seen: bool, out: i64, out_seen: bool) -> String; pub fn human_bytes(n: i64) -> String;
pub fn cache_hit_rate(cr: i64, input: i64, cc: i64) -> String; pub fn fmt_ms(ms: i64) -> String; pub fn fmt_first_byte(ms: i64) -> String; pub fn fmt_tps(tps: f64) -> String;

#[derive(Clone, Copy, PartialEq, Eq)] #[repr(i32)] pub enum CacheObsKind { None = 0, Alive = 1, Dead = 2 }
pub fn classify_cache_observation(prev_cr: i64, cur_cr: i64, cur_in: i64, cur_cc: i64, interval_ns: i64) -> (i32, i64) { unimplemented!() } // ALL durations in NANOSECONDS to match Go time.Duration and golden recorder__cache_obs.jsonl (interval_ns, out_dur_ns). Returns (kind_i32 in {0=ObsNone,1=ObsAlive,2=ObsDead}, out_interval_ns). Port cacheobs.go:56 line-for-line.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct CacheObsRow { #[serde(rename = "url")] pub url: String, #[serde(rename = "model")] pub model: String, #[serde(rename = "alive")] pub alive: String, #[serde(rename = "dead")] pub dead: String, #[serde(rename = "samples")] pub samples: i64, #[serde(rename = "aliveAge")] pub alive_age: String, #[serde(rename = "deadAge")] pub dead_age: String }
pub fn fmt_cache_age(d_ns: i64) -> String; pub fn obs_key_of(conv_id: &str, upstream_key: &str) -> String; // conv_id empty or upstream_key empty -> "", else byte-truncate at <=512 boundary
pub fn conv_key_of(conv_id: &str, conv_anchor: &str) -> String; // conv_id empty -> "" else `conv_id|conv_anchor`

pub fn compute_lineage(store: &FinishedStore, flights: &FlightRegistry, f: &Flight, body: &[u8]); // parent among in-flight + finished matching convID/prefix hash
pub fn compute_anonymous_lineage(store: &FinishedStore, flights: &FlightRegistry, f: &Flight, body: &[u8]); // allowAnonymous=true, mints `anon:<id>` on root
pub fn mark_client_gone(f: &Flight, client_cancelled: bool); // if delivered -> no-op; status==200 || (status==0 && client_cancelled) -> status=499

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)] pub struct HeatSlot { pub slot: i64, pub req: i64, pub out: i64, #[serde(rename = "in")] pub r#in: i64, pub up: i64, pub down: i64 }
pub struct HeatMap { slots: Mutex<[HeatSlot; HEAT_SLOTS]>, dirty: std::sync::atomic::AtomicBool, file_path: RwLock<Option<std::path::PathBuf>> }
impl Default for HeatMap { fn default() -> Self { unimplemented!() } }
impl HeatMap {
    pub fn set_file_path(&self, p: Option<std::path::PathBuf>); // `None`/empty disables disk IO (Go HeatPath()=="" no-op)
    pub fn path(&self) -> Option<std::path::PathBuf>; // explicit heatmap.dat
    pub fn add(&self, unix_secs: i64, req: i64, out: i64, r#in: i64, up: i64, down: i64);
    pub fn at(&self, unix_secs: i64) -> [i64; 5]; // [req, out, in, up, down]
    pub fn snapshot(&self, now_unix: i64) -> (i64, Vec<[i64; 5]>); // (base = cur-191, 192 slots oldest-first)
    pub fn save(&self) -> std::io::Result<()>; // v=2, only nonzero slots, deletes legacy heatmap.json on success
    pub fn load(&self, now_unix: i64) -> std::io::Result<()>; // renames legacy heatmap.json -> heatmap.dat if .dat missing; v==2 only; slots within [cur-191, cur]; missing/corrupt -> Ok(()) starting empty
    pub fn clear(&self); // zero all slots (heatDirty unchanged per Go clearStats which zeroes array then HeatSave writes empty slots -> {"v":2} or {"v":2,"slots":null} — match Go json of nil slice! `slots` omitted when empty via skip_serializing_if + Serialize manual to emit `"slots":null`? Use `Vec<HeatSlot>` field without skip so empty serializes `null` when Option<Vec> = None — port heatFile with `slots: Option<Vec<HeatSlot>>` to match Go nil slice `null`!)
    pub fn reset_for_test(&self); pub fn spawn_saver_loop(self: Arc<Self>, cancel: tokio_util::sync::CancellationToken); // 60s tick, saves if dirty
}

pub struct LogRing { inner: Mutex<LogRingInner>, max: usize } // max = MAX_LOG_BUF (500)
impl Default for LogRing { fn default() -> Self { unimplemented!() } }
impl LogRing {
    pub fn append(&self, line: &str); pub fn clear(&self); pub fn window(&self, offset: usize, n: usize) -> Vec<String>; // exact Go offset>=total clamp quirk & order; cap semantics identical to fixed 500 ring
}

pub struct RecorderState {
    pub flights: FlightRegistry, pub finished: FinishedStore, pub stats: LiveStats, pub heat: HeatMap, pub logs: LogRing,
    pub full_store: std::sync::atomic::AtomicBool, pub log_file: Mutex<Option<std::fs::File>>, pub default_cache_ttl_secs: i64,
    cache_obs_clock: Mutex<std::time::SystemTime>, // injectable clock for deterministic CacheObs tests
}
impl Default for RecorderState { fn default() -> Self { unimplemented!() } } // finished cap 15, full_store=true, heat file None
impl RecorderState {
    pub fn new() -> Self { unimplemented!() }
    pub fn new_flight(&self) -> Arc<Flight>; // next_id + Weak<FinishedStore> wired
    pub fn add_finished(&self, f: &Flight); pub fn refresh_archived_down(&self, f: &Flight);
    pub fn find_req_body(&self, id: u64) -> Option<(Vec<u8>, String)>; // in-flight first, else finished newest-first; returns (req_body, translated) ("" tag or Some)
    pub fn snapshot_cache_obs(&self) -> Vec<CacheObsRow>; pub fn clear_stats(&self, cfg: &p429_config::Config); // CAN add `p429-config` dep? Avoid: take `recent_sample_window: i64` instead: `clear_stats(&self, recent_sample_window: i64)` (clears stats tokens/model/bytes/retries/classifier, model stats, sample cap reset, finished+archive+cache_obs, heat zeroed + heat.save() — active/waiting/flight IDs/in-flight untouched like Go main.go clearStats)
    pub fn set_heat_dir_from_config_path(&self, cfg_path: &std::path::Path); // sets heat.file_path = cfg_path.parent()/heatmap.dat (None if parent None)
    pub fn log_line(&self, msg: &str); // formats `YYYY/MM/DD HH:MM:SS <msg>\n`, logs.append(line), writes to stderr AND log_file if Some; `set_log_file(&self, path: &std::path::Path)`
    pub fn reset_all_for_test(&self); // tests calling recorder.reset_all_for_test() get pristine state (replaces Go resetStats())
}
```
`LogBufAppender` analog: `pub struct LogBufAppender(Arc<RecorderState>);` with `impl std::io::Write for LogBufAppender` — each `write(buf)` calls `rec.logs.append(&String::from_utf8_lossy(buf))` (exact Go `LogBuf.append(string(p))` verbatim including newline, no extra timestamp added by ring). `LogRing::new(cap: usize)` `Ring` semantics: store `lines: VecDeque<String>` bounded `max` (note Go ring `clear` resets `Len=0` and `Head=0`; `VecDeque` pop_front on overflow reproduces identical `Window` output; implement `Window` over chronological `VecDeque` with Go's exact `offset>=total` clamp).



## Recorder binding rules and golden tests

- `Default` must also be derived for `FlightInner` (`#[derive(Debug, Default)]` or manual `Default` since `SystemTime` default works via `Default` — `std::time::SystemTime` implements `Default` (UNIX_EPOCH), so `#[derive(Debug, Default)] pub struct FlightInner` works, and `search_replay: Option<...>` is None). Add `pub fn clear(&self)` / `snapshot` helpers needed by `logview` and tests. `FlightInner` fields are all `pub` (already above).
- `Flight` has a private `full_store: std::sync::atomic::AtomicBool` field (initialized `true` by `Flight::new`, set from `RecorderState.full_store` in `RecorderState::new_flight`) that `append_content` / `append_content_down` / `set_req_body` / `set_req_down` read instead of a global `FullStore` (port `flight.go` exact cap/partial/full logic: when `full_store` is true and `!full_partial`, append to `full_content`; when `full_store` false and `!full_partial`, set `full_partial = true` and clear `full_content`; `content` capped at 256 KiB then cut forward to after first `\n\n` if found; `set_req_body` truncates to head 256 KiB and sets `req_truncated` only when `!full_store && len > cap`). `set_full_store(&self, on: bool)` sets that atomic (Go tests toggle global `FullStore` — in Rust tests call `f.set_full_store(...)` or `recorder.full_store.store(...)` before `new_flight`).
- `StageMs()` / `AttemptMs()`: compute with current wall clock unix nanos (`now_unix_nanos()` helper = `SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos() as i64`), returning `now_ns - stage_start` divided by `1_000_000` (`/ 1_000_000` integer ms) and for `attempt_ms` `-1` when `attempt_start == 0`. `SetStage` sets `stage_start` to `now_unix_nanos()` when `stage_color(s) != stage_color(current)` where `stage_color`: `>=3` -> 2, `>=1` -> 1, else 0 (so `StageRoute=1` and `StageAttempt=2` are both yellow 1, `StageForward=3` green 2, `StageRequest=0` white 0 — exact `flight.go:282`).
- `parse_sse_stats(stats: &LiveStats, line: &[u8], acc: &mut UsageAccumulator)` and `parse_responses_stream_stats(...)` update `stats` global token totals by delta AND update `acc` (`last_input`, `last_cache_read`, `last_cache_creation`, `last_output`, `saw_delta_usage`), porting `sse_stats.go` exactly (missing fields keep previous value — never overwrite with 0; `message_delta` sets `saw_delta_usage` only when `usage` map is non-nil). `UsageAccumulator` fields map to golden `recorder__sse_stats_sequence.jsonl` keys `last_out`, `last_in`, `last_cr`, `last_cc`, `saw_delta`.
- `LineageArchive` cap 4096 (FIFO pop oldest), `FinishedCap` default 15 (`TrimFinishedLocked` protected newest per anchor-key within defaultCacheTTL — read `flight.go` lines 845-905 for exact protection window logic and `defaultCacheTTL` constant value in Go! Put `pub const DEFAULT_CACHE_TTL_SECS: i64` with exact Go constant in `recorder` and `RecorderState.default_cache_ttl_secs` initialized to it).
- `HeatMap`: `HeatSlots = 192`, 15-minute slots `slot = unix_secs / 900`. `heatFile` JSON shape `{"v":2,"slots":[...]}` — Go `json:"slots"` has NO omitempty so empty slots marshals `"slots":null` (serialize `slots` from `Option<Vec<HeatSlot>>` or custom Serialize so empty = `null`). `save` writes only non-zero slots (any of req/out/in/up/down != 0, slot != 0), `v: 2`, deletes legacy `heatmap.json` on success, no-op if `file_path` is None. `load` reads `heatmap.dat` (if missing, tries renaming legacy `heatmap.json` -> `heatmap.dat` first), on read/parse error returns `Ok(())`, if `v != 2` returns `Ok(())` (and does NOT clear existing slots on parse failure or v mismatch!), loads slots with `cur-191 <= slot <= cur` where `cur` is passed `now_unix / 900` — NOTE Go `cur := time.Now().Unix() / 900` so `load(now_unix_secs)` takes unix SECONDS and computes `slot_cur = now_unix_secs / 900` (fix C2's `snapshot`/`load` parameter docs: `add(at_unix_secs, ...)`, `at(unix_secs)` and `snapshot(now_unix_secs)` all take **unix seconds** like `time.Time.Unix()`). `snapshot(now_unix_secs)` returns `(base, vec_of_192_slots)` where `cur_slot = now_unix_secs / 900` and `base = cur_slot - 191` and each slot entry is `[req, out, in, up, down]` (`[5]i64` — Rust `[i64; 5]` serializes as JSON array matching Go `[5]int64`).
- `LogRing`: fixed 500 ring or `VecDeque` bounded 500 with exact `Window` math (`total == 0 || n == 0 -> vec![]`; `offset = min(offset, total - 1)`; `end = total - offset`; `start = end.saturating_sub(n)`; chronological slice `start..end` oldest-to-newest). Note `LogRing` max is `MAX_LOG_BUF` (500); `log_line` formats Go `log` standard logger output `YYYY/MM/DD HH:MM:SS <msg>
` into ring AND stderr (`eprint!`) AND `log_file` when set.
- Golden files at workspace root `golden/`:
  - `recorder__sse_stats_sequence.jsonl` (2 rows: `kind: "anthropic"|"responses"`, `seq: [{line, last_out, last_in, last_cr, last_cc, saw_delta}, ...]` — fresh `LiveStats` + fresh `UsageAccumulator` per row, feed each `line`, assert accumulator fields equal golden row fields).
  - `recorder__tool_line_parsers.jsonl` (366 rows: `line_b64`, `want` fields `start.{index,name,input_b64,ok}`, `name`, `args_delta.{index,partial,ok}`, `block_stop.{index,ok}`, `r_start.{item_id,name,ok}`, `r_name`, `r_done.{item_id,args_empty,ok}` — assert every field; on `ok=false` `Option` is `None` and compare returned fields per Go zero values: `index` 0, `partial` "", `input_b64` "" etc.).
  - `recorder__formatters.jsonl` (408 rows of `kind` in `num`, `tps`, `compact`, `fmt_tokens`, `nonstream_usage`, `empty_args`, `open_tool` — compare exact strings/booleans for each `kind` against its keys in `want`/row — inspect `tools/golden/src/recorder_golden_test.go` lines 120-185 for exact JSON keys of each row!).
  - `recorder__cache_obs.jsonl` (1,350 rows: `prev_cr, cur_cr, cur_in, cur_cc, interval_ns` -> `(kind, out_dur_ns)` exact and `fmt_cache_age(out_dur_ns)` == `want`? Row has `kind`, `out_dur_ns`, `fmt_age` at top level — check keys in JSONL: top-level `kind`, `out_dur_ns`, `fmt_age`).
  - `recorder__lineage_pure.jsonl` (564 rows: `in_b64` rows -> `strip_cc_b64`, `strip_vol_b64`, `strip_git_b64`, `strip_date_b64`, `hash_elems_b64`, `hashes` (u64 hashes via FNV-1a 64 — read `lineage.go` for exact hash function and seed/prime and element splitting rules!); `content_json` rows -> `sig_want.reply_sigs`; `common_a`/`common_b` rows -> `prefix_len`).
- Port the 7 top-level Go tests in `internal/recorder` (and `go_subtests` from `manifest.json`) plus thorough unit tests for `flight` buffer caps/lineage parent matching/trim protection/`HeatMap` persistence/`LogRing` window, and write `tools/coverage/maps/recorder.json` covering all `internal/recorder::*` test ids.
