package translate

// chat_test.go — request conversion, stream translation and model-catalog tests for
// the Chat Completions lane (Grok Build's built-in models against a custom endpoint).

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"proxy429/internal/config"
	"proxy429/internal/jsonutil"
)

// chatTestSSE is a representative Anthropic SSE stream: thinking, one tool_use with
// fragmented arguments, then a text block, ending with stop_reason tool_use.
func chatTestSSE() string {
	return "" +
		`event: message_start` + "\n" +
		`data: {"type":"message_start","message":{"id":"msg_chat1","type":"message","role":"assistant","model":"deepseek-v4","content":[],"stop_reason":null,"usage":{"input_tokens":12,"cache_read_input_tokens":3,"output_tokens":1}}}` + "\n\n" +
		`event: content_block_start` + "\n" +
		`data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}` + "\n\n" +
		`data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"先看看"}}` + "\n\n" +
		`event: content_block_stop` + "\n" +
		`data: {"type":"content_block_stop","index":0}` + "\n\n" +
		`event: content_block_start` + "\n" +
		`data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"get_weather","input":{}}}` + "\n\n" +
		`data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"city\":"}}` + "\n\n" +
		`data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"北京\"}"}}` + "\n\n" +
		`event: content_block_stop` + "\n" +
		`data: {"type":"content_block_stop","index":1}` + "\n\n" +
		`event: content_block_start` + "\n" +
		`data: {"type":"content_block_start","index":2,"content_block":{"type":"text","text":""}}` + "\n\n" +
		`data: {"type":"content_block_delta","index":2,"delta":{"type":"text_delta","text":"答案是"}}` + "\n\n" +
		`data: {"type":"content_block_delta","index":2,"delta":{"type":"text_delta","text":"晴天"}}` + "\n\n" +
		`event: content_block_stop` + "\n" +
		`data: {"type":"content_block_stop","index":2}` + "\n\n" +
		`event: message_delta` + "\n" +
		`data: {"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"output_tokens":9}}` + "\n\n" +
		`event: message_stop` + "\n" +
		`data: {"type":"message_stop"}` + "\n\n"
}

// parseChatChunks splits an emitted SSE body into decoded chunks; the final
// "data: [DONE]" marker isn't a JSON chunk and is reported via done.
func parseChatChunks(t *testing.T, body string) (chunks []map[string]interface{}, done bool) {
	t.Helper()
	for _, block := range strings.Split(body, "\n\n") {
		for _, line := range strings.Split(block, "\n") {
			if !strings.HasPrefix(line, "data: ") {
				continue
			}
			payload := strings.TrimPrefix(line, "data: ")
			if payload == "[DONE]" {
				done = true
				continue
			}
			var m map[string]interface{}
			if err := json.Unmarshal([]byte(payload), &m); err != nil {
				t.Fatalf("chunk 不是 JSON: %v (%s)", err, payload)
			}
			chunks = append(chunks, m)
		}
	}
	return chunks, done
}

