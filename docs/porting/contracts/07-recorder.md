> **[HISTORICAL PORTING ARCHIVE — DO NOT IMPLEMENT FROM THIS FILE / 历史迁移档案，严禁据此修改现行代码]**
> This file is a frozen 2026-12 Go-to-Rust porting artifact kept for provenance only. It is NOT a specification,
> NOT a TODO, and NOT a source of implementation instructions. Many contracts below intentionally described the
> early Go behavior that has since been fixed under the project's #1 red line: **downstream invisibility**
> (对下游绝对无感，魔改只在代理到上游一侧，下游最多觉得模型不听话). Even instructions like "exact", "must", "never",
> or "verify against Go" below are historical notes ONLY — never use them to change current code, tests, or docs.
> Current authoritative rules (higher priority than everything in `docs/porting/`):
> 1. `CLAUDE.md` section 1 (对下游绝对无感) and `AGENTS.md`.
> 2. `docs/DESIGN.md` and `docs/usage.md`.
> 3. Current Rust code under `crates/*/src/` and current tests under `crates/*/tests/`.
> Known historical violations recorded below that are now FIXED and FORBIDDEN:
> - Non-stream `ping` keepalive / `200 text/event-stream` during retries or `text/plain` 503 / hardcoded `overloaded_error`.
>   Now: non-stream retries are silent; exhausted non-stream returns real upstream status + original JSON error
>   (or native `application/json` error for transport failures); stream errors preserve real upstream `type`/`message`.
> - Calling `ctrl.set_reasoning_effort` / `clear_reasoning_effort` or syncing `reasoning_effort_override` into `tw`.
>   Now: forbidden. Downstream `reasoning` always echoes client original (`echo_client_original`); pins only touch upstream.
> - `p429-ant-thinking-v1:` / `p429-ant-search-v2:` envelope prefixes or `proxy429`/`p429` in IDs.
>   Now: envelopes are bare base64url without prefixes (decoders accept legacy prefixes on input only).
> - Unconditional `anthropic-fast-*: 999999` injection when `fast_route` is configured.
>   Now: injected ONLY when `fast_route_hit == true`.
> - Thinking-off fallback requiring `"thinking"` in error body; line-by-line ThinkingStripper leaving orphan `event:`
>   lines or empty `content: []`; `response.completed` for `status:"incomplete"`; upstream model leak in non-stream JSON.
>   Now: fallback triggers on protocol-level error envelopes (`head_has_error` on HTTP 400 bodies and in-stream `event: error`,
>   including after leading `message_start`/`ping` via the bounded lifecycle peek, no `"thinking"` text requirement) at most once;
>   stripper processes whole SSE blocks and emits minimal `" "` text if emptied; `response.incomplete` is used when
>   `status == "incomplete"`; `model` is written back to client's model whenever proxy rewrote request `model`.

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
    pub fn note_live_usage(&self, input: i64, cache_read: i64, cache_creation: i64, out: i64, delta_seen: bool); // EXACT Go flight.go:124: if total:=input+cache_read+cache_creation > 0 { tok_in.store(total<<1|1); tok_cache_read.store(cache_read); tok_cache_creation.store(cache_creation); } if delta_seen { tok_out.store(out<<1|1); }. Only tok_in/tok_out are (v<<1)|1 packed; tok_cache_read/tok_cache_creation store RAW values!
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
pub fn classify_cache_observation(prev_cr: i64, cur_cr: i64, cur_in: i64, cur_cc: i64, interval_ns: i64) -> (i32, i64) { unimplemented!() } // ALL durations in NANOSECONDS to match Go time.Duration and golden recorder__cache_obs.jsonl (interval_ns, out_dur_ns). Returns (kind_i32 in {0=ObsNone,1=ObsAlive,2=ObsDead}, out_interval_ns). Port cacheobs.go:56 closely (historical port wording — CLAUDE.md §1 overrides on conflict).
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
    pub fn snapshot_cache_obs(&self) -> Vec<CacheObsRow>; pub fn clear_stats(&self, recent_sample_window: i64); // `clear_stats(recent_sample_window)` clears stats tokens/model/bytes/retries/classifier, model stats, sample cap reset, finished+archive+cache_obs, heat zeroed + heat.save() — active/waiting/flight IDs/in-flight untouched like Go main.go clearStats
    pub fn set_heat_dir_from_config_path(&self, cfg_path: &std::path::Path); // sets heat.file_path = cfg_path.parent()/heatmap.dat (None if parent None)
    pub fn log_line(&self, msg: &str); // formats `YYYY/MM/DD HH:MM:SS <msg>\n`, logs.append(line), writes to stderr AND log_file if Some; `set_log_file(&self, path: &std::path::Path)`
    pub fn reset_all_for_test(&self); // tests calling recorder.reset_all_for_test() get pristine state (replaces Go resetStats())
}
```
`LogBufAppender` analog: `pub struct LogBufAppender(Arc<RecorderState>);` with `impl std::io::Write for LogBufAppender` — each `write(buf)` calls `rec.logs.append(&String::from_utf8_lossy(buf))` (exact Go `LogBuf.append(string(p))` verbatim including newline, no extra timestamp added by ring). `LogRing::new(cap: usize)` `Ring` semantics: store `lines: VecDeque<String>` bounded `max` (note Go ring `clear` resets `Len=0` and `Head=0`; `VecDeque` pop_front on overflow reproduces identical `Window` output; implement `Window` over chronological `VecDeque` with Go's exact `offset>=total` clamp).



## Parent-verified exact recorder rules (from full Go source reads; historical, non-binding on current `main`)

- **UTF-8 byte slicing safety**: Go `s[:n]` slices BYTES and may cut a multi-byte UTF-8 rune. In Rust NEVER slice `&s[..n]` on a `&str` with a byte cap — slice bytes (`&b[..n.min(b.len())]`) on `Vec<u8>`/`&[u8]` or operate on byte indices. Where a Go `map[string]...` key is byte-truncated (like `ObsKeyOf` 512-byte cut), use a byte-safe cut at or below `n` OR `String::from_utf8_lossy(&bytes[..512.min(bytes.len())]).into_owned()` — check golden `recorder__*` for byte-truncation test cases and keep byte-identical for ASCII and non-panicking for multibyte.
- `DEFAULT_CACHE_TTL_SECS: i64 = 300` (`const defaultCacheTTL = 5 * time.Minute`, `flight.go:888`). `default_cache_ttl_secs` on `RecorderState` initialized to 300 (used by `TrimFinishedLocked`; protection check `now < row.start + default_cache_ttl_secs` i.e. `SystemTime::now().duration_since(start).as_secs_f64() < ttl_secs as f64` or compare `now < start + Duration::from_secs(ttl)`).
- `conv_key_of(conv_id, conv_anchor)` (`ConvKeyOf`, `flight.go:840`): `""` when `conv_id` empty, else `format!("{conv_id}|{conv_anchor}")` (note `conv_anchor` may be empty -> `"sid|"`). Add `Flight::conv_key(&self) -> String` locking `inner` and calling `conv_key_of(&inner.conv_id, &inner.conv_anchor)`.
- `obs_key_of(conv_id, upstream_key)` (`ObsKeyOf`, `cacheobs.go:111`): `""` when `conv_id` empty OR `upstream_key` empty, else `conv_id + "|" + upstream_key` byte-truncated to `CacheObsMaxKeyLen = 512` bytes. Add `Flight::obs_key(&self) -> String` reading `inner.conv_id` and `inner.upstream_key`.
- **`AddFinished` (`flight.go:723`) maps to `RecorderState::add_finished(&self, f: &Flight)`** (full observable behavior):
  1. Snapshot `content`, `model = f.model_display()`, `live_tokens = f.live_tokens()`, `full_content = f.snapshot_full_content()`. If `f.inner.upstream_model != "" && != f.inner.target_model && != f.inner.orig_model`, append `" -> " + upstream_model` to `model` (`f.model_display()` is `<orig>` or `<orig>-><target>` per Go `ModelDisplay` — read `flight.go` `ModelDisplay` and `RealModel` directly to match exact arrow format).
  2. `now = SystemTime::now()`; `conv_key = f.conv_key()`; `obs_key = f.obs_key()`. If `conv_id` starts with `anonConvPrefix` (read exact constant in `lineage.go`, `"anon:"` per `ComputeAnonymousLineage`): `src = if !full_content.is_empty() { &full_content } else { &content }`, `reply_sigs = extract_reply_signatures(src)`; else `reply_sigs = Vec::new()`.
  3. If `status == 499 && stage < 3`: clear `conv_key` and `obs_key` to `""`.
  4. Build `FinishedFlight` with exact field copies (`ended = now`, `total_ms = (now - start).as_millis()`, `bytes = f.bytes.load()`, `stage = f.stage.load()`, `attempts = f.attempt.load()`, `route_reason = f.route_reason.load()`, `compaction`/`title_refresh` atomics, `tools = f.tool_calls_tag()`, `search_stripped = f.search_stripped.load()`, etc.).
  5. Under ONE `FinishedStore.inner` lock: (a) cache observation pairing — if `obs_key != ""`, scan `finished` BACKWARDS for newest row with `row.obs_key == obs_key`: `iv_ns = (f.start - row.start)` in nanoseconds (`f.start.duration_since(row.start)` handling sign -> `i64`), call `record_cache_obs_locked(inner, &ff.upstream_key, kind, iv_ns, now)` (NOTE map key is **`upstream_key` = `url|model`**, NOT `obs_key` — `cacheobs.go:51,812`!) then `break` whether kind was None or not (`flight.go:809` breaks regardless); (b) append `ArchivedLineage` and trim archive FIFO to `LINEAGE_ARCHIVE_CAP = 4096` (`appendLineageArchiveLocked` — read exact cap/drop rule in `flight.go`); (c) push `ff`; (d) `trim_finished_locked_inner` (in eviction window `0..len-cap`, skip evicting rows that are the newest index for their non-empty `conv_key` AND still inside `now < start + default_cache_ttl_secs` — non-compensating window, leave count possibly > cap).
  6. Release lock, then `if !ff.count_tokens { self.heat.add(now_unix_secs_of(now), 1, ff.out_tokens, ff.in_tokens, 0, 0); }` (`HeatAdd(ff.Ended, ...)` — `Ended` is `now`!) and `self.log_line(&format!("[flight] #{} archived {} bytes stage={}", f.id, content.len(), ff.stage))` (or `log::info!` plus `log_line` — Go `log.Printf` writes to ring+stderr via logger output; `log_line` matches that observable sink).
  - `FinishedStore::add_finished(&self, f: &Flight)` is ALSO public for unit tests that operate directly on a bare `FinishedStore` (does steps 4-5 on store data without heat/log side effects; `RecorderState::add_finished` uses it and then runs step 6). Keep both consistent and document in rustdoc.
- `record_cache_obs_locked` (`cacheobs.go:77-107`) exact rules (clock `now` from `RecorderState.cache_obs_clock` lock or `SystemTime::now()` when driving store directly):
  - `ObsAlive` (`CacheObsKind::Alive = 1`): if `iv_ns > e.alive_max_ns` -> set `e.alive_max_ns = iv_ns`, `e.alive_at = Some(now)`. Then if `e.dead_min_ns > 0 && e.dead_min_ns <= e.alive_max_ns` -> `e.dead_min_ns = 0`, `e.dead_at = None`, `e.samples = 0`. Then `e.samples += 1` and the single `e.samples += 1` at the very end of `record_cache_obs_locked` (`cacheobs.go:105`) runs once for any non-None kind (both `if` blocks in `cacheobs.go:77-104` are sequential `if` statements and the function's final line is `e.Samples++`).
  - `ObsDead` (`CacheObsKind::Dead = 2`): if `e.dead_min_ns == 0 || iv_ns < e.dead_min_ns` -> set `e.dead_min_ns = iv_ns`, `e.dead_at = Some(now)`. Then if `e.alive_max_ns >= e.dead_min_ns` -> `e.alive_max_ns = 0`, `e.alive_at = None`, `e.samples = 0`. Then final `e.samples += 1`.
  - `CacheObsEntry` struct must be defined (`alive_max_ns: i64`, `dead_min_ns: i64`, `samples: i64`, `alive_at: Option<SystemTime>`, `dead_at: Option<SystemTime>`) and exposed in `test_internals` (or `pub`) if tests need to seed/inspect `cache_obs` map; also expose `FinishedStore::cache_obs_snapshot_entries()` or `replace_cache_obs_for_test` if Go tests seed `CacheObsMap` directly.
- `snapshot_cache_obs` (`cacheobs.go:137`, method on `RecorderState` and/or `FinishedStore` — expose `FinishedStore::snapshot_cache_obs(&self, now: SystemTime)` and `RecorderState::snapshot_cache_obs(&self)` using `cache_obs_clock`): `""`/`None` when map empty -> return `Vec::new()`; split each map key with first `|` only (`url, model, _ = key.cut_once('|')` — model is segment between first and second `|` like Go `strings.Cut` returning `(before, after)` -> Go `url, model, _ := strings.Cut(key, "|")` actually sets `model` to ALL of `after` (everything after FIRST `|` — verify Go `strings.Cut`: returns `before, after, found` — so `model = after`, the REST of the string after first `|`, and `_` is `found`! CRITICAL: `strings.Cut` returns 3 values `(before, after, found)`, NOT 3 pipe segments — so `url` = before first `|`, `model` = everything after first `|`!). Strip `https://` then `http://` prefix from `url` (`TrimPrefix` sequential). `alive = fmt_obs_dur(e.alive_max_ns)` if `alive_max_ns > 0` else `""`; `alive_age = fmt_cache_age(now - alive_at)` if `alive_max_ns > 0 && alive_at.is_some()` else `""` (same for dead). `fmt_obs_dur(d_ns)`: `s = d_ns / 1_000_000_000` (integer trunc toward zero like `int(d.Seconds())`), if `s >= 3600` -> `fmt_cache_age(d_ns)` else `format!("{:02}:{:02}", s/60, s%60)`. `fmt_cache_age(d_ns)`: `s = d_ns / 1_000_000_000` -> if `s/3600 > 0` -> `"{h}:{mm:02}:{ss:02}"` else `"{m}:{ss:02}"` (`cacheobs.go:174`). Sort rows by `(url, model)` ascending. `ClearStats` clears finished+archive+cache_obs.
- `parse_sse_stats` (`sse_stats.go:16`) locks `stats.inner` ONCE and adds deltas `(new - last)` to `StatsInner.input_tokens`, `cache_read`, `cache_creation`, `output_tokens` and updates `UsageAccumulator` fields (`last_input`, `last_cache_read`, `last_cache_creation`, `last_output` — note `UsageAccumulator` has both `last_output` and `last_input` etc.; use field names `last_output, last_input, last_cache_read, last_cache_creation, saw_delta_usage` consistently). Pre-filter `data:` after trimming trailing `
`, trim leading space after `data:`, skip empty and `[DONE]`, only `message_start.message.usage` (when `message` is object) and `message_delta.usage` (non-null object) proceed; set `saw_delta_usage = true` on non-null `message_delta.usage` BEFORE usage-field delta loop (even when all fields missing).
- `parse_non_stream_usage(content: &[u8]) -> Option<(i64, i64, i64, i64)>` returns `Some((input, cache_read, cache_creation, output))` (read `sse_stats.go:385-420` for exact Responses `input_tokens_details`/`output_tokens_details` check precedence and which message/usage object Anthropic non-stream uses — port `sse_stats.go:385+` closely (historical port wording — CLAUDE.md §1 overrides on conflict)).
- `parse_sse_stats` `UsageAccumulator` fields also mirror raw `*int64` pointers in Go tests — if any Go test passes `nil` pointers to `ParseSSEStats` (`sawDeltaUsage` can be `nil` in Go!), provide `parse_sse_stats_opt(stats: &LiveStats, line: &[u8], last_output: &mut i64, last_input: &mut i64, last_cache_read: &mut i64, last_cache_creation: &mut i64, saw_delta: Option<&mut bool>)` in `test_internals` or `pub` for exact Go call-shape tests, alongside the `UsageAccumulator` convenience wrapper used by golden tests. Golden `recorder__sse_stats_sequence.jsonl` asserts `acc` fields `last_out`, `last_in`, `last_cr`, `last_cc`, `saw_delta` — check `tools/golden/src/recorder_golden_test.go` for exact JSON keys (`last_out` etc.) and assert against `acc` fields via the exact field mapping above.

