package logview

import (
	"bytes"
	_ "embed"
	"net/http"

	"proxy429/internal/platform"
)

// claudeSetupPS1 / claudeSetupSH are the embedded Claude Code one-click setup script templates (Windows / macOS·Linux),
// served via /__claudesetup.ps1 and /__claudesetup.sh: the server bakes their BAKED anchors per query params
// (base/model) before sending; the web console only hands the user a one-line fetch command.
// The scripts are also published standalone under internal/logview/scripts/ for users running them directly.
//
//go:embed scripts/claude-setup.ps1
var claudeSetupPS1 []byte

//go:embed scripts/claude-setup.sh
var claudeSetupSH []byte

// Bake anchors: character-for-character identical to how they're written in the template files (claude_test.go locks each to appear exactly once).
// Values are only substituted into the single-quoted empty-string positions after whitelist validation, so quote escape is impossible.
var claudePS1Anchors = [2]string{"$BAKED_BASE_URL = ''", "$BAKED_MODEL    = ''"}

var claudeSHAnchors = [2]string{"BAKED_BASE_URL=''", "BAKED_MODEL=''"}

// claudeScriptHandler bakes query parameters into the script template's BAKED anchors before serving — the one-line command
// the config page gives the user (irm '<url>' | iex / bash <(curl -fsSL '<url>')) pulls exactly this baked version, paste and run:
//
//	?base=<url>    Anthropic API listener address (empty = the script asks or uses its default)
//	?model=<name>  default ANTHROPIC_MODEL (a route representative name; __keep__ = leave Claude Code's own choice;
//	               __restore__ = restore directly; empty = interactive menu inside the script)
//
// The Claude Code script writes environment variables, not config files, so the model whitelist is the Codex JSON-slug one.
// With isSH=true, CRLF is additionally normalized to LF (guarding Windows checkouts with autocrlf; bash rejects CR);
// otherwise (ps1) the template file's BOM is stripped (irm|iex decodes by HTTP charset and doesn't need a BOM).
// Localhost only (same rule as the other /__* management endpoints).
func claudeScriptHandler(tpl []byte, anchors [2]string, isSH bool) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if !platform.IsLocalRequest(r) {
			http.Error(w, "forbidden (local only)", http.StatusForbidden)
			return
		}
		q := r.URL.Query()
		model := q.Get("model")
		base := q.Get("base")
		if model != "" && model != "__restore__" && model != "__keep__" && !codexSlugRE.MatchString(model) {
			http.Error(w, "model parameter contains illegal characters", http.StatusBadRequest)
			return
		}
		if base != "" && (len(base) > 200 || !codexBaseURLRE.MatchString(base)) {
			http.Error(w, "base parameter is not a valid http(s) URL", http.StatusBadRequest)
			return
		}
		out := tpl
		if isSH {
			out = bytes.ReplaceAll(out, []byte("\r\n"), []byte("\n"))
		} else {
			out = bytes.TrimPrefix(out, []byte{0xEF, 0xBB, 0xBF})
		}
		for i, v := range [2]string{base, model} {
			if v == "" {
				continue
			}
			a := anchors[i]
			// Anchors end with an empty string ''; replace with a single-quoted string carrying the value (the value passed the whitelist, no single quotes)
			out = bytes.Replace(out, []byte(a), []byte(anchors[i][:len(a)-2]+"'"+v+"'"), 1)
		}
		w.Header().Set("Content-Type", "text/plain; charset=utf-8")
		w.Header().Set("Cache-Control", "no-store")
		_, _ = w.Write(out)
	}
}
