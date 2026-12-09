package config

import "strings"

// Config is the proxy's configuration, mirroring config.json.
type Config struct {
	Listen                   string            `json:"listen"`
	Upstream                 string            `json:"upstream"`
	Vars                     map[string]string `json:"vars,omitempty"` // Named string variables: any string value in this file can reference them as $NAME / ${NAME}; resolved at load (the file keeps the references)
	MaxRetries               int               `json:"max_retries"`
	BaseDelaySec             float64           `json:"base_delay_s"`
	MaxDelaySec              float64           `json:"max_delay_s"`
	TotalBudgetSec           float64           `json:"total_budget_s"`
	RetryStatusCodes         []int             `json:"retry_status_codes"`
	RespectRetryAfter        bool              `json:"respect_retry_after"`
	UpstreamHeaderTimeoutSec float64           `json:"upstream_header_timeout_s"` // Max seconds to wait for the upstream's first byte; on timeout the request is considered stuck and resent internally. 0 = default 70s
	PingIntervalSec          float64           `json:"ping_interval_s"`           // Interval (seconds) for SSE ping keep-alives sent to the client during 429 retries; 0 = default 5s
	LogRequestDetail         bool              `json:"log_request_detail"`
	LogFile                  string            `json:"log_file"`                      // Log file path; when set, logs are also appended to this file so they can be viewed/copied without a console (e.g. RemoteApp)
	RecentSampleWindow       int               `json:"recent_sample_window"`          // Window size for the status row's "last X" latency/throughput stats; 0 = default 20
	CompactEffort            string            `json:"compactEffort"`                 // Top-level effort pin for client context-compaction requests (Claude Code compact prompt / Codex checkpoint compaction / Grok Build summary prompt): adaptive-thinking bodies get output_config.effort forced to this level (low / mid / high / max; mid goes upstream as medium), beating every route effort pin on those requests. "" = no pin (this parameter never turns thinking off; the request keeps the route pin, else the client's effort). Same adaptive-only gate as routes[].effort (a thinking-off compact is owned by convertOff2Low). The console model column shows that level in its [level] slot in place of the overridden route pin
	FixGrokTitleToolsMiss    bool              `json:"fixGrokTitleToolsMiss"`         // Grok Build's title refresh replays the whole conversation without the tools list, so its prompt never matches the main chain's cached prefix and the full history is billed again. true = copy the lineage parent (main chain) request's tools block verbatim into the refresh request, restoring the tools -> system -> messages prefix match; the console marks refreshes with a [Title] badge either way. false = leave refreshes untouched
	LazyApply                *LazyApplyConfig  `json:"lazyApply,omitempty"`           // Global defaults for route-like objects (behavior fields plus the connection trio url/api/model); a local explicit value wins, noLazyApply opts an object out
	Routes                   []RouteRule       `json:"routes"`                        // Model routing rules; empty = no routing, use the default upstream
	ClassifierRoute          *ClassifierRoute  `json:"classifier_route,omitempty"`    // Dedicated route for classifier requests; classifier hits are routed here regardless of the original model; nil = disabled (a written object stays active even without url — thinking rewrite only — and receives lazyApply connection defaults)
	FastRoute                *FastRoute        `json:"fast_route,omitempty"`          // Dedicated route for fast-mode requests; non-classifier requests carrying "speed":"fast" are routed here; nil = disabled (a written empty object inherits lazyApply connection defaults; without a url the lane stays disengaged)
	MultimodalFallback       *MultimodalRoute  `json:"multimodal_fallback,omitempty"` // Multimodal fallback route; requests containing images that hit a text_only model are rerouted here; nil or url-less = not engaged (a written empty object inherits lazyApply connection defaults)
	SearchFallback           *SearchRoute      `json:"search_fallback,omitempty"`     // Search fallback route; requests with search tools that hit a no_search upstream are rerouted here; nil or url-less = not engaged (a written empty object inherits lazyApply connection defaults)
	ConvertAllToStream       bool              `json:"convertAlltoStream"`            // Global stream conversion: when on, all non-streaming requests are sent upstream as streams, then rebuilt into a single non-streaming JSON response (transparent to the client; the web console shows live output/first-token/tok/s)
	ResponsesListen          string            `json:"responses_listen"`              // OpenAI Responses API listener (e.g. 127.0.0.1:8081); empty = disabled. Translates Responses-protocol requests into Anthropic and feeds the main pipeline, for Codex CLI and similar tools. Starts/stops dynamically on save/reload

	// AllowNoThinkBlock4Anthropic (Responses translation port only; nil/unset = true): a tool-continuation whose history has no
	// replayable signed thinking block gets 400'd by real Anthropic when thinking is on. true (default) = send the requested thinking
	// mode anyway; the main handler's one-shot fallback retries with thinking off if the upstream really rejects it. false = cc-switch
	// mode: thinking preemptively off over such histories. Explicit thinking-off requests never take this door (convertOff2Low still
	// governs those); the native port doesn't check history at all.
	AllowNoThinkBlock4Anthropic *bool `json:"allowNoThinkBlock4Anthropic,omitempty"`

	// KeepMidConversationDeveloper (Responses translation port only; false/unset = off): Codex appends per-turn
	// world-state snapshots as developer input messages (<command_sessions> and friends), and the translation
	// otherwise hoists every developer text into Anthropic's top-level system. Anthropic renders system before
	// messages, so each appended snapshot moves this turn's change point to the head of the prompt and the
	// provider re-bills the whole history (observed: +300 system characters turn a 99.9% hit rate into 3.6%,
	// ~200k tokens per turn). true = only the developer items before the first conversation item join system;
	// later ones stay where they are as a user block behind an operator note, so every turn's prompt extends
	// the previous one and the prefix cache survives. The instruction priority drops from system to user for
	// those later items, hence opt-in.
	KeepMidConversationDeveloper bool `json:"keepMidConversationDeveloper"`
}

