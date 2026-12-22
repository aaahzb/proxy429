package config

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func pgWrite(t *testing.T, name string, rows []map[string]any) {
	t.Helper()
	outDir := os.Getenv("PORT_GOLDEN_OUT")
	if outDir == "" {
		t.Fatal("PORT_GOLDEN_OUT required")
	}
	f, err := os.Create(filepath.Join(outDir, name+".jsonl"))
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	enc := json.NewEncoder(f)
	for _, r := range rows {
		if err := enc.Encode(r); err != nil {
			t.Fatal(err)
		}
	}
}

func pgTry(f func() any) (res any) {
	defer func() {
		if r := recover(); r != nil {
			res = map[string]any{"__panic__": true}
		}
	}()
	return f()
}

func b64s(s string) string { return base64.StdEncoding.EncodeToString([]byte(s)) }
func b64b(b []byte) string { return base64.StdEncoding.EncodeToString(b) }

func toRawJSON(v any) json.RawMessage {
	if v == nil {
		return json.RawMessage("null")
	}
	b, err := json.Marshal(v)
	if err != nil {
		return json.RawMessage(`{"__marshal_err__":"` + err.Error() + `"}`)
	}
	return json.RawMessage(b)
}

func strList(in []string) []string {
	if in == nil {
		return []string{}
	}
	return in
}

