package config

import (
	"encoding/json"
	"fmt"
	"strings"
	"testing"
)

// lazyPreviewObjects decodes the preview output's top-level object fields into raw key maps.
func lazyPreviewObjects(t *testing.T, out []byte) (map[string]json.RawMessage, []map[string]json.RawMessage) {
	t.Helper()
	var top map[string]json.RawMessage
	if err := json.Unmarshal(out, &top); err != nil {
		t.Fatalf("preview is not JSON: %v\n%s", err, out)
	}
	var routes []map[string]json.RawMessage
	if raw, ok := top["routes"]; ok {
		if err := json.Unmarshal(raw, &routes); err != nil {
			t.Fatalf("preview routes: %v", err)
		}
	}
	return top, routes
}

// object decodes one preview object field; a missing field fails the test.
func lazyPreviewObject(t *testing.T, top map[string]json.RawMessage, key string) map[string]json.RawMessage {
	t.Helper()
	raw, ok := top[key]
	if !ok {
		t.Fatalf("preview is missing %q", key)
	}
	var obj map[string]json.RawMessage
	if err := json.Unmarshal(raw, &obj); err != nil {
		t.Fatalf("preview %s: %v", key, err)
	}
	return obj
}

// behaviorInheritedKeys drops the connection trio from an inheritance list: this test's lazyApply block
// writes no connection defaults, so url/api/model must never appear in its preview.
func behaviorInheritedKeys(list []string) []string {
	out := make([]string, 0, len(list))
	for _, k := range list {
		switch k {
		case "url", "api", "model":
			continue
		}
		out = append(out, k)
	}
	return out
}

// TestMaterializeLazyApply locks the mechanical preview: supported keys are inserted into every
// route-like object that does not already write them, noLazyApply skips an object entirely, explicit
// false / "" / null survive, optional routes are never created, and $VAR references stay unexpanded.
func TestMaterializeLazyApply(t *testing.T) {
	raw := `{
		"vars":{"TH":"max"},
		"upstream":"http://u",
		"lazyApply":{
			"text_only":true,"no_search":true,"thinking":"adaptive","convertOff2Low":"translate",
			"enhance_search":{"summary_thinking":true,"summary_level":"high"},
			"summary_mode":true,"summary_thinking":true,"summary_level":"max",
			"claudeSearchThinking":"$TH","claudeSearchSummary":"forceHigh",
			"noBullshitOnEmptyStandaloneSearch":true,
			"classifier_thinking":"off","classifier_thinking_cc":"low","classifier_thinking_codex":"off","classifier_thinking_grok":"low"
		},
		"routes":[
			{"pattern":"a","url":"http://a"},
			{"pattern":"b","url":"http://b","noLazyApply":true},
			{"pattern":"c","url":"http://c","text_only":false,"no_search":false,"thinking":"","convertOff2Low":"all",
				"enhance_search":null,"claudeSearchThinking":"off","claudeSearchSummary":"noForce",
				"noBullshitOnEmptyStandaloneSearch":false}
		],
		"search_fallback":{"url":"http://s"},
		"fast_route":{"url":"http://f","noLazyApply":true},
		"classifier_route":{"url":"http://c"}
	}`
	out, err := MaterializeLazyApply([]byte(raw))
	if err != nil {
		t.Fatalf("MaterializeLazyApply: %v", err)
	}
	text := string(out)
	if !strings.Contains(text, `"$TH"`) {
		t.Errorf("preview must keep $VAR references unexpanded:\n%s", text)
	}
	if !strings.Contains(text, `"lazyApply"`) {
		t.Errorf("preview must keep the lazyApply object itself:\n%s", text)
	}
	top, routes := lazyPreviewObjects(t, out)
	if len(routes) != 3 {
		t.Fatalf("preview routes = %d, want 3", len(routes))
	}

	// Route a: every supported lazy key is inserted, but connection keys the block never set are not.
	for _, key := range behaviorInheritedKeys(lazyApplyRouteKeys) {
		if _, ok := routes[0][key]; !ok {
			t.Errorf("route a is missing inherited key %q: %v", key, routes[0])
		}
	}
	if got := string(routes[0]["url"]); got != `"http://a"` {
		t.Errorf("route a url = %s, want its own value kept", got)
	}
	for _, key := range []string{"api", "model"} {
		if _, ok := routes[0][key]; ok {
			t.Errorf("route a must not gain connection key %q the lazyApply block did not set", key)
		}
	}
	if string(routes[0]["text_only"]) != "true" || string(routes[0]["claudeSearchThinking"]) != `"$TH"` {
		t.Errorf("route a inherited values wrong: %v", routes[0])
	}
	if _, ok := routes[0]["summary_mode"]; ok {
		t.Error("routes must not receive search_fallback-only summary_mode")
	}

	// Route b: noLazyApply leaves only its own keys.
	if len(routes[1]) != 3 {
		t.Errorf("noLazyApply route should stay untouched, got %v", routes[1])
	}

	// Route c: explicit false / "" / null / local values are all preserved, missing keys are still filled.
	for key, want := range map[string]string{
		"text_only": "false", "no_search": "false", "thinking": `""`, "convertOff2Low": `"all"`,
		"enhance_search": "null", "claudeSearchThinking": `"off"`, "claudeSearchSummary": `"noForce"`,
		"noBullshitOnEmptyStandaloneSearch": "false",
	} {
		if got := string(routes[2][key]); got != want {
			t.Errorf("route c %s = %s, want %s", key, got, want)
		}
	}

	// search_fallback receives its supported fields; fast_route opted out; no multimodal route is created.
	sf := lazyPreviewObject(t, top, "search_fallback")
	for _, key := range behaviorInheritedKeys(lazyApplySearchFallbackKeys) {
		if _, ok := sf[key]; !ok {
			t.Errorf("search_fallback is missing inherited key %q: %v", key, sf)
		}
	}
	fr := lazyPreviewObject(t, top, "fast_route")
	if len(fr) != 2 {
		t.Errorf("fast_route noLazyApply should stay untouched, got %v", fr)
	}
	if _, ok := top["multimodal_fallback"]; ok {
		t.Error("lazyApply must not create a missing optional route")
	}
	cr := lazyPreviewObject(t, top, "classifier_route")
	for _, key := range behaviorInheritedKeys(lazyApplyClassifierKeys) {
		if _, ok := cr[key]; !ok {
			t.Errorf("classifier_route is missing inherited key %q: %v", key, cr)
		}
	}
}

