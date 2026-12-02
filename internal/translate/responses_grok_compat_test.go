package translate

// responses_grok_compat_test.go — the Responses translation contract toward Grok Build's strict
// serde types (the async-openai fork): search actions always carry query, request filters map onto
// Anthropic's domain fields, and answer text carries url_citation annotations. Codex's tolerant
// parse must keep seeing the same items, ids, and text.

import (
	"strings"
	"testing"

	"proxy429/internal/jsonutil"
)

func grokOneShotSearchMsg(withResult bool) map[string]interface{} {
	content := []interface{}{
		map[string]interface{}{"type": "server_tool_use", "id": "call_1", "name": "web_search", "input": map[string]interface{}{"query": "grok 查询"}},
	}
	if withResult {
		content = append(content, map[string]interface{}{
			"type": "web_search_tool_result", "tool_use_id": "call_1",
			"content": []interface{}{
				map[string]interface{}{"type": "web_search_result", "title": "结果一", "url": "https://example.com/a"},
				map[string]interface{}{"type": "web_search_result", "title": "结果一镜像", "url": "https://example.com/a"},
				map[string]interface{}{"type": "web_search_result", "title": "", "url": "https://example.com/b"},
			},
		})
	}
	content = append(content, map[string]interface{}{"type": "text", "text": "答案😀"})
	return map[string]interface{}{
		"id": "msg_g1", "model": "k3-256k", "stop_reason": "end_turn", "content": content,
	}
}

func findWSCallItems(output []interface{}) []map[string]interface{} {
	var items []map[string]interface{}
	for _, it := range output {
		o := jsonutil.AsObj(it)
		if jsonutil.ObjStr(o, "type") == "web_search_call" {
			items = append(items, o)
		}
	}
	return items
}

// TestGrokResultItemCarriesPairedQuery: Grok's WebSearchActionSearch requires query:String.
func TestGrokResultItemCarriesPairedQuery(t *testing.T) {
	resp := anthropicToResponsesObject(grokOneShotSearchMsg(true), "k3-256k", nil, nil, false)
	items := findWSCallItems(jsonutil.AsArr(resp["output"]))
	if len(items) != 2 {
		t.Fatalf("web_search_call 数=%d, want 2（调用项+结果项）", len(items))
	}
	call, result := items[0], items[1]
	if q := jsonutil.ObjStr(jsonutil.AsObj(call["action"]), "query"); q != "grok 查询" {
		t.Errorf("调用项 query=%q, want grok 查询", q)
	}
	action := jsonutil.AsObj(result["action"])
	if jsonutil.ObjStr(action, "type") != "search" {
		t.Errorf("结果项 action.type=%q, want search", jsonutil.ObjStr(action, "type"))
	}
	if q := jsonutil.ObjStr(action, "query"); q != "grok 查询" {
		t.Errorf("结果项 action.query=%q, want grok 查询（Grok 的 query 必填）", q)
	}
	if _, ok := action["query"]; !ok {
		t.Errorf("结果项 action 缺 query 键（空查询也必须给出空串）: %v", action)
	}
	if srcs := jsonutil.AsArr(action["sources"]); len(srcs) != 3 {
		t.Errorf("结果项 sources 数=%d, want 3（Content 的 URL 原样保留，Codex 可见行为不变）: %v", len(srcs), action)
	}
	if jsonutil.ObjStr(result, "status") != "completed" || !strings.HasPrefix(jsonutil.ObjStr(result, "id"), "ws_resp_msg_g1_") {
		t.Errorf("结果项 id/status 变了: %v", result)
	}
}

func TestGrokResultItemQueryFallback(t *testing.T) {
	msg := map[string]interface{}{
		"id": "msg_g2", "model": "k3-256k", "stop_reason": "end_turn",
		"content": []interface{}{
			map[string]interface{}{"type": "web_search_tool_result", "tool_use_id": "call_9",
				"content": []interface{}{map[string]interface{}{"type": "web_search_result", "title": "T", "url": "https://example.com/x"}}},
			map[string]interface{}{"type": "text", "text": "答案"},
		},
	}
	resp := anthropicToResponsesObject(msg, "k3-256k", nil, nil, false)
	items := findWSCallItems(jsonutil.AsArr(resp["output"]))
	if len(items) != 1 {
		t.Fatalf("web_search_call 数=%d, want 1", len(items))
	}
	action := jsonutil.AsObj(items[0]["action"])
	if q, ok := action["query"]; !ok || q != "" {
		t.Errorf("孤立结果项 action=%v, want query 键存在且为空串", action)
	}
}

