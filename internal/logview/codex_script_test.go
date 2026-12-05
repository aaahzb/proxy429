package logview

// End-to-end lock for the Windows Codex one-click setup: the baked ps1 script runs against an
// isolated CODEX_HOME. The script has exactly two actions - write the proxy config (Codex keeps
// its own built-in model names) and restore. An install rebuilds config.toml from scratch with
// only the permission/trust settings carried over (approval_policy & co., [projects.*], [windows],
// [sandbox_workspace_write], [permissions.*], [permission_profiles.*]) plus this script's
// [model_providers.proxy429] wiring, the shared window keys (model_context_window and
// model_auto_compact_token_limit = floor(ctx * pct / 100)) and model_catalog_json pointing at the
// script-owned catalog. The catalog is copied from `codex debug models --bundled` with
// use_responses_lite=false (or a built-in fallback list when Codex is not installed), so the
// installed release keeps its models and tool surface plus the hosted web_search tool. A rerun
// refreshes the window values, snapshots the file to backup-proxy429/config.toml.prev and
// rewrites the catalog; a user catalog at the same path is parked in the backup dir and restored
// byte-exact. A user models.json is quarantined on install and put back on restore. The tests pin:
// the install/rerun/restore lifecycle, the catalog-ownership rules, an inline-commented base_url
// and a UTF-8 BOM parsing like the sh side, a reappearing models.json never overwriting the
// quarantine, and a readable abort on duplicate top-level keys. The sh side of the same semantics
// is covered by test/smoke/smoke.sh.

