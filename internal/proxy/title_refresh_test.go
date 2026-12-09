package proxy

import (
	"bytes"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"proxy429/internal/config"
	"proxy429/internal/logview"
	"proxy429/internal/recorder"
	"proxy429/internal/translate"
	"reflect"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// titlePrompt is a fuller form of Grok Build's title-refresh prompt; the detector matches only its opening.
const titlePrompt = "<system-reminder>Generate a session title for the conversation above, then respond with only the title.</system-reminder>"

// Grok Build 2.0's title side calls (session_summary.rs and the agent-host's SESSION_TITLE_SYSTEM /
// TITLE_REFRESH_SYSTEM): a dedicated system item, one small user turn, and — for the first-prompt call — the
// session_title tool. Neither replays the conversation, so neither is a tools-miss refresh.
const titleFirstPromptBody = `{"model":"grok-4.6","input":[{"type":"message","role":"system","content":"You are tasked with generating the session title. The user is asking almost always software engineering related questions on their codebase.\nWe describe the session title below\n# Session Title"},{"type":"message","role":"user","content":"<user_query>\nReply with the single word OK\n</user_query>"}],"tools":[{"type":"function","name":"session_title","parameters":{"type":"object"}}],"tool_choice":"auto"}`

const titleConversationBody = `{"model":"grok-4.6","input":[{"type":"message","role":"system","content":"Generate a session title for the conversation in <conversation></conversation>. It should be a short and distinctive 5-10 word descriptive title."},{"type":"message","role":"user","content":"<conversation>\nuser: fix the proxy\nassistant: on it\n</conversation>"}]}`

// TestIsTitleRefreshRequest pins the title-refresh detector: positive only when the request's final user
// message opens with the reminder. The same words quoted elsewhere (history, a tool description, a tool
// result, the model's own reply) must stay negative — a whole-body scan would flag every later request of
// a session that ever quoted the prompt once.
func TestIsTitleRefreshRequest(t *testing.T) {
	tests := []struct {
		name string
		body string
		want bool
	}{
		{name: "responses input, reminder opens the final user item", body: `{"input":[{"type":"message","role":"user","content":"hello"},{"type":"message","role":"assistant","content":"hi"},{"type":"message","role":"user","content":"` + titlePrompt + `"}]}`, want: true},
		{name: "anthropic messages, reminder as final user string", body: `{"messages":[{"role":"user","content":"hello"},{"role":"assistant","content":"hi"},{"role":"user","content":"` + titlePrompt + `"}]}`, want: true},
		{name: "anthropic content blocks", body: `{"messages":[{"role":"user","content":[{"type":"text","text":"` + titlePrompt + `"}]}]}`, want: true},
		{name: "leading whitespace before the reminder", body: `{"messages":[{"role":"user","content":"\n\n  ` + titlePrompt + `"}]}`, want: true},
		{name: "responses plain string input", body: `{"input":"` + titlePrompt + `"}`, want: true},
		{name: "reminder only in history", body: `{"messages":[{"role":"user","content":"` + titlePrompt + `"},{"role":"assistant","content":"A title"},{"role":"user","content":"normal follow-up question"}]}`, want: false},
		{name: "reminder mid-sentence in the final turn", body: `{"messages":[{"role":"user","content":"why does the client start its turn with ` + titleRefreshMarker + ` ?"}]}`, want: false},
		{name: "reminder inside the final tool_result", body: `{"messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"` + titlePrompt + `"}]}]}`, want: false},
		{name: "reminder quoted by the final assistant turn", body: `{"messages":[{"role":"user","content":"ordinary question"},{"role":"assistant","content":"` + titlePrompt + `"}]}`, want: false},
		{name: "reminder inside a tool description", body: `{"model":"m","tools":[{"name":"t","description":"` + titlePrompt + `"}],"messages":[{"role":"user","content":"hi"}]}`, want: false},
		{name: "grok build 2.0 first-prompt title side call", body: titleFirstPromptBody, want: true},
		{name: "grok build 2.0 whole-conversation title refresh", body: titleConversationBody, want: true},
		{name: "user_query turn without the title system prompt", body: `{"input":[{"type":"message","role":"system","content":"You are an AI coding assistant."},{"type":"message","role":"user","content":"<user_query>\nfix the bug\n</user_query>"}]}`, want: false},
		{name: "conversation block without the title system prompt", body: `{"input":[{"type":"message","role":"user","content":"<conversation>\nuser: hi\n</conversation>"}]}`, want: false},
		{name: "title system prompt quoted in a normal turn", body: `{"input":[{"type":"message","role":"system","content":"You are an AI coding assistant."},{"type":"message","role":"user","content":"what does You are tasked with generating the session title. mean?"},{"type":"message","role":"assistant","content":"it is a side-call prompt"},{"type":"message","role":"user","content":"正常追问"}]}`, want: false},
		// The live false positive: a Grok Build main turn opens with the client's own system prompt, its history
		// quotes both 2.0 title prompts verbatim, and its final user message is itself wrapped in <user_query>.
		// Judging the body instead of the leading system item flagged every turn of that session.
		{name: "grok main turn quoting both title prompts", body: `{"model":"grok-4.6","input":[{"type":"message","role":"system","content":"You are an AI coding assistant, powered by Grok 4.6.\n\nYou are an interactive CLI tool."},{"type":"message","role":"user","content":"<user_info>\nOS Version: win32"},{"type":"message","role":"assistant","content":"The side call's system says You are tasked with generating the session title. and the refresh names Generate a session title for the conversation in <conversation>."},{"type":"message","role":"user","content":"<user_query>\n可以的，测试和CICD做了吗帮我\n</user_query>"}]}`, want: false},
		// The same shape with the legacy reminder quoted only in history stays negative too.
		{name: "grok main turn quoting the legacy reminder", body: `{"input":[{"type":"message","role":"system","content":"You are an AI coding assistant."},{"type":"message","role":"user","content":"the badge prompt is ` + titlePrompt + `"},{"type":"message","role":"assistant","content":"noted"},{"type":"message","role":"user","content":"<user_query>\n继续\n</user_query>"}]}`, want: false},
		{name: "empty body", body: "", want: false},
		{name: "non-JSON body", body: "not json", want: false},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			if got := isTitleRefreshRequest([]byte(tc.body)); got != tc.want {
				t.Errorf("isTitleRefreshRequest(%q) = %v, want %v", tc.body, got, tc.want)
			}
		})
	}
	// Reminder letters sent as JSON escapes decode to the prompt's opening but never appear as literal
	// bytes; the raw-byte pre-filter reads them as no refresh, matching the other markers' stance.
	// Built at run time to keep the escape out of source.
	escaped := `{"messages":[{"role":"user","content":"` + string(rune(0x5c)) + `u003csystem-reminder` + string(rune(0x5c)) + `u003eGenerate a session title for the conversation above"}]}`
	if isTitleRefreshRequest([]byte(escaped)) {
		t.Errorf("escaped reminder letters must read as no title refresh")
	}
}

