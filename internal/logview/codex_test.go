package logview

// codex-setup.ps1 / codex-setup.sh are published both as standalone scripts and embedded (codexSetupPS1/codexSetupSH),
// served via /__codexsetup.ps1 and /__codexsetup.sh: the server bakes BAKED anchors per the query parameters
// (base/ctx/compact/action) and hands the result down; the config page gives the user only a one-line irm|iex /
// curl|bash pull command. The script has exactly two actions - write the proxy config (no model pin, no model
// catalog: the proxy wiring plus the shared context-window / compaction keys and web_search = "live"; the
// provider declares supports_standalone_web_search = true so Codex exposes its own native search tool, which calls
// this proxy's /alpha/search endpoint) and restore. If the anchor format is ever changed, the server-side baking
// silently breaks - this test locks anchor uniqueness, key script markers, and the bake/validation behavior.

import (
	"bytes"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// TestCodexSetupPS1Markers locks the Windows template's anchor uniqueness and key markers.
func TestCodexSetupPS1Markers(t *testing.T) {
	// The server's bytes.Replace only replaces the first occurrence; each anchor must appear exactly once.
	for _, anchor := range codexPS1Anchors {
		if n := bytes.Count(codexSetupPS1, []byte(anchor)); n != 1 {
			t.Errorf("锚点 %q 出现 %d 次（应为 1，服务端烤制依赖它做单行替换）", anchor, n)
		}
	}
	// Restore is an action, not a model sentinel: the old __restore__ model value must be gone.
	if bytes.Contains(codexSetupPS1, []byte("'__restore__'")) {
		t.Error("脚本不应再含 __restore__ 模型哨兵（还原已是 action=restore）")
	}
	// Manifest marker: an install writes no model pin (and this version writes no catalog at all).
	if !bytes.Contains(codexSetupPS1, []byte("$KEEP_MODEL = '__keep__'")) {
		t.Error("脚本缺少 __keep__ manifest 标记定义")
	}
	// ASCII outside the mandatory prohibition comment; the sentence itself must be visible.
	assertPureASCII(t, "codex-setup.ps1", codexSetupPS1)
	// The script requires the proxy Responses listener's default value to match the config template's demo value, guarding against drift between the two.
	if !bytes.Contains(codexSetupPS1, []byte("$DEFAULT_BASE_URL = 'http://127.0.0.1:8081/v1'")) {
		t.Error("脚本默认 base_url 不是 http://127.0.0.1:8081/v1")
	}
	// Shared window defaults (the console bakes the user's values in): 262144 tokens and 95%.
	for _, want := range []string{"$DEFAULT_CTX     = 262144", "$DEFAULT_COMPACT = 95"} {
		if !bytes.Contains(codexSetupPS1, []byte(want)) {
			t.Errorf("脚本缺少共享窗口默认值 %q", want)
		}
	}
	// System-proxy health-check block: defined once, invoked once on the rebuild path (auto-repair of the
	// invisible-503 pitfall; do not delete).
	if n := bytes.Count(codexSetupPS1, []byte("Ensure-NoProxyForLoopback")); n != 2 {
		t.Errorf("Ensure-NoProxyForLoopback 出现 %d 次（应为 2：定义+重建调用）", n)
	}
	// The provider block is written once, by the rebuild itself.
	if n := bytes.Count(codexSetupPS1, []byte("Proxy429 Local Proxy")); n != 1 {
		t.Errorf("Proxy429 Local Proxy 出现 %d 次（应为 1：重建时的 provider 块）", n)
	}
	if !bytes.Contains(codexSetupPS1, []byte("PROXY429_SKIP_PROXY_FIX")) {
		t.Error("脚本缺少 PROXY429_SKIP_PROXY_FIX 测试逃生门")
	}
	// The rebuild writes the shared window keys after forced_login_method and before the provider table.
	for _, want := range []string{
		`$script:KeepOut.Add("model_context_window = $($script:CtxWindow)")`,
		`$script:KeepOut.Add("model_auto_compact_token_limit = $($script:AutoCompactLimit)")`,
		`$script:KeepOut.Add('forced_login_method = "api"')`,
	} {
		if !bytes.Contains(codexSetupPS1, []byte(want)) {
			t.Errorf("codex-setup.ps1 缺少窗口/接线写入 %q", want)
		}
	}
	// No model-name writes anywhere: pin, catalog and bundled-dump machinery must all be gone.
	for _, banned := range []string{
		`$BAKED_MODEL`,
		`$BAKED_CATALOG`,
		`preferred_auth_method`,
		`$KEEP_MODEL    =`,
		`Get-BundledCatalogJson`,
		`debug models --bundled`,
		`use_responses_lite`,
		`model_catalog_json = `,
		`proxy429-models.json"`,
		`BUILTIN_MODELS`,
		`gpt-`,
	} {
		if bytes.Contains(codexSetupPS1, []byte(banned)) {
			t.Errorf("codex-setup.ps1 不应再含模型名/目录写入标记 %q", banned)
		}
	}
	// Internet access is configuration-only: the provider capability plus the mode, nothing else.
	for _, want := range []string{
		`web_search = "live"`,
		`supports_standalone_web_search = true`,
		`$LEGACY_CATALOG_FILENAME = 'proxy429-models.json'`,
	} {
		if !bytes.Contains(codexSetupPS1, []byte(want)) {
			t.Errorf("codex-setup.ps1 缺少联网配置标记 %q", want)
		}
	}
}

// TestCodexSetupSHMarkers locks the macOS/Linux template's anchor uniqueness and key markers (aligned with ps1).
func TestCodexSetupSHMarkers(t *testing.T) {
	for _, anchor := range codexSHAnchors {
		if n := bytes.Count(codexSetupSH, []byte(anchor)); n != 1 {
			t.Errorf("锚点 %q 出现 %d 次（应为 1，服务端烤制依赖它做单行替换）", anchor, n)
		}
	}
	// ASCII outside the mandatory prohibition comment; the sentence itself must be visible.
	assertPureASCII(t, "codex-setup.sh", codexSetupSH)
	if !bytes.HasPrefix(codexSetupSH, []byte("#!")) {
		t.Error("codex-setup.sh 缺 shebang")
	}
	// The provider block is written once, by the rebuild itself.
	if n := bytes.Count(codexSetupSH, []byte("Proxy429 Local Proxy")); n != 1 {
		t.Errorf("Proxy429 Local Proxy 出现 %d 次（应为 1：重建时的 provider 块）", n)
	}
	for _, marker := range []string{
		"backup-proxy429",                    // Backup directory name (same as ps1; restore recognizes it)
		"'__keep__'",                         // Manifest marker: install writes no model pin (and no catalog)
		"PROXY429_SKIP_PROXY_FIX",            // Proxy health-check escape hatch
		"model_context_window = $CTX_WINDOW", // Shared context-window key, written by the rebuild
		"model_auto_compact_token_limit = $AUTO_COMPACT_LIMIT",
		"DEFAULT_CTX='262144'",
		"DEFAULT_COMPACT='95'",
		"app-server daemon",
		`web_search = "live"`,                            // Internet mode only; no model name
		"supports_standalone_web_search = true",          // Provider capability: native Codex search -> /alpha/search
		"LEGACY_CATALOG_FILENAME='proxy429-models.json'", // Cleanup of old installs only
	} {
		if !bytes.Contains(codexSetupSH, []byte(marker)) {
			t.Errorf("codex-setup.sh 缺少关键标记 %q", marker)
		}
	}
	for _, banned := range []string{
		"'__restore__'", "BAKED_MODEL", "BAKED_CATALOG", "preferred_auth_method",
		"write_catalog", "debug models --bundled", "use_responses_lite",
		`model_catalog_json = `, "BUILTIN_MODELS", "gpt-",
	} {
		if bytes.Contains(codexSetupSH, []byte(banned)) {
			t.Errorf("codex-setup.sh 不应再含模型名/目录写入标记 %q", banned)
		}
	}
}

// assertPureASCII locks the delivery rule for all setup scripts:
//   - no BOM (iex/bash would glue U+FEFF onto the first command name);
//   - every byte outside a comment is ASCII. The only non-ASCII text allowed is
//     the mandatory hard-rule comment, so Chinese can never leak into executable
//     code (some shells/consoles garble it), even though the standing user rule
//     must be visible verbatim in every script that may write a tool config.
//
// The prohibition sentence itself is required here, which keeps the rule alive
// across Codex, Claude Code and Grok setup scripts.
func assertPureASCII(t *testing.T, name string, b []byte) {
	t.Helper()
	if bytes.HasPrefix(b, []byte{0xEF, 0xBB, 0xBF}) {
		t.Errorf("%s 不应带 BOM（iex/bash 都会把 U+FEFF 粘进首条命令名）", name)
	}
	if !bytes.Contains(b, []byte("严禁把模型名字显式写到编程工具的配置里")) {
		t.Errorf("%s 缺少硬性规则原句：严禁把模型名字显式写到编程工具的配置里", name)
	}
	for i, line := range bytes.Split(b, []byte("\n")) {
		trimmed := bytes.TrimSpace(line)
		if len(trimmed) > 0 && trimmed[0] == '#' {
			continue // comments (including the mandatory rule) may hold the sentence
		}
		for _, c := range line {
			if c >= 0x80 {
				t.Errorf("%s 第 %d 行的可执行内容含非 ASCII 字节 0x%02x——中文只允许出现在注释里", name, i+1, c)
				break
			}
		}
	}
}

// serveCodexScript runs the handler once with a localhost RemoteAddr and returns the status code and response body.
// target: the request path with query. Returns the status code and response body bytes.
func serveCodexScript(t *testing.T, h http.HandlerFunc, target string) (int, []byte) {
	t.Helper()
	r := httptest.NewRequest(http.MethodGet, target, nil)
	r.RemoteAddr = "127.0.0.1:43210" // httptest defaults to 192.0.2.1, which isLocalRequest rejects
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, r)
	res := rec.Result()
	defer res.Body.Close()
	body, err := io.ReadAll(res.Body)
	if err != nil {
		t.Fatalf("读响应体失败: %v", err)
	}
	return res.StatusCode, body
}

