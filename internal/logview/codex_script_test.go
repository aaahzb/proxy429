package logview

// End-to-end lock for the Windows Codex one-click setup: the baked ps1 script runs against an
// isolated CODEX_HOME. Keep mode (model=__keep__) is a fresh-install rebuild: config.toml is
// rebuilt from scratch with only the permission/trust settings carried over (approval_policy &
// co., [projects.*], [windows], [sandbox_workspace_write], [permissions.*], [permission_profiles.*])
// plus this script's [model_providers.proxy429] wiring; every other provider (deepseek, ...),
// model pin, catalog, and client-state section ([tui], [mcp_servers.*], ...) is dropped, and a
// stale user models.json is moved to backup-proxy429 so restore can put it back. The tests pin:
// the rebuild itself (first install and rerun produce identical bytes), the pin fast path still
// writing model+model_catalog_json, a keep rerun undoing an earlier pin, a user-owned catalog
// file surviving every keep path (pin mode still refuses it), restore returning the original
// config byte-exact with models.json restored, an inline-commented base_url and a UTF-8 BOM
// parsing like the sh side, a reappearing models.json never overwriting the quarantine, and a
// readable abort on duplicate top-level keys.
// The sh side of the same semantics is covered by test/smoke/smoke.sh.

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
)

const codexKeepQ = "?base=http://127.0.0.1:8081/v1&model=__keep__"
const codexPinQ = "?base=http://127.0.0.1:8081/v1&model=fable&catalog=gpt-5-codex,fable&ctx=131072&compact=90"
const codexRestoreQ = "?model=__restore__"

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

// assertKeepRebuilt checks the core contract of a keep rebuild result: only permission/trust
// material plus the proxy wiring survives.
func assertKeepRebuilt(t *testing.T, cfg string) {
	t.Helper()
	for _, want := range []string{
		"approval_policy = \"never\"",
		"sandbox_mode = \"workspace-write\"",
		"[projects.'d:\\work\\demo']",
		"trust_level = \"trusted\"",
		"model_provider = \"proxy429\"",
		"forced_login_method = \"api\"",
		"[model_providers.proxy429]",
		"base_url = \"http://127.0.0.1:8081/v1\"",
		"wire_api = \"responses\"",
		"experimental_bearer_token = \"proxy429\"",
	} {
		if !strings.Contains(cfg, want) {
			t.Errorf("keep 重建后 config.toml 缺少 %q\nconfig:\n%s", want, cfg)
		}
	}
	for _, unwanted := range []string{
		"deepseek", "Model_Studio", "model_reasoning_effort", "notify", "model_catalog_json",
		"[tui]", "[mcp_servers", "model = \"",
	} {
		if strings.Contains(cfg, unwanted) {
			t.Errorf("keep 重建后 config.toml 不应残留 %q\nconfig:\n%s", unwanted, cfg)
		}
	}
	if n := strings.Count(cfg, "forced_login_method"); n != 1 {
		t.Errorf("forced_login_method 应恰好出现 1 次（接线恒写），实际 %d 次\nconfig:\n%s", n, cfg)
	}
}