// lazyApplySnapshot stringifies every effective value the runtime can derive from a config. Preview
// materialization must reproduce the same snapshot: the preview is only useful if copying it back is
// behavior-preserving.
func lazyApplySnapshot(c *Config) string {
	var b strings.Builder
	conv := func(local string, written, optOut bool) string {
		return EffectiveConvertOff2Low(c, local, written, optOut)
	}
	for i := range c.Routes {
		rr := &c.Routes[i]
		inject, think := ResolveSearchBehavior(EffectiveDirectSearchSettings(c, rr))
		fmt.Fprintf(&b, "route%d conn=(%q,%q,%q) text=%v no_search=%v thinking=%q conv=%q direct=(%q,%q) guardDirect=%v guardFallback=%v\n",
			i, rr.URL, rr.API, rr.Model,
			EffectiveRouteTextOnly(c, rr), EffectiveRouteNoSearch(c, rr), EffectiveRouteThinking(c, rr),
			conv(rr.ConvertOff2Low, rr.Presence.Written("convertOff2Low", rr.ConvertOff2Low != ""), rr.NoLazyApply),
			inject, think, EffectiveSearchGuard(c, rr, nil), EffectiveSearchGuard(c, rr, c.SearchFallback))
		if c.SearchFallback != nil {
			eff := EffectiveFallbackSearchSettings(c, rr, c.SearchFallback)
			inject, think = ResolveSearchBehavior(eff)
			fmt.Fprintf(&b, "route%d fallback=(%q,%q) conv=%q thinking=%q\n", i, inject, think, eff.ConvertOff2Low, EffectiveFallbackThinking(c, c.SearchFallback))
		}
	}
	if sf := c.SearchFallback; sf != nil {
		eff := EffectiveFallbackSearchSettings(c, nil, sf)
		inject, think := ResolveSearchBehavior(eff)
		fmt.Fprintf(&b, "fallback-only conn=(%q,%q,%q) conv=%q search=(%q,%q) guard=%v thinking=%q\n",
			sf.URL, sf.API, sf.Model,
			conv(sf.ConvertOff2Low, sf.Presence.Written("convertOff2Low", sf.ConvertOff2Low != ""), sf.NoLazyApply),
			inject, think, EffectiveSearchGuard(c, nil, sf), EffectiveFallbackThinking(c, sf))
	}
	cr := ""
	if c.ClassifierRoute != nil {
		cr = fmt.Sprintf(" conn=(%q,%q,%q) conv=%q", c.ClassifierRoute.URL, c.ClassifierRoute.API, c.ClassifierRoute.Model,
			ClassifierConvertOff2Low(c, nil))
	}
	fmt.Fprintf(&b, "classifier cc=%q codex=%q grok=%q%s\n",
		ClassifierThinkingModeFor(c, ClassifierCC), ClassifierThinkingModeFor(c, ClassifierCodex), ClassifierThinkingModeFor(c, ClassifierGrok), cr)
	if fr := c.FastRoute; fr != nil {
		fmt.Fprintf(&b, "fast conn=(%q,%q,%q) conv=%q\n", fr.URL, fr.API, fr.Model,
			conv(fr.ConvertOff2Low, fr.Presence.Written("convertOff2Low", fr.ConvertOff2Low != ""), fr.NoLazyApply))
	}
	if mf := c.MultimodalFallback; mf != nil {
		fmt.Fprintf(&b, "multimodal conn=(%q,%q,%q) conv=%q\n", mf.URL, mf.API, mf.Model,
			conv(mf.ConvertOff2Low, mf.Presence.Written("convertOff2Low", mf.ConvertOff2Low != ""), mf.NoLazyApply))
	}
	return b.String()
}

