package logview

// End-to-end lock for the Windows Codex one-click setup: the baked ps1 script runs through
// keep install → pin switch → keep rerun → pin → restore against an isolated CODEX_HOME. This pins
// the behaviors the bash smoke cannot reach on Windows CI: the fast path writes both the model
// pin and model_catalog_json, a keep rerun restores the pre-install model area (dropping the
// earlier pin, the script-written catalog and its manifest ownership), the manifest stays in
// sync (model_slug/catalog_value), restore deletes the catalog only when the install wrote
// one, a keep install is allowed with a pre-existing catalog file, and duplicate keys in keep
// mode die with a readable error instead of a StrictMode variable exception. A stale keep
// state (v1.3.0 recorded model_slug=__keep__ while leaving the pin in config.toml) must be
// recognized from the config itself and cleaned by a later keep rerun. A manifest-recorded
// slug that the config's model line still holds (case-insensitively, even without the
// catalog reference) counts as a pin too; a model line the user changed away from it stays.
// The manifest's recorded catalog path still matches a pin written under another CODEX_HOME
// shape, a missing manifest reads the script as the catalog's writer (like restore), and a
// backup config that itself references the script catalog suppresses the undo.
// The sh side is covered by test/smoke/smoke.sh.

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

// TestCodexScriptKeepLifecyclePS1 drives the full keep → pin → keep → pin → restore lifecycle.
func TestCodexScriptKeepLifecyclePS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	orig := "# user settings kept across setups\napproval_policy = \"never\"\nmodel = \"o3\"\n\n[profiles.work]\n  model = \"o4-mini\"\n"
	cfgPath := filepath.Join(home, "config.toml")
	modelsPath := filepath.Join(home, "proxy429-models.json")
	manifestPath := filepath.Join(home, "backup-proxy429", "manifest.txt")
	if err := os.WriteFile(cfgPath, []byte(orig), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}

	keepScript := bakeCodexPS1(t, codexKeepQ)
	pinScript := bakeCodexPS1(t, codexPinQ)
	restoreScript := bakeCodexPS1(t, codexRestoreQ)

	// 1) keep install: provider wiring only; the user's existing model pin survives; no catalog.
	mustRunCodexPS1(t, shell, keepScript, home, "")
	cfg := readFile(t, cfgPath)
	for _, want := range []string{
		"[model_providers.proxy429]",
		"model_provider = \"proxy429\"",
		"model_reasoning_effort = \"high\"",
		"base_url = \"http://127.0.0.1:8081/v1\"",
		"model = \"o3\"", // the existing pin is left untouched
		"  model = \"o4-mini\"",
		"approval_policy = \"never\"",
	} {
		if !strings.Contains(cfg, want) {
			t.Errorf("keep 安装后 config.toml 缺少 %q\nconfig:\n%s", want, cfg)
		}
	}
	if strings.Contains(cfg, "model_catalog_json") {
		t.Errorf("keep 安装不应写 model_catalog_json\nconfig:\n%s", cfg)
	}
	if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
		t.Errorf("keep 安装不应写模型目录文件")
	}
	if !manifestHasLine(t, manifestPath, "model_slug=__keep__") || !manifestHasLine(t, manifestPath, "catalog_value=") {
		t.Errorf("keep 安装的 manifest 应记录 model_slug=__keep__ 且 catalog_value 为空:\n%s", readFile(t, manifestPath))
	}
	assertValidTOML(t, cfgPath, cfg)

	// 2) pin switch over the fast path: writes the model pin AND model_catalog_json, refreshes the manifest.
	mustRunCodexPS1(t, shell, pinScript, home, "")
	cfg = readFile(t, cfgPath)
	if !strings.Contains(cfg, "model = \"fable\"") || strings.Contains(cfg, "model = \"o3\"") {
		t.Errorf("pin 切换未正确改写 model\nconfig:\n%s", cfg)
	}
	if !strings.Contains(cfg, "model_catalog_json = ") {
		t.Errorf("pin 切换未写 model_catalog_json\nconfig:\n%s", cfg)
	}
	// PS 5.1's ConvertTo-Json writes two spaces after the colon; match the slug value loosely.
	if b, err := os.ReadFile(modelsPath); err != nil || !strings.Contains(string(b), "\"fable\"") {
		t.Errorf("pin 切换未写含 fable 的模型目录: err=%v", err)
	}
	if !manifestHasLine(t, manifestPath, "model_slug=fable") {
		t.Errorf("pin 切换后 manifest 的 model_slug 未同步:\n%s", readFile(t, manifestPath))
	}
	if manifestHasLine(t, manifestPath, "catalog_value=") {
		t.Errorf("pin 切换后 manifest 的 catalog_value 应为非空（脚本写过目录）:\n%s", readFile(t, manifestPath))
	}
	assertValidTOML(t, cfgPath, cfg)

	// 3) keep rerun undoes the earlier pin: the model line goes back to the seed's o3, the
	// script-written catalog file is deleted, and the manifest forgets catalog ownership.
	out3 := mustRunCodexPS1(t, shell, keepScript, home, "")
	cfg = readFile(t, cfgPath)
	if !strings.Contains(cfg, "model = \"o3\"") {
		t.Errorf("keep 重跑应恢复安装前的 model 行 (o3)\nconfig:\n%s", cfg)
	}
	if !strings.Contains(out3, "Restored the model line this config had before the script's first install") {
		t.Errorf("keep 重跑应报告恢复 model 行:\n%s", out3)
	}
	if strings.Contains(out3, "Restored the pre-install model_catalog_json line") {
		t.Errorf("备份没有 catalog 行，重跑却报告恢复了 catalog 行:\n%s", out3)
	}
	if !strings.Contains(out3, "Removed the script-written model catalog") {
		t.Errorf("keep 重跑应报告删除脚本写过的 catalog:\n%s", out3)
	}
	if strings.Contains(cfg, "model = \"fable\"") || strings.Contains(cfg, "model_catalog_json") {
		t.Errorf("keep 重跑应清除此前的 pin 和 model_catalog_json\nconfig:\n%s", cfg)
	}
	if !strings.Contains(cfg, "  model = \"o4-mini\"") || !strings.Contains(cfg, "[profiles.work]") {
		t.Errorf("keep 重跑不应动 section 内的 model 行\nconfig:\n%s", cfg)
	}
	if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
		t.Errorf("keep 重跑应删除脚本写过的模型目录文件")
	}
	if !manifestHasLine(t, manifestPath, "model_slug=__keep__") || !manifestHasLine(t, manifestPath, "catalog_value=") {
		t.Errorf("keep 重跑后 manifest 应记录 keep 且清空 catalog_value:\n%s", readFile(t, manifestPath))
	}
	assertValidTOML(t, cfgPath, cfg)

	// 3b) pin again so the restore below still exercises the catalog-deletion path (the keep
	// rerun just removed the catalog file a direct restore would delete).
	mustRunCodexPS1(t, shell, pinScript, home, "")
	if _, err := os.Stat(modelsPath); err != nil {
		t.Fatalf("重新 pin 后应存在模型目录文件: %v", err)
	}

	// 4) restore: config bytes return to the seed; the script-owned catalog and backup are removed.
	out := mustRunCodexPS1(t, shell, restoreScript, home, "y\n")
	if cfg := readFile(t, cfgPath); cfg != orig {
		t.Errorf("restore 未恢复原始 config 字节\n得到:\n%s", cfg)
	}
	if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
		t.Errorf("restore 应删除脚本写过的模型目录文件")
	}
	if _, err := os.Stat(filepath.Dir(manifestPath)); !os.IsNotExist(err) {
		t.Errorf("restore 应删除备份目录")
	}
	if !strings.Contains(out, "deleted") {
		t.Errorf("restore 输出缺少删除提示:\n%s", out)
	}
}

