//! Observed cache-lifetime measurement (`internal/recorder/cacheobs.go`).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::SystemTime;

use crate::stats::system_time_diff_ns;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum CacheObsKind {
    #[default]
    None = 0,
    Alive = 1,
    Dead = 2,
}

impl CacheObsKind {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::Alive,
            2 => Self::Dead,
            _ => Self::None,
        }
    }

    pub fn as_i32(self) -> i32 {
        self as i32
    }
}

pub const OBS_NONE: i32 = 0;
pub const OBS_ALIVE: i32 = 1;
pub const OBS_DEAD: i32 = 2;

pub const CACHE_OBS_MIN_TOKENS: i64 = 1024;
pub const CACHE_OBS_MAX_KEY_LEN: usize = 512;
const CACHE_ALIVE_HIT_RATE: f64 = 0.95;
const CACHE_DEAD_HIT_RATE: f64 = 0.50;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CacheObsEntry {
    pub alive_max_ns: i64,
    pub dead_min_ns: i64,
    pub samples: i64,
    pub alive_at: Option<SystemTime>,
    pub dead_at: Option<SystemTime>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheObsRow {
    #[serde(rename = "url")]
    pub url: String,
    #[serde(rename = "model")]
    pub model: String,
    #[serde(rename = "alive")]
    pub alive: String,
    #[serde(rename = "dead")]
    pub dead: String,
    #[serde(rename = "samples")]
    pub samples: i64,
    #[serde(rename = "aliveAge")]
    pub alive_age: String,
    #[serde(rename = "deadAge")]
    pub dead_age: String,
}

/// `ClassifyCacheObservation` (`cacheobs.go:56`): returns `(kind_i32, interval_ns)` with
/// `kind_i32` in `{0=ObsNone, 1=ObsAlive, 2=ObsDead}`; `(0, 0)` for `ObsNone`.
pub fn classify_cache_observation(
    prev_cr: i64,
    cur_cr: i64,
    cur_in: i64,
    cur_cc: i64,
    interval_ns: i64,
) -> (i32, i64) {
    let total = cur_in.wrapping_add(cur_cr).wrapping_add(cur_cc);
    if interval_ns <= 0 || total < CACHE_OBS_MIN_TOKENS {
        return (0, 0);
    }
    let hit_rate = (cur_cr as f64) / (total as f64);
    if prev_cr > 0 && hit_rate < CACHE_DEAD_HIT_RATE {
        return (CacheObsKind::Dead as i32, interval_ns);
    }
    if hit_rate >= CACHE_ALIVE_HIT_RATE {
        return (CacheObsKind::Alive as i32, interval_ns);
    }
    (0, 0)
}

pub(crate) fn record_cache_obs_into(
    map: &mut BTreeMap<String, CacheObsEntry>,
    key: &str,
    kind: CacheObsKind,
    interval_ns: i64,
    now: SystemTime,
) {
    let e = map.entry(key.to_string()).or_default();
    if kind == CacheObsKind::Alive {
        if interval_ns > e.alive_max_ns {
            e.alive_max_ns = interval_ns;
            e.alive_at = Some(now);
        }
        if e.dead_min_ns > 0 && e.dead_min_ns <= e.alive_max_ns {
            e.dead_min_ns = 0;
            e.dead_at = None;
            e.samples = 0;
        }
    }
    if kind == CacheObsKind::Dead {
        if e.dead_min_ns == 0 || interval_ns < e.dead_min_ns {
            e.dead_min_ns = interval_ns;
            e.dead_at = Some(now);
        }
        if e.alive_max_ns >= e.dead_min_ns {
            e.alive_max_ns = 0;
            e.alive_at = None;
            e.samples = 0;
        }
    }
    e.samples = e.samples.wrapping_add(1);
}

/// `ObsKeyOf` (`cacheobs.go:111`): `""` when either part is empty, else `conv_id|upstream_key`
/// cut to at most 512 bytes.
pub fn obs_key_of(conv_id: &str, upstream_key: &str) -> String {
    if conv_id.is_empty() || upstream_key.is_empty() {
        return String::new();
    }
    let k = format!("{conv_id}|{upstream_key}");
    if k.len() > CACHE_OBS_MAX_KEY_LEN {
        String::from_utf8_lossy(&k.as_bytes()[..CACHE_OBS_MAX_KEY_LEN]).into_owned()
    } else {
        k
    }
}

/// `ConvKeyOf` (`flight.go:840`): `""` when `conv_id` is empty, else `conv_id|conv_anchor`.
pub fn conv_key_of(conv_id: &str, conv_anchor: &str) -> String {
    if conv_id.is_empty() {
        String::new()
    } else {
        format!("{conv_id}|{conv_anchor}")
    }
}

/// `FmtCacheAge` (`cacheobs.go:175`): `m:ss`, or `h:mm:ss` when `h > 0`. Input in nanoseconds.
pub fn fmt_cache_age(d_ns: i64) -> String {
    let s = d_ns / 1_000_000_000;
    if s / 3600 > 0 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// `fmtObsDur` (`cacheobs.go:183`): zero-padded `mm:ss` below 1h, `h:mm:ss` from 1h up.
pub fn fmt_obs_dur(d_ns: i64) -> String {
    let s = d_ns / 1_000_000_000;
    if s >= 3600 {
        fmt_cache_age(d_ns)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

pub(crate) fn snapshot_cache_obs_rows(
    map: &BTreeMap<String, CacheObsEntry>,
    now: SystemTime,
) -> Vec<CacheObsRow> {
    if map.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(map.len());
    for (key, e) in map {
        let (url_part, model_part) = match key.split_once('|') {
            Some((b, a)) => (b, a),
            None => (key.as_str(), ""),
        };
        let url_part = url_part.strip_prefix("https://").unwrap_or(url_part);
        let url_part = url_part.strip_prefix("http://").unwrap_or(url_part);
        let mut row = CacheObsRow {
            url: url_part.to_string(),
            model: model_part.to_string(),
            alive: String::new(),
            dead: String::new(),
            samples: e.samples,
            alive_age: String::new(),
            dead_age: String::new(),
        };
        if e.alive_max_ns > 0 {
            row.alive = fmt_obs_dur(e.alive_max_ns);
            if let Some(at) = e.alive_at {
                row.alive_age = fmt_cache_age(system_time_diff_ns(now, at));
            }
        }
        if e.dead_min_ns > 0 {
            row.dead = fmt_obs_dur(e.dead_min_ns);
            if let Some(at) = e.dead_at {
                row.dead_age = fmt_cache_age(system_time_diff_ns(now, at));
            }
        }
        out.push(row);
    }
    out.sort_by(|a, b| a.url.cmp(&b.url).then_with(|| a.model.cmp(&b.model)));
    out
}