import (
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

// Queries the console generates: install bakes the shared row's values (131072 / 90 ->
// model_auto_compact_token_limit 117964), a later refresh uses new values (200000 / 85 ->
// 170000), and restore is an action, not a model sentinel.
const codexInstallQ = "?base=http://127.0.0.1:8081/v1&ctx=131072&compact=90"
const codexRerunQ = "?base=http://127.0.0.1:8081/v1&ctx=200000&compact=85"
const codexRestoreQ = "?action=restore"

func requirePowershell(t *testing.T) string {
	t.Helper()
	if runtime.GOOS != "windows" {
		t.Skip("ps1 功能测试只在 Windows 上执行（powershell.exe）；sh 侧由 smoke.sh 覆盖")
	}
	p, err := exec.LookPath("powershell.exe")
	if err != nil {
		t.Skip("找不到 powershell.exe，跳过脚本执行测试")
	}
	return p
}

// bakeCodexPS1 runs the real serving handler, exactly like the one-line command the console hands out.
func bakeCodexPS1(t *testing.T, q string) []byte {
	t.Helper()
	code, body := serveCodexScript(t, codexScriptHandler(codexSetupPS1, codexPS1Anchors, false), "/__codexsetup.ps1"+q)
	if code != 200 {
		t.Fatalf("烤制 ps1 状态码 = %d（应为 200）", code)
	}
	return body
}

// runCodexPS1 executes one baked script against home; stdin feeds prompts ("y\n" for restore).
func runCodexPS1(t *testing.T, shell string, script []byte, home, stdin string) (string, error) {
	t.Helper()
	dir := t.TempDir()
	scriptPath := filepath.Join(dir, "codex-setup-baked.ps1")
	if err := os.WriteFile(scriptPath, script, 0o644); err != nil {
		t.Fatalf("写入脚本失败: %v", err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	cmd := exec.CommandContext(ctx, shell, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", scriptPath)
	cmd.Env = envWithOverrides("CODEX_HOME="+home, "PROXY429_SKIP_PROXY_FIX=1")
	cmd.Stdin = strings.NewReader(stdin)
	out, err := cmd.CombinedOutput()
	return string(out), err
}

func mustRunCodexPS1(t *testing.T, shell string, script []byte, home, stdin string) string {
	t.Helper()
	out, err := runCodexPS1(t, shell, script, home, stdin)
	if err != nil {
		t.Fatalf("脚本执行失败: %v\n%s", err, out)
	}
	return out
}

// manifestHasLine reports whether the manifest carries exactly the given key=value line.
func manifestHasLine(t *testing.T, path, line string) bool {
	t.Helper()
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("读取 manifest 失败: %v", err)
	}
	for _, l := range strings.Split(string(data), "\n") {
		if strings.TrimRight(l, "\r") == line {
			return true
		}
	}
	return false
}

// richSeed is a config.toml as left by other tools: a deepseek provider with a token, a second
// provider, model pins, a catalog pointer, and client-state sections a fresh install would not have.
const richSeed = `# user settings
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
`

// assertKeepRebuilt checks the core contract of a rebuild result: only permission/trust material
// plus the proxy wiring and the shared window keys survives.
func assertKeepRebuilt(t *testing.T, cfg string, ctxWin, limit int, modelsPath string) {
	t.Helper()
	for _, want := range []string{
		"approval_policy = \"never\"",
		"sandbox_mode = \"workspace-write\"",
		"[projects.'d:\\work\\demo']",
		"trust_level = \"trusted\"",
		"model_provider = \"proxy429\"",
		"forced_login_method = \"api\"",
		fmt.Sprintf("model_context_window = %d", ctxWin),
		fmt.Sprintf("model_auto_compact_token_limit = %d", limit),
		fmt.Sprintf("model_catalog_json = %q", filepath.ToSlash(modelsPath)),
		"[model_providers.proxy429]",
		"base_url = \"http://127.0.0.1:8081/v1\"",
		"wire_api = \"responses\"",
		"experimental_bearer_token = \"proxy429\"",
	} {
		if !strings.Contains(cfg, want) {
			t.Errorf("重建后 config.toml 缺少 %q\nconfig:\n%s", want, cfg)
		}
	}
	for _, unwanted := range []string{
		"deepseek", "Model_Studio", "model_reasoning_effort", "notify", "~/.codex/models.json",
		"[tui]", "[mcp_servers", "model = \"",
	} {
		if strings.Contains(cfg, unwanted) {
			t.Errorf("重建后 config.toml 不应残留 %q\nconfig:\n%s", unwanted, cfg)
		}
	}
	if n := strings.Count(cfg, "forced_login_method"); n != 1 {
		t.Errorf("forced_login_method 应恰好出现 1 次（接线恒写），实际 %d 次\nconfig:\n%s", n, cfg)
	}
}

// TestCodexScriptWindowLifecyclePS1 drives install -> rerun (new window values) -> restore.
func TestCodexScriptWindowLifecyclePS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	modelsPath := filepath.Join(home, "proxy429-models.json")
	manifestPath := filepath.Join(home, "backup-proxy429", "manifest.txt")
	prevConfig := filepath.Join(home, "backup-proxy429", "config.toml.prev")
	userModels := filepath.Join(home, "models.json")
	userModelsContent := "{\"models\":[{\"slug\":\"deepseek-v4-pro\"}]}\n"
	if err := os.WriteFile(cfgPath, []byte(richSeed), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	if err := os.WriteFile(userModels, []byte(userModelsContent), 0o644); err != nil {
		t.Fatalf("写入用户 models.json 失败: %v", err)
	}

	installScript := bakeCodexPS1(t, codexInstallQ)
	rerunScript := bakeCodexPS1(t, codexRerunQ)
	restoreScript := bakeCodexPS1(t, codexRestoreQ)

	// 1) install: full rebuild with the shared window values; the stale user models.json is
	// quarantined in the backup dir and the pre-install config is backed up byte-exact.
	out1 := mustRunCodexPS1(t, shell, installScript, home, "")
	cfg := readFile(t, cfgPath)
	assertKeepRebuilt(t, cfg, 131072, 117964, modelsPath)
	if !strings.Contains(out1, "Rebuilt config.toml from scratch") || !strings.Contains(out1, "codex app-server daemon restart") {
		t.Errorf("安装输出缺少重建/重启提示:\n%s", out1)
	}
	if !strings.Contains(out1, "Context window: 131072 tokens; auto-compact at 90% (model_auto_compact_token_limit = 117964)") {
		t.Errorf("安装输出缺少窗口取值说明:\n%s", out1)
	}
	if _, err := os.Stat(modelsPath); err != nil {
		t.Errorf("安装应写模型目录文件: %v", err)
	}
	if catalog := readFile(t, modelsPath); !strings.Contains(catalog, "\"models\"") ||
		!strings.Contains(catalog, "\"slug\"") || !strings.Contains(catalog, "\"use_responses_lite\":false") {
		t.Errorf("模型目录缺少 models/slug/use_responses_lite=false:\n%.400s", catalog)
	}
	if _, err := os.Stat(userModels); !os.IsNotExist(err) {
		t.Errorf("安装应把旧 models.json 移到备份目录")
	}
	if b := readFile(t, filepath.Join(home, "backup-proxy429", "models.json")); b != userModelsContent {
		t.Errorf("备份里的 models.json 与原件不一致:\n%s", b)
	}
	if b := readFile(t, filepath.Join(home, "backup-proxy429", "config.toml")); b != richSeed {
		t.Errorf("安装前备份不是原始 config 字节\n得到:\n%s", b)
	}
	if _, err := os.Stat(prevConfig); !os.IsNotExist(err) {
		t.Errorf("首次安装不写 config.toml.prev（安装前备份在 config.toml）")
	}
	for _, line := range []string{
		"script_version=2.1.0", "model_slug=__keep__", "catalog_value=" + filepath.ToSlash(modelsPath),
		"original_config_existed=1", "base_url=http://127.0.0.1:8081/v1",
		"--- config.toml changes ---",
	} {
		if !manifestHasLine(t, manifestPath, line) {
			t.Errorf("安装的 manifest 缺少 %q:\n%s", line, readFile(t, manifestPath))
		}
	}
	assertValidTOML(t, cfgPath, cfg)

	// 2) rerun: the rebuilt file carries the new window values and the previous file is
	// snapshotted for the user; the manifest keeps the version and the keep marker.
	out2 := mustRunCodexPS1(t, shell, rerunScript, home, "")
	refreshed := readFile(t, cfgPath)
	assertKeepRebuilt(t, refreshed, 200000, 170000, modelsPath)
	if strings.Contains(refreshed, "model_context_window = 131072") || strings.Contains(refreshed, "model_auto_compact_token_limit = 117964") {
		t.Errorf("重跑后旧窗口值仍在\nconfig:\n%s", refreshed)
	}
	if !strings.Contains(out2, "Proxy429 wiring refreshed") {
		t.Errorf("重跑输出缺少刷新提示:\n%s", out2)
	}
	if got := readFile(t, prevConfig); got != cfg {
		t.Errorf("重跑应把上一次的 config 存入 config.toml.prev\n之前:\n%s\nprev:\n%s", cfg, got)
	}
	for _, line := range []string{"script_version=2.1.0", "model_slug=__keep__", "catalog_value=" + filepath.ToSlash(modelsPath)} {
		if !manifestHasLine(t, manifestPath, line) {
			t.Errorf("重跑后 manifest 缺少 %q:\n%s", line, readFile(t, manifestPath))
		}
	}
	assertValidTOML(t, cfgPath, refreshed)

	// 3) restore: config bytes return to the seed; models.json comes back; the backup is
	// removed; the legacy catalog file (never written by this install) is left untouched.
	out := mustRunCodexPS1(t, shell, restoreScript, home, "y\n")
	if got := readFile(t, cfgPath); got != richSeed {
		t.Errorf("restore 未恢复原始 config 字节\n得到:\n%s", got)
	}
	if b := readFile(t, userModels); b != userModelsContent {
		t.Errorf("restore 未把 models.json 放回:\n%s", b)
	}
	if _, err := os.Stat(filepath.Dir(manifestPath)); !os.IsNotExist(err) {
		t.Errorf("restore 应删除备份目录")
	}
	if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
		t.Errorf("restore 应删除脚本写的模型目录")
	}
	if !strings.Contains(out, "proxy429-models.json deleted") {
		t.Errorf("restore 应报告目录已删除:\n%s", out)
	}
	if !strings.Contains(out, "models.json restored") {
		t.Errorf("restore 输出缺少 models.json 还原提示:\n%s", out)
	}
}

// TestCodexScriptCatalogOwnershipPS1 locks the catalog-ownership rule: a file at the script's
// catalog path that predates the install is parked in the backup dir, the script writes its own
// user catalog, and restore deletes the script catalog and puts the user's file back byte-exact.
func TestCodexScriptCatalogOwnershipPS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	orig := "approval_policy = \"never\"\n"
	userCatalog := "{\"models\":[{\"slug\":\"my-own-model\"}]}\n"
	cfgPath := filepath.Join(home, "config.toml")
	legacyPath := filepath.Join(home, "proxy429-models.json")
	parkedPath := filepath.Join(home, "backup-proxy429", "proxy429-models.json.user")
	if err := os.WriteFile(cfgPath, []byte(orig), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	if err := os.WriteFile(legacyPath, []byte(userCatalog), 0o644); err != nil {
		t.Fatalf("写入用户目录失败: %v", err)
	}

	installScript := bakeCodexPS1(t, codexInstallQ)
	restoreScript := bakeCodexPS1(t, codexRestoreQ)

	mustRunCodexPS1(t, shell, installScript, home, "")
	cfg := readFile(t, cfgPath)
	if !strings.Contains(cfg, "model_provider = \"proxy429\"") {
		t.Errorf("安装未写 provider\nconfig:\n%s", cfg)
	}
	if !strings.Contains(cfg, fmt.Sprintf("model_catalog_json = %q", filepath.ToSlash(legacyPath))) {
		t.Errorf("安装未写 model_catalog_json\nconfig:\n%s", cfg)
	}
	if b := readFile(t, parkedPath); b != userCatalog {
		t.Errorf("安装未把用户目录原样移入备份:\n%s", b)
	}
	if b := readFile(t, legacyPath); !strings.Contains(b, "\"use_responses_lite\":false") {
		t.Errorf("安装未写脚本目录:\n%.400s", b)
	}

	// a rerun keeps the parked user file and rewrites the script catalog
	out3 := mustRunCodexPS1(t, shell, installScript, home, "")
	if b := readFile(t, parkedPath); b != userCatalog {
		t.Errorf("重跑改动了已隔离的用户目录:\n%s", b)
	}
	if b := readFile(t, legacyPath); !strings.Contains(b, "\"models\"") {
		t.Errorf("重跑未重写脚本目录:\n%.400s", b)
	}
	if !strings.Contains(out3, "Wrote proxy429-models.json") {
		t.Errorf("重跑未报告写入目录:\n%s", out3)
	}

	out := mustRunCodexPS1(t, shell, restoreScript, home, "y\n")
	if b := readFile(t, legacyPath); b != userCatalog {
		t.Errorf("restore 未把用户目录放回:\n%s", b)
	}
	if cfg := readFile(t, cfgPath); cfg != orig {
		t.Errorf("restore 未恢复原始 config 字节\n得到:\n%s", cfg)
	}
	if !strings.Contains(out, "proxy429-models.json restored") {
		t.Errorf("restore 应说明目录已还原:\n%s", out)
	}
}

// TestCodexScriptLegacyPinCleanupPS1 reproduces the state left by the earlier pin install: the
// manifest records catalog_value=<file> while config.toml still carries a model pin, the
// script-written catalog, client-state sections and another provider. One rerun must rebuild the
// file from scratch and delete the legacy catalog the manifest claims; the backup config is not
// consulted, so nothing from the old state comes back.
func TestCodexScriptLegacyPinCleanupPS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	modelsPath := filepath.Join(home, "proxy429-models.json")
	backupDir := filepath.Join(home, "backup-proxy429")
	manifestPath := filepath.Join(backupDir, "manifest.txt")
	cfg := "approval_policy = \"never\"\n" +
		"model_provider = \"proxy429\"\n" +
		"model = \"fable\"\n" +
		"model_catalog_json = \"" + filepath.ToSlash(modelsPath) + "\"\n" +
		"\n" +
		"[model_providers.proxy429]\n" +
		"name = \"Proxy429 Local Proxy\"\n" +
		"base_url = \"http://127.0.0.1:8081/v1\"\n" +
		"wire_api = \"responses\"\n" +
		"\n" +
		"[tui]\n" +
		"model = \"fable\"\n"
	if err := os.MkdirAll(backupDir, 0o755); err != nil {
		t.Fatalf("创建备份目录失败: %v", err)
	}
	if err := os.WriteFile(cfgPath, []byte(cfg), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	if err := os.WriteFile(modelsPath, []byte("{\"models\":[{\"slug\":\"fable\"}]}\n"), 0o644); err != nil {
		t.Fatalf("写入脚本目录失败: %v", err)
	}
	// the backup config itself references the script catalog; a rebuild must ignore it
	if err := os.WriteFile(filepath.Join(backupDir, "config.toml"),
		[]byte("approval_policy = \"never\"\nmodel = \"o3\"\nmodel_catalog_json = \""+filepath.ToSlash(modelsPath)+"\"\n"), 0o644); err != nil {
		t.Fatalf("写入备份 config 失败: %v", err)
	}
	manifest := "script_version=1.3.2\n" +
		"installed_at=2026-12-04 18:00:00\n" +
		"original_config_existed=1\n" +
		"base_url=http://127.0.0.1:8081/v1\n" +
		"codex_home=" + home + "\n" +
		"catalog_value=" + filepath.ToSlash(modelsPath) + "\n" +
		"model_slug=fable\n"
	if err := os.WriteFile(manifestPath, []byte(manifest), 0o644); err != nil {
		t.Fatalf("写入 manifest 失败: %v", err)
	}

	rerunScript := bakeCodexPS1(t, codexInstallQ)
	out := mustRunCodexPS1(t, shell, rerunScript, home, "")
	got := readFile(t, cfgPath)
	if !strings.Contains(got, "approval_policy = \"never\"") {
		t.Errorf("重建应保留 approval_policy\nconfig:\n%s", got)
	}
	if strings.Contains(got, "model = \"") || strings.Contains(got, "\"fable\"") ||
		strings.Contains(got, "[tui]") || strings.Contains(got, "o3") {
		t.Errorf("重建不应恢复任何旧状态（pin/tui/备份里的 model）\nconfig:\n%s", got)
	}
	if !strings.Contains(got, fmt.Sprintf("model_catalog_json = %q", filepath.ToSlash(modelsPath))) {
		t.Errorf("重建应指向脚本目录\nconfig:\n%s", got)
	}
	if catalog := readFile(t, modelsPath); strings.Contains(catalog, "\"fable\"") {
		t.Errorf("重跑未替换遗留目录:\n%.400s", catalog)
	}
	if !strings.Contains(out, "Wrote proxy429-models.json") {
		t.Errorf("重跑应报告写入目录:\n%s", out)
	}
	for _, line := range []string{"script_version=1.3.2", "model_slug=__keep__", "catalog_value=" + filepath.ToSlash(modelsPath)} {
		if !manifestHasLine(t, manifestPath, line) {
			t.Errorf("清理后 manifest 缺少 %q:\n%s", line, readFile(t, manifestPath))
		}
	}
	assertValidTOML(t, cfgPath, got)

	// a second rerun is byte-identical
	mustRunCodexPS1(t, shell, rerunScript, home, "")
	if got2 := readFile(t, cfgPath); got2 != got {
		t.Errorf("清理后的重跑不应再改 config\n之前:\n%s\n之后:\n%s", got, got2)
	}
}

// TestCodexScriptDuplicateKeyPS1 locks the readable abort: duplicate kept top-level keys must
// reach the "duplicate top-level key" Die, not a StrictMode variable exception, and the original
// file stays untouched.
func TestCodexScriptDuplicateKeyPS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	seed := "approval_policy = \"never\"\napproval_policy = \"on-request\"\n"
	if err := os.WriteFile(cfgPath, []byte(seed), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	out, err := runCodexPS1(t, shell, bakeCodexPS1(t, codexInstallQ), home, "")
	if err == nil {
		t.Fatalf("重复顶层键应中止安装:\n%s", out)
	}
	if !strings.Contains(out, "duplicate top-level key") {
		t.Errorf("应给出 duplicate top-level key 的可读错误，而不是变量异常:\n%s", out)
	}
	if strings.Contains(out, "cannot be retrieved") {
		t.Errorf("StrictMode 变量异常泄漏到了用户输出:\n%s", out)
	}
	if got := readFile(t, cfgPath); got != seed {
		t.Errorf("中止后原始 config 应保持不变:\n%s", got)
	}
	if matches, _ := filepath.Glob(filepath.Join(home, "*.proxy429-tmp")); len(matches) > 0 {
		t.Errorf("中止后残留临时文件: %v", matches)
	}
}

// TestCodexScriptFreshMachinePS1 locks the fresh-machine path: the first install creates
// config.toml itself (no pre-install backup is stored), a later rerun rebuilds without reading
// any backup, and restore deletes the file this script created.
func TestCodexScriptFreshMachinePS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	modelsPath := filepath.Join(home, "proxy429-models.json")
	manifestPath := filepath.Join(home, "backup-proxy429", "manifest.txt")

	out1 := mustRunCodexPS1(t, shell, bakeCodexPS1(t, codexInstallQ), home, "")
	cfg := readFile(t, cfgPath)
	if !strings.Contains(cfg, "model_provider = \"proxy429\"") || !strings.Contains(cfg, "model_context_window = 131072") {
		t.Errorf("新机器安装应写 provider 接线和窗口值\nconfig:\n%s", cfg)
	}
	if _, err := os.Stat(modelsPath); err != nil {
		t.Errorf("安装应写模型目录文件: %v", err)
	}
	if _, err := os.Stat(filepath.Join(home, "backup-proxy429", "config.toml")); !os.IsNotExist(err) {
		t.Fatalf("安装自己创建的 config 不应被当作安装前备份")
	}
	if !strings.Contains(out1, "config.toml does not exist; a new one will be created") {
		t.Errorf("新机器安装输出缺少说明:\n%s", out1)
	}
	if !manifestHasLine(t, manifestPath, "original_config_existed=0") {
		t.Errorf("新机器安装的 manifest 应记录 original_config_existed=0:\n%s", readFile(t, manifestPath))
	}

	out := mustRunCodexPS1(t, shell, bakeCodexPS1(t, codexRerunQ), home, "")
	cfg = readFile(t, cfgPath)
	if strings.Contains(cfg, "model_context_window = 131072") || !strings.Contains(cfg, "model_auto_compact_token_limit = 170000") {
		t.Errorf("重跑应刷新窗口值\nconfig:\n%s", cfg)
	}
	if !strings.Contains(cfg, "model_provider = \"proxy429\"") || !strings.Contains(cfg, "[model_providers.proxy429]") {
		t.Errorf("重跑应写出 provider 接线\nconfig:\n%s", cfg)
	}
	if !strings.Contains(out, "Proxy429 wiring refreshed") {
		t.Errorf("重跑输出缺少刷新提示:\n%s", out)
	}
	if strings.Contains(out, "Cannot find path") || strings.Contains(out, "cannot be retrieved") {
		t.Errorf("缺失的备份 config 泄漏了原始 PowerShell 异常:\n%s", out)
	}
	if !manifestHasLine(t, manifestPath, "model_slug=__keep__") || !manifestHasLine(t, manifestPath, "catalog_value="+filepath.ToSlash(modelsPath)) {
		t.Errorf("重跑后 manifest 应记录 keep 和目录路径:\n%s", readFile(t, manifestPath))
	}
	assertValidTOML(t, cfgPath, cfg)

	// restore on a machine that had no config: the script-created file is deleted again.
	mustRunCodexPS1(t, shell, bakeCodexPS1(t, codexRestoreQ), home, "y\n")
	if _, err := os.Stat(cfgPath); !os.IsNotExist(err) {
		t.Errorf("安装前无 config 的机器，restore 应删除脚本创建的 config.toml")
	}
	if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
		t.Errorf("安装前无 config 的机器，restore 应删除脚本写入的模型目录")
	}
}

