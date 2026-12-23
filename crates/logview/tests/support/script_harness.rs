//! Script test harness for `internal/logview/{claude,codex,grok}_script_test.go`.
//!
//! All child processes run with explicit hermetic env slices via `testkit::run_command_timeout`
//! (never touching parent `std::env`). Stdin is written as RAW BYTES (never CRLF-translated), so
//! pass `"y\n"` for `y` prompts.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use p429_logview::{LogviewState, ScriptKind};
use p429_testkit::{
    child_env_base, find_msys_sh, msys_path, powershell_exe, run_command_timeout, script_child_env,
    toml_python_argv,
};

use super::{call_local, RespOut};

/// Exact `claudeEnvShim` (`claude_script_test.go:30-54`): stores `Environment` values as files
/// under `PROXY429_TEST_ENV_DIR/<scope>/<name>` so scripts never touch the real HKCU/HKLM environment.
pub const CLAUDE_ENV_SHIM: &str = r#"Add-Type -TypeDefinition @'
using System;
namespace Proxy429Test {
  public static class Env {
    private static string PathFor(string name, string scope) {
      string d = System.IO.Path.Combine(Environment.GetEnvironmentVariable("PROXY429_TEST_ENV_DIR"), scope);
      System.IO.Directory.CreateDirectory(d);
      return System.IO.Path.Combine(d, name);
    }
    public static string GetEnvironmentVariable(string name, string scope) {
      string p = PathFor(name, scope);
      if (!System.IO.File.Exists(p)) { return null; }
      return System.IO.File.ReadAllText(p);
    }
    public static void SetEnvironmentVariable(string name, object value, string scope) {
      string p = PathFor(name, scope);
      if (value == null) { if (System.IO.File.Exists(p)) { System.IO.File.Delete(p); } return; }
      System.IO.File.WriteAllText(p, value.ToString());
    }
  }
}
'@

"#;

pub const CODEX_INSTALL_Q: &str = "?base=http://127.0.0.1:8081/v1&ctx=131072&compact=90";
pub const CODEX_RERUN_Q: &str = "?base=http://127.0.0.1:8081/v1&ctx=200000&compact=85";
pub const CODEX_RESTORE_Q: &str = "?action=restore";

pub const RICH_SEED: &str = r#"# user settings
approval_policy = "never"
sandbox_mode = "workspace-write"
model = "deepseek-v4-pro"
model_provider = "deepseek"
model_catalog_json = "~/.codex/models.json"
model_reasoning_effort = "high"
notify = ["notify-send", "codex"]

[model_providers.deepseek]
name = "deepseek"
base_url = "https://api.deepseek.com/"
wire_api = "responses"
experimental_bearer_token = "sk-TEST-ONLY"

[model_providers.Model_Studio]
name = "Model Studio"
base_url = "https://example.invalid/v1"
wire_api = "chat"

[projects.'d:\work\demo']
trust_level = "trusted"

[tui]
model = "deepseek-v4-flash"

[mcp_servers.demo]
command = "npx"
args = ["demo"]
"#;

pub fn powershell() -> PathBuf {
    powershell_exe().expect("powershell.exe available on host")
}

/// True when `powershell.exe` is installed (Windows). On Linux/macOS the `.ps1` lifecycle tests
/// print a skip notice and return, matching the Go suite which skips them on non-Windows.
pub fn powershell_available() -> bool {
    powershell_exe().is_some()
}

pub fn skip_no_powershell(test: &str) -> bool {
    if powershell_available() {
        return false;
    }
    eprintln!(
        "SKIP {test}: PowerShell is not available on this host (.ps1 scripts are Windows-only; same skip as Go)"
    );
    true
}

/// Go `grokShell(t, ps1)` without skip: returns `powershell.exe` when `ps1`, else MSYS `sh.exe`.
pub fn grok_shell(ps1: bool) -> PathBuf {
    if ps1 {
        powershell()
    } else {
        msys_sh()
    }
}

/// Go `msysPath` (`grok_script_test.go:863`): converts `D:\...` / `D:/...` to `/d/...` MSYS form.
pub fn msys_path_str(p: &str) -> String {
    let norm = p.replace('\\', "/");
    let b = norm.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        let drive = (b[0] as char).to_ascii_lowercase();
        format!("/{drive}{}", &norm[2..])
    } else {
        norm
    }
}

/// Go `envWithOverrides` (`grok_script_test.go:876`): ambient env minus overridden keys (case-insensitive)
/// plus `overrides`. Prefer `ps_child_env`/`sh_child_env` for hermetic runs that must not inherit user vars.
pub fn env_with_overrides(overrides: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    let mut out: Vec<(OsString, OsString)> = Vec::new();
    for (k, v) in std::env::vars_os() {
        let ks = k.to_string_lossy().to_uppercase();
        if overrides.iter().any(|(ok, _)| ok.to_uppercase() == ks) {
            continue;
        }
        out.push((k, v));
    }
    for (k, v) in overrides {
        out.push((OsString::from(*k), OsString::from(*v)));
    }
    out
}

pub fn msys_sh() -> PathBuf {
    find_msys_sh().expect("MSYS sh.exe available on host")
}

pub fn test_msys_sh_available() {
    let sh =
        find_msys_sh().expect("MSYS sh.exe must be found on this host (no skipping .sh tests)");
    assert!(sh.is_file(), "MSYS sh.exe path is a file: {}", sh.display());
}

/// `/c/...` MSYS path for MSYS shell builtins, redirections, and `sh.exe` positional script paths.
pub fn msys_forward_path(p: &Path) -> String {
    msys_path(p)
}

pub fn bash_rc_name() -> &'static str {
    if cfg!(target_os = "macos") {
        ".bash_profile"
    } else {
        ".bashrc"
    }
}

/// `D:/...` forward-slash Windows path for native Windows executables (python, powershell, etc.).
pub fn win_slash_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// Native Windows backslash path for `powershell.exe -File` (avoids `\\?\` verbatim prefixes).
pub fn native_win_path(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\")
}

pub fn apply_env_shim(script: &[u8]) -> Vec<u8> {
    let replaced = replace_subslice(script, b"[Environment]::", b"[Proxy429Test.Env]::");
    let mut out = Vec::with_capacity(CLAUDE_ENV_SHIM.len() + replaced.len());
    out.extend_from_slice(CLAUDE_ENV_SHIM.as_bytes());
    out.extend_from_slice(&replaced);
    out
}

pub fn rewrite_claude_ps1_for_shim(script: &[u8]) -> Vec<u8> {
    apply_env_shim(script)
}

fn replace_subslice(haystack: &[u8], needle: &[u8], repl: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(haystack.len());
    let mut i = 0usize;
    while i < haystack.len() {
        if i + needle.len() <= haystack.len() && &haystack[i..i + needle.len()] == needle {
            out.extend_from_slice(repl);
            i += needle.len();
        } else {
            out.push(haystack[i]);
            i += 1;
        }
    }
    out
}