// TestIsLegacyTitleRefreshRequest pins the narrower predicate that gates the fixGrokTitleToolsMiss restore:
// only 1.x's whole-conversation replay (which drops the tools list) qualifies; 2.0's side calls do not.
func TestIsLegacyTitleRefreshRequest(t *testing.T) {
	if !isLegacyTitleRefreshRequest([]byte(`{"messages":[{"role":"user","content":"hi"},{"role":"assistant","content":"hello"},{"role":"user","content":"` + titlePrompt + `"}]}`)) {
		t.Error("the 1.x replay must count as legacy")
	}
	for name, body := range map[string]string{
		"2.0 first-prompt title":       titleFirstPromptBody,
		"2.0 whole-conversation title": titleConversationBody,
	} {
		if isLegacyTitleRefreshRequest([]byte(body)) {
			t.Errorf("%s: a 2.0 side call must not count as the legacy replay", name)
		}
	}
}

// withFinishedRows swaps the finished ring for the test's fixture rows and restores the old slice afterwards.
func withFinishedRows(t *testing.T, rows []recorder.FinishedFlight) {
	t.Helper()
	recorder.FinishedMu.Lock()
	old := recorder.Finished
	recorder.Finished = rows
	recorder.FinishedMu.Unlock()
	t.Cleanup(func() {
		recorder.FinishedMu.Lock()
		recorder.Finished = old
		recorder.FinishedMu.Unlock()
	})
}

const titleParentBody = `{"model":"m","max_tokens":128,"tools":[{"name":"Read","description":"Read a file","input_schema":{"type":"object","properties":{"file_path":{"type":"string"}},"required":["file_path"]}},{"name":"Bash","description":"Run a command","input_schema":{"type":"object"}}],"messages":[{"role":"user","content":"hello"}]}`

