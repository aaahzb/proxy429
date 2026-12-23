//! Golden differential test for `golden/platform__pure.jsonl` (65 records).

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use p429_platform::{
    no_proxy_covers_loopback, proxy_override_covers_loopback, reg_query_value_data,
    scutil_proxy_enabled, PlatformState, SystemProbe,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Deterministic mock `SystemProbe` for `hijack_os` rows so golden comparisons run
/// identically on Windows, macOS, and Linux without touching host proxy settings.
struct HijackMockProbe {
    os: &'static str,
    windows_server: Option<String>,
    scutil_out: String,
    no_proxy: String,
}

impl SystemProbe for HijackMockProbe {
    fn os_name(&self) -> &'static str {
        self.os
    }

    fn env(&self, key: &str) -> String {
        if key == "NO_PROXY" || key == "no_proxy" {
            self.no_proxy.clone()
        } else {
            String::new()
        }
    }

    fn user_env_no_proxy(&self) -> String {
        self.no_proxy.clone()
    }

    fn machine_env_no_proxy(&self) -> String {
        String::new()
    }

    fn proxy_override(&self) -> String {
        String::new()
    }

    fn windows_proxy_server(&self) -> Option<String> {
        self.windows_server.clone()
    }

    fn scutil_proxy(&self) -> String {
        self.scutil_out.clone()
    }

    fn launchd_env(&self, _name: &str) -> String {
        self.no_proxy.clone()
    }
}

fn row_input(v: &Value) -> String {
    if let Some(b64) = v.get("in_b64").and_then(|x| x.as_str()) {
        let bytes = STANDARD
            .decode(b64.as_bytes())
            .unwrap_or_else(|e| panic!("invalid in_b64 {b64:?}: {e}"));
        return String::from_utf8(bytes).expect("in_b64 decodes to UTF-8");
    }
    v.get("in")
        .and_then(|x| x.as_str())
        .unwrap_or_else(|| panic!("golden row missing string `in` / `in_b64`: {v}"))
        .to_owned()
}

fn golden_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../golden/platform__pure.jsonl")
}

#[test]
fn golden_platform_pure() {
    let path = golden_path();
    let raw =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut lines = raw.lines().filter(|l| !l.trim().is_empty());

    let state = PlatformState::with_lang_detector(|| "en".to_owned());
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut total = 0usize;
    let mut b64_rows = 0usize;

    for (idx, line) in lines.by_ref().enumerate() {
        let v: Value = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("line {} invalid JSON: {e}", idx + 1));
        if v.get("in_b64").and_then(|x| x.as_str()).is_some() {
            b64_rows += 1;
        }
        let kind = v["kind"].as_str().expect("kind string");
        *counts.entry(kind.to_owned()).or_insert(0) += 1;
        total += 1;

        match kind {
            "no_proxy" => {
                let input = row_input(&v);
                let want = v["out"].as_bool().expect("out bool");
                assert_eq!(
                    no_proxy_covers_loopback(&input),
                    want,
                    "golden row {} no_proxy in={input:?}",
                    idx + 1
                );
            }
            "proxy_override" => {
                let input = row_input(&v);
                let want = v["out"].as_bool().expect("out bool");
                assert_eq!(
                    proxy_override_covers_loopback(&input),
                    want,
                    "golden row {} proxy_override in={input:?}",
                    idx + 1
                );
            }
            "scutil" => {
                let input = row_input(&v);
                let want_enabled = v["enabled"].as_bool().expect("enabled bool");
                let want_detail = v["detail"].as_str().expect("detail string");
                let (enabled, detail) = scutil_proxy_enabled(&input);
                assert_eq!(
                    enabled,
                    want_enabled,
                    "golden row {} scutil enabled in={input:?}",
                    idx + 1
                );
                assert_eq!(
                    detail,
                    want_detail,
                    "golden row {} scutil detail in={input:?}",
                    idx + 1
                );
            }
            "reg" => {
                let input = row_input(&v);
                let name = v["name"].as_str().expect("name string");
                let want = v["out"].as_str().expect("out string");
                assert_eq!(
                    reg_query_value_data(&input, name),
                    want,
                    "golden row {} reg name={name:?} in={input:?}",
                    idx + 1
                );
            }
            "hijack_os" => {
                let listen = v["listen"].as_str().expect("listen string");
                let want_risk = v["risk"].as_bool().expect("risk bool");
                let want_detail = v["detail"].as_str().expect("detail string");

                // Baseline host recorded `risk=false, detail=""` (proxy off / no hijack on
                // non-blank listens, and gate closed on empty listen). Model that baseline
                // explicitly through SystemProbe mocks on Windows and other OS branches.
                let win_off = HijackMockProbe {
                    os: "windows",
                    windows_server: None,
                    scutil_out: String::new(),
                    no_proxy: String::new(),
                };
                assert_eq!(
                    state.detect_hijack_risk_with(listen, &win_off),
                    (want_risk, want_detail.to_owned()),
                    "golden row {} hijack_os windows mock listen={listen:?}",
                    idx + 1
                );

                let darwin_off = HijackMockProbe {
                    os: "darwin",
                    windows_server: None,
                    scutil_out: "<dictionary> {\n  HTTPEnable : 0\n}".to_owned(),
                    no_proxy: String::new(),
                };
                assert_eq!(
                    state.detect_hijack_risk_with(listen, &darwin_off),
                    (want_risk, want_detail.to_owned()),
                    "golden row {} hijack_os darwin mock listen={listen:?}",
                    idx + 1
                );

                let linux_off = HijackMockProbe {
                    os: "linux",
                    windows_server: None,
                    scutil_out: String::new(),
                    no_proxy: String::new(),
                };
                assert_eq!(
                    state.detect_hijack_risk_with(listen, &linux_off),
                    (want_risk, want_detail.to_owned()),
                    "golden row {} hijack_os linux mock listen={listen:?}",
                    idx + 1
                );

                // Sensitivity pair: an armed mock proxy with no loopback bypass MUST warn
                // on every non-blank listen and stay silent on blank listen, proving the
                // comparisons above exercise real branch logic rather than constants.
                let win_armed = HijackMockProbe {
                    os: "windows",
                    windows_server: Some("127.0.0.1:7890".to_owned()),
                    scutil_out: String::new(),
                    no_proxy: String::new(),
                };
                let (armed_risk, armed_detail) = state.detect_hijack_risk_with(listen, &win_armed);
                if listen.trim().is_empty() {
                    assert!(!armed_risk && armed_detail.is_empty(), "blank listen gated");
                } else {
                    assert!(armed_risk, "armed mock must raise risk for {listen:?}");
                    assert_eq!(armed_detail, "127.0.0.1:7890");
                }
            }
            other => panic!("unexpected golden kind {other:?} on line {}", idx + 1),
        }
    }

    assert_eq!(total, 65, "platform__pure.jsonl record count");
    assert_eq!(counts.get("no_proxy").copied(), Some(17));
    assert_eq!(counts.get("proxy_override").copied(), Some(13));
    assert_eq!(counts.get("scutil").copied(), Some(7));
    assert_eq!(counts.get("reg").copied(), Some(24));
    assert_eq!(counts.get("hijack_os").copied(), Some(4));
    assert_eq!(b64_rows, 0, "this generator uses plain `in` strings");
}