fn set_exec_permissions(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
    }
    #[cfg(not(unix))]
    {
        let _ = p;
    }
}

/// Writes LF `bash` (exec MSYS `sh.exe`) and `sleep` (`read -t`) stubs into `stub_dir`.
/// Needed because MinGit `usr/bin` has neither `bash.exe` nor `sleep.exe` and bare `bash` on
/// inherited PATH can resolve to WSL `C:\Windows\System32\bash.exe`.
pub fn write_sh_stubs(stub_dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(stub_dir)?;
    let sh = find_msys_sh().expect("MSYS sh.exe for bash stub");
    let sh_posix = msys_path(&sh);
    let bash_body = format!("#!/bin/sh\nexec \"{sh_posix}\" \"$@\"\n");
    let bash_path = stub_dir.join("bash");
    std::fs::write(&bash_path, bash_body.as_bytes())?;
    set_exec_permissions(&bash_path);

    let sleep_body: &[u8] = if cfg!(windows) {
        b"#!/bin/sh\nread -t \"${1:-0}\" < /dev/zero 2>/dev/null || true\n"
    } else {
        b"#!/bin/sh\nexec /bin/sleep \"${1:-0}\"\n"
    };
    let sleep_path = stub_dir.join("sleep");
    std::fs::write(&sleep_path, sleep_body)?;
    set_exec_permissions(&sleep_path);
    Ok(())
}

/// Exact port of `writeGrokStub` (`grok_script_test.go:514`): writes `<dir>/stub/grok.bat` (CRLF)
/// and `<dir>/stub/grok` (LF `#!/bin/sh`) printing two built-in models or exiting 1 on `fail`.
/// Returns `(native_stub_dir, msys_stub_dir)`.
pub fn write_grok_stub(dir: &Path, fail: bool) -> (PathBuf, String) {
    let stub_dir = dir.join("stub");
    std::fs::create_dir_all(&stub_dir).expect("create grok stub dir");
    let mut bat = String::from("@echo off\r\n");
    let mut sh = String::from("#!/bin/sh\n");
    if fail {
        bat.push_str("exit /b 1\r\n");
        sh.push_str("exit 1\n");
    } else {
        bat.push_str("echo   * grok-4.6 (default)\r\necho   - grok-4.5\r\nexit /b 0\r\n");
        sh.push_str("echo '  * grok-4.6 (default)'\necho '  - grok-4.5'\n");
    }
    std::fs::write(stub_dir.join("grok.bat"), bat.as_bytes()).expect("write grok.bat");
    let sh_file = stub_dir.join("grok");
    std::fs::write(&sh_file, sh.as_bytes()).expect("write grok stub");
    set_exec_permissions(&sh_file);
    let msys = msys_path(&stub_dir);
    (stub_dir, msys)
}

/// Hermetic Windows environment for `powershell.exe`: native Windows paths (`\`), `;`-joined
/// `PATH` (`extra_path_dirs` first, then inherited PATH), isolated `USERPROFILE`/`HOME`/`APPDATA`/
/// `LOCALAPPDATA`/`TEMP`/`TMP`/`XDG_CONFIG_HOME` under `profile_root` (created on disk), `SystemRoot`/
/// `ComSpec`/`PATHEXT` preserved, ambient tool auth/model env vars cleared, then `overrides` applied.
pub fn ps_child_env(
    profile_root: &Path,
    extra_path_dirs: &[&Path],
    overrides: &[(&str, &str)],
) -> Vec<(OsString, OsString)> {
    let dir_str = |sub: &str| -> String {
        let p = profile_root.join(sub);
        std::fs::create_dir_all(&p).expect("create isolated profile subdir");
        p.to_string_lossy().into_owned()
    };
    let userprofile = dir_str("profile");
    let appdata = dir_str("appdata");
    let localappdata = dir_str("localappdata");
    let temp = dir_str("temp");
    let xdg = dir_str("xdg");

    let mut map: BTreeMap<String, (OsString, OsString)> = BTreeMap::new();
    for (k, v) in child_env_base(&[]) {
        map.insert(k.to_string_lossy().to_uppercase(), (k, v));
    }
    let inherited_path = map
        .get("PATH")
        .map(|(_, v)| v.to_string_lossy().into_owned())
        .unwrap_or_else(|| {
            r"C:\Windows\System32;C:\Windows;C:\Windows\System32\WindowsPowerShell\v1.0".to_string()
        });

    for clear in [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_MODEL",
        "ANTHROPIC_BASE_URL",
        "XAI_API_KEY",
        "GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE",
        "GROK_HOME",
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "PROXY429_TEST_ENV_DIR",
    ] {
        map.remove(clear);
    }

    let mut path_parts: Vec<String> = extra_path_dirs
        .iter()
        .map(|p| p.to_string_lossy().replace('/', "\\"))
        .collect();
    path_parts.push(inherited_path);
    let path_val = path_parts.join(";");

    let fixed: Vec<(&str, String)> = vec![
        ("PATH", path_val),
        ("USERPROFILE", userprofile.clone()),
        ("HOME", userprofile),
        ("APPDATA", appdata),
        ("LOCALAPPDATA", localappdata),
        ("TEMP", temp.clone()),
        ("TMP", temp),
        ("XDG_CONFIG_HOME", xdg),
    ];
    for (k, v) in fixed {
        map.insert(k.to_uppercase(), (OsString::from(k), OsString::from(v)));
    }
    for (k, v) in overrides {
        map.insert(k.to_uppercase(), (OsString::from(*k), OsString::from(*v)));
    }
    map.into_values().collect()
}

/// Hermetic MSYS environment for `.sh` runs: MSYS `PATH` (`stub_msys...:/usr/local/bin:/usr/bin:/bin`),
/// MSYS `HOME`, MSYS `PATH` separator `:`. Ensures `bash` and `sleep` LF stubs exist in `stub_dirs[0]`
/// when `stub_dirs` is non-empty. `overrides` values that are paths inside MSYS (like `GROK_HOME`)
/// should be MSYS-formatted via `msys_forward_path`.
pub fn sh_child_env(
    home: &Path,
    stub_dirs: &[&Path],
    overrides: &[(&str, &str)],
) -> Vec<(OsString, OsString)> {
    if let Some(first) = stub_dirs.first() {
        write_sh_stubs(first).expect("write bash/sleep stubs into first stub dir");
    }
    let mut merged: Vec<(String, String)> = vec![
        ("SHELL".into(), "/bin/bash".into()),
        ("ANTHROPIC_MODEL".into(), String::new()),
        ("ANTHROPIC_API_KEY".into(), String::new()),
        ("ANTHROPIC_BASE_URL".into(), String::new()),
        ("CLAUDE_CONFIG_DIR".into(), String::new()),
        ("XAI_API_KEY".into(), String::new()),
        (
            "GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE".into(),
            String::new(),
        ),
        ("GROK_HOME".into(), String::new()),
        ("CODEX_HOME".into(), String::new()),
    ];
    for (k, v) in overrides {
        let ks = (*k).to_string();
        let vs = (*v).to_string();
        if let Some(existing) = merged
            .iter_mut()
            .find(|(mk, _)| mk.eq_ignore_ascii_case(&ks))
        {
            existing.1 = vs;
        } else {
            merged.push((ks, vs));
        }
    }
    let refs: Vec<(&str, &str)> = merged
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    script_child_env(Some(home), stub_dirs, &refs)
}

