//! Activity heatmap with 15-minute slots and `heatmap.dat` persistence
//! (`internal/recorder/heat.go`).

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const HEAT_SLOTS: usize = 192;
pub const HEAT_SLOT_SECS: i64 = 900;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeatSlot {
    #[serde(rename = "slot")]
    pub slot: i64,
    #[serde(rename = "req")]
    pub req: i64,
    #[serde(rename = "out")]
    pub out: i64,
    #[serde(rename = "in")]
    pub r#in: i64,
    #[serde(rename = "up")]
    pub up: i64,
    pub down: i64,
}

struct HeatShared {
    slots: Mutex<[HeatSlot; HEAT_SLOTS]>,
    dirty: AtomicBool,
    file_path: RwLock<Option<PathBuf>>,
}

/// Cloning `HeatMap` shares the same underlying slot array, dirty flag, and file path.
#[derive(Clone)]
pub struct HeatMap {
    shared: Arc<HeatShared>,
}

impl Default for HeatMap {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Serialize)]
struct HeatFileSer<'a> {
    v: i64,
    slots: Option<&'a [HeatSlot]>,
}

#[derive(Deserialize, Default)]
struct HeatSlotRaw {
    #[serde(default)]
    slot: Option<i64>,
    #[serde(default)]
    req: Option<i64>,
    #[serde(default)]
    out: Option<i64>,
    #[serde(default, rename = "in")]
    r#in: Option<i64>,
    #[serde(default)]
    up: Option<i64>,
    #[serde(default)]
    down: Option<i64>,
}

#[derive(Deserialize)]
struct HeatFileDe {
    #[serde(default)]
    v: Option<i64>,
    #[serde(default)]
    slots: Option<Vec<HeatSlotRaw>>,
}

fn slot_idx(slot: i64) -> usize {
    slot.rem_euclid(HEAT_SLOTS as i64) as usize
}

fn legacy_path_for(p: &Path) -> PathBuf {
    match p.parent() {
        Some(dir) => dir.join("heatmap.json"),
        None => PathBuf::from("heatmap.json"),
    }
}

