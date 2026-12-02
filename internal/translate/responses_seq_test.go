package translate

// responses_seq_test.go — the Responses stream contract toward strict clients: every synthesized
// event carries sequence_number, starting at 0 and increasing by exactly 1 per event, and the
// terminal response.failed's error object is shaped as the spec's ErrorObject ({code, message}).
// Grok Build's serde types (the pinned async-openai fork) require all of these.

import (
	"encoding/json"
	"net/http/httptest"
	"strings"
	"testing"

	"proxy429/internal/jsonutil"
)

// respStreamEvents parses a translated SSE body into event names + data maps (comment/ping
// lines skipped).
func respStreamEvents(t *testing.T, body string) ([]string, []map[string]interface{}) {
	t.Helper()
	var names []string
	var datas []map[string]interface{}
	for _, block := range strings.Split(body, "\n\n") {
		block = strings.TrimSpace(block)
		if block == "" || strings.HasPrefix(block, ":") {
			continue
		}
		var name, dataLine string
		for _, line := range strings.Split(block, "\n") {
			if strings.HasPrefix(line, "event:") {
				name = strings.TrimSpace(line[len("event:"):])
			} else if strings.HasPrefix(line, "data:") {
				dataLine = strings.TrimPrefix(line[len("data:"):], " ")
			}
		}
		if dataLine == "" {
			continue
		}
		var data map[string]interface{}
		if err := json.Unmarshal([]byte(dataLine), &data); err != nil {
			t.Fatalf("事件 %q 的 data 不是 JSON: %v（%s）", name, err, dataLine)
		}
		names = append(names, name)
		datas = append(datas, data)
	}
	return names, datas
}

// assertSeqNumbers requires every event to carry sequence_number == its index (0..N-1).
func assertSeqNumbers(t *testing.T, names []string, datas []map[string]interface{}) {
	t.Helper()
	if len(datas) == 0 {
		t.Fatalf("没有解析到任何事件")
	}
	for i, data := range datas {
		v, ok := data["sequence_number"]
		if !ok {
			t.Fatalf("事件 #%d %q 缺 sequence_number: %v", i, names[i], data)
		}
		if n := jsonutil.ToInt64(v); n != int64(i) {
			t.Fatalf("事件 #%d %q sequence_number=%d, want %d", i, names[i], n, i)
		}
	}
}

// TestResponsesStreamSequenceNumbers: live SSE translation numbers every event 0..N-1 without
// disturbing the lifecycle order.
func TestResponsesStreamSequenceNumbers(t *testing.T) {
	rec := httptest.NewRecorder()
	tw := newTranslatingWriter(rec, true, "gpt-5-codex", nil)
	tw.Header().Set("Content-Type", "text/event-stream")
	tw.WriteHeader(200)
	if _, err := tw.Write([]byte(testSSEAllBlocks())); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()

	names, datas := respStreamEvents(t, rec.Body.String())
	assertSeqNumbers(t, names, datas)
	if names[0] != "response.created" || names[len(names)-1] != "response.completed" {
		t.Errorf("事件顺序被破坏: first=%q last=%q", names[0], names[len(names)-1])
	}
}

// TestResponsesStreamSequenceNumbersInterrupted: a stream cut midway gets its synthetic
// response.failed numbered as well.
func TestResponsesStreamSequenceNumbersInterrupted(t *testing.T) {
	rec := httptest.NewRecorder()
	tw := newTranslatingWriter(rec, true, "gpt-5-codex", nil)
	tw.Header().Set("Content-Type", "text/event-stream")
	tw.WriteHeader(200)
	// message_start only, no message_stop → finish() synthesizes response.failed
	if _, err := tw.Write([]byte("event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"m\",\"usage\":{}}}\n\n")); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()

	names, datas := respStreamEvents(t, rec.Body.String())
	assertSeqNumbers(t, names, datas)
	if names[len(names)-1] != "response.failed" {
		t.Errorf("末事件=%q, want response.failed", names[len(names)-1])
	}
}

// TestResponsesStreamFailedErrorObject: the synthetic response.failed carries its error as the
// Responses spec's ErrorObject ({code, message}). Grok Build's serde requires both fields; a
// missing code makes the terminal failure event itself unparseable.
func TestResponsesStreamFailedErrorObject(t *testing.T) {
	rec := httptest.NewRecorder()
	tw := newTranslatingWriter(rec, true, "gpt-5-codex", nil)
	tw.Header().Set("Content-Type", "text/event-stream")
	tw.WriteHeader(200)
	// Upstream error event mid-stream → handleError synthesizes response.failed.
	sse := "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"m\",\"usage\":{}}}\n\n" +
		"event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n"
	if _, err := tw.Write([]byte(sse)); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()

	names, datas := respStreamEvents(t, rec.Body.String())
	assertSeqNumbers(t, names, datas)
	if last := names[len(names)-1]; last != "response.failed" {
		t.Fatalf("末事件=%q, want response.failed", last)
	}
	resp := jsonutil.AsObj(datas[len(datas)-1]["response"])
	if jsonutil.ObjStr(resp, "status") != "failed" {
		t.Fatalf("failed response.status=%q, want failed", jsonutil.ObjStr(resp, "status"))
	}
	errObj := jsonutil.AsObj(resp["error"])
	if errObj == nil {
		t.Fatalf("response.error 缺失")
	}
	if code := jsonutil.ObjStr(errObj, "code"); code != "overloaded_error" {
		t.Errorf("error.code=%q, want overloaded_error（严格客户端要求 code 必填）", code)
	}
	if msg := jsonutil.ObjStr(errObj, "message"); msg != "Overloaded" {
		t.Errorf("error.message=%q, want Overloaded", msg)
	}
}

// TestResponsesStreamSequenceNumbersBackfill: a streaming client whose upstream answered with
// one-shot JSON gets the canonical backfilled event sequence, numbered from 0 as well.
func TestResponsesStreamSequenceNumbersBackfill(t *testing.T) {
	rec := httptest.NewRecorder()
	tw := newTranslatingWriter(rec, true, "gpt-5-codex", nil)
	tw.Header().Set("Content-Type", "application/json")
	tw.WriteHeader(200)
	oneShot := `{"id":"msg_1","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"hi"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":2}}`
	if _, err := tw.Write([]byte(oneShot)); err != nil {
		t.Fatalf("Write: %v", err)
	}
	tw.finish()

	names, datas := respStreamEvents(t, rec.Body.String())
	assertSeqNumbers(t, names, datas)
	for _, want := range []string{"response.created", "response.output_item.added", "response.output_item.done", "response.completed"} {
		found := false
		for _, n := range names {
			if n == want {
				found = true
			}
		}
		if !found {
			t.Errorf("回填事件流缺 %q: %v", want, names)
		}
	}
}
