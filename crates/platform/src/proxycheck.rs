//! Port of Go `proxycheck.go`, `probe_windows.go`, `probe_other.go`.
//!
//! Read-only loopback-hijack watchdog logic. Live probes go through `SystemProbe`.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::PlatformState;

const INTERNET_SETTINGS_KEY: &str =
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
const USER_ENV_KEY: &str = r"HKCU\Environment";
const MACHINE_ENV_KEY: &str = r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn no_proxy_covers_loopback(v: &str) -> bool {
    v.split(',')
        .any(|e| matches!(e.trim(), "127.0.0.1" | "localhost" | "::1" | "*"))
}

pub fn proxy_override_covers_loopback(v: &str) -> bool {
    v.split(';').any(|e| {
        matches!(
            e.trim(),
            "127.0.0.1" | "localhost" | "::1" | "*" | "<-loopback>"
        )
    })
}

pub fn scutil_proxy_enabled(out: &str) -> (bool, String) {
    let mut enabled = false;
    let mut host = "";
    let mut port = "";
    for raw in out.split('\n') {
        let ln = raw.trim();
        if ln == "HTTPEnable : 1" || ln == "HTTPSEnable : 1" {
            enabled = true;
        } else if let Some(rest) = ln.strip_prefix("HTTPProxy : ") {
            host = rest;
        } else if let Some(rest) = ln.strip_prefix("HTTPPort : ") {
            port = rest;
        }
    }
    let desc = if !host.is_empty() && !port.is_empty() {
        format!("{host}:{port}")
    } else {
        host.to_owned()
    };
    (enabled, desc)
}

pub fn reg_query_value_data(out: &str, name: &str) -> String {
    for ln in out.split('\n') {
        let f: Vec<&str> = ln.split_whitespace().collect();
        if f.len() >= 3 && f[0] == name {
            return f[f.len() - 1].to_owned();
        }
    }
    String::new()
}

pub(crate) fn windows_system_proxy_values(
    proxy_enable: &str,
    proxy_server: &str,
) -> Option<String> {
    if proxy_enable != "0x1" || proxy_server.is_empty() {
        return None;
    }
    Some(proxy_server.to_owned())
}

pub(crate) fn reg_query_args<'a>(key: &'a str, name: &'a str) -> [&'a str; 4] {
    ["query", key, "/v", name]
}

fn reg_query_value(key: &str, name: &str) -> String {
    match run_probe("reg", &reg_query_args(key, name)) {
        Ok(out) => reg_query_value_data(&out, name),
        Err(_) => String::new(),
    }
}

pub trait SystemProbe: Send + Sync {
    fn os_name(&self) -> &'static str;
    fn env(&self, key: &str) -> String;
    fn user_env_no_proxy(&self) -> String;
    fn machine_env_no_proxy(&self) -> String;
    fn proxy_override(&self) -> String;
    fn windows_proxy_server(&self) -> Option<String>;
    fn scutil_proxy(&self) -> String;
    fn launchd_env(&self, name: &str) -> String;
}

pub struct OsSystemProbe;

