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
	"sync"
	"testing"
	"time"
)

// TestIsCompactionRequest pins the compaction detector: the known client prompts (Claude Code's two, Codex
// CLI's, Grok Build's two) are positive only as the opening of the request's final user message, and
// conversation content that merely quotes them (a resumed summary, a pasted file dump, a mid-sentence
// mention) is negative.
func TestIsCompactionRequest(t *testing.T) {
	tests := []struct {
		name string
		body string
		want bool
	}{
		{name: "claude code compact prompt", body: `{"messages":[{"role":"user","content":"CRITICAL: Respond with TEXT ONLY. Do NOT call any tools."}]}`, want: true},
		{name: "claude code legacy compact prompt", body: `{"messages":[{"role":"user","content":"Your task is to create a detailed summary of the conversation so far, paying close attention to the user's explicit requests."}]}`, want: true},
		{name: "codex checkpoint compaction", body: `{"input":[{"role":"user","content":"You are performing a CONTEXT CHECKPOINT COMPACTION. Create a handoff summary for another LLM."}]}`, want: true},
		// Grok Build's live wire shape: a Responses input array whose final item is the summary prompt (captured
		// from client 1.0.98 across its summary/transcript/segments compaction modes).
		{name: "grok build compact prompt", body: `{"input":[{"type":"message","role":"user","content":"Your task is to produce a faithful, concise summary of the conversation so far so that a successor assistant can continue the work seamlessly after the earlier turns are discarded. The successor will see the user's original query plus this summary."}]}`, want: true},
		// The real capture's item layout: a system item, then consecutive user items. The Responses translation
		// merges same-role items into one Anthropic message, which is why the handler judges the client's own body.
		{name: "grok compact prompt after consecutive user items", body: `{"input":[{"type":"message","role":"system","content":"You are Grok released by xAI."},{"type":"message","role":"user","content":"<user_info>\nOS Version: test"},{"type":"message","role":"user","content":"Your task is to produce a faithful, concise summary of the conversation so far"}]}`, want: true},
		{name: "grok build compact prompt in content blocks", body: `{"messages":[{"role":"user","content":[{"type":"text","text":"Your task is to produce a faithful, concise summary of the conversation so far so that a successor assistant can continue the work seamlessly."}]}]}`, want: true},
		{name: "grok short-prompt summary_request prompt", body: `{"messages":[{"role":"user","content":"<summary_request>\nPlease summarize the conversation so far. This summary (everything after your thinking) will be provided to another AI assistant to continue working on the task."}]}`, want: true},
		// Grok Build 2.0's agent-host side call (captured flight): the instruction is the system item, the
		// rendered "role: text" transcript is the final user turn, and the closing tag ends it.
		{name: "grok build 2.0 summarizer side call", body: `{"model":"grok-4.6","stream":true,"input":[{"type":"message","role":"system","content":"You are an intelligent assistant, tasked with summarizing the following conversation. You MUST follow the instructions given in the <summarization_request> tags and summarize the conversation."},{"type":"message","role":"user","content":"user: [Previous conversation summary]: <summary>\nfix the proxy\n</summary>\n\nassistant: working on it\n\n<summarization_request>\nYour task is to create a detailed summary of the conversation so far.\n</summarization_request>"}]}`, want: true},
		{name: "grok build 2.0 summarizer side call, content blocks", body: `{"input":[{"type":"message","role":"system","content":[{"type":"text","text":"You are an intelligent assistant, tasked with summarizing the following conversation."}]},{"type":"message","role":"user","content":[{"type":"text","text":"user: hi\n\n<summarization_request>\nsummarize\n</summarization_request>"}]}]}`, want: true},
		{name: "compact prompt in content blocks", body: `{"messages":[{"role":"user","content":[{"type":"text","text":"CRITICAL: Respond with TEXT ONLY. Do NOT call any tools."}]}]}`, want: true},
		{name: "compact prompt with custom instructions", body: `{"messages":[{"role":"user","content":"CRITICAL: Respond with TEXT ONLY. Do NOT call any tools.\n\nAdditional instructions: focus on the API decisions."}]}`, want: true},
		{name: "responses plain-string input", body: `{"input":"You are performing a CONTEXT CHECKPOINT COMPACTION. Create a handoff summary."}`, want: true},
		{name: "normal message", body: `{"model":"claude-opus-4-8","messages":[{"role":"user","content":"refactor this function"}]}`, want: false},
		{name: "post-compaction resume injection", body: `{"messages":[{"role":"user","content":"This session is being continued from a previous conversation that ran out of context. The summary below covers the earlier portion."}]}`, want: false},
		// Grok Build's own post-compaction injection: quotes "summary of the conversation so far" but is the
		// summary carrier, not a compaction request.
		{name: "grok post-compaction summary injection", body: `{"messages":[{"role":"user","content":"Your conversation was summarized due to context constraints. Here is the summary of the conversation so far:\n\n<summary_content>\nThe work continues.\n</summary_content>"}]}`, want: false},
		{name: "grok compact prompt quoted mid-sentence in final turn", body: `{"messages":[{"role":"user","content":"why does the client start its compact turn with 'Your task is to produce a faithful, concise summary of the conversation so far'?"}]}`, want: false},
		{name: "summary_request tag in a quoted turn", body: `{"messages":[{"role":"user","content":"the compact request opens <summary_request> then the instruction"},{"role":"assistant","content":"noted"},{"role":"user","content":"what should we do next?"}]}`, want: false},
		// 2.0's system prompt and its closing tag quoted across history, with an ordinary final turn: the
		// side call's tag ends the request, so a mid-history quote must stay negative.
		{name: "grok build 2.0 prompts quoted in history", body: `{"input":[{"type":"message","role":"system","content":"You are an intelligent assistant, tasked with summarizing the following conversation."},{"type":"message","role":"user","content":"user: what is <summarization_request> in the log?\n\nassistant: the summarizer's block\n\n<summarization_request>\nsummarize\n</summarization_request>"},{"type":"message","role":"assistant","content":"noted"},{"type":"message","role":"user","content":"正常追问"}]}`, want: false},
		// A normal turn that happens to end with the closing tag, without the summarizer system item.
		{name: "closing tag without the system prompt", body: `{"messages":[{"role":"user","content":"paste the tail of the prompt: <summarization_request>\nsummarize\n</summarization_request>"}]}`, want: false},
		// The live false-positive shape: a Grok Build main turn starts with the client's own system prompt,
		// quotes the summarizer instruction in history, and ends its final user turn with the closing tag
		// (a pasted prompt tail). Only the leading system item may satisfy the first half.
		{name: "grok main turn quoting the summarizer, closing tag pasted", body: `{"input":[{"type":"message","role":"system","content":"You are an AI coding assistant, powered by Grok 4.6."},{"type":"message","role":"user","content":"<user_info>\nOS Version: win32"},{"type":"message","role":"assistant","content":"the side call opens You are an intelligent assistant, tasked with summarizing the following conversation."},{"type":"message","role":"user","content":"<user_query>\n把它贴完: <summarization_request>\nsummarize\n</summarization_request>"}]}`, want: false},
		{name: "empty body", body: "", want: false},
		// The live false-positive shape: the resumed summary and a pasted file dump quote every prompt,
		// but the final user turn is an ordinary follow-up, so the stream is not a compaction.
		{name: "prompts quoted in conversation history", body: `{"messages":[{"role":"user","content":"Summary: markers are CRITICAL: Respond with TEXT ONLY, Your task is to create a detailed summary of the conversation so far, You are performing a CONTEXT CHECKPOINT COMPACTION, Your task is to produce a faithful, concise summary of the conversation so far, <summary_request>."},{"role":"assistant","content":"noted"},{"role":"user","content":"normal follow-up question"}]}`, want: false},
		{name: "prompt quoted mid-sentence in final turn", body: `{"messages":[{"role":"user","content":"please explain this log line: CRITICAL: Respond with TEXT ONLY. Do NOT call any tools."}]}`, want: false},
		{name: "prompt inside final tool_result", body: `{"messages":[{"role":"user","content":[{"type":"tool_result","content":[{"type":"text","text":"CRITICAL: Respond with TEXT ONLY. Do NOT call any tools."}]}]}]}`, want: false},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			if got := isCompactionRequest([]byte(tc.body)); got != tc.want {
				t.Errorf("isCompactionRequest(%q) = %v, want %v", tc.body, got, tc.want)
			}
		})
	}
	// Prompt letters sent as JSON escapes decode to the prompt's opening but never appear as literal bytes.
	// Conservative: reads as no compaction, matching the search marker's stance. Built at run time to keep the
	// escape out of source.
	escaped := `{"messages":[{"role":"user","content":"` + string(rune(0x5c)) + `u0043RITICAL: Respond with TEXT ONLY"}]}`
	if isCompactionRequest([]byte(escaped)) {
		t.Errorf("escaped prompt letters must read as no compaction")
	}
}

