package translate

import (
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"proxy429/internal/config"
	"proxy429/internal/jsonutil"
	"strings"
	"testing"
)

// alphaSearchTestConfig installs an empty config so serveResponses can run its routing helpers.
func alphaSearchTestConfig(t *testing.T) {
	t.Helper()
	old := config.Current()
	config.Store(&config.Config{})
	t.Cleanup(func() { config.Store(old) })
}

// TestAlphaSearchExecutesQueriesThroughPipeline verifies the config-only Codex web search path end to end:
// a SearchRequest's search_query is turned into a Responses request carrying the hosted web_search tool, the
// translation pipeline runs it, and the tool text + source URLs come back in Codex's SearchResponse shape.
func TestAlphaSearchExecutesQueriesThroughPipeline(t *testing.T) {
	alphaSearchTestConfig(t)

	var upstream map[string]interface{}
	next := func(w http.ResponseWriter, r *http.Request) {
		raw, _ := io.ReadAll(r.Body)
		if err := json.Unmarshal(raw, &upstream); err != nil {
			t.Errorf("upstream body is not JSON: %v", err)
		}
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(http.StatusOK)
		_, _ = io.WriteString(w, testSSEAllBlocks())
	}
	srv := httptest.NewServer(AlphaSearchHandler(next))
	defer srv.Close()

	requestBody := `{
		"id": "search_1",
		"model": "client-native-model",
		"input": [{"type":"message","role":"user","content":[{"type":"input_text","text":"最近的 Go 发布说明"}]}],
		"commands": {"search_query": [{"q":"Go 1.25 release notes","recency":30,"domains":["go.dev"]}]}
	}`
	resp, err := http.Post(srv.URL+"/v1/alpha/search", "application/json", strings.NewReader(requestBody))
	if err != nil {
		t.Fatalf("POST alpha/search: %v", err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		body, _ := io.ReadAll(resp.Body)
		t.Fatalf("status=%d body=%s", resp.StatusCode, body)
	}
	var got struct {
		Output  string `json:"output"`
		Results []struct {
			Type  string `json:"type"`
			RefID string `json:"ref_id"`
			URL   string `json:"url"`
		} `json:"results"`
	}
	if err := json.NewDecoder(resp.Body).Decode(&got); err != nil {
		t.Fatalf("decode SearchResponse: %v", err)
	}
	if !strings.Contains(got.Output, "答案在这") {
		t.Errorf("output should carry the model's search summary, got %q", got.Output)
	}
	if len(got.Results) != 1 {
		t.Fatalf("results=%+v, want one source URL", got.Results)
	}
	if got.Results[0].Type != "text_result" || got.Results[0].URL != "https://example.com/a" || got.Results[0].RefID != "https://example.com/a" {
		t.Errorf("result=%+v, want text_result with ref_id=url=https://example.com/a", got.Results[0])
	}

	// The internal turn keeps the client's own model name and declares the hosted search tool; the
	// command (including recency/domain hints) plus the recent input reach the upstream.
	if model := jsonutil.ObjStr(upstream, "model"); model != "client-native-model" {
		t.Errorf("upstream model=%q, want the client's native name", model)
	}
	tools := jsonutil.AsArr(upstream["tools"])
	if len(tools) != 1 || jsonutil.ObjStr(jsonutil.AsObj(tools[0]), "type") != "web_search_20250305" {
		t.Errorf("upstream tools=%v, want one hosted web_search tool", tools)
	}
	if sys := jsonutil.ObjStr(upstream, "system"); !strings.Contains(sys, "web-search backend") {
		t.Errorf("upstream system prompt missing search instructions: %q", sys)
	}
	upstreamJSON, _ := json.Marshal(upstream)
	for _, want := range []string{"Go 1.25 release notes", "within the last 30 days", "go.dev", "最近的 Go 发布说明"} {
		if !strings.Contains(string(upstreamJSON), want) {
			t.Errorf("upstream request missing %q: %s", want, upstreamJSON)
		}
	}
}

// TestAlphaSearchOpenAndFindLiteralURLs verifies direct page commands: a literal URL is fetched and text
// extracted with scripts/styles/tags removed; no model turn is started.
func TestAlphaSearchOpenAndFindLiteralURLs(t *testing.T) {
	alphaSearchTestConfig(t)
	page := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		_, _ = io.WriteString(w, `<!doctype html><html><head><title>Proxy Docs</title><style>.secret{color:red}</style></head><body><h1>Proxy429</h1><p>The install command is go test ./...</p><script>alert(1)</script></body></html>`)
	}))
	defer page.Close()

	nextCalled := false
	next := func(w http.ResponseWriter, r *http.Request) {
		nextCalled = true
		w.WriteHeader(http.StatusInternalServerError)
	}
	body := fmt.Sprintf(`{"id":"s2","model":"client-native-model","commands":{"open":[{"ref_id":%q}],"find":[{"ref_id":%q,"pattern":"install"}]}}`, page.URL, page.URL)
	req := httptest.NewRequest(http.MethodPost, "http://127.0.0.1/v1/alpha/search", strings.NewReader(body))
	req.RemoteAddr = "127.0.0.1:5555"
	rec := httptest.NewRecorder()
	AlphaSearchHandler(next)(rec, req)

	if nextCalled {
		t.Fatal("literal-URL open/find must not start a model turn")
	}
	if rec.Code != http.StatusOK {
		t.Fatalf("status=%d body=%s", rec.Code, rec.Body.String())
	}
	var got struct {
		Output  string `json:"output"`
		Results []struct {
			URL string `json:"url"`
		} `json:"results"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &got); err != nil {
		t.Fatalf("decode: %v", err)
	}
	for _, want := range []string{"Proxy429", "Proxy Docs", "install command is go test"} {
		if !strings.Contains(got.Output, want) {
			t.Errorf("output missing %q: %q", want, got.Output)
		}
	}
	for _, banned := range []string{"alert(1)", ".secret"} {
		if strings.Contains(got.Output, banned) {
			t.Errorf("output should have scripts/styles stripped, found %q", banned)
		}
	}
	if len(got.Results) != 1 || got.Results[0].URL != page.URL {
		t.Errorf("results=%+v, want the fetched page URL", got.Results)
	}
}

// TestAlphaSearchUnresolvableRef explains unknown references instead of failing the whole call.
func TestAlphaSearchUnresolvableRef(t *testing.T) {
	alphaSearchTestConfig(t)
	next := func(w http.ResponseWriter, r *http.Request) { t.Error("model turn must not start without a query") }
	req := httptest.NewRequest(http.MethodPost, "http://127.0.0.1/v1/alpha/search",
		strings.NewReader(`{"id":"s3","model":"client-native-model","commands":{"open":[{"ref_id":"turn0search0"}]}}`))
	req.RemoteAddr = "127.0.0.1:5555"
	rec := httptest.NewRecorder()
	AlphaSearchHandler(next)(rec, req)

	if rec.Code != http.StatusOK {
		t.Fatalf("status=%d body=%s", rec.Code, rec.Body.String())
	}
	if !strings.Contains(rec.Body.String(), "only literal http(s) URLs are resolvable") {
		t.Errorf("output should explain the unresolvable reference: %s", rec.Body.String())
	}
}

// TestAlphaSearchRejectsEmptyCommands verifies a request with nothing executable is a client error.
func TestAlphaSearchRejectsEmptyCommands(t *testing.T) {
	alphaSearchTestConfig(t)
	next := func(w http.ResponseWriter, r *http.Request) { t.Error("model turn must not start without a query") }
	req := httptest.NewRequest(http.MethodPost, "http://127.0.0.1/v1/alpha/search",
		strings.NewReader(`{"id":"s4","model":"client-native-model","commands":{}}`))
	req.RemoteAddr = "127.0.0.1:5555"
	rec := httptest.NewRecorder()
	AlphaSearchHandler(next)(rec, req)
	if rec.Code != http.StatusBadRequest {
		t.Fatalf("status=%d body=%s, want 400", rec.Code, rec.Body.String())
	}
}

// TestAlphaSearchGuards verifies the endpoint is local-only and POST-only, like the Responses listener.
func TestAlphaSearchGuards(t *testing.T) {
	alphaSearchTestConfig(t)
	h := AlphaSearchHandler(func(w http.ResponseWriter, r *http.Request) {})

	remote := httptest.NewRequest(http.MethodPost, "http://127.0.0.1/v1/alpha/search", strings.NewReader(`{}`))
	remote.RemoteAddr = "192.0.2.9:1234"
	rec := httptest.NewRecorder()
	h(rec, remote)
	if rec.Code != http.StatusForbidden {
		t.Errorf("remote status=%d, want 403", rec.Code)
	}

	get := httptest.NewRequest(http.MethodGet, "http://127.0.0.1/v1/alpha/search", nil)
	get.RemoteAddr = "127.0.0.1:5555"
	rec = httptest.NewRecorder()
	h(rec, get)
	if rec.Code != http.StatusMethodNotAllowed {
		t.Errorf("GET status=%d, want 405", rec.Code)
	}
}

// TestAlphaTimeAt verifies offset parsing (including half-hour and negative zones).
func TestAlphaTimeAt(t *testing.T) {
	if s := alphaTimeAt("+05:30"); !strings.Contains(s, "UTC+05:30") || strings.Contains(s, "Invalid") {
		t.Errorf("+05:30 => %q", s)
	}
	if s := alphaTimeAt("-05:00"); !strings.Contains(s, "UTC-05:00") || strings.Contains(s, "Invalid") {
		t.Errorf("-05:00 => %q", s)
	}
	if s := alphaTimeAt("nonsense"); !strings.Contains(s, "Invalid UTC offset") {
		t.Errorf("nonsense => %q", s)
	}
}