// TestMaterializeLazyApplyBehaviorEquivalence locks the preview's core promise across representative
// configs: parsing the materialized JSON yields exactly the same effective behavior as the original.
func TestMaterializeLazyApplyBehaviorEquivalence(t *testing.T) {
	bodies := []string{
		`{"upstream":"http://u",
			"lazyApply":{"text_only":true,"no_search":true,"thinking":"adaptive","convertOff2Low":"translate",
				"enhance_search":{"summary_thinking":true,"summary_level":"high"},
				"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh",
				"noBullshitOnEmptyStandaloneSearch":true,
				"classifier_thinking":"off","classifier_thinking_cc":"low","classifier_thinking_codex":"off","classifier_thinking_grok":"low"},
			"routes":[{"pattern":"a","url":"http://a"}],
			"search_fallback":{"url":"http://s"},
			"fast_route":{"url":"http://f"},
			"multimodal_fallback":{"url":"http://m"},
			"classifier_route":{"url":"http://c"}}`,
		`{"upstream":"http://u",
			"lazyApply":{"summary_mode":true,"summary_thinking":true,"summary_level":"max",
				"claudeSearchThinking":"max","claudeSearchSummary":"forceHigh","noBullshitOnEmptyStandaloneSearch":true},
			"routes":[{"pattern":"a","url":"http://a","no_search":true},
				{"pattern":"b","url":"http://b","no_search":true,"noLazyApply":true}],
			"search_fallback":{"url":"http://s","claudeSearchThinking":"low","claudeSearchSummary":"forceLow",
				"noBullshitOnEmptyStandaloneSearch":false}}`,
		`{"upstream":"http://u",
			"lazyApply":{"text_only":true,"no_search":true,"thinking":"adaptive","convertOff2Low":"translate"},
			"routes":[{"pattern":"a","url":"http://a","text_only":false,"no_search":false,"thinking":"","convertOff2Low":""},
				{"pattern":"b","url":"http://b","noLazyApply":true,"text_only":true}],
			"fast_route":{"url":"http://f","convertOff2Low":"all"},
			"multimodal_fallback":{"url":"http://m","noLazyApply":true}}`,
		`{"vars":{"TH":"max","LV":"high"},"upstream":"http://u",
			"lazyApply":{"claudeSearchThinking":"$TH","claudeSearchSummary":"forceHigh","summary_level":"$LV",
				"enhance_search":{"summary_level":"$LV"}},
			"routes":[{"pattern":["a*","b*"],"url":"http://a"}],
			"search_fallback":{"url":"http://s"}}`,
		`{"upstream":"http://u","lazyApply":{"text_only":true,"no_search":true,"classifier_thinking":"off"}}`,
		`{"upstream":"http://u",
			"lazyApply":{"url":"http://d","api":"sk-d","model":"m-d","convertOff2Low":"translate"},
			"routes":[{"pattern":"a"},{"pattern":"b","url":"http://b"},{"pattern":"c","noLazyApply":true,"url":"http://c"}],
			"search_fallback":{},
			"fast_route":{},
			"classifier_route":{"classifier_thinking_cc":"off"}}`,
	}
	for i, body := range bodies {
		before := mustParseLazy(t, body)
		out, err := MaterializeLazyApply([]byte(body))
		if err != nil {
			t.Errorf("config %d: MaterializeLazyApply: %v", i, err)
			continue
		}
		after, _, err := ParseConfig(out)
		if err != nil {
			t.Errorf("config %d: materialized output does not parse: %v\n%s", i, err, out)
			continue
		}
		want, got := lazyApplySnapshot(before), lazyApplySnapshot(after)
		if want != got {
			t.Errorf("config %d: materialized behavior differs\nbefore:\n%s\nafter:\n%s\njson:\n%s", i, want, got, out)
		}
	}
}

