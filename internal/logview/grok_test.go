package logview

// grok-setup.ps1 / grok-setup.sh are published both as standalone scripts and embedded (grokSetupPS1/grokSetupSH),
// served via /__groksetup.ps1 and /__groksetup.sh: the server bakes BAKED anchors per the query parameters
// (base/ctx/compact/cache/action) and hands the result down; the config page gives the user only a one-line
// irm|iex / curl|bash pull command. The scripts write addresses, the remote_fetch switch and the shared
// context-window settings - never a default model name; the client keeps its own built-in model catalog
// (features.remote_fetch = false). If the anchor format is ever changed, the server-side baking silently
// breaks - this test locks anchor uniqueness, key script markers, the bake/validation behavior and the
// absence of model-name writes.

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
	// Restore is an action, not a model sentinel.
	if bytes.Contains(grokSetupPS1, []byte("'__restore__'")) {
		t.Error("脚本不应再含 __restore__ 模型哨兵（还原已是 action=restore）")
	}
	// Pure ASCII (same rule as the Codex scripts: Chinese garbles/misbehaves on some systems) — no BOM, no byte >= 0x80.
	assertPureASCII(t, "grok-setup.ps1", grokSetupPS1)
	// The default base_url must match the config template's Responses listener default, guarding against drift.
	if !bytes.Contains(grokSetupPS1, []byte("$DEFAULT_BASE_URL = 'http://127.0.0.1:8081/v1'")) {
		t.Error("脚本默认 base_url 不是 http://127.0.0.1:8081/v1")
	}
	for _, want := range []string{"$DEFAULT_CTX      = 500000", "$DEFAULT_COMPACT  = 95"} {
		if !bytes.Contains(grokSetupPS1, []byte(want)) {
			t.Errorf("脚本缺少 Grok 窗口默认值 %q", want)
		}
	}
	for _, marker := range []string{
		// One address carries both lanes: xai_api_base_url is the public-API base the chat lane
		// and the built-in web-search sub-client follow, and the client keeps its own model
		// catalog. Executable append markers only: the bare strings also appear in the header
		// comment, so they could not catch a deleted append block.
		`$Out.Add('[endpoints]')`,
		`$Out.Add("xai_api_base_url = `,
		`-ceq 'endpoints'`,
		// any [endpoints] models_base_url (earlier script versions wrote one) is deleted: its
		// presence empties Grok's built-in model catalog (field test with Grok Build 1.0.100).
		`-ceq 'models_base_url'`,
		// remote_fetch = false keeps the client's built-in catalog: no /models fetch, the picker
		// shows native grok ids that grow with client upgrades.
		`$Out.Add('[features]')`,
		`$Out.Add('remote_fetch = false')`,
		`-ceq 'features'`,
		// Cache-friendly option: gated on the baked BAKED_CACHE_FRIENDLY, sets compaction.pruning.retained.
		`$CacheFriendly = ($BAKED_CACHE_FRIENDLY -eq '1')`,
		`-ceq 'compaction.pruning'`,
		`$Out.Add('[compaction.pruning]')`,
		`$Out.Add('retained = "after_request"')`,
		// Shared window settings: session-wide compact threshold + per-model context windows.
		`function Get-BuiltinModelIds {`,
		`Could not list Grok''s built-in models`,
		`$Out.Add('[session]')`,
		`$Out.Add("auto_compact_threshold_percent = $($script:CompactPercent)")`,
		`-ceq 'auto_compact_threshold_percent'`,
		`$Out.Add("[model.` + "`" + `"$id` + "`" + `"]")`,
		`$Out.Add("context_window = $($script:CtxWindow)")`,
		`-ceq 'context_window'`,
	} {
		if !bytes.Contains(grokSetupPS1, []byte(marker)) {
			t.Errorf("grok-setup.ps1 缺少关键标记 %q", marker)
		}
	}
	// No model-name writes: the old catalog machinery and any [models] default/web_search write must be gone.
	for _, banned := range []string{
		`$Out.Add("[models]")`,
		`$Out.Add("models_base_url = `,
		`Added endpoints.models_base_url`,
		`$BAKED_CATALOG`,
		`$BAKED_SEARCH`,
		`Build-ModelSections`,
		`reasoning_efforts`,
		`api_backend`,
		`supports_backend_search`,
	} {
		if bytes.Contains(grokSetupPS1, []byte(banned)) {
			t.Errorf("grok-setup.ps1 不应再含模型名写入标记 %q", banned)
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
		"managed_models=", // Manifest line the re-run reads to clean up last run's entries
		`DEFAULT_CTX='500000'`,
		`DEFAULT_COMPACT='95'`,
		// One address carries both lanes: xai_api_base_url is the public-API base the chat lane
		// and the built-in web-search sub-client follow, and the client keeps its own model
		// catalog. Executable append markers only: the bare strings also appear in the header
		// comment, so they could not catch a deleted append block.
		"out_add '[endpoints]'",
		`out_add "xai_api_base_url = `,
		"[ \"$hdr\" = 'endpoints' ]",
		// any [endpoints] models_base_url (earlier script versions wrote one) is deleted: its
		// presence empties Grok's built-in model catalog (field test with Grok Build 1.0.100).
		"models_base_url)",
		// remote_fetch = false keeps the client's built-in catalog: no /models fetch, the picker
		// shows native grok ids that grow with client upgrades.
		"out_add '[features]'",
		"out_add 'remote_fetch = false'",
		"[ \"$hdr\" = 'features' ]",
		// Cache-friendly option: gated on the baked BAKED_CACHE_FRIENDLY, sets compaction.pruning.retained.
		`[ "$BAKED_CACHE_FRIENDLY" = '1' ] && CACHE_FRIENDLY=1`,
		`elif [ "$hdr" = 'compaction.pruning' ]; then`,
		"out_add '[compaction.pruning]'",
		`out_add 'retained = "after_request"'`,
		// Shared window settings: session-wide compact threshold + per-model context windows.
		"_enumerate_models() {",
		"Could not list Grok",
		"out_add '[session]'",
		`out_add "auto_compact_threshold_percent = $COMPACT_PERCENT"`,
		`out_add "[model.\"$id\"]"`,
		`out_add "context_window = $CTX_WINDOW"`,
	} {
		if !bytes.Contains(grokSetupSH, []byte(marker)) {
			t.Errorf("grok-setup.sh 缺少关键标记 %q", marker)
		}
	}
	// No model-name writes: the old catalog machinery and any [models] default/web_search write must be gone.
	for _, banned := range []string{
		"out_add \"[models]\"",
		`out_add "models_base_url = `,
		`Added endpoints.models_base_url`,
		`BAKED_CATALOG`,
		`BAKED_SEARCH`,
		`DEFAULT_MODEL=`,
		`reasoning_efforts`,
		`api_backend`,
		`supports_backend_search`,
	} {
		if bytes.Contains(grokSetupSH, []byte(banned)) {
			t.Errorf("grok-setup.sh 不应再含模型名写入标记 %q", banned)
		}
	}
}

