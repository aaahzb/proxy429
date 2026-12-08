package proxy

import (
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"proxy429/internal/config"
	"proxy429/internal/logview"
	"proxy429/internal/recorder"
	"proxy429/internal/translate"
	"strings"
	"testing"
	"time"
)

// The empty-search guard's Responses-port half: Grok Build's structural search sub-request and Codex's
// /alpha/search turn both receive a one-shot Responses object, so the translator swaps that object's
// output before any client byte leaves the proxy. These tests drive the real listeners end to end.

const searchGuardResponsesFabricated = "FABRICATED_ANSWER_MUST_NOT_REACH_THE_CLIENT"

// runResponsesGuardLane posts one Responses body through the real Responses listener against a route whose
// upstream answers with upstreamBody, returning the client-visible body and the recent-flights JSON.
func runResponsesGuardLane(t *testing.T, cfg *config.Config, clientBody, upstreamBody string) (string, string) {
	t.Helper()
	resetStats()
	recorder.FinishedMu.Lock()
	oldFinished := recorder.Finished
	recorder.Finished = nil
	recorder.FinishedMu.Unlock()
	defer func() {
		recorder.FinishedMu.Lock()
		recorder.Finished = oldFinished
		recorder.FinishedMu.Unlock()
	}()
	oldCfg := config.Current()
	defer config.Store(oldCfg)

	upstreamSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = io.ReadAll(r.Body)
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(http.StatusOK)
		_, _ = io.WriteString(w, upstreamBody)
	}))
	defer upstreamSrv.Close()
	cfg.Upstream = upstreamSrv.URL
	for i := range cfg.Routes {
		cfg.Routes[i].URL = upstreamSrv.URL
	}
	config.Store(cfg)

	proxy := httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler)))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/responses", "application/json", strings.NewReader(clientBody))
	if err != nil {
		t.Fatalf("request failed: %v", err)
	}
	out, _ := io.ReadAll(resp.Body)
	resp.Body.Close()

	deadline := time.Now().Add(5 * time.Second)
	for {
		recorder.FinishedMu.Lock()
		archived := len(recorder.Finished)
		recorder.FinishedMu.Unlock()
		if archived >= 1 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("the stream was never archived")
		}
		time.Sleep(20 * time.Millisecond)
	}
	rec := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodGet, logview.RecentFlightsPath, nil)
	req.RemoteAddr = "127.0.0.1:1" // The console handlers gate on a local peer
	logview.RecentFlightsHandler(rec, req)
	return string(out), rec.Body.String()
}

// searchGuardResponsesRoute is the Grok Build search route with the guard enabled.
func searchGuardResponsesRoute() *config.Config {
	on := true
	return &config.Config{
		MaxRetries:     0,
		TotalBudgetSec: 10,
		Routes: []config.RouteRule{{
			Pattern: "grok*", Model: "deepseek-flash", NoBullshitOnEmptyStandaloneSearch: &on,
		}},
	}
}

// TestResponsesSearchGuardReplacesEmptyGrokSearch locks the Grok Build half: a structural standalone search
// whose upstream ran web_search and got nothing back has its fabricated answer replaced by the fixed text,
// while the response skeleton keeps the real upstream usage.
func TestResponsesSearchGuardReplacesEmptyGrokSearch(t *testing.T) {
	out, recent := runResponsesGuardLane(t, searchGuardResponsesRoute(), grokSearchReq,
		searchGuardUpstreamSSE(`[]`, searchGuardResponsesFabricated))

	var resp map[string]interface{}
	if err := json.Unmarshal([]byte(out), &resp); err != nil {
		t.Fatalf("client body is not one Responses object: %v (%s)", err, out)
	}
	if text := responsesOutputText(resp); text != searchGuardFixedText {
		t.Errorf("client answer = %q, want the fixed no-results text", text)
	}
	if strings.Contains(out, searchGuardResponsesFabricated) {
		t.Errorf("the fabricated answer must never reach the client: %s", out)
	}
	if strings.Contains(out, "web_search_call") {
		t.Errorf("the discarded search items must not survive: %s", out)
	}
	if resp["status"] != "completed" {
		t.Errorf("status = %v, want completed", resp["status"])
	}
	usage, _ := resp["usage"].(map[string]interface{})
	if out, _ := usage["output_tokens"].(float64); int(out) != 321 {
		t.Errorf("the real upstream cost must ride along (output_tokens=321), got %v", resp["usage"])
	}
	if !strings.Contains(recent, `"searchGuard":true`) {
		t.Errorf("recent flight should carry the empty-search badge: %s", recent)
	}
}