// TestMaterializeLazyApplyPreservesLayout locks the preview's edit-like behavior: every existing byte
// keeps its position, inherited keys are appended inside each object, and no map re-serialization is
// allowed to reorder top-level keys or nested route members.
func TestMaterializeLazyApplyPreservesLayout(t *testing.T) {
	raw := "{\n" +
		"  \"listen\": \"127.0.0.1:8080\",\n" +
		"  \"lazyApply\": {\"text_only\": true, \"convertOff2Low\": \"translate\"},\n" +
		"  \"routes\": [\n" +
		"    {\n" +
		"      \"pattern\": \"claude-opus*\",\n" +
		"      \"url\": \"http://x\"\n" +
		"    }\n" +
		"  ],\n" +
		"  \"fast_route\": {}\n" +
		"}\n"
	want := "{\n" +
		"  \"listen\": \"127.0.0.1:8080\",\n" +
		"  \"lazyApply\": {\"text_only\": true, \"convertOff2Low\": \"translate\"},\n" +
		"  \"routes\": [\n" +
		"    {\n" +
		"      \"pattern\": \"claude-opus*\",\n" +
		"      \"url\": \"http://x\",\n" +
		"      \"text_only\":true,\n" +
		"      \"convertOff2Low\":\"translate\"\n" +
		"    }\n" +
		"  ],\n" +
		"  \"fast_route\": {\"convertOff2Low\":\"translate\"}\n" +
		"}\n"
	out, err := MaterializeLazyApply([]byte(raw))
	if err != nil {
		t.Fatalf("MaterializeLazyApply: %v", err)
	}
	if string(out) != want {
		t.Errorf("preview restructured the config\ngot:\n%s\nwant:\n%s", out, want)
	}
}

// TestMaterializeLazyApplyLeavesUnchangedConfigAlone locks the no-op cases: without effective defaults,
// or when every supported object already writes the key, the preview returns the editor text byte-for-byte.
func TestMaterializeLazyApplyLeavesUnchangedConfigAlone(t *testing.T) {
	for _, raw := range []string{
		"{\n  \"upstream\": \"http://u\"\n}\n",
		"{\"upstream\":\"http://u\",\"lazyApply\":null}\n",
		"{\"upstream\":\"http://u\",\"lazyApply\":{}}\n",
		"{\"upstream\":\"http://u\",\"lazyApply\":{\"text_only\":true},\"routes\":[{\"pattern\":\"a\",\"url\":\"http://a\",\"text_only\":false}]}",
	} {
		out, err := MaterializeLazyApply([]byte(raw))
		if err != nil {
			t.Errorf("%s: MaterializeLazyApply: %v", raw, err)
			continue
		}
		if string(out) != raw {
			t.Errorf("unchanged config was rewritten\ngot:  %q\nwant: %q", out, raw)
		}
	}
}