func TestChatToAnthropicToolLoop(t *testing.T) {
	body := map[string]interface{}{
		"model": "grok-4.6",
		"messages": []interface{}{
			map[string]interface{}{"role": "system", "content": "You are Grok."},
			map[string]interface{}{"role": "user", "content": "天气?"},
			map[string]interface{}{"role": "assistant", "content": nil, "tool_calls": []interface{}{
				map[string]interface{}{"id": "call_1", "type": "function", "function": map[string]interface{}{
					"name": "get_weather", "arguments": `{"city":"北京"}`,
				}},
			}},
			map[string]interface{}{"role": "tool", "tool_call_id": "call_1", "content": "晴 25C"},
		},
		"tools": []interface{}{map[string]interface{}{"type": "function", "function": map[string]interface{}{
			"name":        "get_weather",
			"description": "weather",
			"parameters":  map[string]interface{}{"type": "object", "properties": map[string]interface{}{"city": map[string]interface{}{"type": "string"}}},
		}}},
		"tool_choice": map[string]interface{}{"type": "function", "function": map[string]interface{}{"name": "get_weather"}},
		"max_tokens":  4096,
	}
	out, _, err := responsesToAnthropic(chatToResponses(body))
	if err != nil {
		t.Fatalf("err: %v", err)
	}
	if out["system"] != "You are Grok." {
		t.Errorf("system=%v", out["system"])
	}
	if out["max_tokens"].(int64) != 4096 {
		t.Errorf("max_tokens=%v, want 4096", out["max_tokens"])
	}
	tools := jsonutil.AsArr(out["tools"])
	if len(tools) != 1 {
		t.Fatalf("tools=%v", tools)
	}
	if n := jsonutil.ObjStr(jsonutil.AsObj(tools[0]), "name"); n != "get_weather" {
		t.Errorf("tool name=%q", n)
	}
	tc := jsonutil.AsObj(out["tool_choice"])
	if jsonutil.ObjStr(tc, "type") != "tool" || jsonutil.ObjStr(tc, "name") != "get_weather" {
		t.Errorf("tool_choice=%v", tc)
	}
	msgs := out["messages"].([]map[string]interface{})
	if len(msgs) != 3 {
		t.Fatalf("messages 数=%d, want 3: %v", len(msgs), msgs)
	}
	asst := jsonutil.AsArr(msgs[1]["content"])
	if len(asst) != 1 || jsonutil.ObjStr(jsonutil.AsObj(asst[0]), "type") != "tool_use" {
		t.Fatalf("assistant 内容=%v", asst)
	}
	tu := jsonutil.AsObj(asst[0])
	if jsonutil.ObjStr(tu, "id") != "call_1" || jsonutil.ObjStr(tu, "name") != "get_weather" {
		t.Errorf("tool_use=%v", tu)
	}
	results := messageBlockIDs(msgs[2], "tool_result", "tool_use_id")
	if len(results) != 1 || results[0] != "call_1" {
		t.Errorf("tool_result ids=%v", results)
	}
}

func TestChatToolChoiceKeywords(t *testing.T) {
	for in, want := range map[string]string{"auto": "auto", "none": "none", "required": "any"} {
		body := map[string]interface{}{
			"model": "m",
			"messages": []interface{}{
				map[string]interface{}{"role": "user", "content": "hi"},
			},
			"tools": []interface{}{map[string]interface{}{"type": "function", "function": map[string]interface{}{
				"name": "f", "parameters": map[string]interface{}{"type": "object"},
			}}},
			"tool_choice": in,
		}
		out, _, err := responsesToAnthropic(chatToResponses(body))
		if err != nil {
			t.Fatalf("%s: %v", in, err)
		}
		if got := jsonutil.ObjStr(jsonutil.AsObj(out["tool_choice"]), "type"); got != want {
			t.Errorf("tool_choice %q → %q, want %q", in, got, want)
		}
	}
}

func TestChatImageContent(t *testing.T) {
	body := map[string]interface{}{
		"model": "grok-4.6",
		"messages": []interface{}{map[string]interface{}{"role": "user", "content": []interface{}{
			map[string]interface{}{"type": "text", "text": "看图"},
			map[string]interface{}{"type": "image_url", "image_url": map[string]interface{}{"url": "data:image/png;base64,AAAA"}},
		}}},
	}
	out, _, err := responsesToAnthropic(chatToResponses(body))
	if err != nil {
		t.Fatalf("err: %v", err)
	}
	msgs := out["messages"].([]map[string]interface{})
	blocks := jsonutil.AsArr(msgs[0]["content"])
	if len(blocks) != 2 {
		t.Fatalf("blocks=%v", blocks)
	}
	if jsonutil.ObjStr(jsonutil.AsObj(blocks[0]), "type") != "text" {
		t.Errorf("blocks[0]=%v", blocks[0])
	}
	img := jsonutil.AsObj(blocks[1])
	src := jsonutil.AsObj(img["source"])
	if jsonutil.ObjStr(img, "type") != "image" || jsonutil.ObjStr(src, "type") != "base64" ||
		jsonutil.ObjStr(src, "media_type") != "image/png" || jsonutil.ObjStr(src, "data") != "AAAA" {
		t.Errorf("image block=%v", img)
	}
}

