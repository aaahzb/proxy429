//! Faithful ports of the 9 Go tests in `internal/platform/*_test.go`.
//! Each test uses its own `PlatformState` instance so parallel runs never share state.

use axum::extract::ConnectInfo;
use p429_platform::{
    is_local_axum, is_local_remote, no_proxy_covers_loopback, proxy_override_covers_loopback,
    reg_query_value_data, scutil_proxy_enabled, PlatformState, SystemProbe,
};
use std::net::SocketAddr;

/// Mock probe that fails loudly if any OS probe method is touched.
struct PanicProbe;

impl SystemProbe for PanicProbe {
    fn os_name(&self) -> &'static str {
        panic!("os_name must not be called when responses_listen gate rejects");
    }
    fn env(&self, _key: &str) -> String {
        panic!("env must not be called when responses_listen gate rejects");
    }
    fn user_env_no_proxy(&self) -> String {
        panic!("user_env_no_proxy must not be called when responses_listen gate rejects");
    }
    fn machine_env_no_proxy(&self) -> String {
        panic!("machine_env_no_proxy must not be called when responses_listen gate rejects");
    }
    fn proxy_override(&self) -> String {
        panic!("proxy_override must not be called when responses_listen gate rejects");
    }
    fn windows_proxy_server(&self) -> Option<String> {
        panic!("windows_proxy_server must not be called when responses_listen gate rejects");
    }
    fn scutil_proxy(&self) -> String {
        panic!("scutil_proxy must not be called when responses_listen gate rejects");
    }
    fn launchd_env(&self, _name: &str) -> String {
        panic!("launchd_env must not be called when responses_listen gate rejects");
    }
}

#[test]
fn test_apply_ui_lang_fallback() {
    // lang_test.go:6-19. Uses an isolated PlatformState; explicit values never touch OS locale.
    let state = PlatformState::new();
    state.apply_ui_lang("");
    let got = state.current_ui_lang();
    assert!(
        got == "zh" || got == "en",
        "currentUILang={got:?}, want zh 或 en"
    );
    assert_eq!(state.current_ui_lang(), got);

    state.apply_ui_lang("en");
    assert_eq!(
        state.current_ui_lang(),
        "en",
        "ApplyUILang(en) 后 currentUILang"
    );

    state.apply_ui_lang("zh");
    assert_eq!(
        state.current_ui_lang(),
        "zh",
        "ApplyUILang(zh) 后 currentUILang"
    );

    state.apply_ui_lang("");
    let got2 = state.current_ui_lang();
    assert!(
        got2 == "zh" || got2 == "en",
        "fallback after zh must be zh or en, got {got2:?}"
    );
}

#[test]
fn test_is_local_request() {
    // netguard_test.go:8-28 (all 7 table rows verbatim).
    let cases = [
        ("127.0.0.1:1234", true),
        ("127.8.9.10:80", true),
        ("[::1]:443", true),
        ("localhost:8080", true),
        ("192.0.2.1:1234", false),
        ("[2001:db8::1]:443", false),
        ("not-a-host-port", false),
    ];
    for (remote, want) in cases {
        assert_eq!(is_local_remote(remote), want, "IsLocalRequest({remote:?})");
        let addr: SocketAddr = if remote.starts_with("not-") {
            "192.0.2.1:1234".parse().unwrap()
        } else if let Ok(a) = remote.parse::<SocketAddr>() {
            a
        } else {
            "127.0.0.1:1234".parse().unwrap()
        };
        let ci = ConnectInfo(addr);
        if remote != "localhost:8080" && !remote.starts_with("not-") {
            assert_eq!(
                is_local_axum(Some(&ci)),
                want,
                "is_local_axum({remote}) via SocketAddr"
            );
        }
    }

    // Exercise is_local_axum through real axum requests built by testkit.
    let local_req = p429_testkit::local_req("GET", "/", "");
    let local_ci = local_req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .expect("local_req sets ConnectInfo");
    assert!(is_local_axum(Some(local_ci)));

    let remote_req = p429_testkit::remote_req("GET", "/", "192.0.2.1:1234", "");
    let remote_ci = remote_req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .expect("remote_req sets ConnectInfo");
    assert!(!is_local_axum(Some(remote_ci)));
    assert!(!is_local_axum(None));
}

#[test]
fn test_no_proxy_covers_loopback() {
    // proxycheck_test.go:8-28 (all 8 table rows verbatim).
    let cases = [
        ("", false),
        ("example.com", false),
        ("localhost,127.0.0.1,::1", true),
        (" 127.0.0.1 , foo.com", true),
        ("foo.com,localhost", true),
        ("*", true),
        ("127.0.0.0/8", false),
        ("10.10.0.0/16,::1", true),
    ];
    for (input, want) in cases {
        assert_eq!(
            no_proxy_covers_loopback(input),
            want,
            "noProxyCoversLoopback({input:?})"
        );
    }
}

