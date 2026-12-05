package logview

import (
	"bytes"
	_ "embed"
	"net/http"

	"proxy429/internal/platform"
)

// 严禁把模型名字显式写到编程工具的配置里！
// NEVER write any model name explicitly into a coding tool's configuration. The served scripts only
// configure connectivity (base URL, placeholder token, context window); Claude Code keeps its own
// built-in model names. No model pin, no catalog, no model list may ever be baked into a script here.
//
// claudeSetupPS1 / claudeSetupSH are the embedded Claude Code one-click setup script templates (Windows / macOS·Linux),
// served via /__claudesetup.ps1 and /__claudesetup.sh: the server bakes their BAKED anchors per query params
// (base/ctx/compact/action) before sending; the web console only hands the user a one-line fetch command.
// The scripts are also published standalone under internal/logview/scripts/ for users running them directly.
//
//go:embed scripts/claude-setup.ps1
var claudeSetupPS1 []byte

//go:embed scripts/claude-setup.sh
var claudeSetupSH []byte

// Bake anchors: character-for-character identical to how they're written in the template files (claude_test.go locks each to appear exactly once).
// Values are only substituted into the single-quoted empty-string positions after whitelist validation, so quote escape is impossible.
var claudePS1Anchors = [4]string{"$BAKED_BASE_URL = ''", "$BAKED_CONTEXT_WINDOW = ''", "$BAKED_COMPACT_PERCENT = ''", "$BAKED_ACTION = ''"}

var claudeSHAnchors = [4]string{"BAKED_BASE_URL=''", "BAKED_CONTEXT_WINDOW=''", "BAKED_COMPACT_PERCENT=''", "BAKED_ACTION=''"}

// claudeScriptHandler bakes query parameters into the script template's BAKED anchors before serving — the one-line command
// the config page gives the user (irm '<url>' | iex / bash <(curl -fsSL '<url>')) pulls exactly this baked version, paste and run:
//
//	?base=<url>     Anthropic API listener address (empty = the script asks or uses its default)
//	?ctx=262144     context window used to compute the auto-compact threshold (empty = 262144; range 4096..2000000)
//	?compact=95     auto-compact trigger percentage (empty = 95; range 1..99)
//	?action=restore restore the pre-install environment directly (empty = install; the only other legal value)
//
// The script has exactly two actions: install (write ANTHROPIC_BASE_URL / ANTHROPIC_AUTH_TOKEN and the derived
// CLAUDE_CODE_AUTO_COMPACT_WINDOW value; Claude Code keeps choosing its own built-in model names) and restore.
// Legacy query parameters from older consoles are ignored, not rejected, so a stale install link still installs;
// the old restore sentinel ?model=__restore__ still selects restore (legacySetupAction).
//
// With isSH=true, CRLF is additionally normalized to LF (guarding Windows checkouts with autocrlf; bash rejects CR);
// otherwise (ps1) the template file's BOM is stripped (irm|iex decodes by HTTP charset and doesn't need a BOM).
// Localhost only (same rule as the other /__* management endpoints).
func claudeScriptHandler(tpl []byte, anchors [4]string, isSH bool) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if !platform.IsLocalRequest(r) {
			http.Error(w, "forbidden (local only)", http.StatusForbidden)
			return
		}
		q := r.URL.Query()
		base := q.Get("base")
		ctxWin := q.Get("ctx")
		compact := q.Get("compact")
		action := legacySetupAction(q.Get("action"), q.Get("model"))
		if base != "" && (len(base) > 200 || !codexBaseURLRE.MatchString(base)) {
			http.Error(w, "base parameter is not a valid http(s) URL", http.StatusBadRequest)
			return
		}
		if msg := setupWindowQuery(ctxWin, compact, action); msg != "" {
			http.Error(w, msg, http.StatusBadRequest)
			return
		}
		out := tpl
		if isSH {
			out = bytes.ReplaceAll(out, []byte("\r\n"), []byte("\n"))
		} else {
			out = bytes.TrimPrefix(out, []byte{0xEF, 0xBB, 0xBF})
		}
		out = bakeScriptAnchors(out, anchors[:], []string{base, ctxWin, compact, action})
		w.Header().Set("Content-Type", "text/plain; charset=utf-8")
		w.Header().Set("Cache-Control", "no-store")
		_, _ = w.Write(out)
	}
}