// TestCodexScriptUserCatalogPS1 locks the catalog-ownership rule: a keep install is allowed with a
// pre-existing catalog file and restore must leave that file byte-identical (the install never wrote it).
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

// TestCodexScriptKeepDuplicateKeyPS1 locks the readable abort: a duplicate top-level key under keep
// must reach the "duplicate top-level key" Die, not a StrictMode variable exception.
func TestCodexScriptKeepDuplicateKeyPS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	if err := os.WriteFile(cfgPath, []byte("approval_policy = \"never\"\napproval_policy = \"on-request\"\n"), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	keepScript := bakeCodexPS1(t, codexKeepQ)
	out, err := runCodexPS1(t, shell, keepScript, home, "")
	if err == nil {
		t.Fatalf("重复顶层键应中止安装:\n%s", out)
	}
	if !strings.Contains(out, "duplicate top-level key") {
		t.Errorf("应给出 duplicate top-level key 的可读错误，而不是变量异常:\n%s", out)
	}
	if strings.Contains(out, "cannot be retrieved") {
		t.Errorf("StrictMode 变量异常泄漏到了用户输出:\n%s", out)
	}
	if matches, _ := filepath.Glob(filepath.Join(home, "*.proxy429-tmp")); len(matches) > 0 {
		t.Errorf("中止后残留临时文件: %v", matches)
	}
}

