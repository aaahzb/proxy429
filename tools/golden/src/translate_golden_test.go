package translate

import (
	"encoding/base64"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"testing"
	"time"
)

func tWrite(t *testing.T, name string, rows []map[string]any) {
	t.Helper()
	outDir := os.Getenv("PORT_GOLDEN_OUT")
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

func tTry(f func() any) (res any) {
	defer func() {
		if r := recover(); r != nil {
			res = map[string]any{"__panic__": true}
		}
	}()
	return f()
}

func tB64(s string) string { return base64.StdEncoding.EncodeToString([]byte(s)) }
func tB64b(b []byte) string { return base64.StdEncoding.EncodeToString(b) }

func tClone(m map[string]interface{}) map[string]interface{} {
	b, _ := json.Marshal(m)
	var c map[string]interface{}
	_ = json.Unmarshal(b, &c)
	return c
}

func tStrList(s []string) []string {
	if s == nil {
		return []string{}
	}
	return s
}

func tReg(reg *toolRegistry) map[string]any {
	if reg == nil {
		return nil
	}
	specs := map[string]any{}
	for k, v := range reg.specs {
		specs[k] = map[string]any{"kind": int(v.kind), "name": v.name, "namespace": v.namespace}
	}
	tools := reg.tools
	if tools == nil {
		tools = []interface{}{}
	}
	nsIdx := reg.nsIndex
	if nsIdx == nil {
		nsIdx = map[string]string{}
	}
	return map[string]any{"specs": specs, "ns_index": nsIdx, "tools": tools}
}

func tDSMLEvents(evs []dsmlEvent) []map[string]any {
	out := make([]map[string]any, 0, len(evs))
	for _, e := range evs {
		out = append(out, map[string]any{
			"kind": int(e.kind), "text": e.text, "call_name": e.call.Name, "call_args": e.call.Args,
		})
	}
	return out
}

func TestPortGoldenTranslate(t *testing.T) {
	if os.Getenv("PORT_GOLDEN_OUT") == "" {
		t.Skip("PORT_GOLDEN_OUT not set")
	}
	corpusRaw, err := os.ReadFile(os.Getenv("PORT_GOLDEN_CORPUS"))
	if err != nil {
		t.Fatal(err)
	}
	var corpus struct {
		JSONDocs    []string `json:"json_docs"`
		SSESamples  []string `json:"sse_samples"`
		TextSamples []string `json:"text_samples"`
	}
	if err := json.Unmarshal(corpusRaw, &corpus); err != nil {
		t.Fatal(err)
	}

	// 1. Tool registry from Responses tools
	var trRows []map[string]any
	for _, doc := range corpus.JSONDocs {
		var m map[string]interface{}
		if err := json.Unmarshal([]byte(doc), &m); err != nil || m == nil {
			continue
		}
		if m["tools"] == nil && m["input"] == nil {
			continue
		}
		doc := doc
		res := tTry(func() any {
			var body map[string]interface{}
			_ = json.Unmarshal([]byte(doc), &body)
			tools := responsesTools(body)
			reg := buildToolRegistry(tools)
			return map[string]any{
				"collected_tools": tools,
				"reg":             tReg(reg),
				"has_web_search":  responsesHasWebSearch(body),
			}
		})
		trRows = append(trRows, map[string]any{"in_b64": tB64(doc), "want": res})
	}
	tWrite(t, "translate__tool_registry", trRows)

	// 2. Responses -> Anthropic request conversion matrix
	type combo struct {
		thinkStyle  string
		none2Low    bool
		allowNo     bool
		keepMidDev  bool
	}
	combos := []combo{
		{"", false, true, false},
		{"", false, true, true},
		{"", true, true, false},
		{"", true, false, false},
		{"adaptive", false, true, false},
		{"adaptive", true, true, true},
		{"budget", false, true, false},
		{"budget", true, false, true},
	}
	var r2aRows []map[string]any
	for _, doc := range corpus.JSONDocs {
		trim := strings.TrimSpace(doc)
		if !strings.HasPrefix(trim, "{") {
			continue
		}
		var m map[string]interface{}
		if err := json.Unmarshal([]byte(doc), &m); err != nil || m == nil {
			continue
		}
		// Feed Responses conversion only on docs that have Responses-like keys or all docs (function handles missing keys gracefully).
		for ci, cb := range combos {
			doc, ci, cb := doc, ci, cb
			res := tTry(func() any {
				var body map[string]interface{}
				_ = json.Unmarshal([]byte(doc), &body)
				out, reg, n2l, err := responsesToAnthropicTriple(body, nil, nil, cb.thinkStyle, cb.none2Low, cb.allowNo, cb.keepMidDev)
				errStr := ""
				if err != nil {
					errStr = err.Error()
				}
				return map[string]any{
					"out": out, "reg": tReg(reg), "n2l": n2l, "err": errStr,
				}
			})
			r2aRows = append(r2aRows, map[string]any{
				"in_b64": tB64(doc), "combo": ci, "want": res,
			})
		}
	}
	tWrite(t, "translate__responses_to_anthropic", r2aRows)

	// 3. Anthropic -> Responses object
	var a2rRows []map[string]any
	anthMsgs := []string{
		`{"id":"msg_01","type":"message","role":"assistant","model":"claude-opus-4-5","content":[{"type":"text","text":"Hello world"}],"stop_reason":"end_turn","usage":{"input_tokens":10,"output_tokens":5}}`,
		`{"id":"msg_02","type":"message","role":"assistant","content":[{"type":"thinking","thinking":"Let me think","signature":"sig123"},{"type":"text","text":"Answer"}],"stop_reason":"end_turn","usage":{"input_tokens":10,"output_tokens":20}}`,
		`{"id":"msg_03","content":[{"type":"tool_use","id":"toolu_1","name":"get_weather","input":{"city":"BJ"}}],"stop_reason":"tool_use","usage":{"input_tokens":30,"output_tokens":12}}`,
		`{"id":"msg_04","content":[{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search","input":{"query":"rust news"}},{"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[{"type":"web_search_result","url":"https://example.com/a","title":"A","page_age":""}]},{"type":"text","text":"Found info"}],"stop_reason":"end_turn","usage":{"input_tokens":50,"output_tokens":20}}`,
		`{"id":"resp_custom","content":[{"type":"redacted_thinking","data":"xyz"},{"type":"text","text":"ok"}],"stop_reason":"max_tokens","usage":{"input_tokens":1,"output_tokens":2,"cache_creation_input_tokens":4,"cache_read_input_tokens":8}}`,
	}
	for _, d := range corpus.JSONDocs {
		trim := strings.TrimSpace(d)
		if strings.HasPrefix(trim, "{") && strings.Contains(trim, `"content"`) && strings.Contains(trim, `"role"`) && strings.Contains(trim, `"assistant"`) {
			anthMsgs = append(anthMsgs, d)
		}
	}
	for _, msgStr := range anthMsgs {
		for _, model := range []string{"gpt-5", "claude-opus-4-5"} {
			for _, stripT := range []bool{false, true} {
				msgStr, model, stripT := msgStr, model, stripT
				res := tTry(func() any {
					var msg map[string]interface{}
					_ = json.Unmarshal([]byte(msgStr), &msg)
					reg := buildToolRegistry(nil)
					out := anthropicToResponsesObject(msg, model, reg, nil, stripT)
					return out
				})
				a2rRows = append(a2rRows, map[string]any{"msg_b64": tB64(msgStr), "model": model, "strip_thinking": stripT, "want": res})
			}
		}
	}
	tWrite(t, "translate__anthropic_to_responses_object", a2rRows)

	// 4. MaybeUpgradeOffToLow + ThinkingStripper
	var offRows []map[string]any
	effModels := []string{"", "kimi-k2-thinking", "kimi-k2.8", "glm-4.7", "glm-5", "deepseek-v3.2", "claude-opus-4-5", "qwen3-max"}
	for _, doc := range corpus.JSONDocs {
		if !strings.Contains(doc, "thinking") && !strings.Contains(doc, "reasoning_effort") && !strings.Contains(doc, "max_tokens") {
			continue
		}
		for _, em := range effModels {
			for _, ts := range []string{"", "adaptive", "budget"} {
				doc, em, ts := doc, em, ts
				res := tTry(func() any {
					out, up, ab := MaybeUpgradeOffToLow([]byte(doc), em, ts)
					return map[string]any{"out_b64": tB64b(out), "upgraded": up, "abandoned": ab}
				})
				offRows = append(offRows, map[string]any{"in_b64": tB64(doc), "eff_model": em, "think_style": ts, "want": res})
			}
		}
	}
	tWrite(t, "translate__off_to_low", offRows)

	sseStream := "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"model\":\"claude-opus-4-5\"}}\n\n" +
		"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n" +
		"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"abc\"}}\n\n" +
		"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"s1\"}}\n\n" +
		"event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n" +
		"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n" +
		"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\n" +
		"event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n" +
		"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n" +
		"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
	sseCRLF := strings.ReplaceAll(sseStream, "\n", "\r\n")
	sseToolIdx2 := strings.ReplaceAll(strings.ReplaceAll(sseStream, `"index":1`, `"index":2`), `"index":0`, `"index":1`)
	sseNoThinking := "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n"

	var stripRows []map[string]any
	for _, sc := range []struct {
		name, ct, body string
	}{
		{"basic_sse", "text/event-stream", sseStream},
		{"crlf_sse", "text/event-stream", sseCRLF},
		{"no_thinking", "text/event-stream", sseNoThinking},
		{"non_sse_json", "application/json", `{"content":[{"type":"thinking","thinking":"x"},{"type":"text","text":"y"}]}`},
		{"sse_plain_bytes", "text/event-stream; charset=utf-8", "event: message\ndata: {\"foo\":\"bar\"}\n\n"},
		{"sse_shifted_idx", "text/event-stream", sseToolIdx2},
	} {
		_ = sc.name
		for _, chunkSize := range []int{1, 3, 17, 64, 100000} {
			sc, chunkSize := sc, chunkSize
			res := tTry(func() any {
				s := NewThinkingStripper(sc.ct)
				b := []byte(sc.body)
				var all []byte
				var emitted []string
				for i := 0; i < len(b); i += chunkSize {
					end := i + chunkSize
					if end > len(b) {
						end = len(b)
					}
					out := s.Feed(b[i:end])
					emitted = append(emitted, tB64b(out))
					all = append(all, out...)
				}
				fl := s.Flush()
				all = append(all, fl...)
				return map[string]any{"emitted_b64": emitted, "flush_b64": tB64b(fl), "all_out_b64": tB64b(all)}
			})
			stripRows = append(stripRows, map[string]any{"body_b64": tB64(sc.body), "ct": sc.ct, "chunk_size": chunkSize, "want": res})
		}
	}
	// Also run corpus SSE samples joined
	for i, sample := range corpus.SSESamples {
		if len(sample) < 10 {
			continue
		}
		sample := sample
		_ = i
		res := tTry(func() any {
			s := NewThinkingStripper("text/event-stream")
			b := []byte(sample + "\n\n")
			var all []byte
			for j := 0; j < len(b); j += 5 {
				end := j + 5
				if end > len(b) {
					end = len(b)
				}
				all = append(all, s.Feed(b[j:end])...)
			}
			all = append(all, s.Flush()...)
			return map[string]any{"all_out_b64": tB64b(all)}
		})
		stripRows = append(stripRows, map[string]any{"corpus_sample": sample, "ct": "text/event-stream", "chunk_size": 5, "want": res})
	}
	tWrite(t, "translate__thinking_stripper", stripRows)

	// 5. DSML: splitDSMLText and chunked scanner
	dsmlTexts := []string{}
	for _, s := range corpus.TextSamples {
		low := strings.ToLower(s)
		if strings.Contains(s, "<") || strings.Contains(low, "dsml") || strings.Contains(low, "invoke") || strings.Contains(s, "｜") {
			if len(s) <= 3000 {
				dsmlTexts = append(dsmlTexts, s)
			}
		}
	}
	dsmlTexts = append(dsmlTexts,
		"plain text only",
		"<｜DSML｜tool_calls><｜DSML｜invoke name=\"f\"><｜DSML｜parameter name=\"a\" string=\"true\">hello</｜DSML｜parameter><｜DSML｜parameter name=\"b\" string=\"false\">123</｜DSML｜parameter></｜DSML｜invoke></｜DSML｜tool_calls>",
		"<|DSML|tool_calls><|DSML|invoke name=\"f\"><|DSML|parameter name=\"obj\">{\"k\":true}</|DSML|parameter></|DSML|invoke></|DSML|tool_calls>",
		"before ＜｜DSML｜calls＞＜｜DSML｜invoke name='q'＞＜｜DSML｜parameter name='x' string='true'＞'raw'＜/｜DSML｜parameter＞＜/｜DSML｜invoke＞＜/｜DSML｜calls＞ after",
		"unclosed <｜DSML｜tool_calls><｜DSML｜invoke name=\"broken\">partial",
		"almost marker < | DSML | tool <｜D end",
	)
	var dsmlRows []map[string]any
	for i, text := range dsmlTexts {
		if i >= 500 {
			break
		}
		text := text
		res := tTry(func() any {
			split := tDSMLEvents(splitDSMLText(text))
			chunkedRes := map[string]int{"1": 0}
			_ = chunkedRes
			outByStep := map[string][]map[string]any{}
			for _, step := range []int{1, 4, 32} {
				sc := newDSMLScanner()
				var all []dsmlEvent
				runes := []rune(text)
				for j := 0; j < len(runes); j += step {
					end := j + step
					if end > len(runes) {
						end = len(runes)
					}
					all = append(all, sc.feed(string(runes[j:end]))...)
				}
				all = append(all, sc.flush()...)
				outByStep[fmt.Sprint(step)] = tDSMLEvents(all)
			}
			return map[string]any{"split": split, "stream": outByStep}
		})
		dsmlRows = append(dsmlRows, map[string]any{"in_b64": tB64(text), "want": res})
	}
	tWrite(t, "translate__dsml", dsmlRows)

	// 6. Search envelopes + StripSearchBlocksInBody
	triples := []*SearchTriple{
		NewSearchTriple("https://api.kimi.com/coding/v1", "kimi-k2", "sk-key-alpha"),
		NewSearchTriple("https://ark.cn-beijing.volces.com/api/v3", "glm-4.7", "ark-key-2"),
	}
	type blkPair struct {
		name string
		use  map[string]interface{}
		res  map[string]interface{}
	}
	pairs := []blkPair{
		{"basic", map[string]interface{}{"type": "server_tool_use", "id": "tool_123", "name": "web_search", "input": map[string]interface{}{"query": "rust"}}, map[string]interface{}{"type": "web_search_tool_result", "tool_use_id": "srvtoolu_999", "content": []interface{}{map[string]interface{}{"type": "web_search_result", "url": "https://a.example", "title": "A"}}}},
		{"empty_query", map[string]interface{}{"type": "server_tool_use", "id": "t1", "name": "web_search", "input": map[string]interface{}{"query": ""}}, map[string]interface{}{"type": "web_search_tool_result", "tool_use_id": "srv_1", "content": []interface{}{}}},
		{"same_id", map[string]interface{}{"type": "server_tool_use", "id": "srv_2", "name": "web_search", "input": map[string]interface{}{"query": "golang"}}, map[string]interface{}{"type": "web_search_tool_result", "tool_use_id": "srv_2", "content": []interface{}{}}},
	}
	var envRows []map[string]any
	for ti, tr := range triples {
		for _, bp := range pairs {
			ti, tr, bp := ti, tr, bp
			ts := int64(1700000000)
			res := tTry(func() any {
				env := EncodeSearchEnvelopeAt(tr, bp.use, bp.res, ts)
				dt, blocks, dts, ok := decodeSearchEnvelope(env, tr.mask)
				wrongMaskOk := false
				_, _, _, wrongMaskOk = decodeSearchEnvelope(env, []byte("wrong-mask-wrong-mask-123456"))
				var tInfo any
				if dt != nil {
					tInfo = map[string]any{"u": dt.URL, "m": dt.Model, "k": dt.KeyH}
				}
				return map[string]any{
					"env": env, "dec_ok": ok, "dec_t": tInfo, "dec_blocks": blocks,
					"dec_ts": dts.Unix(), "wrong_mask_ok": wrongMaskOk,
				}
			})
			// Also test StripSearchBlocksInBody with env injected into an Anthropic messages body
			envStr, _ := res.(map[string]any)["env"].(string)
			stripBody := map[string]any{
				"model": "test",
				"messages": []any{
					map[string]any{"role": "user", "content": "q"},
					map[string]any{"role": "assistant", "content": []any{
						map[string]any{"type": "text", "text": "searching"},
						map[string]any{"type": "server_tool_use", "id": "srv_2", "name": "web_search", "input": map[string]any{"query": "rust", "search_envelope": envStr}},
						map[string]any{"type": "web_search_tool_result", "tool_use_id": "srv_2", "content": []any{}},
					}},
					map[string]any{"role": "user", "content": "follow up"},
				},
			}
			sbBytes, _ := json.Marshal(stripBody)
			stripRes := tTry(func() any {
				nb, n, ok := StripSearchBlocksInBody(sbBytes)
				return map[string]any{"nb_b64": tB64b(nb), "n": n, "ok": ok}
			})
			envRows = append(envRows, map[string]any{
				"triple_idx": ti, "pair": bp.name, "use": bp.use, "res_blk": bp.res, "ts": ts,
				"want": res, "strip_body_b64": tB64b(sbBytes), "strip_want": stripRes,
			})
		}
	}
	// Additional StripSearchBlocksInBody on plain corpus docs (no envelopes)
	for _, doc := range corpus.JSONDocs {
		if !strings.Contains(doc, "messages") {
			continue
		}
		doc := doc
		res := tTry(func() any {
			nb, n, ok := StripSearchBlocksInBody([]byte(doc))
			return map[string]any{"nb_b64": tB64b(nb), "n": n, "ok": ok}
		})
		envRows = append(envRows, map[string]any{"strip_only_body_b64": tB64(doc), "strip_want": res})
	}
	tWrite(t, "translate__search_envelope", envRows)

	// 7. Model thinking classification and effort mapping
	models := map[string]bool{}
	for _, s := range []string{
		"", "claude-fable-5", "claude-mythos-5", "claude-mythos-preview", "claude-sonnet-5", "claude-opus-4-5",
		"claude-opus-4-6", "claude-sonnet-4-5", "claude-sonnet-4-5-20250929", "claude-haiku-4-5", "claude-3-5-sonnet",
		"claude-opus-4-1", "kimi-k2-thinking", "kimi-k2.5", "kimi-k2.6", "kimi-for-coding", "glm-4.6", "glm-4.7", "glm-5",
		"deepseek-v3.2", "deepseek-chat", "deepseek-reasoner", "gpt-5", "gpt-5.1", "gpt-5-codex", "gpt-4o", "qwen3-max",
		"MiniMax-M2", "claude-fable-5:fast", "anthropic/claude-opus-4-5", "Claude_Sonnet_4.6",
	} {
		models[s] = true
	}
	for _, s := range corpus.TextSamples {
		if len(s) <= 45 && (strings.Contains(strings.ToLower(s), "claude") || strings.Contains(strings.ToLower(s), "kimi") || strings.Contains(strings.ToLower(s), "glm")) && !strings.ContainsAny(s, " \n{}[]") {
			models[s] = true
		}
	}
	efforts := []string{"", "none", "off", "disabled", "minimal", "low", "medium", "high", "xhigh", "max", "mid"}
	var mtRows []map[string]any
	sortedModels := make([]string, 0, len(models))
	for m := range models {
		sortedModels = append(sortedModels, m)
	}
	sort.Strings(sortedModels)
	for _, m := range sortedModels {
		mtRows = append(mtRows, map[string]any{
			"kind": "model", "model": m,
			"norm": normalizeThinkingModelName(m),
			"adaptive": usesAdaptiveThinking(m),
			"adaptive_default": adaptiveThinkingIsDefault(m),
			"cannot_disable": thinkingCannotBeDisabled(m),
		})
	}
	for _, e := range efforts {
		mtRows = append(mtRows, map[string]any{
			"kind": "effort", "effort": e,
			"budget": EffortToThinkingBudget(e), "codex_to_anth": CodexEffortToAnthropic(e),
			"explicitly_disabled": reasoningExplicitlyDisabled(e),
		})
	}
	for _, mt := range []int64{0, 1, 64, 100, 512, 1023, 1024, 2048, 4096, 8192, 32000} {
		b, ok := lowThinkingBudget(mt)
		mtRows = append(mtRows, map[string]any{"kind": "low_budget", "max_tokens": mt, "budget": b, "ok": ok})
	}
	tWrite(t, "translate__model_thinking", mtRows)

	// 8. Pure misc string/JSON helpers
	var miscRows []map[string]any
	for _, s := range append(append([]string{}, corpus.TextSamples[:200]...), []string{
		`{"b":2,"a":1,"nested":{"z":1,"y":2}}`,
		`{"input":"hello","extra":1}`,
		`{"input":"{\"x\":1}"}`,
		`not json`,
		`{"type":"image","source":"data:image/png;base64,AAAA"}`,
	}...) {
		s := s
		res := tTry(func() any {
			var m map[string]interface{}
			_ = json.Unmarshal([]byte(s), &m)
			out := map[string]any{
				"sanitize_tool_input": sanitizeToolUseInput("fn", m),
				"sanitize_tool_input_json": sanitizeToolUseInputJSON("fn", s),
				"canonicalize_args": canonicalizeToolArguments(s),
				"custom_tool_input": customToolInputFromArguments(s),
				"strip_kimi_preamble": stripKimiSearchPreamble(s),
				"strip_search_echo": stripSearchQueryEcho(s),
				"hold_search_echo": holdSearchQueryEchoText(s),
				"alpha_html_title": alphaHTMLTitle(s),
				"alpha_html_text": alphaHTMLToText(s),
				"alpha_snip": alphaFindSnippets(s, "rust"),
				"alpha_snip_ci": alphaFindSnippets(s, "(?i)rust"),
			}
			out["canonical_json"] = tTry(func() any { return canonicalJSON(m) })
			return out
		})
		miscRows = append(miscRows, map[string]any{"in_b64": tB64(s), "want": res})
	}
	offsets := []string{"+08:00", "-05:00", "+00:00", "-00:00", "+14:00", "+15:00", "-12:00", "-13:00", "UTC+8", "", "+8:00", "+08:0", "ab:cd"}
	for _, off := range offsets {
		off := off
		v, ok := alphaUTCOffsetSeconds(off)
		miscRows = append(miscRows, map[string]any{"offset": off, "sec": v, "ok": ok})
	}
	_ = time.Now
	tWrite(t, "translate__misc_pure", miscRows)
}