// The web console UI language is a program-level preference, not routing config: stored in program-settings.txt
// in the config directory (same family as active-config.txt, see below); config files no longer carry ui_lang (legacy field migrated once at startup).

// AllowNoThinkBlock4Anthropic resolves the Config toggle: nil config / nil field = true (the try-first default; see the field's comment).
func AllowNoThinkBlock4Anthropic(c *Config) bool {
	return c == nil || c.AllowNoThinkBlock4Anthropic == nil || *c.AllowNoThinkBlock4Anthropic
}

// RouteRule defines one model route: matched requests go to the specified upstream with the model name and API key replaced.
// Pattern wildcards the model name with *; on hit, URL overrides the default upstream, API overrides the client token, Model rewrites the request body's model field.
type RouteRule struct {
	Pattern        string               `json:"pattern"`                    // Model-name wildcard, only * supported (matches any characters of any length), e.g. "claude-opus*"
	URL            string               `json:"url"`                        // Target upstream base URL, e.g. https://api.deepseek.com; empty = keep the default upstream (the entry then only remaps model/API or adjusts behavior)
	API            string               `json:"api"`                        // Target API key, sent as Authorization: Bearer; empty = pass through the client's token
	Model          string               `json:"model"`                      // Target model name to rewrite to; empty = leave the model field unchanged
	TextOnly       bool                 `json:"text_only"`                  // Target model is text-only; requests containing images fall back to multimodal_fallback
	NoSearch       bool                 `json:"no_search"`                  // Target upstream does not support search; requests with search tools fall back to search_fallback
	EnhanceSearch  *EnhanceSearchConfig `json:"enhance_search,omitempty"`   // Enhanced search: enabled when non-nil. Marker-shaped standalone search sub-agent requests get the summary instruction injected into the request itself, served by this route's own upstream (single-request mode)
	URLResponseAPI string               `json:"url_response_api,omitempty"` // Native Responses API upstream base URL: when set, Responses-port requests hitting this route are passed through untranslated (affects only the Responses port; Anthropic-port traffic still uses url). Implemented but not battle-tested, hence undocumented
	Thinking       string               `json:"thinking,omitempty"`         // Thinking shape of the target model (Responses translation only): ""/"auto" = look up by client model name; "adaptive" = force adaptive+effort; "budget" = force enabled+budget_tokens
	Effort         string               `json:"effort,omitempty"`           // Adaptive-thinking requests hitting this route get output_config.effort forced to this level: low / mid / high / max (mid goes upstream as medium), whatever the client asked for; "" = never touch the body. Applies only when the body at the pin point (after routing, before the search rewrite and the native off->low upgrades) carries adaptive thinking: an explicit thinking-off is never pinned (the quiet off->low upgrade owns its level), a body already at the level is left untouched, and later body-side rewrites win. Deliberately outside lazyApply (no such key there), so a global default cannot pin every route's effort
	ConvertOff2Low string               `json:"convertOff2Low,omitempty"`   // Per-route thinking-off conversion: ""/unset = off (requests go through untouched); "translate" = Responses translation port only; "all" = translation port + Anthropic native port. When on, an explicit downstream thinking-off is quietly sent upstream as low thinking, with thinking blocks stripped from the response (client unaware)

	ClaudeSearchThinking              string `json:"claudeSearchThinking,omitempty"`              // Standalone search sub-agent requests hitting this route (the Claude Code marker shape, Grok Build's structural search sub-request, and Codex's /alpha/search turn): rewrite thinking to off/low/mid/high/max; unset = fall back (to enhance_search legacy when this route serves, to search_fallback's own setting when diverted there)
	ClaudeSearchSummary               string `json:"claudeSearchSummary,omitempty"`               // Marker-shaped requests: forceLow/forceMid/forceHigh inject the matching summary instruction, noForce disables injection; unset = fall back as above. A set value beats this route's enhance_search legacy fields and (per field) search_fallback's own
	NoBullshitOnEmptyStandaloneSearch *bool  `json:"noBullshitOnEmptyStandaloneSearch,omitempty"` // Standalone search requests (Claude Code's marker, Grok Build's structural shape, Codex's /alpha/search turn): replace an all-empty web-search response with a fixed no-results answer; unset = off here, or inherit search_fallback when diverted. Explicit false beats a fallback true
	NoLazyApply                       bool   `json:"noLazyApply,omitempty"`                       // This route ignores every lazyApply default; its own explicit fields stay authoritative

	Presence ConfigPresence `json:"-"` // Source-key presence captured after variable/pattern expansion
}

