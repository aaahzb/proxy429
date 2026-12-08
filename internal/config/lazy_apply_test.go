package config

import (
	"strings"
	"testing"
)

// mustParseLazy parses a config body and fails the test on any error.
func mustParseLazy(t *testing.T, body string) *Config {
	t.Helper()
	c, _, err := ParseConfig([]byte(body))
	if err != nil {
		t.Fatalf("ParseConfig: %v", err)
	}
	return c
}

// TestLazyApplyStrictDecodeAndValidation locks the parser contract: lazyApply is strictly decoded (a typo
// must not silently disable a global default), unsupported connection fields are rejected by name, nested
// enhance_search is strict too, enums are validated, and null/absent mean "no defaults".
func TestLazyApplyStrictDecodeAndValidation(t *testing.T) {
	t.Run("all supported fields", func(t *testing.T) {
		c := mustParseLazy(t, `{"upstream":"http://u","lazyApply":{
			"text_only":true,"no_search":true,"thinking":"adaptive","convertOff2Low":"translate",
			"enhance_search":{"summary_thinking":true,"summary_level":"high"},
			"summary_mode":true,"summary_thinking":true,"summary_level":"max",
			"claudeSearchThinking":"max","claudeSearchSummary":"forceMid",
			"noBullshitOnEmptyStandaloneSearch":true,
			"classifier_thinking":"off","classifier_thinking_cc":"low","classifier_thinking_codex":"off","classifier_thinking_grok":"low"}}`)
		la := c.LazyApply
		if la == nil {
			t.Fatal("LazyApply is nil")
		}
		if !la.TextOnly || !la.NoSearch || la.Thinking != "adaptive" || la.ConvertOff2Low != "translate" {
			t.Errorf("ordinary fields decoded wrong: %+v", la)
		}
		if la.EnhanceSearch == nil || !la.EnhanceSearch.SummaryThinking || la.EnhanceSearch.SummaryLevel != "high" {
			t.Errorf("enhance_search decoded wrong: %+v", la.EnhanceSearch)
		}
		if !la.SummaryMode || !la.SummaryThinking || la.SummaryLevel != "max" {
			t.Errorf("summary fields decoded wrong: %+v", la)
		}
		if la.ClaudeSearchThinking != "max" || la.ClaudeSearchSummary != "forceMid" {
			t.Errorf("claudeSearch fields decoded wrong: %+v", la)
		}
		if la.NoBullshitOnEmptyStandaloneSearch == nil || !*la.NoBullshitOnEmptyStandaloneSearch {
			t.Errorf("guard field decoded wrong: %+v", la.NoBullshitOnEmptyStandaloneSearch)
		}
		if la.ClassifierThinking != "off" || la.ClassifierThinkingCC != "low" || la.ClassifierThinkingCodex != "off" || la.ClassifierThinkingGrok != "low" {
			t.Errorf("classifier fields decoded wrong: %+v", la)
		}
	})

	t.Run("connection fields accepted", func(t *testing.T) {
		c := mustParseLazy(t, `{"upstream":"http://u","lazyApply":{"url":"http://d","api":"sk-d","model":"m-d"}}`)
		la := c.LazyApply
		if la == nil || la.URL != "http://d" || la.API != "sk-d" || la.Model != "m-d" {
			t.Fatalf("connection defaults decoded wrong: %+v", la)
		}
	})

	t.Run("unsupported connection and unknown fields rejected", func(t *testing.T) {
		for _, key := range []string{"pattern", "url_response_api", "bogus"} {
			body := `{"upstream":"http://u","lazyApply":{"` + key + `":"x"}}`
			_, _, err := ParseConfig([]byte(body))
			if err == nil || !strings.Contains(err.Error(), "lazyApply") {
				t.Errorf("lazyApply.%s: want a lazyApply error, got %v", key, err)
			}
		}
	})

	t.Run("nested enhance_search is strict", func(t *testing.T) {
		body := `{"upstream":"http://u","lazyApply":{"enhance_search":{"bogus":1}}}`
		_, _, err := ParseConfig([]byte(body))
		if err == nil || !strings.Contains(err.Error(), "lazyApply.enhance_search") {
			t.Fatalf("want lazyApply.enhance_search error, got %v", err)
		}
	})

	t.Run("enums validated", func(t *testing.T) {
		cases := []struct{ key, value string }{
			{"thinking", "turbo"},
			{"convertOff2Low", "always"},
			{"claudeSearchThinking", "huge"},
			{"claudeSearchSummary", "forceUltra"},
			{"classifier_thinking", "mid"},
			{"classifier_thinking_cc", "high"},
			{"classifier_thinking_codex", "none"},
			{"classifier_thinking_grok", "medium"},
			{"summary_level", "ultra"},
		}
		for _, tc := range cases {
			body := `{"upstream":"http://u","lazyApply":{"` + tc.key + `":"` + tc.value + `"}}`
			_, _, err := ParseConfig([]byte(body))
			if err == nil || !strings.Contains(err.Error(), "lazyApply") {
				t.Errorf("lazyApply.%s=%q: want a lazyApply validation error, got %v", tc.key, tc.value, err)
			}
		}
		body := `{"upstream":"http://u","lazyApply":{"enhance_search":{"summary_level":"ultra"}}}`
		_, _, err := ParseConfig([]byte(body))
		if err == nil || !strings.Contains(err.Error(), "lazyApply.enhance_search") {
			t.Errorf("nested summary_level: want a lazyApply.enhance_search error, got %v", err)
		}
	})

	t.Run("inherit accepted on every classifier key", func(t *testing.T) {
		for _, key := range []string{"classifier_thinking", "classifier_thinking_cc", "classifier_thinking_codex", "classifier_thinking_grok"} {
			body := `{"upstream":"http://u","lazyApply":{"` + key + `":"inherit"}}`
			if _, _, err := ParseConfig([]byte(body)); err != nil {
				t.Errorf("lazyApply.%s=inherit: %v", key, err)
			}
		}
		for _, key := range []string{"classifier_thinking", "classifier_thinking_cc", "classifier_thinking_codex", "classifier_thinking_grok"} {
			body := `{"upstream":"http://u","classifier_route":{"url":"http://c","` + key + `":"inherit"}}`
			if _, _, err := ParseConfig([]byte(body)); err != nil {
				t.Errorf("classifier_route.%s=inherit: %v", key, err)
			}
		}
	})

	t.Run("null and absent mean no defaults", func(t *testing.T) {
		for _, body := range []string{
			`{"upstream":"http://u"}`,
			`{"upstream":"http://u","lazyApply":null}`,
		} {
			if c := mustParseLazy(t, body); c.LazyApply != nil {
				t.Errorf("%s: LazyApply should stay nil, got %+v", body, c.LazyApply)
			}
		}
	})
}