const compactionRequest = `{"model":"claude-opus-4-8","stream":true,"max_tokens":32000,"messages":[{"role":"user","content":"CRITICAL: Respond with TEXT ONLY"}]}`

// compactionUpstreamSSE is a complete upstream stream whose usage yields the 170k->20k, 88% compaction result:
// message_start carries the total context (input 1000 + cache_read 169000), message_delta the summary output (20000).
const compactionUpstreamSSE = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_compact\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"compact-model\",\"content\":[],\"usage\":{\"input_tokens\":1000,\"cache_read_input_tokens\":169000,\"cache_creation_input_tokens\":0,\"output_tokens\":1}}}\n\n" +
	"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":20000}}\n\n" +
	"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"

// consoleMuxOnce registers the console endpoints on the default mux once per test binary.
var consoleMuxOnce sync.Once

// compactionConsoleServer serves the real console endpoints (the /__logs/data handler is unexported).
func compactionConsoleServer(t *testing.T) *httptest.Server {
	t.Helper()
	consoleMuxOnce.Do(logview.RegisterHandlers)
	srv := httptest.NewServer(http.DefaultServeMux)
	t.Cleanup(srv.Close)
	return srv
}

// TestCompactionBadgeEndToEnd drives one compaction request through the real handler with a gated upstream:
// while the request is in flight, /__logs/data must flag it with compaction:true; after the stream finishes,
// /__recentflights must flag the archived row and carry the 170k->20k, 88% result derived from the fixture usage.
func TestCompactionBadgeEndToEnd(t *testing.T) {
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

	started := make(chan struct{})
	release := make(chan struct{})
	var startOnce, releaseOnce sync.Once
	releaseGate := func() { releaseOnce.Do(func() { close(release) }) }
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = io.ReadAll(r.Body)
		startOnce.Do(func() { close(started) })
		<-release
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(http.StatusOK)
		_, _ = io.WriteString(w, compactionUpstreamSSE)
	}))
	defer upstream.Close()

	config.Store(&config.Config{Upstream: upstream.URL, MaxRetries: 0, TotalBudgetSec: 10, RecentSampleWindow: 5, CompactEffort: "low"})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()
	console := compactionConsoleServer(t)
	// Failure paths must open the gate before any server closes, or Close waits on the blocked upstream handler forever
	// (registered last so it runs first).
	defer releaseGate()

	type clientResult struct {
		body string
		err  error
	}
	clientDone := make(chan clientResult, 1)
	go func() {
		resp, err := http.Post(proxy.URL+"/v1/messages", "application/json", strings.NewReader(compactionRequest))
		if err != nil {
			clientDone <- clientResult{err: err}
			return
		}
		defer resp.Body.Close()
		b, _ := io.ReadAll(resp.Body)
		clientDone <- clientResult{body: string(b)}
	}()

	select {
	case <-started:
	case <-time.After(5 * time.Second):
		t.Fatal("the upstream never received the compaction request")
	}

	deadline := time.Now().Add(5 * time.Second)
	var inFlight string
	for {
		resp, err := http.Get(console.URL + "/__logs/data")
		if err == nil {
			b, _ := io.ReadAll(resp.Body)
			resp.Body.Close()
			inFlight = string(b)
			if strings.Contains(inFlight, `"compaction":true`) && strings.Contains(inFlight, `"model":"claude-opus-4-8 [low]"`) {
				break
			}
		}
		if time.Now().After(deadline) {
			t.Fatalf("in-flight JSON never exposed compaction:true and the model column's [low]; last response: %s", inFlight)
		}
		time.Sleep(20 * time.Millisecond)
	}

	releaseGate()
	var result clientResult
	select {
	case result = <-clientDone:
	case <-time.After(10 * time.Second):
		t.Fatal("the client request did not finish after releasing the upstream gate")
	}
	if result.err != nil {
		t.Fatalf("proxy request failed: %v", result.err)
	}
	if !strings.Contains(result.body, "message_stop") {
		t.Fatalf("client did not receive the upstream stream: %s", result.body)
	}

	deadline = time.Now().Add(5 * time.Second)
	var recent string
	for {
		rec := httptest.NewRecorder()
		req := httptest.NewRequest(http.MethodGet, logview.RecentFlightsPath, nil)
		req.RemoteAddr = "127.0.0.1:1"
		logview.RecentFlightsHandler(rec, req)
		recent = rec.Body.String()
		recorder.FinishedMu.Lock()
		archived := len(recorder.Finished)
		recorder.FinishedMu.Unlock()
		if archived == 1 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("the finished stream was never archived; recent response: %s", recent)
		}
		time.Sleep(20 * time.Millisecond)
	}
	var decoded struct {
		List []struct {
			ID             int    `json:"id"`
			Compaction     bool   `json:"compaction"`
			CompactSave    string `json:"compactSave"`
			CompactSavePct string `json:"compactSavePct"`
		} `json:"list"`
	}
	if err := json.Unmarshal([]byte(recent), &decoded); err != nil {
		t.Fatalf("recentFlights is not JSON: %v", err)
	}
	if len(decoded.List) != 1 || !decoded.List[0].Compaction || decoded.List[0].CompactSave != "170k->20k, 88%" || decoded.List[0].CompactSavePct != "88%" {
		t.Errorf("finished row = %+v, want compaction true, compactSave 170k->20k, 88%% and compactSavePct 88%%", decoded.List)
	}

	// Live-bug regression: a normal request whose conversation history quotes the prompts must stay
	// unflagged, so its console row carries neither the [Compact] badge nor a save result.
	historyRequest := `{"model":"claude-opus-4-8","stream":true,"max_tokens":32000,"messages":[{"role":"user","content":"The log quoted CRITICAL: Respond with TEXT ONLY and Your task is to create a detailed summary of the conversation so far."},{"role":"assistant","content":"noted"},{"role":"user","content":"normal follow-up question"}]}`
	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json", strings.NewReader(historyRequest))
	if err != nil {
		t.Fatalf("history-quoting request failed: %v", err)
	}
	hb, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	if !strings.Contains(string(hb), "message_stop") {
		t.Fatalf("history-quoting request did not finish normally: %s", hb)
	}

	deadline = time.Now().Add(5 * time.Second)
	for {
		recorder.FinishedMu.Lock()
		archived := len(recorder.Finished)
		recorder.FinishedMu.Unlock()
		if archived == 2 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("the history-quoting stream was never archived (archived %d)", archived)
		}
		time.Sleep(20 * time.Millisecond)
	}
	rec := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodGet, logview.RecentFlightsPath, nil)
	req.RemoteAddr = "127.0.0.1:1"
	logview.RecentFlightsHandler(rec, req)
	if err := json.Unmarshal(rec.Body.Bytes(), &decoded); err != nil {
		t.Fatalf("recentFlights is not JSON: %v", err)
	}
	if len(decoded.List) != 2 {
		t.Fatalf("want 2 finished rows, got %+v", decoded.List)
	}
	newest, older := decoded.List[0], decoded.List[1]
	if newest.ID < older.ID {
		newest, older = older, newest
	}
	if newest.Compaction || newest.CompactSave != "" || newest.CompactSavePct != "" {
		t.Errorf("history-quoting row = %+v, want no compaction flag and no save result", newest)
	}
	if !older.Compaction || older.CompactSave != "170k->20k, 88%" || older.CompactSavePct != "88%" {
		t.Errorf("compaction row = %+v, want compaction true, compactSave 170k->20k, 88%% and compactSavePct 88%%", older)
	}
}

