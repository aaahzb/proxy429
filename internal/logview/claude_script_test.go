package logview

// End-to-end lock for the Claude Code one-click setup scripts, executed against an isolated
// CLAUDE_CONFIG_DIR and a shimmed User environment: the environment is stored as files under
// PROXY429_TEST_ENV_DIR instead of the registry, so a test run can never touch the real account.
// The ps1 variant is textually rewritten ([Environment]:: -> [Proxy429Test.Env]::) and prefixed
// with a small Add-Type shim; the shell variant writes a marked block into a temp HOME's bash rc
// file (.bashrc on Linux, .bash_profile on macOS where login shells read it).
// Pinned here: the env-v2 manifest (exact key order, pre-install side captured once and kept
// across refreshes), the shared window value = floor(ctx * pct / 100), ANTHROPIC_MODEL never
// written (warned about only), restore reverting only values that still equal what the setup
// wrote (a user edit survives, the token is never echoed), and the env-v1 upgrade path
// (installing over a legacy manifest reverts the model pin; a v1 manifest still restores).

import (
	"bytes"
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
)

// claudeEnvShim replaces [Environment]:: in the served ps1. Values live as one file per
// name+scope under PROXY429_TEST_ENV_DIR, so machine/process lookups are hermetic too.
const claudeEnvShim = `Add-Type -TypeDefinition @'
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

`

func bakeClaudePS1(t *testing.T, q string) []byte {
	t.Helper()
	code, body := serveCodexScript(t, claudeScriptHandler(claudeSetupPS1, claudePS1Anchors, false), "/__claudesetup.ps1"+q)
	if code != 200 {
		t.Fatalf("烤制 ps1 状态码 = %d（应为 200）", code)
	}
	return body
}

