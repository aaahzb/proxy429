//! Cross-OS behavioral tests for `p429-platform` using mock `SystemProbe` implementations.

use axum::extract::ConnectInfo;
use p429_platform::{
    detect_lang_from_env, detect_lang_from_locale, detect_system_lang_os, is_local_axum,
    is_local_remote, no_proxy_covers_loopback, proxy_override_covers_loopback,
    reg_query_value_data, scutil_proxy_enabled, OsSystemProbe, PlatformState, SystemProbe,
};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct MockProbe {
    os: &'static str,
    envs: HashMap<String, String>,
    user_no_proxy: String,
    machine_no_proxy: String,
    proxy_override: String,
    windows_server: Option<String>,
    scutil: String,
    launchd: HashMap<String, String>,
    calls: Mutex<Vec<String>>,
}

impl MockProbe {
    fn new(os: &'static str) -> Self {
        Self {
            os,
            ..Self::default()
        }
    }

    fn env(mut self, k: &str, v: &str) -> Self {
        self.envs.insert(k.to_owned(), v.to_owned());
        self
    }

    fn launchd(mut self, k: &str, v: &str) -> Self {
        self.launchd.insert(k.to_owned(), v.to_owned());
        self
    }

    fn windows_proxy(mut self, server: &str) -> Self {
        self.windows_server = Some(server.to_owned());
        self
    }

    fn scutil(mut self, out: &str) -> Self {
        self.scutil = out.to_owned();
        self
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl SystemProbe for MockProbe {
    fn os_name(&self) -> &'static str {
        self.os
    }

    fn env(&self, key: &str) -> String {
        self.calls.lock().unwrap().push(format!("env:{key}"));
        self.envs.get(key).cloned().unwrap_or_default()
    }

    fn user_env_no_proxy(&self) -> String {
        self.calls
            .lock()
            .unwrap()
            .push("user_env_no_proxy".to_owned());
        self.user_no_proxy.clone()
    }

    fn machine_env_no_proxy(&self) -> String {
        self.calls
            .lock()
            .unwrap()
            .push("machine_env_no_proxy".to_owned());
        self.machine_no_proxy.clone()
    }

    fn proxy_override(&self) -> String {
        self.calls.lock().unwrap().push("proxy_override".to_owned());
        self.proxy_override.clone()
    }

    fn windows_proxy_server(&self) -> Option<String> {
        self.calls
            .lock()
            .unwrap()
            .push("windows_proxy_server".to_owned());
        self.windows_server.clone()
    }

    fn scutil_proxy(&self) -> String {
        self.calls.lock().unwrap().push("scutil_proxy".to_owned());
        self.scutil.clone()
    }

    fn launchd_env(&self, name: &str) -> String {
        self.calls
            .lock()
            .unwrap()
            .push(format!("launchd_env:{name}"));
        self.launchd.get(name).cloned().unwrap_or_default()
    }
}

#[test]
fn is_local_remote_matches_go_split_host_port_edges() {
    let cases = [
        ("", false),
        ("127.0.0.1", false),       // bare host without port fails SplitHostPort
        ("localhost", false),       // bare localhost without port fails SplitHostPort
        ("127.0.0.1:", true),       // Go SplitHostPort permits empty port string
        ("localhost:", true),       // empty port permitted
        (":8080", false),           // empty host
        ("[::1]:", true),           // empty port on bracketed v6
        ("::1", false),             // unbracketed colons -> tooManyColons
        ("::1:80", false),          // unbracketed IPv6 -> tooManyColons
        ("[::1", false),            // missing ']'
        ("[::1]", false),           // bracketed host without ':port'
        ("[::1]80", false),         // ']' not followed by ':'
        ("[::1]foo:80", false),     // extra chars between ']' and last ':'
        ("[::1]:80:90", false),     // colon after first ']:' -> tooManyColons
        ("127.0.0.1:80:90", false), // unbracketed extra colon in host
        ("127.0.0.1:abc", true),    // SplitHostPort does not validate numeric port
        ("127.0.0.1:99999", true),  // SplitHostPort does not bound port number
        ("LOCALHOST:8080", false),  // host comparison is case-sensitive in Go
        ("Localhost:8080", false),  // mixed case also rejected
        ("127.:80", true),          // HasPrefix(host, "127.") semantics
        ("127.x:80", true),         // HasPrefix(host, "127.") semantics
        ("12.0.0.1:80", false),     // not 127. prefix
        ("[fe80::1%lo0]:80", false), // scoped IPv6 not equal to ::1
        ("[::1%eth0]:80", false),   // scoped ::1 zone string not equal to "::1"
        ("foo[bar:80", false),      // unexpected '[' in address
        ("foo]bar:80", false),      // unexpected ']' in address
        ("[127.0.0.1]:80", true),   // SplitHostPort strips brackets -> host "127.0.0.1"
    ];
    for (remote, want) in cases {
        assert_eq!(is_local_remote(remote), want, "is_local_remote({remote:?})");
    }
}

#[test]
fn is_local_axum_handles_connect_info_variants() {
    assert!(!is_local_axum(None));

    let addrs = [
        ("127.0.0.1:1234", true),
        ("127.200.3.4:65535", true),
        ("192.168.0.1:8080", false),
        ("0.0.0.0:8080", false),
    ];
    for (s, want) in addrs {
        let addr: SocketAddr = s.parse().unwrap();
        assert_eq!(is_local_axum(Some(&ConnectInfo(addr))), want, "v4 {s}");
    }

    let v6_local = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 443);
    assert!(is_local_axum(Some(&ConnectInfo(v6_local))));

