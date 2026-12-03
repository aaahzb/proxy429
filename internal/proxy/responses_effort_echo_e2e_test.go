package proxy

// responses_effort_echo_e2e_test.go — end-to-end coverage of the reasoning echo on the Responses
// listener port: the translated response object carries response.reasoning (client's effort and
// summary), and a route effort pin overrides the echoed effort with what the upstream actually ran.

import (
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"proxy429/internal/config"
	"proxy429/internal/jsonutil"
	"proxy429/internal/translate"
)

func runResponsesEffortEcho(t *testing.T, effort string, clientBody string) (upstream string, resp map[string]interface{}) {
	t.Helper()
	resetStats()
	var got bodyCapture
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		got.set(b)
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		io.WriteString(w, testSSEAllBlocks())
	}))
	defer mock.Close()

	config.Store(&config.Config{
		Upstream:       mock.URL,
		MaxRetries:     0,
		TotalBudgetSec: 10,
		Routes: []config.RouteRule{
			{Pattern: "fable*", URL: mock.URL, Model: "deepseek-flash", Thinking: "adaptive", Effort: effort},
		},
	})
	defer config.Store(&config.Config{})

	proxy := httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler)))
	defer proxy.Close()
	respHTTP, err := http.Post(proxy.URL+"/v1/responses", "application/json", strings.NewReader(clientBody))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	body, _ := io.ReadAll(respHTTP.Body)
	respHTTP.Body.Close()
	var m map[string]interface{}
	if err := json.Unmarshal(body, &m); err != nil {
		t.Fatalf("响应不是 JSON: %v (%s)", err, string(body))
	}
	return got.get(), m
}

// TestResponsesEffortEchoPinnedUpstream: route pin max rewrites the adaptive body and the echoed
// effort reports max (what actually ran) while the client's summary is preserved.
func TestResponsesEffortEchoPinnedUpstream(t *testing.T) {
	upstream, resp := runResponsesEffortEcho(t, "max",
		`{"model":"fable","input":"hi","reasoning":{"effort":"low","summary":"concise"}}`)
	if !strings.Contains(upstream, `"effort":"max"`) || strings.Contains(upstream, `"effort":"low"`) {
		t.Errorf("上游应被 pin 到 max: %s", upstream)
	}
	r := jsonutil.AsObj(resp["reasoning"])
	if jsonutil.ObjStr(r, "effort") != "max" {
		t.Errorf("reasoning.effort=%q, want pin 后的 max（实际生效级别）: %v", jsonutil.ObjStr(r, "effort"), resp["reasoning"])
	}
	if jsonutil.ObjStr(r, "summary") != "concise" {
		t.Errorf("reasoning.summary 应原样回传: %v", resp["reasoning"])
	}
}

// TestResponsesEffortEchoPinnedAlreadyAtLevel: the client's xhigh translates to max by itself, so the
// pin finds the body already at its level and does not rewrite it. The echo must still report max (the
// applied wire level) — otherwise xhigh and high selections would echo different levels for the same
// upstream effort.
func TestResponsesEffortEchoPinnedAlreadyAtLevel(t *testing.T) {
	upstream, resp := runResponsesEffortEcho(t, "max",
		`{"model":"fable","input":"hi","reasoning":{"effort":"xhigh"}}`)
	if !strings.Contains(upstream, `"effort":"max"`) || strings.Contains(upstream, `"effort":"xhigh"`) {
		t.Errorf("上游应为 xhigh→max: %s", upstream)
	}
	r := jsonutil.AsObj(resp["reasoning"])
	if jsonutil.ObjStr(r, "effort") != "max" {
		t.Errorf("reasoning.effort=%q, want 实际生效的 max（pin 未改写但级别已达成）: %v", jsonutil.ObjStr(r, "effort"), resp["reasoning"])
	}
}

// TestResponsesEffortEchoNoPin: no route pin → the echo stays exactly what the client asked.
func TestResponsesEffortEchoNoPin(t *testing.T) {
	upstream, resp := runResponsesEffortEcho(t, "",
		`{"model":"fable","input":"hi","reasoning":{"effort":"xhigh"}}`)
	if !strings.Contains(upstream, `"effort":"max"`) { // xhigh maps to max for adaptive models
		t.Errorf("上游应收到 xhigh→max 的 adaptive effort: %s", upstream)
	}
	r := jsonutil.AsObj(resp["reasoning"])
	if jsonutil.ObjStr(r, "effort") != "xhigh" {
		t.Errorf("无 pin 时 reasoning.effort=%q, want 客户端所发 xhigh", jsonutil.ObjStr(r, "effort"))
	}
	if _, ok := r["summary"]; ok {
		t.Errorf("客户端没发 summary，echo 不应凭空补: %v", resp["reasoning"])
	}
}