// TestGrokCompactionBadgeResponsesLane drives a Grok Build compact request in its real wire shape (the input
// items of a captured 1.0.98 request, trimmed: a system item, then consecutive user items with the summary
// prompt last) through the Responses listener. The translation merges those user items into one Anthropic
// message, so this pins that detection reads the client's own body, not the merged one: the finished row
// must carry the compaction flag and save result, and compactEffort must pin the adaptive body the upstream
// actually receives, beating the route pin. The client sends reasoning effort high (the effort menu Grok
// omits only in its default setup), so the translated body is adaptive at the pin point. A second request
// sends the short-prompt <summary_request> form, whose tag is JSON-escaped by the translation:
// that pins the detector to the client's literal bytes.
func TestGrokCompactionBadgeResponsesLane(t *testing.T) {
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

	var captured bodyCapture
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		captured.set(b)
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(http.StatusOK)
		_, _ = io.WriteString(w, compactionUpstreamSSE)
	}))
	defer upstream.Close()

	config.Store(&config.Config{
		Upstream:       upstream.URL,
		MaxRetries:     0,
		TotalBudgetSec: 10,
		CompactEffort:  "low",
		Routes:         []config.RouteRule{{Pattern: "grok*", URL: upstream.URL, Thinking: "adaptive", Effort: "high"}},
	})

	proxy := httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler)))
	defer proxy.Close()

	grokCompact := `{"model":"grok-4.6","stream":true,"store":false,"temperature":1,"reasoning":{"effort":"high"},"input":[{"type":"message","role":"system","content":"You are Grok released by xAI."},{"type":"message","role":"user","content":"<user_info>\nOS Version: test"},{"type":"message","role":"user","content":"[... truncated 617 bytes to fit the compaction window ...]"},{"type":"message","role":"user","content":"Your task is to produce a faithful, concise summary of the conversation so far so that a successor assistant can continue the work seamlessly after the earlier turns are discarded."}]}`
	resp, err := http.Post(proxy.URL+"/v1/responses", "application/json", strings.NewReader(grokCompact))
	if err != nil {
		t.Fatalf("grok compact request failed: %v", err)
	}
	_, _ = io.ReadAll(resp.Body)
	resp.Body.Close()

	if got := captured.get(); !strings.Contains(got, `"effort":"low"`) {
		t.Errorf("upstream body missing the compactEffort pin \"low\": %s", got)
	}

	deadline := time.Now().Add(5 * time.Second)
	var recent string
	for {
		rec := httptest.NewRecorder()
		req := httptest.NewRequest(http.MethodGet, logview.RecentFlightsPath, nil)
		req.RemoteAddr = "127.0.0.1:1"
		logview.RecentFlightsHandler(rec, req)
		recent = rec.Body.String()
		recorder.FinishedMu.Lock()
		archived := len(recorder.Finished)
		recorder.FinishedMu.Unlock()
		if archived == 1 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("the grok compact stream was never archived; recent response: %s", recent)
		}
		time.Sleep(20 * time.Millisecond)
	}
	var decoded struct {
		List []struct {
			Compaction     bool   `json:"compaction"`
			CompactSave    string `json:"compactSave"`
			CompactSavePct string `json:"compactSavePct"`
		} `json:"list"`
	}
	if err := json.Unmarshal([]byte(recent), &decoded); err != nil {
		t.Fatalf("recentFlights is not JSON: %v", err)
	}
	if len(decoded.List) != 1 || !decoded.List[0].Compaction || decoded.List[0].CompactSave != "170k->20k, 88%" || decoded.List[0].CompactSavePct != "88%" {
		t.Errorf("finished row = %+v, want compaction true, compactSave 170k->20k, 88%% and compactSavePct 88%%", decoded.List)
	}

	// The short-prompt form's tag would be JSON-escaped by the translation, which defeats the raw-byte
	// pre-filter on the translated body; the client's own bytes carry it literally.
	legacyCompact := `{"model":"grok-4.6","stream":true,"store":false,"reasoning":{"effort":"high"},"input":[{"type":"message","role":"user","content":"<summary_request>\nPlease summarize the conversation so far. This summary (everything after your thinking) will be provided to another AI assistant to continue working on the task."}]}`
	resp, err = http.Post(proxy.URL+"/v1/responses", "application/json", strings.NewReader(legacyCompact))
	if err != nil {
		t.Fatalf("legacy compact request failed: %v", err)
	}
	_, _ = io.ReadAll(resp.Body)
	resp.Body.Close()

	deadline = time.Now().Add(5 * time.Second)
	for {
		recorder.FinishedMu.Lock()
		archived := len(recorder.Finished)
		recorder.FinishedMu.Unlock()
		if archived == 2 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("the legacy compact stream was never archived (archived %d)", archived)
		}
		time.Sleep(20 * time.Millisecond)
	}
	rec := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodGet, logview.RecentFlightsPath, nil)
	req.RemoteAddr = "127.0.0.1:1"
	logview.RecentFlightsHandler(rec, req)
	var pair struct {
		List []struct {
			ID         int  `json:"id"`
			Compaction bool `json:"compaction"`
		} `json:"list"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &pair); err != nil {
		t.Fatalf("recentFlights is not JSON: %v", err)
	}
	if len(pair.List) != 2 {
		t.Fatalf("want 2 finished rows, got %+v", pair.List)
	}
	legacy := pair.List[0]
	if pair.List[1].ID > legacy.ID {
		legacy = pair.List[1]
	}
	if !legacy.Compaction {
		t.Errorf("legacy summary_request flight = %+v, want compaction true", legacy)
	}

	// Grok Build 2.0's agent-host shape (captured flight, trimmed): the summarizer instruction is the system
	// item and the rendered "role: text" transcript ends with the <summarization_request> block. Detection must
	// fire on the client's own body so the [Compact] badge shows and compactEffort pins the body sent upstream.
	grok20Compact := `{"model":"grok-4.6","stream":true,"store":false,"temperature":1,"reasoning":{"effort":"high"},"input":[{"type":"message","role":"system","content":"You are an intelligent assistant, tasked with summarizing the following conversation. You MUST follow the instructions given in the <summarization_request> tags and summarize the conversation. This summary will be provided to another AI assistant to continue the task at hand, so you should align the summary with the task in the conversation."},{"type":"message","role":"user","content":"user: [Previous conversation summary]: <summary>\nfix the proxy\n</summary>\n\nassistant: on it\n\n<summarization_request>\nYour task is to create a detailed summary of the conversation so far.\n</summarization_request>"}]}`
	resp, err = http.Post(proxy.URL+"/v1/responses", "application/json", strings.NewReader(grok20Compact))
	if err != nil {
		t.Fatalf("grok 2.0 compact request failed: %v", err)
	}
	_, _ = io.ReadAll(resp.Body)
	resp.Body.Close()
	if got := captured.get(); !strings.Contains(got, `"effort":"low"`) {
		t.Errorf("grok 2.0 compact upstream body missing the compactEffort pin \"low\": %s", got)
	}

	deadline = time.Now().Add(5 * time.Second)
	for {
		recorder.FinishedMu.Lock()
		archived := len(recorder.Finished)
		recorder.FinishedMu.Unlock()
		if archived == 3 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("the grok 2.0 compact stream was never archived (archived %d)", archived)
		}
		time.Sleep(20 * time.Millisecond)
	}
	rec = httptest.NewRecorder()
	req = httptest.NewRequest(http.MethodGet, logview.RecentFlightsPath, nil)
	req.RemoteAddr = "127.0.0.1:1"
	logview.RecentFlightsHandler(rec, req)
	var trio struct {
		List []struct {
			ID         int  `json:"id"`
			Compaction bool `json:"compaction"`
		} `json:"list"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &trio); err != nil {
		t.Fatalf("recentFlights is not JSON: %v", err)
	}
	if len(trio.List) != 3 {
		t.Fatalf("want 3 finished rows, got %+v", trio.List)
	}
	newest := trio.List[0]
	for _, row := range trio.List[1:] {
		if row.ID > newest.ID {
			newest = row
		}
	}
	if !newest.Compaction {
		t.Errorf("grok 2.0 compact flight = %+v, want compaction true", newest)
	}
}