// TestCodexScriptKeepFreshMachinePS1 locks the fresh-machine path: the first install creates
// config.toml itself, so no backup config is stored; a later keep rerun must read the missing
// backup as "no pre-install model area" (delete the pin and catalog, no raw PowerShell error).
func TestCodexScriptKeepFreshMachinePS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	modelsPath := filepath.Join(home, "proxy429-models.json")
	manifestPath := filepath.Join(home, "backup-proxy429", "manifest.txt")

	pinScript := bakeCodexPS1(t, codexPinQ)
	keepScript := bakeCodexPS1(t, codexKeepQ)

	mustRunCodexPS1(t, shell, pinScript, home, "")
	if _, err := os.Stat(modelsPath); err != nil {
		t.Fatalf("新机器 pin 安装应写出模型目录: %v", err)
	}
	if _, err := os.Stat(filepath.Join(home, "backup-proxy429", "config.toml")); !os.IsNotExist(err) {
		t.Fatalf("安装自己创建的 config 不应被当作安装前备份")
	}

	out := mustRunCodexPS1(t, shell, keepScript, home, "")
	cfg := readFile(t, cfgPath)
	if strings.Contains(cfg, "model = \"fable\"") || strings.Contains(cfg, "model_catalog_json") {
		t.Errorf("keep 重跑应清除此前的 pin 和 catalog 行\nconfig:\n%s", cfg)
	}
	if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
		t.Errorf("keep 重跑应删除脚本写过的模型目录文件")
	}
	if !manifestHasLine(t, manifestPath, "model_slug=__keep__") || !manifestHasLine(t, manifestPath, "catalog_value=") {
		t.Errorf("keep 重跑后 manifest 应记录 keep 且清空 catalog_value:\n%s", readFile(t, manifestPath))
	}
	if !strings.Contains(out, "No model pin") || !strings.Contains(out, "Removed the script-written model catalog") {
		t.Errorf("keep 重跑输出缺少还原/删除提示:\n%s", out)
	}
	if strings.Contains(out, "Cannot find path") {
		t.Errorf("缺失的备份 config 泄漏了原始 PowerShell 异常:\n%s", out)
	}
	assertValidTOML(t, cfgPath, cfg)
}