// titleRefreshBody is the refresh's translated shape: the whole conversation, no tools.
const titleRefreshBody = `{"model":"m","max_tokens":128,"stream":true,"messages":[{"role":"user","content":"hello"},{"role":"assistant","content":"hi"},{"role":"user","content":"` + titlePrompt + `"}]}`

// TestRestoreTitleTools pins the tools splice: the parent's tools value lands verbatim in a tool-less
// refresh body with everything else left byte-identical, and every incomplete case (refresh already
// carrying tools, parent tool-less or gone or unparsable) returns the body untouched.
func TestRestoreTitleTools(t *testing.T) {
	resetStats()
	withFinishedRows(t, []recorder.FinishedFlight{
		{ID: 41, ReqBody: []byte(titleParentBody)},
		{ID: 42, ReqBody: []byte(`{"model":"m","tools":[],"messages":[]}`)},
		{ID: 43, ReqBody: []byte(`{"model":"m","tools":null,"messages":[]}`)},
		{ID: 44, ReqBody: []byte(`{"model":"m","messages":[]}`)},
		{ID: 45, ReqBody: []byte("not json")},
		{ID: 46, ReqBody: []byte(`{"model":"m","tools":[ ],"messages":[]}`)},
		{ID: 47, Translated: "responses-raw", ReqBody: []byte(titleParentBody)},
	})

	out, n, ok, _ := restoreTitleTools([]byte(titleRefreshBody), 41, "responses")
	if !ok || n != 2 {
		t.Fatalf("restoreTitleTools = (ok %v, tools %d), want (true, 2)", ok, n)
	}
	var got struct {
		Model    string            `json:"model"`
		Tools    []json.RawMessage `json:"tools"`
		Messages []json.RawMessage `json:"messages"`
	}
	if err := json.Unmarshal(out, &got); err != nil {
		t.Fatalf("restored body is not valid JSON: %v", err)
	}
	var parent struct {
		Tools []json.RawMessage `json:"tools"`
	}
	if err := json.Unmarshal([]byte(titleParentBody), &parent); err != nil {
		t.Fatalf("parent fixture is not valid JSON: %v", err)
	}
	if !reflect.DeepEqual(got.Tools, parent.Tools) {
		t.Errorf("restored tools = %s, want the parent's tools verbatim", got.Tools)
	}
	var orig struct {
		Messages []json.RawMessage `json:"messages"`
	}
	if err := json.Unmarshal([]byte(titleRefreshBody), &orig); err != nil {
		t.Fatalf("refresh fixture is not valid JSON: %v", err)
	}
	if !reflect.DeepEqual(got.Messages, orig.Messages) {
		t.Error("the splice must leave the messages untouched")
	}
	if got.Model != "m" {
		t.Errorf("model = %q, want m (other fields untouched)", got.Model)
	}

	// Anything short of a clean restore returns the body untouched, with a skip reason for the log.
	keep := func(name, body string, parentID uint64) {
		t.Helper()
		gotBody, n, ok, reason := restoreTitleTools([]byte(body), parentID, "responses")
		if ok || n != 0 || reason == "" || !bytes.Equal(gotBody, []byte(body)) {
			t.Errorf("%s: restoreTitleTools = (ok %v, tools %d, reason %q), want the body untouched with a skip reason", name, ok, n, reason)
		}
	}
	keep("refresh already carries tools", `{"model":"m","tools":[{"name":"Own"}],"messages":[{"role":"user","content":"hi"}]}`, 41)
	keep("refresh carries an empty tools array", `{"model":"m","tools":[],"messages":[{"role":"user","content":"hi"}]}`, 41)
	keep("parent without tools", titleRefreshBody, 44)
	keep("parent with an empty tools array", titleRefreshBody, 42)
	keep("parent with a whitespace-only tools array", titleRefreshBody, 46)
	keep("parent with tools null", titleRefreshBody, 43)
	keep("parent body unparsable", titleRefreshBody, 45)
	keep("parent gone", titleRefreshBody, 999)
	keep("refresh body unparsable", "not json", 41)
	// A parent stored on the responses-raw lane carries Responses-format tools; splicing them into an
	// Anthropic body would send the upstream the wrong schema. The reverse direction must bail too.
	keep("parent on the other protocol lane", titleRefreshBody, 47)
	gotBody, n, ok, reason := restoreTitleTools([]byte(titleRefreshBody), 41, "responses-raw")
	if ok || n != 0 || reason == "" || !bytes.Equal(gotBody, []byte(titleRefreshBody)) {
		t.Errorf("refresh on the raw lane must not take Anthropic-shaped tools: (ok %v, tools %d, reason %q)", ok, n, reason)
	}
}

