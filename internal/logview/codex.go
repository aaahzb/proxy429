package logview

import (
	"bytes"
	_ "embed"
	"net/http"
	"regexp"
	"strconv"
	"strings"

	"proxy429/internal/platform"
)

// 严禁把模型名字显式写到编程工具的配置里！
// NEVER write any model name explicitly into a coding tool's configuration. The served scripts only
// configure connectivity (provider/base_url/wire_api/context window/web_search); Codex keeps its own
// built-in model names. No model pin, no catalog, no model list may ever be baked into a script here.
//
// codexSetupPS1 / codexSetupSH are the embedded Codex one-click setup script templates (Windows / macOS·Linux),
// served via /__codexsetup.ps1 and /__codexsetup.sh: the server bakes their BAKED anchors per query params
// (base/ctx/compact/action) before sending; the web console only hands the user a one-line fetch command.
// The scripts are also published standalone under internal/logview/scripts/ for users running them directly.
//
//go:embed scripts/codex-setup.ps1
var codexSetupPS1 []byte

//go:embed scripts/codex-setup.sh
var codexSetupSH []byte

// Bake anchors: character-for-character identical to how they're written in the template files (codex_test.go locks each to appear exactly once).
// Values are only substituted into the single-quoted empty-string positions after whitelist validation, so quote escape is impossible.
var codexPS1Anchors = [4]string{"$BAKED_BASE_URL = ''", "$BAKED_CONTEXT_WINDOW = ''", "$BAKED_COMPACT_PERCENT = ''", "$BAKED_ACTION = ''"}

var codexSHAnchors = [4]string{"BAKED_BASE_URL=''", "BAKED_CONTEXT_WINDOW=''", "BAKED_COMPACT_PERCENT=''", "BAKED_ACTION=''"}

// base whitelist: http(s) addresses (host may be IPv4/domain/bracketed IPv6, path optional)
var codexBaseURLRE = regexp.MustCompile(`^https?://[A-Za-z0-9.:\[\]-]+(/[A-Za-z0-9._~/-]*)?$`)

// ctx/compact whitelist: pure digit strings (no quotes, no signs; range checked separately)
var codexDigitsRE = regexp.MustCompile(`^[0-9]{1,7}$`)

// setupWindowQuery validates the setup parameters shared by all three client script endpoints:
// ctx / compact (empty = the script's own default: 262144 / 95 for Codex and Claude, 500000 / 95 for Grok)
// and action (empty = install, "restore" = put the pre-install state back). Any other action is rejected,
// never ignored: a typo must not silently install when the user asked to restore. Returns "" when everything is legal.
func setupWindowQuery(ctxWin, compact, action string) string {
	if ctxWin != "" {
		if n, err := strconv.Atoi(ctxWin); !codexDigitsRE.MatchString(ctxWin) || err != nil || n < 4096 || n > 2000000 {
			return "ctx parameter must be an integer in 4096..2000000"
		}
	}
	if compact != "" {
		if n, err := strconv.Atoi(compact); !codexDigitsRE.MatchString(compact) || err != nil || n < 1 || n > 99 {
			return "compact parameter must be an integer in 1..99"
		}
	}
	if action != "" && action != "restore" {
		return "action parameter must be restore"
	}
	return ""
}

// legacySetupAction maps the old consoles' restore sentinel (?model=__restore__, the only parameter their restore
// commands carried) onto today's action parameter, so a saved restore command keeps restoring instead of falling
// into the script's interactive menu. Every other legacy value stays ignored.
func legacySetupAction(action, model string) string {
	if action == "" && model == "__restore__" {
		return "restore"
	}
	return action
}

// bakeScriptAnchors substitutes the non-empty values into the template's single-quoted empty anchors, in anchor order.
// Every anchor ends in an empty single-quoted literal; the replacement fills that position with a single-quoted value
// (the value passed the whitelist, so it cannot contain a single quote).
func bakeScriptAnchors(out []byte, anchors, vals []string) []byte {
	for i, v := range vals {
		if v == "" {
			continue
		}
		a := anchors[i]
		out = bytes.Replace(out, []byte(a), []byte(strings.TrimSuffix(a, "''")+"'"+v+"'"), 1)
	}
	return out
}

// codexScriptHandler bakes query parameters into the script template's BAKED anchors before serving — the one-line command
// the config page gives the user (irm '<url>' | iex / bash <(curl -fsSL '<url>')) pulls exactly this baked version, paste and run:
//
//	?base=<url>    Responses listener address (empty = the script asks or uses its default)
//	?ctx=262144    context window written to config.toml (empty = 262144; range 4096..2000000)
//	?compact=95    auto-compact trigger percentage (empty = 95; range 1..99)
//	?action=restore restore the pre-install state directly (empty = install; the only other legal value)
//
// The script has exactly two actions: install with Codex's own built-in model names (the script writes the proxy
// wiring plus the shared context-window / compaction keys) and restore. Legacy query parameters from older consoles
// (catalog, …) are ignored, not rejected, so a stale install link still installs a working setup; the old restore
// sentinel ?model=__restore__ still selects restore (legacySetupAction).
//
// With isSH=true, CRLF is additionally normalized to LF (guarding Windows checkouts with autocrlf; bash rejects CR);
// otherwise (ps1) the template file's BOM is stripped: irm|iex decodes by HTTP charset and doesn't need a BOM,
// and iex measurably glues a leading U+FEFF into the first command name and errors (a BOM only helps double-click/file execution).
// Localhost only (same rule as the other /__* management endpoints).
func codexScriptHandler(tpl []byte, anchors [4]string, isSH bool) http.HandlerFunc {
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