    let v6_other = SocketAddr::new(
        IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)),
        443,
    );
    assert!(!is_local_axum(Some(&ConnectInfo(v6_other))));

    let v4_via_ip = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    assert!(is_local_axum(Some(&ConnectInfo(v4_via_ip))));

    let unspecified_v6 = SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 80);
    assert!(!is_local_axum(Some(&ConnectInfo(unspecified_v6))));
}

#[test]
fn no_proxy_covers_loopback_case_and_delimiter_strictness() {
    assert!(!no_proxy_covers_loopback("LOCALHOST"));
    assert!(!no_proxy_covers_loopback("LocalHost"));
    assert!(!no_proxy_covers_loopback("127.0.0.1;localhost")); // semicolon not a separator
    assert!(!no_proxy_covers_loopback("<-loopback>")); // Windows macro only in ProxyOverride
    assert!(!no_proxy_covers_loopback("<local>"));
    assert!(!no_proxy_covers_loopback("[::1]"));
    assert!(!no_proxy_covers_loopback("127.0.0.1:80"));
    assert!(!no_proxy_covers_loopback("example.com, 10.0.0.0/8"));
    assert!(no_proxy_covers_loopback("\tlocalhost\r\n"));
    assert!(no_proxy_covers_loopback("foo, , * ,bar"));
    assert!(no_proxy_covers_loopback("::1"));
    assert!(no_proxy_covers_loopback("a,b,c,127.0.0.1"));
}

#[test]
fn proxy_override_covers_loopback_macro_and_case() {
    assert!(proxy_override_covers_loopback("<-loopback>"));
    assert!(proxy_override_covers_loopback("  <-loopback>  "));
    assert!(proxy_override_covers_loopback("<local>; <-loopback> ;foo"));
    assert!(proxy_override_covers_loopback("*"));
    assert!(proxy_override_covers_loopback("::1"));
    assert!(!proxy_override_covers_loopback("<-LOOPBACK>"));
    assert!(!proxy_override_covers_loopback("<local>"));
    assert!(!proxy_override_covers_loopback("<LOCAL>"));
    assert!(!proxy_override_covers_loopback("LOCALHOST"));
    assert!(!proxy_override_covers_loopback("127.0.0.1,localhost")); // comma not separator for ProxyOverride
}

