//! Per-instance configuration state and file-state helpers (`internal/config/state.go`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use arc_swap::ArcSwapOption;
use parking_lot::RwLock;

use crate::types::Config;

pub const CONFIG_EXAMPLE_BYTES: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/config.example.json"
));

#[allow(non_upper_case_globals)]
pub const ConfigExampleBytes: &[u8] = CONFIG_EXAMPLE_BYTES;

pub const PROGRAM_SETTINGS_FILE: &str = "program-settings.txt";
#[allow(non_upper_case_globals)]
pub const ProgramSettingsFile: &str = PROGRAM_SETTINGS_FILE;
pub const ACTIVE_CONFIG_STATE_FILE: &str = "active-config.txt";

pub fn config_example_bytes() -> &'static [u8] {
    CONFIG_EXAMPLE_BYTES
}

fn dir_of(p: &Path) -> PathBuf {
    match p.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

pub fn list_config_files_in(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".json") || name == "config.example.json" {
            continue;
        }
        files.push(name);
    }
    files.sort();
    files
}

pub fn read_active_config_state_in(dir: &Path) -> String {
    let state_path = dir.join(ACTIVE_CONFIG_STATE_FILE);
    let Ok(data) = std::fs::read(&state_path) else {
        return String::new();
    };
    let name = String::from_utf8_lossy(&data).trim().to_string();
    if name.is_empty() {
        return String::new();
    }
    let full = dir.join(name);
    if std::fs::metadata(&full).is_err() {
        return String::new();
    }
    full.to_string_lossy().into_owned()
}

pub fn write_active_config_state_in(path: &Path) -> Result<(), std::io::Error> {
    let dir = dir_of(path);
    let state_path = dir.join(ACTIVE_CONFIG_STATE_FILE);
    let base = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    std::fs::write(&state_path, base.as_bytes())
}

pub fn read_program_setting_in(path: &Path, key: &str) -> String {
    let Ok(data) = std::fs::read(path) else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&data);
    for line in text.split('\n') {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == key {
                return v.trim().to_string();
            }
        }
    }
    String::new()
}

/// Sets (non-empty value) or deletes (empty value) a key in the program-settings file at `path`,
/// preserving other lines byte-for-byte with LF endings and Go's exact trailing-newline rules.
pub fn write_program_setting_in(path: &Path, key: &str, value: &str) -> Result<(), std::io::Error> {
    let data = std::fs::read(path).unwrap_or_default();
    let normalized = String::from_utf8_lossy(&data).replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 2);
    let mut replaced = false;
    for line in lines {
        let trimmed = line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            if let Some((k, _)) = trimmed.split_once('=') {
                if k.trim() == key {
                    replaced = true;
                    if !value.is_empty() {
                        out.push(format!("{key}={value}"));
                    }
                    continue;
                }
            }
        }
        out.push(line.to_string());
    }
    if !replaced && !value.is_empty() {
        while out.last().map(|s| s.is_empty()).unwrap_or(false) {
            out.pop();
        }
        out.push(format!("{key}={value}"));
        out.push(String::new());
    }
    std::fs::write(path, out.join("\n").as_bytes())
}