// TestCodexScriptKeepLifecyclePS1 drives keep install → pin switch → keep rerun → restore.
func TestCodexScriptKeepLifecyclePS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	modelsPath := filepath.Join(home, "proxy429-models.json")
	manifestPath := filepath.Join(home, "backup-proxy429", "manifest.txt")
	userModels := filepath.Join(home, "models.json")
	userModelsContent := "{\"models\":[{\"slug\":\"deepseek-v4-pro\"}]}\n"
	if err := os.WriteFile(cfgPath, []byte(richSeed), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	if err := os.WriteFile(userModels, []byte(userModelsContent), 0o644); err != nil {
		t.Fatalf("写入用户 models.json 失败: %v", err)
	}

	keepScript := bakeCodexPS1(t, codexKeepQ)
	pinScript := bakeCodexPS1(t, codexPinQ)
	restoreScript := bakeCodexPS1(t, codexRestoreQ)

	// 1) keep install: full rebuild; the stale user models.json is quarantined in the backup dir.
	out1 := mustRunCodexPS1(t, shell, keepScript, home, "")
	cfg := readFile(t, cfgPath)
	assertKeepRebuilt(t, cfg)
	if !strings.Contains(out1, "Rebuilt config.toml from scratch") || !strings.Contains(out1, "codex app-server daemon restart") {
		t.Errorf("keep 安装输出缺少重建/重启提示:\n%s", out1)
	}
	if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
		t.Errorf("keep 安装不应写模型目录文件")
	}
	if _, err := os.Stat(userModels); !os.IsNotExist(err) {
		t.Errorf("keep 安装应把旧 models.json 移到备份目录")
	}
	if b := readFile(t, filepath.Join(home, "backup-proxy429", "models.json")); b != userModelsContent {
		t.Errorf("备份里的 models.json 与原件不一致:\n%s", b)
	}
	if _, err := os.Stat(filepath.Join(home, "backup-proxy429", "config.toml.prev")); !os.IsNotExist(err) {
		t.Errorf("首次安装不写 config.toml.prev（安装前备份在 config.toml）")
	}
	for _, line := range []string{"script_version=1.4.0", "model_slug=__keep__", "catalog_value=", "original_config_existed=1"} {
		if !manifestHasLine(t, manifestPath, line) {
			t.Errorf("keep 安装的 manifest 缺少 %q:\n%s", line, readFile(t, manifestPath))
		}
	}
	assertValidTOML(t, cfgPath, cfg)

	// 2) pin switch over the fast path: writes the model pin AND model_catalog_json.
	mustRunCodexPS1(t, shell, pinScript, home, "")
	pinned := readFile(t, cfgPath)
	if !strings.Contains(pinned, "model = \"fable\"") || !strings.Contains(pinned, "model_catalog_json = ") {
		t.Errorf("pin 切换未正确写 model/model_catalog_json\nconfig:\n%s", pinned)
	}
	if b, err := os.ReadFile(modelsPath); err != nil || !strings.Contains(string(b), "\"fable\"") {
		t.Errorf("pin 切换未写含 fable 的模型目录: err=%v", err)
	}
	if !manifestHasLine(t, manifestPath, "model_slug=fable") || manifestHasLine(t, manifestPath, "catalog_value=") {
		t.Errorf("pin 切换后 manifest 的 model_slug/catalog_value 未同步:\n%s", readFile(t, manifestPath))
	}
	assertValidTOML(t, cfgPath, pinned)

	// 3) keep rerun: rebuild is byte-identical to the first keep install (the pin is undone by
	// the rebuild itself), and the script-written catalog is deleted.
	out3 := mustRunCodexPS1(t, shell, keepScript, home, "")
	if got := readFile(t, cfgPath); got != cfg {
		t.Errorf("keep 重跑应与初次 keep 重建字节一致\n之前:\n%s\n之后:\n%s", cfg, got)
	}
	if !strings.Contains(out3, "Removed the script-written model catalog") {
		t.Errorf("keep 重跑应报告删除脚本写过的 catalog:\n%s", out3)
	}
	if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
		t.Errorf("keep 重跑应删除脚本写过的模型目录文件")
	}
	if !manifestHasLine(t, manifestPath, "model_slug=__keep__") || !manifestHasLine(t, manifestPath, "catalog_value=") {
		t.Errorf("keep 重跑后 manifest 应记录 keep 且清空 catalog_value:\n%s", readFile(t, manifestPath))
	}
	assertValidTOML(t, cfgPath, cfg)

	// 4) restore: config bytes return to the seed; models.json comes back; the backup is removed.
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
	if !strings.Contains(out, "models.json restored") {
		t.Errorf("restore 输出缺少 models.json 还原提示:\n%s", out)
	}
}

