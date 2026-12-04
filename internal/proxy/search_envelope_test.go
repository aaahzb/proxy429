package proxy

import (
	"context"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"proxy429/internal/config"
	"proxy429/internal/recorder"
	"proxy429/internal/translate"
	"strings"
	"testing"
	"time"
)

// testSearchBlockPair builds a pair of real search blocks (server_tool_use with query + result block with encrypted_content).
func testSearchBlockPair() (map[string]interface{}, map[string]interface{}) {
	use := map[string]interface{}{
		"type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search",
		"input": map[string]interface{}{"query": "测试查询"},
	}
	res := map[string]interface{}{
		"type": "web_search_tool_result", "tool_use_id": "srvtoolu_1",
		"content": []interface{}{map[string]interface{}{
			"type": "web_search_result", "title": "测试结果",
			"url": "https://example.com/a", "encrypted_content": "ENC_BLOB_123",
		}},
	}
	return use, res
}

// TestSearchEnvelopeFailSoftRetry end-to-end fail-soft: a request carrying a replayed search block, the upstream first
// 400s with tool_call_id (registry doesn't recognize the old id) → the proxy strips blocks and retries immediately → the client gets 200,
// and the second upstream request body contains no search blocks.
func TestSearchEnvelopeFailSoftRetry(t *testing.T) {
	resetStats()
	var rawBodies []string
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		rawBodies = append(rawBodies, string(b))
		if len(rawBodies) == 1 {
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(400)
			fmt.Fprint(w, `{"type":"error","error":{"type":"invalid_request_error","message":"tool_call_id srvtoolu_1 is not found"}}`)
			return
		}
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, testSSEAllBlocks())
	}))
	defer mock.Close()

	config.Store(&config.Config{Upstream: mock.URL, MaxRetries: 0, TotalBudgetSec: 10})

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	reqBody := `{"model":"k3-256k","stream":true,"messages":[` +
		`{"role":"user","content":[{"type":"text","text":"搜下X"}]},` +
		`{"role":"assistant","content":[` +
		`{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search","input":{"query":"X"}},` +
		`{"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[{"type":"web_search_result","title":"t","url":"https://a.cn","encrypted_content":"ENC"}]}]},` +
		`{"role":"user","content":[{"type":"text","text":"追问"}]}]}`
	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json", strings.NewReader(reqBody))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()

	// The 400 isn't passed to the client: the fail-soft retry succeeds with 200.
	if resp.StatusCode != 200 {
		t.Fatalf("客户端状态码=%d, want 200（fail-soft 应兜底）: %s", resp.StatusCode, body)
	}
	// The upstream receives exactly 2 requests: the first with search blocks, the retry stripped bare.
	if len(rawBodies) != 2 {
		t.Fatalf("上游请求数=%d, want 2", len(rawBodies))
	}
	if !strings.Contains(rawBodies[0], "server_tool_use") {
		t.Errorf("首次请求应带搜索块: %s", rawBodies[0])
	}
	if strings.Contains(rawBodies[1], "server_tool_use") || strings.Contains(rawBodies[1], "web_search_tool_result") {
		t.Errorf("重试请求应剥光搜索块: %s", rawBodies[1])
	}
	if !strings.Contains(rawBodies[1], "搜下X") || !strings.Contains(rawBodies[1], "追问") {
		t.Errorf("重试请求丢了正文: %s", rawBodies[1])
	}

	// [剥N] counting: the finished archive should record 2 400-fallback strips (stu+result each count 1).
	recorder.FinishedMu.Lock()
	ff := recorder.Finished[len(recorder.Finished)-1]
	recorder.FinishedMu.Unlock()
	if ff.SearchStripped != 2 {
		t.Errorf("完成流剥块计数=%d, want 2（400 兜底剥 stu+result）", ff.SearchStripped)
	}
}

