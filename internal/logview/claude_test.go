package logview

// claude-setup.ps1 / claude-setup.sh are published both as standalone scripts and embedded (claudeSetupPS1/claudeSetupSH),
// served via /__claudesetup.ps1 and /__claudesetup.sh: the server bakes BAKED anchors per the query parameters
// (base/model) and hands the result down; the config page gives the user only a one-line irm|iex / curl|bash pull command.
// If the anchor format is ever changed, the server-side baking silently breaks — this test locks anchor uniqueness,
// key script markers, and the bake/validation behavior.

import (
	"bytes"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// TestClaudeSetupPS1Markers locks the Windows template's anchor uniqueness and key markers.
func TestClaudeSetupPS1Markers(t *testing.T) {
	// The server's bytes.Replace only replaces the first occurrence; each anchor must appear exactly once.
	for _, anchor := range claudePS1Anchors {
		if n := bytes.Count(claudeSetupPS1, []byte(anchor)); n != 1 {
			t.Errorf("锚点 %q 出现 %d 次（应为 1，服务端烤制依赖它做单行替换）", anchor, n)
		}
	}
	// Restore/keep sentinels the web dropdown bakes into BAKED_MODEL.
	for _, marker := range []string{
		"'__restore__'",
		"'__keep__'",
		// The Claude Code script persists User-scope environment variables (effective in every new terminal);
		// a switch to Process scope would silently stop working after the session ends.
		`[Environment]::SetEnvironmentVariable($Name, $Value, 'User')`,
		`'ANTHROPIC_BASE_URL'`,
		`'ANTHROPIC_AUTH_TOKEN'`,
		`'ANTHROPIC_MODEL'`,
		// Restore only reverts values that still equal what the setup wrote (same rule as the Grok script's XAI_API_KEY).
		`if ($cur -ne $p.Wrote) {`,
		// Aborts surface through the sentinel; an ErrorRecord compared with -ne never equals the string,
		// so the entry catch must compare in string context or every abort would rethrow to the user.
		`if ("$_" -ne $ABORT_SENTINEL) { throw }`,
		"backup-proxy429",
		// Per-process temp name: two concurrent runs must not race on one manifest tmp file.
		"$Manifest.tmp.$PID",
		// A truncated or foreign manifest is refused, never trusted (it is the only copy of the pre-install values).
		`if ($map['format'] -ne 'env-v1') {`,
		// The restore listing must not print a real ANTHROPIC_AUTH_TOKEN.
		`return '(hidden)'`,
	} {
		if !bytes.Contains(claudeSetupPS1, []byte(marker)) {
			t.Errorf("claude-setup.ps1 缺少关键标记 %q", marker)
		}
	}
	// Pure ASCII (same rule as the Codex/Grok scripts: Chinese garbles/misbehaves on some systems).
	assertPureASCII(t, "claude-setup.ps1", claudeSetupPS1)
	// The default base must match the config template's Anthropic listener default, guarding against drift.
	if !bytes.Contains(claudeSetupPS1, []byte("$DEFAULT_BASE_URL = 'http://127.0.0.1:8080'")) {
		t.Error("脚本默认 base_url 不是 http://127.0.0.1:8080")
	}
}

// TestClaudeSetupSHMarkers locks the macOS/Linux template's anchor uniqueness and key markers (aligned with ps1).
func TestClaudeSetupSHMarkers(t *testing.T) {
	for _, anchor := range claudeSHAnchors {
		if n := bytes.Count(claudeSetupSH, []byte(anchor)); n != 1 {
			t.Errorf("锚点 %q 出现 %d 次（应为 1，服务端烤制依赖它做单行替换）", anchor, n)
		}
	}
	assertPureASCII(t, "claude-setup.sh", claudeSetupSH)
	if !bytes.HasPrefix(claudeSetupSH, []byte("#!")) {
		t.Error("claude-setup.sh 缺 shebang")
	}
	for _, marker := range []string{
		"backup-proxy429", // Backup directory name (same as ps1; restore recognizes it)
		"'__restore__'",
		"'__keep__'",
		// The marked block is what restore removes; the open/close pair must stay character-identical.
		"# >>> proxy429 claude code setup >>>",
		"# <<< proxy429 claude code setup <<<",
		`export ANTHROPIC_BASE_URL=`,
		`export ANTHROPIC_AUTH_TOKEN=`,
		`export ANTHROPIC_MODEL=`,
		`${SHELL:-}`, // set -u safe: an unset SHELL must fall through to ~/.profile, not abort the install
		// Same-color block rewrite: strip the previous block first, then append — rerunning must stay idempotent.
		`_strip_block "$rc" > "$tmp"`,
		// Piped stdin (`printf ... | bash`) answers the prompts first, then /dev/tty:
		// the sibling Grok script's contract, compatible with curl|bash and bash <(curl ...).
		`[ ! -t 0 ]`,
		`< /dev/tty`,
		`_resolve_path`,          // symlinked rc files (dotfiles managers) are written through to the target
		`_installed_model`,       // __keep__ on a rerun keeps the pin an earlier run wrote
		`Darwin`,                 // macOS bash login shells read .bash_profile, not .bashrc
		`if (skip && buf != "")`, // an unterminated block must not swallow the rest of the rc file
	} {
		if !bytes.Contains(claudeSetupSH, []byte(marker)) {
			t.Errorf("claude-setup.sh 缺少关键标记 %q", marker)
		}
	}
}

// TestClaudeScriptHandlerBake verifies the two-parameter bake result and the byte-level delivery contract (ps1 without BOM, sh without CR).
func TestClaudeScriptHandlerBake(t *testing.T) {
	qs := "?base=http://127.0.0.1:8080&model=fable"

	code, body := serveCodexScript(t, claudeScriptHandler(claudeSetupPS1, claudePS1Anchors, false), "/__claudesetup.ps1"+qs)
	if code != http.StatusOK {
		t.Fatalf("ps1 状态码 = %d（应为 200）", code)
	}
	for _, want := range []string{
		"$BAKED_BASE_URL = 'http://127.0.0.1:8080'",
		"$BAKED_MODEL    = 'fable'",
	} {
		if !bytes.Contains(body, []byte(want)) {
			t.Errorf("ps1 烤制结果缺少 %q", want)
		}
	}
	if bytes.HasPrefix(body, []byte{0xEF, 0xBB, 0xBF}) {
		t.Error("ps1 响应体不应带 BOM（iex 会把 U+FEFF 粘进首条命令名）")
	}

	code, body = serveCodexScript(t, claudeScriptHandler(claudeSetupSH, claudeSHAnchors, true), "/__claudesetup.sh"+qs)
	if code != http.StatusOK {
		t.Fatalf("sh 状态码 = %d（应为 200）", code)
	}
	for _, want := range []string{
		"BAKED_BASE_URL='http://127.0.0.1:8080'",
		"BAKED_MODEL='fable'",
	} {
		if !bytes.Contains(body, []byte(want)) {
			t.Errorf("sh 烤制结果缺少 %q", want)
		}
	}
	if bytes.ContainsRune(body, '\r') {
		t.Error("sh 响应体含 CR（服务端应归一为 LF，防 autocrlf 签出烤进 CRLF）")
	}

	// Without parameters the anchors stay empty: the script's own default applies and it asks at the prompt.
	code, body = serveCodexScript(t, claudeScriptHandler(claudeSetupSH, claudeSHAnchors, true), "/__claudesetup.sh")
	if code != http.StatusOK {
		t.Fatalf("sh 无参状态码 = %d（应为 200）", code)
	}
	for _, want := range []string{"BAKED_BASE_URL=''", "BAKED_MODEL=''"} {
		if !bytes.Contains(body, []byte(want)) {
			t.Errorf("sh 缺省下发缺少 %q（缺省时锚点应留空、由脚本询问）", want)
		}
	}
}

// TestClaudeScriptHandlerValidation verifies the query whitelist validation and the __keep__/__restore__ sentinels.
func TestClaudeScriptHandlerValidation(t *testing.T) {
	ps1 := claudeScriptHandler(claudeSetupPS1, claudePS1Anchors, false)
	bad := map[string]string{
		"model 含单引号":     "/__claudesetup.ps1?model=x'y",
		"model 含空格":      "/__claudesetup.ps1?model=a%20b",
		"base 非 http(s)": "/__claudesetup.ps1?base=javascript:x",
		"base 含单引号":      "/__claudesetup.ps1?base=http://x%27y",
	}
	for name, target := range bad {
		if code, _ := serveCodexScript(t, ps1, target); code != http.StatusBadRequest {
			t.Errorf("%s：状态码 = %d（应为 400）", name, code)
		}
	}
	// The keep/restore sentinels are legal model values and bake verbatim.
	for _, model := range []string{"__keep__", "__restore__"} {
		code, body := serveCodexScript(t, claudeScriptHandler(claudeSetupSH, claudeSHAnchors, true), "/__claudesetup.sh?model="+model)
		if code != http.StatusOK {
			t.Fatalf("model=%s 状态码 = %d（应为 200）", model, code)
		}
		if !bytes.Contains(body, []byte("BAKED_MODEL='"+model+"'")) {
			t.Errorf("model=%s 烤制结果缺少 %q", model, "BAKED_MODEL='"+model+"'")
		}
	}
}

// TestClaudeScriptHandlerLocalOnly verifies the script endpoints are localhost-only.
func TestClaudeScriptHandlerLocalOnly(t *testing.T) {
	h := claudeScriptHandler(claudeSetupPS1, claudePS1Anchors, false)
	rec := httptest.NewRecorder()
	// httptest.NewRequest defaults to RemoteAddr=192.0.2.1:1234 (not localhost).
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/__claudesetup.ps1", nil))
	if rec.Code != http.StatusForbidden {
		t.Errorf("非本机访问状态码 = %d（应为 403）", rec.Code)
	}
}

// TestLogViewerSetupClientSwitch pins the client dropdown wiring: the three panels exist, exactly one selector
// toggles them, and switching regenerates that client's commands.
func TestLogViewerSetupClientSwitch(t *testing.T) {
	for _, want := range []string{
		`id="setupClient"`,
		`id="codexBox"`,
		`id="grokBox"`,
		`id="claudeBox"`,
		`id="claudeModel"`,
		`id="claudeCmdWin"`,
		`id="claudeCmdSh"`,
		`document.getElementById('setupClient').onchange = () => showSetupClient(`,
		`document.getElementById('codexBox').style.display = (v === 'codex') ? '' : 'none';`,
		`document.getElementById('grokBox').style.display = (v === 'grok') ? '' : 'none';`,
		`document.getElementById('claudeBox').style.display = (v === 'claude') ? '' : 'none';`,
		`if(v === 'grok') genGrokCmds();`,
		`else if(v === 'claude') genClaudeCmds();`,
		`else genCodexCmds();`,
		`/__claudesetup.ps1?`,
		`/__claudesetup.sh?`,
		// The Claude panel takes its address from the Anthropic listener, not responses_listen.
		`const addr = String(c.listen || '').trim();`,
	} {
		if !strings.Contains(logViewerHTML, want) {
			t.Errorf("Claude Code 面板缺少 %q", want)
		}
	}
	// Regenerated on every config refresh path (initial load, Config-tab switch, dropdown switch,
	// initial call), not only when the dropdown changes — a stale command would bake a dead address.
	if n := strings.Count(logViewerHTML, "genClaudeCmds();"); n < 4 {
		t.Errorf("genClaudeCmds() 调用点 = %d（应至少 4 处：加载、切 tab、下拉切换、初始）", n)
	}
}

// TestClaudeScriptHandlerByteHygiene feeds deliberately dirty templates through the handler: a CRLF shell
// template (Windows autocrlf checkout) must come back LF-only, and a BOM-prefixed ps1 template must come
// back without the BOM (iex would glue U+FEFF onto the first token).
func TestClaudeScriptHandlerByteHygiene(t *testing.T) {
	crlf := bytes.ReplaceAll(claudeSetupSH, []byte("\n"), []byte("\r\n"))
	code, body := serveCodexScript(t, claudeScriptHandler(crlf, claudeSHAnchors, true), "/__claudesetup.sh")
	if code != http.StatusOK {
		t.Fatalf("CRLF 模板状态码 = %d（应为 200）", code)
	}
	if bytes.ContainsRune(body, '\r') {
		t.Error("CRLF 模板下发后仍含 CR（应归一为 LF）")
	}

	bom := append([]byte{0xEF, 0xBB, 0xBF}, claudeSetupPS1...)
	code, body = serveCodexScript(t, claudeScriptHandler(bom, claudePS1Anchors, false), "/__claudesetup.ps1")
	if code != http.StatusOK {
		t.Fatalf("BOM 模板状态码 = %d（应为 200）", code)
	}
	if bytes.HasPrefix(body, []byte{0xEF, 0xBB, 0xBF}) {
		t.Error("BOM 模板下发后仍带 BOM（iex 会把 U+FEFF 粘进首条命令名）")
	}
}
