package translate

// models.go — GET /v1/models on the Responses listener port.
//
// Grok Build's built-in models (and anything else configured through
// [endpoints] models_base_url / GROK_MODELS_BASE_URL) fetch {base_url}/models at
// startup, and when the fetch succeeds that list is authoritative: the built-in
// hardcoded catalog is replaced by it (verified against Grok Build 1.0.100 — a
// 404 leaves the model list empty and every id unresolvable unless a
// [model.*] config section re-adds it). Serving this endpoint is therefore what
// keeps the model picker populated with the proxy's routable catalog, and it is
// the upgrade-proof half of the Grok setup: the ids advertised here come from
// the routes configuration (the same derivation the web console bakes into the
// setup script), so a Grok Build upgrade that renames its built-ins doesn't
// change what the client can select and reach.

import (
	"encoding/json"
	"net/http"
	"strings"

	"proxy429/internal/config"
	"proxy429/internal/platform"
)

// ModelCatalog derives the advertised model ids from the routes configuration:
// one representative name per pattern, exactly like the console's
// deriveCodexModels(): the route's own model when it matches the pattern,
// otherwise the pattern without '*'; a pure '*' catch-all is always "Fallback".
// Names must be usable as Grok model ids (letters, digits, _ and -, at most 64),
// and a configured fast_route adds its literal "fast_route" menu name.
func ModelCatalog(c *config.Config) []string {
	if c == nil {
		return nil
	}
	var out []string
	seen := map[string]bool{}
	add := func(name string) {
		if name == "" || len(name) > 64 || seen[name] {
			return
		}
		for i := 0; i < len(name); i++ {
			ch := name[i]
			if ch >= 'A' && ch <= 'Z' || ch >= 'a' && ch <= 'z' || ch >= '0' && ch <= '9' || ch == '_' || ch == '-' {
				continue
			}
			return
		}
		seen[name] = true
		out = append(out, name)
	}
	for i := range c.Routes {
		r := &c.Routes[i]
		p := r.Pattern
		if p == "" || config.IsReservedRoutePattern(p) {
			continue
		}
		m := strings.TrimSpace(r.Model)
		var name string
		switch {
		case p == "*":
			name = "Fallback"
		case m != "" && config.MatchModel(p, m):
			name = m
		default:
			name = strings.ReplaceAll(p, "*", "")
			if name == "" {
				name = m
			}
		}
		add(name)
	}
	if c.FastRoute != nil && c.FastRoute.URL != "" && c.FastRoute.Model != "" {
		add("fast_route")
	}
	return out
}

// ModelsHandler answers GET /v1/models: an OpenAI-style model list
// ({"object":"list","data":[{"id":...,"object":"model",...}]}). The Responses
// listener port is localhost-only like every forwarding lane, so the same
// guard applies here.
func ModelsHandler(w http.ResponseWriter, r *http.Request) {
	if !platform.IsLocalRequest(r) {
		http.Error(w, "forbidden (local only)", http.StatusForbidden)
		return
	}
	if r.Method == http.MethodHead {
		w.WriteHeader(http.StatusOK)
		return
	}
	if r.Method != http.MethodGet {
		writeResponsesError(w, http.StatusMethodNotAllowed, "invalid_request_error", "only GET is supported")
		return
	}
	data := make([]interface{}, 0, 8)
	for _, name := range ModelCatalog(config.Current()) {
		data = append(data, map[string]interface{}{
			"id": name, "object": "model", "created": 0, "owned_by": "proxy429",
		})
	}
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(map[string]interface{}{"object": "list", "data": data})
}