// TestCodexScriptPreInstallCatalogPS1 locks the catalog half of the undo: a pin switch replaces a
// user-owned model_catalog_json line, and a keep rerun must restore that line, delete the script
// catalog, and leave the user's catalog file byte-identical.
func TestCodexScriptPreInstallCatalogPS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	userCatalogPath := filepath.Join(home, "my-own-models.json")
	cfgPath := filepath.Join(home, "config.toml")
	modelsPath := filepath.Join(home, "proxy429-models.json")
	manifestPath := filepath.Join(home, "backup-proxy429", "manifest.txt")
	userCatalog := "{\"models\":[{\"slug\":\"my-own-model\"}]}\n"
	userLine := "model_catalog_json = \"" + filepath.ToSlash(userCatalogPath) + "\""
	orig := "approval_policy = \"never\"\n" + userLine + "\n"
	if err := os.WriteFile(cfgPath, []byte(orig), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	if err := os.WriteFile(userCatalogPath, []byte(userCatalog), 0o644); err != nil {
		t.Fatalf("写入用户目录失败: %v", err)
	}

	keepScript := bakeCodexPS1(t, codexKeepQ)
	pinScript := bakeCodexPS1(t, codexPinQ)

	mustRunCodexPS1(t, shell, keepScript, home, "")
	if cfg := readFile(t, cfgPath); !strings.Contains(cfg, userLine) {
		t.Fatalf("keep 安装丢掉了安装前的 catalog 行:\n%s", cfg)
	}
	mustRunCodexPS1(t, shell, pinScript, home, "")
	if cfg := readFile(t, cfgPath); !strings.Contains(cfg, "proxy429-models.json") {
		t.Fatalf("pin 切换未接管 catalog 行:\n%s", cfg)
	}

	out := mustRunCodexPS1(t, shell, keepScript, home, "")
	cfg := readFile(t, cfgPath)
	if !strings.Contains(cfg, userLine) || strings.Contains(cfg, "proxy429-models.json") {
		t.Errorf("keep 重跑未恢复安装前的 catalog 行\nconfig:\n%s", cfg)
	}
	if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
		t.Errorf("keep 重跑应删除脚本写过的模型目录文件")
	}
	if b := readFile(t, userCatalogPath); b != userCatalog {
		t.Errorf("keep 重跑改动了用户自己的目录:\n%s", b)
	}
	if !strings.Contains(out, "Restored the pre-install model_catalog_json line") {
		t.Errorf("keep 重跑应报告恢复 catalog 行:\n%s", out)
	}
	if !strings.Contains(out, "Removed the script-written model catalog") {
		t.Errorf("keep 重跑应报告删除脚本写过的 catalog:\n%s", out)
	}
	if !manifestHasLine(t, manifestPath, "catalog_value=") {
		t.Errorf("keep 重跑后 manifest 的 catalog_value 应清空:\n%s", readFile(t, manifestPath))
	}
	assertValidTOML(t, cfgPath, cfg)
}

