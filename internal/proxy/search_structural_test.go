package proxy

import (
	"io"
	"net/http"
	"net/http/httptest"
	"proxy429/internal/config"
	"proxy429/internal/logview"
	"proxy429/internal/recorder"
	"strings"
	"testing"
	"time"

	"proxy429/internal/translate"
)

// ---- Structural detection (Grok Build's standalone web-search sub-request) ----

// TestIsStandaloneSearchRequest locks the structural signature: the client's own body declares at least one
// tool and every tool is a hosted web_search variant, while the input is a single fresh user query (a plain
// string or a one-item user message array) with no conversation history. Grok Build's search sub-request
// carries exactly this shape; everything else in the wild — above all a Codex turn, which declares function
// tools in every turn — must not match, because the treatment rewrites thinking and drops sampling knobs.
func TestIsStandaloneSearchRequest(t *testing.T) {
	cases := []struct {
		name string
		body string
		want bool
	}{
		// The real wire body captured from Grok Build 1.0.98 (flight #41, see grokSearchReq): one bare query
		// string, one hosted web_search tool, f32 sampling artifacts. This is the fixture the detection exists for.
		{"captured grok search body", grokSearchReq, true},
		{"single user message array input", `{"model":"grok-search","input":[{"type":"message","role":"user","content":"广州天气 今天 预报"}],"tools":[{"type":"web_search"}]}`, true},
		{"web_search_preview variant", `{"input":"today weather","tools":[{"type":"web_search_preview"}]}`, true},
		{"role-only user item (type omitted)", `{"input":[{"role":"user","content":[{"type":"text","text":"query"}]}],"tools":[{"type":"web_search"}]}`, true},
		{"null state fields", `{"input":"today weather","previous_response_id":null,"conversation":null,"tools":[{"type":"web_search"}]}`, true},

		// Negatives: the translation port is shared with Codex, whose compatibility is the hard boundary.
		{"codex turn with function tools", `{"model":"gpt-Astra","input":[{"type":"message","role":"user","content":"fix the bug"}],"tools":[{"type":"web_search"},{"type":"function","name":"shell","parameters":{"type":"object"}}],"reasoning":{"effort":"high"}}`, false},
		{"codex first turn, single user item, no hosted search alone", `{"model":"gpt-Astra","input":[{"type":"message","role":"user","content":"hi"}],"tools":[{"type":"function","name":"shell","parameters":{"type":"object"}}]}`, false},
		{"conversation history", `{"input":[{"type":"message","role":"user","content":"hi"},{"type":"message","role":"assistant","content":"hello"},{"type":"message","role":"user","content":"search again"}],"tools":[{"type":"web_search"}]}`, false},
		{"assistant role single item", `{"input":[{"type":"message","role":"assistant","content":"hi"}],"tools":[{"type":"web_search"}]}`, false},
		{"non-message item type", `{"input":[{"type":"function_call_output","call_id":"c1","output":"x"}],"tools":[{"type":"web_search"}]}`, false},
		{"no tools", `{"input":"today weather"}`, false},
		{"empty tools", `{"input":"today weather","tools":[]}`, false},
		{"unknown tool type", `{"input":"today weather","tools":[{"type":"session_title"}]}`, false},
		{"mixed web_search and other tool", `{"input":"today weather","tools":[{"type":"web_search"},{"type":"x_search"}]}`, false},
		{"input object", `{"input":{"role":"user","content":"hi"},"tools":[{"type":"web_search"}]}`, false},
		{"blank string input", `{"input":"   ","tools":[{"type":"web_search"}]}`, false},
		{"empty input", `{"input":"","tools":[{"type":"web_search"}]}`, false},
		{"missing input", `{"tools":[{"type":"web_search"}]}`, false},
		{"previous_response_id chaining", `{"input":"today weather","previous_response_id":"resp_123","tools":[{"type":"web_search"}]}`, false},
		{"conversation chaining", `{"input":"today weather","conversation":{"id":"conv_1"},"tools":[{"type":"web_search"}]}`, false},

		// The translated Anthropic body and native bodies never match: no top-level input field, and the
		// Anthropic tool entry carries a dated server-tool type the structural check rejects anyway.
		{"translated body (no input field)", `{"max_tokens":8192,"messages":[{"content":[{"text":"广州天气","type":"text"}],"role":"user"}],"model":"grok-search","stream":true,"temperature":0.1,"tools":[{"name":"web_search","type":"web_search_20250305"}],"top_p":0.95}`, false},
		{"native anthropic body", `{"model":"claude-opus-4-8","max_tokens":64,"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"search this"}]}`, false},
		{"non-json", `not json at all`, false},
	}
	for _, tc := range cases {
		if got := isStandaloneSearchRequest([]byte(tc.body)); got != tc.want {
			t.Errorf("%s: isStandaloneSearchRequest = %v, want %v", tc.name, got, tc.want)
		}
	}
}

// ---- End-to-end through the Responses listener ----

// grokSearchReq is the exact client body captured from Grok Build 1.0.98 (flight #41).
const grokSearchReq = `{"input":"广州天气 今天 2026年12月3日 实时天气预报","max_output_tokens":8192,"model":"grok-search","store":false,"temperature":0.10000000149011612,"tools":[{"type":"web_search","filters":{}}],"top_p":0.949999988079071}`

