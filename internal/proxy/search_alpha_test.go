package proxy

import (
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

// runAlphaSearchLane posts one Codex SearchRequest to translate.AlphaSearchHandler(handler) against a
// configured route, returning the upstream-captured Anthropic body, the client-visible SearchResponse,
// and the recent-flights JSON once the inner turn is archived.
func runAlphaSearchLane(t *testing.T, cfg *config.Config, clientBody string) (upstream, clientOut, recent string) {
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
	if cfg.SearchFallback != nil && cfg.SearchFallback.URL == "" {
		cfg.SearchFallback.URL = upstreamSrv.URL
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
	return captured.get(), string(out), rec.Body.String()
}

// alphaSearchReqWithHistory is a Codex SearchRequest carrying conversation input. The structural Grok
// signature deliberately requires one fresh query, so this body does NOT match isStandaloneSearchRequest;
// only the endpoint's context marker can make claudeSearchThinking apply.
const alphaSearchReqWithHistory = `{
	"id":"search_1",
	"model":"gpt-5-codex",
	"input":[
		{"type":"message","role":"user","content":"earlier question"},
		{"type":"message","role":"assistant","content":"earlier answer"},
		{"type":"message","role":"user","content":"find the release notes"}
	],
	"commands":{"search_query":[{"q":"Go 1.25 release notes"}]}
}`

// TestCodexAlphaSearchEffortDirectRoute locks the new shape end to end: claudeSearchThinking on the route
// serving Codex's /alpha/search turn rewrites the internal turn to adaptive+effort, drops the sampling
// knobs, and badges the flight as a standalone search — even though the SearchRequest's history defeats the
// structural detector.
func TestCodexAlphaSearchEffortDirectRoute(t *testing.T) {
	upstream, out, recent := runAlphaSearchLane(t, &config.Config{
		MaxRetries:     0,
		TotalBudgetSec: 10,
		Routes: []config.RouteRule{{
			Pattern: "gpt-5*", Model: "deepseek-flash", ClaudeSearchThinking: "max",
		}},
	}, alphaSearchReqWithHistory)

	// Fields the translated body lacked are appended pretty-spaced by jsonutil.SetTopLevelJSONValue,
	// so match the inner pairs only.
	if !strings.Contains(upstream, `"type":"adaptive"`) || !strings.Contains(upstream, `"effort":"max"`) {
		t.Errorf("alpha-search turn missing the adaptive/max rewrite: %s", upstream)
	}
	for _, sub := range []string{`"temperature"`, `"top_p"`} {
		if strings.Contains(upstream, sub) {
			t.Errorf("thinking-on rewrite must drop %s: %s", sub, upstream)
		}
	}
	if !strings.Contains(upstream, `"model":"deepseek-flash"`) {
		t.Errorf("route model rewrite missing: %s", upstream)
	}
	if !strings.Contains(out, `"output"`) || !strings.Contains(out, "https://example.com/a") {
		t.Errorf("client should receive the SearchResponse with sources: %s", out)
	}
	for _, sub := range []string{`"searchMarker":true`, `"searchLevel":""`, `"searchPrompt":""`, `"thinkTo":"max"`} {
		if !strings.Contains(recent, sub) {
			t.Errorf("recent flight missing search badge field %q: %s", sub, recent)
		}
	}
}

// TestCodexAlphaSearchEffortSearchFallback locks the same rewrite on the no_search diversion: the matched
// route lacks search capability, so the internal turn goes to search_fallback and that fallback's
// claudeSearchThinking applies.
func TestCodexAlphaSearchEffortSearchFallback(t *testing.T) {
	upstream, _, recent := runAlphaSearchLane(t, &config.Config{
		MaxRetries:     0,
		TotalBudgetSec: 10,
		Routes:         []config.RouteRule{{Pattern: "gpt-5*", NoSearch: true}},
		SearchFallback: &config.SearchRoute{Model: "deepseek-flash", ClaudeSearchThinking: "low"},
	}, alphaSearchReqWithHistory)

	if !strings.Contains(upstream, `"type":"adaptive"`) || !strings.Contains(upstream, `"effort":"low"`) {
		t.Errorf("search-fallback alpha turn missing the adaptive/low rewrite: %s", upstream)
	}
	if !strings.Contains(upstream, `"model":"deepseek-flash"`) {
		t.Errorf("search-fallback model rewrite missing: %s", upstream)
	}
	for _, sub := range []string{`"searchMarker":true`, `"thinkTo":"low"`} {
		if !strings.Contains(recent, sub) {
			t.Errorf("recent flight missing search badge field %q: %s", sub, recent)
		}
	}
}

// TestCodexAlphaSearchWithoutThinkingConfig pins the default: no claudeSearchThinking means the internal
// turn keeps the shape it was synthesized with (no injected adaptive effort).
func TestCodexAlphaSearchWithoutThinkingConfig(t *testing.T) {
	upstream, _, _ := runAlphaSearchLane(t, &config.Config{
		MaxRetries:     0,
		TotalBudgetSec: 10,
		Routes:         []config.RouteRule{{Pattern: "gpt-5*", Model: "deepseek-flash"}},
	}, alphaSearchReqWithHistory)

	if strings.Contains(upstream, `"effort":"max"`) || strings.Contains(upstream, `"effort":"low"`) {
		t.Errorf("unconfigured alpha turn must not receive a search thinking level: %s", upstream)
	}
}