// TestCodexScriptKeepUndoStaleKeepPS1 reproduces the state left by the keep mode shipped in
// v1.3.0: the manifest already reads model_slug=__keep__ while the script-written pin and
// catalog are still in config.toml. Every keep rerun resets the model area to the pre-install
// backup; with a backup model line this run restores it, and a second rerun is a no-op.
func TestCodexScriptKeepUndoStaleKeepPS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	modelsPath := filepath.Join(home, "proxy429-models.json")
	backupDir := filepath.Join(home, "backup-proxy429")
	manifestPath := filepath.Join(backupDir, "manifest.txt")
	cfg := "model_provider = \"proxy429\"\n" +
		"model = \"fable\"\n" +
		"model_catalog_json = \"" + filepath.ToSlash(modelsPath) + "\"\n" +
		"\n" +
		"[model_providers.proxy429]\n" +
		"name = \"Proxy429 Local Proxy\"\n" +
		"base_url = \"http://127.0.0.1:8081/v1\"\n" +
		"wire_api = \"responses\"\n"
	if err := os.MkdirAll(backupDir, 0o755); err != nil {
		t.Fatalf("创建备份目录失败: %v", err)
	}
	if err := os.WriteFile(cfgPath, []byte(cfg), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	if err := os.WriteFile(modelsPath, []byte("{\"models\":[{\"slug\":\"fable\"}]}\n"), 0o644); err != nil {
		t.Fatalf("写入脚本目录失败: %v", err)
	}
	if err := os.WriteFile(filepath.Join(backupDir, "config.toml"), []byte("approval_policy = \"never\"\nmodel = \"o3\"\n"), 0o644); err != nil {
		t.Fatalf("写入备份 config 失败: %v", err)
	}
	manifest := "script_version=1.3.0\n" +
		"installed_at=2026-12-04 16:25:00\n" +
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
	if !strings.Contains(got, "model = \"o3\"") || strings.Contains(got, "model = \"fable\"") {
		t.Errorf("过期 keep 状态应恢复安装前的 model 行 (o3)\nconfig:\n%s", got)
	}
	if strings.Contains(got, "model_catalog_json") {
		t.Errorf("过期 keep 状态应清除 catalog 行\nconfig:\n%s", got)
	}
	if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
		t.Errorf("过期 keep 状态应删除脚本写过的模型目录文件")
	}
	if !manifestHasLine(t, manifestPath, "model_slug=__keep__") || !manifestHasLine(t, manifestPath, "catalog_value=") {
		t.Errorf("清理后 manifest 应保持 keep 且清空 catalog_value:\n%s", readFile(t, manifestPath))
	}
	if !strings.Contains(out, "Restored the model line this config had before the script's first install") {
		t.Errorf("keep 重跑应报告恢复 model 行:\n%s", out)
	}
	if !strings.Contains(out, "Removed the script-written model catalog") {
		t.Errorf("keep 重跑应报告删除脚本写过的 catalog:\n%s", out)
	}
	assertValidTOML(t, cfgPath, got)

	out2 := mustRunCodexPS1(t, shell, keepScript, home, "")
	if got2 := readFile(t, cfgPath); got2 != got {
		t.Errorf("清理后的 keep 重跑不应再改模型区\n之前:\n%s\n之后:\n%s", got, got2)
	}
	if !strings.Contains(out2, "Restored the model line this config had before the script's first install") {
		t.Errorf("清理后的 keep 重跑应报告恢复安装前的 model 行:\n%s", out2)
	}
}