// TestResponsesEffortEchoAbsent: no client reasoning and no pin → no reasoning field at all
// (clients that never asked keep the exact previous response shape).
func TestResponsesEffortEchoAbsent(t *testing.T) {
	_, resp := runResponsesEffortEcho(t, "",
		`{"model":"fable","input":"hi"}`)
	if _, ok := resp["reasoning"]; ok {
		t.Errorf("未请求 reasoning 且无 pin 时不应出现 reasoning 字段: %v", resp["reasoning"])
	}
}

// TestResponsesEffortEchoClearedByThinkingOffFallback: a tool continuation without a replayable
// signed thinking block arms the one-shot thinking-off fallback. The first attempt runs the pinned
// adaptive body (echo max); the 400 rejection retries thinking-off. The echo must lose its effort
// with the badge — claiming max would misreport what the retry actually ran — while the client's
// summary configuration stays echoed.
func TestResponsesEffortEchoClearedByThinkingOffFallback(t *testing.T) {
	resetStats()
	calls := 0
	var firstBody, secondBody map[string]interface{}
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		var m map[string]interface{}
		_ = json.Unmarshal(b, &m)
		calls++
		if calls == 1 {
			firstBody = m
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(http.StatusBadRequest)
			io.WriteString(w, `{"type":"error","error":{"type":"invalid_request_error","message":"thinking is not allowed without signed history"}}`)
			return
		}
		secondBody = m
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		io.WriteString(w, testSSEAllBlocks())
	}))
	defer mock.Close()

	config.Store(&config.Config{
		Upstream:       mock.URL,
		MaxRetries:     0,
		TotalBudgetSec: 10,
		Routes: []config.RouteRule{
			{Pattern: "fable*", URL: mock.URL, Model: "deepseek-flash", Thinking: "adaptive", Effort: "max"},
		},
	})
	defer config.Store(&config.Config{})

	proxy := httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler)))
	defer proxy.Close()
	clientBody := `{"model":"fable","input":[
		{"type":"message","role":"user","content":"查天气"},
		{"type":"function_call","call_id":"c1","name":"get_weather","arguments":"{\"city\":\"北京\"}"},
		{"type":"function_call_output","call_id":"c1","output":"晴"}
	],"reasoning":{"effort":"high","summary":"concise"}}`
	respHTTP, err := http.Post(proxy.URL+"/v1/responses", "application/json", strings.NewReader(clientBody))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	body, _ := io.ReadAll(respHTTP.Body)
	respHTTP.Body.Close()

	if calls != 2 {
		t.Fatalf("上游请求数=%d, want 2（400 后兜底重试一次）", calls)
	}
	if jsonutil.ObjStr(jsonutil.AsObj(firstBody["output_config"]), "effort") != "max" {
		t.Errorf("首次上游应为 pin 后的 max（回显此时为 max）: %v", firstBody["output_config"])
	}
	if jsonutil.ObjStr(jsonutil.AsObj(secondBody["thinking"]), "type") != "disabled" || secondBody["output_config"] != nil {
		t.Errorf("兜底重发应为 thinking-off 且无 output_config: %v", secondBody)
	}
	if respHTTP.StatusCode != 200 {
		t.Fatalf("客户端状态=%d, want 200: %s", respHTTP.StatusCode, body)
	}
	var resp map[string]interface{}
	if err := json.Unmarshal(body, &resp); err != nil {
		t.Fatalf("响应不是 JSON: %v (%s)", err, body)
	}
	r := jsonutil.AsObj(resp["reasoning"])
	if _, ok := r["effort"]; ok {
		t.Errorf("兜底转 thinking-off 后 reasoning.effort 不应残留: %v", resp["reasoning"])
	}
	if jsonutil.ObjStr(r, "summary") != "concise" {
		t.Errorf("reasoning.summary 应保留: %v", resp["reasoning"])
	}
}