// TestLazyApplyPresence locks explicit-key detection: an explicit false/null is written and must stop
// inheritance, while an absent key inherits. A nil Presence map (Go literal) keeps the non-zero convention.
func TestLazyApplyPresence(t *testing.T) {
	c := mustParseLazy(t, `{"upstream":"http://u","lazyApply":{"text_only":false,"noBullshitOnEmptyStandaloneSearch":null}}`)
	if c.LazyApply == nil {
		t.Fatal("LazyApply is nil")
	}
	if !c.LazyApply.Presence.Written("text_only", false) {
		t.Error("explicit text_only:false must count as written")
	}
	if c.LazyApply.Presence.Written("no_search", false) {
		t.Error("absent no_search must not count as written")
	}
	if !c.LazyApply.Presence.Written("noBullshitOnEmptyStandaloneSearch", false) {
		t.Error("explicit guard:null must count as written")
	}
	if c.LazyApply.NoBullshitOnEmptyStandaloneSearch != nil {
		t.Errorf("guard null should decode to nil, got %v", *c.LazyApply.NoBullshitOnEmptyStandaloneSearch)
	}

	c = mustParseLazy(t, `{"upstream":"http://u","routes":[{"pattern":"a","url":"http://a","text_only":false}]}`)
	if !c.Routes[0].Presence.Written("text_only", false) {
		t.Error("route explicit text_only:false must count as written")
	}
	if c.Routes[0].Presence.Written("no_search", false) {
		t.Error("route absent no_search must not count as written")
	}
}