// TestCodexScriptKeepUndoPinnedSlugPS1 covers a manifest-recorded pin slug while the
// script-written catalog reference is already gone. A keep rerun must restore the pre-install
// model line; a model the user changed to after the pin does not survive the reset either.
func TestCodexScriptKeepUndoPinnedSlugPS1(t *testing.T) {
	shell := requirePowershell(t)
	keepScript := bakeCodexPS1(t, codexKeepQ)
	newHome := func(t *testing.T, modelLine string) (home, cfgPath, modelsPath, manifestPath string) {
		t.Helper()
		home = t.TempDir()
		cfgPath = filepath.Join(home, "config.toml")
		modelsPath = filepath.Join(home, "proxy429-models.json")
		backupDir := filepath.Join(home, "backup-proxy429")
		manifestPath = filepath.Join(backupDir, "manifest.txt")
		cfg := "model_provider = \"proxy429\"\n" +
			modelLine + "\n" +
			"\n" +
			"[model_providers.proxy429]\n" +
			"name = \"Proxy429 Local Proxy\"\n" +
			"base_url = \"http://127.0.0.1:8081/v1\"\n" +
			"wire_api = \"responses\"\n"
		if err := os.MkdirAll(backupDir, 0o755); err != nil {
			t.Fatalf("创建备份目录失败: %v", err)
		}
		if err := os.WriteFile(cfgPath, []byte(cfg), 0o644); err != nil {
			t.Fatalf("写入种子 config 失败: %v", err)
		}
		if err := os.WriteFile(modelsPath, []byte("{\"models\":[{\"slug\":\"fable\"}]}\n"), 0o644); err != nil {
			t.Fatalf("写入脚本目录失败: %v", err)
		}
		if err := os.WriteFile(filepath.Join(backupDir, "config.toml"), []byte("approval_policy = \"never\"\nmodel = \"o3\"\n"), 0o644); err != nil {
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
		return home, cfgPath, modelsPath, manifestPath
	}

	t.Run("recorded slug still in config (any case)", func(t *testing.T) {
		home, cfgPath, modelsPath, manifestPath := newHome(t, "model = \"Fable\"")
		out := mustRunCodexPS1(t, shell, keepScript, home, "")
		got := readFile(t, cfgPath)
		if !strings.Contains(got, "model = \"o3\"") || strings.Contains(got, "Fable") {
			t.Errorf("记录过 pin 的 keep 重跑应恢复安装前的 model 行 (o3)\nconfig:\n%s", got)
		}
		if strings.Contains(got, "model_catalog_json") {
			t.Errorf("记录过 pin 的 keep 重跑不应写入 catalog 行\nconfig:\n%s", got)
		}
		if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
			t.Errorf("记录过 pin 的 keep 重跑应删除脚本写过的模型目录文件")
		}
		if !manifestHasLine(t, manifestPath, "model_slug=__keep__") || !manifestHasLine(t, manifestPath, "catalog_value=") {
			t.Errorf("清理后 manifest 应保持 keep 且清空 catalog_value:\n%s", readFile(t, manifestPath))
		}
		if !strings.Contains(out, "Restored the model line this config had before the script's first install") {
			t.Errorf("keep 重跑应报告恢复 model 行:\n%s", out)
		}
		assertValidTOML(t, cfgPath, got)
	})

	t.Run("model changed after the pin", func(t *testing.T) {
		home, cfgPath, modelsPath, manifestPath := newHome(t, "model = \"gpt-6.2-sol\"")
		out := mustRunCodexPS1(t, shell, keepScript, home, "")
		got := readFile(t, cfgPath)
		if !strings.Contains(got, "model = \"o3\"") || strings.Contains(got, "gpt-6.2-sol") {
			t.Errorf("keep 重跑应把 pin 之后改过的 model 行也恢复成安装前的样子 (o3)\nconfig:\n%s", got)
		}
		if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
			t.Errorf("恢复后的配置不再引用脚本目录，应删除该文件")
		}
		if !manifestHasLine(t, manifestPath, "catalog_value=") {
			t.Errorf("清理后 manifest 的 catalog_value 应清空:\n%s", readFile(t, manifestPath))
		}
		if !strings.Contains(out, "Restored the model line this config had before the script's first install") {
			t.Errorf("keep 重跑应报告恢复 model 行:\n%s", out)
		}
	})
}

// TestCodexScriptKeepUndoPathShapeChangePS1 covers a stale keep state whose
// catalog reference was written in the default "~/.codex/..." shape while this
// rerun resolves an absolute CODEX_HOME: the manifest-recorded catalog value
// must still identify the pin.
func TestCodexScriptKeepUndoPathShapeChangePS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	backupDir := filepath.Join(home, "backup-proxy429")
	manifestPath := filepath.Join(backupDir, "manifest.txt")
	tilded := "~/.codex/proxy429-models.json"
	cfg := "model_provider = \"proxy429\"\n" +
		"model = \"fable\"\n" +
		"model_catalog_json = \"" + tilded + "\"\n" +
		"\n" +
		"[model_providers.proxy429]\n" +
		"name = \"Proxy429 Local Proxy\"\n" +
		"base_url = \"http://127.0.0.1:8081/v1\"\n" +
		"wire_api = \"responses\"\n"
	if err := os.MkdirAll(backupDir, 0o755); err != nil {
		t.Fatalf("创建备份目录失败: %v", err)
	}
	if err := os.WriteFile(cfgPath, []byte(cfg), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	if err := os.WriteFile(filepath.Join(backupDir, "config.toml"), []byte("approval_policy = \"never\"\nmodel = \"o3\"\n"), 0o644); err != nil {
		t.Fatalf("写入备份 config 失败: %v", err)
	}
	manifest := "script_version=1.3.2\n" +
		"installed_at=2026-12-04 18:00:00\n" +
		"original_config_existed=1\n" +
		"base_url=http://127.0.0.1:8081/v1\n" +
		"codex_home=" + home + "\n" +
		"catalog_value=" + tilded + "\n" +
		"model_slug=__keep__\n"
	if err := os.WriteFile(manifestPath, []byte(manifest), 0o644); err != nil {
		t.Fatalf("写入 manifest 失败: %v", err)
	}

	out := mustRunCodexPS1(t, shell, bakeCodexPS1(t, codexKeepQ), home, "")
	got := readFile(t, cfgPath)
	if !strings.Contains(got, "model = \"o3\"") || strings.Contains(got, "model = \"fable\"") {
		t.Errorf("路径形态不同的 stale keep 状态应恢复安装前的 model 行 (o3)\nconfig:\n%s", got)
	}
	if strings.Contains(got, "model_catalog_json") {
		t.Errorf("路径形态不同的 stale keep 状态应清除 catalog 行\nconfig:\n%s", got)
	}
	if !strings.Contains(out, "Restored the model line this config had before the script's first install") {
		t.Errorf("keep 重跑应报告恢复 model 行:\n%s", out)
	}
	assertValidTOML(t, cfgPath, got)
}