// TestCodexScriptHandlerBake verifies the four-parameter bake result and the byte-level delivery contract (ps1 without BOM, sh without CR).
func TestCodexScriptHandlerBake(t *testing.T) {
	// model/catalog are legacy console parameters: they must be ignored, never baked.
	qs := "?base=http://127.0.0.1:8081/v1&ctx=131072&compact=90&action=restore&model=zzlegacy&catalog=zzlegacy2"

	code, body := serveCodexScript(t, codexScriptHandler(codexSetupPS1, codexPS1Anchors, false), "/__codexsetup.ps1"+qs)
	if code != http.StatusOK {
		t.Fatalf("ps1 状态码 = %d（应为 200）", code)
	}
	for _, want := range []string{
		"$BAKED_BASE_URL = 'http://127.0.0.1:8081/v1'",
		"$BAKED_CONTEXT_WINDOW = '131072'",
		"$BAKED_COMPACT_PERCENT = '90'",
		"$BAKED_ACTION = 'restore'",
	} {
		if !bytes.Contains(body, []byte(want)) {
			t.Errorf("ps1 烤制结果缺少 %q", want)
		}
	}
	for _, banned := range []string{"zzlegacy", "zzlegacy2"} {
		if bytes.Contains(body, []byte(banned)) {
			t.Errorf("旧参数不应再被烤进脚本（发现 %s）", banned)
		}
	}
	if bytes.HasPrefix(body, []byte{0xEF, 0xBB, 0xBF}) {
		t.Error("ps1 响应体不应带 BOM（iex 会把 U+FEFF 粘进首条命令名）")
	}

	code, body = serveCodexScript(t, codexScriptHandler(codexSetupSH, codexSHAnchors, true), "/__codexsetup.sh"+qs)
	if code != http.StatusOK {
		t.Fatalf("sh 状态码 = %d（应为 200）", code)
	}
	for _, want := range []string{
		"BAKED_BASE_URL='http://127.0.0.1:8081/v1'",
		"BAKED_CONTEXT_WINDOW='131072'",
		"BAKED_COMPACT_PERCENT='90'",
		"BAKED_ACTION='restore'",
	} {
		if !bytes.Contains(body, []byte(want)) {
			t.Errorf("sh 烤制结果缺少 %q", want)
		}
	}
	if bytes.ContainsRune(body, '\r') {
		t.Error("sh 响应体含 CR（服务端应归一为 LF，防 autocrlf 签出烤进 CRLF）")
	}

	// Without ctx/compact/action the anchors stay empty strings and the script's built-in defaults (262144/95) apply;
	// an empty action means install.
	code, body = serveCodexScript(t, codexScriptHandler(codexSetupSH, codexSHAnchors, true), "/__codexsetup.sh?base=http://127.0.0.1:8081/v1")
	if code != http.StatusOK {
		t.Fatalf("sh 无 ctx/compact 状态码 = %d（应为 200）", code)
	}
	for _, want := range []string{"BAKED_CONTEXT_WINDOW=''", "BAKED_COMPACT_PERCENT=''", "BAKED_ACTION=''", "DEFAULT_CTX='262144'", "DEFAULT_COMPACT='95'"} {
		if !bytes.Contains(body, []byte(want)) {
			t.Errorf("sh 缺省下发缺少 %q（缺省时锚点应留空、默认值兜底）", want)
		}
	}
}