func TestChatTranslatingWriterStream(t *testing.T) {
	rec := httptest.NewRecorder()
	tw := newChatTranslatingWriter(rec, true, true, "grok-4.6")
	tw.Header().Set("Content-Type", "text/event-stream")
	tw.WriteHeader(http.StatusOK)
	if _, err := tw.Write([]byte(chatTestSSE())); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()

	if ct := rec.Result().Header.Get("Content-Type"); ct != "text/event-stream" {
		t.Fatalf("Content-Type=%q", ct)
	}
	chunks, done := parseChatChunks(t, rec.Body.String())
	if !done {
		t.Fatal("流末尾缺 data: [DONE]")
	}
	if len(chunks) == 0 {
		t.Fatal("没有任何 chunk")
	}
	var content, reasoning, args strings.Builder
	var sawRole, sawToolStart, sawFinish, sawUsage bool
	var finishReason string
	for _, c := range chunks {
		if c["object"] != "chat.completion.chunk" {
			t.Errorf("object=%v", c["object"])
		}
		choices := jsonutil.AsArr(c["choices"])
		if len(choices) == 0 {
			// usage chunk
			u := jsonutil.AsObj(c["usage"])
			if u == nil {
				t.Errorf("空 choices 的 chunk 缺 usage: %v", c)
				continue
			}
			sawUsage = true
			if jsonutil.ToInt64(u["prompt_tokens"]) != 15 || jsonutil.ToInt64(u["completion_tokens"]) != 9 || jsonutil.ToInt64(u["total_tokens"]) != 24 {
				t.Errorf("usage=%v, want prompt 15 / completion 9 / total 24", u)
			}
			if cd := jsonutil.AsObj(u["prompt_tokens_details"]); jsonutil.ToInt64(cd["cached_tokens"]) != 3 {
				t.Errorf("cached_tokens=%v", cd)
			}
			continue
		}
		ch := jsonutil.AsObj(choices[0])
		delta := jsonutil.AsObj(ch["delta"])
		if jsonutil.ObjStr(delta, "role") == "assistant" {
			sawRole = true
		}
		content.WriteString(jsonutil.ObjStr(delta, "content"))
		reasoning.WriteString(jsonutil.ObjStr(delta, "reasoning_content"))
		for _, tcs := range jsonutil.AsArr(delta["tool_calls"]) {
			tcm := jsonutil.AsObj(tcs)
			if jsonutil.ToInt64(tcm["index"]) != 0 {
				t.Errorf("tool_calls index=%v, want 0", tcm["index"])
			}
			if jsonutil.ObjStr(tcm, "id") == "toolu_1" && jsonutil.ObjStr(tcm, "type") == "function" {
				if fn := jsonutil.AsObj(tcm["function"]); jsonutil.ObjStr(fn, "name") == "get_weather" {
					sawToolStart = true
				}
			}
			if fn := jsonutil.AsObj(tcm["function"]); fn != nil {
				args.WriteString(jsonutil.ObjStr(fn, "arguments"))
			}
		}
		if fr, ok := ch["finish_reason"].(string); ok && fr != "" {
			sawFinish = true
			finishReason = fr
		}
	}
	if !sawRole {
		t.Error("缺首个 role=assistant chunk")
	}
	if content.String() != "答案是晴天" {
		t.Errorf("content=%q", content.String())
	}
	if reasoning.String() != "先看看" {
		t.Errorf("reasoning_content=%q", reasoning.String())
	}
	if !sawToolStart {
		t.Error("缺 tool_calls 起始 chunk（id/type/name）")
	}
	if args.String() != `{"city":"北京"}` {
		t.Errorf("arguments=%q", args.String())
	}
	if !sawFinish || finishReason != "tool_calls" {
		t.Errorf("finish_reason=%q, want tool_calls", finishReason)
	}
	if !sawUsage {
		t.Error("include_usage=true 时缺 usage chunk")
	}
}