// EnhanceSearchConfig holds optional enhanced-search parameters inside a routes entry. When the route hits and the request carries
// search tools, marker-shaped standalone search sub-agent requests get the summary instruction injected into the search request itself
// (single-request mode), served by the route's own url/api/model — the upstream's response passes through untouched.
// Equivalent to no_search via search_fallback, except the search upstream is the route's own.
type EnhanceSearchConfig struct {
	SummaryThinking bool   `json:"summary_thinking"` // Rewrite the injected search request's thinking to low (default off)
	SummaryLevel    string `json:"summary_level"`    // Injected summary instruction's detail level: low (default) / mid / high / max
}

// ClassifierRoute defines the dedicated route for classifier requests: requests matching the classifier (safety check) signature
// are routed to the specified upstream regardless of the original model. Used to push Claude Code's lightweight safety checks to a cheap model, saving main-model quota.
type ClassifierRoute struct {
	URL                     string `json:"url"`                                 // Target upstream base URL
	API                     string `json:"api"`                                 // Target API key; empty = pass through the client's token
	Model                   string `json:"model"`                               // Target model name to rewrite to; empty = leave the model field unchanged
	ClassifierThinking      string `json:"classifier_thinking,omitempty"`       // Shared classifier thinking policy: ""/unset = leave the request's thinking untouched and keep classifier hits out of convertOff2Low; "off" = rewrite the body to thinking-off so classification returns fast; "low" = lower adaptive thinking to effort low (non-adaptive shapes pass through untouched); "inherit" = no classifier rewrite — the classifier only reroutes, and the request then follows its route's normal convertOff2Low rules
	ClassifierThinkingCC    string `json:"classifier_thinking_cc,omitempty"`    // Claude Code override of classifier_thinking; unset = fall back to the shared value
	ClassifierThinkingCodex string `json:"classifier_thinking_codex,omitempty"` // Codex override of classifier_thinking; unset = fall back to the shared value
	ClassifierThinkingGrok  string `json:"classifier_thinking_grok,omitempty"`  // Grok Build override of classifier_thinking; unset = fall back to the shared value
	ConvertOff2Low          string `json:"convertOff2Low,omitempty"`            // Classifier traffic's quiet off->low scope (read by the "inherit" policy; "low" always upgrades): "off"/"" = never upgrade classifier requests; "translate"/"all" = use that scope instead of the matched route's; unset = fall back to lazyApply, then to the matched route's effective value
	NoLazyApply             bool   `json:"noLazyApply,omitempty"`               // This route ignores every lazyApply default; its own explicit fields stay authoritative

	Presence ConfigPresence `json:"-"` // Source-key presence captured after variable/pattern expansion
}