// TestCodexScriptMenuBomAndCommentPS1 locks two parsing edges plus the interactive menu: a UTF-8
// BOM at the start of config.toml must not hide the first key, and with no baked address the
// menu appears (backup present); choosing 1 refreshes the config, recovering the base_url from
// the existing provider block (comment stripped), which beats the manifest's stale value.
func TestCodexScriptMenuBomAndCommentPS1(t *testing.T) {
	shell := requirePowershell(t)
	// the old provider line as double- and single-quoted TOML, both with an inline comment
	for _, tc := range []struct{ name, line string }{
		{"double-quoted", "base_url = \"http://127.0.0.1:9999/v1\" # laptop\n"},
		{"single-quoted", "base_url = 'http://127.0.0.1:9999/v1' # laptop\n"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			home := t.TempDir()
			cfgPath := filepath.Join(home, "config.toml")
			manifestPath := filepath.Join(home, "backup-proxy429", "manifest.txt")
			seed := "\xef\xbb\xbfapproval_policy = \"never\"\n" +
				"\n" +
				"[model_providers.proxy429]\n" +
				"name = \"Proxy429 Local Proxy\"\n" +
				tc.line +
				"wire_api = \"responses\"\n"
			if err := os.WriteFile(cfgPath, []byte(seed), 0o644); err != nil {
				t.Fatalf("写入种子 config 失败: %v", err)
			}
			// a manifest makes the script treat this as a rerun; without a baked address the
			// menu appears, and choosing 1 refreshes. The manifest's stale base_url must lose
			// to the value recovered from the provider block.
			if err := os.MkdirAll(filepath.Dir(manifestPath), 0o755); err != nil {
				t.Fatalf("创建备份目录失败: %v", err)
			}
			manifest := "script_version=2.0.0\n" +
				"original_config_existed=1\n" +
				"base_url=http://127.0.0.1:19999/v1\n" +
				"catalog_value=\n" +
				"model_slug=__keep__\n"
			if err := os.WriteFile(manifestPath, []byte(manifest), 0o644); err != nil {
				t.Fatalf("写入 manifest 失败: %v", err)
			}
			out := mustRunCodexPS1(t, shell, bakeCodexPS1(t, "?ctx=131072&compact=90"), home, "1\n")
			if !strings.Contains(out, "Choose an action:") {
				t.Errorf("无烤制地址且有备份时应出现 1/2 菜单:\n%s", out)
			}
			cfg := readFile(t, cfgPath)
			if !strings.Contains(cfg, "approval_policy = \"never\"") {
				t.Errorf("重建丢失了 BOM 后的第一个键\nconfig:\n%s\n脚本输出:\n%s", cfg, out)
			}
			if strings.Contains(cfg, "laptop") || !strings.Contains(cfg, "base_url = \"http://127.0.0.1:9999/v1\"\n") {
				t.Errorf("重建未从旧 provider 块恢复干净的 base_url\nconfig:\n%s", cfg)
			}
			if !strings.Contains(cfg, "model_context_window = 131072") || !strings.Contains(cfg, "model_auto_compact_token_limit = 117964") {
				t.Errorf("菜单重跑也应写入烤制的窗口值\nconfig:\n%s", cfg)
			}
			if !manifestHasLine(t, manifestPath, "base_url=http://127.0.0.1:9999/v1") {
				t.Errorf("manifest 的 base_url 未同步为 provider 块里的值:\n%s", readFile(t, manifestPath))
			}
			if _, err := os.Stat(filepath.Join(home, "proxy429-models.json")); err != nil {
				t.Errorf("菜单重跑也应写模型目录: %v", err)
			}
			if strings.HasPrefix(cfg, "\xef\xbb\xbf") {
				t.Errorf("重建输出仍带 BOM")
			}
			assertValidTOML(t, cfgPath, cfg)
		})
	}
}