// TestSearchEnvelopeCutoffLearning end-to-end: the Responses port replays an envelope → upstream 400
// tool_call_id → fallback stripping retries and learns the conversation watermark; same-conversation envelopes older than or exactly at the watermark get
// watermark-stripped directly next turn (upstream 200 on first shot, no search blocks, no 400), envelopes newer than the watermark restore as usual.
// [剥N] counting includes both watermark strips and 400-fallback strips.
func TestSearchEnvelopeCutoffLearning(t *testing.T) {
	resetStats()
	var rawBodies []string
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		rawBodies = append(rawBodies, string(b))
		if len(rawBodies) == 1 {
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(400)
			fmt.Fprint(w, `{"type":"error","error":{"type":"invalid_request_error","message":"tool_call_id srvtoolu_1 is not found"}}`)
			return
		}
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, testSSEAllBlocks())
	}))
	defer mock.Close()

	config.Store(&config.Config{Upstream: mock.URL, MaxRetries: 0, TotalBudgetSec: 10})
	proxy := httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler)))
	defer proxy.Close()

	tri := translate.NewSearchTriple(mock.URL, "k3-256k", "sk-test")
	use, res := testSearchBlockPair()
	// A per-run conversation id keeps the watermark table hermetic without reaching into translate's test hooks.
	convID := fmt.Sprintf("cutoff-learn-%d", time.Now().UnixNano())
	doReq := func(enc string) {
		body := `{"model":"k3-256k","prompt_cache_key":"` + convID + `","input":[` +
			`{"type":"message","role":"user","content":[{"type":"input_text","text":"搜下X"}]},` +
			`{"type":"reasoning","encrypted_content":"` + enc + `"},` +
			`{"type":"message","role":"user","content":[{"type":"input_text","text":"追问"}]}]}`
		req, _ := http.NewRequest("POST", proxy.URL+"/v1/responses", strings.NewReader(body))
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Authorization", "sk-test")
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatalf("请求失败: %v", err)
		}
		b, _ := io.ReadAll(resp.Body)
		resp.Body.Close()
		if resp.StatusCode != 200 {
			t.Fatalf("客户端状态码=%d, want 200: %s", resp.StatusCode, b)
		}
	}
	lastStripped := func() int {
		recorder.FinishedMu.Lock()
		defer recorder.FinishedMu.Unlock()
		return recorder.Finished[len(recorder.Finished)-1].SearchStripped
	}

	// First round: a new envelope restores upstream → upstream 400 → fallback strips 2 blocks, retry 200, watermark set to the envelope's sealing moment.
	t0 := time.Now().Unix()
	doReq(translate.EncodeSearchEnvelopeAt(tri, use, res, t0))
	if len(rawBodies) != 2 {
		t.Fatalf("第一轮上游请求数=%d, want 2（400+兜底重试）", len(rawBodies))
	}
	if !strings.Contains(rawBodies[0], "server_tool_use") || strings.Contains(rawBodies[1], "server_tool_use") {
		t.Errorf("第一轮：首发应带搜索块、重试应剥光: %s / %s", rawBodies[0], rawBodies[1])
	}
	if n := lastStripped(); n != 2 {
		t.Errorf("第一轮剥块计数=%d, want 2（400 兜底）", n)
	}
	if w := translate.SearchCutoffFor(convID); w.Unix() != t0 {
		t.Errorf("对话水位=%v, want 封入时刻 %v", w, time.Unix(t0, 0))
	}

	// Second round: an older envelope from the same conversation → watermark-stripped directly; upstream 200 on first shot with no search blocks (zero 400s).
	doReq(translate.EncodeSearchEnvelopeAt(tri, use, res, t0-60))
	if len(rawBodies) != 3 {
		t.Fatalf("第二轮后上游请求数=%d, want 3（水位剥不撞 400）", len(rawBodies))
	}
	if strings.Contains(rawBodies[2], "server_tool_use") || strings.Contains(rawBodies[2], "web_search_tool_result") {
		t.Errorf("第二轮：水位剥后不应带搜索块上行: %s", rawBodies[2])
	}
	if n := lastStripped(); n != 2 {
		t.Errorf("第二轮剥块计数=%d, want 2（水位剥）", n)
	}

	// Equal-to-watermark round: an envelope sealed exactly at the watermark → watermark-stripped the same (same-age ones are certainly dead; no 400 hit).
	doReq(translate.EncodeSearchEnvelopeAt(tri, use, res, t0))
	if len(rawBodies) != 4 {
		t.Fatalf("等于水位轮后上游请求数=%d, want 4（水位剥不撞 400）", len(rawBodies))
	}
	if strings.Contains(rawBodies[3], "server_tool_use") || strings.Contains(rawBodies[3], "web_search_tool_result") {
		t.Errorf("等于水位轮：水位剥后不应带搜索块上行: %s", rawBodies[3])
	}
	if n := lastStripped(); n != 2 {
		t.Errorf("等于水位轮剥块计数=%d, want 2（水位剥）", n)
	}

	// Third round: an envelope newer than the watermark → restored as usual (search blocks go upstream; the mock already returns 200, no more stripping).
	doReq(translate.EncodeSearchEnvelopeAt(tri, use, res, t0+60))
	if len(rawBodies) != 5 {
		t.Fatalf("第三轮后上游请求数=%d, want 5", len(rawBodies))
	}
	if !strings.Contains(rawBodies[4], "server_tool_use") {
		t.Errorf("第三轮：新于水位的信封应还原上行: %s", rawBodies[4])
	}
	if n := lastStripped(); n != 0 {
		t.Errorf("第三轮剥块计数=%d, want 0（还原被上游收下）", n)
	}
}