// FastRoute defines the dedicated route for fast-mode requests: non-classifier requests carrying "speed":"fast" go to the specified upstream.
// Claude Code /fast doesn't change the model name, only speeds up output; the proxy injects fake fast rate-limit headers into responses.
type FastRoute struct {
	URL            string `json:"url"`                      // Target upstream base URL
	API            string `json:"api"`                      // Target API key; empty = pass through the client's token
	Model          string `json:"model"`                    // Target model name to rewrite to; empty = leave the model field unchanged
	ConvertOff2Low string `json:"convertOff2Low,omitempty"` // Same semantics as RouteRule.ConvertOff2Low
	NoLazyApply    bool   `json:"noLazyApply,omitempty"`    // This route ignores every lazyApply default

	Presence ConfigPresence `json:"-"` // Source-key presence captured after variable expansion
}

// MultimodalRoute defines the multimodal fallback: when a request contains images but hits a text_only text-only model,
// it is automatically rerouted to the multimodal upstream specified here.
type MultimodalRoute struct {
	URL            string `json:"url"`                      // Target upstream base URL
	API            string `json:"api"`                      // Target API key; empty = pass through the client's token
	Model          string `json:"model"`                    // Target model name to rewrite to; empty = leave the model field unchanged
	ConvertOff2Low string `json:"convertOff2Low,omitempty"` // Same semantics as RouteRule.ConvertOff2Low
	NoLazyApply    bool   `json:"noLazyApply,omitempty"`    // This route ignores every lazyApply default

	Presence ConfigPresence `json:"-"` // Source-key presence captured after variable expansion
}

// SearchRoute defines the search fallback: when a request carries search tools but hits a no_search search-incapable upstream,
// it is automatically rerouted to the search-capable upstream specified here.
type SearchRoute struct {
	URL             string `json:"url"`                      // Target upstream base URL
	API             string `json:"api"`                      // Target API key; empty = pass through the client's token
	Model           string `json:"model"`                    // Target model name to rewrite to; empty = leave the model field unchanged
	ConvertOff2Low  string `json:"convertOff2Low,omitempty"` // Same semantics as RouteRule.ConvertOff2Low
	Thinking        string `json:"thinking,omitempty"`       // Thinking shape of the target model (Responses translation only): ""/"auto" = look up by client model name; "adaptive" = force adaptive+effort; "budget" = force enabled+budget_tokens
	SummaryMode     bool   `json:"summary_mode"`             // Marker-shaped standalone search sub-agent requests: inject the summary instruction (at summary_level) into the search request itself — single request, the upstream's response passed through (legacy; claudeSearchSummary overrides)
	SummaryThinking bool   `json:"summary_thinking"`         // Legacy thinking switch for search sub-agent requests: true rewrites thinking to low (claudeSearchThinking overrides)
	SummaryLevel    string `json:"summary_level"`            // Summary detail under summary_mode: low (default, brief) / mid (medium) / high (thorough) / max (verbatim steps/code/formulas)

	ClaudeSearchThinking              string `json:"claudeSearchThinking,omitempty"`              // Standalone search sub-agent requests (marker, structural Grok, or Codex /alpha/search shape): rewrite thinking to off / low / mid / high / max (beats summary_thinking; unset = legacy behavior)
	ClaudeSearchSummary               string `json:"claudeSearchSummary,omitempty"`               // Marker-shaped standalone search sub-agent requests: forceLow / forceMid / forceHigh inject the matching summary instruction into the search request itself; noForce disables injection (beats summary_mode; unset = legacy behavior)
	NoBullshitOnEmptyStandaloneSearch *bool  `json:"noBullshitOnEmptyStandaloneSearch,omitempty"` // Standalone search requests (marker, structural Grok, or Codex /alpha/search shape): replace an all-empty web-search response with a fixed no-results answer; unset = off unless the matched route explicitly overrides it
	NoLazyApply                       bool   `json:"noLazyApply,omitempty"`                       // This fallback ignores every lazyApply default; its own explicit fields stay authoritative

	Presence ConfigPresence `json:"-"` // Source-key presence captured after variable expansion
}