// TestCodexScriptQuarantineNeverOverwritesPS1 locks the restore-point guarantee: a models.json
// that reappears before a later run must not replace the quarantined pre-install file - it is
// parked beside it (models.json.later2) - and restore still writes the original back.
func TestCodexScriptQuarantineNeverOverwritesPS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	userModels := filepath.Join(home, "models.json")
	backupModels := filepath.Join(home, "backup-proxy429", "models.json")
	first := "{\"models\":[{\"slug\":\"first\"}]}\n"
	second := "{\"models\":[{\"slug\":\"second\"}]}\n"
	if err := os.WriteFile(cfgPath, []byte("approval_policy = \"never\"\n"), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	if err := os.WriteFile(userModels, []byte(first), 0o644); err != nil {
		t.Fatalf("写入用户 models.json 失败: %v", err)
	}
	script := bakeCodexPS1(t, codexInstallQ)
	mustRunCodexPS1(t, shell, script, home, "")
	if b := readFile(t, backupModels); b != first {
		t.Fatalf("首次安装的隔离备份不是原件:\n%s", b)
	}

	// a different catalog appears before the next run: park it, keep the original
	if err := os.WriteFile(userModels, []byte(second), 0o644); err != nil {
		t.Fatalf("重建用户 models.json 失败: %v", err)
	}
	out := mustRunCodexPS1(t, shell, script, home, "")
	if b := readFile(t, backupModels); b != first {
		t.Errorf("重跑覆盖了隔离的原始 models.json\n得到:\n%s", b)
	}
	if b := readFile(t, backupModels+".later2"); b != second {
		t.Errorf("重新出现的 models.json 没有原样存放到 models.json.later2:\n%s", b)
	}
	if _, err := os.Stat(userModels); !os.IsNotExist(err) {
		t.Errorf("重跑应把重新出现的 models.json 移走")
	}
	if !strings.Contains(out, "Moved the old model catalog (models.json)") {
		t.Errorf("重跑未报告 models.json 隔离:\n%s", out)
	}

	// an identical duplicate is dropped without spawning yet another copy
	if err := os.WriteFile(userModels, []byte(first), 0o644); err != nil {
		t.Fatalf("再次写入 models.json 失败: %v", err)
	}
	mustRunCodexPS1(t, shell, script, home, "")
	if _, err := os.Stat(backupModels + ".later3"); !os.IsNotExist(err) {
		t.Errorf("与备份相同的 models.json 不应再生成 models.json.later3")
	}

	mustRunCodexPS1(t, shell, bakeCodexPS1(t, codexRestoreQ), home, "y\n")
	if b := readFile(t, userModels); b != first {
		t.Errorf("restore 应放回安装前的 models.json\n得到:\n%s", b)
	}
}

func readFile(t *testing.T, path string) string {
	t.Helper()
	b, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("读取 %s 失败: %v", path, err)
	}
	return string(b)
}