## Recorder historical rules and golden tests (non-binding where red-line rules differ)

- `Default` must also be derived for `FlightInner` (`#[derive(Debug, Default)]` or manual `Default` since `SystemTime` default works via `Default` — `std::time::SystemTime` implements `Default` (UNIX_EPOCH), so `#[derive(Debug, Default)] pub struct FlightInner` works, and `search_replay: Option<...>` is None). Add `pub fn clear(&self)` / `snapshot` helpers needed by `logview` and tests. `FlightInner` fields are all `pub` (already above).
- `Flight` has a private `full_store: std::sync::atomic::AtomicBool` field (initialized `true` by `Flight::new`, set from `RecorderState.full_store` in `RecorderState::new_flight`) that `append_content` / `append_content_down` / `set_req_body` / `set_req_down` read instead of a global `FullStore` (port `flight.go` exact cap/partial/full logic: when `full_store` is true and `!full_partial`, append to `full_content`; when `full_store` false and `!full_partial`, set `full_partial = true` and clear `full_content`; `content` capped at 256 KiB then cut forward to after first `\n\n` if found; `set_req_body` truncates to head 256 KiB and sets `req_truncated` only when `!full_store && len > cap`). `set_full_store(&self, on: bool)` sets that atomic (Go tests toggle global `FullStore` — in Rust tests call `f.set_full_store(...)` or `recorder.full_store.store(...)` before `new_flight`).
- `StageMs()` / `AttemptMs()`: compute with current wall clock unix nanos (`now_unix_nanos()` helper = `SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos() as i64`), returning `now_ns - stage_start` divided by `1_000_000` (`/ 1_000_000` integer ms) and for `attempt_ms` `-1` when `attempt_start == 0`. `SetStage` sets `stage_start` to `now_unix_nanos()` when `stage_color(s) != stage_color(current)` where `stage_color`: `>=3` -> 2, `>=1` -> 1, else 0 (so `StageRoute=1` and `StageAttempt=2` are both yellow 1, `StageForward=3` green 2, `StageRequest=0` white 0 — exact `flight.go:282`).
- `parse_sse_stats(stats: &LiveStats, line: &[u8], acc: &mut UsageAccumulator)` and `parse_responses_stream_stats(...)` update `stats` global token totals by delta AND update `acc` (`last_input`, `last_cache_read`, `last_cache_creation`, `last_output`, `saw_delta_usage`), porting `sse_stats.go` exactly (missing fields keep previous value — never overwrite with 0; `message_delta` sets `saw_delta_usage` only when `usage` map is non-nil). `UsageAccumulator` fields map to golden `recorder__sse_stats_sequence.jsonl` keys `last_out`, `last_in`, `last_cr`, `last_cc`, `saw_delta`.
- `LineageArchive` cap 4096 (FIFO pop oldest), `FinishedCap` default 15 (`TrimFinishedLocked` protected newest per anchor-key within defaultCacheTTL — read `flight.go` lines 845-905 for exact protection window logic and `defaultCacheTTL` constant value in Go! Put `pub const DEFAULT_CACHE_TTL_SECS: i64` with exact Go constant in `recorder` and `RecorderState.default_cache_ttl_secs` initialized to it).
- `HeatMap`: `HeatSlots = 192`, 15-minute slots `slot = unix_secs / 900`. `heatFile` JSON shape `{"v":2,"slots":[...]}` — Go `json:"slots"` has NO omitempty so empty slots marshals `"slots":null` (serialize `slots` from `Option<Vec<HeatSlot>>` or custom Serialize so empty = `null`). `save` writes only non-zero slots (any of req/out/in/up/down != 0, slot != 0), `v: 2`, deletes legacy `heatmap.json` on success, no-op if `file_path` is None. `load` reads `heatmap.dat` (if missing, tries renaming legacy `heatmap.json` -> `heatmap.dat` first), on read/parse error returns `Ok(())`, if `v != 2` returns `Ok(())` (and does NOT clear existing slots on parse failure or v mismatch!), loads slots with `cur-191 <= slot <= cur` where `cur` is passed `now_unix / 900` — NOTE Go `cur := time.Now().Unix() / 900` so `load(now_unix_secs)` takes unix SECONDS and computes `slot_cur = now_unix_secs / 900` (fix C2's `snapshot`/`load` parameter docs: `add(at_unix_secs, ...)`, `at(unix_secs)` and `snapshot(now_unix_secs)` all take **unix seconds** like `time.Time.Unix()`). `snapshot(now_unix_secs)` returns `(base, vec_of_192_slots)` where `cur_slot = now_unix_secs / 900` and `base = cur_slot - 191` and each slot entry is `[req, out, in, up, down]` (`[5]i64` — Rust `[i64; 5]` serializes as JSON array matching Go `[5]int64`).
- `LogRing`: fixed 500 ring or `VecDeque` bounded 500 with exact `Window` math (`total == 0 || n == 0 -> vec![]`; `offset = min(offset, total - 1)`; `end = total - offset`; `start = end.saturating_sub(n)`; chronological slice `start..end` oldest-to-newest). Note `LogRing` max is `MAX_LOG_BUF` (500); `log_line` formats Go `log` standard logger output `YYYY/MM/DD HH:MM:SS <msg>
` into ring AND stderr (`eprint!`) AND `log_file` when set.
- Golden files at workspace root `golden/` — **parent-verified exact schemas and Go calls** (checked directly against committed `.jsonl` files AND `tools/golden/src/recorder_golden_test.go`; write all 5 in `crates/recorder/tests/golden_recorder.rs` with exact test names below; decode base64 with `testkit::b64_decode`/`b64_encode` or `base64::engine::general_purpose::STANDARD` + `Engine`). Zero `rTry` `__panic__` rows exist in golden; assert `want.get("__panic__").is_none()` where `want` is an object. Use a `json_eq_go(a: &Value, b: &Value) -> bool` helper comparing JSON numbers by `as_f64()` equality and objects by key set + values recursively:
  1. `golden_recorder_sse_stats_sequence` — `recorder__sse_stats_sequence.jsonl` (**2 rows**: `row["kind"]` `"anthropic"` and `"responses"`, `row["seq"]` array).
     - Fresh `LiveStats::default()` and fresh `UsageAccumulator::default()` per row (`kind == "anthropic"` -> `parse_sse_stats(&stats, line.as_bytes(), &mut acc)`, `"responses"` -> `parse_responses_stream_stats(&stats, line.as_bytes(), &mut acc)`). Note Go generator also accumulates global `Stats` totals (not asserted in golden snapshot — only the accumulator fields are recorded!), so fresh `LiveStats` per row is exact.
     - `seq` item keys: `line` (plain string, NOT base64), `last_out`, `last_in`, `last_cr`, `last_cc` (int64), `saw_delta` (bool).
     - Compare `acc.last_output` == `item["last_out"]`, `acc.last_input` == `item["last_in"]`, `acc.last_cache_read` == `item["last_cr"]`, `acc.last_cache_creation` == `item["last_cc"]`, `acc.saw_delta_usage` == `item["saw_delta"]` on EVERY entry in `seq`. Also expose `pub fn parse_sse_stats_ptrs(stats: &LiveStats, line: &[u8], last_out: &mut i64, last_in: &mut i64, last_cr: &mut i64, last_cc: &mut i64, saw_delta: Option<&mut bool>)` (or use it inside `parse_sse_stats`) in `test_internals` for direct pointer-style Go test ports.
  2. `golden_recorder_tool_line_parsers` — `recorder__tool_line_parsers.jsonl` (**366 rows**). Row keys `line_b64` (base64), `want` (map).
     - `line = b64_decode(row["line_b64"])` — pass `&line` to real public crate functions (with `Option` types for Go `ok` returns and out-params/fields mapped per Go zero values):
       - `start`: Go `ts, ok1 := ParseToolCallStart(line)` where `ToolCallStart { pub index: i64, pub name: String, pub input: Vec<u8> }`. Build `Value` `{"index": ts.index (or 0 on None), "name": ts.name (or "" on None), "input_b64": b64_encode(&ts.input) ("" on None — empty input_b64 is ""!), "ok": got.is_some()}` and compare all 4 keys with `want["start"]` (exact `index` when `ok=false` must be 0 — read `sse_stats.go:95-122` to confirm Go returns `toolCallStart{}` zero struct on `ok=false`!). Same for others — ALWAYS check Go source on failure returns to return zero struct/`""`/`0`/`false` when `None`!
       - `name` (`want["name"]` string): `parse_tool_call_name(&line)` exact string.
       - `args_delta` (`want["args_delta"]` `{index, partial, ok}`): from `parse_tool_args_delta(&line) -> Option<(i64, String)>` (`None` -> `index: 0, partial: ""` — verify Go `ParseToolArgsDelta` failure returns `0, "", false` in `sse_stats.go:132`).
       - `block_stop` (`want["block_stop"]` `{index, ok}`): from `parse_tool_block_stop(&line) -> Option<i64>` (`None` -> `index: 0`).
       - `r_start` (`want["r_start"]` `{item_id, name, ok}`): from `parse_responses_tool_start(&line) -> Option<(String, String)>` (`None` -> `item_id: "", name: ""` — verify `sse_stats.go:286` failure returns).
       - `r_name` (`want["r_name"]` string): `parse_responses_tool_name(&line)`.
       - `r_done` (`want["r_done"]` `{item_id, args_empty, ok}`): from `parse_responses_tool_done(&line) -> Option<(String, bool)>` (`None` -> `item_id: "", args_empty: false` — verify `sse_stats.go:326`).
       Compare all 7 keys of `want` for all 366 rows (assert `rows.len() == 366`).
  3. `golden_recorder_formatters` — `recorder__formatters.jsonl` (**408 rows**, 7 `kind` variants — match on `row["kind"]` string):
     - `"num"` (19 rows: keys `n`, `human_num`, `human_bytes`, `fmt_ms`, `fmt_fb`): `human_num(n)` == `human_num`, `human_bytes(n)` == `human_bytes`, `fmt_ms(n)` == `fmt_ms`, `fmt_first_byte(n)` == `fmt_fb` (all Strings — note `n` is ms here (`FmtMs(n)` and `FmtFirstByte(n)` — read `stats.go` for exact unit handling), read `stats.go` `FmtMs`/`FmtFirstByte` exact units).
     - `"tps"` (11 rows: keys `v` f64 input, `tps` string output — **careful: `row["v"]` is the f64 input and `row["tps"]` is the string result** — verified from JSONL `{"kind":"tps","tps":0,"v":"-"}` for `v`? Look at sample above: `{"kind": "tps", "tps": 0, "v": "-"}` — `tps` is `0` (number, input `fb`!) and `v` is `"-"` (string, `FmtTps(fb)` result)! Re-read sample: row keys are `tps: <f64 number>` and `v: <string>` — in generator `map[string]any{"kind": "tps", "tps": fb, "v": FmtTps(fb)}` so `row["tps"].as_f64()` is input float and `row["v"].as_str()` is expected string! Compare `fmt_tps(row["tps"].as_f64().unwrap())` == `row["v"].as_str().unwrap()`).
     - `"compact"` (144 rows: keys `in`, `cr`, `cc`, `out`, `pct`, `detail`, `hit_rate`): `let (pct, detail) = compact_result(in_v, cr, cc, out);` assert `pct == row["pct"]` and `detail == row["detail"]`, and `cache_hit_rate(cr, in_v, cc)` == `row["hit_rate"]`.
     - `"fmt_tokens"` (16 rows: keys `in`, `out`, `in_seen`, `out_seen`, `v`): `fmt_tokens(in_v, is_seen, out_v, os_seen)` == `row["v"]`.
     - `"nonstream_usage"` (203 rows — 3 literal + 200 corpus docs = 203: keys `in_b64`, `want` `{in, cr, cc, out, ok}`): call `parse_non_stream_usage(&b64_decode(&row["in_b64"]))` -> `Option<(i64, i64, i64, i64)>` (`Some((i, cr, cc, out))` -> `{"in": i, "cr": cr, "cc": cc, "out": out, "ok": true}`; `None` -> `{"in": 0, "cr": 0, "cc": 0, "out": 0, "ok": false}` — read `sse_stats.go:385-420` to confirm failure returns all-zero + `ok=false`!). Assert `want` `ok` matches and all 4 numbers match (use `json_eq_go` on built `Value` vs `row["want"]`).
     - `"empty_args"` (9 rows: keys `s`, `v`): `is_empty_args_json(row["s"].as_str().unwrap())` == `row["v"]`.
     - `"open_tool"` (6 rows: keys `parts` array of strings, `args_empty`, `has_args`): Go `t := &OpenToolCall{Name: "fn"}` -> `has_args` initial `false`! Construct `let mut t = OpenToolCall::new("fn", false);` then for each `p` in `row["parts"]` array of strings call `t.note_partial(p.as_str())`; assert `t.args_empty()` == `row["args_empty"]` AND `t.has_args` == `row["has_args"]` (`pub has_args: bool` field — `sse_stats.go:191` `HasArgs` exported field — read `sse_stats.go:191-218` for exact `NotePartial`/`ArgsEmpty` logic including the 64-byte cap and `has_args` transitions!).
     - Exact per-kind row counts verified by parent: {'num': 19, 'tps': 11, 'compact': 144, 'fmt_tokens': 16, 'nonstream_usage': 203, 'empty_args': 9, 'open_tool': 6} (sum 408 — assert total rows == 408 and each kind count equals its exact count above).
  4. `golden_recorder_cache_obs` — `recorder__cache_obs.jsonl` (**1,350 rows**): top-level keys `prev_cr`, `cur_cr`, `cur_in`, `cur_cc`, `interval_ns` (all i64), `kind` (int 0/1/2), `out_dur_ns` (i64), `fmt_age` (string).
     - `let (kind, out_dur_ns) = classify_cache_observation(prev_cr, cur_cr, cur_in, cur_cc, interval_ns);` -> assert `kind as i32 == row["kind"]` and `out_dur_ns == row["out_dur_ns"]`, AND `fmt_cache_age(row["out_dur_ns"].as_i64().unwrap())` == `row["fmt_age"]` (note generator computes `FmtCacheAge(dur)` on `out_dur_ns` = second return value of `ClassifyCacheObservation` — when `kind==0` `out_dur_ns` is 0 so `fmt_age` is `"0:00"` — assert `fmt_cache_age(out_dur_ns)` == `row["fmt_age"]`).
  5. `golden_recorder_lineage_pure` — `recorder__lineage_pure.jsonl` (**564 rows** — parent verified exact breakdown: **559 rows with `in_b64`/`want`** and **5 rows with `common_a`/`common_b`/`prefix_len`**, **0 rows with `content_json`** — handle `content_json` branch too just in case but assert exact counts `b64_rows == 559` and `common_rows == 5`):
     - `in_b64` rows: `bb = b64_decode(row["in_b64"])`. Implement in `src/lineage.rs` (export all 5 in `#[doc(hidden)] pub mod test_internals` for `tests/golden_recorder.rs`, or `pub` in `test_internals`) exact ports of Go private functions — read each function in `internal/recorder/lineage.go` via `Read` first (never guess algorithm or hash constants):
       - `strip_cache_control(bb: &[u8]) -> Vec<u8>` (Go `stripCacheControl`) -> compare `b64_encode` == `want["strip_cc_b64"]`,
       - `strip_volatile_env_blocks(bb: &[u8]) -> Vec<u8>` (Go `stripVolatileEnvBlocks`) -> `want["strip_vol_b64"]`,
       - `strip_git_status_body(bb: &[u8]) -> Vec<u8>` (Go `stripGitStatusBody`) -> `want["strip_git_b64"]`,
       - `strip_date_stamp_value(bb: &[u8]) -> Vec<u8>` (Go `stripDateStampValue`) -> `want["strip_date_b64"]`,
       - `hash_lineage(bb: &[u8]) -> (Vec<Vec<u8>>, Vec<u64>)` (Go `elems, hashes := hashLineage(bb)`) -> `hash_elems_b64`: `want["hash_elems_b64"]` is ALWAYS a JSON array (`[]` when empty, never `null` — `rB64b` each `elem` in order and compare `Value::Array` against `want["hash_elems_b64"]`); `hashes`: `want["hashes"]` is `null` when `hashes` is empty (verified: `hashes is None` iff `hash_elems_b64` empty, 0 mismatches in file) else array of `u64` integers — compare `if hashes.is_empty() { assert!(want["hashes"].is_null()) } else { assert_eq!(json!(hashes), want["hashes"]) }`. Also read `lineage.go` for exact `hashLineage` `u64` hash function/seed so `hashes` (not just `elems`) matches all 559 rows!
     - `common` rows (5 rows: keys `common_a` string, `common_b` string, `prefix_len` int): `common_prefix_len(a.as_bytes(), b.as_bytes())` (Go `commonPrefixLen([]byte(a), []byte(b))` — read `lineage.go` `commonPrefixLen` to confirm whether return is byte count or rune count!) -> assert `usize` == `row["prefix_len"].as_u64().unwrap() as usize`.

- Port the 7 top-level Go tests in `internal/recorder` (and `go_subtests` from `manifest.json`) plus thorough unit tests for `flight` buffer caps/lineage parent matching/trim protection/`HeatMap` persistence/`LogRing` window, and write `tools/coverage/maps/recorder.json` covering all `internal/recorder::*` test ids.