// TestCodexScriptKeepBackupCarriesCatalogPS1 covers a backup config that itself
// references the script catalog (the backup was rebuilt over an already pinned
// config). The backup is the only trusted source, so a keep rerun restores it
// verbatim - including the catalog line, whose file must then be kept.
func TestCodexScriptKeepBackupCarriesCatalogPS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	modelsPath := filepath.Join(home, "proxy429-models.json")
	backupDir := filepath.Join(home, "backup-proxy429")
	manifestPath := filepath.Join(backupDir, "manifest.txt")
	catalogLine := "model_catalog_json = \"" + filepath.ToSlash(modelsPath) + "\""
	cfg := "model_provider = \"proxy429\"\n" +
		"model = \"my-own-model\"\n" +
		catalogLine + "\n" +
		"\n" +
		"[model_providers.proxy429]\n" +
		"name = \"Proxy429 Local Proxy\"\n" +
		"base_url = \"http://127.0.0.1:8081/v1\"\n" +
		"wire_api = \"responses\"\n"
	if err := os.MkdirAll(backupDir, 0o755); err != nil {
		t.Fatalf("创建备份目录失败: %v", err)
	}
	if err := os.WriteFile(cfgPath, []byte(cfg), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	if err := os.WriteFile(modelsPath, []byte("{\"models\":[{\"slug\":\"fable\"}]}\n"), 0o644); err != nil {
		t.Fatalf("写入脚本目录失败: %v", err)
	}
	backup := "approval_policy = \"never\"\nmodel = \"o3\"\n" + catalogLine + "\n"
	if err := os.WriteFile(filepath.Join(backupDir, "config.toml"), []byte(backup), 0o644); err != nil {
		t.Fatalf("写入备份 config 失败: %v", err)
	}
	manifest := "script_version=1.3.2\n" +
		"installed_at=2026-12-04 18:00:00\n" +
		"original_config_existed=1\n" +
		"base_url=http://127.0.0.1:8081/v1\n" +
		"codex_home=" + home + "\n" +
		"catalog_value=\n" +
		"model_slug=__keep__\n"
	if err := os.WriteFile(manifestPath, []byte(manifest), 0o644); err != nil {
		t.Fatalf("写入 manifest 失败: %v", err)
	}

	out := mustRunCodexPS1(t, shell, bakeCodexPS1(t, codexKeepQ), home, "")
	got := readFile(t, cfgPath)
	if !strings.Contains(got, "model = \"o3\"") || strings.Contains(got, "my-own-model") {
		t.Errorf("备份自带脚本目录时 keep 重跑应按备份恢复 model 行 (o3)\nconfig:\n%s", got)
	}
	if !strings.Contains(got, catalogLine) {
		t.Errorf("备份自带脚本目录时 keep 重跑应恢复备份里的 catalog 行\nconfig:\n%s", got)
	}
	if _, err := os.Stat(modelsPath); err != nil {
		t.Errorf("恢复后的配置仍引用该目录，不应删除: %v", err)
	}
	if !strings.Contains(out, "Restored the model line this config had before the script's first install") ||
		!strings.Contains(out, "Restored the pre-install model_catalog_json line") {
		t.Errorf("keep 重跑应报告按备份恢复模型区:\n%s", out)
	}
}

