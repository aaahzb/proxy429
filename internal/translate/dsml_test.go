package translate

// dsml_test.go pins the recovery of DSML tool calls that gateways leak as text: the exact
// envelope observed from DeepSeek's Anthropic layer (double fullwidth pipes, " calls" wrapper),
// the official template shape, chunk boundaries inside markers, and the Responses event order.

import (
	"encoding/json"
	"net/http/httptest"
	"strings"
	"testing"
)

const dsmlLeakedText = "我先查询广州的实时天气和今天的预报。\n\n" +
	"<｜｜DSML｜｜ calls>\n" +
	"<｜｜DSML｜｜ invoke name=\"exec_command\">\n" +
	"<｜｜DSML｜｜ parameter name=\"cmd\" string=\"true\">echo hi</｜｜DSML｜｜ parameter>\n" +
	"<｜｜DSML｜｜ parameter name=\"workdir\" string=\"true\">C:\\Users\\aaahzb</｜｜DSML｜｜ parameter>\n" +
	"<｜｜DSML｜｜ parameter name=\"yield_time_ms\" string=\"false\">30000</｜｜DSML｜｜ parameter>\n" +
	"<｜｜DSML｜｜ parameter name=\"max_output_tokens\" string=\"false\">5000</｜｜DSML｜｜ parameter>\n" +
	"</｜｜DSML｜｜ invoke>\n" +
	"</｜｜DSML｜｜ calls>"

func collectDSMLEvents(evs []dsmlEvent) (string, []dsmlCall) {
	var text strings.Builder
	var calls []dsmlCall
	for _, ev := range evs {
		if ev.kind == dsmlTextEvent {
			text.WriteString(ev.text)
		} else {
			calls = append(calls, ev.call)
		}
	}
	return text.String(), calls
}

func assertExecCommandCall(t *testing.T, call dsmlCall) {
	t.Helper()
	if call.Name != "exec_command" {
		t.Fatalf("call name = %q, want exec_command", call.Name)
	}
	if got := call.Args["cmd"]; got != "echo hi" {
		t.Errorf("cmd = %#v, want \"echo hi\"", got)
	}
	if got := call.Args["workdir"]; got != `C:\Users\aaahzb` {
		t.Errorf("workdir = %#v", got)
	}
	if got, ok := call.Args["yield_time_ms"].(float64); !ok || got != 30000 {
		t.Errorf("yield_time_ms = %#v, want 30000", call.Args["yield_time_ms"])
	}
	if got, ok := call.Args["max_output_tokens"].(float64); !ok || got != 5000 {
		t.Errorf("max_output_tokens = %#v, want 5000", call.Args["max_output_tokens"])
	}
}

func TestDSMLRecoversLeakedEnvelope(t *testing.T) {
	text, calls := collectDSMLEvents(splitDSMLText(dsmlLeakedText))
	if text != "我先查询广州的实时天气和今天的预报。\n\n" {
		t.Errorf("text = %q", text)
	}
	if len(calls) != 1 {
		t.Fatalf("calls = %d, want 1", len(calls))
	}
	assertExecCommandCall(t, calls[0])
}

// TestDSMLScannerChunkBoundaries feeds the same envelope one rune at a time: no marker fragment
// may reach the client, and the call still completes at flush.
func TestDSMLScannerChunkBoundaries(t *testing.T) {
	sc := newDSMLScanner()
	var text strings.Builder
	var calls []dsmlCall
	for _, r := range dsmlLeakedText {
		evs := sc.feed(string(r))
		for _, ev := range evs {
			if ev.kind == dsmlTextEvent {
				text.WriteString(ev.text)
			} else {
				calls = append(calls, ev.call)
			}
		}
	}
	for _, ev := range sc.flush() {
		if ev.kind == dsmlTextEvent {
			text.WriteString(ev.text)
		} else {
			calls = append(calls, ev.call)
		}
	}
	if strings.Contains(text.String(), "DSML") || strings.Contains(text.String(), "exec_command") {
		t.Errorf("markup leaked into text: %q", text.String())
	}
	if text.String() != "我先查询广州的实时天气和今天的预报。\n\n" {
		t.Errorf("text = %q", text.String())
	}
	if len(calls) != 1 {
		t.Fatalf("calls = %d, want 1", len(calls))
	}
	assertExecCommandCall(t, calls[0])
}