// TestCodexScriptHandlerValidation verifies the query whitelist validation and the action parameter.
func TestCodexScriptHandlerValidation(t *testing.T) {
	ps1 := codexScriptHandler(codexSetupPS1, codexPS1Anchors, false)
	bad := map[string]string{
		"base 非 http(s)": "/__codexsetup.ps1?base=javascript:x",
		"base 含单引号":      "/__codexsetup.ps1?base=http://x%27y",
		"base 超长":        "/__codexsetup.ps1?base=http://" + strings.Repeat("a", 200),
		"ctx 非数字":        "/__codexsetup.ps1?ctx=abc",
		"ctx 低于 4096":    "/__codexsetup.ps1?ctx=4095",
		"ctx 高于 2000000": "/__codexsetup.ps1?ctx=2000001",
		"ctx 超 7 位":      "/__codexsetup.ps1?ctx=12345678",
		"compact 低于 1":   "/__codexsetup.ps1?compact=0",
		"compact 高于 99":  "/__codexsetup.ps1?compact=100",
		"compact 带引号":    "/__codexsetup.ps1?compact=9%270",
		"action 非法":      "/__codexsetup.ps1?action=keep",
		"action 大小写非法":   "/__codexsetup.ps1?action=RESTORE",
	}
	for name, target := range bad {
		if code, _ := serveCodexScript(t, ps1, target); code != http.StatusBadRequest {
			t.Errorf("%s：状态码 = %d（应为 400）", name, code)
		}
	}
	// action=restore is the only legal action and bakes verbatim on both platforms.
	for _, c := range []struct {
		name string
		h    http.HandlerFunc
		path string
		want string
	}{
		{"ps1", codexScriptHandler(codexSetupPS1, codexPS1Anchors, false), "/__codexsetup.ps1?action=restore", "$BAKED_ACTION = 'restore'"},
		{"sh", codexScriptHandler(codexSetupSH, codexSHAnchors, true), "/__codexsetup.sh?action=restore", "BAKED_ACTION='restore'"},
		{"ps1 legacy restore", codexScriptHandler(codexSetupPS1, codexPS1Anchors, false), "/__codexsetup.ps1?model=__restore__", "$BAKED_ACTION = 'restore'"},
		{"sh legacy restore", codexScriptHandler(codexSetupSH, codexSHAnchors, true), "/__codexsetup.sh?model=__restore__", "BAKED_ACTION='restore'"},
	} {
		code, body := serveCodexScript(t, c.h, c.path)
		if code != http.StatusOK {
			t.Fatalf("%s action=restore 状态码 = %d（应为 200）", c.name, code)
		}
		if !bytes.Contains(body, []byte(c.want)) {
			t.Errorf("%s action=restore 烤制结果缺少 %q", c.name, c.want)
		}
	}
	// Legacy model/catalog parameters from older consoles stay accepted (no 400) and are not baked.
	code, body := serveCodexScript(t, codexScriptHandler(codexSetupSH, codexSHAnchors, true), "/__codexsetup.sh?model=zzlegacy&catalog=zzlegacy2")
	if code != http.StatusOK {
		t.Fatalf("旧参数状态码 = %d（应为 200，旧链接仍能安装）", code)
	}
	if bytes.Contains(body, []byte("zzlegacy")) {
		t.Error("旧 model/catalog 参数不应被烤进脚本")
	}
	if !bytes.Contains(body, []byte("BAKED_ACTION=''")) {
		t.Error("未传 action 时应保持空锚点（安装）")
	}
}

