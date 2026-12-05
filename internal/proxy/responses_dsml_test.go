package proxy

// responses_dsml_test.go — end-to-end recovery of tool calls that an upstream leaks as DSML text:
// Responses client → translation → main pipeline → mock Anthropic SSE carrying the markup → the
// client must receive a real function_call item and no markup in the message text.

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

const proxyDSMLLeak = "我先查询广州的实时天气和今天的预报。\n\n" +
	"<｜｜DSML｜｜ calls>\n" +
	"<｜｜DSML｜｜ invoke name=\"exec_command\">\n" +
	"<｜｜DSML｜｜ parameter name=\"cmd\" string=\"true\">echo hi</｜｜DSML｜｜ parameter>\n" +
	"<｜｜DSML｜｜ parameter name=\"yield_time_ms\" string=\"false\">30000</｜｜DSML｜｜ parameter>\n" +
	"</｜｜DSML｜｜ invoke>\n" +
	"</｜｜DSML｜｜ calls>"

func dsmlMockSSE(text string) string {
	b, _ := json.Marshal(map[string]interface{}{
		"type": "message_start",
		"message": map[string]interface{}{
			"id": "msg_dsml", "type": "message", "role": "assistant", "model": "deepseek-v4-flash",
			"content": []interface{}{}, "stop_reason": nil,
			"usage": map[string]interface{}{"input_tokens": 20, "output_tokens": 1},
		},
	})
	var sb strings.Builder
	sb.WriteString("event: message_start\ndata: " + string(b) + "\n\n")
	sb.WriteString(`event: content_block_start` + "\n" + `data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}` + "\n\n")
	runes := []rune(text)
	for i := 0; i < len(runes); i += 9 {
		end := i + 9
		if end > len(runes) {
			end = len(runes)
		}
		d, _ := json.Marshal(map[string]interface{}{
			"type": "content_block_delta", "index": 0,
			"delta": map[string]interface{}{"type": "text_delta", "text": string(runes[i:end])},
		})
		sb.WriteString("event: content_block_delta\ndata: " + string(d) + "\n\n")
	}
	sb.WriteString(`event: content_block_stop` + "\n" + `data: {"type":"content_block_stop","index":0}` + "\n\n")
	sb.WriteString(`event: message_delta` + "\n" + `data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":40}}` + "\n\n")
	sb.WriteString(`event: message_stop` + "\n" + `data: {"type":"message_stop"}` + "\n\n")
	return sb.String()
}

func TestResponsesHandlerRecoversDSMLToolCall(t *testing.T) {
	resetStats()
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		io.WriteString(w, dsmlMockSSE(proxyDSMLLeak))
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

	reqBody := `{"model":"gpt-5-codex","stream":true,"input":"广州天气怎样",` +
		`"tools":[{"type":"function","name":"exec_command","description":"run a command",` +
		`"parameters":{"type":"object","properties":{"cmd":{"type":"string"},"yield_time_ms":{"type":"number"}},"required":["cmd"]}}]}`
	resp, err := http.Post(proxy.URL+"/v1/responses", "application/json", strings.NewReader(reqBody))
	if err != nil {
		t.Fatalf("request failed: %v", err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()

	var streamed strings.Builder
	var callItem map[string]interface{}
	finalOutput := []interface{}{}
	for _, block := range strings.Split(string(body), "\n\n") {
		var event, dataLine string
		for _, line := range strings.Split(block, "\n") {
			if strings.HasPrefix(line, "event:") {
				event = strings.TrimSpace(strings.TrimPrefix(line, "event:"))
			} else if strings.HasPrefix(line, "data:") {
				dataLine = strings.TrimSpace(strings.TrimPrefix(line, "data:"))
			}
		}
		if dataLine == "" {
			continue
		}
		var data map[string]interface{}
		if json.Unmarshal([]byte(dataLine), &data) != nil {
			continue
		}
		switch event {
		case "response.output_text.delta":
			streamed.WriteString(data["delta"].(string))
		case "response.output_item.done":
			item := data["item"].(map[string]interface{})
			if item["type"] == "function_call" {
				callItem = item
			}
		case "response.completed":
			finalOutput = data["response"].(map[string]interface{})["output"].([]interface{})
		}
	}

	if got := streamed.String(); strings.Contains(got, "DSML") || got != "我先查询广州的实时天气和今天的预报。\n\n" {
		t.Errorf("streamed text = %q", got)
	}
	if callItem == nil {
		t.Fatal("no function_call item reached the client")
	}
	if callItem["name"] != "exec_command" {
		t.Errorf("call name = %v", callItem["name"])
	}
	args := callItem["arguments"].(string)
	if !strings.Contains(args, `"cmd":"echo hi"`) || !strings.Contains(args, `"yield_time_ms":30000`) {
		t.Errorf("arguments = %q", args)
	}
	if len(finalOutput) != 2 {
		t.Fatalf("final output items = %d, want 2", len(finalOutput))
	}
	if finalOutput[0].(map[string]interface{})["type"] != "message" ||
		finalOutput[1].(map[string]interface{})["type"] != "function_call" {
		t.Errorf("final output types = %v, %v",
			finalOutput[0].(map[string]interface{})["type"], finalOutput[1].(map[string]interface{})["type"])
	}
}
