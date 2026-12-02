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

// grokSetupPS1 / grokSetupSH are the embedded Grok Build one-click setup script templates (Windows / macOS·Linux),
// served via /__groksetup.ps1 and /__groksetup.sh: the server bakes their BAKED anchors per query params
// (base/model/catalog/search/ctx/native) before sending; the web console only hands the user a one-line fetch command.
// The scripts are also published standalone under internal/logview/scripts/ for users running them directly.
//
//go:embed scripts/grok-setup.ps1
var grokSetupPS1 []byte

//go:embed scripts/grok-setup.sh
var grokSetupSH []byte

// Bake anchors: character-for-character identical to how they're written in the template files (grok_test.go locks each to appear exactly once).
// Values are only substituted into the single-quoted empty-string positions after whitelist validation, so quote escape is impossible.
var grokPS1Anchors = [6]string{"$BAKED_BASE_URL = ''", "$BAKED_MODEL    = ''", "$BAKED_CATALOG  = ''", "$BAKED_SEARCH   = ''", "$BAKED_CONTEXT_WINDOW = ''", "$BAKED_NATIVE   = ''"}

var grokSHAnchors = [6]string{"BAKED_BASE_URL=''", "BAKED_MODEL=''", "BAKED_CATALOG=''", "BAKED_SEARCH=''", "BAKED_CONTEXT_WINDOW=''", "BAKED_NATIVE=''"}

// grokNameRE is the model-entry whitelist: the name becomes a [model.<id>] TOML bare key, so only letters,
// digits, _ and - are allowed (the Codex whitelist is wider because it only needs a JSON slug).
var grokNameRE = regexp.MustCompile(`^[A-Za-z0-9_-]{1,64}$`)

// grokNativeIDRE is the built-in-model override whitelist: ids like grok-4.6 keep their dot, so the script
// writes them as quoted [model."grok-4.6"] keys. Dots must separate non-empty segments.
var grokNativeIDRE = regexp.MustCompile(`^[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]+)*$`)

// grokScriptHandler bakes query parameters into the script template's BAKED anchors before serving — the one-line command
// the config page gives the user (irm '<url>' | iex / bash <(curl -fsSL '<url>')) pulls exactly this baked version, paste and run:
//
//	?model=<name>       default model entry (__restore__ = restore defaults directly; empty = interactive menu inside the script)
//	?base=<url>         Responses listener address (empty = the script asks or uses its default)
//	?catalog=a,b,c      model entries written to ~/.grok/config.toml and Grok's model menu (empty = the default entry alone)
//	?search=entry:wire  web_search entry id and the model name it sends on the wire (empty = the script derives <model>-search)
//	?ctx=262144         context_window declared by every catalog entry (empty = 262144; range 4096..2000000)
//	?native=id1,id2     built-in Grok model ids to redirect through the proxy (quoted [model."<id>"] overrides; empty = none)
//
// With isSH=true, CRLF is additionally normalized to LF (guarding Windows checkouts with autocrlf; bash rejects CR);
// otherwise (ps1) the template file's BOM is stripped (irm|iex decodes by HTTP charset and doesn't need a BOM).
// Localhost only (same rule as the other /__* management endpoints).
func grokScriptHandler(tpl []byte, anchors [6]string, isSH bool) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if !platform.IsLocalRequest(r) {
			http.Error(w, "forbidden (local only)", http.StatusForbidden)
			return
		}
		q := r.URL.Query()
		model := q.Get("model")
		base := q.Get("base")
		catalog := q.Get("catalog")
		search := q.Get("search")
		ctxWin := q.Get("ctx")
		native := q.Get("native")
		nameOK := func(s string) bool { return s != "__restore__" && grokNameRE.MatchString(s) }
		if model != "" && model != "__restore__" && !grokNameRE.MatchString(model) {
			http.Error(w, "model parameter contains illegal characters", http.StatusBadRequest)
			return
		}
		if base != "" && (len(base) > 200 || !codexBaseURLRE.MatchString(base)) {
			http.Error(w, "base parameter is not a valid http(s) URL", http.StatusBadRequest)
			return
		}
		if catalog != "" {
			names := strings.Split(catalog, ",")
			if len(names) > 64 || len(catalog) > 4000 {
				http.Error(w, "catalog parameter too long", http.StatusBadRequest)
				return
			}
			for _, s := range names {
				if !nameOK(s) {
					http.Error(w, "catalog parameter contains illegal characters: "+s, http.StatusBadRequest)
					return
				}
			}
		}
		// search is baked as a single-quoted "<entry>:<wire>" pair; both halves must pass the entry whitelist
		if search != "" {
			parts := strings.Split(search, ":")
			if len(parts) != 2 || !nameOK(parts[0]) || !nameOK(parts[1]) {
				http.Error(w, "search parameter must be <entry>:<wire-model> with legal names", http.StatusBadRequest)
				return
			}
		}
		// ctx is used as a TOML integer once baked, so clamp the range hard here (4k..2M)
		if ctxWin != "" {
			if n, err := strconv.Atoi(ctxWin); !codexDigitsRE.MatchString(ctxWin) || err != nil || n < 4096 || n > 2000000 {
				http.Error(w, "ctx parameter must be an integer in 4096..2000000", http.StatusBadRequest)
				return
			}
		}
		// native is baked as a comma-separated list of built-in ids written as quoted TOML keys; dots are
		// legal there (grok-4.6), quotes and whitespace are not.
		if native != "" {
			ids := strings.Split(native, ",")
			if len(ids) > 64 || len(native) > 4000 {
				http.Error(w, "native parameter too long", http.StatusBadRequest)
				return
			}
			for _, s := range ids {
				if s == "__restore__" || len(s) > 64 || !grokNativeIDRE.MatchString(s) {
					http.Error(w, "native parameter contains an illegal model id: "+s, http.StatusBadRequest)
					return
				}
			}
		}
		out := tpl
		if isSH {
			out = bytes.ReplaceAll(out, []byte("\r\n"), []byte("\n"))
		} else {
			out = bytes.TrimPrefix(out, []byte{0xEF, 0xBB, 0xBF})
		}
		for i, v := range [6]string{base, model, catalog, search, ctxWin, native} {
			if v == "" {
				continue
			}
			a := anchors[i]
			// Anchors end with an empty string ''; replace with a single-quoted string carrying the value (the value passed the whitelist, no single quotes)
			out = bytes.Replace(out, []byte(a), []byte(strings.TrimSuffix(a, "''")+"'"+v+"'"), 1)
		}
		w.Header().Set("Content-Type", "text/plain; charset=utf-8")
		w.Header().Set("Cache-Control", "no-store")
		_, _ = w.Write(out)
	}
}