impl SystemProbe for OsSystemProbe {
    fn os_name(&self) -> &'static str {
        if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "macos") {
            "darwin"
        } else {
            "linux"
        }
    }

    fn env(&self, key: &str) -> String {
        std::env::var(key).unwrap_or_default()
    }

    fn user_env_no_proxy(&self) -> String {
        reg_query_value(USER_ENV_KEY, "NO_PROXY")
    }

    fn machine_env_no_proxy(&self) -> String {
        reg_query_value(MACHINE_ENV_KEY, "NO_PROXY")
    }

    fn proxy_override(&self) -> String {
        reg_query_value(INTERNET_SETTINGS_KEY, "ProxyOverride")
    }

    fn windows_proxy_server(&self) -> Option<String> {
        let proxy_enable = reg_query_value(INTERNET_SETTINGS_KEY, "ProxyEnable");
        if proxy_enable != "0x1" {
            return None;
        }
        let server = reg_query_value(INTERNET_SETTINGS_KEY, "ProxyServer");
        windows_system_proxy_values(&proxy_enable, &server)
    }

    fn scutil_proxy(&self) -> String {
        run_probe("scutil", &["--proxy"]).unwrap_or_default()
    }

    fn launchd_env(&self, name: &str) -> String {
        match run_probe("launchctl", &["getenv", name]) {
            Ok(out) => out.trim().to_owned(),
            Err(_) => String::new(),
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn resolve_probe_in_dirs(
    program: &str,
    path_env: Option<&std::ffi::OsStr>,
    pathext: Option<&std::ffi::OsStr>,
) -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(program);
    if p.components().count() > 1 {
        return Some(p.to_path_buf());
    }
    let path_env = path_env?;
    let exts: Vec<String> = match pathext.and_then(|s| s.to_str()) {
        Some(s) if !s.trim().is_empty() => s
            .split(';')
            .map(|e| e.trim())
            .filter(|e| !e.is_empty())
            .map(|e| {
                if e.starts_with('.') {
                    e.to_string()
                } else {
                    format!(".{e}")
                }
            })
            .collect(),
        _ => vec![".COM".into(), ".EXE".into(), ".BAT".into(), ".CMD".into()],
    };
    let has_ext = p.extension().is_some();
    for dir in std::env::split_paths(path_env) {
        if has_ext {
            let exact = dir.join(program);
            if exact.is_file() {
                return Some(exact);
            }
        }
        for ext in &exts {
            let cand = dir.join(format!("{program}{ext}"));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn probe_command(program: &str, args: &[&str]) -> Command {
    let resolved = resolve_probe_in_dirs(
        program,
        std::env::var_os("PATH").as_deref(),
        std::env::var_os("PATHEXT").as_deref(),
    );
    match resolved {
        Some(p) => {
            let is_batch = p.extension().and_then(|e| e.to_str()).map_or(false, |e| {
                e.eq_ignore_ascii_case("bat") || e.eq_ignore_ascii_case("cmd")
            });
            if is_batch {
                let comspec = std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into());
                let mut c = Command::new(comspec);
                c.arg("/c").arg(&p).args(args);
                c
            } else {
                let mut c = Command::new(&p);
                c.args(args);
                c
            }
        }
        None => {
            let mut c = Command::new(program);
            c.args(args);
            c
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn probe_command(program: &str, args: &[&str]) -> Command {
    let mut c = Command::new(program);
    c.args(args);
    c
}

pub(crate) fn run_probe(program: &str, args: &[&str]) -> std::io::Result<String> {
    let mut cmd = probe_command(program, args);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn()?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("probe stdout pipe missing"))?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        stdout.read_to_end(&mut buf).map(|_| buf)
    });

    let deadline = Instant::now() + PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.join().ok().and_then(|r| r.ok()).unwrap_or_default();
                if status.success() {
                    return Ok(String::from_utf8_lossy(&bytes).into_owned());
                }
                return Err(std::io::Error::other(format!(
                    "probe {program} failed with status {status}"
                )));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        format!("probe {program} timed out"),
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(e);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WatchTransition {
    None,
    Raised,
    Cleared,
}

#[derive(Default)]
pub(crate) struct HijackWatchdog {
    prev: bool,
}

impl HijackWatchdog {
    pub(crate) fn step(
        &mut self,
        state: &PlatformState,
        risk: bool,
        detail: String,
    ) -> WatchTransition {
        if risk {
            *state.hijack_detail.write() = detail.clone();
        }
        state.hijack_risk.store(risk, Ordering::SeqCst);
        let transition = match (risk, self.prev) {
            (true, false) => WatchTransition::Raised,
            (false, true) => WatchTransition::Cleared,
            _ => WatchTransition::None,
        };
        match transition {
            WatchTransition::Raised => log::info!(
                "[proxycheck] system proxy is on but NO_PROXY does not exclude loopback ({detail}) — proxy-following clients (e.g. Codex) will hand 127.0.0.1 requests to the proxy server (503, zero logs here); re-run the Codex one-line setup on the console Config tab to auto-repair"
            ),
            WatchTransition::Cleared => {
                log::info!("[proxycheck] loopback-hijack risk cleared");
            }
            WatchTransition::None => {}
        }
        self.prev = risk;
        transition
    }
}

impl PlatformState {
    pub fn proxy_hijack_risk(&self) -> bool {
        self.hijack_risk.load(Ordering::SeqCst)
    }

    pub fn proxy_hijack_detail(&self) -> String {
        self.hijack_detail.read().clone()
    }

    pub fn proxy_hijack_dismissed(&self) -> bool {
        self.hijack_dismissed.load(Ordering::SeqCst)
    }

    pub fn dismiss_proxy_hijack(&self) {
        self.hijack_dismissed.store(true, Ordering::SeqCst);
    }

    pub fn detect_hijack_risk_with(
        &self,
        responses_listen: &str,
        probe: &dyn SystemProbe,
    ) -> (bool, String) {
        if responses_listen.trim().is_empty() {
            return (false, String::new());
        }
        match probe.os_name() {
            "darwin" => {
                let (on, desc) = scutil_proxy_enabled(&probe.scutil_proxy());
                if !on {
                    return (false, String::new());
                }
                if no_proxy_covers_loopback(&probe.launchd_env("NO_PROXY"))
                    || no_proxy_covers_loopback(&probe.launchd_env("no_proxy"))
                {
                    return (false, String::new());
                }
                (true, desc)
            }
            "windows" => {
                let Some(desc) = probe.windows_proxy_server() else {
                    return (false, String::new());
                };
                if no_proxy_covers_loopback(&probe.env("NO_PROXY"))
                    || no_proxy_covers_loopback(&probe.env("no_proxy"))
                {
                    return (false, String::new());
                }
                if no_proxy_covers_loopback(&probe.user_env_no_proxy())
                    || no_proxy_covers_loopback(&probe.machine_env_no_proxy())
                {
                    return (false, String::new());
                }
                if proxy_override_covers_loopback(&probe.proxy_override()) {
                    return (false, String::new());
                }
                (true, desc)
            }
            _ => {
                for v in [
                    "https_proxy",
                    "HTTPS_PROXY",
                    "http_proxy",
                    "HTTP_PROXY",
                    "all_proxy",
                    "ALL_PROXY",
                ] {
                    if probe.env(v) != "" {
                        if no_proxy_covers_loopback(&probe.env("NO_PROXY"))
                            || no_proxy_covers_loopback(&probe.env("no_proxy"))
                        {
                            return (false, String::new());
                        }
                        return (true, format!("env {v}"));
                    }
                }
                (false, String::new())
            }
        }
    }

    pub async fn watch_proxy_hijack(
        &self,
        responses_listen: impl Fn() -> String + Send + 'static,
        probe: Arc<dyn SystemProbe>,
        cancel: tokio_util::sync::CancellationToken,
    ) {
        let mut watchdog = HijackWatchdog::default();
        loop {
            if cancel.is_cancelled() {
                return;
            }
            let listen = responses_listen();
            let (risk, detail) = self.detect_hijack_risk_with(&listen, probe.as_ref());
            watchdog.step(self, risk, detail);
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_system_proxy_values_require_exact_0x1_and_nonempty_server() {
        assert_eq!(
            windows_system_proxy_values("0x1", "127.0.0.1:7890"),
            Some("127.0.0.1:7890".to_owned())
        );
        assert_eq!(windows_system_proxy_values("0x0", "127.0.0.1:7890"), None);
        assert_eq!(windows_system_proxy_values("0x1", ""), None);
        assert_eq!(windows_system_proxy_values("0x01", "127.0.0.1:7890"), None);
        assert_eq!(windows_system_proxy_values("1", "127.0.0.1:7890"), None);
        assert_eq!(windows_system_proxy_values("0x1 ", "127.0.0.1:7890"), None);
    }

    #[test]
    fn reg_query_args_match_go_command_shape() {
        assert_eq!(
            reg_query_args(r"HKCU\Environment", "NO_PROXY"),
            ["query", r"HKCU\Environment", "/v", "NO_PROXY"]
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn resolve_probe_in_dirs_honors_pathext_order_and_dir_order() {
        let base = std::env::temp_dir().join(format!("p429-probe-test-{}", std::process::id()));
        let d1 = base.join("first");
        let d2 = base.join("second");
        std::fs::create_dir_all(&d1).unwrap();
        std::fs::create_dir_all(&d2).unwrap();
        std::fs::write(d2.join("reg.exe"), b"exe").unwrap();
        std::fs::write(d1.join("reg.bat"), b"@echo off\r\n").unwrap();

        let path = std::env::join_paths([&d1, &d2]).unwrap();
        let norm = |p: std::path::PathBuf| {
            p.parent()
                .unwrap()
                .to_path_buf()
                .join(p.file_name().unwrap().to_string_lossy().to_lowercase())
        };
        let hit = resolve_probe_in_dirs("reg", Some(path.as_os_str()), Some(".EXE;.BAT".as_ref()))
            .unwrap();
        assert_eq!(norm(hit), norm(d1.join("reg.bat")));

        std::fs::write(d1.join("reg.exe"), b"exe").unwrap();
        let hit2 = resolve_probe_in_dirs("reg", Some(path.as_os_str()), Some(".EXE;.BAT".as_ref()))
            .unwrap();
        assert_eq!(norm(hit2), norm(d1.join("reg.exe")));

        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn watchdog_transitions_update_state_and_preserve_go_detail_and_dismissal_rules() {
        let state = PlatformState::new();
        let mut wd = HijackWatchdog::default();

        assert!(!state.proxy_hijack_risk());
        assert_eq!(state.proxy_hijack_detail(), "");
        assert!(!state.proxy_hijack_dismissed());

        assert_eq!(wd.step(&state, false, String::new()), WatchTransition::None);
        assert!(!state.proxy_hijack_risk());

        assert_eq!(
            wd.step(&state, true, "127.0.0.1:7890".to_owned()),
            WatchTransition::Raised
        );
        assert!(state.proxy_hijack_risk());
        assert_eq!(state.proxy_hijack_detail(), "127.0.0.1:7890");

        assert_eq!(
            wd.step(&state, true, "127.0.0.1:9999".to_owned()),
            WatchTransition::None
        );
        assert!(state.proxy_hijack_risk());
        assert_eq!(state.proxy_hijack_detail(), "127.0.0.1:9999");

        state.dismiss_proxy_hijack();

        assert_eq!(
            wd.step(&state, false, String::new()),
            WatchTransition::Cleared
        );
        assert!(!state.proxy_hijack_risk());
        assert_eq!(state.proxy_hijack_detail(), "127.0.0.1:9999");
        assert!(state.proxy_hijack_dismissed());

        assert_eq!(wd.step(&state, false, String::new()), WatchTransition::None);
        assert!(!state.proxy_hijack_risk());
        assert_eq!(state.proxy_hijack_detail(), "127.0.0.1:9999");
        assert!(state.proxy_hijack_dismissed());

        assert_eq!(
            wd.step(&state, true, "10.0.0.2:8080".to_owned()),
            WatchTransition::Raised
        );
        assert!(state.proxy_hijack_risk());
        assert_eq!(state.proxy_hijack_detail(), "10.0.0.2:8080");
        assert!(state.proxy_hijack_dismissed());
    }
}