#[test]
fn scutil_proxy_enabled_edge_cases() {
    // Host with no port yields bare host.
    assert_eq!(
        scutil_proxy_enabled("<dictionary> {\n  HTTPEnable : 1\n  HTTPProxy : proxy.local\n}"),
        (true, "proxy.local".to_owned())
    );
    // Port without host yields empty detail even when enabled.
    assert_eq!(
        scutil_proxy_enabled("  HTTPPort : 8080\n  HTTPEnable : 1"),
        (true, String::new())
    );
    // Order of port before host still pairs them.
    assert_eq!(
        scutil_proxy_enabled("HTTPPort : 1087\nHTTPProxy : 10.0.0.3\nHTTPSEnable : 1"),
        (true, "10.0.0.3:1087".to_owned())
    );
    // Once enabled is set true, later HTTPEnable : 0 never flips it back (Go bool latch).
    assert_eq!(
        scutil_proxy_enabled("HTTPEnable : 1\nHTTPEnable : 0"),
        (true, String::new())
    );
    // CRLF and surrounding whitespace trimmed per line.
    assert_eq!(
        scutil_proxy_enabled("\r\n\tHTTPEnable : 1\r\n  HTTPProxy : h \r\n  HTTPPort : 1 \r\n"),
        (true, "h:1".to_owned())
    );
    // Wrong spacing around colon does not match exact Go prefix.
    assert_eq!(
        scutil_proxy_enabled("HTTPEnable: 1\nHTTPProxy: 1.2.3.4"),
        (false, String::new())
    );
    assert_eq!(
        scutil_proxy_enabled("  HTTPEnable : 1  extra"),
        (false, String::new())
    );
}

#[test]
fn reg_query_value_data_last_field_and_field_count_rules() {
    // Values with spaces return the LAST whitespace token, not join of fields[2..].
    assert_eq!(
        reg_query_value_data("    MyVal    REG_SZ    hello wide world\r\n", "MyVal"),
        "world"
    );
    // Fewer than 3 fields never match.
    assert_eq!(
        reg_query_value_data("ProxyEnable REG_DWORD", "ProxyEnable"),
        ""
    );
    assert_eq!(reg_query_value_data("ProxyEnable", "ProxyEnable"), "");
    // Exactly 3 fields return third.
    assert_eq!(
        reg_query_value_data("ProxyEnable XX yy", "ProxyEnable"),
        "yy"
    );
    // Name match is exact and case-sensitive.
    assert_eq!(
        reg_query_value_data("proxyenable REG_DWORD 0x1", "ProxyEnable"),
        ""
    );
    assert_eq!(
        reg_query_value_data("proxyenable REG_DWORD 0x1", "proxyenable"),
        "0x1"
    );
    // First matching line wins when key repeated.
    assert_eq!(reg_query_value_data("A T 1\nA T 2\n", "A"), "1");
    // Tab-separated registry output.
    assert_eq!(
        reg_query_value_data("\tNO_PROXY\tREG_SZ\tlocalhost\t", "NO_PROXY"),
        "localhost"
    );
}

#[test]
fn detect_lang_from_locale_handles_prefix_and_case() {
    for (loc, want) in [
        ("zh-CN", "zh"),
        ("zh_TW", "zh"),
        ("ZH", "zh"),
        ("  Zh-Hant-TW  ", "zh"),
        ("zh", "zh"),
        ("en-US", "en"),
        ("", "en"),
        ("   ", "en"),
        ("ja-JP", "en"),
        ("c", "en"),
        ("zh-CN,en;q=0.9", "zh"),
    ] {
        assert_eq!(detect_lang_from_locale(loc), want, "locale {loc:?}");
    }
}

#[test]
fn detect_lang_from_env_precedence_and_no_fallthrough_after_non_zh() {
    // LC_ALL non-zh stops immediately: never consults LC_MESSAGES or LANG.
    let seen = std::cell::RefCell::new(Vec::new());
    let got = detect_lang_from_env(|k| {
        seen.borrow_mut().push(k.to_owned());
        match k {
            "LC_ALL" => Some("C.UTF-8".to_owned()),
            "LC_MESSAGES" => Some("zh_CN.UTF-8".to_owned()),
            "LANG" => Some("zh_CN.UTF-8".to_owned()),
            _ => None,
        }
    });
    assert_eq!(got, "en");
    assert_eq!(seen.borrow().as_slice(), ["LC_ALL"]);

    // Blank/whitespace LC_ALL falls through to LC_MESSAGES; non-zh LC_MESSAGES stops before LANG.
    let seen2 = std::cell::RefCell::new(Vec::new());
    let got2 = detect_lang_from_env(|k| {
        seen2.borrow_mut().push(k.to_owned());
        match k {
            "LC_ALL" => Some("   ".to_owned()),
            "LC_MESSAGES" => Some("en_US.UTF-8".to_owned()),
            "LANG" => Some("zh_CN.UTF-8".to_owned()),
            _ => None,
        }
    });
    assert_eq!(got2, "en");
    assert_eq!(seen2.borrow().as_slice(), ["LC_ALL", "LC_MESSAGES"]);

    // LC_ALL and LC_MESSAGES unset/blank -> LANG decides.
    assert_eq!(
        detect_lang_from_env(|k| match k {
            "LC_ALL" => None,
            "LC_MESSAGES" => Some("".to_owned()),
            "LANG" => Some(" zh_CN.UTF-8 ".to_owned()),
            _ => None,
        }),
        "zh"
    );

    // All missing -> "en".
    assert_eq!(detect_lang_from_env(|_| None), "en");

    // Precedence LC_MESSAGES over LANG when LC_ALL blank.
    assert_eq!(
        detect_lang_from_env(|k| match k {
            "LC_ALL" => Some("".to_owned()),
            "LC_MESSAGES" => Some("zh_TW.Big5".to_owned()),
            "LANG" => Some("en_US.UTF-8".to_owned()),
            _ => None,
        }),
        "zh"
    );
}