// TestCodexScriptHandlerLocalOnly verifies the script endpoints are localhost-only.
func TestCodexScriptHandlerLocalOnly(t *testing.T) {
	h := codexScriptHandler(codexSetupPS1, codexPS1Anchors, false)
	rec := httptest.NewRecorder()
	// httptest.NewRequest defaults to RemoteAddr=192.0.2.1:1234 (not localhost).
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/__codexsetup.ps1", nil))
	if rec.Code != http.StatusForbidden {
		t.Errorf("非本机访问状态码 = %d（应为 403）", rec.Code)
	}
}

// TestCodexSetupWritesNoModelName locks the two-action contract under the standing hard rule:
// 严禁把模型名字显式写到编程工具的配置里. The scripts write the proxy wiring, the shared window keys,
// web_search = "live" and the provider capability supports_standalone_web_search - never a model pin,
// a model catalog, a model list or any model-name literal. The manifest still records model_slug=__keep__
// so restore/rerun can tell an install that owns nothing apart from legacy files.
func TestCodexSetupWritesNoModelName(t *testing.T) {
	ps1, sh := string(codexSetupPS1), string(codexSetupSH)
	if !strings.Contains(ps1, `$script:KeepOut.Add("model_context_window = $($script:CtxWindow)")`) ||
		!strings.Contains(ps1, `$script:KeepOut.Add("model_auto_compact_token_limit = $($script:AutoCompactLimit)")`) {
		t.Error("ps1: rebuild must write model_context_window and model_auto_compact_token_limit")
	}
	if !strings.Contains(sh, `KR_OUT[$n]="model_context_window = $CTX_WINDOW"`) ||
		!strings.Contains(sh, `KR_OUT[$n]="model_auto_compact_token_limit = $AUTO_COMPACT_LIMIT"`) {
		t.Error("sh: rebuild must write model_context_window and model_auto_compact_token_limit")
	}
	for name, src := range map[string]string{"ps1": ps1, "sh": sh} {
		if strings.Contains(src, "preferred_auth_method") {
			t.Errorf("%s: preferred_auth_method must stay gone", name)
		}
		if !strings.Contains(src, "__keep__") {
			t.Errorf("%s: manifest marker __keep__ must stay", name)
		}
		if !strings.Contains(src, "严禁把模型名字显式写到编程工具的配置里") {
			t.Errorf("%s: the hard-rule sentence must be visible in the code", name)
		}
		if strings.Contains(src, "model_catalog_json = ") {
			t.Errorf("%s: model_catalog_json must never be written", name)
		}
		if !strings.Contains(src, `web_search = "live"`) {
			t.Errorf("%s: internet mode web_search = \"live\" must be written", name)
		}
		if !strings.Contains(src, "supports_standalone_web_search = true") {
			t.Errorf("%s: the provider capability supports_standalone_web_search must be written", name)
		}
	}
}