// TestMaterializeLazyApplyCompactObjects locks insertion into single-line objects: keys are appended in
// the lazyApply field order with no reformatting of the surrounding text.
func TestMaterializeLazyApplyCompactObjects(t *testing.T) {
	raw := `{"upstream":"http://u","lazyApply":{"text_only":true,"thinking":"adaptive"},"routes":[{"pattern":"a","url":"http://a"}]}`
	want := `{"upstream":"http://u","lazyApply":{"text_only":true,"thinking":"adaptive"},"routes":[{"pattern":"a","url":"http://a","text_only":true,"thinking":"adaptive"}]}`
	out, err := MaterializeLazyApply([]byte(raw))
	if err != nil {
		t.Fatalf("MaterializeLazyApply: %v", err)
	}
	if string(out) != want {
		t.Errorf("compact insertion\ngot:  %s\nwant: %s", out, want)
	}
}

// TestMaterializeLazyApplyTemplate locks the shipped config template: the preview keeps the document's
// top-level order and existing route formatting, appends inherited keys, and stays behavior-equivalent.
func TestMaterializeLazyApplyTemplate(t *testing.T) {
	out, err := MaterializeLazyApply(ConfigExampleBytes)
	if err != nil {
		t.Fatalf("MaterializeLazyApply(config.example.json): %v", err)
	}
	if string(out) == string(ConfigExampleBytes) {
		t.Fatal("template preview should gain inherited keys")
	}
	last := -1
	for _, key := range []string{`"listen":`, `"upstream":`, `"vars":`, `"lazyApply":`, `"routes":`, `"classifier_route":`, `"search_fallback":`} {
		idx := strings.Index(string(out), key)
		if idx <= last {
			t.Fatalf("top-level order changed or key missing: %s", key)
		}
		last = idx
	}
	if !strings.Contains(string(out), `"pattern": "claude-opus*"`) {
		t.Error("existing route formatting was rewritten")
	}
	after, _, err := ParseConfig(out)
	if err != nil {
		t.Fatalf("materialized template does not parse: %v", err)
	}
	before, _, err := ParseConfig(ConfigExampleBytes)
	if err != nil {
		t.Fatalf("template does not parse: %v", err)
	}
	if want, got := lazyApplySnapshot(before), lazyApplySnapshot(after); want != got {
		t.Errorf("materialized template behavior differs\nbefore:\n%s\nafter:\n%s", want, got)
	}
}

// TestMaterializeLazyApplyConnections locks the connection trio's preview insertion: url/api/model are
// appended to every route-like object that omits them, an empty fast_route {} gains them, a locally
// written "" is preserved, and noLazyApply objects stay untouched.
func TestMaterializeLazyApplyConnections(t *testing.T) {
	raw := `{"upstream":"http://u","lazyApply":{"url":"http://d","api":"sk-d","model":"m-d"},` +
		`"routes":[{"pattern":"a"},{"pattern":"b","url":""},{"pattern":"c","noLazyApply":true}],` +
		`"fast_route":{},"classifier_route":{"url":"http://c"}}`
	out, err := MaterializeLazyApply([]byte(raw))
	if err != nil {
		t.Fatalf("MaterializeLazyApply: %v", err)
	}
	top, routes := lazyPreviewObjects(t, out)
	for _, key := range []string{"url", "api", "model"} {
		if _, ok := routes[0][key]; !ok {
			t.Errorf("route a is missing inherited connection key %q: %v", key, routes[0])
		}
	}
	if got := string(routes[1]["url"]); got != `""` {
		t.Errorf("route b explicit empty url = %s, want preserved", got)
	}
	for _, key := range []string{"api", "model"} {
		if _, ok := routes[1][key]; !ok {
			t.Errorf("route b is missing inherited %q: %v", key, routes[1])
		}
	}
	if len(routes[2]) != 2 {
		t.Errorf("noLazyApply route should stay untouched, got %v", routes[2])
	}
	fr := lazyPreviewObject(t, top, "fast_route")
	for _, key := range []string{"url", "api", "model"} {
		if _, ok := fr[key]; !ok {
			t.Errorf("empty fast_route should gain inherited %q: %v", key, fr)
		}
	}
	cr := lazyPreviewObject(t, top, "classifier_route")
	if got := string(cr["url"]); got != `"http://c"` {
		t.Errorf("classifier local url = %s, want kept", got)
	}
	for _, key := range []string{"api", "model"} {
		if _, ok := cr[key]; !ok {
			t.Errorf("classifier_route is missing inherited %q: %v", key, cr)
		}
	}
}