#[test]
fn platform_state_lang_defaults_detector_and_isolation() {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls2 = calls.clone();
    let state = PlatformState::with_lang_detector(move || {
        calls2.fetch_add(1, Ordering::SeqCst);
        "zh".to_owned()
    });
    assert_eq!(state.current_ui_lang(), "en");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "constructor must not run detector"
    );

    state.apply_ui_lang("zh");
    assert_eq!(state.current_ui_lang(), "zh");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "explicit zh skips detector"
    );

    state.apply_ui_lang("en");
    assert_eq!(state.current_ui_lang(), "en");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "explicit en skips detector"
    );

    // Only exact lowercase "zh"/"en" are explicit; other strings fall back to detector.
    state.apply_ui_lang("ZH");
    assert_eq!(state.current_ui_lang(), "zh");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    state.apply_ui_lang("fr");
    assert_eq!(state.current_ui_lang(), "zh");
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    state.apply_ui_lang("");
    assert_eq!(state.current_ui_lang(), "zh");
    assert_eq!(calls.load(Ordering::SeqCst), 3);

    // Separate instance with an "en" detector is independent.
    let en_state = PlatformState::with_lang_detector(|| "en".to_owned());
    assert_eq!(en_state.current_ui_lang(), "en");
    en_state.apply_ui_lang("auto");
    assert_eq!(en_state.current_ui_lang(), "en");
    assert_eq!(state.current_ui_lang(), "zh");

    assert_eq!(PlatformState::default().current_ui_lang(), "en");
}

#[test]
fn detect_system_lang_os_and_os_probe_name_are_consistent_and_read_only() {
    let l = detect_system_lang_os();
    assert!(l == "zh" || l == "en", "detect_system_lang_os -> {l}");
    let probe = OsSystemProbe;
    let expected_os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    assert_eq!(probe.os_name(), expected_os);
}