func TestGrokStreamResultItemCarriesPairedQuery(t *testing.T) {
	var events []string
	conv := newAnthToRespStream(func(ev string) { events = append(events, ev) }, "k3-256k", nil)
	feedSSEToConv(conv, testSSEAllBlocks())

	items := findWSCallItems(jsonutil.AsArr(conv.buildFinalResponse()["output"]))
	if len(items) != 2 {
		t.Fatalf("web_search_call 数=%d, want 2: %v", len(items), items)
	}
	action := jsonutil.AsObj(items[1]["action"])
	if q := jsonutil.ObjStr(action, "query"); q != "测试查询" {
		t.Errorf("流式结果项 action.query=%q, want 测试查询: %v", q, action)
	}
	if len(jsonutil.AsArr(action["sources"])) != 1 {
		t.Errorf("流式结果项 sources=%v, want 1 条", action)
	}
	joined := strings.Join(events, "")
	if !strings.Contains(joined, `"sources":[{"type":"url","url":"https://example.com/a"}],"type":"search","query"`) &&
		!strings.Contains(joined, `"query":"测试查询","sources":[{"type":"url","url":"https://example.com/a"}]`) {
		t.Errorf("事件流里的结果项 action 未带 query")
	}
}

func TestGrokWebSearchFiltersMapping(t *testing.T) {
	toolOf := func(t *testing.T, tm map[string]interface{}) map[string]interface{} {
		t.Helper()
		reg := buildToolRegistry([]interface{}{tm})
		if len(reg.tools) != 1 {
			t.Fatalf("tools 数=%d, want 1", len(reg.tools))
		}
		return jsonutil.AsObj(reg.tools[0])
	}
	base := func(filters interface{}) map[string]interface{} {
		tm := map[string]interface{}{"type": "web_search"}
		if filters != nil {
			tm["filters"] = filters
		}
		return tm
	}

	allowed := toolOf(t, base(map[string]interface{}{"allowed_domains": []interface{}{
		"a.com", " b.com ", "", "bad/path", "x y", "*.Wild.com", ".dot.com",
		"https://scheme.com:8443/x?q=1", "1.2.3.4", "münchen.de", "trail.com.", "A.com",
	}}))
	if jsonutil.ObjStr(allowed, "type") != "web_search_20250305" {
		t.Errorf("tool type=%v", allowed["type"])
	}
	wantAllowed := []string{"a.com", "b.com", "wild.com", "dot.com", "scheme.com/x", "trail.com"}
	got := jsonutil.AsArr(allowed["allowed_domains"])
	if len(got) != len(wantAllowed) {
		t.Fatalf("allowed_domains=%v, want %v（修复 scheme/通配符/端口/尾点，丢 IP/非 ASCII/重复）", allowed["allowed_domains"], wantAllowed)
	}
	for i, w := range wantAllowed {
		if got[i] != w {
			t.Errorf("allowed_domains[%d]=%v, want %q", i, got[i], w)
		}
	}
	if _, has := allowed["blocked_domains"]; has {
		t.Errorf("仅允许名单时不应出现 blocked_domains: %v", allowed)
	}

	blocked := toolOf(t, base(map[string]interface{}{"excluded_domains": []interface{}{"evil.com"}}))
	if got := jsonutil.AsArr(blocked["blocked_domains"]); len(got) != 1 || got[0] != "evil.com" {
		t.Errorf("blocked_domains=%v, want [evil.com]", blocked["blocked_domains"])
	}
	if _, has := blocked["allowed_domains"]; has {
		t.Errorf("仅排除名单时不应出现 allowed_domains: %v", blocked)
	}

	both := toolOf(t, base(map[string]interface{}{
		"allowed_domains":  []interface{}{"ok.com"},
		"excluded_domains": []interface{}{"evil.com"},
	}))
	if _, has := both["blocked_domains"]; has {
		t.Errorf("两名单并存时 allowed 优先，不应出现 blocked_domains（Anthropic 拒收同时给出）: %v", both)
	}
	if got := jsonutil.AsArr(both["allowed_domains"]); len(got) != 1 || got[0] != "ok.com" {
		t.Errorf("both.allowed_domains=%v", both["allowed_domains"])
	}

	allBad := toolOf(t, base(map[string]interface{}{
		"allowed_domains":  []interface{}{"1.2.3.4"},
		"excluded_domains": []interface{}{"evil.com"},
	}))
	if _, has := allBad["allowed_domains"]; has {
		t.Errorf("allowlist 全部不可修复时不应下发 allowed_domains: %v", allBad)
	}
	if _, has := allBad["blocked_domains"]; has {
		t.Errorf("原始 allowlist 存在时绝不换成 blocked_domains（意图不得反转）: %v", allBad)
	}

	blockedAllBad := toolOf(t, base(map[string]interface{}{"excluded_domains": []interface{}{"münchen.de"}}))
	if _, has := blockedAllBad["blocked_domains"]; has {
		t.Errorf("排除名单全部不可修复时不应下发空/无义字段: %v", blockedAllBad)
	}

	plain := toolOf(t, base(nil))
	if _, has := plain["allowed_domains"]; has {
		t.Errorf("无 filters 时不应新增字段: %v", plain)
	}
	if _, has := plain["blocked_domains"]; has {
		t.Errorf("无 filters 时不应新增字段: %v", plain)
	}

	preview := toolOf(t, map[string]interface{}{"type": "web_search_preview", "max_uses": 3,
		"filters": map[string]interface{}{"excluded_domains": []interface{}{"evil.com"}}})
	if jsonutil.ToInt64(preview["max_uses"]) != 3 {
		t.Errorf("web_search_preview max_uses 丢失: %v", preview)
	}
	if jsonutil.AsArr(preview["blocked_domains"]) == nil {
		t.Errorf("web_search_preview filters 未映射: %v", preview)
	}
}