// titleE2EParent / titleE2ERefresh are Grok Build's wire shape (Responses input items, prompt_cache_key as
// the session id): the parent carries one function tool; the refresh replays the same turns plus one more
// exchange, appends the title reminder as the final user turn and drops the tools list entirely.
const titleE2EParent = `{"model":"grok-4.6","stream":true,"store":false,"prompt_cache_key":"conv-title-e2e","tools":[{"type":"function","name":"Read","description":"Read a file","parameters":{"type":"object","properties":{"file_path":{"type":"string"}},"required":["file_path"]}}],"input":[{"type":"message","role":"user","content":"hello"},{"type":"message","role":"assistant","content":"hi"},{"type":"message","role":"user","content":"what is 2+2?"}]}`

const titleE2ERefresh = `{"model":"grok-4.6","stream":true,"store":false,"prompt_cache_key":"conv-title-e2e","input":[{"type":"message","role":"user","content":"hello"},{"type":"message","role":"assistant","content":"hi"},{"type":"message","role":"user","content":"what is 2+2?"},{"type":"message","role":"assistant","content":"4"},{"type":"message","role":"user","content":"` + titlePrompt + `"}]}`

// waitFinishedCount blocks until the finished ring holds want rows (handler defers archive asynchronously
// relative to the client's response completing).
func waitFinishedCount(t *testing.T, want int) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for {
		recorder.FinishedMu.Lock()
		n := len(recorder.Finished)
		recorder.FinishedMu.Unlock()
		if n >= want {
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("finished rows = %d, want %d", n, want)
		}
		time.Sleep(20 * time.Millisecond)
	}
}