#[test]
fn windows_hijack_matrix_and_short_circuit_probe_order() {
    let state = PlatformState::new();
    let listen = "127.0.0.1:8081";

    // Gate blanks: whitespace-only listen returns (false, "") without touching probe.
    for ws in ["", " ", "\t\r\n"] {
        let p = MockProbe::new("windows").windows_proxy("127.0.0.1:7890");
        assert_eq!(
            state.detect_hijack_risk_with(ws, &p),
            (false, String::new())
        );
        assert!(p.calls().is_empty());
    }

    // Proxy off -> false, and no bypass probes queried.
    let off = MockProbe::new("windows").env("NO_PROXY", "example.com");
    assert_eq!(
        state.detect_hijack_risk_with(listen, &off),
        (false, String::new())
    );
    assert_eq!(off.calls(), vec!["windows_proxy_server"]);

    // Proxy on, no bypass anywhere -> risk true with exact server detail.
    let armed = MockProbe::new("windows").windows_proxy("127.0.0.1:7890");
    assert_eq!(
        state.detect_hijack_risk_with(listen, &armed),
        (true, "127.0.0.1:7890".to_owned())
    );
    assert_eq!(
        armed.calls(),
        vec![
            "windows_proxy_server",
            "env:NO_PROXY",
            "env:no_proxy",
            "user_env_no_proxy",
            "machine_env_no_proxy",
            "proxy_override",
        ]
    );

    // Process env uppercase NO_PROXY covers -> short-circuits before lowercase and registry.
    let env_upper = MockProbe::new("windows")
        .windows_proxy("127.0.0.1:7890")
        .env("NO_PROXY", "foo, localhost ,bar");
    assert_eq!(
        state.detect_hijack_risk_with(listen, &env_upper),
        (false, String::new())
    );
    assert_eq!(
        env_upper.calls(),
        vec!["windows_proxy_server", "env:NO_PROXY"]
    );

    // Lowercase process no_proxy consulted only when uppercase NO_PROXY non-covering.
    let env_lower = MockProbe::new("windows")
        .windows_proxy("127.0.0.1:7890")
        .env("NO_PROXY", "example.com")
        .env("no_proxy", "::1");
    assert_eq!(
        state.detect_hijack_risk_with(listen, &env_lower),
        (false, String::new())
    );
    assert_eq!(
        env_lower.calls(),
        vec!["windows_proxy_server", "env:NO_PROXY", "env:no_proxy"]
    );

    // Case-sensitive NO_PROXY: LOCALHOST uppercase does not bypass.
    let upper_localhost = MockProbe::new("windows")
        .windows_proxy("10.0.0.5:8080")
        .env("NO_PROXY", "LOCALHOST")
        .env("no_proxy", "LOCALHOST");
    assert_eq!(
        state.detect_hijack_risk_with(listen, &upper_localhost),
        (true, "10.0.0.5:8080".to_owned())
    );

    // HKCU user env NO_PROXY covers, short-circuiting machine env and override.
    let mut user_env = MockProbe::new("windows").windows_proxy("127.0.0.1:1080");
    user_env.user_no_proxy = "127.0.0.1".to_owned();
    user_env.machine_no_proxy = "*".to_owned();
    user_env.proxy_override = "<-loopback>".to_owned();
    assert_eq!(
        state.detect_hijack_risk_with(listen, &user_env),
        (false, String::new())
    );
    assert_eq!(
        user_env.calls(),
        vec![
            "windows_proxy_server",
            "env:NO_PROXY",
            "env:no_proxy",
            "user_env_no_proxy",
        ]
    );

    // Machine env NO_PROXY covers after user env fails to cover.
    let mut machine_env = MockProbe::new("windows").windows_proxy("127.0.0.1:1080");
    machine_env.user_no_proxy = "example.com".to_owned();
    machine_env.machine_no_proxy = "foo, ::1".to_owned();
    machine_env.proxy_override = "<-loopback>".to_owned();
    assert_eq!(
        state.detect_hijack_risk_with(listen, &machine_env),
        (false, String::new())
    );
    assert_eq!(
        machine_env.calls(),
        vec![
            "windows_proxy_server",
            "env:NO_PROXY",
            "env:no_proxy",
            "user_env_no_proxy",
            "machine_env_no_proxy",
        ]
    );

    // ProxyOverride macro `<-loopback>` and `*` cover; `<local>` and CIDR do not.
    for (ov, want_risk) in [
        ("<-loopback>", false),
        ("<-loopback>", false),
        ("<local>", true),
        ("<local>;10.*", true),
        ("127.0.0.0/8", true),
        ("127.0.0.0/8;<local>", true),
        ("*.local ; 127.0.0.1", false),
        (";", true),
    ] {
        let mut p = MockProbe::new("windows").windows_proxy("192.168.1.4:7890");
        p.proxy_override = ov.to_owned();
        assert_eq!(
            state.detect_hijack_risk_with(listen, &p),
            (
                want_risk,
                if want_risk {
                    "192.168.1.4:7890".to_owned()
                } else {
                    String::new()
                }
            ),
            "override {ov:?}"
        );
    }

    // `responses_listen` values from golden generator (`127.0.0.1:8081,extra`, `localhost:9090`)
    // only gate on non-blank trim: when proxy is armed without bypass they all arm risk.
    for l in ["127.0.0.1:8081", "127.0.0.1:8081,extra", "localhost:9090"] {
        let p = MockProbe::new("windows").windows_proxy("127.0.0.1:7890");
        assert_eq!(
            state.detect_hijack_risk_with(l, &p),
            (true, "127.0.0.1:7890".to_owned()),
            "listen {l}"
        );
    }
}