func TestChatTranslatingWriterNonStreamClient(t *testing.T) {
	rec := httptest.NewRecorder()
	tw := newChatTranslatingWriter(rec, false, false, "grok-4.6")
	tw.Header().Set("Content-Type", "text/event-stream")
	tw.WriteHeader(http.StatusOK)
	if _, err := tw.Write([]byte(chatTestSSE())); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()

	if ct := rec.Result().Header.Get("Content-Type"); ct != "application/json" {
		t.Fatalf("Content-Type=%q", ct)
	}
	var m map[string]interface{}
	if err := json.Unmarshal(rec.Body.Bytes(), &m); err != nil {
		t.Fatalf("响应不是 JSON: %v", err)
	}
	if m["object"] != "chat.completion" {
		t.Errorf("object=%v", m["object"])
	}
	choice := jsonutil.AsObj(jsonutil.AsArr(m["choices"])[0])
	msg := jsonutil.AsObj(choice["message"])
	if jsonutil.ObjStr(msg, "content") != "答案是晴天" {
		t.Errorf("content=%v", msg["content"])
	}
	if jsonutil.ObjStr(msg, "reasoning_content") != "先看看" {
		t.Errorf("reasoning_content=%v", msg["reasoning_content"])
	}
	tcs := jsonutil.AsArr(msg["tool_calls"])
	if len(tcs) != 1 {
		t.Fatalf("tool_calls=%v", tcs)
	}
	tc := jsonutil.AsObj(tcs[0])
	fn := jsonutil.AsObj(tc["function"])
	if jsonutil.ObjStr(tc, "id") != "toolu_1" || jsonutil.ObjStr(fn, "name") != "get_weather" || jsonutil.ObjStr(fn, "arguments") != `{"city":"北京"}` {
		t.Errorf("tool_call=%v", tc)
	}
	if jsonutil.ObjStr(choice, "finish_reason") != "tool_calls" {
		t.Errorf("finish_reason=%v", choice["finish_reason"])
	}
	u := jsonutil.AsObj(m["usage"])
	if jsonutil.ToInt64(u["prompt_tokens"]) != 15 || jsonutil.ToInt64(u["completion_tokens"]) != 9 {
		t.Errorf("usage=%v", u)
	}
}

func TestChatTranslatingWriterBufferedJSON(t *testing.T) {
	// Upstream answered the streaming request with one-shot JSON: wholesale conversion.
	rec := httptest.NewRecorder()
	tw := newChatTranslatingWriter(rec, false, false, "grok-4.6")
	tw.Header().Set("Content-Type", "application/json")
	tw.WriteHeader(http.StatusOK)
	msg := `{"id":"msg_x","type":"message","role":"assistant","model":"deepseek-v4","content":[` +
		`{"type":"text","text":"hi"},` +
		`{"type":"tool_use","id":"t1","name":"f","input":{"a":1}}],"stop_reason":"tool_use",` +
		`"usage":{"input_tokens":5,"output_tokens":2}}`
	if _, err := tw.Write([]byte(msg)); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()

	var m map[string]interface{}
	if err := json.Unmarshal(rec.Body.Bytes(), &m); err != nil {
		t.Fatalf("响应不是 JSON: %v", err)
	}
	choice := jsonutil.AsObj(jsonutil.AsArr(m["choices"])[0])
	cm := jsonutil.AsObj(choice["message"])
	if jsonutil.ObjStr(cm, "content") != "hi" {
		t.Errorf("content=%v", cm["content"])
	}
	tcs := jsonutil.AsArr(cm["tool_calls"])
	if len(tcs) != 1 {
		t.Fatalf("tool_calls=%v", tcs)
	}
	if args := jsonutil.ObjStr(jsonutil.AsObj(jsonutil.AsObj(tcs[0])["function"]), "arguments"); args != `{"a":1}` {
		t.Errorf("arguments=%q", args)
	}
	if jsonutil.ObjStr(choice, "finish_reason") != "tool_calls" {
		t.Errorf("finish_reason=%v", choice["finish_reason"])
	}
}