// TestCodexScriptUserCatalogPS1 locks the catalog-ownership rule: a keep install is allowed with a
// pre-existing catalog file, every later keep rerun must leave it alone too (the manifest's empty
// catalog_value says the script never wrote one), pin mode still refuses it, and restore must
// leave that file byte-identical.
func TestCodexScriptUserCatalogPS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	orig := "approval_policy = \"never\"\n"
	userCatalog := "{\"models\":[{\"slug\":\"my-own-model\"}]}\n"
	cfgPath := filepath.Join(home, "config.toml")
	modelsPath := filepath.Join(home, "proxy429-models.json")
	if err := os.WriteFile(cfgPath, []byte(orig), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	if err := os.WriteFile(modelsPath, []byte(userCatalog), 0o644); err != nil {
		t.Fatalf("写入用户目录失败: %v", err)
	}

	keepScript := bakeCodexPS1(t, codexKeepQ)
	pinScript := bakeCodexPS1(t, codexPinQ)
	restoreScript := bakeCodexPS1(t, codexRestoreQ)

	// pin mode must refuse to run over a foreign catalog (same rule as sh).
	if out, err := runCodexPS1(t, shell, pinScript, home, ""); err == nil || !strings.Contains(out, "Found an existing file") {
		t.Fatalf("pin 安装遇到既有目录文件应拒绝执行: err=%v\n%s", err, out)
	}

	mustRunCodexPS1(t, shell, keepScript, home, "")
	cfg := readFile(t, cfgPath)
	if !strings.Contains(cfg, "model_provider = \"proxy429\"") {
		t.Errorf("keep 安装未写 provider\nconfig:\n%s", cfg)
	}
	if strings.Contains(cfg, "model_catalog_json") {
		t.Errorf("keep 安装不应写 model_catalog_json\nconfig:\n%s", cfg)
	}
	if b := readFile(t, modelsPath); b != userCatalog {
		t.Errorf("keep 安装改动了用户目录:\n%s", b)
	}

	// a keep rerun must not delete the user file either: the manifest records an empty
	// catalog_value, so the script owns no catalog and says so.
	out3 := mustRunCodexPS1(t, shell, keepScript, home, "")
	if strings.Contains(out3, "Removed the script-written model catalog") {
		t.Errorf("keep 重跑不应删除用户目录:\n%s", out3)
	}
	if b := readFile(t, modelsPath); b != userCatalog {
		t.Errorf("keep 重跑改动了用户目录:\n%s", b)
	}

	out := mustRunCodexPS1(t, shell, restoreScript, home, "y\n")
	if b := readFile(t, modelsPath); b != userCatalog {
		t.Errorf("restore 删改了一份安装从未写过的用户目录:\n%s", b)
	}
	if cfg := readFile(t, cfgPath); cfg != orig {
		t.Errorf("restore 未恢复原始 config 字节\n得到:\n%s", cfg)
	}
	if !strings.Contains(out, "left untouched") {
		t.Errorf("restore 应说明目录未被改动:\n%s", out)
	}
}

