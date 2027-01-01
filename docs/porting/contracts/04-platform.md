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

## 4. `p429-platform` (`crates/platform/src/{lib,lang,netguard,proxycheck,startup}.rs`) — zero internal crate deps

```rust
pub fn is_local_remote(remote_addr: &str) -> bool { unimplemented!() } // SplitHostPort ok AND (host=="127.0.0.1"|"::1"|"localhost"|starts_with("127."))
pub fn is_local_axum(connect: Option<&axum::extract::ConnectInfo<std::net::SocketAddr>>) -> bool { unimplemented!() } // None -> false; is_local_remote(&addr.to_string()) for Some
pub fn no_proxy_covers_loopback(v: &str) -> bool { unimplemented!() } // comma split, trim, case-sensitive match {127.0.0.1,localhost,::1,*}
pub fn proxy_override_covers_loopback(v: &str) -> bool { unimplemented!() } // semicolon split, trim, case-sensitive match in {"127.0.0.1", "localhost", "::1", "*", "<-loopback>"} (verified proxycheck.go:219)
pub fn scutil_proxy_enabled(out: &str) -> (bool, String) { unimplemented!() }
pub fn reg_query_value_data(out: &str, name: &str) -> String { unimplemented!() }
pub fn detect_lang_from_locale(locale: &str) -> &'static str { unimplemented!() } // lower(trim).starts_with("zh") -> "zh" else "en"
pub fn detect_lang_from_env(lookup: impl Fn(&str) -> Option<String>) -> &'static str { unimplemented!() } // LC_ALL, LC_MESSAGES, LANG: first non-blank decides zh/en, never continue after non-zh!

pub trait SystemProbe: Send + Sync {
    fn os_name(&self) -> &'static str; // "windows" | "darwin" | "linux" (injected so all OS branches unit-test on Windows)
    fn env(&self, key: &str) -> String; fn user_env_no_proxy(&self) -> String; fn machine_env_no_proxy(&self) -> String; fn proxy_override(&self) -> String;
    fn windows_proxy_server(&self) -> Option<String>; // Some(desc) iff ProxyEnable=="0x1" && ProxyServer!=""
    fn scutil_proxy(&self) -> String; fn launchd_env(&self, name: &str) -> String;
}

pub struct PlatformState {
    ui_lang: RwLock<String>, hijack_risk: std::sync::atomic::AtomicBool,
    hijack_detail: RwLock<String>, hijack_dismissed: std::sync::atomic::AtomicBool,
}
impl Default for PlatformState { fn default() -> Self { unimplemented!() } } // ui_lang "en", flags false
impl PlatformState {
    pub fn new() -> Self { unimplemented!() }
    pub fn apply_ui_lang(&self, cfg_lang: &str) { unimplemented!() } // "zh"|"en" else detect_system_lang_os()
    pub fn current_ui_lang(&self) -> String { unimplemented!() }
    pub fn proxy_hijack_risk(&self) -> bool { unimplemented!() }
    pub fn proxy_hijack_detail(&self) -> String { unimplemented!() }
    pub fn proxy_hijack_dismissed(&self) -> bool { unimplemented!() }
    pub fn dismiss_proxy_hijack(&self) { unimplemented!() }
    pub fn detect_hijack_risk_with(&self, responses_listen: &str, probe: &dyn SystemProbe) -> (bool, String) { unimplemented!() } // pure given probe; port exact 3-OS branch order
    pub async fn watch_proxy_hijack(&self, responses_listen: impl Fn() -> String + Send + 'static, probe: Arc<dyn SystemProbe>, cancel: tokio_util::sync::CancellationToken) { unimplemented!() } // 30s tick, logs transitions
}
pub fn detect_system_lang_os() -> &'static str { unimplemented!() } // cfg windows: winreg HKCU\Control Panel\International LocaleName -> detect_lang_from_locale; macOS: defaults; other: detect_lang_from_env
pub struct OsSystemProbe; impl SystemProbe for OsSystemProbe { /* real read-only reg/scutil/launchctl/env probes via std::process::Command with CREATE_NO_WINDOW (0x08000000) on Windows */ }
pub fn report_startup_failure(message: &str) { unimplemented!() } // cfg(windows): MessageBoxW MB_OK|MB_ICONERROR|MB_TOPMOST|MB_SETFOREGROUND; other: eprintln
```
Note `p429-platform` uses `tokio` and `tokio-util` (`rt`) and on Windows `winreg = "0.52"` + `windows-sys` (`Win32_Foundation`, `Win32_UI_WindowsAndMessaging`). Pure functions have no `#[cfg]` gates.



## Historical platform notes (non-binding — current `crates/platform/src` wins)

- `PlatformState` also supports an injectable language detector closure (`detector: RwLock<Arc<dyn Fn() -> String + Send + Sync>>`, default `Arc::new(|| detect_system_lang_os())`, constructor `pub fn with_lang_detector(f: impl Fn() -> String + Send + Sync + 'static) -> Self`) used by `apply_ui_lang` for non-explicit cfg_lang, so parallel tests never depend on host Windows locale.
- `scutil_proxy_enabled` exact (`proxycheck.go:151`): `HTTPEnable : 1` or `HTTPSEnable : 1` sets `enabled=true` (SOCKSEnable does NOT!); `HTTPProxy : ` and `HTTPPort : ` prefix capture host/port; `desc = host` or `host:port` when both non-empty.
- `reg_query_value_data` exact (`proxycheck.go:208`): for each line split on `\n`, whitespace-split fields `f`; if `f.len() >= 3 && f[0] == name`, return `f[f.len()-1]` (LAST token, not join of rest); else `""`.
- `no_proxy_covers_loopback` exact: `,`-split, trim, case-sensitive match in `{"127.0.0.1", "localhost", "::1", "*"}`.
- `is_local_remote`: Go `net.SplitHostPort` semantics: strip port after last `:` when valid bracket/hostport (`127.0.0.1:1234` -> host `127.0.0.1`; `[::1]:1234` -> host `::1`; bare `127.0.0.1` without port -> `false` like Go SplitHostPort error! `is_local_remote("127.0.0.1:1234") == true`, `is_local_remote("10.0.0.1:1234") == false`, `is_local_remote("") == false`).
- `detect_lang_from_env`: read `lang_other.go` in Go to confirm exact env precedence (LC_ALL, LC_MESSAGES, LANG or LANG etc.) and `lang_darwin.go` for macOS `defaults read NSGlobalDomain AppleLocale` / `AppleLanguages` behavior — read the real files `internal/platform/lang_other.go` and `lang_darwin.go` and `proxycheck.go` lines 1-130 for `detectHijackRisk` exact branch order, details strings, and `detectHijackRisk` behavior when `responses_listen == ""`.
- Golden file `golden/platform__pure.jsonl` (65 rows): `kind` in `no_proxy`, `proxy_override`, `scutil` (`enabled`, `detail`), `reg` (`name`, `out` — note on `kind=="hijack_os"` rows skip OS-dependent `detectHijackRisk` since Go ran it on Windows host with real registry; test `detect_hijack_risk_with` via `SystemProbe` mock instead and assert deterministic pure parsers on all non-`hijack_os` rows).
- Port all 9 top-level Go tests in `internal/platform` (and their `go_subtests` from `manifest.json`) and write `tools/coverage/maps/platform.json` covering all `internal/platform::*` test entries.