// TestMaterializeLazyApplyCaseVariants locks preview/load parity for non-canonical keys: encoding/json
// matches field names case-insensitively, so a "NoLazyApply" opt-out and a locally written "URL" are
// honored exactly like their canonical spellings, and a case-variant key inside lazyApply fills the
// canonical slot. Inserting under any other reading would change resolved values on copy-back.
func TestMaterializeLazyApplyCaseVariants(t *testing.T) {
	// Case-variant opt-out: the object must stay untouched.
	raw := `{"upstream":"http://u","lazyApply":{"url":"http://d"},"routes":[{"pattern":"a","NoLazyApply":true}]}`
	out, err := MaterializeLazyApply([]byte(raw))
	if err != nil {
		t.Fatalf("MaterializeLazyApply: %v", err)
	}
	if string(out) != raw {
		t.Errorf("case-variant NoLazyApply must leave the config unchanged\nwant: %s\ngot:  %s", raw, out)
	}

	// Locally written "URL": no canonical "url" may be appended beside it (last-wins decoding would
	// flip the value on copy-back).
	raw = `{"upstream":"http://u","lazyApply":{"url":"http://d","api":"sk-d"},"routes":[{"pattern":"a","URL":"http://own"}]}`
	out, err = MaterializeLazyApply([]byte(raw))
	if err != nil {
		t.Fatalf("MaterializeLazyApply: %v", err)
	}
	_, routes := lazyPreviewObjects(t, out)
	if got := string(routes[0]["url"]); got != "" {
		t.Errorf("preview must not append a second url beside the written URL key: %v", routes[0])
	}
	if got := string(routes[0]["URL"]); got != `"http://own"` {
		t.Errorf("written URL must be preserved, got %s", got)
	}
	if _, ok := routes[0]["api"]; !ok {
		t.Errorf("missing inherited api: %v", routes[0])
	}

	// Case-variant connection key inside lazyApply fills the canonical slot.
	raw = `{"upstream":"http://u","lazyApply":{"URL":"http://d"},"routes":[{"pattern":"a"}]}`
	out, err = MaterializeLazyApply([]byte(raw))
	if err != nil {
		t.Fatalf("MaterializeLazyApply: %v", err)
	}
	_, routes = lazyPreviewObjects(t, out)
	if got := string(routes[0]["url"]); got != `"http://d"` {
		t.Errorf(`case-variant lazyApply "URL" should fill route url, got %s`, got)
	}

	// Case-variant top-level spellings: the loader resolves them (exact first, then folded), so the
	// preview must annotate the same objects instead of returning the config untouched.
	raw = `{"upstream":"http://u","LazyApply":{"url":"http://d"},"Routes":[{"pattern":"a"}]}`
	out, err = MaterializeLazyApply([]byte(raw))
	if err != nil {
		t.Fatalf("MaterializeLazyApply: %v", err)
	}
	var variantTop map[string]json.RawMessage
	if err := json.Unmarshal(out, &variantTop); err != nil {
		t.Fatalf("preview is not JSON: %v", err)
	}
	var variantRoutes []map[string]json.RawMessage
	if err := json.Unmarshal(variantTop["Routes"], &variantRoutes); err != nil {
		t.Fatalf("preview Routes: %v", err)
	}
	if got := string(variantRoutes[0]["url"]); got != `"http://d"` {
		t.Errorf("case-variant top-level LazyApply/Routes should be annotated, got route url %s", got)
	}

	// An exact canonical spelling outranks a case variant, wherever the variant sits in the document.
	raw = `{"upstream":"http://u","lazyApply":{"url":"http://exact"},"LazyApply":{"url":"http://variant"},"routes":[{"pattern":"a"}]}`
	out, err = MaterializeLazyApply([]byte(raw))
	if err != nil {
		t.Fatalf("MaterializeLazyApply: %v", err)
	}
	_, routes = lazyPreviewObjects(t, out)
	if got := string(routes[0]["url"]); got != `"http://exact"` {
		t.Errorf("exact lazyApply spelling should win over a case variant, got route url %s", got)
	}
	before, _, err := ParseConfig([]byte(raw))
	if err != nil {
		t.Fatalf("ParseConfig(original): %v", err)
	}
	after, _, err := ParseConfig(out)
	if err != nil {
		t.Fatalf("ParseConfig(preview): %v", err)
	}
	if want, got := lazyApplySnapshot(before), lazyApplySnapshot(after); want != got {
		t.Errorf("case-variant preview changes behavior\nbefore:\n%s\nafter:\n%s", want, got)
	}

	// Duplicate top-level lazyApply: encoding/json keeps the last block, so the preview inserts the last
	// block's value and reparsing the preview must resolve identically to the original config.
	raw = `{"upstream":"http://u","lazyApply":{"url":"http://first"},"lazyApply":{"url":"http://last"},"routes":[{"pattern":"a"}]}`
	out, err = MaterializeLazyApply([]byte(raw))
	if err != nil {
		t.Fatalf("MaterializeLazyApply: %v", err)
	}
	_, routes = lazyPreviewObjects(t, out)
	if got := string(routes[0]["url"]); got != `"http://last"` {
		t.Errorf("duplicate lazyApply should follow last-wins, got route url %s", got)
	}
	before, _, err = ParseConfig([]byte(raw))
	if err != nil {
		t.Fatalf("ParseConfig(original): %v", err)
	}
	after, _, err = ParseConfig(out)
	if err != nil {
		t.Fatalf("ParseConfig(preview): %v", err)
	}
	if want, got := lazyApplySnapshot(before), lazyApplySnapshot(after); want != got {
		t.Errorf("preview changes behavior\nbefore:\n%s\nafter:\n%s", want, got)
	}
}