// deepseekThinkingMaskBody is DeepSeek's real 400 for a replayed web_search_tool_result in thinking mode
// (field test 2026-12-05): the search blocks are the trigger, the thinking wording is misleading.
const deepseekThinkingMaskBody = `{"type":"error","error":{"type":"invalid_request_error","message":"The ` + "`content[].thinking`" + ` in the thinking mode must be passed back to the API."}}`

// TestSearchEnvelopeThinkingMaskFailSoft: a passthrough request carries Anthropic search blocks, the upstream 400s with
// DeepSeek's thinking-mask wording instead of Kimi's tool_call_id → the same fail-soft fires: blocks stripped, retry, client 200.
func TestSearchEnvelopeThinkingMaskFailSoft(t *testing.T) {
	resetStats()
	var rawBodies []string
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		rawBodies = append(rawBodies, string(b))
		if len(rawBodies) == 1 {
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(400)
			fmt.Fprint(w, deepseekThinkingMaskBody)
			return
		}
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, testSSEAllBlocks())
	}))
	defer mock.Close()

	config.Store(&config.Config{Upstream: mock.URL, MaxRetries: 0, TotalBudgetSec: 10})
	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	reqBody := `{"model":"deepseek-flash","stream":true,"thinking":{"type":"adaptive"},"messages":[` +
		`{"role":"user","content":[{"type":"text","text":"搜下X"}]},` +
		`{"role":"assistant","content":[` +
		`{"type":"thinking","thinking":"Let me search.","signature":"1e94f341-772c-4081-8738-757f77937915"},` +
		`{"type":"server_tool_use","id":"call_00_x","name":"web_search","input":{"query":"X"}},` +
		`{"type":"web_search_tool_result","tool_use_id":"call_00_x","content":[{"type":"web_search_result","title":"t","url":"https://a.cn"}]}]},` +
		`{"role":"user","content":[{"type":"text","text":"追问"}]}]}`
	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json", strings.NewReader(reqBody))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()

	if resp.StatusCode != 200 {
		t.Fatalf("客户端状态码=%d, want 200（thinking 签名兜底应剥块重试）: %s", resp.StatusCode, body)
	}
	if len(rawBodies) != 2 {
		t.Fatalf("上游请求数=%d, want 2", len(rawBodies))
	}
	if strings.Contains(rawBodies[1], "server_tool_use") || strings.Contains(rawBodies[1], "web_search_tool_result") {
		t.Errorf("重试请求应剥光搜索块: %s", rawBodies[1])
	}
	if !strings.Contains(rawBodies[1], `"type":"thinking"`) || !strings.Contains(rawBodies[1], "追问") {
		t.Errorf("重试请求应保留 thinking 与正文: %s", rawBodies[1])
	}
}