// TestGrokUrlCitationAnnotations: annotations are deduped by URL and indexed in UTF-16 code units
// (Grok's UrlCitationBody requires end_index/start_index/title/url).
func TestGrokUrlCitationAnnotations(t *testing.T) {
	resp := anthropicToResponsesObject(grokOneShotSearchMsg(true), "k3-256k", nil, nil, false)
	output := jsonutil.AsArr(resp["output"])
	var msgItem map[string]interface{}
	for _, it := range output {
		o := jsonutil.AsObj(it)
		if jsonutil.ObjStr(o, "type") == "message" {
			msgItem = o
		}
	}
	if msgItem == nil {
		t.Fatalf("缺 message 项: %v", output)
	}
	parts := jsonutil.AsArr(msgItem["content"])
	if len(parts) != 1 {
		t.Fatalf("message content 数=%d, want 1", len(parts))
	}
	part := jsonutil.AsObj(parts[0])
	if jsonutil.ObjStr(part, "text") != "答案😀" {
		t.Errorf("文本被改动: %q", jsonutil.ObjStr(part, "text"))
	}
	anns := jsonutil.AsArr(part["annotations"])
	if len(anns) != 2 {
		t.Fatalf("annotations 数=%d, want 2（同 URL 去重）: %v", len(anns), anns)
	}
	a0 := jsonutil.AsObj(anns[0])
	if jsonutil.ObjStr(a0, "type") != "url_citation" || jsonutil.ObjStr(a0, "url") != "https://example.com/a" ||
		jsonutil.ObjStr(a0, "title") != "结果一" || jsonutil.ToInt64(a0["start_index"]) != 0 || jsonutil.ToInt64(a0["end_index"]) != 4 {
		t.Errorf("annotation[0]=%v, want url_citation a.com title=结果一 end_index=4（UTF-16 码元）", a0)
	}
	a1 := jsonutil.AsObj(anns[1])
	if jsonutil.ObjStr(a1, "url") != "https://example.com/b" || jsonutil.ObjStr(a1, "title") != "https://example.com/b" {
		t.Errorf("annotation[1]=%v, want b.com（空 title 回退为 URL）", a1)
	}
}