// ConfigPresence records which JSON object keys were actually present, so lazyApply resolution can
// distinguish an omitted key from an explicit false / "" / null. A nil map means "no JSON metadata"
// (programmatic Go literals keep the existing non-zero-means-set convention); a non-nil empty map
// means a real JSON object that contained no recognized keys.
type ConfigPresence map[string]struct{}

// Written reports whether key was present in the source JSON. Matching is case-insensitive, like
// encoding/json's field-name matching, so a non-canonical "URL" key counts as written. Without
// Presence metadata it falls back to the caller-provided non-zero test, keeping Go-literal configs
// working.
func (p ConfigPresence) Written(key string, nonzero bool) bool {
	if p == nil {
		return nonzero
	}
	if _, ok := p[key]; ok {
		return true
	}
	for k := range p {
		if strings.EqualFold(k, key) {
			return true
		}
	}
	return false
}

// LazyApplyConfig supplies defaults for fields that route-like objects already accept. Connection
// fields (url / api / model) are materialized into every object that omits them at parse time;
// behavior fields are resolved per use. Resolution is per field: an explicitly written local value
// wins over lazyApply (including "" and false), and an omitted local key inherits lazyApply.
// noLazyApply on a route-like object disables all of its defaults.
type LazyApplyConfig struct {
	URL   string `json:"url,omitempty"`   // Default target upstream base URL for routes[] / classifier_route / fast_route / multimodal_fallback / search_fallback
	API   string `json:"api,omitempty"`   // Default target API key for the same objects; a locally written "" keeps passing the client's token through
	Model string `json:"model,omitempty"` // Default model rewrite target for the same objects; a locally written "" keeps the client's model

	TextOnly       bool   `json:"text_only,omitempty"`      // Default for routes[].text_only
	NoSearch       bool   `json:"no_search,omitempty"`      // Default for routes[].no_search
	Thinking       string `json:"thinking,omitempty"`       // Default for routes[].thinking (Responses translation pre-match)
	ConvertOff2Low string `json:"convertOff2Low,omitempty"` // Default for every route-like object that accepts convertOff2Low

	EnhanceSearch *EnhanceSearchConfig `json:"enhance_search,omitempty"` // Default direct-route enhance_search (object; a local object or null wins whole)

	SummaryMode     bool   `json:"summary_mode,omitempty"`     // Default for search_fallback.summary_mode
	SummaryThinking bool   `json:"summary_thinking,omitempty"` // Default for search_fallback.summary_thinking
	SummaryLevel    string `json:"summary_level,omitempty"`    // Default for search_fallback.summary_level

	ClaudeSearchThinking              string `json:"claudeSearchThinking,omitempty"`              // Default for matching claudeSearchThinking fields
	ClaudeSearchSummary               string `json:"claudeSearchSummary,omitempty"`               // Default for matching claudeSearchSummary fields
	NoBullshitOnEmptyStandaloneSearch *bool  `json:"noBullshitOnEmptyStandaloneSearch,omitempty"` // Default for matching empty-search guard fields

	ClassifierThinking      string `json:"classifier_thinking,omitempty"`       // Default for classifier_route.classifier_thinking
	ClassifierThinkingCC    string `json:"classifier_thinking_cc,omitempty"`    // Default for classifier_route.classifier_thinking_cc
	ClassifierThinkingCodex string `json:"classifier_thinking_codex,omitempty"` // Default for classifier_route.classifier_thinking_codex
	ClassifierThinkingGrok  string `json:"classifier_thinking_grok,omitempty"`  // Default for classifier_route.classifier_thinking_grok

	Presence ConfigPresence `json:"-"` // Source-key presence captured after variable expansion
}