// TestGrokScriptHandlerBake verifies the bake result and the byte-level delivery contract (ps1 without BOM, sh without CR).
// A model value (an old console URL's choice) and the other legacy parameters must be dropped, not baked.
func TestGrokScriptHandlerBake(t *testing.T) {
	qs := "?base=http://127.0.0.1:8081/v1&ctx=131072&compact=90&cache=1&action=restore&model=zzlegacy&catalog=zzlegacy2&search=zzlegacy3:x&native=zzlegacy4"

	code, body := serveCodexScript(t, grokScriptHandler(grokSetupPS1, grokPS1Anchors, false), "/__groksetup.ps1"+qs)
	if code != http.StatusOK {
		t.Fatalf("ps1 状态码 = %d（应为 200）", code)
	}
	for _, want := range []string{
		"$BAKED_BASE_URL = 'http://127.0.0.1:8081/v1'",
		"$BAKED_CONTEXT_WINDOW = '131072'",
		"$BAKED_COMPACT_PERCENT = '90'",
		"$BAKED_CACHE_FRIENDLY = '1'",
		"$BAKED_ACTION = 'restore'",
	} {
		if !bytes.Contains(body, []byte(want)) {
			t.Errorf("ps1 烤制结果缺少 %q", want)
		}
	}
	for _, banned := range []string{"zzlegacy"} {
		if bytes.Contains(body, []byte(banned)) {
			t.Errorf("旧参数不应再被烤进脚本（发现 %s）", banned)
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
		"BAKED_CONTEXT_WINDOW='131072'",
		"BAKED_COMPACT_PERCENT='90'",
		"BAKED_CACHE_FRIENDLY='1'",
		"BAKED_ACTION='restore'",
	} {
		if !bytes.Contains(body, []byte(want)) {
			t.Errorf("sh 烤制结果缺少 %q", want)
		}
	}
	if bytes.ContainsRune(body, '\r') {
		t.Error("sh 响应体含 CR（服务端应归一为 LF，防 autocrlf 签出烤进 CRLF）")
	}

	// Without params the anchors stay empty: the script asks for the address, Grok's own defaults apply
	// (500000 / 95) and the cache-friendly edit stays off; the old catalog/search/model parameters are
	// ignored entirely (no trace in the served script).
	code, body = serveCodexScript(t, grokScriptHandler(grokSetupSH, grokSHAnchors, true), "/__groksetup.sh?model=zzlegacy&catalog=zzlegacy2&search=zzlegacy3:x&native=zzlegacy4")
	if code != http.StatusOK {
		t.Fatalf("sh 无参数状态码 = %d（应为 200）", code)
	}
	for _, want := range []string{"BAKED_BASE_URL=''", "BAKED_CONTEXT_WINDOW=''", "BAKED_COMPACT_PERCENT=''", "BAKED_CACHE_FRIENDLY=''", "BAKED_ACTION=''", "DEFAULT_CTX='500000'", "DEFAULT_COMPACT='95'"} {
		if !bytes.Contains(body, []byte(want)) {
			t.Errorf("sh 缺省下发缺少 %q（缺省时锚点应留空）", want)
		}
	}
	for _, banned := range []string{"zzlegacy"} {
		if bytes.Contains(body, []byte(banned)) {
			t.Errorf("旧参数不应再被烤进脚本（发现 %s）", banned)
		}
	}

	// cache=0 is the explicit "off" state (the console always sends one of the two): baked verbatim,
	// so an unchecked box produces the command that removes what the checked one wrote.
	for _, c := range []struct {
		name string
		h    http.HandlerFunc
		path string
		want string
	}{
		{"ps1 cache off", grokScriptHandler(grokSetupPS1, grokPS1Anchors, false), "/__groksetup.ps1?cache=0", "$BAKED_CACHE_FRIENDLY = '0'"},
		{"sh cache off", grokScriptHandler(grokSetupSH, grokSHAnchors, true), "/__groksetup.sh?cache=0", "BAKED_CACHE_FRIENDLY='0'"},
	} {
		code, body := serveCodexScript(t, c.h, c.path)
		if code != http.StatusOK {
			t.Fatalf("%s 状态码 = %d（应为 200）", c.name, code)
		}
		if !bytes.Contains(body, []byte(c.want)) {
			t.Errorf("%s 烤制结果缺少 %q", c.name, c.want)
		}
	}
}

// TestGrokScriptHandlerValidation verifies the query whitelist validation and the action parameter.
func TestGrokScriptHandlerValidation(t *testing.T) {
	ps1 := grokScriptHandler(grokSetupPS1, grokPS1Anchors, false)
	bad := map[string]string{
		"base 非 http(s)": "/__groksetup.ps1?base=javascript:x",
		"base 含单引号":      "/__groksetup.ps1?base=http://x%27y",
		"base 含空格":       "/__groksetup.ps1?base=http://x%20y",
		"base 超长":        "/__groksetup.ps1?base=http://" + strings.Repeat("a", 200),
		"cache 非 0/1":    "/__groksetup.ps1?cache=2",
		"cache 空串外值":     "/__groksetup.ps1?cache=yes",
		"ctx 非数字":        "/__groksetup.ps1?ctx=abc",
		"ctx 越界":         "/__groksetup.ps1?ctx=4095",
		"compact 越界":     "/__groksetup.ps1?compact=100",
		"action 非法":      "/__groksetup.ps1?action=keep",
	}
	for name, target := range bad {
		if code, _ := serveCodexScript(t, ps1, target); code != http.StatusBadRequest {
			t.Errorf("%s：状态码 = %d（应为 400）", name, code)
		}
	}
	// The only legal action bakes verbatim; an unset action means install.
	for _, c := range []struct {
		name string
		h    http.HandlerFunc
		path string
		want string
	}{
		{"ps1 restore", grokScriptHandler(grokSetupPS1, grokPS1Anchors, false), "/__groksetup.ps1?action=restore", "$BAKED_ACTION = 'restore'"},
		{"sh restore", grokScriptHandler(grokSetupSH, grokSHAnchors, true), "/__groksetup.sh?action=restore", "BAKED_ACTION='restore'"},
		{"ps1 legacy restore", grokScriptHandler(grokSetupPS1, grokPS1Anchors, false), "/__groksetup.ps1?model=__restore__", "$BAKED_ACTION = 'restore'"},
		{"sh legacy restore", grokScriptHandler(grokSetupSH, grokSHAnchors, true), "/__groksetup.sh?model=__restore__", "BAKED_ACTION='restore'"},
		{"sh install", grokScriptHandler(grokSetupSH, grokSHAnchors, true), "/__groksetup.sh", "BAKED_ACTION=''"},
	} {
		code, body := serveCodexScript(t, c.h, c.path)
		if code != http.StatusOK {
			t.Fatalf("%s 状态码 = %d（应为 200）", c.name, code)
		}
		if !bytes.Contains(body, []byte(c.want)) {
			t.Errorf("%s 烤制结果缺少 %q", c.name, c.want)
		}
	}
}

// TestGrokScriptHandlerIgnoresOldParams: consoles from earlier releases baked &model=<name>, &catalog=,
// &search= and &native= into the one-line command; the handler must keep serving and drop them (no 400,
// nothing baked) - a user clicking an old link still gets a working install. (ctx is a real parameter now;
// an old URL whose ctx is out of range is rejected, not silently ignored.)
func TestGrokScriptHandlerIgnoresOldParams(t *testing.T) {
	cases := []struct {
		name    string
		tpl     []byte
		anchors [5]string
		isSH    bool
		target  string
	}{
		{"ps1", grokSetupPS1, grokPS1Anchors, false, "/__groksetup.ps1?model=fable&native=grok-4.6%2Cgrok-4.5&catalog=fable,opus&search=fable-search:fable"},
		{"sh", grokSetupSH, grokSHAnchors, true, "/__groksetup.sh?model=fable&native=grok-4.6%2Cgrok-4.5&catalog=fable,opus&search=fable-search:fable"},
		{"ps1 tricky model", grokSetupPS1, grokPS1Anchors, false, "/__groksetup.ps1?model=x%27y"},
	}
	for _, c := range cases {
		code, body := serveCodexScript(t, grokScriptHandler(c.tpl, c.anchors, c.isSH), c.target)
		if code != http.StatusOK {
			t.Errorf("%s：带旧参数的状态码 = %d（应为 200）", c.name, code)
		}
		for _, banned := range []string{"'fable'", "'fable,opus'", "'fable-search:fable'", "'grok-4.6,grok-4.5'", "x'y"} {
			if bytes.Contains(body, []byte(banned)) {
				t.Errorf("%s：旧参数不应再被烤进脚本（发现 %s）", c.name, banned)
			}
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
		`qs += '&cache=' + (document.getElementById('grokCache').checked ? '1' : '0');`,
		`document.getElementById('grokCache').addEventListener('change', genGrokCmds);`,
	} {
		if !strings.Contains(logViewerHTML, want) {
			t.Errorf("Grok 缓存友好开关缺少 %q", want)
		}
	}
}