impl HeatMap {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(HeatShared {
                slots: Mutex::new([HeatSlot::default(); HEAT_SLOTS]),
                dirty: AtomicBool::new(false),
                file_path: RwLock::new(None),
            }),
        }
    }

    pub fn set_file_path(&self, p: Option<PathBuf>) {
        *self.shared.file_path.write() = p.filter(|pb| !pb.as_os_str().is_empty());
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.shared.file_path.read().clone()
    }

    pub fn legacy_path(&self) -> Option<PathBuf> {
        self.path().map(|p| legacy_path_for(&p))
    }

    /// Equivalent of Go `HeatPath()` + `HeatLoad`/`HeatSave` path resolution from the active
    /// config file path: `<cfg_dir>/heatmap.dat` (`None` when `cfg_path` has no parent or is empty).
    pub fn set_from_config_path(&self, cfg_path: &Path) {
        if cfg_path.as_os_str().is_empty() {
            self.set_file_path(None);
            return;
        }
        self.set_file_path(cfg_path.parent().map(|dir| dir.join("heatmap.dat")));
    }

    pub fn add(&self, unix_secs: i64, req: i64, out: i64, r#in: i64, up: i64, down: i64) {
        let slot = unix_secs / HEAT_SLOT_SECS;
        let mut slots = self.shared.slots.lock();
        let e = &mut slots[slot_idx(slot)];
        if e.slot != slot {
            *e = HeatSlot {
                slot,
                ..HeatSlot::default()
            };
        }
        e.req = e.req.wrapping_add(req);
        e.out = e.out.wrapping_add(out);
        e.r#in = e.r#in.wrapping_add(r#in);
        e.up = e.up.wrapping_add(up);
        e.down = e.down.wrapping_add(down);
        self.shared.dirty.store(true, Ordering::SeqCst);
    }

    /// Returns `[req, out, in, up, down]` for the slot containing `unix_secs`.
    pub fn at(&self, unix_secs: i64) -> [i64; 5] {
        let slot = unix_secs / HEAT_SLOT_SECS;
        let slots = self.shared.slots.lock();
        let e = &slots[slot_idx(slot)];
        if e.slot == slot {
            [e.req, e.out, e.r#in, e.up, e.down]
        } else {
            [0; 5]
        }
    }

    /// Returns `(base, 192 slots oldest-first)` where `base = now_unix / 900 - 191`.
    pub fn snapshot(&self, now_unix: i64) -> (i64, Vec<[i64; 5]>) {
        let cur = now_unix / HEAT_SLOT_SECS;
        let base = cur - HEAT_SLOTS as i64 + 1;
        let slots = self.shared.slots.lock();
        let mut out = vec![[0i64; 5]; HEAT_SLOTS];
        for (i, cell) in out.iter_mut().enumerate() {
            let want_slot = base + i as i64;
            let e = &slots[slot_idx(want_slot)];
            if e.slot == want_slot {
                *cell = [e.req, e.out, e.r#in, e.up, e.down];
            }
        }
        (base, out)
    }

    pub fn is_dirty(&self) -> bool {
        self.shared.dirty.load(Ordering::SeqCst)
    }

    pub fn slots_array(&self) -> [HeatSlot; HEAT_SLOTS] {
        *self.shared.slots.lock()
    }

    /// `HeatSave` (`heat.go:105`): `{"v":2,"slots":[...]}` (`"slots":null` when no non-empty slot),
    /// non-zero slots only (in physical ring array order like Go `range Heat`), removes legacy
    /// `heatmap.json` best-effort on success, no-op when no path configured. Leaves `dirty` unchanged.
    pub fn save(&self) -> std::io::Result<()> {
        let Some(p) = self.path() else {
            return Ok(());
        };
        let non_empty: Vec<HeatSlot> = {
            let slots = self.shared.slots.lock();
            slots
                .iter()
                .copied()
                .filter(|e| {
                    e.slot != 0
                        && (e.req != 0
                            || e.out != 0
                            || e.r#in != 0
                            || e.up != 0
                            || e.down != 0)
                })
                .collect()
        };
        let slots_ref = if non_empty.is_empty() {
            None
        } else {
            Some(non_empty.as_slice())
        };
        let data = serde_json::to_vec(&HeatFileSer {
            v: 2,
            slots: slots_ref,
        })
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
        std::fs::write(&p, data)?;
        let _ = std::fs::remove_file(legacy_path_for(&p));
        Ok(())
    }

    /// `HeatLoad` (`heat.go:135`): takes unix SECONDS (`cur = now_unix / 900`). Returns `Ok(())`
    /// on missing file, rename failure, read error, JSON parse error, and `v != 2` — and on all
    /// of those paths leaves existing in-memory slots untouched. Valid `v == 2` merges only slots
    /// within `[cur - 191, cur]` into the ring without clearing other existing slots.
    pub fn load(&self, now_unix: i64) -> std::io::Result<()> {
        let Some(p) = self.path() else {
            return Ok(());
        };
        let data = match std::fs::read(&p) {
            Ok(d) => d,
            Err(_) => {
                let legacy = legacy_path_for(&p);
                if std::fs::rename(&legacy, &p).is_ok() {
                    match std::fs::read(&p) {
                        Ok(d) => d,
                        Err(_) => return Ok(()),
                    }
                } else {
                    return Ok(());
                }
            }
        };
        let f: HeatFileDe = match serde_json::from_slice(&data) {
            Ok(f) => f,
            Err(_) => return Ok(()),
        };
        if f.v.unwrap_or(0) != 2 {
            return Ok(());
        }
        let cur = now_unix / HEAT_SLOT_SECS;
        let min_slot = cur - HEAT_SLOTS as i64 + 1;
        let mut slots = self.shared.slots.lock();
        for raw in f.slots.unwrap_or_default() {
            let e = HeatSlot {
                slot: raw.slot.unwrap_or(0),
                req: raw.req.unwrap_or(0),
                out: raw.out.unwrap_or(0),
                r#in: raw.r#in.unwrap_or(0),
                up: raw.up.unwrap_or(0),
                down: raw.down.unwrap_or(0),
            };
            if e.slot >= min_slot && e.slot <= cur {
                slots[slot_idx(e.slot)] = e;
            }
        }
        Ok(())
    }

    /// Zeroes the ring array (`main.go:110-111` `Heat = [HeatSlots]HeatSlot{}`); leaves `dirty` unchanged.
    pub fn clear(&self) {
        *self.shared.slots.lock() = [HeatSlot::default(); HEAT_SLOTS];
    }

    /// Zeroes slots and clears `dirty` for an isolated clean test fixture. Keeps `file_path`.
    pub fn reset_for_test(&self) {
        self.clear();
        self.shared.dirty.store(false, Ordering::SeqCst);
    }

    /// One `HeatSaverLoop` tick body (`heat.go:173-183`): saves if `dirty`, clears `dirty` on
    /// successful save (including a no-path save which is a no-op success, like Go). Returns
    /// true when a save succeeded for a dirty map.
    pub fn saver_tick(&self) -> bool {
        if !self.is_dirty() {
            return false;
        }
        if self.save().is_ok() {
            self.shared.dirty.store(false, Ordering::SeqCst);
            return true;
        }
        false
    }

    pub fn spawn_saver_loop(self: Arc<Self>, cancel: CancellationToken) {
        let _ = self.spawn_saver_loop_handle(cancel);
    }

    pub fn spawn_saver_loop_handle(
        self: Arc<Self>,
        cancel: CancellationToken,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(saver_loop_task(self.as_ref().clone(), cancel))
    }

    /// Same 60-second loop sharing this map's inner state, callable directly on a struct field
    /// (`rec.heat.spawn_saver_loop_shared(cancel)`).
    pub fn spawn_saver_loop_shared(&self, cancel: CancellationToken) -> tokio::task::JoinHandle<()> {
        tokio::spawn(saver_loop_task(self.clone(), cancel))
    }
}

async fn saver_loop_task(map: HeatMap, cancel: CancellationToken) {
    let mut ticker = tokio::time::interval(Duration::from_secs(60));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await;
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = ticker.tick() => {
                map.saver_tick();
            }
        }
    }
}