/// Hermetic equivalent of Go `ResolveConfigPath` with explicit `cwd` and `user_config_dir`.
/// Priority: explicit `flag_path` > existing `<cwd>/config.json` > `<user_config_dir>/proxy429/`.
/// Within the chosen directory: `active-config.txt` target (if it exists) > first sorted `*.json`
/// (excluding `config.example.json`) > first-run template written to `<dir>/config.json` (user dir only).
/// When `cwd` is used, returned paths are anchored under `cwd` so tests and callers never touch process cwd.
pub fn resolve_config_path_in(
    flag_path: &str,
    cwd: &Path,
    user_config_dir: Option<&Path>,
) -> PathBuf {
    if !flag_path.is_empty() {
        return PathBuf::from(flag_path);
    }
    let cwd_config = cwd.join("config.json");
    let (dir, default_path, in_cwd) = if std::fs::metadata(&cwd_config).is_ok() {
        (cwd.to_path_buf(), cwd_config, true)
    } else {
        match user_config_dir {
            Some(ud) if !ud.as_os_str().is_empty() => {
                let dir = ud.join("proxy429");
                let dp = dir.join("config.json");
                (dir, dp, false)
            }
            _ => return PathBuf::from("config.json"),
        }
    };

    let active = read_active_config_state_in(&dir);
    if !active.is_empty() {
        return PathBuf::from(active);
    }
    let files = list_config_files_in(&dir);
    if let Some(first) = files.first() {
        return dir.join(first);
    }
    if !in_cwd {
        if std::fs::create_dir_all(&dir).is_ok() {
            if std::fs::write(&default_path, CONFIG_EXAMPLE_BYTES).is_ok() {
                log::info!(
                    "[config] first run; default config created: {}",
                    default_path.display()
                );
            }
        }
    }
    default_path
}

/// Non-hermetic wrapper matching Go `ResolveConfigPath` for real startup in `proxy`
/// (uses process current directory and `dirs::config_dir()`).
pub fn resolve_config_path(flag_path: &str) -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    resolve_config_path_in(flag_path, &cwd, dirs::config_dir().as_deref())
}

pub struct ConfigState {
    current: ArcSwapOption<Config>,
    path: RwLock<PathBuf>,
    warnings: RwLock<Vec<String>>,
    load_error: RwLock<String>,
}

impl Default for ConfigState {
    fn default() -> Self {
        Self::new()
    }
}

impl ConfigState {
    pub fn new() -> Self {
        Self {
            current: ArcSwapOption::new(None),
            path: RwLock::new(PathBuf::new()),
            warnings: RwLock::new(Vec::new()),
            load_error: RwLock::new(String::new()),
        }
    }

    pub fn current(&self) -> Option<Arc<Config>> {
        self.current.load_full()
    }

    pub fn store(&self, c: Config) {
        self.store_arc(Arc::new(c));
    }

    pub fn store_arc(&self, c: Arc<Config>) {
        self.current.store(Some(c));
    }

    pub fn set_current_path(&self, p: impl Into<PathBuf>) {
        *self.path.write() = p.into();
    }

    pub fn current_config_path(&self) -> PathBuf {
        self.path.read().clone()
    }

    pub fn rename_current_path(&self, old_full: &Path, new_full: &Path) -> bool {
        let mut p = self.path.write();
        if p.as_path() != old_full {
            return false;
        }
        *p = new_full.to_path_buf();
        true
    }

    pub fn list_config_files(&self) -> Vec<String> {
        list_config_files_in(&dir_of(&self.current_config_path()))
    }

    pub fn read_active_config_state(&self) -> String {
        read_active_config_state_in(&dir_of(&self.current_config_path()))
    }

    pub fn write_active_config_state(&self, path: &Path) {
        if let Err(e) = write_active_config_state_in(path) {
            log::warn!("[config] failed to write state file: {e}");
        }
    }

    pub fn program_settings_path(&self) -> PathBuf {
        dir_of(&self.current_config_path()).join(PROGRAM_SETTINGS_FILE)
    }

    pub fn read_program_setting(&self, key: &str) -> String {
        read_program_setting_in(&self.program_settings_path(), key)
    }

    pub fn write_program_setting(&self, key: &str, value: &str) -> Result<(), std::io::Error> {
        write_program_setting_in(&self.program_settings_path(), key, value)
    }

    pub fn set_config_warnings(&self, keys: Vec<String>) {
        *self.warnings.write() = keys;
    }

    pub fn get_config_warnings(&self) -> Vec<String> {
        self.warnings.read().clone()
    }

    pub fn set_config_load_error(&self, msg: &str) {
        *self.load_error.write() = msg.to_string();
    }

    pub fn config_load_error(&self) -> String {
        self.load_error.read().clone()
    }
}