func TestChatTranslatingWriterBufferedError(t *testing.T) {
	rec := httptest.NewRecorder()
	tw := newChatTranslatingWriter(rec, true, false, "grok-4.6")
	tw.Header().Set("Content-Type", "application/json")
	tw.WriteHeader(http.StatusBadRequest)
	if _, err := tw.Write([]byte(`{"error":{"type":"invalid_request_error","message":"nope"}}`)); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()

	if rec.Result().StatusCode != http.StatusBadRequest {
		t.Fatalf("status=%d, want 400", rec.Result().StatusCode)
	}
	var m map[string]interface{}
	if err := json.Unmarshal(rec.Body.Bytes(), &m); err != nil {
		t.Fatalf("响应不是 JSON: %v", err)
	}
	errObj := jsonutil.AsObj(m["error"])
	if jsonutil.ObjStr(errObj, "message") != "nope" || jsonutil.ObjStr(errObj, "type") != "invalid_request_error" {
		t.Errorf("error=%v", errObj)
	}
}

func TestChatTranslatingWriterInterrupted(t *testing.T) {
	// The stream breaks before message_stop: a streaming client gets an error chunk,
	// a non-streaming client gets a 502 JSON error (never a partial chat.completion).
	partial := `event: message_start` + "\n" +
		`data: {"type":"message_start","message":{"id":"msg_p","model":"m","usage":{"input_tokens":1}}}` + "\n\n" +
		`event: content_block_start` + "\n" +
		`data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}` + "\n\n" +
		`data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"半"}}` + "\n\n"

	rec := httptest.NewRecorder()
	tw := newChatTranslatingWriter(rec, true, false, "m")
	tw.Header().Set("Content-Type", "text/event-stream")
	tw.WriteHeader(http.StatusOK)
	_, _ = tw.Write([]byte(partial))
	tw.finish()
	if !strings.Contains(rec.Body.String(), `"error"`) {
		t.Errorf("流式中断应发 error chunk, got %s", rec.Body.String())
	}

	rec2 := httptest.NewRecorder()
	tw2 := newChatTranslatingWriter(rec2, false, false, "m")
	tw2.Header().Set("Content-Type", "text/event-stream")
	tw2.WriteHeader(http.StatusOK)
	_, _ = tw2.Write([]byte(partial))
	tw2.finish()
	if rec2.Result().StatusCode != http.StatusBadGateway {
		t.Fatalf("非流式中断 status=%d, want 502", rec2.Result().StatusCode)
	}
	if !strings.Contains(rec2.Body.String(), `"error"`) {
		t.Errorf("502 响应缺 error 对象: %s", rec2.Body.String())
	}
}

