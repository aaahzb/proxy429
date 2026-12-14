package logview

import (
	"bytes"
	_ "embed"
	"net/http"

	"proxy429/internal/platform"
)

// 严禁把模型名字显式写到编程工具的配置里！
// NEVER write any model name explicitly into a coding tool's configuration. The served scripts only
// configure connectivity (endpoint, context window, compaction); Grok Build keeps its own built-in
// catalog and model names. The only model-id literals a script may handle are the ones it reads from
// the installed Grok at install time, as table keys for window settings (see CLAUDE.md).
//
// grokSetupPS1 / grokSetupSH are the embedded Grok Build one-click setup script templates (Windows / macOS·Linux),
// served via /__groksetup.ps1 and /__groksetup.sh: the server bakes their BAKED anchors per query params
// (base/ctx/compact/cache/action) before sending; the web console only hands the user a one-line fetch command.
// The scripts are also published standalone under internal/logview/scripts/ for users running them directly.
//
//go:embed scripts/grok-setup.ps1
var grokSetupPS1 []byte

//go:embed scripts/grok-setup.sh
var grokSetupSH []byte

// Bake anchors: character-for-character identical to how they're written in the template files (grok_test.go locks each to appear exactly once).
// Values are only substituted into the single-quoted empty-string positions after whitelist validation, so quote escape is impossible.
var grokPS1Anchors = [5]string{"$BAKED_BASE_URL = ''", "$BAKED_CONTEXT_WINDOW = ''", "$BAKED_COMPACT_PERCENT = ''", "$BAKED_CACHE_FRIENDLY = ''", "$BAKED_ACTION = ''"}

var grokSHAnchors = [5]string{"BAKED_BASE_URL=''", "BAKED_CONTEXT_WINDOW=''", "BAKED_COMPACT_PERCENT=''", "BAKED_CACHE_FRIENDLY=''", "BAKED_ACTION=''"}

// grokScriptHandler bakes query parameters into the script template's BAKED anchors before serving — the one-line command
// the config page gives the user (irm '<url>' | iex / bash <(curl -fsSL '<url>')) pulls exactly this baked version, paste and run:
//
//	?base=<url>     Responses listener address (empty = the script asks or uses its default)
//	?ctx=500000     context window written to every built-in model's [model."<id>"] table (empty = 500000; range 4096..2000000)
//	?compact=95     auto-compact trigger percentage, written to [session] auto_compact_threshold_percent (empty = 95; range 1..99)
//	?cache=1|0       cache-friendly on/off: 1 sets [compaction.pruning] retained = "after_request", 0 removes
//	                the retained this script writes (and drops the table when nothing else is left in it);
//	                empty = leave the table untouched (links from older consoles keep their old meaning)
//	?action=restore restore the pre-install backup directly (empty = install; the only other legal value)
//
// The script writes the proxy address, the compaction/window settings and never a default model name; legacy query
// parameters from older consoles (catalog, search, native, …) are ignored, not rejected, so a stale install link
// still installs a working setup; the old restore sentinel ?model=__restore__ still selects restore (legacySetupAction).
//
// With isSH=true, CRLF is additionally normalized to LF (guarding Windows checkouts with autocrlf; bash rejects CR);
// otherwise (ps1) the template file's BOM is stripped (irm|iex decodes by HTTP charset and doesn't need a BOM).
// Localhost only (same rule as the other /__* management endpoints).
func grokScriptHandler(tpl []byte, anchors [5]string, isSH bool) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if !platform.IsLocalRequest(r) {
			http.Error(w, "forbidden (local only)", http.StatusForbidden)
			return
		}
		q := r.URL.Query()
		base := q.Get("base")
		ctxWin := q.Get("ctx")
		compact := q.Get("compact")
		cache := q.Get("cache")
		action := legacySetupAction(q.Get("action"), q.Get("model"))
		if base != "" && (len(base) > 200 || !codexBaseURLRE.MatchString(base)) {
			http.Error(w, "base parameter is not a valid http(s) URL", http.StatusBadRequest)
			return
		}
		if msg := setupWindowQuery(ctxWin, compact, action); msg != "" {
			http.Error(w, msg, http.StatusBadRequest)
			return
		}
		// cache is a three-state switch: 1 = on, 0 = explicitly off (remove what an earlier run wrote),
		// empty = leave the table alone (a link baked by an older console never carried the parameter)
		if cache != "" && cache != "1" && cache != "0" {
			http.Error(w, "cache parameter must be 0 or 1", http.StatusBadRequest)
			return
		}
		out := tpl
		if isSH {
			out = bytes.ReplaceAll(out, []byte("\r\n"), []byte("\n"))
		} else {
			out = bytes.TrimPrefix(out, []byte{0xEF, 0xBB, 0xBF})
		}
		out = bakeScriptAnchors(out, anchors[:], []string{base, ctxWin, compact, cache, action})
		w.Header().Set("Content-Type", "text/plain; charset=utf-8")
		w.Header().Set("Cache-Control", "no-store")
		_, _ = w.Write(out)
	}
}