// TestCodexScriptKeepDuplicateKeyPS1 locks the readable abort: duplicate kept top-level keys must
// reach the "duplicate top-level key" Die, not a StrictMode variable exception, and the original
// file stays untouched.
func TestCodexScriptKeepDuplicateKeyPS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	seed := "approval_policy = \"never\"\napproval_policy = \"on-request\"\n"
	if err := os.WriteFile(cfgPath, []byte(seed), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	out, err := runCodexPS1(t, shell, bakeCodexPS1(t, codexKeepQ), home, "")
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

// TestCodexScriptKeepFreshMachinePS1 locks the fresh-machine path: the first install creates
// config.toml itself, so no backup config is stored; a later keep rerun rebuilds without reading
// any backup, and restore deletes the file this script created.
func TestCodexScriptKeepFreshMachinePS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	modelsPath := filepath.Join(home, "proxy429-models.json")
	manifestPath := filepath.Join(home, "backup-proxy429", "manifest.txt")

	mustRunCodexPS1(t, shell, bakeCodexPS1(t, codexPinQ), home, "")
	if _, err := os.Stat(modelsPath); err != nil {
		t.Fatalf("新机器 pin 安装应写出模型目录: %v", err)
	}
	if _, err := os.Stat(filepath.Join(home, "backup-proxy429", "config.toml")); !os.IsNotExist(err) {
		t.Fatalf("安装自己创建的 config 不应被当作安装前备份")
	}

	out := mustRunCodexPS1(t, shell, bakeCodexPS1(t, codexKeepQ), home, "")
	cfg := readFile(t, cfgPath)
	if strings.Contains(cfg, "model = \"fable\"") || strings.Contains(cfg, "model_catalog_json") {
		t.Errorf("keep 重跑应清除此前的 pin 和 catalog 行\nconfig:\n%s", cfg)
	}
	if !strings.Contains(cfg, "model_provider = \"proxy429\"") || !strings.Contains(cfg, "[model_providers.proxy429]") {
		t.Errorf("keep 重跑应写出 provider 接线\nconfig:\n%s", cfg)
	}
	if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
		t.Errorf("keep 重跑应删除脚本写过的模型目录文件")
	}
	if !manifestHasLine(t, manifestPath, "model_slug=__keep__") || !manifestHasLine(t, manifestPath, "catalog_value=") {
		t.Errorf("keep 重跑后 manifest 应记录 keep 且清空 catalog_value:\n%s", readFile(t, manifestPath))
	}
	if strings.Contains(out, "Cannot find path") || strings.Contains(out, "cannot be retrieved") {
		t.Errorf("缺失的备份 config 泄漏了原始 PowerShell 异常:\n%s", out)
	}
	assertValidTOML(t, cfgPath, cfg)

	// restore on a machine that had no config: the script-created file is deleted again.
	mustRunCodexPS1(t, shell, bakeCodexPS1(t, codexRestoreQ), home, "y\n")
	if _, err := os.Stat(cfgPath); !os.IsNotExist(err) {
		t.Errorf("安装前无 config 的机器，restore 应删除脚本创建的 config.toml")
	}
}

// TestCodexScriptKeepStaleStatePS1 reproduces the state left by the earlier keep modes: the
// manifest says model_slug=__keep__ while config.toml still carries a model pin, client-state
// sections and another provider. One keep rerun must rebuild the file from scratch - the backup
// config is not consulted, so nothing from the old state comes back.
func TestCodexScriptKeepStaleStatePS1(t *testing.T) {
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
		"model_slug=__keep__\n"
	if err := os.WriteFile(manifestPath, []byte(manifest), 0o644); err != nil {
		t.Fatalf("写入 manifest 失败: %v", err)
	}

	keepScript := bakeCodexPS1(t, codexKeepQ)
	out := mustRunCodexPS1(t, shell, keepScript, home, "")
	got := readFile(t, cfgPath)
	if !strings.Contains(got, "approval_policy = \"never\"") {
		t.Errorf("keep 重建应保留 approval_policy\nconfig:\n%s", got)
	}
	if strings.Contains(got, "model = \"") || strings.Contains(got, "model_catalog_json") ||
		strings.Contains(got, "[tui]") || strings.Contains(got, "o3") {
		t.Errorf("keep 重建不应恢复任何旧状态（pin/catalog/tui/备份里的 model）\nconfig:\n%s", got)
	}
	if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
		t.Errorf("keep 重建应删除脚本写过的模型目录文件")
	}
	if !manifestHasLine(t, manifestPath, "model_slug=__keep__") || !manifestHasLine(t, manifestPath, "catalog_value=") {
		t.Errorf("清理后 manifest 应保持 keep 且清空 catalog_value:\n%s", readFile(t, manifestPath))
	}
	if !strings.Contains(out, "Removed the script-written model catalog") {
		t.Errorf("keep 重跑应报告删除脚本写过的 catalog:\n%s", out)
	}
	assertValidTOML(t, cfgPath, got)

	// a second rerun is byte-identical
	mustRunCodexPS1(t, shell, keepScript, home, "")
	if got2 := readFile(t, cfgPath); got2 != got {
		t.Errorf("清理后的 keep 重跑不应再改 config\n之前:\n%s\n之后:\n%s", got, got2)
	}
}