func TestDSMLOfficialAndHalfwidthVariants(t *testing.T) {
	official := "前言\n" +
		"<｜DSML｜tool_calls>\n" +
		"<｜DSML｜invoke name=\"shell\">\n" +
		"<｜DSML｜parameter name=\"command\" string=\"true\">ls -la</｜DSML｜parameter>\n" +
		"</｜DSML｜invoke>\n" +
		"</｜DSML｜tool_calls>"
	halfwidth := "前言\n" +
		"<|DSML|function_calls>\n" +
		"<|DSML|invoke name=\"shell\">\n" +
		"<|DSML|parameter name=\"command\" string=\"true\">ls -la</|DSML|parameter>\n" +
		"</|DSML|invoke>\n" +
		"</|DSML|function_calls>"
	for name, src := range map[string]string{"official": official, "halfwidth": halfwidth} {
		text, calls := collectDSMLEvents(splitDSMLText(src))
		if text != "前言\n" {
			t.Errorf("%s: text = %q", name, text)
		}
		if len(calls) != 1 || calls[0].Name != "shell" || calls[0].Args["command"] != "ls -la" {
			t.Errorf("%s: calls = %#v", name, calls)
		}
	}
}

func TestDSMLParallelCallsAndTrailingText(t *testing.T) {
	src := "<｜｜DSML｜｜ calls>" +
		"<｜｜DSML｜｜ invoke name=\"first\"><｜｜DSML｜｜ parameter name=\"x\" string=\"false\">[1,2]</｜｜DSML｜｜ parameter></｜｜DSML｜｜ invoke>" +
		"<｜｜DSML｜｜ invoke name=\"second\"><｜｜DSML｜｜ parameter name=\"ok\" string=\"false\">true</｜｜DSML｜｜ parameter></｜｜DSML｜｜ invoke>" +
		"</｜｜DSML｜｜ calls>尾巴"
	evs := splitDSMLText(src)
	text, calls := collectDSMLEvents(evs)
	if text != "尾巴" {
		t.Errorf("text = %q", text)
	}
	if len(calls) != 2 || calls[0].Name != "first" || calls[1].Name != "second" {
		t.Fatalf("calls = %#v", calls)
	}
	if arr, ok := calls[0].Args["x"].([]interface{}); !ok || len(arr) != 2 {
		t.Errorf("first.x = %#v", calls[0].Args["x"])
	}
	if v, ok := calls[1].Args["ok"].(bool); !ok || !v {
		t.Errorf("second.ok = %#v", calls[1].Args["ok"])
	}
}

func TestDSMLTruncatedEnvelopeRecoversCompleteCall(t *testing.T) {
	src := "<｜｜DSML｜｜ calls>\n" +
		"<｜｜DSML｜｜ invoke name=\"exec_command\">\n" +
		"<｜｜DSML｜｜ parameter name=\"cmd\" string=\"true\">echo hi</｜｜DSML｜｜ parameter>\n" +
		"</｜｜DSML｜｜ invoke>\n" // wrapper close missing
	text, calls := collectDSMLEvents(splitDSMLText(src))
	if text != "" {
		t.Errorf("text = %q, want empty", text)
	}
	if len(calls) != 1 || calls[0].Name != "exec_command" || calls[0].Args["cmd"] != "echo hi" {
		t.Fatalf("calls = %#v", calls)
	}
}

func TestDSMLTruncatedInvokeDropped(t *testing.T) {
	src := "<｜｜DSML｜｜ calls>\n" +
		"<｜｜DSML｜｜ invoke name=\"exec_command\">\n" +
		"<｜｜DSML｜｜ parameter name=\"cmd\" string=\"true\">rm -rf /" // no parameter/invoke/wrapper close
	text, calls := collectDSMLEvents(splitDSMLText(src))
	if text != "" {
		t.Errorf("text = %q, want empty", text)
	}
	if len(calls) != 0 {
		t.Fatalf("truncated invoke must not produce a call: %#v", calls)
	}
}

func TestDSMLPlainTextUnchanged(t *testing.T) {
	cases := []string{
		"compare a < b and c > d",
		"<div class=\"x\">hello</div>",
		"inline <| not a marker",
		"trailing angle <",
		"<｜hmm no marker",
	}
	for _, src := range cases {
		text, calls := collectDSMLEvents(splitDSMLText(src))
		if text != src {
			t.Errorf("text = %q, want %q", text, src)
		}
		if len(calls) != 0 {
			t.Errorf("%q: unexpected calls %#v", src, calls)
		}
	}
}