pub async fn run_command_output(
    program: &OsStr,
    args: &[OsString],
    env: &[(OsString, OsString)],
    cwd: Option<&Path>,
    stdin_bytes: &[u8],
    timeout_secs: u64,
) -> std::io::Result<std::process::Output> {
    run_command_timeout(
        program,
        args,
        env,
        cwd,
        stdin_bytes,
        Duration::from_secs(timeout_secs),
    )
    .await
}

pub fn combined_output(out: &std::process::Output) -> String {
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    s
}

pub async fn run_ps1_with_stdin(
    script_path: &Path,
    args: &[&str],
    env: &[(OsString, OsString)],
    cwd: Option<&Path>,
    stdin_bytes: &[u8],
    timeout_secs: u64,
) -> std::io::Result<std::process::Output> {
    let ps = powershell();
    let mut os_args: Vec<OsString> = vec![
        OsString::from("-NoProfile"),
        OsString::from("-ExecutionPolicy"),
        OsString::from("Bypass"),
        OsString::from("-File"),
        OsString::from(native_win_path(script_path)),
    ];
    for a in args {
        os_args.push(OsString::from(*a));
    }
    run_command_output(
        ps.as_os_str(),
        &os_args,
        env,
        cwd,
        stdin_bytes,
        timeout_secs,
    )
    .await
}

pub async fn run_ps1_file(
    script_path: &Path,
    args: &[&str],
    env: &[(OsString, OsString)],
    cwd: &Path,
    timeout_secs: u64,
) -> std::process::Output {
    run_ps1_with_stdin(script_path, args, env, Some(cwd), &[], timeout_secs)
        .await
        .expect("run_ps1_file completed without timeout/spawn error")
}

pub async fn run_sh_with_stdin(
    script_path: &Path,
    args: &[&str],
    env: &[(OsString, OsString)],
    cwd: Option<&Path>,
    stdin_bytes: &[u8],
    timeout_secs: u64,
) -> std::io::Result<std::process::Output> {
    let sh = msys_sh();
    let mut os_args: Vec<OsString> = vec![OsString::from(msys_forward_path(script_path))];
    for a in args {
        os_args.push(OsString::from(*a));
    }
    run_command_output(
        sh.as_os_str(),
        &os_args,
        env,
        cwd,
        stdin_bytes,
        timeout_secs,
    )
    .await
}

pub async fn run_sh_file(
    script_path: &Path,
    args: &[&str],
    env: &[(OsString, OsString)],
    cwd: &Path,
    timeout_secs: u64,
) -> std::process::Output {
    run_sh_with_stdin(script_path, args, env, Some(cwd), &[], timeout_secs)
        .await
        .expect("run_sh_file completed without timeout/spawn error")
}

pub async fn run_sh_c(
    snippet: &str,
    env: &[(OsString, OsString)],
    cwd: &Path,
    timeout_secs: u64,
) -> std::process::Output {
    run_sh_c_with_stdin(snippet, env, Some(cwd), &[], timeout_secs)
        .await
        .expect("run_sh_c completed without timeout/spawn error")
}

pub async fn run_sh_c_with_stdin(
    snippet: &str,
    env: &[(OsString, OsString)],
    cwd: Option<&Path>,
    stdin_bytes: &[u8],
    timeout_secs: u64,
) -> std::io::Result<std::process::Output> {
    let sh = msys_sh();
    let args = [OsString::from("-c"), OsString::from(snippet)];
    run_command_output(sh.as_os_str(), &args, env, cwd, stdin_bytes, timeout_secs).await
}

pub async fn start_script_server(
    state: Arc<LogviewState>,
) -> (String, tokio::task::JoinHandle<()>) {
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1:0");
    std_listener
        .set_nonblocking(true)
        .expect("nonblocking listener");
    let listener = tokio::net::TcpListener::from_std(std_listener).expect("tokio listener");
    let addr = listener.local_addr().expect("local_addr");
    let base = format!("http://{addr}");
    let handle = tokio::spawn(async move {
        let svc = p429_logview::router(state)
            .into_make_service_with_connect_info::<std::net::SocketAddr>();
        let _ = axum::serve(listener, svc).await;
    });
    (base, handle)
}

pub async fn fetch_baked_script(state: &LogviewState, path_and_query: &str) -> RespOut {
    call_local(state, "GET", path_and_query, &[]).await
}

pub async fn fetch_script_code_body(state: &LogviewState, path_and_query: &str) -> (u16, Vec<u8>) {
    let r = fetch_baked_script(state, path_and_query).await;
    (r.status, r.body)
}

pub async fn serve_custom_script(
    kind: ScriptKind,
    tpl: &[u8],
    anchors: &[&str],
    is_sh: bool,
    path_and_query: &str,
    remote_addr: &str,
) -> (u16, Vec<u8>) {
    let mut req =
        p429_pipeline::ProxyRequest::new(http::Method::GET, path_and_query, bytes::Bytes::new());
    req.remote_addr = remote_addr.to_string();
    let resp = p429_logview::serve_script_template(kind, tpl, anchors, is_sh, &req);
    let (st, _, b) = super::collect_proxy_response(resp).await;
    (st, b)
}

pub fn seed_user_env(env_dir: &Path, name: &str, value: &str) {
    let d = env_dir.join("User");
    std::fs::create_dir_all(&d).expect("create shim env User dir");
    std::fs::write(d.join(name), value.as_bytes()).expect("write shim user env value");
}