// TestCodexScriptKeepBomAndCommentPS1 locks two parsing edges of a keep rebuild: a UTF-8 BOM
// at the start of config.toml must not hide the first key, and when nothing is baked the
// base_url recovered from the existing provider block must drop its inline TOML comment.
func TestCodexScriptKeepBomAndCommentPS1(t *testing.T) {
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
			// a keep rerun (manifest present) so the base URL is recovered from the provider
			// block instead of prompting; the manifest's stale base_url must lose to it
			if err := os.MkdirAll(filepath.Dir(manifestPath), 0o755); err != nil {
				t.Fatalf("创建备份目录失败: %v", err)
			}
			manifest := "script_version=1.4.0\n" +
				"original_config_existed=1\n" +
				"base_url=http://127.0.0.1:19999/v1\n" +
				"catalog_value=\n" +
				"model_slug=__keep__\n"
			if err := os.WriteFile(manifestPath, []byte(manifest), 0o644); err != nil {
				t.Fatalf("写入 manifest 失败: %v", err)
			}
			out := mustRunCodexPS1(t, shell, bakeCodexPS1(t, "?model=__keep__"), home, "")
			cfg := readFile(t, cfgPath)
			if !strings.Contains(cfg, "approval_policy = \"never\"") {
				t.Errorf("keep 重建丢失了 BOM 后的第一个键\nconfig:\n%s\n脚本输出:\n%s", cfg, out)
			}
			if strings.Contains(cfg, "laptop") || !strings.Contains(cfg, "base_url = \"http://127.0.0.1:9999/v1\"\n") {
				t.Errorf("keep 重建未从旧 provider 块恢复干净的 base_url\nconfig:\n%s", cfg)
			}
			if !manifestHasLine(t, manifestPath, "base_url=http://127.0.0.1:9999/v1") {
				t.Errorf("manifest 的 base_url 未同步为 provider 块里的值:\n%s", readFile(t, manifestPath))
			}
			if strings.HasPrefix(cfg, "\xef\xbb\xbf") {
				t.Errorf("keep 重建输出仍带 BOM")
			}
			assertValidTOML(t, cfgPath, cfg)
		})
	}
}

// TestCodexScriptQuarantineNeverOverwritesPS1 locks the restore-point guarantee: a models.json
// that reappears before a later keep run must not replace the quarantined pre-install file -
// it is parked beside it (models.json.later2) - and restore still writes the original back.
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
	keepScript := bakeCodexPS1(t, codexKeepQ)
	mustRunCodexPS1(t, shell, keepScript, home, "")
	if b := readFile(t, backupModels); b != first {
		t.Fatalf("首次安装的隔离备份不是原件:\n%s", b)
	}

	// a different catalog appears before the next keep run: park it, keep the original
	if err := os.WriteFile(userModels, []byte(second), 0o644); err != nil {
		t.Fatalf("重建用户 models.json 失败: %v", err)
	}
	out := mustRunCodexPS1(t, shell, keepScript, home, "")
	if b := readFile(t, backupModels); b != first {
		t.Errorf("keep 重跑覆盖了隔离的原始 models.json\n得到:\n%s", b)
	}
	if b := readFile(t, backupModels+".later2"); b != second {
		t.Errorf("重新出现的 models.json 没有原样存放到 models.json.later2:\n%s", b)
	}
	if _, err := os.Stat(userModels); !os.IsNotExist(err) {
		t.Errorf("keep 重跑应把重新出现的 models.json 移走")
	}
	if !strings.Contains(out, "Moved the old model catalog (models.json)") {
		t.Errorf("keep 重跑未报告 models.json 隔离:\n%s", out)
	}

	// an identical duplicate is dropped without spawning yet another copy
	if err := os.WriteFile(userModels, []byte(first), 0o644); err != nil {
		t.Fatalf("再次写入 models.json 失败: %v", err)
	}
	mustRunCodexPS1(t, shell, keepScript, home, "")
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
