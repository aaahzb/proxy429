package translate

// responses_effort_echo_test.go — the translated response object echoes the request's reasoning
// configuration (effort/summary). Grok Build reads response.reasoning.effort back as each
// assistant item's per-turn effort; without the echo its conversation shows no effort at all.
// The route effort pin may override the echoed effort with the level actually applied upstream.

import (
	"encoding/json"
	"net/http/httptest"
	"strings"
	"testing"

	"proxy429/internal/jsonutil"
)

// effortEchoSSE is a minimal Anthropic SSE stream (no thinking, one text block) sufficient to
// drive the state machine to response.completed.
const effortEchoSSE = "" +
	`event: message_start` + "\n" +
	`data: {"type":"message_start","message":{"id":"msg_e1","type":"message","role":"assistant","model":"deepseek-v4-flash","content":[],"stop_reason":null,"usage":{"input_tokens":5,"output_tokens":1}}}` + "\n\n" +
	`event: content_block_start` + "\n" +
	`data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}` + "\n\n" +
	`data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}` + "\n\n" +
	`event: content_block_stop` + "\n" +
	`data: {"type":"content_block_stop","index":0}` + "\n\n" +
	`event: message_delta` + "\n" +
	`data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}` + "\n\n" +
	`event: message_stop` + "\n" +
	`data: {"type":"message_stop"}` + "\n\n"

func TestReasoningEchoStreaming(t *testing.T) {
	rec := httptest.NewRecorder()
	tw := newTranslatingWriter(rec, true, "fable", nil)
	tw.SetReasoningEcho(map[string]interface{}{"effort": "xhigh", "summary": "concise"})
	tw.Header().Set("Content-Type", "text/event-stream")
	tw.WriteHeader(200)
	if _, err := tw.Write([]byte(effortEchoSSE)); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()

	body := rec.Body.String()
	want := `"reasoning":{"effort":"xhigh","summary":"concise"}`
	if n := strings.Count(body, want); n < 2 {
		t.Errorf("response.created/completed 都应回传 reasoning（命中 %d 次）:\n%s", n, body)
	}
	for _, ev := range []string{"response.created", "response.completed"} {
		i := strings.Index(body, "event: "+ev)
		if i < 0 {
			t.Fatalf("缺 %s 事件", ev)
		}
		j := strings.Index(body[i:], "\n\n")
		if j < 0 {
			j = len(body) - i
		}
		if !strings.Contains(body[i:i+j], `"reasoning"`) {
			t.Errorf("%s 未携带 reasoning: %s", ev, body[i:i+j])
		}
	}
}

func TestReasoningEffortOverride(t *testing.T) {
	rec := httptest.NewRecorder()
	tw := newTranslatingWriter(rec, true, "fable", nil)
	tw.SetReasoningEcho(map[string]interface{}{"effort": "low", "summary": "concise"})
	tw.SetReasoningEffort("max") // route pin actually applied upstream
	tw.Header().Set("Content-Type", "text/event-stream")
	tw.WriteHeader(200)
	if _, err := tw.Write([]byte(effortEchoSSE)); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()

	body := rec.Body.String()
	if strings.Contains(body, `"effort":"low"`) {
		t.Errorf("客户端 effort 应被实际生效的 pin 覆盖:\n%s", body)
	}
	if n := strings.Count(body, `"reasoning":{"effort":"max","summary":"concise"}`); n < 2 {
		t.Errorf("created/completed 都应回传 pin 后的 effort=max（命中 %d 次）:\n%s", n, body)
	}
}

func TestReasoningEffortOverrideCreatesEcho(t *testing.T) {
	// Client sent no reasoning at all; the pin still makes the upstream run a level — the echo
	// announces it so per-turn effort stays visible.
	rec := httptest.NewRecorder()
	tw := newTranslatingWriter(rec, true, "fable", nil)
	tw.SetReasoningEffort("max")
	tw.Header().Set("Content-Type", "text/event-stream")
	tw.WriteHeader(200)
	if _, err := tw.Write([]byte(effortEchoSSE)); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()
	if !strings.Contains(rec.Body.String(), `"reasoning":{"effort":"max"}`) {
		t.Errorf("无客户端 reasoning 时 pin 应单独建立 echo:\n%s", rec.Body.String())
	}
}

func TestReasoningEchoNonStream(t *testing.T) {
	rec := httptest.NewRecorder()
	tw := newTranslatingWriter(rec, false, "fable", nil)
	tw.SetReasoningEcho(map[string]interface{}{"effort": "high", "summary": "auto"})
	tw.Header().Set("Content-Type", "text/event-stream")
	tw.WriteHeader(200)
	if _, err := tw.Write([]byte(effortEchoSSE)); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()

	var m map[string]interface{}
	if err := json.Unmarshal(rec.Body.Bytes(), &m); err != nil {
		t.Fatalf("非流式响应不是 JSON: %v", err)
	}
	r := jsonutil.AsObj(m["reasoning"])
	if jsonutil.ObjStr(r, "effort") != "high" || jsonutil.ObjStr(r, "summary") != "auto" {
		t.Errorf("非流式响应缺 reasoning echo: %v", m["reasoning"])
	}
}

func TestReasoningEchoBufferedJSON(t *testing.T) {
	// Upstream answers a stream:true request with one-shot JSON; the back-filled event sequence
	// must carry the echo on both created and completed.
	anthJSON := `{"id":"msg_b1","type":"message","role":"assistant","model":"deepseek-v4-flash","stop_reason":"end_turn","content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":3,"output_tokens":1}}`
	rec := httptest.NewRecorder()
	tw := newTranslatingWriter(rec, true, "fable", nil)
	tw.SetReasoningEcho(map[string]interface{}{"effort": "medium"})
	tw.Header().Set("Content-Type", "application/json")
	tw.WriteHeader(200)
	if _, err := tw.Write([]byte(anthJSON)); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()

	body := rec.Body.String()
	if n := strings.Count(body, `"reasoning":{"effort":"medium"}`); n < 2 {
		t.Errorf("缓冲回填的 created/completed 都应携带 reasoning（命中 %d 次）:\n%s", n, body)
	}
}

func TestResponsesReasoningEchoFiltering(t *testing.T) {
	cases := []struct {
		name string
		body map[string]interface{}
		want map[string]interface{}
	}{
		{"absent", map[string]interface{}{}, nil},
		{"null", map[string]interface{}{"reasoning": nil}, nil},
		{"empty object", map[string]interface{}{"reasoning": map[string]interface{}{}}, nil},
		{"non-string effort", map[string]interface{}{"reasoning": map[string]interface{}{"effort": 3}}, nil},
		{"effort only", map[string]interface{}{"reasoning": map[string]interface{}{"effort": "max"}}, map[string]interface{}{"effort": "max"}},
		{
			"both fields",
			map[string]interface{}{"reasoning": map[string]interface{}{"effort": "xhigh", "summary": "concise", "unknown": "dropped"}},
			map[string]interface{}{"effort": "xhigh", "summary": "concise"},
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got := responsesReasoningEcho(tc.body)
			if tc.want == nil {
				if got != nil {
					t.Fatalf("want nil, got %v", got)
				}
				return
			}
			if len(got) != len(tc.want) {
				t.Fatalf("got %v, want %v", got, tc.want)
			}
			for k, v := range tc.want {
				if got[k] != v {
					t.Errorf("%s=%v, want %v", k, got[k], v)
				}
			}
		})
	}
}