pub fn read_user_env(env_dir: &Path, name: &str) -> Option<String> {
    std::fs::read(env_dir.join("User").join(name))
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Go `assertUserEnv` (`claude_script_test.go:103`).
pub fn assert_user_env(env_dir: &Path, name: &str, want: &str) {
    let got = read_user_env(env_dir, name);
    assert_eq!(got.as_deref(), Some(want), "shim user env {name} mismatch");
}

/// Go `assertUserEnvUnset` (`claude_script_test.go:115`).
pub fn assert_user_env_unset(env_dir: &Path, name: &str) {
    let p = env_dir.join("User").join(name);
    assert!(
        !p.exists(),
        "shim user env {name} should be unset, found {:?}",
        read_user_env(env_dir, name)
    );
}

pub async fn run_claude_ps1(
    script: &[u8],
    home: &Path,
    env_dir: &Path,
    stdin: &str,
) -> (String, bool) {
    let work = tempfile::tempdir().expect("temp dir for claude ps1");
    let script_path = work.path().join("claude-setup-baked.ps1");
    let wrapper = apply_env_shim(script);
    std::fs::write(&script_path, &wrapper).expect("write wrapped claude ps1");
    let home_s = home.to_string_lossy().into_owned();
    let env_s = env_dir.to_string_lossy().into_owned();
    let env = ps_child_env(
        work.path(),
        &[],
        &[
            ("CLAUDE_CONFIG_DIR", home_s.as_str()),
            ("PROXY429_TEST_ENV_DIR", env_s.as_str()),
        ],
    );
    match run_ps1_with_stdin(&script_path, &[], &env, None, stdin.as_bytes(), 120).await {
        Ok(out) => {
            let ok = out.status.success();
            (combined_output(&out), ok)
        }
        Err(e) => (format!("failed to run claude ps1: {e}"), false),
    }
}

pub async fn must_run_claude_ps1(
    script: &[u8],
    home: &Path,
    env_dir: &Path,
    stdin: &str,
) -> String {
    let (out, ok) = run_claude_ps1(script, home, env_dir, stdin).await;
    assert!(ok, "claude ps1 script failed:\n{out}");
    out
}

/// Runs `irm` against a real loopback router inside PowerShell and executes the fetched
/// script via `iex` (`Invoke-Expression`), replacing `[Environment]::` with the
/// `CLAUDE_ENV_SHIM` type before `iex` (never touches real HKCU). Returns (combined output,
/// exit ok, process env after `Invoke-Expression`).
pub async fn run_grok_ps1_irm(
    state: std::sync::Arc<LogviewState>,
    profile_root: &Path,
    stub_dirs: &[&Path],
    grok_home: &Path,
    env_dir: &Path,
    path_and_query: &str,
    proc_prompt_type: Option<&str>,
    stdin: &str,
) -> (String, bool, Option<String>) {
    let (base, handle) = start_script_server(state).await;
    let url = format!("{base}{path_and_query}");
    let url_esc = url.replace('\'', "''");
    let cmd = format!(
        "{shim}$ProgressPreference = 'SilentlyContinue'\n\
         try {{\n  $__src = (irm '{url_esc}')\n  $__src = $__src -replace '\\[Environment\\]::', '[Proxy429Test.Env]::'\n  Invoke-Expression $__src\n}} catch {{\n  \
         Write-Host (\"IEX_ERROR: \" + $_.Exception.Message)\n  exit 9\n}}\n\
         Write-Host ('__PROXY429_SESSION_PROMPT_TYPE__=[' + [string]$env:GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE + ']')\n",
        shim = CLAUDE_ENV_SHIM,
    );
    let ps = powershell();
    let args = [
        OsString::from("-NoProfile"),
        OsString::from("-ExecutionPolicy"),
        OsString::from("Bypass"),
        OsString::from("-Command"),
        OsString::from(cmd),
    ];
    let home_s = grok_home.to_string_lossy().into_owned();
    let env_s = env_dir.to_string_lossy().into_owned();
    let mut overrides: Vec<(&str, &str)> = vec![
        ("GROK_HOME", home_s.as_str()),
        ("PROXY429_TEST_ENV_DIR", env_s.as_str()),
        ("XAI_API_KEY", "proxy429"),
    ];
    if let Some(v) = proc_prompt_type {
        overrides.push(("GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE", v));
    }
    let env = ps_child_env(profile_root, stub_dirs, &overrides);
    let res = run_command_output(ps.as_os_str(), &args, &env, None, stdin.as_bytes(), 120).await;
    handle.abort();
    match res {
        Ok(out) => {
            let ok = out.status.success();
            let text = combined_output(&out);
            let session_env = text.lines().find_map(|l| {
                let marker = "__PROXY429_SESSION_PROMPT_TYPE__=[";
                let start = l.find(marker)? + marker.len();
                let rest = &l[start..];
                let end = rest.find(']')?;
                Some(rest[..end].to_string())
            });
            (text, ok, session_env)
        }
        Err(e) => (format!("failed to run grok ps1 irm: {e}"), false, None),
    }
}

pub async fn run_codex_ps1(script: &[u8], home: &Path, stdin: &str) -> (String, bool) {
    let work = tempfile::tempdir().expect("temp dir for codex ps1");
    let script_path = work.path().join("codex-setup-baked.ps1");
    std::fs::write(&script_path, script).expect("write codex ps1");
    let home_s = home.to_string_lossy().into_owned();
    let env = ps_child_env(
        work.path(),
        &[],
        &[
            ("CODEX_HOME", home_s.as_str()),
            ("PROXY429_SKIP_PROXY_FIX", "1"),
        ],
    );
    match run_ps1_with_stdin(&script_path, &[], &env, None, stdin.as_bytes(), 120).await {
        Ok(out) => {
            let ok = out.status.success();
            (combined_output(&out), ok)
        }
        Err(e) => (format!("failed to run codex ps1: {e}"), false),
    }
}

pub async fn must_run_codex_ps1(script: &[u8], home: &Path, stdin: &str) -> String {
    let (out, ok) = run_codex_ps1(script, home, stdin).await;
    assert!(ok, "codex ps1 script failed:\n{out}");
    out
}

pub async fn run_sh_script(
    script: &[u8],
    script_name: &str,
    home: &Path,
    extra_stub_dirs: &[&Path],
    overrides: &[(&str, &str)],
    stdin: &str,
    timeout_secs: u64,
) -> (String, bool) {
    let work = tempfile::tempdir().expect("temp dir for sh script");
    let script_path = work.path().join(script_name);
    let normalized = replace_subslice(script, b"\r\n", b"\n");
    std::fs::write(&script_path, &normalized).expect("write sh script");
    let fallback_stub = work.path().join("shims");
    let dirs: Vec<&Path> = if extra_stub_dirs.is_empty() {
        std::fs::create_dir_all(&fallback_stub).expect("create fallback stub dir");
        vec![fallback_stub.as_path()]
    } else {
        extra_stub_dirs.to_vec()
    };
    let env = sh_child_env(home, &dirs, overrides);
    let sh = msys_sh();
    let args = [OsString::from(msys_forward_path(&script_path))];
    match run_command_output(
        sh.as_os_str(),
        &args,
        &env,
        None,
        stdin.as_bytes(),
        timeout_secs,
    )
    .await
    {
        Ok(out) => {
            let ok = out.status.success();
            (combined_output(&out), ok)
        }
        Err(e) => (format!("failed to run sh script: {e}"), false),
    }
}

pub async fn run_claude_sh(script: &[u8], home: &Path, stdin: &str) -> (String, bool) {
    run_sh_script(
        script,
        "claude-setup-baked.sh",
        home,
        &[],
        &[("SHELL", "/bin/bash")],
        stdin,
        120,
    )
    .await
}

pub fn read_file_lossy(path: &Path) -> String {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("read {} failed: {e}", path.display()));
    String::from_utf8_lossy(&b).into_owned()
}