#[test]
fn test_scutil_proxy_enabled() {
    // proxycheck_test.go:29-63 (all three fixtures and exact expected fields).
    let on = r#"<dictionary> {
  ExceptionsList : <array> {
    0 : 127.0.0.1
  }
  HTTPEnable : 1
  HTTPPort : 8118
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 8118
  HTTPSProxy : 127.0.0.1
}"#;
    let (en, desc) = scutil_proxy_enabled(on);
    assert!(
        en && desc == "127.0.0.1:8118",
        "proxy on should be true+address, got {en} {desc:?}"
    );

    let off = r#"<dictionary> {
  FTPPassive : 1
  HTTPEnable : 0
  HTTPSEnable : 0
}"#;
    let (en_off, _desc_off) = scutil_proxy_enabled(off);
    assert!(!en_off, "all off should be false");

    let socks_only = r#"<dictionary> {
  SOCKSEnable : 1
  SOCKSPort : 1080
  SOCKSProxy : 127.0.0.1
}"#;
    let (en_socks, _desc_socks) = scutil_proxy_enabled(socks_only);
    assert!(
        !en_socks,
        "SOCKS-only must not count (the one-line script only watches HTTP/HTTPS)"
    );
}

#[test]
fn test_reg_query_value_data() {
    // proxycheck_test.go:64-79 (all four assertions verbatim).
    let out = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings\r\n    ProxyEnable    REG_DWORD    0x1\r\n    ProxyServer    REG_SZ    127.0.0.1:8118\r\n";
    assert_eq!(
        reg_query_value_data(out, "ProxyEnable"),
        "0x1",
        "ProxyEnable"
    );
    assert_eq!(
        reg_query_value_data(out, "ProxyServer"),
        "127.0.0.1:8118",
        "ProxyServer"
    );
    assert_eq!(
        reg_query_value_data(out, "NoSuch"),
        "",
        "missing value should be empty"
    );
    assert_eq!(
        reg_query_value_data(
            "ERROR: The system was unable to find the specified registry key or value.",
            "NO_PROXY"
        ),
        "",
        "reg error output should be empty"
    );
}

#[test]
fn test_proxy_override_covers_loopback() {
    // proxycheck_test.go:80-98 (all 5 table rows verbatim).
    let cases = [
        ("", false),
        ("*.local;foo.com", false),
        ("127.0.0.1;*.local", true),
        ("localhost;<-loopback>", true),
        ("<-loopback>", true),
    ];
    for (input, want) in cases {
        assert_eq!(
            proxy_override_covers_loopback(input),
            want,
            "proxyOverrideCoversLoopback({input:?})"
        );
    }
}

#[test]
fn test_detect_hijack_risk_gated_without_responses_listen() {
    // proxycheck_test.go:99-106: with responses_listen unset the gate passes quietly (no probing).
    let state = PlatformState::new();
    let (risk, detail) = state.detect_hijack_risk_with("", &PanicProbe);
    assert!(!risk, "no alarm expected when responses_listen is empty");
    assert_eq!(detail, "");
    assert!(
        !state.proxy_hijack_risk(),
        "pure detect must not arm watchdog flag"
    );

    // Whitespace-only listen is also blank under Go strings.TrimSpace gate.
    for ws in ["   ", "\t", "\r\n  \t"] {
        let (r, d) = state.detect_hijack_risk_with(ws, &PanicProbe);
        assert!(
            !r && d.is_empty(),
            "whitespace listen {ws:?} must stay gated"
        );
    }
}

#[test]
fn test_proxy_hijack_dismissal_is_run_scoped() {
    // proxycheck_test.go:107-119, with per-instance run state instead of process global.
    let first_run = PlatformState::new();
    assert!(
        !first_run.proxy_hijack_dismissed(),
        "a fresh process must not report a dismissal"
    );
    first_run.dismiss_proxy_hijack();
    assert!(
        first_run.proxy_hijack_dismissed(),
        "the dismissal must be remembered for the rest of this run"
    );

    // Another fresh instance models a new app run: its dismissal starts clean, while
    // the first run's dismissal remains set for that run.
    let second_run = PlatformState::default();
    assert!(
        !second_run.proxy_hijack_dismissed(),
        "a new run starts undismissed"
    );
    assert!(
        first_run.proxy_hijack_dismissed(),
        "dismissing never leaks between instances or resets the first run"
    );
}

#[test]
fn test_proxy_hijack_detail_empty_by_default() {
    // proxycheck_test.go:120-124.
    let state = PlatformState::new();
    assert_eq!(
        state.proxy_hijack_detail(),
        "",
        "detail want empty before any verdict"
    );
    assert!(!state.proxy_hijack_risk(), "risk false before any verdict");
}