// TestLazyApplyEffectiveRouteFields locks the per-object rule for ordinary fields: explicit local value
// wins (including explicit false / empty), otherwise lazyApply, otherwise the built-in zero. noLazyApply
// on the object removes only the inherited layer; local values stay authoritative.
func TestLazyApplyEffectiveRouteFields(t *testing.T) {
	c := mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"text_only":true,"no_search":true,"thinking":"adaptive","convertOff2Low":"translate"},
		"routes":[
			{"pattern":"a","url":"http://a"},
			{"pattern":"b","url":"http://b","noLazyApply":true},
			{"pattern":"c","url":"http://c","text_only":false,"no_search":false,"thinking":"budget","convertOff2Low":"all"},
			{"pattern":"d","url":"http://d","noLazyApply":true,"text_only":true,"no_search":true,"thinking":"adaptive","convertOff2Low":"all"}
		],
		"fast_route":{"url":"http://f"},
		"multimodal_fallback":{"url":"http://m","noLazyApply":true},
		"search_fallback":{"url":"http://s"}
	}`)
	r := c.Routes

	if !EffectiveRouteTextOnly(c, &r[0]) || !EffectiveRouteNoSearch(c, &r[0]) {
		t.Error("route a should inherit text_only/no_search")
	}
	if EffectiveRouteTextOnly(c, &r[1]) || EffectiveRouteNoSearch(c, &r[1]) {
		t.Error("route b noLazyApply should ignore the inherited booleans")
	}
	if EffectiveRouteTextOnly(c, &r[2]) || EffectiveRouteNoSearch(c, &r[2]) {
		t.Error("route c explicit false should beat lazyApply true")
	}
	if !EffectiveRouteTextOnly(c, &r[3]) || !EffectiveRouteNoSearch(c, &r[3]) {
		t.Error("route d noLazyApply keeps its local true values")
	}

	if got := EffectiveRouteThinking(c, &r[0]); got != "adaptive" {
		t.Errorf("route a thinking = %q, want adaptive", got)
	}
	if got := EffectiveRouteThinking(c, &r[1]); got != "" {
		t.Errorf("route b noLazyApply thinking = %q, want empty", got)
	}
	if got := EffectiveRouteThinking(c, &r[2]); got != "budget" {
		t.Errorf("route c explicit thinking = %q, want budget", got)
	}
	if got := EffectiveRouteThinking(c, &r[3]); got != "adaptive" {
		t.Errorf("route d local thinking = %q, want adaptive", got)
	}

	conv := func(local string, written, optOut bool) string {
		return EffectiveConvertOff2Low(c, local, written, optOut)
	}
	if got := conv(r[0].ConvertOff2Low, r[0].Presence.Written("convertOff2Low", r[0].ConvertOff2Low != ""), r[0].NoLazyApply); got != "translate" {
		t.Errorf("route a convertOff2Low = %q, want translate", got)
	}
	if got := conv(r[1].ConvertOff2Low, r[1].Presence.Written("convertOff2Low", r[1].ConvertOff2Low != ""), r[1].NoLazyApply); got != "" {
		t.Errorf("route b convertOff2Low = %q, want empty", got)
	}
	if got := conv(r[2].ConvertOff2Low, r[2].Presence.Written("convertOff2Low", r[2].ConvertOff2Low != ""), r[2].NoLazyApply); got != "all" {
		t.Errorf("route c convertOff2Low = %q, want all", got)
	}
	if got := conv(c.FastRoute.ConvertOff2Low, c.FastRoute.Presence.Written("convertOff2Low", c.FastRoute.ConvertOff2Low != ""), c.FastRoute.NoLazyApply); got != "translate" {
		t.Errorf("fast_route convertOff2Low = %q, want translate", got)
	}
	if got := conv(c.MultimodalFallback.ConvertOff2Low, c.MultimodalFallback.Presence.Written("convertOff2Low", c.MultimodalFallback.ConvertOff2Low != ""), c.MultimodalFallback.NoLazyApply); got != "" {
		t.Errorf("multimodal noLazyApply convertOff2Low = %q, want empty", got)
	}
	if got := conv(c.SearchFallback.ConvertOff2Low, c.SearchFallback.Presence.Written("convertOff2Low", c.SearchFallback.ConvertOff2Low != ""), c.SearchFallback.NoLazyApply); got != "translate" {
		t.Errorf("search_fallback convertOff2Low = %q, want translate", got)
	}

	// Go literals have no Presence metadata: non-zero means "written", and lazyApply still fills the rest.
	lit := &Config{LazyApply: &LazyApplyConfig{TextOnly: true, Thinking: "adaptive", ConvertOff2Low: "translate"},
		Routes: []RouteRule{{Pattern: "x", URL: "http://x"}, {Pattern: "y", URL: "http://y", TextOnly: true}}}
	if !EffectiveRouteTextOnly(lit, &lit.Routes[0]) {
		t.Error("Go literal route should inherit text_only")
	}
	if EffectiveRouteNoSearch(lit, &lit.Routes[0]) {
		t.Error("Go literal route with no lazy no_search should stay false")
	}
	if got := EffectiveRouteThinking(lit, &lit.Routes[0]); got != "adaptive" {
		t.Errorf("Go literal route thinking = %q, want adaptive", got)
	}
	if !EffectiveRouteTextOnly(lit, &lit.Routes[1]) {
		t.Error("Go literal local true should win")
	}
}

// TestLazyApplyEffectiveClassifier locks the classifier chain: local per-source > local shared >
// lazy per-source > lazy shared > empty. A key explicitly written as "" blocks the lazy value for that key.
func TestLazyApplyEffectiveClassifier(t *testing.T) {
	c := mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"classifier_thinking":"off","classifier_thinking_cc":"low","classifier_thinking_codex":"off","classifier_thinking_grok":"low"},
		"classifier_route":{"url":"http://c"}
	}`)
	if got := ClassifierThinkingModeFor(c, ClassifierCC); got != "low" {
		t.Errorf("cc inherited mode = %q, want low", got)
	}
	if got := ClassifierThinkingModeFor(c, ClassifierCodex); got != "off" {
		t.Errorf("codex inherited mode = %q, want off", got)
	}
	if got := ClassifierThinkingModeFor(c, ClassifierGrok); got != "low" {
		t.Errorf("grok inherited mode = %q, want low", got)
	}

	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"classifier_thinking":"off","classifier_thinking_cc":"low"},
		"classifier_route":{"url":"http://c","classifier_thinking":"","classifier_thinking_cc":""}
	}`)
	if got := ClassifierThinkingModeFor(c, ClassifierCC); got != "" {
		t.Errorf("explicit empty cc/shared must block lazy values, got %q", got)
	}
	if got := ClassifierThinkingModeFor(c, ClassifierCodex); got != "" {
		t.Errorf("explicit empty shared must block lazy shared, got %q", got)
	}

	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"classifier_thinking":"off","classifier_thinking_cc":"low","classifier_thinking_codex":"off","classifier_thinking_grok":"low"},
		"classifier_route":{"url":"http://c","noLazyApply":true}
	}`)
	for _, kind := range []ClassifierSource{ClassifierCC, ClassifierCodex, ClassifierGrok} {
		if got := ClassifierThinkingModeFor(c, kind); got != "" {
			t.Errorf("noLazyApply classifier mode = %q, want empty", got)
		}
	}

	// Local shared still coexists with an inherited per-source value.
	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"classifier_thinking_cc":"low"},
		"classifier_route":{"url":"http://c","classifier_thinking":"off"}
	}`)
	if got := ClassifierThinkingModeFor(c, ClassifierCC); got != "low" {
		t.Errorf("inherited cc should win over local shared off, got %q", got)
	}

	// A local per-source Grok override beats the shared value; Codex stays on the shared one.
	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"classifier_route":{"url":"http://c","classifier_thinking":"off","classifier_thinking_grok":"low"}
	}`)
	if got := ClassifierThinkingModeFor(c, ClassifierGrok); got != "low" {
		t.Errorf("local grok override = %q, want low", got)
	}
	if got := ClassifierThinkingModeFor(c, ClassifierCodex); got != "off" {
		t.Errorf("codex should keep shared off, got %q", got)
	}

	// "inherit" is an explicit per-source decision (reroute only): it beats the shared value, while the other
	// sources keep following it. A shared "inherit" resolves the same way for every source.
	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"classifier_route":{"url":"http://c","classifier_thinking":"off","classifier_thinking_grok":"inherit"}
	}`)
	if got := ClassifierThinkingModeFor(c, ClassifierGrok); got != "inherit" {
		t.Errorf("local grok inherit = %q, want inherit", got)
	}
	if got := ClassifierThinkingModeFor(c, ClassifierCC); got != "off" {
		t.Errorf("cc should keep shared off, got %q", got)
	}
	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"classifier_route":{"url":"http://c","classifier_thinking":"inherit"}
	}`)
	for _, kind := range []ClassifierSource{ClassifierCC, ClassifierCodex, ClassifierGrok} {
		if got := ClassifierThinkingModeFor(c, kind); got != "inherit" {
			t.Errorf("shared inherit mode = %q, want inherit", got)
		}
	}
}