// TestSearchEnvelopeThinkingMaskWatermark: the Responses port restores an envelope, the upstream 400s with the thinking-mask
// wording, the stripped retry succeeds → the watermark is learned at the clean head and later older envelopes are
// watermark-stripped without another 400.
func TestSearchEnvelopeThinkingMaskWatermark(t *testing.T) {
	resetStats()
	var rawBodies []string
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		rawBodies = append(rawBodies, string(b))
		if len(rawBodies) == 1 {
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(400)
			fmt.Fprint(w, deepseekThinkingMaskBody)
			return
		}
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, testSSEAllBlocks())
	}))
	defer mock.Close()

	config.Store(&config.Config{Upstream: mock.URL, MaxRetries: 0, TotalBudgetSec: 10})
	proxy := httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler)))
	defer proxy.Close()

	tri := translate.NewSearchTriple(mock.URL, "deepseek-flash", "sk-test")
	use, res := testSearchBlockPair()
	convID := fmt.Sprintf("thinking-mask-water-%d", time.Now().UnixNano())
	doReq := func(enc string) int {
		body := `{"model":"deepseek-flash","prompt_cache_key":"` + convID + `","input":[` +
			`{"type":"message","role":"user","content":[{"type":"input_text","text":"搜下X"}]},` +
			`{"type":"reasoning","encrypted_content":"` + enc + `"},` +
			`{"type":"message","role":"user","content":[{"type":"input_text","text":"追问"}]}]}`
		req, _ := http.NewRequest("POST", proxy.URL+"/v1/responses", strings.NewReader(body))
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Authorization", "sk-test")
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatalf("请求失败: %v", err)
		}
		io.Copy(io.Discard, resp.Body)
		resp.Body.Close()
		return resp.StatusCode
	}

	t0 := time.Now().Unix()
	if code := doReq(translate.EncodeSearchEnvelopeAt(tri, use, res, t0)); code != 200 {
		t.Fatalf("第一轮状态码=%d, want 200（剥块重试应兜底）", code)
	}
	if len(rawBodies) != 2 {
		t.Fatalf("第一轮上游请求数=%d, want 2", len(rawBodies))
	}
	if w := translate.SearchCutoffFor(convID); w.Unix() != t0 {
		t.Errorf("对话水位=%v, want 剥块重试成功后的封入时刻 %v", w, time.Unix(t0, 0))
	}

	if code := doReq(translate.EncodeSearchEnvelopeAt(tri, use, res, t0-60)); code != 200 {
		t.Fatalf("第二轮状态码=%d, want 200", code)
	}
	if len(rawBodies) != 3 {
		t.Fatalf("第二轮后上游请求数=%d, want 3（水位剥不撞 400）", len(rawBodies))
	}
	if strings.Contains(rawBodies[2], "server_tool_use") {
		t.Errorf("第二轮：水位剥后不应带搜索块上行: %s", rawBodies[2])
	}
}

// TestSearchEnvelopeThinkingMaskNoWatermark: the upstream keeps returning the thinking-mask 400 even after the strip
// (the error really was about a missing thinking block) → the client sees the error and no watermark is learned,
// so a later turn still attempts the restore instead of permanently degrading the conversation.
func TestSearchEnvelopeThinkingMaskNoWatermark(t *testing.T) {
	resetStats()
	var rawBodies []string
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		rawBodies = append(rawBodies, string(b))
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(400)
		fmt.Fprint(w, deepseekThinkingMaskBody)
	}))
	defer mock.Close()

	config.Store(&config.Config{Upstream: mock.URL, MaxRetries: 0, TotalBudgetSec: 10})
	proxy := httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler)))
	defer proxy.Close()

	tri := translate.NewSearchTriple(mock.URL, "deepseek-flash", "sk-test")
	use, res := testSearchBlockPair()
	convID := fmt.Sprintf("thinking-mask-nowater-%d", time.Now().UnixNano())
	body := `{"model":"deepseek-flash","prompt_cache_key":"` + convID + `","input":[` +
		`{"type":"message","role":"user","content":[{"type":"input_text","text":"搜下X"}]},` +
		`{"type":"reasoning","encrypted_content":"` + translate.EncodeSearchEnvelopeAt(tri, use, res, time.Now().Unix()) + `"},` +
		`{"type":"message","role":"user","content":[{"type":"input_text","text":"追问"}]}]}`
	req, _ := http.NewRequest("POST", proxy.URL+"/v1/responses", strings.NewReader(body))
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Authorization", "sk-test")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if resp.StatusCode != 400 {
		t.Fatalf("客户端状态码=%d, want 400（剥块没修好，错误应透传）", resp.StatusCode)
	}
	if len(rawBodies) != 2 {
		t.Fatalf("上游请求数=%d, want 2（首发+剥块重试）", len(rawBodies))
	}
	if w := translate.SearchCutoffFor(convID); !w.IsZero() {
		t.Errorf("对话水位=%v, want 零值（剥块没修好不得学习水位）", w)
	}
}

