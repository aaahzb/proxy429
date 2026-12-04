package logview

import (
	"bytes"
	_ "embed"
	"net/http"
	"strings"

	"proxy429/internal/platform"
)

// grokSetupPS1 / grokSetupSH are the embedded Grok Build one-click setup script templates (Windows / macOS·Linux),
// served via /__groksetup.ps1 and /__groksetup.sh: the server bakes their BAKED anchors per query params
// (base/model/cache) before sending; the web console only hands the user a one-line fetch command.
// The scripts are also published standalone under internal/logview/scripts/ for users running them directly.
//
//go:embed scripts/grok-setup.ps1
var grokSetupPS1 []byte

//go:embed scripts/grok-setup.sh
var grokSetupSH []byte

// Bake anchors: character-for-character identical to how they're written in the template files (grok_test.go locks each to appear exactly once).
// Values are only substituted into the single-quoted empty-string positions after whitelist/sentinel filtering, so quote escape is impossible.
var grokPS1Anchors = [3]string{"$BAKED_BASE_URL = ''", "$BAKED_MODEL    = ''", "$BAKED_CACHE_FRIENDLY = ''"}

var grokSHAnchors = [3]string{"BAKED_BASE_URL=''", "BAKED_MODEL=''", "BAKED_CACHE_FRIENDLY=''"}

// grokScriptHandler bakes query parameters into the script template's BAKED anchors before serving — the one-line command
// the config page gives the user (irm '<url>' | iex / bash <(curl -fsSL '<url>')) pulls exactly this baked version, paste and run:
//
//	?base=<url>   Responses listener address (empty = the script asks or uses its default)
//	?model=__restore__  restore variant: skip the menu and restore the pre-install backup directly.
//	              Every other value is ignored (the script writes no model names; old console URLs that
//	              still carry one keep working as a plain install, no error)
//	?cache=1      cache-friendly run: the script also sets [compaction.pruning] retained = "after_request";
//	              empty = leave the table untouched; only the literal value 1 is accepted
//
// With isSH=true, CRLF is additionally normalized to LF (guarding Windows checkouts with autocrlf; bash rejects CR);
// otherwise (ps1) the template file's BOM is stripped (irm|iex decodes by HTTP charset and doesn't need a BOM).
// Localhost only (same rule as the other /__* management endpoints).
func grokScriptHandler(tpl []byte, anchors [3]string, isSH bool) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if !platform.IsLocalRequest(r) {
			http.Error(w, "forbidden (local only)", http.StatusForbidden)
			return
		}
		q := r.URL.Query()
		base := q.Get("base")
		model := q.Get("model")
		cache := q.Get("cache")
		if base != "" && (len(base) > 200 || !codexBaseURLRE.MatchString(base)) {
			http.Error(w, "base parameter is not a valid http(s) URL", http.StatusBadRequest)
			return
		}
		// model is a pass-through of the restore sentinel only; any other value (an old
		// console URL's model choice) is dropped instead of baked
		if model != "__restore__" {
			model = ""
		}
		// cache is a boolean switch; only the literal 1 bakes a non-empty anchor
		if cache != "" && cache != "1" {
			http.Error(w, "cache parameter must be 1", http.StatusBadRequest)
			return
		}
		out := tpl
		if isSH {
			out = bytes.ReplaceAll(out, []byte("\r\n"), []byte("\n"))
		} else {
			out = bytes.TrimPrefix(out, []byte{0xEF, 0xBB, 0xBF})
		}
		for i, v := range [3]string{base, model, cache} {
			if v == "" {
				continue
			}
			a := anchors[i]
			// Anchors end with an empty string ''; replace with a single-quoted string carrying the value (base passed the URL regex, model is the restore sentinel, cache is the literal 1 - none can carry a single quote)
			out = bytes.Replace(out, []byte(a), []byte(strings.TrimSuffix(a, "''")+"'"+v+"'"), 1)
		}
		w.Header().Set("Content-Type", "text/plain; charset=utf-8")
		w.Header().Set("Cache-Control", "no-store")
		_, _ = w.Write(out)
	}
}