// TestLogViewerSharedWindowRow pins the console row shared by all three tools: one context-window input and one
// compact-threshold input next to the tool dropdown, per-tool defaults, and no default-model dropdown anywhere.
func TestLogViewerSharedWindowRow(t *testing.T) {
	for _, want := range []string{
		`id="setupClient"`,
		`id="setupCtx" type="number" value="262144" min="4096" max="2000000"`,
		`id="setupCompact" type="number" value="95" min="1" max="99"`,
		`const toolWindowDefaults = {codex:{ctx:262144,compact:95}, grok:{ctx:500000,compact:95}, claude:{ctx:262144,compact:95}};`,
		`function windowQueryParts(){`,
		`function regenerateAllSetupCmds(){ genCodexCmds(); genGrokCmds(); genClaudeCmds(); }`,
		`function syncWindowDefaultsForTool(tool){`,
		`document.getElementById('setupCtx').addEventListener('input', regenerateAllSetupCmds);`,
		`document.getElementById('setupCompact').addEventListener('input', regenerateAllSetupCmds);`,
		`syncWindowDefaultsForTool(v);`,
		`>写入代理配置（使用编程工具内置的模型名）</option>`,
		`>还原配置</option>`,
	} {
		if !strings.Contains(logViewerHTML, want) {
			t.Errorf("共享窗口行缺少 %q", want)
		}
	}
	// The default-model pickers and their derivation code are gone.
	for _, banned := range []string{
		`id="codexModel"`, `id="grokModel"`, `id="claudeModel"`,
		`id="claudeModelCustom"`, `id="codexModelCustom"`,
		`deriveCodexModels`, `matchPat`, `syncModelLists`, `refreshCodexModels`, `refreshClaudeModels`,
		`codexModelChoice`, `claudeModelChoice`,
	} {
		if strings.Contains(logViewerHTML, banned) {
			t.Errorf("页面不应再含默认模型选择 %q", banned)
		}
	}
}