// TestResponsesSearchGuardKeepsRealResults pins the non-empty side: a search that produced a source passes
// through untouched.
func TestResponsesSearchGuardKeepsRealResults(t *testing.T) {
	sources := `[{"type":"web_search_result","url":"https://example.com/a","title":"真实结果"}]`
	out, recent := runResponsesGuardLane(t, searchGuardResponsesRoute(), grokSearchReq,
		searchGuardUpstreamSSE(sources, "REAL_SEARCH_ANSWER"))

	if !strings.Contains(out, "REAL_SEARCH_ANSWER") || strings.Contains(out, searchGuardFixedText) {
		t.Errorf("a source-bearing search must pass through unchanged: %s", out)
	}
	if strings.Contains(recent, `"searchGuard":true`) {
		t.Errorf("no badge for a search that found something: %s", recent)
	}
}

// TestResponsesSearchGuardNeedsSearchEvidence is the safety boundary: an upstream that never ran the search
// tool (an ordinary answer, however it looks) is not an empty search, so it passes through even on an armed
// route. Without this, a route-level mistake would silently replace real answers.
func TestResponsesSearchGuardNeedsSearchEvidence(t *testing.T) {
	noSearch := "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_x\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n" +
		"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n" +
		"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"没有调用搜索的直接回答\"}}\n\n" +
		"event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n" +
		"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":9}}\n\n" +
		"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
	out, _ := runResponsesGuardLane(t, searchGuardResponsesRoute(), grokSearchReq, noSearch)
	if !strings.Contains(out, "没有调用搜索的直接回答") || strings.Contains(out, searchGuardFixedText) {
		t.Errorf("a response with no search evidence must pass through: %s", out)
	}
}

// TestResponsesSearchGuardIgnoresOrdinaryTurn locks the detection boundary the config option depends on: a
// normal Codex turn on a guarded route shares the port and even declares web_search, but it is not a
// standalone search, so nothing is armed and its answer survives.
func TestResponsesSearchGuardIgnoresOrdinaryTurn(t *testing.T) {
	const codexTurn = `{"model":"grok-4.6","input":[{"type":"message","role":"user","content":"hi"}],"tools":[{"type":"web_search"},{"type":"function","name":"shell","parameters":{"type":"object","properties":{}}}],"reasoning":{"effort":"high"}}`
	out, recent := runResponsesGuardLane(t, searchGuardResponsesRoute(), codexTurn,
		searchGuardUpstreamSSE(`[]`, searchGuardResponsesFabricated))

	if !strings.Contains(out, searchGuardResponsesFabricated) || strings.Contains(out, searchGuardFixedText) {
		t.Errorf("an ordinary conversation turn must never be rewritten: %s", out)
	}
	if strings.Contains(recent, `"searchGuard":true`) {
		t.Errorf("an ordinary turn should not be badged: %s", recent)
	}
}

// TestResponsesSearchGuardOffByDefault pins the opt-in contract.
func TestResponsesSearchGuardOffByDefault(t *testing.T) {
	off := &config.Config{
		MaxRetries:     0,
		TotalBudgetSec: 10,
		Routes:         []config.RouteRule{{Pattern: "grok*", Model: "deepseek-flash"}},
	}
	out, _ := runResponsesGuardLane(t, off, grokSearchReq,
		searchGuardUpstreamSSE(`[]`, searchGuardResponsesFabricated))
	if !strings.Contains(out, searchGuardResponsesFabricated) {
		t.Errorf("unconfigured route must not replace anything: %s", out)
	}
}

// TestResponsesSearchGuardSkipsStreamingClient documents the lane's limit: a streaming client's deltas are
// already on the wire when the verdict lands, so a streaming standalone search passes through.
func TestResponsesSearchGuardSkipsStreamingClient(t *testing.T) {
	streamingGrok := `{"input":"广州天气","model":"grok-search","stream":true,"tools":[{"type":"web_search"}]}`
	out, _ := runResponsesGuardLane(t, searchGuardResponsesRoute(), streamingGrok,
		searchGuardUpstreamSSE(`[]`, searchGuardResponsesFabricated))
	if !strings.Contains(out, searchGuardResponsesFabricated) {
		t.Errorf("a streaming client keeps its live stream: %s", out)
	}
}