#[test]
fn darwin_hijack_matrix_ignores_exceptions_list_and_process_env() {
    let state = PlatformState::new();
    let listen = "127.0.0.1:8081";
    let on_scutil =
        "<dictionary> {\n  HTTPEnable : 1\n  HTTPProxy : 127.0.0.1\n  HTTPPort : 8118\n}";

    // scutil off -> false and launchd never queried.
    let off = MockProbe::new("darwin").scutil("<dictionary> {\n  HTTPEnable : 0\n}");
    assert_eq!(
        state.detect_hijack_risk_with(listen, &off),
        (false, String::new())
    );
    assert_eq!(off.calls(), vec!["scutil_proxy"]);

    // HTTP on without launchd NO_PROXY -> risk true with host:port detail, even when scutil
    // ExceptionsList contains 127.0.0.1 or ProxyOverride/process NO_PROXY cover loopback.
    let with_exceptions = MockProbe::new("darwin")
        .scutil("<dictionary> {\n  ExceptionsList : <array> {\n    0 : 127.0.0.1\n  }\n  HTTPEnable : 1\n  HTTPProxy : 127.0.0.1\n  HTTPPort : 8118\n}")
        .env("NO_PROXY", "127.0.0.1,localhost,::1")
        .env("no_proxy", "*");
    let mut with_override = with_exceptions;
    with_override.proxy_override = "<-loopback>".to_owned();
    assert_eq!(
        state.detect_hijack_risk_with(listen, &with_override),
        (true, "127.0.0.1:8118".to_owned())
    );
    assert_eq!(
        with_override.calls(),
        vec![
            "scutil_proxy",
            "launchd_env:NO_PROXY",
            "launchd_env:no_proxy",
        ]
    );

    // launchd uppercase NO_PROXY covers -> skips lowercase lookup.
    let ld_upper = MockProbe::new("darwin")
        .scutil(on_scutil)
        .launchd("NO_PROXY", "foo, localhost");
    assert_eq!(
        state.detect_hijack_risk_with(listen, &ld_upper),
        (false, String::new())
    );
    assert_eq!(
        ld_upper.calls(),
        vec!["scutil_proxy", "launchd_env:NO_PROXY"]
    );

    // launchd lowercase no_proxy covers after uppercase fails.
    let ld_lower = MockProbe::new("darwin")
        .scutil(on_scutil)
        .launchd("NO_PROXY", "example.com")
        .launchd("no_proxy", "*");
    assert_eq!(
        state.detect_hijack_risk_with(listen, &ld_lower),
        (false, String::new())
    );
    assert_eq!(
        ld_lower.calls(),
        vec![
            "scutil_proxy",
            "launchd_env:NO_PROXY",
            "launchd_env:no_proxy",
        ]
    );

    // HTTPS-only enable yields (true, "") desc in scutilProxyEnabled -> hijack risk true with "" detail.
    let https_only = MockProbe::new("darwin").scutil(
        "<dictionary> {\n  HTTPSEnable : 1\n  HTTPSProxy : 10.0.0.2\n  HTTPSPort : 8888\n}",
    );
    assert_eq!(
        state.detect_hijack_risk_with(listen, &https_only),
        (true, String::new())
    );
}