func TestGrokStreamUrlCitationAnnotations(t *testing.T) {
	var events []string
	conv := newAnthToRespStream(func(ev string) { events = append(events, ev) }, "k3-256k", nil)
	feedSSEToConv(conv, testSSEAllBlocks())
	joined := strings.Join(events, "")

	names, datas := respStreamEvents(t, joined)
	var partDone, itemDone map[string]interface{}
	for _, d := range datas {
		switch jsonutil.ObjStr(d, "type") {
		case "response.content_part.done":
			if jsonutil.ObjStr(d, "item_id") == "resp_msg_9_msg_4" {
				partDone = jsonutil.AsObj(d["part"])
			}
		case "response.output_item.done":
			if it := jsonutil.AsObj(d["item"]); jsonutil.ObjStr(it, "type") == "message" {
				itemDone = it
			}
		}
	}
	if partDone == nil {
		t.Fatalf("缺 text 块的 content_part.done")
	}
	anns := jsonutil.AsArr(partDone["annotations"])
	if len(anns) != 1 {
		t.Fatalf("content_part.done annotations=%v, want 1 条 url_citation", partDone["annotations"])
	}
	if a := jsonutil.AsObj(anns[0]); jsonutil.ObjStr(a, "type") != "url_citation" || jsonutil.ObjStr(a, "url") != "https://example.com/a" {
		t.Errorf("content_part.done annotation=%v", a)
	}
	if itemDone == nil {
		t.Fatalf("缺 message 的 output_item.done")
	}
	if anns := jsonutil.AsArr(jsonutil.AsObj(jsonutil.AsArr(itemDone["content"])[0])["annotations"]); len(anns) != 1 {
		t.Errorf("message 项 annotations=%v, want 1 条", anns)
	}
	if jsonutil.ObjStr(jsonutil.AsObj(jsonutil.AsArr(itemDone["content"])[0]), "text") != "答案在这" {
		t.Errorf("流式文本被改动: %v", itemDone["content"])
	}
	assertSeqNumbers(t, names, datas)
}

// TestGrokCitationDedupeAcrossResultBlocks exercises mergeCitations' cross-block URL dedupe.
func TestGrokCitationDedupeAcrossResultBlocks(t *testing.T) {
	msg := map[string]interface{}{
		"id": "msg_g3", "model": "k3-256k", "stop_reason": "end_turn",
		"content": []interface{}{
			map[string]interface{}{"type": "server_tool_use", "id": "c1", "name": "web_search", "input": map[string]interface{}{"query": "q1"}},
			map[string]interface{}{"type": "web_search_tool_result", "tool_use_id": "c1",
				"content": []interface{}{map[string]interface{}{"type": "web_search_result", "title": "A", "url": "https://a.com"}}},
			map[string]interface{}{"type": "server_tool_use", "id": "c2", "name": "web_search", "input": map[string]interface{}{"query": "q2"}},
			map[string]interface{}{"type": "web_search_tool_result", "tool_use_id": "c2",
				"content": []interface{}{
					map[string]interface{}{"type": "web_search_result", "title": "A2", "url": "https://a.com"},
					map[string]interface{}{"type": "web_search_result", "title": "B", "url": "https://b.com"},
				}},
			map[string]interface{}{"type": "text", "text": "答案"},
		},
	}
	resp := anthropicToResponsesObject(msg, "k3-256k", nil, nil, false)
	var part map[string]interface{}
	for _, it := range jsonutil.AsArr(resp["output"]) {
		o := jsonutil.AsObj(it)
		if jsonutil.ObjStr(o, "type") == "message" {
			part = jsonutil.AsObj(jsonutil.AsArr(o["content"])[0])
		}
	}
	if part == nil {
		t.Fatalf("缺 message 项")
	}
	anns := jsonutil.AsArr(part["annotations"])
	if len(anns) != 2 {
		t.Fatalf("annotations 数=%d, want 2（跨结果块按 URL 去重）: %v", len(anns), anns)
	}
	if a := jsonutil.AsObj(anns[0]); jsonutil.ObjStr(a, "url") != "https://a.com" || jsonutil.ObjStr(a, "title") != "A" {
		t.Errorf("annotation[0]=%v, want a.com（首次出现的标题保留）", a)
	}
	if a := jsonutil.AsObj(anns[1]); jsonutil.ObjStr(a, "url") != "https://b.com" {
		t.Errorf("annotation[1]=%v, want b.com", a)
	}
}

// TestGrokUnknownHostedToolDropped: x_search has no Anthropic translation and is dropped from the
// registry while sibling tools still map.
func TestGrokUnknownHostedToolDropped(t *testing.T) {
	reg := buildToolRegistry([]interface{}{
		map[string]interface{}{"type": "x_search"},
		map[string]interface{}{"type": "web_search"},
	})
	if len(reg.tools) != 1 {
		t.Fatalf("tools 数=%d, want 1（x_search 丢弃）: %v", len(reg.tools), reg.tools)
	}
	if typ := jsonutil.ObjStr(jsonutil.AsObj(reg.tools[0]), "type"); typ != "web_search_20250305" {
		t.Errorf("保留的 tool type=%q", typ)
	}
	if len(reg.specs) != 0 {
		t.Errorf("specs 数=%d, want 0", len(reg.specs))
	}
}