pub fn read_file_bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|e| panic!("read {} failed: {e}", path.display()))
}

pub fn manifest_has_line(path: &Path, line: &str) -> bool {
    let data = read_file_lossy(path);
    data.split('\n').any(|l| l.trim_end_matches('\r') == line)
}

pub fn keep_rebuilt_errors(cfg: &str, ctx_win: i64, limit: i64) -> Vec<String> {
    let mut errs = Vec::new();
    let wants = [
        "approval_policy = \"never\"".to_string(),
        "sandbox_mode = \"workspace-write\"".to_string(),
        "[projects.'d:\\work\\demo']".to_string(),
        "trust_level = \"trusted\"".to_string(),
        "model_provider = \"proxy429\"".to_string(),
        "forced_login_method = \"api\"".to_string(),
        format!("model_context_window = {ctx_win}"),
        format!("model_auto_compact_token_limit = {limit}"),
        "web_search = \"live\"".to_string(),
        "[model_providers.proxy429]".to_string(),
        "base_url = \"http://127.0.0.1:8081/v1\"".to_string(),
        "wire_api = \"responses\"".to_string(),
        "supports_standalone_web_search = true".to_string(),
        "experimental_bearer_token = \"proxy429\"".to_string(),
        "[features]".to_string(),
        "standalone_web_search = true".to_string(),
    ];
    for w in wants {
        if !cfg.contains(&w) {
            errs.push(format!("rebuilt config.toml missing {w:?}\nconfig:\n{cfg}"));
        }
    }
    for unwanted in [
        "deepseek",
        "Model_Studio",
        "model_reasoning_effort",
        "notify",
        "~/.codex/models.json",
        "[tui]",
        "[mcp_servers",
        "model = \"",
        "model_catalog_json",
        "proxy429-models",
    ] {
        if cfg.contains(unwanted) {
            errs.push(format!(
                "rebuilt config.toml still has {unwanted:?}\nconfig:\n{cfg}"
            ));
        }
    }
    let forced_count = cfg.matches("forced_login_method").count();
    if forced_count != 1 {
        errs.push(format!(
            "forced_login_method expected 1 occurrence, got {forced_count}\nconfig:\n{cfg}"
        ));
    }
    let feat_count = cfg.matches("\nstandalone_web_search = true").count();
    if feat_count != 1 || cfg.matches("\n[features]\n").count() != 1 {
        errs.push(format!(
            "expected exactly one [features] with one standalone_web_search = true, got {feat_count}\nconfig:\n{cfg}"
        ));
    }
    errs
}

pub fn assert_keep_rebuilt(cfg: &str, ctx_win: i64, limit: i64) {
    let errs = keep_rebuilt_errors(cfg, ctx_win, limit);
    assert!(
        errs.is_empty(),
        "assert_keep_rebuilt failed:\n{}",
        errs.join("\n")
    );
}

pub fn python_toml_argv() -> Vec<OsString> {
    toml_python_argv().expect("Python with tomllib is available on this host")
}

pub async fn assert_valid_toml_file(path: &Path) -> Result<(), String> {
    let argv = python_toml_argv();
    let mut args: Vec<OsString> = argv[1..].to_vec();
    args.push(path.as_os_str().to_os_string());
    let env = child_env_base(&[]);
    let out = run_command_output(argv[0].as_os_str(), &args, &env, None, &[], 30)
        .await
        .map_err(|e| format!("python tomllib run error: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "config is not valid TOML (tomllib rejected):\n{}",
            combined_output(&out)
        ))
    }
}

pub async fn assert_valid_toml(text: &str) -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let p = dir.path().join("config.toml");
    std::fs::write(&p, text.as_bytes()).map_err(|e| e.to_string())?;
    assert_valid_toml_file(&p).await
}

/// Port of `assertValidTOML(t, path, text)` (`grok_script_test.go:644`): parses `path` with Python `tomllib`.
pub async fn assert_valid_toml_at(path: &Path) -> Result<(), String> {
    assert_valid_toml_file(path).await
}