// recentTitleRows decodes /__recentflights into id -> titleRefresh.
func recentTitleRows(t *testing.T) map[int]bool {
	t.Helper()
	rec := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodGet, logview.RecentFlightsPath, nil)
	req.RemoteAddr = "127.0.0.1:1"
	logview.RecentFlightsHandler(rec, req)
	var decoded struct {
		List []struct {
			ID           int  `json:"id"`
			TitleRefresh bool `json:"titleRefresh"`
		} `json:"list"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &decoded); err != nil {
		t.Fatalf("recentFlights is not JSON: %v", err)
	}
	out := make(map[int]bool, len(decoded.List))
	for _, r := range decoded.List {
		out[r.ID] = r.TitleRefresh
	}
	return out
}

// TestTitleRefreshToolsRestoreEndToEnd drives Grok Build's pair through the Responses listener with
// fixGrokTitleToolsMiss on: the parent (with a function tool) archives first, then the gated refresh —
// /__logs/data must flag it with titleRefresh:true while in flight, the upstream must receive the
// parent's tools restored (history ahead of the title turn byte-identical), and the finished row must
// carry the flag too.
func TestTitleRefreshToolsRestoreEndToEnd(t *testing.T) {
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
	var upCount atomic.Int32
	started := make(chan struct{})
	release := make(chan struct{})
	var startOnce, releaseOnce sync.Once
	releaseGate := func() { releaseOnce.Do(func() { close(release) }) }
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		captured.set(b)
		if upCount.Add(1) > 1 { // The refresh (second upstream hit) is gated so the in-flight badge can be observed.
			startOnce.Do(func() { close(started) })
			<-release
		}
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(http.StatusOK)
		_, _ = io.WriteString(w, compactionUpstreamSSE)
	}))
	defer upstream.Close()

	config.Store(&config.Config{Upstream: upstream.URL, MaxRetries: 0, TotalBudgetSec: 10, FixGrokTitleToolsMiss: true})

	proxy := httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler)))
	defer proxy.Close()
	console := compactionConsoleServer(t)
	// Failure paths must open the gate before any server closes, or Close waits on the blocked upstream
	// handler forever (registered last so it runs first).
	defer releaseGate()

	post := func(body string) {
		t.Helper()
		resp, err := http.Post(proxy.URL+"/v1/responses", "application/json", strings.NewReader(body))
		if err != nil {
			t.Fatalf("post failed: %v", err)
		}
		_, _ = io.ReadAll(resp.Body)
		resp.Body.Close()
	}

	// Parent turn: archived with its tools before the refresh starts (the refresh's lineage resolves it).
	post(titleE2EParent)
	waitFinishedCount(t, 1)
	parentUp := captured.get()
	var parentDoc map[string]interface{}
	if err := json.Unmarshal([]byte(parentUp), &parentDoc); err != nil {
		t.Fatalf("parent upstream body is not JSON: %v", err)
	}
	parentTools, ok := parentDoc["tools"]
	if !ok {
		t.Fatalf("parent upstream body carries no tools (fixture or translation broken): %s", parentUp)
	}

	clientDone := make(chan error, 1)
	go func() {
		resp, err := http.Post(proxy.URL+"/v1/responses", "application/json", strings.NewReader(titleE2ERefresh))
		if err != nil {
			clientDone <- err
			return
		}
		_, _ = io.ReadAll(resp.Body)
		resp.Body.Close()
		clientDone <- nil
	}()
	select {
	case <-started:
	case <-time.After(5 * time.Second):
		t.Fatal("the upstream never received the title refresh")
	}

	// In-flight badge: /__logs/data must flag the gated refresh.
	deadline := time.Now().Add(5 * time.Second)
	var inFlight string
	for {
		resp, err := http.Get(console.URL + "/__logs/data")
		if err == nil {
			b, _ := io.ReadAll(resp.Body)
			resp.Body.Close()
			inFlight = string(b)
			if strings.Contains(inFlight, `"titleRefresh":true`) {
				break
			}
		}
		if time.Now().After(deadline) {
			t.Fatalf("in-flight JSON never exposed titleRefresh:true; last response: %s", inFlight)
		}
		time.Sleep(20 * time.Millisecond)
	}

	releaseGate()
	select {
	case err := <-clientDone:
		if err != nil {
			t.Fatalf("refresh request failed: %v", err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("the refresh request did not finish after releasing the gate")
	}
	waitFinishedCount(t, 2)

	// The upstream refresh body: the parent's tools restored verbatim, the history untouched.
	refreshUp := captured.get()
	var refreshDoc map[string]interface{}
	if err := json.Unmarshal([]byte(refreshUp), &refreshDoc); err != nil {
		t.Fatalf("refresh upstream body is not JSON: %v", err)
	}
	refreshTools, ok := refreshDoc["tools"]
	if !ok {
		t.Fatalf("the refresh reached the upstream without the restored tools: %s", refreshUp)
	}
	if !reflect.DeepEqual(refreshTools, parentTools) {
		t.Errorf("restored tools = %v, want the parent's %v", refreshTools, parentTools)
	}
	var parentMsgs, refreshMsgs struct {
		Messages []json.RawMessage `json:"messages"`
	}
	if err := json.Unmarshal([]byte(parentUp), &parentMsgs); err != nil {
		t.Fatalf("parent upstream body messages unparsable: %v", err)
	}
	if err := json.Unmarshal([]byte(refreshUp), &refreshMsgs); err != nil {
		t.Fatalf("refresh upstream body messages unparsable: %v", err)
	}
	if len(parentMsgs.Messages) != 3 || len(refreshMsgs.Messages) != 5 {
		t.Fatalf("message counts = %d/%d, want 3/5 (parent/refresh)", len(parentMsgs.Messages), len(refreshMsgs.Messages))
	}
	for i := range parentMsgs.Messages {
		if !bytes.Equal(parentMsgs.Messages[i], refreshMsgs.Messages[i]) {
			t.Errorf("message %d diverged from the parent; the cached prefix would break", i)
		}
	}

	// Finished rows: the refresh flagged, the parent not.
	rows := recentTitleRows(t)
	if len(rows) != 2 {
		t.Fatalf("finished rows = %d, want 2", len(rows))
	}
	var parentID, refreshID int
	for id, flagged := range rows {
		if flagged {
			refreshID = id
		} else {
			parentID = id
		}
	}
	if refreshID == 0 || parentID == 0 || refreshID <= parentID {
		t.Errorf("finished rows = %v, want the newer row flagged as the title refresh", rows)
	}
}

// TestTitleRefreshRestoreDisabled pins the option's off state: with fixGrokTitleToolsMiss false the
// refresh still reaches the upstream tool-less (as Grok Build sent it), while the [Title] badge
// (titleRefresh in the JSON) is detection-only and shows regardless of the option.
func TestTitleRefreshRestoreDisabled(t *testing.T) {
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

	config.Store(&config.Config{Upstream: upstream.URL, MaxRetries: 0, TotalBudgetSec: 10})

	proxy := httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler)))
	defer proxy.Close()

	post := func(body string) {
		t.Helper()
		resp, err := http.Post(proxy.URL+"/v1/responses", "application/json", strings.NewReader(body))
		if err != nil {
			t.Fatalf("post failed: %v", err)
		}
		_, _ = io.ReadAll(resp.Body)
		resp.Body.Close()
	}

	post(titleE2EParent)
	waitFinishedCount(t, 1)
	post(titleE2ERefresh)
	waitFinishedCount(t, 2)

	var refreshDoc map[string]interface{}
	if err := json.Unmarshal([]byte(captured.get()), &refreshDoc); err != nil {
		t.Fatalf("refresh upstream body is not JSON: %v", err)
	}
	if _, ok := refreshDoc["tools"]; ok {
		t.Errorf("fixGrokTitleToolsMiss=false must not inject tools: %s", captured.get())
	}

	rows := recentTitleRows(t)
	if len(rows) != 2 {
		t.Fatalf("finished rows = %d, want 2", len(rows))
	}
	var flagged int
	for _, v := range rows {
		if v {
			flagged++
		}
	}
	if flagged != 1 {
		t.Errorf("finished rows = %v, want exactly one titleRefresh flag (the badge is detection-only)", rows)
	}
}

// TestGrok20TitleSideCalls drives Grok Build 2.0's two title side calls through the Responses listener with
// fixGrokTitleToolsMiss on: both carry [Title], yet neither takes the 1.x tools restore — the first-prompt
// call keeps exactly its own session_title tool and the whole-conversation call stays tool-free.
func TestGrok20TitleSideCalls(t *testing.T) {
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

	config.Store(&config.Config{Upstream: upstream.URL, MaxRetries: 0, TotalBudgetSec: 10, FixGrokTitleToolsMiss: true})

	proxy := httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler)))
	defer proxy.Close()

	post := func(body string) {
		t.Helper()
		resp, err := http.Post(proxy.URL+"/v1/responses", "application/json", strings.NewReader(body))
		if err != nil {
			t.Fatalf("post failed: %v", err)
		}
		_, _ = io.ReadAll(resp.Body)
		resp.Body.Close()
	}

	// A parent with a real tool list gives the restore something it could wrongly splice.
	post(titleE2EParent)
	waitFinishedCount(t, 1)

	// 2.0's first-prompt title: its own single-tool list must reach the upstream untouched.
	post(titleFirstPromptBody)
	waitFinishedCount(t, 2)
	var firstDoc struct {
		Tools []struct {
			Name string `json:"name"`
		} `json:"tools"`
	}
	if err := json.Unmarshal([]byte(captured.get()), &firstDoc); err != nil {
		t.Fatalf("first-prompt upstream body is not JSON: %v", err)
	}
	if len(firstDoc.Tools) != 1 || firstDoc.Tools[0].Name != "session_title" {
		t.Errorf("first-prompt upstream tools = %+v, want exactly the session_title tool (no parent splice)", firstDoc.Tools)
	}

	// 2.0's whole-conversation refresh is tool-free by design and must stay that way.
	post(titleConversationBody)
	waitFinishedCount(t, 3)
	var refreshDoc map[string]interface{}
	if err := json.Unmarshal([]byte(captured.get()), &refreshDoc); err != nil {
		t.Fatalf("title-refresh upstream body is not JSON: %v", err)
	}
	if _, ok := refreshDoc["tools"]; ok {
		t.Errorf("2.0 title refresh must stay tool-free: %s", captured.get())
	}

	rows := recentTitleRows(t)
	if len(rows) != 3 {
		t.Fatalf("finished rows = %d, want 3", len(rows))
	}
	var flagged int
	for _, v := range rows {
		if v {
			flagged++
		}
	}
	if flagged != 2 {
		t.Errorf("finished rows = %v, want the two side calls flagged and the parent not", rows)
	}
}