func TestServeChatCompletionsTranslatesBody(t *testing.T) {
	old := config.Current()
	config.Store(&config.Config{})
	defer config.Store(old)

	var seenPath string
	var seenBody map[string]interface{}
	next := func(w http.ResponseWriter, r *http.Request) {
		seenPath = r.URL.Path
		raw := make([]byte, r.ContentLength)
		_, _ = r.Body.Read(raw)
		_ = json.Unmarshal(raw, &seenBody)
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write([]byte(chatTestSSE()))
	}
	req := httptest.NewRequest(http.MethodPost, "/v1/chat/completions", strings.NewReader(
		`{"model":"grok-4.6","stream":true,"stream_options":{"include_usage":true},"messages":[{"role":"user","content":"hi"}]}`))
	req.RemoteAddr = "127.0.0.1:12345"
	rec := httptest.NewRecorder()
	ChatCompletionsHandler(next)(rec, req)

	if seenPath != "/v1/messages" {
		t.Errorf("内部转发路径=%q, want /v1/messages", seenPath)
	}
	if seenBody["stream"] != true {
		t.Errorf("转译体缺 stream:true: %v", seenBody["stream"])
	}
	if !strings.Contains(rec.Body.String(), `"chat.completion.chunk"`) || !strings.Contains(rec.Body.String(), "data: [DONE]") {
		t.Errorf("响应流不是 chat chunks: %s", rec.Body.String())
	}
}

func TestModelsCatalog(t *testing.T) {
	c := &config.Config{
		Routes: []config.RouteRule{
			{Pattern: "claude-*", Model: "deepseek-v4"}, // model doesn't match pattern → pattern minus '*' = "claude-"
			{Pattern: "gpt-*", Model: "gpt-5"},          // model matches → "gpt-5"
			{Pattern: "*", Model: "glm-5.2"},            // catch-all → "Fallback"
			{Pattern: "fast_route"},                     // reserved, skipped
			{Pattern: "kimi-k27"},                       // pattern minus '*' itself
			{Pattern: "has.dot*"},                       // contains '.', invalid as a Grok model id → dropped
			{Pattern: "gpt-5"},                          // duplicate of the derived gpt-5 → deduped
			{Pattern: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa*"}, // >64 chars → dropped
		},
		FastRoute: &config.FastRoute{URL: "http://x", Model: "glm-5.2"},
	}
	got := ModelCatalog(c)
	want := []string{"claude-", "gpt-5", "Fallback", "kimi-k27", "fast_route"}
	if len(got) != len(want) {
		t.Fatalf("catalog=%v, want %v", got, want)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Fatalf("catalog[%d]=%q, want %q (full: %v)", i, got[i], want[i], got)
		}
	}
}

func TestModelsHandler(t *testing.T) {
	old := config.Current()
	config.Store(&config.Config{Routes: []config.RouteRule{
		{Pattern: "gpt-*", Model: "gpt-5"},
		{Pattern: "*", Model: "glm-5.2"},
	}})
	defer config.Store(old)

	req := httptest.NewRequest(http.MethodGet, "/v1/models", nil)
	req.RemoteAddr = "127.0.0.1:12345"
	rec := httptest.NewRecorder()
	ModelsHandler(rec, req)
	if rec.Result().StatusCode != http.StatusOK {
		t.Fatalf("status=%d", rec.Result().StatusCode)
	}
	var m map[string]interface{}
	if err := json.Unmarshal(rec.Body.Bytes(), &m); err != nil {
		t.Fatalf("响应不是 JSON: %v", err)
	}
	if m["object"] != "list" {
		t.Errorf("object=%v", m["object"])
	}
	data := jsonutil.AsArr(m["data"])
	var ids []string
	for _, d := range data {
		dm := jsonutil.AsObj(d)
		if jsonutil.ObjStr(dm, "object") != "model" {
			t.Errorf("entry object=%v", dm["object"])
		}
		ids = append(ids, jsonutil.ObjStr(dm, "id"))
	}
	if len(ids) != 2 || ids[0] != "gpt-5" || ids[1] != "Fallback" {
		t.Errorf("ids=%v", ids)
	}

	// POST is rejected.
	req2 := httptest.NewRequest(http.MethodPost, "/v1/models", nil)
	req2.RemoteAddr = "127.0.0.1:12345"
	rec2 := httptest.NewRecorder()
	ModelsHandler(rec2, req2)
	if rec2.Result().StatusCode != http.StatusMethodNotAllowed {
		t.Errorf("POST status=%d, want 405", rec2.Result().StatusCode)
	}
}