// TestClassifierConvertOff2Low locks the classifier lane's quiet-upgrade resolution: an explicit
// classifier_route.convertOff2Low wins (with "off" / "" meaning never upgrade, and an explicitly written ""
// still blocking inheritance), then lazyApply's value, then the matched routes[] entry's effective value —
// the behavior before classifier_route had the field, so existing configs are unchanged.
func TestClassifierConvertOff2Low(t *testing.T) {
	// Neither written: the matched route's effective value keeps the old behavior.
	c := mustParseLazy(t, `{"upstream":"http://u",
		"routes":[{"pattern":"*","url":"http://r","convertOff2Low":"all"}],
		"classifier_route":{"url":"http://c"}}`)
	if got := ClassifierConvertOff2Low(c, &c.Routes[0]); got != "all" {
		t.Errorf("matched route fallback = %q, want all", got)
	}
	if got := ClassifierConvertOff2Low(c, nil); got != "" {
		t.Errorf("no match = %q, want empty", got)
	}

	// lazyApply fills an omitted classifier_route field.
	c = mustParseLazy(t, `{"upstream":"http://u","lazyApply":{"convertOff2Low":"all"},
		"routes":[{"pattern":"*","url":"http://r"}],"classifier_route":{"url":"http://c"}}`)
	if got := ClassifierConvertOff2Low(c, &c.Routes[0]); got != "all" {
		t.Errorf("lazyApply fallback = %q, want all", got)
	}

	// Local "off" beats lazyApply "all" and the matched route: classifier traffic is never upgraded.
	c = mustParseLazy(t, `{"upstream":"http://u","lazyApply":{"convertOff2Low":"all"},
		"routes":[{"pattern":"*","url":"http://r","convertOff2Low":"all"}],
		"classifier_route":{"url":"http://c","convertOff2Low":"off"}}`)
	if c.ClassifierRoute.ConvertOff2Low != "" {
		t.Errorf("load must normalize off to empty, got %q", c.ClassifierRoute.ConvertOff2Low)
	}
	if !c.ClassifierRoute.Presence.Written("convertOff2Low", false) {
		t.Error("explicit off must count as written")
	}
	if got := ClassifierConvertOff2Low(c, &c.Routes[0]); got != "" {
		t.Errorf("local off = %q, want empty (explicit local wins)", got)
	}

	// Local "all" beats lazyApply "translate".
	c = mustParseLazy(t, `{"upstream":"http://u","lazyApply":{"convertOff2Low":"translate"},
		"routes":[{"pattern":"*","url":"http://r"}],"classifier_route":{"url":"http://c","convertOff2Low":"all"}}`)
	if got := ClassifierConvertOff2Low(c, &c.Routes[0]); got != "all" {
		t.Errorf("local all = %q, want all (explicit local wins)", got)
	}

	// An explicitly written "" is a decision too: it blocks lazyApply and means never upgrade.
	c = mustParseLazy(t, `{"upstream":"http://u","lazyApply":{"convertOff2Low":"all"},
		"routes":[{"pattern":"*","url":"http://r","convertOff2Low":"all"}],"classifier_route":{"url":"http://c","convertOff2Low":""}}`)
	if got := ClassifierConvertOff2Low(c, &c.Routes[0]); got != "" {
		t.Errorf("explicit empty = %q, want empty", got)
	}

	// noLazyApply removes only the inherited layer; the matched-route fallback still applies.
	c = mustParseLazy(t, `{"upstream":"http://u","lazyApply":{"convertOff2Low":"all"},
		"routes":[{"pattern":"*","url":"http://r","convertOff2Low":"all"}],
		"classifier_route":{"url":"http://c","noLazyApply":true}}`)
	if got := ClassifierConvertOff2Low(c, &c.Routes[0]); got != "all" {
		t.Errorf("noLazyApply matched-route fallback = %q, want all", got)
	}

	// Go literals have no Presence metadata: "off" still resolves to "never upgrade".
	lit := &Config{ClassifierRoute: &ClassifierRoute{ConvertOff2Low: "off"},
		LazyApply: &LazyApplyConfig{ConvertOff2Low: "all"}}
	if got := ClassifierConvertOff2Low(lit, nil); got != "" {
		t.Errorf("literal off = %q, want empty", got)
	}
	if got := ClassifierConvertOff2Low(nil, nil); got != "" {
		t.Errorf("nil config = %q, want empty", got)
	}

	// Invalid values are rejected by name; the valid three are accepted.
	for _, v := range []string{"off", "translate", "all", ""} {
		body := `{"upstream":"http://u","classifier_route":{"url":"http://c","convertOff2Low":"` + v + `"}}`
		if _, _, err := ParseConfig([]byte(body)); err != nil {
			t.Errorf("classifier_route.convertOff2Low=%q: %v", v, err)
		}
	}
	for _, v := range []string{"always", "true", "none"} {
		body := `{"upstream":"http://u","classifier_route":{"url":"http://c","convertOff2Low":"` + v + `"}}`
		_, _, err := ParseConfig([]byte(body))
		if err == nil || !strings.Contains(err.Error(), "classifier_route") {
			t.Errorf("classifier_route.convertOff2Low=%q: want a classifier_route validation error, got %v", v, err)
		}
	}
}