#[test]
fn linux_and_default_hijack_matrix_env_priority_and_exact_nonempty() {
    let state = PlatformState::new();
    let listen = "127.0.0.1:8081";

    // No proxy env set -> false (NO_PROXY state irrelevant).
    let none = MockProbe::new("linux").env("NO_PROXY", "example.com");
    assert_eq!(
        state.detect_hijack_risk_with(listen, &none),
        (false, String::new())
    );
    assert_eq!(
        none.calls(),
        vec![
            "env:https_proxy",
            "env:HTTPS_PROXY",
            "env:http_proxy",
            "env:HTTP_PROXY",
            "env:all_proxy",
            "env:ALL_PROXY",
        ]
    );

    // Each proxy variable individually yields its own exact "env <NAME>" detail.
    for key in [
        "https_proxy",
        "HTTPS_PROXY",
        "http_proxy",
        "HTTP_PROXY",
        "all_proxy",
        "ALL_PROXY",
    ] {
        let p = MockProbe::new("linux").env(key, "http://proxy.example:8080");
        assert_eq!(
            state.detect_hijack_risk_with(listen, &p),
            (true, format!("env {key}")),
            "proxy var {key}"
        );
    }

    // Go slice order is https_proxy, HTTPS_PROXY, http_proxy, ... so HTTPS_PROXY beats http_proxy.
    let multi = MockProbe::new("linux")
        .env("http_proxy", "http://p1:8080")
        .env("HTTPS_PROXY", "http://p2:8080");
    assert_eq!(
        state.detect_hijack_risk_with(listen, &multi),
        (true, "env HTTPS_PROXY".to_owned())
    );

    // Whitespace-only proxy value is non-empty in Go `os.Getenv(v) != ""` (no TrimSpace on proxy vars).
    let ws_proxy = MockProbe::new("linux").env("https_proxy", " ");
    assert_eq!(
        state.detect_hijack_risk_with(listen, &ws_proxy),
        (true, "env https_proxy".to_owned())
    );

    // NO_PROXY or lowercase no_proxy covering loopback suppresses risk.
    for (np_key, np_val) in [
        ("NO_PROXY", "127.0.0.1"),
        ("no_proxy", "foo, ::1"),
        ("NO_PROXY", "*"),
    ] {
        let p = MockProbe::new("linux")
            .env("all_proxy", "socks5://127.0.0.1:1080")
            .env(np_key, np_val);
        assert_eq!(
            state.detect_hijack_risk_with(listen, &p),
            (false, String::new()),
            "{np_key}={np_val}"
        );
    }

    // Non-covering NO_PROXY (CIDR or host:port) still warns.
    let cidr = MockProbe::new("linux")
        .env("http_proxy", "http://p:80")
        .env("NO_PROXY", "127.0.0.0/8, 127.0.0.1:80");
    assert_eq!(
        state.detect_hijack_risk_with(listen, &cidr),
        (true, "env http_proxy".to_owned())
    );

    // Go switch `default:` applies to any other GOOS string, not just "linux".
    let bsd = MockProbe::new("freebsd").env("ALL_PROXY", "http://p:80");
    assert_eq!(
        state.detect_hijack_risk_with(listen, &bsd),
        (true, "env ALL_PROXY".to_owned())
    );
}

#[test]
fn detect_hijack_risk_with_is_pure_and_instances_isolated() {
    let a = PlatformState::new();
    let b = PlatformState::new();
    let armed = MockProbe::new("windows").windows_proxy("127.0.0.1:7890");

    assert_eq!(
        a.detect_hijack_risk_with("127.0.0.1:8081", &armed),
        (true, "127.0.0.1:7890".to_owned())
    );
    assert!(
        !a.proxy_hijack_risk(),
        "detect_hijack_risk_with must not store risk flag"
    );
    assert_eq!(a.proxy_hijack_detail(), "");

    a.dismiss_proxy_hijack();
    assert!(a.proxy_hijack_dismissed());
    assert!(
        !b.proxy_hijack_dismissed(),
        "dismissal never leaks across instances"
    );
    assert!(!b.proxy_hijack_risk());
}

#[tokio::test]
async fn watch_proxy_hijack_first_tick_immediate_and_self_cancels() {
    let state = PlatformState::new();
    let probe: Arc<dyn SystemProbe> =
        Arc::new(MockProbe::new("windows").windows_proxy("127.0.0.1:7890"));
    let token = CancellationToken::new();

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    let cancel_in_closure = token.clone();
    let listen_fn = move || {
        calls_c.fetch_add(1, Ordering::SeqCst);
        cancel_in_closure.cancel();
        "127.0.0.1:8081".to_owned()
    };

    tokio::time::timeout(
        Duration::from_secs(5),
        state.watch_proxy_hijack(listen_fn, probe, token.clone()),
    )
    .await
    .expect("watchdog must return promptly once cancelled");

    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "exactly one immediate tick before sleep"
    );
    assert!(state.proxy_hijack_risk());
    assert_eq!(state.proxy_hijack_detail(), "127.0.0.1:7890");
}