/// Parses `toml_text` with `tomllib` and evaluates `py_expr` with bindings `d`/`toml`/`t` -> parsed dict.
/// Returns Python `str(v)` for strings or `repr(v)` for non-strings on stdout (trailing newline stripped).
pub async fn python_toml_eval(toml_text: &str, py_expr: &str) -> Result<String, String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let p = dir.path().join("config.toml");
    std::fs::write(&p, toml_text.as_bytes()).map_err(|e| e.to_string())?;
    let code = concat!(
        "import sys, tomllib; d = tomllib.load(open(sys.argv[1], 'rb')); ",
        "v = eval(sys.argv[2], {}, {'d': d, 'toml': d, 't': d}); ",
        "print(v if isinstance(v, str) else repr(v))"
    );
    let argv = python_toml_argv();
    let args: Vec<OsString> = vec![
        OsString::from("-I"),
        OsString::from("-c"),
        OsString::from(code),
        p.as_os_str().to_os_string(),
        OsString::from(py_expr),
    ];
    let env = child_env_base(&[]);
    let out = run_command_output(argv[0].as_os_str(), &args, &env, None, &[], 30)
        .await
        .map_err(|e| format!("python tomllib eval error: {e}"))?;
    if out.status.success() {
        let s = String::from_utf8_lossy(&out.stdout).into_owned();
        Ok(s.trim_end_matches(['\r', '\n']).to_string())
    } else {
        Err(combined_output(&out))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrokScriptVariant {
    pub name: &'static str,
    pub endpoint: &'static str,
    pub file: &'static str,
    pub ps1: bool,
}

pub const GROK_SCRIPT_VARIANTS: [GrokScriptVariant; 2] = [
    GrokScriptVariant {
        name: "ps1",
        endpoint: "/__groksetup.ps1",
        file: "grok-setup.ps1",
        ps1: true,
    },
    GrokScriptVariant {
        name: "sh",
        endpoint: "/__groksetup.sh",
        file: "grok-setup.sh",
        ps1: false,
    },
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GrokScriptCase {
    pub name: String,
    pub query: String,
    pub queries: Vec<String>,
    pub seed: BTreeMap<String, String>,
    pub runs: usize,
    pub ctx_win: i32,
    pub compact: i32,
    pub stub_fails: bool,
    pub want: BTreeMap<String, usize>,
    pub forbidden: Vec<String>,
    pub want_out: Vec<String>,
    pub want_manifest: String,
}

pub fn grok_script_cases() -> Vec<GrokScriptCase> {
    vec![
        GrokScriptCase {
            name: "fresh-install-addresses-only".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::new(),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[endpoints]".to_string(), 1usize), ("xai_api_base_url = \"http://127.0.0.1:8081/v1\"".to_string(), 1usize), ("[features]".to_string(), 1usize), ("remote_fetch = false".to_string(), 1usize)]),
            forbidden: vec!["[models]".to_string(), "reasoning_efforts".to_string(), "models_base_url".to_string(), "model = \"".to_string()],
            want_out: Vec::new(),
            want_manifest: "original_config_existed=0\nmanaged_models=\n".to_string(),
        },
        GrokScriptCase {
            name: "v1-migration-cleanup".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[endpoints]\nmodels_base_url = \"http://127.0.0.1:8081/v1\"\n\n[models]\ndefault = \"fable\"\ndefault_reasoning_effort = \"high\"\nweb_search = \"fable-search\"\n\n[model.fable]\nmodel = \"fable\"\nname = \"fable\"\napi_backend = \"responses\"\nreasoning_efforts = [\"low\", \"high\"]\n\n[model.fable-search]\nmodel = \"fable-search\"\nsupports_backend_search = true\n\n[model.\"grok-4.6\"]\nmodel = \"fable\"\n\n[model.grok-4.6]\ntemperature = 0.3\n".to_string()), ("backup-proxy429/config.toml".to_string(), "[models]\ndefault = \"grok-4.6\"\n".to_string()), ("backup-proxy429/manifest.txt".to_string(), "original_config_existed=1\nmanaged_models=fable,fable-search,grok-4.6\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[models]".to_string(), 1usize), ("default = \"grok-4.6\"".to_string(), 1usize), ("web_search".to_string(), 0usize), ("default_reasoning_effort = \"high\"".to_string(), 1usize), ("[model.fable]".to_string(), 0usize), ("[model.fable-search]".to_string(), 0usize), ("[model.\"grok-4.6\"]".to_string(), 1usize), ("[model.grok-4.6]".to_string(), 1usize), ("temperature = 0.3".to_string(), 1usize), ("models_base_url".to_string(), 0usize), ("xai_api_base_url = \"http://127.0.0.1:8081/v1\"".to_string(), 1usize), ("remote_fetch = false".to_string(), 1usize)]),
            forbidden: vec!["fable-search".to_string(), "supports_backend_search".to_string()],
            want_out: vec!["Removed old [model.fable] (written by an earlier proxy429 setup)".to_string(), "Removed old [model.fable-search] (written by an earlier proxy429 setup)".to_string(), "Removed old [model.grok-4.6] (written by an earlier proxy429 setup)".to_string(), "Removed endpoints.models_base_url".to_string(), "Removed models.web_search".to_string(), "Restored models.default from the pre-install backup".to_string()],
            want_manifest: "original_config_existed=1\nmanaged_models=\n".to_string(),
        },
        GrokScriptCase {
            name: "multiline-backup-value-not-restored".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[endpoints]\nmodels_base_url = \"http://old:9/v1\"\n\n[models]\ndefault = \"fable\"\nweb_search = \"fable-search\"\n".to_string()), ("backup-proxy429/config.toml".to_string(), "[models]\ndefault = [\n  \"grok-4.6\",\n]\nweb_search = \"grok-4.6\"\n".to_string()), ("backup-proxy429/manifest.txt".to_string(), "original_config_existed=1\nmanaged_models=fable,fable-search\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("default = ".to_string(), 0usize), ("web_search = \"grok-4.6\"".to_string(), 1usize), ("models_base_url".to_string(), 0usize)]),
            forbidden: Vec::new(),
            want_out: vec!["Removed models.default".to_string(), "Restored models.web_search from the pre-install backup".to_string()],
            want_manifest: "original_config_existed=1\nmanaged_models=\n".to_string(),
        },
        GrokScriptCase {
            name: "v1-migration-rerun-keeps-user-content".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[models]\ndefault = \"fable\"\n\n[model.fable]\nmodel = \"fable\"\n".to_string()), ("backup-proxy429/manifest.txt".to_string(), "original_config_existed=1\nmanaged_models=fable\n".to_string())]),
            runs: 2,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[model.fable]".to_string(), 0usize), ("web_search".to_string(), 0usize)]),
            forbidden: Vec::new(),
            want_out: Vec::new(),
            want_manifest: "original_config_existed=0\nmanaged_models=\n".to_string(),
        },
        GrokScriptCase {
            name: "rewrite-existing-endpoints-and-features".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[endpoints]\nmodels_base_url = \"http://old:9/v1\"\nxai_api_base_url = \"https://api.x.ai/v1\"\ntimeout_ms = 5000\n\n[features]\nremote_fetch = true\ntelemetry = false\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("models_base_url".to_string(), 0usize), ("xai_api_base_url".to_string(), 1usize), ("xai_api_base_url = \"http://127.0.0.1:8081/v1\"".to_string(), 1usize), ("timeout_ms = 5000".to_string(), 1usize), ("telemetry = false".to_string(), 1usize), ("remote_fetch = false".to_string(), 1usize)]),
            forbidden: vec!["http://old:9/v1".to_string(), "api.x.ai".to_string(), "remote_fetch = true".to_string()],
            want_out: vec!["Removed endpoints.models_base_url".to_string(), "Rewrote endpoints.xai_api_base_url".to_string(), "Rewrote features.remote_fetch".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "append-then-idempotent".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::new(),
            runs: 2,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: Vec::new(),
            want_out: vec!["Added [compaction.pruning] retained = \"after_request\"".to_string(), "Kept compaction.pruning.retained".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "rewrite-existing-retained".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction]\nkeep_last_n_turns = 5\n\n[compaction.pruning]\nenabled = true\nkeep_last_n_turns = 3\nretained = \"every_prompt\"\n\n[models]\ndefault = \"old\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize), ("enabled = true".to_string(), 1usize), ("keep_last_n_turns = 3".to_string(), 1usize), ("keep_last_n_turns = 5".to_string(), 1usize)]),
            forbidden: vec!["\"every_prompt\"".to_string()],
            want_out: vec!["Rewrote compaction.pruning.retained".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "insert-key-into-existing-table".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\nenabled = true\n\n[models]\ndefault = \"old\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize), ("enabled = true".to_string(), 1usize)]),
            forbidden: Vec::new(),
            want_out: vec!["Added retained = \"after_request\" to existing [compaction.pruning]".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "insert-key-at-eof".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[models]\ndefault = \"old\"\n\n[compaction.pruning]\nenabled = true\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: Vec::new(),
            want_out: vec!["Added retained = \"after_request\" to existing [compaction.pruning]".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "option-off-leaves-table-alone".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\nretained = \"every_prompt\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"every_prompt\"".to_string(), 1usize)]),
            forbidden: vec!["after_request".to_string()],
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "conflict-top-level-dotted-key".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "compaction.pruning.retained = \"every_prompt\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("compaction.pruning.retained = \"every_prompt\"".to_string(), 1usize), ("[endpoints]".to_string(), 1usize)]),
            forbidden: vec!["[compaction.pruning]".to_string(), "after_request".to_string()],
            want_out: vec!["Cache-friendly edit skipped".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "conflict-inline-pruning-in-compaction".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction]\npruning = { retained = \"every_prompt\" }\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("pruning = { retained = \"every_prompt\" }".to_string(), 1usize)]),
            forbidden: vec!["[compaction.pruning]".to_string(), "after_request".to_string()],
            want_out: vec!["Cache-friendly edit skipped".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "rewrite-quoted-retained".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\n\"retained\" = \"every_prompt\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: vec!["\"every_prompt\"".to_string(), "\"retained\"".to_string()],
            want_out: vec!["Rewrote compaction.pruning.retained".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "multiline-content-not-rewritten".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\nnote = \"\"\"\nretained = \"keep-me\"\n\"\"\"\ntags = [\n  \"retained = keep-me\",\n]\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"keep-me\"".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize), ("\"\"\"".to_string(), 2usize), ("\"retained = keep-me\",".to_string(), 1usize)]),
            forbidden: Vec::new(),
            want_out: vec!["Added retained = \"after_request\" to existing [compaction.pruning]".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "models-multiline-content-not-rewritten".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[models]\nnickname = \"\"\"\ndefault = \"inner\"\n\"\"\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("default = \"inner\"".to_string(), 1usize), ("\"\"\"".to_string(), 2usize), ("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: vec!["model = \"".to_string(), "default = \"fable\"".to_string()],
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "enumeration-failure-skips-model-windows".to_string(),
            query: "?base=http://127.0.0.1:8081/v1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::new(),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: true,
            want: BTreeMap::from([("[endpoints]".to_string(), 1usize), ("[session]".to_string(), 1usize), ("auto_compact_threshold_percent = 95".to_string(), 1usize)]),
            forbidden: vec!["[model.\"".to_string(), "context_window".to_string()],
            want_out: vec!["Could not list Grok's built-in models".to_string(), "per-model context_window writes are skipped".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "baked-window-values".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&ctx=131072&compact=90".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::new(),
            runs: 0,
            ctx_win: 131072,
            compact: 90,
            stub_fails: false,
            want: BTreeMap::new(),
            forbidden: Vec::new(),
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "conflict-inline-no-space".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction]\npruning={retained=\"every_prompt\"}\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("pruning={retained=\"every_prompt\"}".to_string(), 1usize)]),
            forbidden: vec!["[compaction.pruning]".to_string(), "after_request".to_string()],
            want_out: vec!["Cache-friendly edit skipped".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "conflict-quoted-pruning-in-compaction".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction]\n\"pruning\" = { retained = \"every_prompt\" }\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("\"pruning\" = { retained = \"every_prompt\" }".to_string(), 1usize)]),
            forbidden: vec!["[compaction.pruning]".to_string(), "after_request".to_string()],
            want_out: vec!["Cache-friendly edit skipped".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "conflict-top-level-quoted-inline".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "\"compaction\" = { pruning = { retained = \"every_prompt\" } }\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("\"compaction\" = { pruning = { retained = \"every_prompt\" } }".to_string(), 1usize)]),
            forbidden: vec!["[compaction.pruning]".to_string(), "after_request".to_string()],
            want_out: vec!["Cache-friendly edit skipped".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "sibling-dotted-key-still-appends".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "compaction.keep_last_n_turns = 5\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("compaction.keep_last_n_turns = 5".to_string(), 1usize), ("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: Vec::new(),
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "existing-spaced-header".to_string(),
            query: "?base=http://127.0.0.1:8081/v1&cache=1".to_string(),
            queries: Vec::new(),
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction . pruning]\nretained = \"every_prompt\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction . pruning]".to_string(), 1usize), ("[compaction.pruning]".to_string(), 0usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: vec!["\"every_prompt\"".to_string()],
            want_out: vec!["Rewrote compaction.pruning.retained".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "cache-off-removes-table".to_string(),
            query: "".to_string(),
            queries: vec!["?base=http://127.0.0.1:8081/v1&cache=1".to_string(), "?base=http://127.0.0.1:8081/v1&cache=0".to_string()],
            seed: BTreeMap::from([("config.toml".to_string(), "[features]\nremote_fetch = false\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 0usize), ("retained = \"after_request\"".to_string(), 0usize), ("remote_fetch = false".to_string(), 1usize)]),
            forbidden: vec!["after_request".to_string()],
            want_out: vec!["Removed [compaction.pruning] (cache-friendly off".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "cache-off-on-off-round-trip".to_string(),
            query: "".to_string(),
            queries: vec!["?base=http://127.0.0.1:8081/v1&cache=0".to_string(), "?base=http://127.0.0.1:8081/v1&cache=1".to_string(), "?base=http://127.0.0.1:8081/v1&cache=0".to_string()],
            seed: BTreeMap::from([("config.toml".to_string(), "[features]\nremote_fetch = false\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 0usize), ("retained = \"after_request\"".to_string(), 0usize)]),
            forbidden: vec!["after_request".to_string()],
            want_out: vec!["Removed [compaction.pruning] (cache-friendly off".to_string(), "Added [compaction.pruning] retained".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "cache-off-keeps-sibling-keys".to_string(),
            query: "".to_string(),
            queries: vec!["?base=http://127.0.0.1:8081/v1&cache=1".to_string(), "?base=http://127.0.0.1:8081/v1&cache=0".to_string()],
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\nenabled = true\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("enabled = true".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 0usize)]),
            forbidden: Vec::new(),
            want_out: vec!["Removed compaction.pruning.retained (cache-friendly off; other keys kept)".to_string()],
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "cache-off-leaves-user-value".to_string(),
            query: "".to_string(),
            queries: vec!["?base=http://127.0.0.1:8081/v1&cache=0".to_string()],
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\nretained = \"every_prompt\"\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"every_prompt\"".to_string(), 1usize)]),
            forbidden: vec!["after_request".to_string()],
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "cache-off-keeps-commented-table".to_string(),
            query: "".to_string(),
            queries: vec!["?base=http://127.0.0.1:8081/v1&cache=1".to_string(), "?base=http://127.0.0.1:8081/v1&cache=0".to_string()],
            seed: BTreeMap::from([("config.toml".to_string(), "[compaction.pruning]\n# tuned by hand\n".to_string())]),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("# tuned by hand".to_string(), 1usize)]),
            forbidden: vec!["after_request".to_string()],
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
        GrokScriptCase {
            name: "cache-unspecified-leaves-table".to_string(),
            query: "".to_string(),
            queries: vec!["?base=http://127.0.0.1:8081/v1&cache=1".to_string(), "?base=http://127.0.0.1:8081/v1".to_string()],
            seed: BTreeMap::new(),
            runs: 0,
            ctx_win: 0,
            compact: 0,
            stub_fails: false,
            want: BTreeMap::from([("[compaction.pruning]".to_string(), 1usize), ("retained = \"after_request\"".to_string(), 1usize)]),
            forbidden: Vec::new(),
            want_out: Vec::new(),
            want_manifest: "".to_string(),
        },
    ]
}