func TestPortGoldenConfig(t *testing.T) {
	if os.Getenv("PORT_GOLDEN_OUT") == "" {
		t.Skip("PORT_GOLDEN_OUT not set")
	}
	corpusRaw, err := os.ReadFile(os.Getenv("PORT_GOLDEN_CORPUS"))
	if err != nil {
		t.Fatal(err)
	}
	var corpus struct {
		JSONDocs    []string `json:"json_docs"`
		TextSamples []string `json:"text_samples"`
	}
	if err := json.Unmarshal(corpusRaw, &corpus); err != nil {
		t.Fatal(err)
	}

	// 1. MatchModel / IsReservedRoutePattern
	patterns := []string{
		"*", "", "claude-*", "claude-opus-*", "claude-*-4-5", "*-4-5", "gpt-*", "gpt-5*", "gpt-5.?*",
		"claude-opus-4-5", "fast_route", "classifier", "classifier_route", "search", "search_fallback",
		"a*b*c", "a**b", "*a*", "**", "模型*", "M*", "claude-sonnet-*",
	}
	for _, s := range corpus.TextSamples {
		if len(s) <= 50 && !strings.ContainsAny(s, "\n{}[]:\"\\") && (strings.Contains(s, "*") || strings.HasPrefix(s, "claude") || strings.HasPrefix(s, "gpt")) {
			patterns = append(patterns, s)
			if len(patterns) > 90 {
				break
			}
		}
	}
	seenP := map[string]bool{}
	var uniqP []string
	for _, p := range patterns {
		if !seenP[p] {
			seenP[p] = true
			uniqP = append(uniqP, p)
		}
	}

	names := []string{
		"", "claude-opus-4-5", "claude-opus-4-5-20251101", "claude-sonnet-4-5", "claude-3-5-haiku",
		"gpt-5", "gpt-5.1", "gpt-5.2-codex", "gpt-4o", "o3", "kimi-k2", "glm-4.7", "deepseek-v3.2",
		"fast_route", "classifier", "CLAUDE-OPUS-4-5", "Claude-Opus-4-5", "模型A", "aXXbYYc", "abc", "a1b2c",
	}
	for _, s := range uniqP {
		if len(s) <= 50 && !strings.Contains(s, "\n") {
			names = append(names, s, strings.ToUpper(s))
		}
	}
	seenN := map[string]bool{}
	var uniqN []string
	for _, n := range names {
		if !seenN[n] {
			seenN[n] = true
			uniqN = append(uniqN, n)
		}
	}

	var mmRows []map[string]any
	for _, p := range uniqP {
		reserved := pgTry(func() any { return IsReservedRoutePattern(p) })
		for _, n := range uniqN {
			p, n := p, n
			m := pgTry(func() any { return MatchModel(p, n) })
			mmRows = append(mmRows, map[string]any{"pattern": p, "name": n, "match": m, "reserved": reserved})
		}
	}
	pgWrite(t, "config__match_model", mmRows)

	// 2. ParseConfig + LoadConfig + SalvageConfig on all object docs
	var parseRows []map[string]any
	for i, doc := range corpus.JSONDocs {
		if !strings.HasPrefix(strings.TrimSpace(doc), "{") {
			continue
		}
		i, doc := i, doc
		res := pgTry(func() any {
			c, warns, err := ParseConfig([]byte(doc))
			errStr := ""
			if err != nil {
				errStr = err.Error()
			}
			var cJSON any
			if c != nil {
				cJSON = c
			}
			// LoadConfig via temp file
			tmpDir, _ := os.MkdirTemp("", "pg-cfg-*")
			defer os.RemoveAll(tmpDir)
			p := filepath.Join(tmpDir, "config.json")
			_ = os.WriteFile(p, []byte(doc), 0644)
			lc, lwarns, lerr := LoadConfig(p)
			lerrStr := ""
			if lerr != nil {
				lerrStr = lerr.Error()
			}
			_ = lc
			salv := SalvageConfig([]byte(doc))
			return map[string]any{
				"c": cJSON, "warns": strList(warns), "err": errStr,
				"load_c": lc, "load_warns": strList(lwarns), "load_err": lerrStr,
				"salvage": salv,
			}
		})
		parseRows = append(parseRows, map[string]any{"idx": i, "in_b64": b64s(doc), "want": res})
	}
	pgWrite(t, "config__parse_load_salvage", parseRows)

	// 3. MaterializeLazyApply byte-exact
	var lazyRows []map[string]any
	for _, doc := range corpus.JSONDocs {
		if !strings.HasPrefix(strings.TrimSpace(doc), "{") {
			continue
		}
		doc := doc
		res := pgTry(func() any {
			out, err := MaterializeLazyApply([]byte(doc))
			errStr := ""
			if err != nil {
				errStr = err.Error()
			}
			var semantic any
			if len(out) > 0 {
				_ = json.Unmarshal(out, &semantic)
			}
			return map[string]any{"out_b64": b64b(out), "err": errStr, "semantic": semantic}
		})
		lazyRows = append(lazyRows, map[string]any{"in_b64": b64s(doc), "want": res})
	}
	pgWrite(t, "config__materialize_lazy", lazyRows)

	// 4. Effective resolution matrix
	baseCfgs := []string{
		`{"upstream":"https://def","lazyApply":{"url":"https://lazy","api":"lk","model":"lm","text_only":true,"no_search":true,"thinking":"adaptive","convertOff2Low":"translate","summary_mode":true,"summary_level":"mid","classifier_thinking":"low","enhance_search":{"summary_thinking":true,"summary_level":"high"}},"routes":[{"pattern":"*"},{"pattern":"claude*","url":"https://u1","noLazyApply":true,"convertOff2Low":"off"},{"pattern":"gpt*","url":"","text_only":false,"no_search":false,"effort":"high","enhance_search":{"summary_level":"low"}}],"classifier_route":{},"fast_route":{"convertOff2Low":"all"},"multimodal_fallback":{},"search_fallback":{}}`,
		`{"upstream":"https://def","routes":[{"pattern":"*","url":"https://u"}],"classifier_route":{"url":"https://c","classifier_thinking":"off","classifier_thinking_cc":"inherit","classifier_thinking_codex":"low","classifier_thinking_grok":"custom"},"search_fallback":{"url":"https://s","claudeSearchThinking":"mid","claudeSearchSummary":"forceHigh","noBullshitOnEmptyStandaloneSearch":true}}`,
		`{"upstream":"https://def","classifier_route":{"url":"https://c","classifier_thinking":"low"},"search_fallback":{"url":"https://s","summary_mode":true,"summary_thinking":true,"summary_level":"max"},"allowNoThinkBlock4Anthropic":false}`,
		`{"upstream":"https://def","search_fallback":{"url":"https://s","summary_mode":true,"claudeSearchSummary":"noForce","noBullshitOnEmptyStandaloneSearch":false},"routes":[{"pattern":"*","no_search":true,"claudeSearchSummary":"forceLow","claudeSearchThinking":"high","noBullshitOnEmptyStandaloneSearch":true,"enhance_search":{"summary_thinking":true}}]}`,
		`{"allowNoThinkBlock4Anthropic":true,"convertOff2Low":"all","routes":[{"pattern":"*","convertOff2Low":"translate"},{"pattern":"k*","convertOff2Low":"off"}]}`,
		`{}`,
		`{"routes":[]}`,
		`{"search_fallback":{"url":"https://s","claudeSearchThinking":"low","claudeSearchSummary":"forceMid"},"routes":[{"pattern":"*","claudeSearchSummary":"noForce","no_search":true,"enhance_search":{"summary_level":"high"}}]}`,
	}
	testModels := []string{"claude-opus-4-5", "gpt-5", "kimi-k2", "model-x", "fast_route", "", "classifier"}

	var effRows []map[string]any
	for ci, raw := range baseCfgs {
		c, _, err := ParseConfig([]byte(raw))
		if err != nil || c == nil {
			continue
		}
		ci, raw := ci, raw
		res := pgTry(func() any {
			clsModes := map[string]string{
				"cc":    ClassifierThinkingModeFor(c, ClassifierCC),
				"codex": ClassifierThinkingModeFor(c, ClassifierCodex),
				"grok":  ClassifierThinkingModeFor(c, ClassifierGrok),
			}
			var matchedList []*RouteRule
			matchedList = append(matchedList, nil)
			for i := range c.Routes {
				matchedList = append(matchedList, &c.Routes[i])
			}
			clsOff2Low := make([]string, len(matchedList))
			for i, m := range matchedList {
				clsOff2Low[i] = ClassifierConvertOff2Low(c, m)
			}
			sfInj, sfThink := ResolveSearchBehavior(c.SearchFallback)
			sfInjNil, sfThinkNil := ResolveSearchBehavior(nil)

			type effEntry struct {
				RRTextOnly     bool   `json:"rr_text_only"`
				RRNoSearch     bool   `json:"rr_no_search"`
				RRThinking     string `json:"rr_thinking"`
				EffDirect      *SearchRoute `json:"eff_direct"`
				EffFallback    *SearchRoute `json:"eff_fallback"`
				SearchGuard    bool   `json:"search_guard"`
				FallbackThink  string `json:"fallback_think"`
			}
			var perRR []map[string]any
			rrs := append([]*RouteRule{nil}, matchedList[1:]...)
			for _, rr := range rrs {
				for _, sf := range []*SearchRoute{nil, c.SearchFallback} {
					perRR = append(perRR, map[string]any{
						"rr_ptr": rr != nil, "sf_nil": sf == nil,
						"text_only": EffectiveRouteTextOnly(c, rr),
						"no_search": EffectiveRouteNoSearch(c, rr),
						"thinking":  EffectiveRouteThinking(c, rr),
						"direct_search":   EffectiveDirectSearchSettings(c, rr),
						"fallback_search": EffectiveFallbackSearchSettings(c, rr, sf),
						"guard":     EffectiveSearchGuard(c, rr, sf),
						"fb_think":  EffectiveFallbackThinking(c, sf),
					})
				}
			}
			_ = effEntry{}
			var c2lRows []map[string]any
			for _, local := range []string{"", "translate", "all", "off", "weird"} {
				for _, lw := range []bool{false, true} {
					for _, opt := range []bool{false, true} {
						c2lRows = append(c2lRows, map[string]any{
							"local": local, "lw": lw, "opt": opt,
							"v": EffectiveConvertOff2Low(c, local, lw, opt),
						})
					}
				}
			}
			var matchRows []map[string]any
			for _, m := range testModels {
				matchRows = append(matchRows, map[string]any{"model": m, "route": MatchRouteRule(c, m)})
			}
			return map[string]any{
				"allow_no_think": AllowNoThinkBlock4Anthropic(c),
				"cls_modes": clsModes, "cls_off2low": clsOff2Low,
				"lazy_opt_false": LazyApplyFor(c, false), "lazy_opt_true": LazyApplyFor(c, true),
				"search_resolve":      []string{sfInj, sfThink},
				"search_resolve_nil":  []string{sfInjNil, sfThinkNil},
				"per_rr": perRR, "c2l": c2lRows,
				"match_routes": matchRows,
				"has_catch_all": HasCatchAllRoute(c.Routes),
			}
		})
		effRows = append(effRows, map[string]any{"cfg_idx": ci, "in_b64": b64s(raw), "want": res})
	}
	pgWrite(t, "config__effective", effRows)

	// 5. Key notices & var refs direct
	keyCandidates := []string{
		"ui_lang", "classifier_thinking_disabled", "classifier_max_tokens", "translateNone2Low",
		"convertNone2Low", "unknown_key", "listen", "routes", "search_guard", "none2low",
	}
	var noticeRows []map[string]any
	for _, k := range keyCandidates {
		k := k
		noticeRows = append(noticeRows, map[string]any{
			"key": k,
			"removed_en": pgTry(func() any { return RemovedKeyWarningEN(k) }),
			"notice_en": pgTry(func() any { return ConfigKeyNoticeEN(k) }),
		})
	}
	// renameLegacyConfigKeys direct via load
	legacyDocs := []string{
		`{"ui_lang":"zh","translateNone2Low":true,"upstream":"https://u"}`,
		`{"ui_lang":"en","ui_lang":"zh"}`,
	}
	for _, d := range legacyDocs {
		d := d
		var top map[string]json.RawMessage
		_ = json.Unmarshal([]byte(d), &top)
		out := pgTry(func() any {
			b, w := renameLegacyConfigKeys(mustMarshal(top))
			return map[string]any{"out_b64": b64b(bytes.TrimSpace(b)), "warns": strList(w)}
		})
		noticeRows = append(noticeRows, map[string]any{"legacy_doc": d, "rename": out})
	}
	pgWrite(t, "config__key_notices", noticeRows)
}

func mustMarshal(v any) []byte {
	b, err := json.Marshal(v)
	if err != nil {
		panic(err)
	}
	return b
}
