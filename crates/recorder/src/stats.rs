//! Aggregate live counters, sliding latency/throughput windows, model usage, and
//! number/duration formatters (`internal/recorder/stats.go`).

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn now_unix_nanos() -> i64 {
    unix_nanos_of(SystemTime::now())
}

pub(crate) fn unix_nanos_of(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos().min(i64::MAX as u128) as i64,
        Err(e) => -((e.duration().as_nanos().min(i64::MAX as u128)) as i64),
    }
}

pub(crate) fn system_time_diff_ns(later: SystemTime, earlier: SystemTime) -> i64 {
    match later.duration_since(earlier) {
        Ok(d) => d.as_nanos().min(i64::MAX as u128) as i64,
        Err(e) => -((e.duration().as_nanos().min(i64::MAX as u128)) as i64),
    }
}

pub(crate) fn duration_ms_signed(later: SystemTime, earlier: SystemTime) -> i64 {
    system_time_diff_ns(later, earlier) / 1_000_000
}

pub(crate) fn unix_secs_of(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => {
            let d = e.duration();
            let s = d.as_secs() as i64;
            if d.subsec_nanos() > 0 {
                -s - 1
            } else {
                -s
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelUsage {
    pub cache_read: i64,
    pub cache_creation: i64,
    pub input: i64,
    pub output: i64,
    pub retries: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelUsageEntry {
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
    #[serde(rename = "retries")]
    pub retries: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatsInner {
    pub active: i64,
    pub waiting: i64,
    pub cache_read: i64,
    pub cache_creation: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub model_stats: BTreeMap<String, ModelUsage>,
}

#[derive(Clone, Debug, Default)]
pub struct ThroughputSample {
    pub stream_ms: i64,
    pub output_tokens: i64,
}

#[derive(Clone, Debug, Default)]
pub struct SamplesInner {
    pub fb_samples: Vec<i64>,
    pub fb_head: usize,
    pub tp_samples: Vec<ThroughputSample>,
    pub tp_head: usize,
    pub sample_cap: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveStatsSnapshot {
    pub active: i64,
    pub waiting: i64,
    pub cache_read: i64,
    pub cache_creation: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub bytes_up: i64,
    pub bytes_down: i64,
    pub status_retries: i64,
    pub classifier_rewrites: i64,
    pub classifier_hits: i64,
    pub classifier_hits_cc: i64,
    pub classifier_hits_codex: i64,
    pub classifier_hits_grok: i64,
    pub classifier_rewrites_cc: i64,
    pub classifier_rewrites_codex: i64,
    pub classifier_rewrites_grok: i64,
    pub avg_first_byte_ms: f64,
    pub tps: f64,
    pub model_stats: Vec<ModelUsageEntry>,
}

pub struct LiveStats {
    pub bytes_up: AtomicI64,
    pub bytes_down: AtomicI64,
    pub status_retries: AtomicI64,
    pub classifier_rewrites: AtomicI64,
    pub classifier_hits: AtomicI64,
    pub classifier_hits_cc: AtomicI64,
    pub classifier_hits_codex: AtomicI64,
    pub classifier_hits_grok: AtomicI64,
    pub classifier_rewrites_cc: AtomicI64,
    pub classifier_rewrites_codex: AtomicI64,
    pub classifier_rewrites_grok: AtomicI64,
    pub(crate) inner: Mutex<StatsInner>,
    pub(crate) samples: Mutex<SamplesInner>,
    on_change: RwLock<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl Default for LiveStats {
    fn default() -> Self {
        Self {
            bytes_up: AtomicI64::new(0),
            bytes_down: AtomicI64::new(0),
            status_retries: AtomicI64::new(0),
            classifier_rewrites: AtomicI64::new(0),
            classifier_hits: AtomicI64::new(0),
            classifier_hits_cc: AtomicI64::new(0),
            classifier_hits_codex: AtomicI64::new(0),
            classifier_hits_grok: AtomicI64::new(0),
            classifier_rewrites_cc: AtomicI64::new(0),
            classifier_rewrites_codex: AtomicI64::new(0),
            classifier_rewrites_grok: AtomicI64::new(0),
            inner: Mutex::new(StatsInner::default()),
            samples: Mutex::new(SamplesInner::default()),
            on_change: RwLock::new(None),
        }
    }
}

impl LiveStats {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_active(&self, delta: i64) {
        {
            let mut g = self.inner.lock();
            g.active = g.active.wrapping_add(delta);
        }
        self.notify_stats_changed();
    }

    pub fn add_waiting(&self, delta: i64) {
        {
            let mut g = self.inner.lock();
            g.waiting = g.waiting.wrapping_add(delta);
        }
        self.notify_stats_changed();
    }

    fn notify_stats_changed(&self) {
        let cb = self.on_change.read().clone();
        if let Some(f) = cb {
            f();
        }
    }

    pub fn set_on_change(&self, f: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self.on_change.write() = f;
    }

    pub fn reset_sample_cap(&self, cap: usize) {
        let mut s = self.samples.lock();
        s.fb_samples.clear();
        s.fb_head = 0;
        s.tp_samples.clear();
        s.tp_head = 0;
        s.sample_cap = cap;
    }

    pub fn sample_cap(&self) -> usize {
        self.samples.lock().sample_cap
    }

    pub fn add_model_usage(&self, model: &str, input: i64, cr: i64, cc: i64, out: i64) {
        if model.is_empty() || (input == 0 && cr == 0 && cc == 0 && out == 0) {
            return;
        }
        let mut g = self.inner.lock();
        let m = g.model_stats.entry(model.to_string()).or_default();
        m.input = m.input.wrapping_add(input);
        m.cache_read = m.cache_read.wrapping_add(cr);
        m.cache_creation = m.cache_creation.wrapping_add(cc);
        m.output = m.output.wrapping_add(out);
    }

    pub fn add_model_retry(&self, model: &str) {
        if model.is_empty() {
            return;
        }
        let mut g = self.inner.lock();
        let m = g.model_stats.entry(model.to_string()).or_default();
        m.retries = m.retries.wrapping_add(1);
    }

    /// Sorted by total tokens (`input + cacheRead + cacheCreation + output`) descending.
    /// Empty result corresponds to Go's `nil` slice (serialize as `null` for Go `logview` parity).
    pub fn snapshot_model_stats(&self) -> Vec<ModelUsageEntry> {
        let g = self.inner.lock();
        if g.model_stats.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<ModelUsageEntry> = g
            .model_stats
            .iter()
            .map(|(name, m)| ModelUsageEntry {
                model: name.clone(),
                cache_read: m.cache_read,
                cache_creation: m.cache_creation,
                input: m.input,
                output: m.output,
                retries: m.retries,
            })
            .collect();
        drop(g);
        out.sort_by(|a, b| {
            let ta = a
                .input
                .wrapping_add(a.cache_read)
                .wrapping_add(a.cache_creation)
                .wrapping_add(a.output);
            let tb = b
                .input
                .wrapping_add(b.cache_read)
                .wrapping_add(b.cache_creation)
                .wrapping_add(b.output);
            tb.cmp(&ta).then_with(|| a.model.cmp(&b.model))
        });
        out
    }

    pub fn push_first_byte(&self, first_byte_ms: i64) {
        let mut s = self.samples.lock();
        if s.sample_cap == 0 {
            return;
        }
        if s.fb_samples.len() < s.sample_cap {
            s.fb_samples.push(first_byte_ms);
            return;
        }
        let head = s.fb_head % s.sample_cap;
        s.fb_samples[head] = first_byte_ms;
        s.fb_head = (head + 1) % s.sample_cap;
    }

    pub fn push_throughput(&self, stream_ms: i64, output_tokens: i64) {
        let mut s = self.samples.lock();
        if s.sample_cap == 0 {
            return;
        }
        let sm = ThroughputSample {
            stream_ms,
            output_tokens,
        };
        if s.tp_samples.len() < s.sample_cap {
            s.tp_samples.push(sm);
            return;
        }
        let head = s.tp_head % s.sample_cap;
        s.tp_samples[head] = sm;
        s.tp_head = (head + 1) % s.sample_cap;
    }

    pub fn recent_latency(&self) -> (f64, f64) {
        let s = self.samples.lock();
        let mut avg_fb = 0.0;
        if !s.fb_samples.is_empty() {
            let sum_fb: i64 = s
                .fb_samples
                .iter()
                .fold(0i64, |acc, &v| acc.wrapping_add(v));
            avg_fb = (sum_fb as f64) / (s.fb_samples.len() as f64);
        }
        let mut sum_st = 0i64;
        let mut sum_out = 0i64;
        for sm in &s.tp_samples {
            sum_st = sum_st.wrapping_add(sm.stream_ms);
            sum_out = sum_out.wrapping_add(sm.output_tokens);
        }
        let tps = if sum_st > 0 {
            (sum_out as f64) / ((sum_st as f64) / 1000.0)
        } else {
            0.0
        };
        (avg_fb, tps)
    }

    /// `main.go` `clearStats` (`main.go:86-104`): zeroes token totals, model stats, bytes,
    /// status retries, and the classifier counters listed in `main.go:94-102`, then resets
    /// sample capacity. Leaves `active` and `waiting` untouched. Note Go `main.go` `clearStats`
    /// does NOT zero `ClassifierRewritesGrok` (`main.go:94-103` omits it); that exact quirk is kept.
    pub fn reset_counters(&self, sample_window: usize) {
        {
            let mut g = self.inner.lock();
            g.cache_read = 0;
            g.cache_creation = 0;
            g.input_tokens = 0;
            g.output_tokens = 0;
            g.model_stats.clear();
        }
        self.bytes_up.store(0, Ordering::SeqCst);
        self.bytes_down.store(0, Ordering::SeqCst);
        self.status_retries.store(0, Ordering::SeqCst);
        self.classifier_rewrites.store(0, Ordering::SeqCst);
        self.classifier_hits.store(0, Ordering::SeqCst);
        self.classifier_hits_cc.store(0, Ordering::SeqCst);
        self.classifier_hits_codex.store(0, Ordering::SeqCst);
        self.classifier_rewrites_cc.store(0, Ordering::SeqCst);
        self.classifier_rewrites_codex.store(0, Ordering::SeqCst);
        self.reset_sample_cap(sample_window);
    }

    /// Go `proxy` test helper `resetStats` (`main_test.go:53-72`): zeroes every stats counter
    /// including `active`, `waiting`, and `classifier_rewrites_grok`, and resets sample cap to 0.
    pub fn zero_all_for_test(&self) {
        {
            let mut g = self.inner.lock();
            g.active = 0;
            g.waiting = 0;
            g.cache_read = 0;
            g.cache_creation = 0;
            g.input_tokens = 0;
            g.output_tokens = 0;
            g.model_stats.clear();
        }
        self.bytes_up.store(0, Ordering::SeqCst);
        self.bytes_down.store(0, Ordering::SeqCst);
        self.status_retries.store(0, Ordering::SeqCst);
        self.classifier_rewrites.store(0, Ordering::SeqCst);
        self.classifier_hits.store(0, Ordering::SeqCst);
        self.classifier_hits_cc.store(0, Ordering::SeqCst);
        self.classifier_hits_codex.store(0, Ordering::SeqCst);
        self.classifier_hits_grok.store(0, Ordering::SeqCst);
        self.classifier_rewrites_cc.store(0, Ordering::SeqCst);
        self.classifier_rewrites_codex.store(0, Ordering::SeqCst);
        self.classifier_rewrites_grok.store(0, Ordering::SeqCst);
        self.reset_sample_cap(0);
    }

    pub fn snapshot(&self) -> LiveStatsSnapshot {
        let (active, waiting, cache_read, cache_creation, input_tokens, output_tokens) = {
            let g = self.inner.lock();
            (
                g.active,
                g.waiting,
                g.cache_read,
                g.cache_creation,
                g.input_tokens,
                g.output_tokens,
            )
        };
        let (avg_first_byte_ms, tps) = self.recent_latency();
        LiveStatsSnapshot {
            active,
            waiting,
            cache_read,
            cache_creation,
            input_tokens,
            output_tokens,
            bytes_up: self.bytes_up.load(Ordering::SeqCst),
            bytes_down: self.bytes_down.load(Ordering::SeqCst),
            status_retries: self.status_retries.load(Ordering::SeqCst),
            classifier_rewrites: self.classifier_rewrites.load(Ordering::SeqCst),
            classifier_hits: self.classifier_hits.load(Ordering::SeqCst),
            classifier_hits_cc: self.classifier_hits_cc.load(Ordering::SeqCst),
            classifier_hits_codex: self.classifier_hits_codex.load(Ordering::SeqCst),
            classifier_hits_grok: self.classifier_hits_grok.load(Ordering::SeqCst),
            classifier_rewrites_cc: self.classifier_rewrites_cc.load(Ordering::SeqCst),
            classifier_rewrites_codex: self.classifier_rewrites_codex.load(Ordering::SeqCst),
            classifier_rewrites_grok: self.classifier_rewrites_grok.load(Ordering::SeqCst),
            avg_first_byte_ms,
            tps,
            model_stats: self.snapshot_model_stats(),
        }
    }

    pub fn with_inner<R>(&self, f: impl FnOnce(&StatsInner) -> R) -> R {
        let g = self.inner.lock();
        f(&g)
    }

    pub fn with_inner_mut<R>(&self, f: impl FnOnce(&mut StatsInner) -> R) -> R {
        let mut g = self.inner.lock();
        f(&mut g)
    }

    pub fn active_waiting(&self) -> (i64, i64) {
        let g = self.inner.lock();
        (g.active, g.waiting)
    }

    pub fn add_token_totals(&self, input: i64, cr: i64, cc: i64, out: i64) {
        let mut g = self.inner.lock();
        g.input_tokens = g.input_tokens.wrapping_add(input);
        g.cache_read = g.cache_read.wrapping_add(cr);
        g.cache_creation = g.cache_creation.wrapping_add(cc);
        g.output_tokens = g.output_tokens.wrapping_add(out);
    }
}

pub fn human_num(n: i64) -> String {
    let n = if n < 0 { 0 } else { n };
    if n < 1000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{:.1}k", (n as f64) / 1000.0)
    } else {
        format!("{:.2}M", (n as f64) / 1_000_000.0)
    }
}

fn compact_num(n: i64) -> String {
    if n >= 999_500 {
        format!("{:.1}M", (n as f64) / 1_000_000.0)
    } else if n >= 9_950 {
        format!("{:.0}k", (n as f64) / 1_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", (n as f64) / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn compact_result(input: i64, cr: i64, cc: i64, out: i64) -> (String, String) {
    let total = input.wrapping_add(cr).wrapping_add(cc);
    if total <= 0 || out <= 0 {
        return (String::new(), String::new());
    }
    let mut saved = 1.0 - ((out as f64) / (total as f64));
    if saved < 0.0 {
        saved = 0.0;
    }
    let pct = format!("{}%", ((saved * 100.0).round() as i64));
    let detail = format!("{}->{}, {}", compact_num(total), compact_num(out), pct);
    (pct, detail)
}

pub fn fmt_tokens(input: i64, in_seen: bool, out: i64, out_seen: bool) -> String {
    if !in_seen && !out_seen {
        return "-".to_string();
    }
    let left = if in_seen {
        compact_num(input)
    } else {
        "-".to_string()
    };
    let right = if out_seen {
        compact_num(out)
    } else {
        "-".to_string()
    };
    format!("{left}/{right}")
}

pub fn human_bytes(n: i64) -> String {
    let n = if n < 0 { 0 } else { n };
    if n < 1024 {
        format!("{n}B")
    } else if n < 1024 * 1024 {
        format!("{:.1}KB", (n as f64) / 1024.0)
    } else {
        format!("{:.2}MB", (n as f64) / (1024.0 * 1024.0))
    }
}

pub fn cache_hit_rate(cr: i64, input: i64, cc: i64) -> String {
    let denom = input.wrapping_add(cr).wrapping_add(cc);
    if denom == 0 {
        return "-".to_string();
    }
    format!("{:.1}%", (cr as f64) * 100.0 / (denom as f64))
}

pub fn fmt_ms(ms: i64) -> String {
    if ms <= 0 {
        return "-".to_string();
    }
    format!("{:.2}s", (ms as f64) / 1000.0)
}

pub fn fmt_first_byte(ms: i64) -> String {
    fmt_ms(ms)
}

pub fn fmt_tps(tps: f64) -> String {
    if tps <= 0.0 {
        return "-".to_string();
    }
    format!("{tps:.1}")
}