pub fn grok_case_by_name(name: &str) -> GrokScriptCase {
    grok_script_cases()
        .into_iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("unknown grok script case {name:?}"))
}

pub async fn run_grok_case_both_variants(state: &LogviewState, case_name: &str) {
    run_grok_named_case(state, "ps1", case_name).await;
    run_grok_named_case(state, "sh", case_name).await;
}

pub async fn run_grok_named_case(state: &LogviewState, variant_name: &str, case_name: &str) {
    let v = GROK_SCRIPT_VARIANTS
        .iter()
        .find(|v| v.name == variant_name)
        .unwrap_or_else(|| {
            panic!("unknown grok variant {variant_name:?} (expected \"ps1\" or \"sh\")")
        });
    let c = grok_case_by_name(case_name);
    run_grok_script_case(state, &v, &c).await;
}

fn count_str(haystack: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return haystack.chars().count() + 1;
    }
    haystack.matches(needle).count()
}

/// Ports `runGrokScriptCase` + `execGrokScript` + `assertValidTOML` (`grok_script_test.go:542-704`).
/// Panics with full diagnostic context on ANY failed assertion (never weakens expectations).
pub async fn run_grok_script_case(state: &LogviewState, v: &GrokScriptVariant, c: &GrokScriptCase) {
    if v.ps1 && skip_no_powershell(&format!("grok .ps1 case {}", c.name)) {
        return;
    }
    let dir = tempfile::tempdir().expect("case temp dir");
    let home = dir.path().join("grokhome");
    std::fs::create_dir_all(&home).expect("create GROK_HOME");
    let (stub_native, _stub_msys) = write_grok_stub(dir.path(), c.stub_fails);
    for (name, content) in &c.seed {
        let path = home.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create seed parent dirs");
        }
        std::fs::write(&path, content.as_bytes()).expect("write seed file");
    }
    let mut runs = c.runs;
    if runs == 0 {
        runs = 1;
        if !c.queries.is_empty() {
            runs = c.queries.len();
        }
    }
    let mut all_out = String::new();
    let script_path = dir.path().join(v.file);
    let shim_env_dir = dir.path().join("shim-user-env");
    std::fs::create_dir_all(&shim_env_dir).expect("create shim env dir");
    let shim_env_s = shim_env_dir.to_string_lossy().into_owned();
    for i in 0..runs {
        let mut query = c.query.clone();
        if !c.queries.is_empty() {
            query = c.queries[c.queries.len() - 1].clone();
            if i < c.queries.len() {
                query = c.queries[i].clone();
            }
        }
        let target = format!("{}{}", v.endpoint, query);
        let (code, body) = fetch_script_code_body(state, &target).await;
        assert_eq!(
            code,
            200,
            "baking {} returned HTTP {code}: {}",
            v.file,
            String::from_utf8_lossy(&body)
        );
        if v.ps1 {
            std::fs::write(&script_path, apply_env_shim(&body))
                .expect("write shimmed baked grok ps1");
        } else {
            std::fs::write(&script_path, &body).expect("write baked grok script");
        }

        let run_out = if v.ps1 {
            let home_s = home.to_string_lossy().into_owned();
            let env = ps_child_env(
                dir.path(),
                &[&stub_native],
                &[
                    ("GROK_HOME", home_s.as_str()),
                    ("XAI_API_KEY", "proxy429"),
                    ("PROXY429_TEST_ENV_DIR", shim_env_s.as_str()),
                ],
            );
            run_ps1_with_stdin(&script_path, &[], &env, None, b"", 120).await
        } else {
            let home_msys = msys_forward_path(&home);
            let env = sh_child_env(
                &home,
                &[&stub_native],
                &[
                    ("GROK_HOME", home_msys.as_str()),
                    ("XAI_API_KEY", "proxy429"),
                ],
            );
            run_sh_with_stdin(&script_path, &[], &env, None, b"", 120).await
        };
        match run_out {
            Ok(out) => {
                let text = combined_output(&out);
                if !out.status.success() {
                    panic!(
                        "grok script {} run failed ({:?}):\n{}\nconfig.toml (if any):\n{}",
                        v.file,
                        out.status.code(),
                        text,
                        std::fs::read_to_string(home.join("config.toml")).unwrap_or_default()
                    );
                }
                all_out.push_str(&text);
            }
            Err(e) => panic!("grok script {} timed out / failed to spawn: {e}", v.file),
        }
    }

    let cfg_path = home.join("config.toml");
    let text = read_file_lossy(&cfg_path);
    if let Err(e) = assert_valid_toml_file(&cfg_path).await {
        panic!("grok script produced invalid TOML: {e}\nconfig:\n{text}");
    }

    let mut want: BTreeMap<String, usize> = BTreeMap::new();
    if !c.stub_fails {
        let ctx_win = if c.ctx_win != 0 { c.ctx_win } else { 500_000 };
        let compact = if c.compact != 0 { c.compact } else { 95 };
        want.insert("[session]".to_string(), 1);
        want.insert(format!("auto_compact_threshold_percent = {compact}"), 1);
        want.insert("[model.\"grok-4.6\"]".to_string(), 1);
        want.insert("[model.\"grok-4.5\"]".to_string(), 1);
        want.insert(format!("context_window = {ctx_win}"), 2);
    }
    for (s, n) in &c.want {
        want.insert(s.clone(), *n);
    }

    let mut errs: Vec<String> = Vec::new();
    for (s, n) in &want {
        let got = count_str(&text, s);
        if got != *n {
            errs.push(format!("config.toml {s:?} count {got}, expected {n}"));
        }
    }
    for s in &c.forbidden {
        if text.contains(s.as_str()) {
            errs.push(format!("config.toml must not contain {s:?}"));
        }
    }
    for s in &c.want_out {
        if !all_out.contains(s.as_str()) {
            errs.push(format!("combined script output missing {s:?}"));
        }
    }
    if !c.want_manifest.is_empty() {
        let mp = home.join("backup-proxy429").join("manifest.txt");
        let got = std::fs::read(&mp)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_else(|e| format!("<read error: {e}>"));
        if got != c.want_manifest {
            errs.push(format!(
                "manifest.txt = {got:?}, expected {:?}",
                c.want_manifest
            ));
        }
    }
    assert!(
        errs.is_empty(),
        "grok case {} ({}) failed:\n{}\nconfig.toml:\n{text}\ncombined output:\n{all_out}",
        c.name,
        v.name,
        errs.join("\n")
    );
}