// TestMaterializeLazyApplyOnlySupportedFields locks the field matrix behind "never add a key the object
// does not already accept": search_fallback is a route, so it inherits thinking like routes[]; fast_route /
// multimodal_fallback only inherit convertOff2Low and the connection trio, and classifier_route only its
// own thinking tiers, its own convertOff2Low, and the connection trio.
func TestMaterializeLazyApplyOnlySupportedFields(t *testing.T) {
	raw := `{
  "upstream": "http://u",
  "lazyApply": {
    "thinking": "adaptive",
    "convertOff2Low": "all",
    "claudeSearchThinking": "max",
    "noBullshitOnEmptyStandaloneSearch": true
  },
  "routes": [{"pattern": "*", "url": "http://r"}],
  "search_fallback": {"url": "http://s"},
  "fast_route": {"url": "http://f"},
  "multimodal_fallback": {"url": "http://m"},
  "classifier_route": {"url": "http://c"}
}`
	out, err := MaterializeLazyApply([]byte(raw))
	if err != nil {
		t.Fatalf("MaterializeLazyApply: %v", err)
	}
	top, routes := lazyPreviewObjects(t, out)
	route := routes[0]
	for _, key := range []string{"thinking", "convertOff2Low", "claudeSearchThinking", "noBullshitOnEmptyStandaloneSearch"} {
		if _, ok := route[key]; !ok {
			t.Errorf("routes[] is missing inherited key %q: %v", key, route)
		}
	}
	sf := lazyPreviewObject(t, top, "search_fallback")
	if got := string(sf["thinking"]); got != `"adaptive"` {
		t.Errorf("search_fallback thinking = %s, want adaptive: %v", got, sf)
	}
	for _, key := range []string{"thinking", "convertOff2Low", "claudeSearchThinking", "noBullshitOnEmptyStandaloneSearch"} {
		if _, ok := sf[key]; !ok {
			t.Errorf("search_fallback is missing inherited key %q: %v", key, sf)
		}
	}
	for _, name := range []string{"fast_route", "multimodal_fallback"} {
		obj := lazyPreviewObject(t, top, name)
		if _, ok := obj["thinking"]; ok {
			t.Errorf("%s must not receive routes-only thinking: %v", name, obj)
		}
		if _, ok := obj["convertOff2Low"]; !ok {
			t.Errorf("%s is missing inherited convertOff2Low: %v", name, obj)
		}
	}
	cr := lazyPreviewObject(t, top, "classifier_route")
	for _, key := range []string{"thinking", "claudeSearchThinking", "noBullshitOnEmptyStandaloneSearch"} {
		if _, ok := cr[key]; ok {
			t.Errorf("classifier_route must not receive unsupported key %q: %v", key, cr)
		}
	}
	// convertOff2Low is a classifier_route field (the lane's own quiet-upgrade switch), so it inherits like the
	// connection trio does.
	if got := string(cr["convertOff2Low"]); got != `"all"` {
		t.Errorf("classifier_route convertOff2Low = %s, want inherited \"all\": %v", got, cr)
	}
}