#[tokio::test]
async fn watch_proxy_hijack_gate_skips_probes_and_pre_cancelled_skips_all() {
    // Gated empty listen: first tick runs, touches zero probe methods, returns on cancel.
    let state = PlatformState::new();
    let mock = MockProbe::new("windows").windows_proxy("127.0.0.1:7890");
    let probe: Arc<dyn SystemProbe> = Arc::new(mock);
    let token = CancellationToken::new();

    let cancel_in_closure = token.clone();
    let listen_fn = move || {
        cancel_in_closure.cancel();
        "  ".to_owned()
    };
    tokio::time::timeout(
        Duration::from_secs(5),
        state.watch_proxy_hijack(listen_fn, probe, token),
    )
    .await
    .expect("gated watchdog returns promptly");
    assert!(!state.proxy_hijack_risk());
    assert_eq!(state.proxy_hijack_detail(), "");

    // Pre-cancelled token returns before calling responses_listen or probing.
    let state2 = PlatformState::new();
    let token2 = CancellationToken::new();
    token2.cancel();
    let listen_calls = Arc::new(AtomicUsize::new(0));
    let lc2 = listen_calls.clone();
    tokio::time::timeout(Duration::from_secs(2), async {
        state2
            .watch_proxy_hijack(
                move || {
                    lc2.fetch_add(1, Ordering::SeqCst);
                    "127.0.0.1:8081".to_owned()
                },
                Arc::new(MockProbe::new("linux").env("http_proxy", "http://p:80")),
                token2,
            )
            .await
    })
    .await
    .expect("pre-cancelled watchdog returns immediately");
    assert_eq!(listen_calls.load(Ordering::SeqCst), 0);
    assert!(!state2.proxy_hijack_risk());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_proxy_hijack_spawned_task_observable_and_cancellable() {
    let state = Arc::new(PlatformState::new());
    let token = CancellationToken::new();
    let probe: Arc<dyn SystemProbe> = Arc::new(
        MockProbe::new("darwin").scutil("HTTPEnable : 1\nHTTPProxy : 10.1.2.3\nHTTPPort : 7890"),
    );

    let state_worker = state.clone();
    let token_worker = token.clone();
    let handle = tokio::spawn(async move {
        state_worker
            .watch_proxy_hijack(|| "localhost:9090".to_owned(), probe, token_worker)
            .await;
    });

    tokio::time::timeout(Duration::from_secs(3), async {
        while !state.proxy_hijack_risk() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("watchdog must arm from mock darwin proxy before deadline");

    assert_eq!(state.proxy_hijack_detail(), "10.1.2.3:7890");
    assert!(!state.proxy_hijack_dismissed());

    token.cancel();
    tokio::time::timeout(Duration::from_secs(3), handle)
        .await
        .expect("spawned watchdog stops promptly on cancellation")
        .expect("task joins without panic");

    // State remains readable after watchdog task exits (per-instance ownership).
    assert!(state.proxy_hijack_risk());
    assert_eq!(state.proxy_hijack_detail(), "10.1.2.3:7890");
}

#[test]
fn public_api_signatures_match_04_platform_contract() {
    let _: fn(&str) -> bool = is_local_remote;
    let _: fn(Option<&axum::extract::ConnectInfo<std::net::SocketAddr>>) -> bool = is_local_axum;
    let _: fn(&str) -> bool = no_proxy_covers_loopback;
    let _: fn(&str) -> bool = proxy_override_covers_loopback;
    let _: fn(&str) -> (bool, String) = scutil_proxy_enabled;
    let _: fn(&str, &str) -> String = reg_query_value_data;
    let _: fn(&str) -> &'static str = detect_lang_from_locale;
    let _: fn() -> &'static str = detect_system_lang_os;
    let _: fn() -> PlatformState = PlatformState::new;
    let _: fn() -> PlatformState = PlatformState::default;
    let _: fn(fn() -> String) -> PlatformState = |f| PlatformState::with_lang_detector(f);
    let _: fn(&PlatformState, &str) = PlatformState::apply_ui_lang;
    let _: fn(&PlatformState) -> String = PlatformState::current_ui_lang;
    let _: fn(&PlatformState) -> bool = PlatformState::proxy_hijack_risk;
    let _: fn(&PlatformState) -> String = PlatformState::proxy_hijack_detail;
    let _: fn(&PlatformState) -> bool = PlatformState::proxy_hijack_dismissed;
    let _: fn(&PlatformState) = PlatformState::dismiss_proxy_hijack;
    let _: fn(&PlatformState, &str, &dyn SystemProbe) -> (bool, String) =
        PlatformState::detect_hijack_risk_with;
    let _: fn(&str) = p429_platform::report_startup_failure;

    fn assert_env_fn<T: Fn(&str) -> Option<String>>(lookup: T) -> &'static str {
        detect_lang_from_env(lookup)
    }
    assert_eq!(
        assert_env_fn(|k| if k == "LANG" {
            Some("zh_CN".into())
        } else {
            None
        }),
        "zh"
    );
}