// TestSearchEnvelopeThinkingMaskN2LRescueNoWatermark: the stripped retry is rejected with the same thinking-mask 400
// (the strip did not fix the request), then the n2l fallback disables thinking and that retry succeeds. The success is
// attributable to the n2l retreat, not the strip, so the pending watermark must be dropped, not learned - otherwise
// this conversation's future envelopes would be silently stripped for a cause that was never the search registry.
func TestSearchEnvelopeThinkingMaskN2LRescueNoWatermark(t *testing.T) {
	resetStats()
	var rawBodies []string
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		rawBodies = append(rawBodies, string(b))
		if len(rawBodies) <= 2 {
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(400)
			fmt.Fprint(w, deepseekThinkingMaskBody)
			return
		}
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, testSSEAllBlocks())
	}))
	defer mock.Close()

	config.Store(&config.Config{Upstream: mock.URL, MaxRetries: 0, TotalBudgetSec: 10})

	convID := fmt.Sprintf("thinking-mask-n2l-%d", time.Now().UnixNano())
	restored := time.Now().Add(-90 * time.Second)
	proxy := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		// The Responses translation port hands these down via ctx; a native-port request with the same values
		// exercises the shared forwarding loop (strip → rejected again → n2l retreat → clean head).
		ctx := context.WithValue(r.Context(), translate.CtxKeyNone2Low, translate.N2LTryOn)
		ctx = context.WithValue(ctx, translate.CtxKeySearchReplay, &translate.SearchReplayCtx{ConvID: convID, Restored: []time.Time{restored}})
		handler(w, r.WithContext(ctx))
	}))
	defer proxy.Close()

	reqBody := `{"model":"deepseek-flash","stream":true,"max_tokens":4096,"thinking":{"type":"enabled","budget_tokens":2048},"messages":[` +
		`{"role":"user","content":[{"type":"text","text":"搜下X"}]},` +
		`{"role":"assistant","content":[` +
		`{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search","input":{"query":"X"}},` +
		`{"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[{"type":"web_search_result","title":"t","url":"https://a.cn","encrypted_content":"ENC"}]}]},` +
		`{"role":"user","content":[{"type":"text","text":"追问"}]}]}`
	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json", strings.NewReader(reqBody))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()

	if resp.StatusCode != 200 {
		t.Fatalf("客户端状态码=%d, want 200（n2l 兜底应救活）: %s", resp.StatusCode, body)
	}
	if len(rawBodies) != 3 {
		t.Fatalf("上游请求数=%d, want 3（首发+剥块重试+n2l 重试）", len(rawBodies))
	}
	if strings.Contains(rawBodies[1], "server_tool_use") {
		t.Errorf("第二次请求应剥光搜索块: %s", rawBodies[1])
	}
	if !strings.Contains(rawBodies[2], "disabled") || !strings.Contains(rawBodies[2], "thinking") {
		t.Errorf("第三次请求应携带 thinking disabled: %s", rawBodies[2])
	}
	if w := translate.SearchCutoffFor(convID); !w.IsZero() {
		t.Errorf("对话水位=%v, want 零值（n2l 救活的成功不得归因于剥块）", w)
	}
}
