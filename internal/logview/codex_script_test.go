package logview

// End-to-end lock for the Windows Codex one-click setup: the baked ps1 script runs through
// keep install → pin switch → keep rerun → restore against an isolated CODEX_HOME. This pins
// the behaviors the bash smoke cannot reach on Windows CI: the fast path writes both the model
// pin and model_catalog_json, the manifest stays in sync (model_slug/catalog_value), restore
// deletes the catalog only when the install wrote one, a keep install is allowed with a
// pre-existing catalog file, and duplicate keys in keep mode die with a readable error instead
// of a StrictMode variable exception. The sh side is covered by test/smoke/smoke.sh.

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

// TestCodexScriptKeepLifecyclePS1 drives the full keep → pin → keep → restore lifecycle.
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

	// 3) keep rerun: preserves the pin and catalog; the manifest records keep again but keeps the
	// sticky catalog ownership.
	mustRunCodexPS1(t, shell, keepScript, home, "")
	cfg = readFile(t, cfgPath)
	if !strings.Contains(cfg, "model = \"fable\"") || !strings.Contains(cfg, "model_catalog_json = ") {
		t.Errorf("keep 重跑不应动既有 model/model_catalog_json\nconfig:\n%s", cfg)
	}
	if !manifestHasLine(t, manifestPath, "model_slug=__keep__") || manifestHasLine(t, manifestPath, "catalog_value=") {
		t.Errorf("keep 重跑后 manifest 应记录 keep 且保留非空 catalog_value:\n%s", readFile(t, manifestPath))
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

func readFile(t *testing.T, path string) string {
	t.Helper()
	b, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("读取 %s 失败: %v", path, err)
	}
	return string(b)
}