// runResponsesLane posts one Responses-format body through translate.ResponsesHandler(handler) against a
// configured route, and returns the upstream-captured Anthropic body, the client-visible output, and the
// recent-flights JSON once the stream is archived.
func runResponsesLane(t *testing.T, cfg *config.Config, clientBody string) (upstream, clientOut, recent string) {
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

	var captured bodyCapture
	upstreamSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		captured.set(b)
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(http.StatusOK)
		_, _ = io.WriteString(w, testSSEAllBlocks())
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
	return captured.get(), string(out), rec.Body.String()
}

// TestGrokSearchEffortResponsesLane locks the feature end to end: a Grok Build standalone web-search request
// on the shared Responses port gets claudeSearchThinking applied to the translated upstream body (adaptive +
// effort max, sampling knobs dropped) even though the client never sent a thinking shape, the client-visible
// response echoes the applied effort, and the flight carries the [Search] badge without summary flags. Codex
// shares this port; the mixed-tools negative lives in TestCodexTurnNotTreatedAsGrokSearch.
func TestGrokSearchEffortResponsesLane(t *testing.T) {
	upstream, out, recent := runResponsesLane(t, &config.Config{
		MaxRetries:     0,
		TotalBudgetSec: 10,
		Routes: []config.RouteRule{{
			Pattern: "grok*", Model: "deepseek-flash", ClaudeSearchThinking: "max",
		}},
	}, grokSearchReq)

	// Fields the translated body lacked are appended pretty-spaced by jsonutil.SetTopLevelJSONValue,
	// so match the inner pairs only.
	if !strings.Contains(upstream, `"type":"adaptive"`) || !strings.Contains(upstream, `"effort":"max"`) {
		t.Errorf("upstream body missing the adaptive/max rewrite: %s", upstream)
	}
	for _, sub := range []string{`"temperature"`, `"top_p"`} {
		if strings.Contains(upstream, sub) {
			t.Errorf("thinking-on rewrite must drop %s: %s", sub, upstream)
		}
	}
	if !strings.Contains(upstream, `"model":"deepseek-flash"`) {
		t.Errorf("route model rewrite missing: %s", upstream)
	}
	if !strings.Contains(out, `"reasoning":{"effort":"max"}`) {
		t.Errorf("client response should echo the applied effort: %s", out)
	}
	for _, sub := range []string{`"searchMarker":true`, `"searchLevel":""`, `"searchPrompt":""`, `"thinkTo":"max"`} {
		if !strings.Contains(recent, sub) {
			t.Errorf("recent flight missing search badge field %q: %s", sub, recent)
		}
	}
}

// TestCodexTurnNotTreatedAsGrokSearch locks the compatibility boundary: a Codex turn on the same route and
// the same shared port declares function tools alongside hosted web_search and carries its own reasoning
// effort, so the structural detection must not fire — the client's thinking stays at its own level and the
// flight carries no search badge.
func TestCodexTurnNotTreatedAsGrokSearch(t *testing.T) {
	const codexTurn = `{"model":"grok-4.6","input":[{"type":"message","role":"user","content":"hi"}],"tools":[{"type":"web_search"},{"type":"function","name":"shell","parameters":{"type":"object","properties":{}}}],"reasoning":{"effort":"high"}}`
	upstream, out, recent := runResponsesLane(t, &config.Config{
		MaxRetries:     0,
		TotalBudgetSec: 10,
		Routes: []config.RouteRule{{
			Pattern: "grok*", Model: "deepseek-flash", ClaudeSearchThinking: "max",
		}},
	}, codexTurn)

	if strings.Contains(upstream, `"effort":"max"`) {
		t.Errorf("codex turn must not receive the search thinking level: %s", upstream)
	}
	// The thinking shape is what the client's own reasoning produced for this non-adaptive model
	// (enabled + budget), untouched by the search rewrite.
	if !strings.Contains(upstream, `"type":"enabled"`) || !strings.Contains(upstream, `"budget_tokens":16000`) {
		t.Errorf("codex turn's own thinking shape must survive untouched: %s", upstream)
	}
	if strings.Contains(recent, `"searchMarker":true`) {
		t.Errorf("codex turn must not carry the search badge: %s", recent)
	}
	// The client response echoes the client's own effort, never the search level.
	if strings.Contains(out, `"reasoning":{"effort":"max"}`) {
		t.Errorf("client response must echo the client's own effort: %s", out)
	}

	// The adaptive-thinking variant pins the boundary where a false positive would be visible: this client
	// asked for adaptive high, so a structural hit would have rewritten the body to adaptive max.
	const adaptiveTurn = `{"model":"claude-opus-4-8","input":[{"type":"message","role":"user","content":"hi"}],"tools":[{"type":"web_search"},{"type":"function","name":"shell","parameters":{"type":"object"}}],"reasoning":{"effort":"high"}}`
	upstream, _, recent = runResponsesLane(t, &config.Config{
		MaxRetries:     0,
		TotalBudgetSec: 10,
		Routes: []config.RouteRule{{
			Pattern: "claude-opus*", Model: "deepseek-flash", ClaudeSearchThinking: "max",
		}},
	}, adaptiveTurn)
	if !strings.Contains(upstream, `"effort":"high"`) || strings.Contains(upstream, `"effort":"max"`) {
		t.Errorf("adaptive codex turn's own effort must survive untouched: %s", upstream)
	}
	if strings.Contains(recent, `"searchMarker":true`) {
		t.Errorf("adaptive codex turn must not carry the search badge: %s", recent)
	}
}
