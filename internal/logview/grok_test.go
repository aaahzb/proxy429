package logview

// grok-setup.ps1 / grok-setup.sh are published both as standalone scripts and embedded (grokSetupPS1/grokSetupSH),
// served via /__groksetup.ps1 and /__groksetup.sh: the server bakes BAKED anchors per the query parameters
// (base/model/catalog/search/ctx/cache) and hands the result down; the config page gives the user only a one-line
// irm|iex / curl|bash pull command. If the anchor format is ever changed, the server-side baking silently breaks —
// this test locks anchor uniqueness, key script markers, and the bake/validation behavior.

import (
	"bytes"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// TestGrokSetupPS1Markers locks the Windows template's anchor uniqueness and key markers.
func TestGrokSetupPS1Markers(t *testing.T) {
	// The server's bytes.Replace only replaces the first occurrence; each anchor must appear exactly once.
	for _, anchor := range grokPS1Anchors {
		if n := bytes.Count(grokSetupPS1, []byte(anchor)); n != 1 {
			t.Errorf("锚点 %q 出现 %d 次（应为 1，服务端烤制依赖它做单行替换）", anchor, n)
		}
	}
	// Restore-instruction sentinel: the web's 「还原默认配置」 option is baked into BAKED_MODEL.
	if !bytes.Contains(grokSetupPS1, []byte("'__restore__'")) {
		t.Error("脚本缺少 __restore__ 还原哨兵")
	}
	// Pure ASCII (same rule as the Codex scripts: Chinese garbles/misbehaves on some systems) — no BOM, no byte >= 0x80.
	assertPureASCII(t, "grok-setup.ps1", grokSetupPS1)
	// The default base_url must match the config template's Responses listener default, guarding against drift.
	if !bytes.Contains(grokSetupPS1, []byte("$DEFAULT_BASE_URL = 'http://127.0.0.1:8081/v1'")) {
		t.Error("脚本默认 base_url 不是 http://127.0.0.1:8081/v1")
	}
	// The effort menu: Grok sends no reasoning.effort at all without reasoning_efforts, so the conversation shows
	// no effort — do not delete these lines from the template.
	for _, marker := range []string{
		`reasoning_efforts = ["low", "medium", "high", "xhigh", "max"]`,
		`api_backend = "responses"`,
		`supports_backend_search = true`,
		`context_window = $ContextWindow`,
		// Upgrade-proof redirect: [endpoints] models_base_url is inherited by every model config,
		// including built-in ids a future Grok Build release adds — losing it strands native models.
		// Executable append markers only: the bare strings also appear in the header comment,
		// so they could not catch a deleted append block.
		`$Out.Add('[endpoints]')`,
		`$Out.Add("models_base_url = `,
		`-ceq 'endpoints'`,
		// Cache-friendly option: gated on the baked BAKED_CACHE_FRIENDLY, sets compaction.pruning.retained
		// and features.title_refresh (the latter kills the tool-less full-conversation title refresh,
		// which never matches the main prefix's upstream cache).
		`$CacheFriendly = ($BAKED_CACHE_FRIENDLY -eq '1')`,
		`-ceq 'compaction.pruning'`,
		`$Out.Add('[compaction.pruning]')`,
		`$Out.Add('retained = "after_request"')`,
		`-ceq 'features'`,
		`$Out.Add('[features]')`,
		`$Out.Add('title_refresh = false')`,
	} {
		if !bytes.Contains(grokSetupPS1, []byte(marker)) {
			t.Errorf("grok-setup.ps1 缺少关键标记 %q", marker)
		}
	}
}

// TestGrokSetupSHMarkers locks the macOS/Linux template's anchor uniqueness and key markers (aligned with ps1).
func TestGrokSetupSHMarkers(t *testing.T) {
	for _, anchor := range grokSHAnchors {
		if n := bytes.Count(grokSetupSH, []byte(anchor)); n != 1 {
			t.Errorf("锚点 %q 出现 %d 次（应为 1，服务端烤制依赖它做单行替换）", anchor, n)
		}
	}
	assertPureASCII(t, "grok-setup.sh", grokSetupSH)
	if !bytes.HasPrefix(grokSetupSH, []byte("#!")) {
		t.Error("grok-setup.sh 缺 shebang")
	}
	for _, marker := range []string{
		"backup-proxy429", // Backup directory name (same as ps1; restore recognizes it)
		"'__restore__'",   // Restore sentinel
		`reasoning_efforts = ["low", "medium", "high", "xhigh", "max"]`, // Effort menu (Grok sends no effort without it)
		`api_backend = "responses"`,
		`supports_backend_search = true`,
		"managed_models=", // Manifest line the re-run reads to replace last run's entries
		// Upgrade-proof redirect: [endpoints] models_base_url is inherited by every model config,
		// including built-in ids a future Grok Build release adds — losing it strands native models.
		// Executable append markers only: the bare strings also appear in the header comment,
		// so they could not catch a deleted append block.
		"out_add '[endpoints]'",
		`out_add "models_base_url = `,
		"'endpoints'",
		// Cache-friendly option: gated on the baked BAKED_CACHE_FRIENDLY, sets compaction.pruning.retained
		// and features.title_refresh (the latter kills the tool-less full-conversation title refresh,
		// which never matches the main prefix's upstream cache).
		`[ "$BAKED_CACHE_FRIENDLY" = '1' ] && CACHE_FRIENDLY=1`,
		`elif [ "$hdr" = 'compaction.pruning' ]; then`,
		"out_add '[compaction.pruning]'",
		`out_add 'retained = "after_request"'`,
		`elif [ "$hdr" = 'features' ]; then`,
		"out_add '[features]'",
		`out_add 'title_refresh = false'`,
	} {
		if !bytes.Contains(grokSetupSH, []byte(marker)) {
			t.Errorf("grok-setup.sh 缺少关键标记 %q", marker)
		}
	}
}

// TestGrokScriptHandlerBake verifies the six-parameter bake result and the byte-level delivery contract (ps1 without BOM, sh without CR).
func TestGrokScriptHandlerBake(t *testing.T) {
	qs := "?base=http://127.0.0.1:8081/v1&model=fable&catalog=fable,opus&search=fable-search:fable&ctx=131072&cache=1"

	code, body := serveCodexScript(t, grokScriptHandler(grokSetupPS1, grokPS1Anchors, false), "/__groksetup.ps1"+qs)
	if code != http.StatusOK {
		t.Fatalf("ps1 状态码 = %d（应为 200）", code)
	}
	for _, want := range []string{
		"$BAKED_BASE_URL = 'http://127.0.0.1:8081/v1'",
		"$BAKED_MODEL    = 'fable'",
		"$BAKED_CATALOG  = 'fable,opus'",
		"$BAKED_SEARCH   = 'fable-search:fable'",
		"$BAKED_CONTEXT_WINDOW = '131072'",
		"$BAKED_CACHE_FRIENDLY = '1'",
	} {
		if !bytes.Contains(body, []byte(want)) {
			t.Errorf("ps1 烤制结果缺少 %q", want)
		}
	}
	if bytes.HasPrefix(body, []byte{0xEF, 0xBB, 0xBF}) {
		t.Error("ps1 响应体不应带 BOM（iex 会把 U+FEFF 粘进首条命令名）")
	}

	code, body = serveCodexScript(t, grokScriptHandler(grokSetupSH, grokSHAnchors, true), "/__groksetup.sh"+qs)
	if code != http.StatusOK {
		t.Fatalf("sh 状态码 = %d（应为 200）", code)
	}
	for _, want := range []string{
		"BAKED_BASE_URL='http://127.0.0.1:8081/v1'",
		"BAKED_MODEL='fable'",
		"BAKED_CATALOG='fable,opus'",
		"BAKED_SEARCH='fable-search:fable'",
		"BAKED_CONTEXT_WINDOW='131072'",
		"BAKED_CACHE_FRIENDLY='1'",
	} {
		if !bytes.Contains(body, []byte(want)) {
			t.Errorf("sh 烤制结果缺少 %q", want)
		}
	}
	if bytes.ContainsRune(body, '\r') {
		t.Error("sh 响应体含 CR（服务端应归一为 LF，防 autocrlf 签出烤进 CRLF）")
	}

	// Without ctx/cache the anchors stay empty strings: the script's built-in default (262144) applies and the
	// cache-friendly edit stays off.
	code, body = serveCodexScript(t, grokScriptHandler(grokSetupSH, grokSHAnchors, true), "/__groksetup.sh?model=fable")
	if code != http.StatusOK {
		t.Fatalf("sh 无 ctx 状态码 = %d（应为 200）", code)
	}
	for _, want := range []string{"BAKED_CONTEXT_WINDOW=''", "CONTEXT_WINDOW=262144", "BAKED_CACHE_FRIENDLY=''"} {
		if !bytes.Contains(body, []byte(want)) {
			t.Errorf("sh 缺省下发缺少 %q（缺省时锚点应留空、默认值兜底）", want)
		}
	}
}

// TestGrokScriptHandlerValidation verifies the query whitelist validation and the __restore__ sentinel pass-through.
func TestGrokScriptHandlerValidation(t *testing.T) {
	ps1 := grokScriptHandler(grokSetupPS1, grokPS1Anchors, false)
	bad := map[string]string{
		"model 含单引号":      "/__groksetup.ps1?model=x'y",
		"model 含 *":       "/__groksetup.ps1?model=*fable*",
		"base 非 http(s)":  "/__groksetup.ps1?base=javascript:x",
		"catalog 空段":      "/__groksetup.ps1?catalog=a,,b",
		"catalog 含空格":     "/__groksetup.ps1?catalog=a%20b",
		"catalog 保留名":     "/__groksetup.ps1?catalog=__restore__",
		"catalog 超 64 段":  "/__groksetup.ps1?catalog=" + string(bytes.Repeat([]byte("a,"), 65)) + "a",
		"search 缺冒号":      "/__groksetup.ps1?search=fable-search",
		"search 多冒号":      "/__groksetup.ps1?search=a:b:c",
		"search 空 entry":  "/__groksetup.ps1?search=:fable",
		"search wire 含引号": "/__groksetup.ps1?search=fable-search%3Ax%27y",
		"ctx 非数字":         "/__groksetup.ps1?ctx=abc",
		"ctx 越界":          "/__groksetup.ps1?ctx=100",
		"cache 非 1":       "/__groksetup.ps1?cache=2",
	}
	for name, target := range bad {
		if code, _ := serveCodexScript(t, ps1, target); code != http.StatusBadRequest {
			t.Errorf("%s：状态码 = %d（应为 400）", name, code)
		}
	}
	// The restore sentinel is a legal model value and is baked into BAKED_MODEL verbatim.
	want := "BAKED_MODEL='__restore__'"
	code, body := serveCodexScript(t, grokScriptHandler(grokSetupSH, grokSHAnchors, true), "/__groksetup.sh?model=__restore__")
	if code != http.StatusOK {
		t.Fatalf("model=__restore__ 状态码 = %d（应为 200）", code)
	}
	if !bytes.Contains(body, []byte(want)) {
		t.Errorf("model=__restore__ 烤制结果缺少 %q", want)
	}
}

// TestGrokScriptHandlerIgnoresNativeCompat: consoles from earlier releases baked &native=id1,id2 into
// the one-line command; the handler must keep serving (the parameter is ignored, not baked).
func TestGrokScriptHandlerIgnoresNativeCompat(t *testing.T) {
	cases := []struct {
		name    string
		tpl     []byte
		anchors [6]string
		isSH    bool
		target  string
	}{
		{"ps1", grokSetupPS1, grokPS1Anchors, false, "/__groksetup.ps1?model=fable&native=grok-4.6%2Cgrok-4.5"},
		{"sh", grokSetupSH, grokSHAnchors, true, "/__groksetup.sh?model=fable&native=grok-4.6%2Cgrok-4.5"},
	}
	for _, c := range cases {
		code, body := serveCodexScript(t, grokScriptHandler(c.tpl, c.anchors, c.isSH), c.target)
		if code != http.StatusOK {
			t.Errorf("%s：带 native 兼容参数的状态码 = %d（应为 200）", c.name, code)
		}
		if bytes.Contains(body, []byte("'grok-4.6,grok-4.5'")) {
			t.Errorf("%s：native 兼容参数不应再被烤进脚本", c.name)
		}
	}
}

// TestGrokScriptHandlerLocalOnly verifies the script endpoints are localhost-only.
func TestGrokScriptHandlerLocalOnly(t *testing.T) {
	h := grokScriptHandler(grokSetupPS1, grokPS1Anchors, false)
	rec := httptest.NewRecorder()
	// httptest.NewRequest defaults to RemoteAddr=192.0.2.1:1234 (not localhost).
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/__groksetup.ps1", nil))
	if rec.Code != http.StatusForbidden {
		t.Errorf("非本机访问状态码 = %d（应为 403）", rec.Code)
	}
}

// TestLogViewerGrokCacheToggle pins the cache-friendly checkbox wiring on the console page: the
// checkbox must exist, checking it must append cache=1 to the generated command's query, and its
// change event must regenerate the command (the toggle alone without the listener would show a
// stale command). The bake/validation side and the script merge are covered separately.
func TestLogViewerGrokCacheToggle(t *testing.T) {
	for _, want := range []string{
		`id="grokCache"`,
		`if(document.getElementById('grokCache').checked) qs += '&cache=1';`,
		`document.getElementById('grokCache').addEventListener('change', genGrokCmds);`,
	} {
		if !strings.Contains(logViewerHTML, want) {
			t.Errorf("Grok 缓存友好开关缺少 %q", want)
		}
	}
}
