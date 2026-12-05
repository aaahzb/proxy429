package proxy

// responses_additional_tools_test.go — end-to-end for Codex's deferred-tool container: tool
// declarations inside an additional_tools developer input item must reach the Anthropic upstream
// (and the registry) exactly like top-level tools, including namespace custom children.

import (
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"proxy429/internal/config"
	"proxy429/internal/translate"
)

func additionalToolsRequest() string {
	return `{"model":"gpt-6.2-sol","stream":true,"input":[` +
		`{"type":"additional_tools","role":"developer","tools":[` +
		`{"type":"namespace","name":"functions","description":"","tools":[` +
		`{"type":"custom","name":"exec","description":"run js","format":{"type":"grammar"}}]},` +
		`{"type":"namespace","name":"clock","description":"","tools":[` +
		`{"type":"function","name":"sleep","parameters":{"type":"object","properties":{"duration_ms":{"type":"number"}},"required":["duration_ms"]}}]}` +
		`]},` +
		`{"type":"message","role":"user","content":[{"type":"input_text","text":"睡 1 毫秒然后回复 OK"}]}` +
		`]}`
}

func additionalToolsMockSSE() string {
	return "event: message_start\ndata: " + mustJSON(map[string]interface{}{
		"type": "message_start",
		"message": map[string]interface{}{
			"id": "msg_addtools", "type": "message", "role": "assistant", "model": "deepseek-v4-flash",
			"content": []interface{}{}, "stop_reason": nil,
			"usage": map[string]interface{}{"input_tokens": 20, "output_tokens": 1},
		},
	}) + "\n\n" +
		`event: content_block_start` + "\n" +
		`data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_sleep","name":"clock__sleep","input":{}}}` + "\n\n" +
		`event: content_block_delta` + "\n" +
		`data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"duration_ms\":1}"}}` + "\n\n" +
		`event: content_block_stop` + "\n" + `data: {"type":"content_block_stop","index":0}` + "\n\n" +
		`event: message_delta` + "\n" +
		`data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":12}}` + "\n\n" +
		`event: message_stop` + "\n" + `data: {"type":"message_stop"}` + "\n\n"
}

func mustJSON(v interface{}) string {
	b, _ := json.Marshal(v)
	return string(b)
}

func TestResponsesHandlerTranslatesAdditionalTools(t *testing.T) {
	resetStats()
	var upstreamTools []string
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		var body map[string]interface{}
		_ = json.Unmarshal(b, &body)
		upstreamTools = nil
		toolsRaw, _ := body["tools"].([]interface{})
		for _, raw := range toolsRaw {
			if m, ok := raw.(map[string]interface{}); ok {
				if name, _ := m["name"].(string); name != "" {
					upstreamTools = append(upstreamTools, name)
				}
			}
		}
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		io.WriteString(w, additionalToolsMockSSE())
	}))
	defer mock.Close()

	config.Store(&config.Config{
		Upstream:       mock.URL,
		MaxRetries:     0,
		TotalBudgetSec: 10,
		Routes: []config.RouteRule{
			{Pattern: "*", URL: mock.URL, Model: "deepseek-flash"},
		},
	})

	proxy := httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler)))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/responses", "application/json", strings.NewReader(additionalToolsRequest()))
	if err != nil {
		t.Fatalf("request failed: %v", err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()

	joined := strings.Join(upstreamTools, ",")
	for _, want := range []string{"functions__exec", "clock__sleep"} {
		if !strings.Contains(joined, want) {
			t.Errorf("upstream tools = %v, missing %s", upstreamTools, want)
		}
	}

	var callItem map[string]interface{}
	for _, block := range strings.Split(string(body), "\n\n") {
		var event, dataLine string
		for _, line := range strings.Split(block, "\n") {
			if strings.HasPrefix(line, "event:") {
				event = strings.TrimSpace(strings.TrimPrefix(line, "event:"))
			} else if strings.HasPrefix(line, "data:") {
				dataLine = strings.TrimSpace(strings.TrimPrefix(line, "data:"))
			}
		}
		if event != "response.output_item.done" || dataLine == "" {
			continue
		}
		var data map[string]interface{}
		if json.Unmarshal([]byte(dataLine), &data) != nil {
			continue
		}
		if item, ok := data["item"].(map[string]interface{}); ok && item["type"] == "function_call" {
			callItem = item
		}
	}
	if callItem == nil {
		t.Fatal("no function_call item reached the client")
	}
	if callItem["name"] != "sleep" || callItem["namespace"] != "clock" {
		t.Errorf("call item = %#v", callItem)
	}
}