// runClaudePS1 runs one baked ps1 with the environment shim; stdin feeds prompts ("y\n").
func runClaudePS1(t *testing.T, shell string, script []byte, home, envDir, stdin string) (string, error) {
	t.Helper()
	dir := t.TempDir()
	scriptPath := filepath.Join(dir, "claude-setup-baked.ps1")
	wrapper := claudeEnvShim + string(bytes.ReplaceAll(script, []byte("[Environment]::"), []byte("[Proxy429Test.Env]::")))
	if err := os.WriteFile(scriptPath, []byte(wrapper), 0o644); err != nil {
		t.Fatalf("写入脚本失败: %v", err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	cmd := exec.CommandContext(ctx, shell, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", scriptPath)
	cmd.Env = envWithOverrides("CLAUDE_CONFIG_DIR="+home, "PROXY429_TEST_ENV_DIR="+envDir)
	cmd.Stdin = strings.NewReader(stdin)
	out, err := cmd.CombinedOutput()
	return string(out), err
}

func mustRunClaudePS1(t *testing.T, shell string, script []byte, home, envDir, stdin string) string {
	t.Helper()
	out, err := runClaudePS1(t, shell, script, home, envDir, stdin)
	if err != nil {
		t.Fatalf("脚本执行失败: %v\n%s", err, out)
	}
	return out
}

// seedUserEnv writes one User-scope value into the shim (the pre-install state).
func seedUserEnv(t *testing.T, envDir, name, value string) {
	t.Helper()
	dir := filepath.Join(envDir, "User")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatalf("创建 shim 环境目录失败: %v", err)
	}
	if err := os.WriteFile(filepath.Join(dir, name), []byte(value), 0o644); err != nil {
		t.Fatalf("写入 shim 环境变量 %s 失败: %v", name, err)
	}
}

func assertUserEnv(t *testing.T, envDir, name, want string) {
	t.Helper()
	b, err := os.ReadFile(filepath.Join(envDir, "User", name))
	if err != nil {
		t.Errorf("shim 用户环境变量 %s 读取失败: %v", name, err)
		return
	}
	if string(b) != want {
		t.Errorf("shim 用户环境变量 %s = %q（应为 %q）", name, string(b), want)
	}
}

func assertUserEnvUnset(t *testing.T, envDir, name string) {
	t.Helper()
	if _, err := os.Stat(filepath.Join(envDir, "User", name)); !os.IsNotExist(err) {
		b, _ := os.ReadFile(filepath.Join(envDir, "User", name))
		t.Errorf("shim 用户环境变量 %s 应为未设置，实际 %q", name, string(b))
	}
}

// TestClaudeScriptPS1Lifecycle drives install -> refresh -> restore with pre-existing values:
// the manifest captures the pre-install side once, the window variable follows the console row,
// and ANTHROPIC_MODEL (set by the user) is warned about but never touched.
func TestClaudeScriptPS1Lifecycle(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	envDir := t.TempDir()
	seedUserEnv(t, envDir, "ANTHROPIC_BASE_URL", "http://old:1234")
	seedUserEnv(t, envDir, "ANTHROPIC_AUTH_TOKEN", "real-key-TEST-ONLY")
	seedUserEnv(t, envDir, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", "111")
	seedUserEnv(t, envDir, "ANTHROPIC_MODEL", "claude-opus-pin")

	manifestPath := filepath.Join(home, "backup-proxy429", "manifest.txt")
	out1 := mustRunClaudePS1(t, shell, bakeClaudePS1(t, "?base=http://127.0.0.1:8080&ctx=131072&compact=90"), home, envDir, "")
	wantManifest := "format=env-v2\n" +
		"prev_base_url=http://old:1234\n" +
		"wrote_base_url=http://127.0.0.1:8080\n" +
		"prev_auth_token=real-key-TEST-ONLY\n" +
		"wrote_auth_token=proxy429\n" +
		"prev_auto_compact_window=111\n" +
		"wrote_auto_compact_window=117964\n"
	if got := readFile(t, manifestPath); got != wantManifest {
		t.Errorf("env-v2 manifest 内容 = %q（应为 %q）", got, wantManifest)
	}
	assertUserEnv(t, envDir, "ANTHROPIC_BASE_URL", "http://127.0.0.1:8080")
	assertUserEnv(t, envDir, "ANTHROPIC_AUTH_TOKEN", "proxy429")
	assertUserEnv(t, envDir, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", "117964")
	assertUserEnv(t, envDir, "ANTHROPIC_MODEL", "claude-opus-pin")
	if !strings.Contains(out1, "CLAUDE_CODE_AUTO_COMPACT_WINDOW=117964") {
		t.Errorf("安装输出缺少窗口值:\n%s", out1)
	}
	if !strings.Contains(out1, "ANTHROPIC_MODEL is set") {
		t.Errorf("安装应警告用户自设的 ANTHROPIC_MODEL:\n%s", out1)
	}

	// refresh: the pre-install side never changes; only the wrote side follows the new row.
	mustRunClaudePS1(t, shell, bakeClaudePS1(t, "?base=http://127.0.0.1:8080&ctx=200000&compact=85"), home, envDir, "")
	assertUserEnv(t, envDir, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", "170000")
	wantRefreshed := strings.Replace(wantManifest, "wrote_auto_compact_window=117964", "wrote_auto_compact_window=170000", 1)
	if got := readFile(t, manifestPath); got != wantRefreshed {
		t.Errorf("刷新后 manifest 内容 = %q（应为 %q）", got, wantRefreshed)
	}

	// restore: seeded values come back; ANTHROPIC_MODEL stays the user's; the token is hidden.
	out3 := mustRunClaudePS1(t, shell, bakeClaudePS1(t, "?action=restore"), home, envDir, "y\n")
	assertUserEnv(t, envDir, "ANTHROPIC_BASE_URL", "http://old:1234")
	assertUserEnv(t, envDir, "ANTHROPIC_AUTH_TOKEN", "real-key-TEST-ONLY")
	assertUserEnv(t, envDir, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", "111")
	assertUserEnv(t, envDir, "ANTHROPIC_MODEL", "claude-opus-pin")
	if _, err := os.Stat(filepath.Join(home, "backup-proxy429")); !os.IsNotExist(err) {
		t.Errorf("restore 应删除备份目录")
	}
	if !strings.Contains(out3, "ANTHROPIC_BASE_URL restored to 'http://old:1234'") {
		t.Errorf("restore 输出缺少恢复提示:\n%s", out3)
	}
	if !strings.Contains(out3, "(hidden)") {
		t.Errorf("restore 列表应隐藏 token 值:\n%s", out3)
	}
	if strings.Contains(out3, "real-key-TEST-ONLY") {
		t.Errorf("restore 不应回显真实 token:\n%s", out3)
	}
}

// TestClaudeScriptPS1RestoreLeavesEditedValue locks the same rule as the Grok script's key
// handling: a value the user changed after installation is left alone; the variables still
// holding the setup's own values are removed again.
func TestClaudeScriptPS1RestoreLeavesEditedValue(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	envDir := t.TempDir()

	// nothing seeded: every prev side is __UNSET__; defaults 262144 / 95 -> 249036.
	mustRunClaudePS1(t, shell, bakeClaudePS1(t, "?base=http://127.0.0.1:8080&ctx=262144&compact=95"), home, envDir, "")
	assertUserEnv(t, envDir, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", "249036")

	// the user edits the address after installation
	seedUserEnv(t, envDir, "ANTHROPIC_BASE_URL", "http://custom:9999")
	out := mustRunClaudePS1(t, shell, bakeClaudePS1(t, "?action=restore"), home, envDir, "y\n")
	assertUserEnv(t, envDir, "ANTHROPIC_BASE_URL", "http://custom:9999")
	if !strings.Contains(out, "ANTHROPIC_BASE_URL is no longer the value the setup wrote; left untouched.") {
		t.Errorf("restore 应说明用户改动过的值保持原样:\n%s", out)
	}
	// the untouched variables go back to unset (the pre-install state was unset)
	assertUserEnvUnset(t, envDir, "ANTHROPIC_AUTH_TOKEN")
	assertUserEnvUnset(t, envDir, "CLAUDE_CODE_AUTO_COMPACT_WINDOW")
	if _, err := os.Stat(filepath.Join(home, "backup-proxy429")); !os.IsNotExist(err) {
		t.Errorf("restore 应删除备份目录")
	}
}

// TestClaudeScriptPS1LegacyV1Upgrade: installing over an env-v1 manifest reverts the model pin
// that old script wrote (only while the variable still holds the written value), records the
// v1 pre-install side in the new env-v2 manifest, and that manifest still restores.
func TestClaudeScriptPS1LegacyV1Upgrade(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	envDir := t.TempDir()
	manifestDir := filepath.Join(home, "backup-proxy429")
	if err := os.MkdirAll(manifestDir, 0o755); err != nil {
		t.Fatalf("创建备份目录失败: %v", err)
	}
	legacy := "format=env-v1\n" +
		"prev_base_url=__UNSET__\n" +
		"wrote_base_url=http://127.0.0.1:8080\n" +
		"prev_auth_token=__UNSET__\n" +
		"wrote_auth_token=proxy429\n" +
		"prev_model=__UNSET__\n" +
		"wrote_model=claude-opus-legacy\n"
	if err := os.WriteFile(filepath.Join(manifestDir, "manifest.txt"), []byte(legacy), 0o644); err != nil {
		t.Fatalf("写入旧 manifest 失败: %v", err)
	}
	seedUserEnv(t, envDir, "ANTHROPIC_BASE_URL", "http://127.0.0.1:8080")
	seedUserEnv(t, envDir, "ANTHROPIC_AUTH_TOKEN", "proxy429")
	seedUserEnv(t, envDir, "ANTHROPIC_MODEL", "claude-opus-legacy")

	out := mustRunClaudePS1(t, shell, bakeClaudePS1(t, "?base=http://127.0.0.1:8080&ctx=131072&compact=90"), home, envDir, "")
	if !strings.Contains(out, "reverted ANTHROPIC_MODEL pinned by the previous setup (removed)") {
		t.Errorf("覆盖 env-v1 安装应撤销旧脚本的模型 pin:\n%s", out)
	}
	assertUserEnvUnset(t, envDir, "ANTHROPIC_MODEL")
	assertUserEnv(t, envDir, "CLAUDE_CODE_AUTO_COMPACT_WINDOW", "117964")
	wantManifest := "format=env-v2\n" +
		"prev_base_url=__UNSET__\n" +
		"wrote_base_url=http://127.0.0.1:8080\n" +
		"prev_auth_token=__UNSET__\n" +
		"wrote_auth_token=proxy429\n" +
		"prev_auto_compact_window=__UNSET__\n" +
		"wrote_auto_compact_window=117964\n"
	manifestPath := filepath.Join(manifestDir, "manifest.txt")
	if got := readFile(t, manifestPath); got != wantManifest {
		t.Errorf("升级后的 env-v2 manifest 内容 = %q（应为 %q）", got, wantManifest)
	}

	mustRunClaudePS1(t, shell, bakeClaudePS1(t, "?action=restore"), home, envDir, "y\n")
	assertUserEnvUnset(t, envDir, "ANTHROPIC_BASE_URL")
	assertUserEnvUnset(t, envDir, "ANTHROPIC_AUTH_TOKEN")
	assertUserEnvUnset(t, envDir, "CLAUDE_CODE_AUTO_COMPACT_WINDOW")
	assertUserEnvUnset(t, envDir, "ANTHROPIC_MODEL")
}

// TestClaudeScriptSHLifecycle drives the shell variant install -> refresh -> restore against a
// temp HOME: the marked block (with the shared window value) is appended once, rewritten in
// place on refresh, and removed again on restore, while unrelated rc lines survive throughout.
func TestClaudeScriptSHLifecycle(t *testing.T) {
	shell, skip := grokShell(t, false)
	if skip != "" {
		t.Skip(skip)
	}
	home := t.TempDir()
	// The script picks the rc file by uname -s + SHELL; the test pins SHELL=/bin/bash, so the
	// only branch that varies with the host is macOS writing .bash_profile (login shells).
	rcName := ".bashrc"
	if runtime.GOOS == "darwin" {
		rcName = ".bash_profile"
	}
	rcPath := filepath.Join(home, rcName)
	seed := "# user line\nexport FOO=1\n"
	if err := os.WriteFile(rcPath, []byte(seed), 0o644); err != nil {
		t.Fatalf("写入种子 %s 失败: %v", rcName, err)
	}
	homeMSYS := msysPath(home)

	run := func(script []byte, stdin string) string {
		t.Helper()
		dir := t.TempDir()
		scriptPath := filepath.Join(dir, "claude-setup-baked.sh")
		// The handler normalizes CRLF; the file itself must also be LF for bash.
		if err := os.WriteFile(scriptPath, script, 0o755); err != nil {
			t.Fatalf("写入脚本失败: %v", err)
		}
		ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
		defer cancel()
		cmd := exec.CommandContext(ctx, shell, msysPath(scriptPath))
		cmd.Env = envWithOverrides(
			"HOME="+homeMSYS,
			"SHELL=/bin/bash",
			"PATH=/usr/local/bin:/usr/bin:/bin",
			"CLAUDE_CONFIG_DIR=",
			"ANTHROPIC_MODEL=",
			"ANTHROPIC_API_KEY=",
		)
		cmd.Stdin = strings.NewReader(stdin)
		out, err := cmd.CombinedOutput()
		if err != nil {
			t.Fatalf("脚本执行失败: %v\n%s", err, out)
		}
		return string(out)
	}

	blockOpen := "# >>> proxy429 claude code setup >>>"
	bakeSH := func(q string) []byte {
		t.Helper()
		code, body := serveCodexScript(t, claudeScriptHandler(claudeSetupSH, claudeSHAnchors, true), "/__claudesetup.sh"+q)
		if code != 200 {
			t.Fatalf("烤制 sh 状态码 = %d（应为 200）", code)
		}
		return body
	}

	out1 := run(bakeSH("?base=http://127.0.0.1:8080&ctx=131072&compact=90"), "")
	rc := readFile(t, rcPath)
	if strings.Count(rc, blockOpen) != 1 {
		t.Errorf("安装后 %s 应恰有一个 proxy429 块（%q 出现 %d 次）:\n%s", rcName, blockOpen, strings.Count(rc, blockOpen), rc)
	}
	for _, want := range []string{
		"export FOO=1",
		"export ANTHROPIC_BASE_URL='http://127.0.0.1:8080'",
		"export ANTHROPIC_AUTH_TOKEN='proxy429'",
		"export CLAUDE_CODE_AUTO_COMPACT_WINDOW='117964'",
	} {
		if !strings.Contains(rc, want) {
			t.Errorf("%s 缺少 %q\n%s", rcName, want, rc)
		}
	}
	if strings.Contains(rc, "ANTHROPIC_MODEL") {
		t.Errorf("%s 不应写入模型名:\n%s", rcName, rc)
	}
	if !strings.Contains(out1, "CLAUDE_CODE_AUTO_COMPACT_WINDOW=117964") {
		t.Errorf("安装输出缺少窗口值:\n%s", out1)
	}
	manifestPath := filepath.Join(home, ".claude", "backup-proxy429", "manifest.txt")
	wantManifest := fmt.Sprintf("format=rc-v1\nrc_file=%s/%s\n", homeMSYS, rcName)
	if got := readFile(t, manifestPath); got != wantManifest {
		t.Errorf("rc-v1 manifest 内容 = %q（应为 %q）", got, wantManifest)
	}

	// refresh: the block is rewritten in place, not duplicated; the window value follows.
	run(bakeSH("?base=http://127.0.0.1:8080&ctx=200000&compact=85"), "")
	rc = readFile(t, rcPath)
	if strings.Count(rc, blockOpen) != 1 {
		t.Errorf("刷新后 %s 仍应恰有一个 proxy429 块:\n%s", rcName, rc)
	}
	for _, want := range []string{"export FOO=1", "export CLAUDE_CODE_AUTO_COMPACT_WINDOW='170000'"} {
		if !strings.Contains(rc, want) {
			t.Errorf("刷新后 %s 缺少 %q\n%s", rcName, want, rc)
		}
	}
	if strings.Contains(rc, "117964") {
		t.Errorf("刷新后旧窗口值仍在:\n%s", rc)
	}

	// restore: the block disappears, the user's own lines stay, the backup dir is deleted.
	run(bakeSH("?action=restore"), "y\n")
	rc = readFile(t, rcPath)
	if strings.Contains(rc, blockOpen) || strings.Contains(rc, "ANTHROPIC_BASE_URL") {
		t.Errorf("restore 后 %s 仍含 proxy429 块:\n%s", rcName, rc)
	}
	if !strings.Contains(rc, "export FOO=1") || !strings.Contains(rc, "# user line") {
		t.Errorf("restore 丢弃了用户的 %s 内容:\n%s", rcName, rc)
	}
	if _, err := os.Stat(filepath.Join(home, ".claude", "backup-proxy429")); !os.IsNotExist(err) {
		t.Errorf("restore 应删除备份目录")
	}
}