// runAlphaGuardLane posts one Codex SearchRequest through the real /alpha/search endpoint against a route
// whose upstream answers with upstreamBody. wantFlight=false skips the archive wait for requests that never
// reach a model (pure direct commands).
func runAlphaGuardLane(t *testing.T, cfg *config.Config, clientBody, upstreamBody string, wantFlight bool) (string, string) {
	t.Helper()
	resetStats()
	recorder.FinishedMu.Lock()
	oldFinished := recorder.Finished
	recorder.Finished = nil
	recorder.FinishedMu.Unlock()
	defer func() {
		recorder.FinishedMu.Lock()
		recorder.Finished = oldFinished
		recorder.FinishedMu.Unlock()
	}()
	oldCfg := config.Current()
	defer config.Store(oldCfg)

	upstreamSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = io.ReadAll(r.Body)
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(http.StatusOK)
		_, _ = io.WriteString(w, upstreamBody)
	}))
	defer upstreamSrv.Close()
	cfg.Upstream = upstreamSrv.URL
	for i := range cfg.Routes {
		cfg.Routes[i].URL = upstreamSrv.URL
	}
	config.Store(cfg)

	proxy := httptest.NewServer(http.HandlerFunc(translate.AlphaSearchHandler(handler)))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/alpha/search", "application/json", strings.NewReader(clientBody))
	if err != nil {
		t.Fatalf("request failed: %v", err)
	}
	out, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	if !wantFlight {
		return string(out), ""
	}

	deadline := time.Now().Add(5 * time.Second)
	for {
		recorder.FinishedMu.Lock()
		archived := len(recorder.Finished)
		recorder.FinishedMu.Unlock()
		if archived >= 1 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("the inner search turn was never archived")
		}
		time.Sleep(20 * time.Millisecond)
	}
	rec := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodGet, logview.RecentFlightsPath, nil)
	req.RemoteAddr = "127.0.0.1:1" // The console handlers gate on a local peer
	logview.RecentFlightsHandler(rec, req)
	return string(out), rec.Body.String()
}

// searchGuardAlphaRoute is the Codex search route with the guard enabled.
func searchGuardAlphaRoute() *config.Config {
	on := true
	return &config.Config{
		MaxRetries:     0,
		TotalBudgetSec: 10,
		Routes: []config.RouteRule{{
			Pattern: "gpt-5*", Model: "deepseek-flash", NoBullshitOnEmptyStandaloneSearch: &on,
		}},
	}
}

// TestCodexAlphaSearchGuardReplacesEmptySearch locks the Codex half: the SearchRequest's internal turn is a
// standalone search by construction, so an empty search turns the tool output into the fixed no-results text
// and leaves Codex with an empty source list to retry from.
func TestCodexAlphaSearchGuardReplacesEmptySearch(t *testing.T) {
	out, recent := runAlphaGuardLane(t, searchGuardAlphaRoute(), alphaSearchReqWithHistory,
		searchGuardUpstreamSSE(`[]`, searchGuardResponsesFabricated), true)

	var sr struct {
		Output  string                   `json:"output"`
		Results []map[string]interface{} `json:"results"`
	}
	if err := json.Unmarshal([]byte(out), &sr); err != nil {
		t.Fatalf("client body is not a SearchResponse: %v (%s)", err, out)
	}
	if sr.Output != searchGuardFixedText {
		t.Errorf("tool output = %q, want the fixed no-results text", sr.Output)
	}
	if len(sr.Results) != 0 {
		t.Errorf("an empty search must report no sources: %v", sr.Results)
	}
	if strings.Contains(out, searchGuardResponsesFabricated) {
		t.Errorf("the fabricated answer must never reach Codex: %s", out)
	}
	if !strings.Contains(recent, `"searchGuard":true`) {
		t.Errorf("recent flight should carry the empty-search badge: %s", recent)
	}
}

// TestCodexAlphaSearchGuardKeepsRealResults is the Codex non-empty counterpart.
func TestCodexAlphaSearchGuardKeepsRealResults(t *testing.T) {
	sources := `[{"type":"web_search_result","url":"https://example.com/real","title":"真实结果"}]`
	out, _ := runAlphaGuardLane(t, searchGuardAlphaRoute(), alphaSearchReqWithHistory,
		searchGuardUpstreamSSE(sources, "REAL_SEARCH_ANSWER"), true)
	if !strings.Contains(out, "https://example.com/real") {
		t.Errorf("a search with sources must report them: %s", out)
	}
	if strings.Contains(out, searchGuardFixedText) {
		t.Errorf("a successful search must not be replaced: %s", out)
	}
}

// TestCodexAlphaSearchGuardLeavesDirectCommandsAlone pins that literal-URL/time commands never run a model
// search, so the guard has nothing to judge and the direct answer survives.
func TestCodexAlphaSearchGuardLeavesDirectCommandsAlone(t *testing.T) {
	const direct = `{"id":"s2","model":"gpt-5-codex","commands":{"time":[{"utc_offset":"+08:00"}]}}`
	out, _ := runAlphaGuardLane(t, searchGuardAlphaRoute(), direct, "", false)
	if !strings.Contains(out, "Current time at UTC+08:00") || strings.Contains(out, searchGuardFixedText) {
		t.Errorf("direct commands must pass through untouched: %s", out)
	}
}

// responsesOutputText concatenates the output_text parts of a Responses object's message items.
func responsesOutputText(resp map[string]interface{}) string {
	var parts []string
	items, _ := resp["output"].([]interface{})
	for _, it := range items {
		item, _ := it.(map[string]interface{})
		if item["type"] != "message" {
			continue
		}
		content, _ := item["content"].([]interface{})
		for _, c := range content {
			part, _ := c.(map[string]interface{})
			if part["type"] != "output_text" {
				continue
			}
			if s, ok := part["text"].(string); ok {
				parts = append(parts, s)
			}
		}
	}
	return strings.Join(parts, "")
}