func TestDSMLBufferedConversion(t *testing.T) {
	msg := map[string]interface{}{
		"id":    "msg_1",
		"model": "deepseek-v4-flash",
		"content": []interface{}{
			map[string]interface{}{"type": "text", "text": dsmlLeakedText},
		},
		"stop_reason": "end_turn",
		"usage":       map[string]interface{}{"input_tokens": 10, "output_tokens": 5},
	}
	obj := anthropicToResponsesObject(msg, "gpt-5-codex", nil, nil, false)
	out := obj["output"].([]interface{})
	if len(out) != 2 {
		t.Fatalf("output items = %d, want 2: %#v", len(out), out)
	}
	msgItem := out[0].(map[string]interface{})
	if msgItem["type"] != "message" {
		t.Fatalf("first item type = %v", msgItem["type"])
	}
	content := msgItem["content"].([]interface{})[0].(map[string]interface{})
	if got := content["text"].(string); strings.Contains(got, "DSML") {
		t.Errorf("markup leaked: %q", got)
	}
	call := out[1].(map[string]interface{})
	if call["type"] != "function_call" || call["name"] != "exec_command" {
		t.Fatalf("second item = %#v", call)
	}
	var args map[string]interface{}
	if err := json.Unmarshal([]byte(call["arguments"].(string)), &args); err != nil {
		t.Fatalf("arguments: %v", err)
	}
	if args["yield_time_ms"].(float64) != 30000 {
		t.Errorf("args = %#v", args)
	}
}

func TestDSMLStreamingEvents(t *testing.T) {
	var sse strings.Builder
	sse.WriteString(`event: message_start` + "\n" +
		`data: {"type":"message_start","message":{"id":"msg_dsml","type":"message","role":"assistant","model":"deepseek-v4-flash","content":[],"stop_reason":null,"usage":{"input_tokens":12,"output_tokens":1}}}` + "\n\n")
	sse.WriteString(`event: content_block_start` + "\n" +
		`data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}` + "\n\n")
	// Split inside markers on purpose: chunk boundaries must not leak fragments.
	runes := []rune(dsmlLeakedText)
	for i := 0; i < len(runes); i += 7 {
		end := i + 7
		if end > len(runes) {
			end = len(runes)
		}
		b, _ := json.Marshal(map[string]interface{}{
			"type": "content_block_delta", "index": 0,
			"delta": map[string]interface{}{"type": "text_delta", "text": string(runes[i:end])},
		})
		sse.WriteString("event: content_block_delta\ndata: " + string(b) + "\n\n")
	}
	sse.WriteString(`event: content_block_stop` + "\n" +
		`data: {"type":"content_block_stop","index":0}` + "\n\n")
	sse.WriteString(`event: message_delta` + "\n" +
		`data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":60}}` + "\n\n")
	sse.WriteString(`event: message_stop` + "\n" +
		`data: {"type":"message_stop"}` + "\n\n")

	rec := httptest.NewRecorder()
	tw := newTranslatingWriter(rec, true, "gpt-5-codex", nil)
	tw.Header().Set("Content-Type", "text/event-stream")
	tw.WriteHeader(200)
	if _, err := tw.Write([]byte(sse.String())); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()

	names, datas := respStreamEvents(t, rec.Body.String())
	assertSeqNumbers(t, names, datas)
	var streamedText strings.Builder
	var callItem map[string]interface{}
	for i, name := range names {
		switch name {
		case "response.output_text.delta":
			streamedText.WriteString(datas[i]["delta"].(string))
		case "response.output_text.done":
			if strings.Contains(datas[i]["text"].(string), "DSML") {
				t.Errorf("markup leaked in output_text.done: %q", datas[i]["text"])
			}
		case "response.output_item.done":
			item := datas[i]["item"].(map[string]interface{})
			if item["type"] == "function_call" {
				callItem = item
			}
		}
	}
	if got := streamedText.String(); strings.Contains(got, "DSML") || got != "我先查询广州的实时天气和今天的预报。\n\n" {
		t.Errorf("streamed text = %q", got)
	}
	if callItem == nil {
		t.Fatal("no function_call item reached the client")
	}
	if callItem["name"] != "exec_command" {
		t.Errorf("call name = %v", callItem["name"])
	}
	if args, _ := callItem["arguments"].(string); !strings.Contains(args, `"yield_time_ms":30000`) {
		t.Errorf("arguments = %q", args)
	}

	final := datas[len(datas)-1]["response"].(map[string]interface{})
	output := final["output"].([]interface{})
	if len(output) != 2 {
		t.Fatalf("final output items = %d, want 2", len(output))
	}
	if output[0].(map[string]interface{})["type"] != "message" || output[1].(map[string]interface{})["type"] != "function_call" {
		t.Errorf("final output types = %v, %v", output[0].(map[string]interface{})["type"], output[1].(map[string]interface{})["type"])
	}
}