// TestCodexScriptKeepUndoMissingManifestPS1 covers an undo that fires from the
// config alone when the manifest is gone: like restore, the script reads itself
// as the catalog's writer, deletes the script-written catalog, and a second
// rerun stays idempotent.
func TestCodexScriptKeepUndoMissingManifestPS1(t *testing.T) {
	shell := requirePowershell(t)
	home := t.TempDir()
	cfgPath := filepath.Join(home, "config.toml")
	modelsPath := filepath.Join(home, "proxy429-models.json")
	backupDir := filepath.Join(home, "backup-proxy429")
	manifestPath := filepath.Join(backupDir, "manifest.txt")
	cfg := "model_provider = \"proxy429\"\n" +
		"model = \"fable\"\n" +
		"model_catalog_json = \"" + filepath.ToSlash(modelsPath) + "\"\n" +
		"\n" +
		"[model_providers.proxy429]\n" +
		"name = \"Proxy429 Local Proxy\"\n" +
		"base_url = \"http://127.0.0.1:8081/v1\"\n" +
		"wire_api = \"responses\"\n"
	if err := os.MkdirAll(backupDir, 0o755); err != nil {
		t.Fatalf("创建备份目录失败: %v", err)
	}
	if err := os.WriteFile(cfgPath, []byte(cfg), 0o644); err != nil {
		t.Fatalf("写入种子 config 失败: %v", err)
	}
	if err := os.WriteFile(modelsPath, []byte("{\"models\":[{\"slug\":\"fable\"}]}\n"), 0o644); err != nil {
		t.Fatalf("写入脚本目录失败: %v", err)
	}
	if err := os.WriteFile(filepath.Join(backupDir, "config.toml"), []byte("approval_policy = \"never\"\nmodel = \"o3\"\n"), 0o644); err != nil {
		t.Fatalf("写入备份 config 失败: %v", err)
	}

	keepScript := bakeCodexPS1(t, codexKeepQ)
	out := mustRunCodexPS1(t, shell, keepScript, home, "")
	got := readFile(t, cfgPath)
	if !strings.Contains(got, "model = \"o3\"") || strings.Contains(got, "model_catalog_json") {
		t.Errorf("缺 manifest 的 keep 重跑应恢复模型区并清除 catalog 行\nconfig:\n%s", got)
	}
	if _, err := os.Stat(modelsPath); !os.IsNotExist(err) {
		t.Errorf("缺 manifest 的 keep 重跑应删除脚本写过的模型目录文件")
	}
	if !manifestHasLine(t, manifestPath, "model_slug=__keep__") || !manifestHasLine(t, manifestPath, "catalog_value=") {
		t.Errorf("缺 manifest 的 keep 重跑应补一份记录 keep 状态的 manifest:\n%s", readFile(t, manifestPath))
	}
	if !strings.Contains(out, "Removed the script-written model catalog") {
		t.Errorf("keep 重跑应报告删除脚本写过的 catalog:\n%s", out)
	}
	assertValidTOML(t, cfgPath, got)

	out2 := mustRunCodexPS1(t, shell, keepScript, home, "")
	if got2 := readFile(t, cfgPath); got2 != got {
		t.Errorf("清理后的 keep 重跑不应再改模型区\n之前:\n%s\n之后:\n%s", got, got2)
	}
	if !strings.Contains(out2, "Restored the model line this config had before the script's first install") {
		t.Errorf("清理后的 keep 重跑应报告恢复安装前的 model 行:\n%s", out2)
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