// TestLazyApplyEffectiveDirectSearch locks the direct-route search merge: each field resolves
// independently (local > lazy > built-in), while enhance_search is atomic (local object or null wins whole).
func TestLazyApplyEffectiveDirectSearch(t *testing.T) {
	c := mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh",
			"enhance_search":{"summary_thinking":true,"summary_level":"high"}},
		"routes":[{"pattern":"a","url":"http://a"}]
	}`)
	inject, think := ResolveSearchBehavior(EffectiveDirectSearchSettings(c, &c.Routes[0]))
	if inject != "high" || think != "max" {
		t.Errorf("inherited direct search = (%q,%q), want (high,max)", inject, think)
	}

	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh"},
		"routes":[{"pattern":"a","url":"http://a","claudeSearchThinking":"off","claudeSearchSummary":"noForce"}]
	}`)
	inject, think = ResolveSearchBehavior(EffectiveDirectSearchSettings(c, &c.Routes[0]))
	if inject != "" || think != "off" {
		t.Errorf("local direct search = (%q,%q), want empty/off", inject, think)
	}

	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"enhance_search":{"summary_thinking":true,"summary_level":"high"}},
		"routes":[{"pattern":"a","url":"http://a","enhance_search":null}]
	}`)
	inject, think = ResolveSearchBehavior(EffectiveDirectSearchSettings(c, &c.Routes[0]))
	if inject != "" || think != "" {
		t.Errorf("explicit null enhance_search = (%q,%q), want empty", inject, think)
	}

	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","enhance_search":{"summary_thinking":true,"summary_level":"high"}},
		"routes":[{"pattern":"a","url":"http://a","enhance_search":{}}]
	}`)
	inject, think = ResolveSearchBehavior(EffectiveDirectSearchSettings(c, &c.Routes[0]))
	if inject != "low" || think != "max" {
		t.Errorf("local empty enhance object = (%q,%q), want (low,max)", inject, think)
	}

	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh","enhance_search":{"summary_level":"high"}},
		"routes":[{"pattern":"a","url":"http://a","noLazyApply":true}]
	}`)
	inject, think = ResolveSearchBehavior(EffectiveDirectSearchSettings(c, &c.Routes[0]))
	if inject != "" || think != "" {
		t.Errorf("direct noLazyApply = (%q,%q), want empty", inject, think)
	}
}

// TestLazyApplyEffectiveFallbackSearch locks the diverted-request merge. lazyApply behaves as if the
// supported keys were written into each object; the existing route-over-fallback precedence then applies.
func TestLazyApplyEffectiveFallbackSearch(t *testing.T) {
	base := `{
		"upstream":"http://u",
		"lazyApply":{"convertOff2Low":"translate","summary_mode":true,"summary_thinking":true,
			"summary_level":"max","claudeSearchThinking":"max","claudeSearchSummary":"forceHigh",
			"noBullshitOnEmptyStandaloneSearch":true},
		"routes":[{"pattern":"a","url":"http://a","no_search":true}],
		"search_fallback":{"url":"http://s"}
	}`
	c := mustParseLazy(t, base)
	eff := EffectiveFallbackSearchSettings(c, &c.Routes[0], c.SearchFallback)
	inject, think := ResolveSearchBehavior(eff)
	if inject != "high" || think != "max" {
		t.Errorf("inherited fallback search = (%q,%q), want (high,max)", inject, think)
	}
	if eff.ConvertOff2Low != "translate" {
		t.Errorf("fallback convertOff2Low = %q, want translate", eff.ConvertOff2Low)
	}
	if !EffectiveSearchGuard(c, &c.Routes[0], c.SearchFallback) {
		t.Error("inherited guard should be true")
	}

	// A route's inherited value participates in route-over-fallback precedence.
	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh"},
		"routes":[{"pattern":"a","url":"http://a","no_search":true}],
		"search_fallback":{"url":"http://s","claudeSearchThinking":"low","claudeSearchSummary":"forceLow"}
	}`)
	inject, think = ResolveSearchBehavior(EffectiveFallbackSearchSettings(c, &c.Routes[0], c.SearchFallback))
	if inject != "high" || think != "max" {
		t.Errorf("route inherited values should beat fallback locals = (%q,%q), want (high,max)", inject, think)
	}

	// A route-local explicit value still beats its own inherited value and the fallback.
	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh"},
		"routes":[{"pattern":"a","url":"http://a","no_search":true,"claudeSearchThinking":"mid","claudeSearchSummary":"forceMid"}],
		"search_fallback":{"url":"http://s","claudeSearchThinking":"low","claudeSearchSummary":"forceLow"}
	}`)
	inject, think = ResolveSearchBehavior(EffectiveFallbackSearchSettings(c, &c.Routes[0], c.SearchFallback))
	if inject != "mid" || think != "mid" {
		t.Errorf("route locals = (%q,%q), want (mid,mid)", inject, think)
	}

	// Route noLazyApply removes the route layer; the fallback's own explicit value wins.
	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh"},
		"routes":[{"pattern":"a","url":"http://a","no_search":true,"noLazyApply":true}],
		"search_fallback":{"url":"http://s","claudeSearchThinking":"low","claudeSearchSummary":"forceLow"}
	}`)
	inject, think = ResolveSearchBehavior(EffectiveFallbackSearchSettings(c, &c.Routes[0], c.SearchFallback))
	if inject != "low" || think != "low" {
		t.Errorf("route noLazyApply should expose fallback locals = (%q,%q), want (low,low)", inject, think)
	}

	// Fallback noLazyApply removes only the fallback layer.
	c = mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh"},
		"routes":[{"pattern":"a","url":"http://a","no_search":true}],
		"search_fallback":{"url":"http://s","noLazyApply":true,"claudeSearchThinking":"low","claudeSearchSummary":"forceLow"}
	}`)
	inject, think = ResolveSearchBehavior(EffectiveFallbackSearchSettings(c, &c.Routes[0], c.SearchFallback))
	if inject != "high" || think != "max" {
		t.Errorf("fallback noLazyApply should still let route inherited values win = (%q,%q), want (high,max)", inject, think)
	}

	// nil fallback: the resolver returns the built-in zero object.
	if eff := EffectiveFallbackSearchSettings(c, &c.Routes[0], nil); eff == nil || eff.ClaudeSearchThinking != "" {
		t.Errorf("nil fallback should return an empty view, got %+v", eff)
	}
}

// TestLazyApplyEffectiveGuard locks the guard layers: route local > route lazy > fallback local >
// fallback lazy > false, with noLazyApply removing only its own object's inherited layer. An unmatched
// request (no route and no fallback) never arms the guard.
func TestLazyApplyEffectiveGuard(t *testing.T) {
	cases := []struct {
		name string
		body string
		want bool
	}{
		{"route local false beats all", `{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a","noBullshitOnEmptyStandaloneSearch":false}],
			"search_fallback":{"url":"http://s","noBullshitOnEmptyStandaloneSearch":true}}`, false},
		{"route lazy beats fallback local false", `{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a"}],
			"search_fallback":{"url":"http://s","noBullshitOnEmptyStandaloneSearch":false}}`, true},
		{"route noLazyApply exposes fallback local false", `{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a","noLazyApply":true}],
			"search_fallback":{"url":"http://s","noBullshitOnEmptyStandaloneSearch":false}}`, false},
		{"fallback local true", `{"upstream":"http://u",
			"routes":[{"pattern":"a","url":"http://a"}],
			"search_fallback":{"url":"http://s","noBullshitOnEmptyStandaloneSearch":true}}`, true},
		{"fallback lazy true", `{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a"}],
			"search_fallback":{"url":"http://s"}}`, true},
		{"fallback noLazyApply", `{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a","noLazyApply":true}],
			"search_fallback":{"url":"http://s","noLazyApply":true}}`, false},
		{"route explicit null beats lazy", `{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a","noBullshitOnEmptyStandaloneSearch":null}],
			"search_fallback":{"url":"http://s","noBullshitOnEmptyStandaloneSearch":true}}`, false},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			c := mustParseLazy(t, tc.body)
			rr := &c.Routes[0]
			if got := EffectiveSearchGuard(c, rr, c.SearchFallback); got != tc.want {
				t.Errorf("effectiveSearchGuard = %v, want %v", got, tc.want)
			}
		})
	}

	// Direct route (no fallback object): route local > route lazy > false.
	c := mustParseLazy(t, `{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
		"routes":[{"pattern":"a","url":"http://a"}]}`)
	if !EffectiveSearchGuard(c, &c.Routes[0], nil) {
		t.Error("direct route should inherit guard true")
	}
	if EffectiveSearchGuard(c, nil, nil) {
		t.Error("unmatched request must not arm the guard")
	}

	// Fallback-only scope (no matched route): fallback local > fallback lazy > false.
	c = mustParseLazy(t, `{"upstream":"http://u","lazyApply":{"noBullshitOnEmptyStandaloneSearch":true},
		"search_fallback":{"url":"http://s"}}`)
	if !EffectiveSearchGuard(c, nil, c.SearchFallback) {
		t.Error("fallback-only scope should inherit guard true")
	}
}

// TestLazyApplyPatternArrayAndVars locks the two expansion interactions: a lazy string may use $VAR, and
// every route expanded from a pattern array receives the same lazy defaults and explicit local values.
func TestLazyApplyPatternArrayAndVars(t *testing.T) {
	c := mustParseLazy(t, `{
		"vars":{"TH":"adaptive","ST":"max"},
		"upstream":"http://u",
		"lazyApply":{"thinking":"$TH","claudeSearchThinking":"$ST","text_only":true},
		"routes":[{"pattern":["a*","b*"],"url":"http://x","text_only":false}]
	}`)
	if c.LazyApply.Thinking != "adaptive" || c.LazyApply.ClaudeSearchThinking != "max" {
		t.Errorf("lazyApply var expansion = thinking %q / claudeSearchThinking %q, want adaptive / max", c.LazyApply.Thinking, c.LazyApply.ClaudeSearchThinking)
	}
	if len(c.Routes) != 2 {
		t.Fatalf("pattern array should expand to 2 routes, got %d", len(c.Routes))
	}
	for i := range c.Routes {
		if got := EffectiveRouteThinking(c, &c.Routes[i]); got != "adaptive" {
			t.Errorf("expanded route %d thinking = %q, want adaptive", i, got)
		}
		if _, got := ResolveSearchBehavior(EffectiveDirectSearchSettings(c, &c.Routes[i])); got != "max" {
			t.Errorf("expanded route %d claudeSearchThinking = %q, want max", i, got)
		}
		if EffectiveRouteTextOnly(c, &c.Routes[i]) {
			t.Errorf("expanded route %d should keep its explicit text_only:false", i)
		}
		if !c.Routes[i].Presence.Written("text_only", false) {
			t.Errorf("expanded route %d lost Presence metadata", i)
		}
	}
}

// TestLazyApplyGoLiteralPresenceFallback locks the no-metadata convention used throughout the test suite:
// Go-literal route structs treat non-zero values as written while still inheriting omitted lazy defaults.
func TestLazyApplyGoLiteralPresenceFallback(t *testing.T) {
	c := &Config{
		LazyApply: &LazyApplyConfig{NoSearch: true, ConvertOff2Low: "translate"},
		Routes:    []RouteRule{{Pattern: "a", URL: "http://a"}},
	}
	if !EffectiveRouteNoSearch(c, &c.Routes[0]) {
		t.Error("Go literal route should inherit no_search")
	}
	// A Go literal cannot express explicit false without metadata; it inherits. This is the documented convention.
	if !EffectiveRouteNoSearch(c, &RouteRule{Pattern: "b", URL: "http://b"}) {
		t.Error("Go literal with no metadata should inherit no_search")
	}
	if got := EffectiveConvertOff2Low(c, "", false, false); got != "translate" {
		t.Errorf("Go literal convertOff2Low = %q, want translate", got)
	}
	if got := EffectiveConvertOff2Low(c, "all", true, false); got != "all" {
		t.Errorf("Go literal local convertOff2Low = %q, want all", got)
	}
	if got := EffectiveConvertOff2Low(c, "", false, true); got != "" {
		t.Errorf("Go literal opt-out convertOff2Low = %q, want empty", got)
	}
}

// TestLazyApplyEffectiveFallbackThinking locks search_fallback.thinking: when the fallback serves a
// diverted search request, its own value (explicit > lazyApply > "") describes the target model. The
// hit route's thinking describes the route's own model and must not participate.
func TestLazyApplyEffectiveFallbackThinking(t *testing.T) {
	c := mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"thinking":"adaptive"},
		"routes":[
			{"pattern":"a","url":"http://a","thinking":"budget"},
			{"pattern":"b","url":"http://b"}
		],
		"search_fallback":{"url":"http://s","thinking":"auto"}
	}`)
	if got := EffectiveFallbackThinking(c, c.SearchFallback); got != "auto" {
		t.Errorf("explicit fallback thinking = %q, want auto", got)
	}
	if got := EffectiveRouteThinking(c, &c.Routes[0]); got != "budget" {
		t.Errorf("route thinking = %q, want budget", got)
	}

	inherit := mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"thinking":"budget"},
		"search_fallback":{"url":"http://s"}
	}`)
	if got := EffectiveFallbackThinking(inherit, inherit.SearchFallback); got != "budget" {
		t.Errorf("lazy fallback thinking = %q, want budget", got)
	}

	optOut := mustParseLazy(t, `{
		"upstream":"http://u",
		"lazyApply":{"thinking":"budget"},
		"search_fallback":{"url":"http://s","noLazyApply":true}
	}`)
	if got := EffectiveFallbackThinking(optOut, optOut.SearchFallback); got != "" {
		t.Errorf("noLazyApply fallback thinking = %q, want empty", got)
	}

	if got := EffectiveFallbackThinking(inherit, nil); got != "" {
		t.Errorf("nil fallback thinking = %q, want empty", got)
	}
}
