package proxy

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"proxy429/internal/config"
	"proxy429/internal/jsonutil"
	"proxy429/internal/recorder"
	"proxy429/internal/translate"
	"reflect"
	"strings"
	"sync"
	"testing"
	"time"
)

// TestTrafficRTCountsUpstreamBytes: the shared client's transport wrapper counts request body bytes sent
// upstream (bytesUp) and response body bytes returned from upstream (bytesDown), whatever the path.
func TestTrafficRTCountsUpstreamBytes(t *testing.T) {
	resetStats()
	up := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		io.Copy(io.Discard, r.Body)
		w.Header().Set("Content-Type", "text/plain")
		w.Write([]byte("0123456789"))
	}))
	defer up.Close()
	c := &http.Client{Transport: recorder.TrafficRT{Base: http.DefaultTransport}}
	body := []byte(`{"hello":"upstream"}`)
	resp, err := c.Post(up.URL, "application/json", bytes.NewReader(body))
	if err != nil {
		t.Fatalf("POST through trafficRT failed: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()
	if got := recorder.Stats.BytesUp.Load(); got != int64(len(body)) {
		t.Errorf("bytesUp=%d, want %d (request body bytes)", got, len(body))
	}
	if got := recorder.Stats.BytesDown.Load(); got != 10 {
		t.Errorf("bytesDown=%d, want 10 (response body bytes)", got)
	}
}

// resetStats clears the global stats so tests don't affect each other.
func resetStats() {
	recorder.Stats.Mu.Lock()
	recorder.Stats.Active = 0
	recorder.Stats.Waiting = 0
	recorder.Stats.CacheRead = 0
	recorder.Stats.CacheCreation = 0
	recorder.Stats.InputTokens = 0
	recorder.Stats.OutputTokens = 0
	recorder.Stats.BytesUp.Store(0)
	recorder.Stats.BytesDown.Store(0)
	recorder.Stats.StatusRetries.Store(0)
	recorder.Stats.ClassifierRewrites.Store(0)
	recorder.Stats.ClassifierHits.Store(0)
	recorder.Stats.ClassifierHitsCC.Store(0)
	recorder.Stats.ClassifierHitsCodex.Store(0)
	recorder.Stats.ClassifierHitsGrok.Store(0)
	recorder.Stats.ClassifierRewritesCC.Store(0)
	recorder.Stats.ClassifierRewritesCodex.Store(0)
	recorder.Stats.ClassifierRewritesGrok.Store(0)
	recorder.Stats.ResetSampleCap(0) // Clear the "recent N" latency/throughput samples
	recorder.Stats.Mu.Unlock()

	// The flight registry and log buffer are reset too (handlers always register flights; the map must not be nil).
	recorder.Flights.Mu.Lock()
	recorder.Flights.M = make(map[uint64]*recorder.Flight)
	recorder.Flights.NextID.Store(0)
	recorder.Flights.Mu.Unlock()

	recorder.LogBuf.Mu.Lock()
	recorder.LogBuf.Lines = make([]string, 0, recorder.MaxLogBuf)
	recorder.LogBuf.Head = 0
	recorder.LogBuf.Len = 0
	recorder.LogBuf.Mu.Unlock()

	recorder.FinishedMu.Lock()
	recorder.Finished = nil
	recorder.LineageArchive = nil
	recorder.CacheObsMap = map[string]*recorder.CacheObsEntry{}
	recorder.FinishedMu.Unlock()
}

func TestParseSSEStatsMessageStart(t *testing.T) {
	resetStats()
	var last, lastIn, lastCR, lastCC int64
	var saw bool
	recorder.ParseSSEStats([]byte(`data: {"type":"message_start","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":5,"cache_creation_input_tokens":3,"output_tokens":1}}}`), &last, &lastIn, &lastCR, &lastCC, &saw)
	if recorder.Stats.CacheRead != 5 {
		t.Errorf("cacheRead=%d want 5", recorder.Stats.CacheRead)
	}
	if recorder.Stats.CacheCreation != 3 {
		t.Errorf("cacheCreation=%d want 3", recorder.Stats.CacheCreation)
	}
	if recorder.Stats.InputTokens != 10 {
		t.Errorf("input=%d want 10", recorder.Stats.InputTokens)
	}
	if recorder.Stats.OutputTokens != 1 {
		t.Errorf("output=%d want 1", recorder.Stats.OutputTokens)
	}
	if last != 1 || lastCC != 3 {
		t.Errorf("last=%d lastCC=%d want 1/3", last, lastCC)
	}
	if saw {
		t.Error("message_start 不应置 sawDeltaUsage")
	}
}

func TestParseSSEStatsOutputDelta(t *testing.T) {
	resetStats()
	var last, lastIn, lastCR, lastCC int64
	var saw bool
	// Single stream: output_tokens is cumulative 1→10→20→50; the global should record only the final 50 (sum of deltas).
	recorder.ParseSSEStats([]byte(`data: {"type":"message_start","message":{"usage":{"output_tokens":1}}}`), &last, &lastIn, &lastCR, &lastCC, &saw)
	recorder.ParseSSEStats([]byte(`data: {"type":"message_delta","usage":{"output_tokens":10}}`), &last, &lastIn, &lastCR, &lastCC, &saw)
	recorder.ParseSSEStats([]byte(`data: {"type":"message_delta","usage":{"output_tokens":20}}`), &last, &lastIn, &lastCR, &lastCC, &saw)
	recorder.ParseSSEStats([]byte(`data: {"type":"message_delta","usage":{"output_tokens":50}}`), &last, &lastIn, &lastCR, &lastCC, &saw)
	if recorder.Stats.OutputTokens != 50 {
		t.Errorf("output=%d want 50", recorder.Stats.OutputTokens)
	}
}

func TestParseSSEStatsMultiStream(t *testing.T) {
	resetStats()
	var lastA, lastB, inA, inB, crA, crB, ccA, ccB int64
	var sawA, sawB bool
	// Two concurrent streams each keep their own lastOutput; the global accumulates both currents: 100+30=130.
	recorder.ParseSSEStats([]byte(`data: {"type":"message_delta","usage":{"output_tokens":100}}`), &lastA, &inA, &crA, &ccA, &sawA)
	recorder.ParseSSEStats([]byte(`data: {"type":"message_delta","usage":{"output_tokens":30}}`), &lastB, &inB, &crB, &ccB, &sawB)
	if recorder.Stats.OutputTokens != 130 {
		t.Errorf("output=%d want 130", recorder.Stats.OutputTokens)
	}
}

func TestParseSSEStatsIgnoresNonData(t *testing.T) {
	resetStats()
	var last, lastIn, lastCR, lastCC int64
	var saw bool
	recorder.ParseSSEStats([]byte(`event: content_block_delta`), &last, &lastIn, &lastCR, &lastCC, &saw)
	recorder.ParseSSEStats([]byte(`data: [DONE]`), &last, &lastIn, &lastCR, &lastCC, &saw)
	recorder.ParseSSEStats([]byte(``), &last, &lastIn, &lastCR, &lastCC, &saw)
	recorder.ParseSSEStats([]byte(`data: {"type":"content_block_delta","delta":{"text":"x"}}`), &last, &lastIn, &lastCR, &lastCC, &saw)
	if recorder.Stats.OutputTokens != 0 || recorder.Stats.CacheRead != 0 {
		t.Errorf("非 usage 事件不应计数: output=%d cacheRead=%d", recorder.Stats.OutputTokens, recorder.Stats.CacheRead)
	}
}

// Regression: when both message_start and message_delta carry input_tokens / cache_read,
// take the last-occurring value (later overwrites earlier), don't accumulate. Kimi field measurement: start=45814, delta=1270.
func TestParseSSEStatsUsageNoDoubleCount(t *testing.T) {
	resetStats()
	var last, lastIn, lastCR, lastCC int64
	var saw bool
	recorder.ParseSSEStats([]byte(`data: {"type":"message_start","message":{"usage":{"input_tokens":45814,"cache_read_input_tokens":9000,"output_tokens":1}}}`), &last, &lastIn, &lastCR, &lastCC, &saw)
	recorder.ParseSSEStats([]byte(`data: {"type":"message_delta","usage":{"input_tokens":1270,"cache_read_input_tokens":200,"output_tokens":50}}`), &last, &lastIn, &lastCR, &lastCC, &saw)
	if recorder.Stats.InputTokens != 1270 {
		t.Errorf("input=%d want 1270 (取最后值，非 max)", recorder.Stats.InputTokens)
	}
	if recorder.Stats.CacheRead != 200 {
		t.Errorf("cacheRead=%d want 200 (取最后值)", recorder.Stats.CacheRead)
	}
	if recorder.Stats.OutputTokens != 50 {
		t.Errorf("output=%d want 50", recorder.Stats.OutputTokens)
	}
	// last should also be the final value
	if lastIn != 1270 || lastCR != 200 || last != 50 {
		t.Errorf("last=%d/%d/%d want 1270/200/50", lastIn, lastCR, last)
	}
}

// Missing fields keep the old value: message_delta without input_tokens must not overwrite it with 0.
func TestParseSSEStatsUsageMissingField(t *testing.T) {
	resetStats()
	var last, lastIn, lastCR, lastCC int64
	var saw bool
	recorder.ParseSSEStats([]byte(`data: {"type":"message_start","message":{"usage":{"input_tokens":100,"cache_read_input_tokens":50,"output_tokens":1}}}`), &last, &lastIn, &lastCR, &lastCC, &saw)
	// message_delta carries only output_tokens; input/cache_read are missing and should stay 100/50
	recorder.ParseSSEStats([]byte(`data: {"type":"message_delta","usage":{"output_tokens":80}}`), &last, &lastIn, &lastCR, &lastCC, &saw)
	if recorder.Stats.InputTokens != 100 {
		t.Errorf("input=%d want 100 (缺失字段不应覆盖)", recorder.Stats.InputTokens)
	}
	if recorder.Stats.CacheRead != 50 {
		t.Errorf("cacheRead=%d want 50 (缺失字段不应覆盖)", recorder.Stats.CacheRead)
	}
	if recorder.Stats.OutputTokens != 80 {
		t.Errorf("output=%d want 80", recorder.Stats.OutputTokens)
	}
	if !saw {
		t.Error("带 usage 的 message_delta 应置 sawDeltaUsage")
	}
}

// sawDeltaUsage flag: set only by a message_delta carrying usage (real usage split arriving);
// message_start / other events don't set it. Aggregate stats rely on this flag to count only complete responses.
func TestParseSSEStatsDeltaUsageMarker(t *testing.T) {
	resetStats()
	var last, lastIn, lastCR, lastCC int64
	var saw bool
	recorder.ParseSSEStats([]byte(`data: {"type":"message_start","message":{"usage":{"input_tokens":2899,"cache_read_input_tokens":0,"output_tokens":1}}}`), &last, &lastIn, &lastCR, &lastCC, &saw)
	if saw {
		t.Error("message_start 不应置 sawDeltaUsage")
	}
	recorder.ParseSSEStats([]byte(`data: {"type":"message_delta","usage":{"input_tokens":0,"cache_read_input_tokens":2899,"output_tokens":16}}`), &last, &lastIn, &lastCR, &lastCC, &saw)
	if !saw {
		t.Error("带 usage 的 message_delta 应置 sawDeltaUsage")
	}
}

// Interrupted-stream rollback: when the stream breaks after only message_start (Kimi field measurement: start.input includes cache_read, start.cr=0),
// the estimate already added to the global must roll back exactly, otherwise the whole context gets counted as uncached input and the aggregate hit rate drops.
func TestRollbackUsageStats(t *testing.T) {
	resetStats()
	var last, lastIn, lastCR, lastCC int64
	var saw bool
	recorder.ParseSSEStats([]byte(`data: {"type":"message_start","message":{"usage":{"input_tokens":2899,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"output_tokens":1}}}`), &last, &lastIn, &lastCR, &lastCC, &saw)
	if recorder.Stats.InputTokens != 2899 || recorder.Stats.OutputTokens != 1 {
		t.Fatalf("中断前: in=%d out=%d want 2899/1", recorder.Stats.InputTokens, recorder.Stats.OutputTokens)
	}
	recorder.RollbackUsageStats(lastIn, lastCR, lastCC, last)
	if recorder.Stats.InputTokens != 0 || recorder.Stats.CacheRead != 0 || recorder.Stats.CacheCreation != 0 || recorder.Stats.OutputTokens != 0 {
		t.Errorf("回滚后应全零: in=%d cr=%d cc=%d out=%d", recorder.Stats.InputTokens, recorder.Stats.CacheRead, recorder.Stats.CacheCreation, recorder.Stats.OutputTokens)
	}
}

func TestParseNonStreamUsage(t *testing.T) {
	// Anthropic non-streaming (classifier response)
	in, cr, cc, out, ok := recorder.ParseNonStreamUsage([]byte(`{"type":"message","content":[{"type":"text","text":"x"}],"usage":{"input_tokens":143,"cache_read_input_tokens":61568,"cache_creation_input_tokens":7,"output_tokens":5}}`))
	if !ok || in != 143 || cr != 61568 || cc != 7 || out != 5 {
		t.Errorf("anthropic: ok=%v in=%d cr=%d cc=%d out=%d want 143/61568/7/5", ok, in, cr, cc, out)
	}
	// OpenAI style (prompt_tokens/completion_tokens, no cache_*)
	in, cr, cc, out, ok = recorder.ParseNonStreamUsage([]byte(`{"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":50}}`))
	if !ok || in != 100 || cr != 0 || cc != 0 || out != 50 {
		t.Errorf("openai: ok=%v in=%d cr=%d cc=%d out=%d want 100/0/0/50", ok, in, cr, cc, out)
	}
	// No usage field
	_, _, _, _, ok = recorder.ParseNonStreamUsage([]byte(`{"foo":"bar"}`))
	if ok {
		t.Errorf("no usage: should return ok=false")
	}
	// Non-JSON
	_, _, _, _, ok = recorder.ParseNonStreamUsage([]byte(`not json`))
	if ok {
		t.Errorf("non-json: should return ok=false")
	}
}

func TestAddModelUsage(t *testing.T) {
	recorder.Stats.Mu.Lock()
	recorder.Stats.ModelStats = nil
	recorder.Stats.Mu.Unlock()
	recorder.Stats.AddModelUsage("deepseek-v4", 100, 200, 20, 50)
	recorder.Stats.AddModelUsage("kimi", 10, 500, 0, 5)
	recorder.Stats.AddModelUsage("deepseek-v4", 50, 100, 10, 30)
	// Empty model name / all-zero should be ignored
	recorder.Stats.AddModelUsage("", 1, 2, 3, 4)
	recorder.Stats.AddModelUsage("zero", 0, 0, 0, 0)
	got := recorder.Stats.SnapshotModelStats()
	if len(got) != 2 {
		t.Fatalf("want 2 models, got %d: %+v", len(got), got)
	}
	// Descending by total: deepseek-v4=150+300+30+80=560, kimi=10+500+0+5=515
	if got[0].Model != "deepseek-v4" {
		t.Errorf("first should be deepseek-v4 (total 560), got %s", got[0].Model)
	}
	ds := got[0]
	if ds.Input != 150 || ds.CacheRead != 300 || ds.CacheCreation != 30 || ds.Output != 80 {
		t.Errorf("deepseek-v4累加错: in=%d cr=%d cc=%d out=%d want 150/300/30/80", ds.Input, ds.CacheRead, ds.CacheCreation, ds.Output)
	}
	// Cleanup
	recorder.Stats.Mu.Lock()
	recorder.Stats.ModelStats = nil
	recorder.Stats.Mu.Unlock()
}

// cacheHitRate matches Claude Code's cache-hit algorithm:
// cache_read / (input + cache_read + cache_creation).
func TestCacheHitRate(t *testing.T) {
	cases := []struct {
		cr, in, cc int64
		want       string
	}{
		{50, 40, 10, "50.0%"},     // 50/(40+50+10)=50%
		{5, 10, 3, "27.8%"},       // 5/18≈27.78%
		{0, 0, 0, "-"},            // No usage data
		{0, 0, 7, "0.0%"},         // Writes without any hits
		{9000, 45814, 0, "16.4%"}, // Kimi field-measured magnitude: 9000/54814
	}
	for _, c := range cases {
		if got := recorder.CacheHitRate(c.cr, c.in, c.cc); got != c.want {
			t.Errorf("cacheHitRate(%d,%d,%d)=%q want %q", c.cr, c.in, c.cc, got, c.want)
		}
	}
}

func TestHumanNum(t *testing.T) {
	cases := []struct {
		in   int64
		want string
	}{
		{0, "0"}, {999, "999"}, {1234, "1.2k"}, {1500, "1.5k"}, {1000000, "1.00M"}, {2500000, "2.50M"},
	}
	for _, c := range cases {
		if got := recorder.HumanNum(c.in); got != c.want {
			t.Errorf("humanNum(%d)=%q want %q", c.in, got, c.want)
		}
	}
}

func TestHumanBytes(t *testing.T) {
	cases := []struct {
		in   int64
		want string
	}{
		{0, "0B"}, {512, "512B"}, {1024, "1.0KB"}, {2048, "2.0KB"}, {1024 * 1024, "1.00MB"}, {int64(1.5 * 1024 * 1024), "1.50MB"},
	}
	for _, c := range cases {
		if got := recorder.HumanBytes(c.in); got != c.want {
			t.Errorf("humanBytes(%d)=%q want %q", c.in, got, c.want)
		}
	}
}

// TestRecentLatency verifies weighted throughput and average first-byte latency calculations.
func TestRecentLatency(t *testing.T) {
	resetStats()
	recorder.Stats.ResetSampleCap(3)
	// 3 samples: first-byte 100/200/300ms, streaming 1000/2000/3000ms, output 10/20/30 tokens
	recorder.Stats.PushFirstByte(100)
	recorder.Stats.PushThroughput(1000, 10)
	recorder.Stats.PushFirstByte(200)
	recorder.Stats.PushThroughput(2000, 20)
	recorder.Stats.PushFirstByte(300)
	recorder.Stats.PushThroughput(3000, 30)
	avgFB, tps := recorder.Stats.RecentLatency()
	// Average first-byte = (100+200+300)/3 = 200ms
	if avgFB != 200 {
		t.Errorf("avgFB=%v want 200", avgFB)
	}
	// Weighted throughput = (10+20+30) / ((1000+2000+3000)/1000) = 60/6 = 10 tok/s
	if tps != 10 {
		t.Errorf("tps=%v want 10", tps)
	}
}

// TestRecentLatencyRingOverwrite verifies the ring buffer overwrites the oldest sample past capacity.
func TestRecentLatencyRingOverwrite(t *testing.T) {
	resetStats()
	recorder.Stats.ResetSampleCap(2)
	recorder.Stats.PushFirstByte(100)
	recorder.Stats.PushThroughput(1000, 10)
	recorder.Stats.PushFirstByte(200)
	recorder.Stats.PushThroughput(1000, 20)
	recorder.Stats.PushFirstByte(300)
	recorder.Stats.PushThroughput(1000, 30) // Capacity 2; overwrites the 1st sample (100,10)
	avgFB, tps := recorder.Stats.RecentLatency()
	// Window holds 200/300: average first-byte = 250ms
	if avgFB != 250 {
		t.Errorf("avgFB=%v want 250（环形覆盖后）", avgFB)
	}
	// Throughput = (20+30)/(2000/1000) = 25 tok/s
	if tps != 25 {
		t.Errorf("tps=%v want 25", tps)
	}
}

// TestRecentLatencyEmpty verifies 0 is returned with no samples.
func TestRecentLatencyEmpty(t *testing.T) {
	resetStats()
	recorder.Stats.ResetSampleCap(5)
	avgFB, tps := recorder.Stats.RecentLatency()
	if avgFB != 0 || tps != 0 {
		t.Errorf("空窗口 avgFB=%v tps=%v want 0,0", avgFB, tps)
	}
}

// TestHandlerLatencySampling end-to-end: after a normal stream (case C) finishes pass-through,
// first-byte latency and token/s are sampled into the sliding window and recentLatency returns non-zero.
func TestHandlerLatencySampling(t *testing.T) {
	resetStats()
	// Mock upstream: returns an SSE stream with usage (message_start -> message_delta -> [DONE]).
	// The sleeps simulate real first-byte latency and streaming duration, avoiding a too-fast local run being truncated to 0 by Milliseconds().
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "text/event-stream")
		time.Sleep(15 * time.Millisecond) // Simulate "awaiting first byte"
		w.WriteHeader(200)
		f := w.(http.Flusher)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\n")
		f.Flush()
		time.Sleep(25 * time.Millisecond) // Simulate streaming output
		fmt.Fprint(w, "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":50}}\n\n")
		f.Flush()
		fmt.Fprint(w, "data: [DONE]\n\n")
		f.Flush()
	}))
	defer mock.Close()

	config.Store(&config.Config{
		Upstream:           mock.URL,
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"x","messages":[{"role":"user","content":"hi"}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	avgFB, tps := recorder.Stats.RecentLatency()
	if avgFB <= 0 {
		t.Errorf("avgFB=%v want >0（应采样到首字延迟）", avgFB)
	}
	if tps <= 0 {
		t.Errorf("tps=%v want >0（应采样到 token/s）", tps)
	}
	t.Logf("采样结果: 首字 %.2fms, %.1f tok/s", avgFB, tps)
}

// TestCountTokensFlightTag verifies the /v1/messages/count_tokens probe stream: the upstream response passes through verbatim,
// the finished archive carries the countTokens flag (the web model column shows the [count_tokens] prefix from it),
// and the response body (top-level input_tokens, no usage key, no data: lines) doesn't pollute aggregate stats.
func TestCountTokensFlightTag(t *testing.T) {
	resetStats()
	// Mock upstream: the real count_tokens response shape — a single top-level input_tokens field.
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		fmt.Fprint(w, `{"input_tokens":42}`)
	}))
	defer mock.Close()

	config.Store(&config.Config{Upstream: mock.URL, MaxRetries: 0, TotalBudgetSec: 10})

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+countTokensPath, "application/json",
		strings.NewReader(`{"model":"x","messages":[{"role":"user","content":"hi"}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("状态码 = %d（应为 200），响应: %s", resp.StatusCode, body)
	}
	if string(body) != `{"input_tokens":42}` {
		t.Errorf("响应体 = %q（应原样透传上游）", body)
	}

	// The handler defer archives before response EOF; the finished list here must contain this stream.
	recorder.FinishedMu.Lock()
	if len(recorder.Finished) == 0 {
		recorder.FinishedMu.Unlock()
		t.Fatal("完成流列表为空（handler defer 应已归档本流）")
	}
	ff := recorder.Finished[len(recorder.Finished)-1]
	recorder.FinishedMu.Unlock()
	if !ff.CountTokens {
		t.Error("完成流缺 countTokens 标记（网页将无法区分探针与空响应）")
	}
	if !strings.Contains(string(ff.Content), `"input_tokens":42`) {
		t.Errorf("完成流内容 = %q（应含 tee 下来的上游原文）", ff.Content)
	}

	// Stats immunity: input/output must both stay 0 (parseSSEStats needs data: prefixes,
	// parseNonStreamUsage needs a top-level usage key; the count_tokens response has neither).
	recorder.Stats.Mu.Lock()
	in, out := recorder.Stats.InputTokens, recorder.Stats.OutputTokens
	recorder.Stats.Mu.Unlock()
	if in != 0 || out != 0 {
		t.Errorf("count_tokens 响应污染了统计: input=%d output=%d（应均为 0）", in, out)
	}
}

// TestAddFinishedTotalMs verifies the finished-archive totalMs column: totalMs counts from flight creation
// (proxy received the downstream request) to archiving (handler returns, response fully sent downstream), and shares ended's clock.
func TestAddFinishedTotalMs(t *testing.T) {
	f := &recorder.Flight{ID: recorder.Flights.NextID.Add(1), Start: time.Now().Add(-123 * time.Millisecond)}
	recorder.AddFinished(f)
	recorder.FinishedMu.Lock()
	ff := recorder.Finished[len(recorder.Finished)-1]
	recorder.FinishedMu.Unlock()
	if ff.ID != f.ID {
		t.Fatalf("归档末位 id=%d, want %d", ff.ID, f.ID)
	}
	if ff.TotalMs < 123 {
		t.Errorf("totalMs=%d, want ≥123（应为 flight 建立到归档的耗时）", ff.TotalMs)
	}
	if ff.Ended.Before(f.Start) {
		t.Errorf("ended=%v 不应早于 start=%v", ff.Ended, f.Start)
	}
}

// TestAddFinishedAttempts verifies the finished archive keeps the attempt count (the data source of the status column's [重试N次]):
// flight.attempt is archived as-is — first-try success = 1, 2 retries = 3.
func TestAddFinishedAttempts(t *testing.T) {
	f := &recorder.Flight{ID: recorder.Flights.NextID.Add(1), Start: time.Now()}
	f.Attempt.Store(3)
	recorder.AddFinished(f)
	recorder.FinishedMu.Lock()
	ff := recorder.Finished[len(recorder.Finished)-1]
	recorder.FinishedMu.Unlock()
	if ff.Attempts != 3 {
		t.Errorf("attempts=%d, want 3（重试 2 次）", ff.Attempts)
	}
}

// TestFlightAttemptMs verifies current-attempt timing: attemptStart=0 (in retry backoff) returns -1; once sent it returns the awaited milliseconds.
func TestFlightAttemptMs(t *testing.T) {
	f := &recorder.Flight{}
	if got := f.AttemptMs(); got != -1 {
		t.Fatalf("attemptStart=0 应返回 -1（退避中），got %d", got)
	}
	f.AttemptStart.Store(time.Now().Add(-1500 * time.Millisecond).UnixNano())
	if got := f.AttemptMs(); got < 1400 || got > 5000 {
		t.Fatalf("attemptMs 应约 1500ms，got %d", got)
	}
}

// TestHasCatchAllRoute verifies the pattern:"*" catch-all determination (with a catch-all, the top-level upstream may be empty).
func TestHasCatchAllRoute(t *testing.T) {
	if config.HasCatchAllRoute(nil) {
		t.Errorf("空 routes 不应判定有兜底")
	}
	if config.HasCatchAllRoute([]config.RouteRule{{Pattern: "claude-*"}}) {
		t.Errorf("普通通配 claude-* 不应判定有兜底")
	}
	if !config.HasCatchAllRoute([]config.RouteRule{{Pattern: "claude-*"}, {Pattern: "*"}}) {
		t.Errorf("含 pattern:\"*\" 应判定有兜底")
	}
}

// TestClearStatsFinished verifies 「清空统计」 also clears the finished-streams list (in-flight streams and stream numbering untouched).
func TestClearStatsFinished(t *testing.T) {
	recorder.FinishedMu.Lock()
	recorder.Finished = append(recorder.Finished, recorder.FinishedFlight{ID: 999999})
	recorder.FinishedMu.Unlock()
	clearStats(&config.Config{RecentSampleWindow: 5})
	recorder.FinishedMu.Lock()
	n := len(recorder.Finished)
	recorder.FinishedMu.Unlock()
	if n != 0 {
		t.Errorf("clearStats 后 finished 剩 %d 条, want 0", n)
	}
}

// TestClearStatsUpstreamBytes verifies 「清空统计」 zeroes the upstream-traffic counters (bytesUp/bytesDown).
func TestClearStatsUpstreamBytes(t *testing.T) {
	recorder.Stats.BytesUp.Store(123)
	recorder.Stats.BytesDown.Store(456)
	clearStats(&config.Config{RecentSampleWindow: 5})
	if got := recorder.Stats.BytesUp.Load(); got != 0 {
		t.Errorf("clearStats 后 bytesUp=%d, want 0", got)
	}
	if got := recorder.Stats.BytesDown.Load(); got != 0 {
		t.Errorf("clearStats 后 bytesDown=%d, want 0", got)
	}
}

// TestHeatSlotRotation pins the 15-minute ring semantics: slots are keyed by absolute unix/900 slot number,
// and writing a position whose stored slot number is stale (48h later lands on the same position) zeroes it first.
func TestHeatSlotRotation(t *testing.T) {
	recorder.HeatMu.Lock()
	recorder.Heat = [recorder.HeatSlots]recorder.HeatSlot{}
	recorder.HeatMu.Unlock()

	t0 := time.Unix(900*200000, 0) // arbitrary slot-aligned instant
	recorder.HeatAdd(t0, 3, 100, 200, 10, 20)
	recorder.HeatAdd(t0, 2, 50, 60, 5, 5)
	if got := recorder.HeatAt(t0); got != [5]int64{5, 150, 260, 15, 25} {
		t.Fatalf("同一槽累计=%v, want [5 150 260 15 25]", got)
	}
	// Same ring position 192 slots (48h) later: the stale entry must be zeroed before recording.
	later := t0.Add(recorder.HeatSlots * 15 * time.Minute)
	recorder.HeatAdd(later, 1, 7, 8, 0, 0)
	if got := recorder.HeatAt(later); got != [5]int64{1, 7, 8, 0, 0} {
		t.Fatalf("过期槽未清零: %v, want [1 7 8 0 0]", got)
	}
	if got := recorder.HeatAt(t0); got != [5]int64{} {
		t.Fatalf("旧槽仍可读: %v, want 全零", got)
	}
}

// TestHeatPersistenceRoundTrip pins heatmap.dat persistence: saved slots reload into the ring, and slots
// older than the 48h window are dropped on load.
func TestHeatPersistenceRoundTrip(t *testing.T) {
	dir := t.TempDir()
	old := config.CurrentConfigPath()
	config.SetCurrentPath(filepath.Join(dir, "config.json"))
	defer config.SetCurrentPath(old)

	recorder.HeatMu.Lock()
	recorder.Heat = [recorder.HeatSlots]recorder.HeatSlot{}
	recorder.HeatMu.Unlock()

	now := time.Now()
	recent := now.Add(-30 * time.Minute)
	recorder.HeatAdd(recent, 4, 200, 300, 40, 60)
	recorder.HeatAdd(now, 1, 2, 3, 4, 5)
	if err := recorder.HeatSave(); err != nil {
		t.Fatalf("heatSave: %v", err)
	}
	recorder.HeatMu.Lock()
	recorder.Heat = [recorder.HeatSlots]recorder.HeatSlot{}
	recorder.HeatMu.Unlock()
	if err := recorder.HeatLoad(); err != nil {
		t.Fatalf("heatLoad: %v", err)
	}
	if got := recorder.HeatAt(recent); got != [5]int64{4, 200, 300, 40, 60} {
		t.Errorf("半小时前的槽未恢复: %v", got)
	}
	if got := recorder.HeatAt(now); got != [5]int64{1, 2, 3, 4, 5} {
		t.Errorf("当前槽未恢复: %v", got)
	}

	// A slot exactly 48h old is outside the window and must be dropped on load.
	recorder.HeatMu.Lock()
	recorder.Heat = [recorder.HeatSlots]recorder.HeatSlot{}
	recorder.HeatMu.Unlock()
	ancient := now.Add(-recorder.HeatSlots * 15 * time.Minute)
	recorder.HeatAdd(ancient, 9, 9, 9, 9, 9)
	if err := recorder.HeatSave(); err != nil {
		t.Fatalf("heatSave: %v", err)
	}
	recorder.HeatMu.Lock()
	recorder.Heat = [recorder.HeatSlots]recorder.HeatSlot{}
	recorder.HeatMu.Unlock()
	if err := recorder.HeatLoad(); err != nil {
		t.Fatalf("heatLoad: %v", err)
	}
	if got := recorder.HeatAt(ancient); got != [5]int64{} {
		t.Errorf("过期槽应被丢弃: %v", got)
	}

	// A v1 file (half-hour slot scale) is rejected wholesale: the slot numbering changed with the 15-minute cells.
	if err := os.WriteFile(filepath.Join(dir, "heatmap.dat"), []byte(`{"v":1,"slots":[{"slot":1,"req":9}]}`), 0644); err != nil {
		t.Fatalf("write v1: %v", err)
	}
	recorder.HeatMu.Lock()
	recorder.Heat = [recorder.HeatSlots]recorder.HeatSlot{}
	recorder.HeatMu.Unlock()
	if err := recorder.HeatLoad(); err != nil {
		t.Fatalf("heatLoad: %v", err)
	}
	for i, e := range recorder.Heat {
		if e.Slot != 0 {
			t.Fatalf("v1 文件应整体拒绝, 槽 %d = %+v", i, e)
		}
	}
}

// TestHeatPathUsesDatName pins the heatmap persistence file name: heatmap.dat, never a .json name —
// a .json sibling gets picked up by listConfigFilesIn and shows up in the tray/web config switchers.
func TestHeatPathUsesDatName(t *testing.T) {
	dir := t.TempDir()
	old := config.CurrentConfigPath()
	config.SetCurrentPath(filepath.Join(dir, "config.json"))
	defer config.SetCurrentPath(old)

	if got := filepath.Base(recorder.HeatPath()); got != "heatmap.dat" {
		t.Fatalf("热图文件名应为 heatmap.dat(避免被配置切换枚举识别), got %s", got)
	}
}

// TestHeatLegacyJSONMigration pins the one-time rename: a legacy heatmap.json next to the active config is
// renamed to heatmap.dat on load with its data preserved, so it disappears from the config switchers.
func TestHeatLegacyJSONMigration(t *testing.T) {
	dir := t.TempDir()
	old := config.CurrentConfigPath()
	config.SetCurrentPath(filepath.Join(dir, "config.json"))
	defer config.SetCurrentPath(old)

	recorder.HeatMu.Lock()
	recorder.Heat = [recorder.HeatSlots]recorder.HeatSlot{}
	recorder.HeatMu.Unlock()

	slot := time.Now().Unix() / 900
	legacy := filepath.Join(dir, "heatmap.json")
	body := []byte(fmt.Sprintf(`{"v":2,"slots":[{"slot":%d,"req":7,"out":70,"in":30,"up":1,"down":2}]}`, slot))
	if err := os.WriteFile(legacy, body, 0644); err != nil {
		t.Fatalf("write legacy: %v", err)
	}
	if err := recorder.HeatLoad(); err != nil {
		t.Fatalf("heatLoad: %v", err)
	}
	if got := recorder.HeatAt(time.Unix(slot*900, 0)); got != [5]int64{7, 70, 30, 1, 2} {
		t.Errorf("旧 heatmap.json 的数据应迁入环形缓冲: %v", got)
	}
	if _, err := os.Stat(legacy); !os.IsNotExist(err) {
		t.Errorf("迁移后旧 heatmap.json 应消失(否则仍会被配置切换枚举识别)")
	}
	if _, err := os.Stat(filepath.Join(dir, "heatmap.dat")); err != nil {
		t.Errorf("迁移后应存在 heatmap.dat: %v", err)
	}
}

// TestClearStatsHeat verifies 清空统计 also zeroes the activity heatmap ring.
func TestClearStatsHeat(t *testing.T) {
	recorder.HeatMu.Lock()
	recorder.Heat = [recorder.HeatSlots]recorder.HeatSlot{}
	recorder.HeatMu.Unlock()
	recorder.HeatAdd(time.Now(), 2, 10, 20, 5, 5)
	clearStats(&config.Config{RecentSampleWindow: 5})
	if got := recorder.HeatAt(time.Now()); got != [5]int64{} {
		t.Errorf("clearStats 后热图槽=%v, want 全零", got)
	}
}

// TestMarkClientGone499 verifies archived status codes follow upstream bookkeeping: 499 only asks "did the upstream finish sending"
// (delivered), consistent with the upstream provider's backend view; local errors and non-200 statuses are unaffected.
func TestMarkClientGone499(t *testing.T) {
	mark := func(status int, delivered, cancelCtx bool) int {
		f := &recorder.Flight{ID: recorder.Flights.NextID.Add(1), Start: time.Now(), Status: status}
		if delivered {
			f.Delivered.Store(true)
		}
		ctx := context.Background()
		if cancelCtx {
			c, cancel := context.WithCancel(context.Background())
			cancel() // Simulate a downstream disconnect (ctx already cancelled at handler wrap-up defer time)
			ctx = c
		}
		recorder.MarkClientGone(f, ctx)
		recorder.AddFinished(f)
		recorder.FinishedMu.Lock()
		got := recorder.Finished[len(recorder.Finished)-1].Status
		recorder.FinishedMu.Unlock()
		return got
	}

	if got := mark(200, false, true); got != 499 {
		t.Errorf("上游流没发完、下游断开 status=%d, want 499", got)
	}
	if got := mark(200, false, false); got != 499 {
		t.Errorf("上游流没发完就结束（重试用尽等，非下游原因）status=%d, want 499", got)
	}
	if got := mark(200, true, true); got != 200 {
		t.Errorf("上游发完后下游才断开（Codex 收完即关连接）status=%d, want 200", got)
	}
	if got := mark(200, true, false); got != 200 {
		t.Errorf("完全正常 status=%d, want 200", got)
	}
	if got := mark(0, false, true); got != 499 {
		t.Errorf("等上游响应期间下游取消 status=%d, want 499（请求已发到上游被中止）", got)
	}
	if got := mark(0, false, false); got != 0 {
		t.Errorf("本地错误（未触达上游）status=%d, want 0（不受 499 校正影响）", got)
	}
	if got := mark(429, false, true); got != 429 {
		t.Errorf("非 200 上游状态 status=%d, want 429（不动）", got)
	}
}

// TestForwardDeliveredOnMessageStop verifies pass-through's complete-delivery marker: reading message_stop marks
// delivered (when the client disconnects right after receiving everything, upstream EOF often never arrives, so we can't wait for EOF); a mid-stream upstream error doesn't mark it.
func TestForwardDeliveredOnMessageStop(t *testing.T) {
	resetStats()
	sseFull := "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\n" +
		"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n" +
		"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"

	run := func(body io.Reader) *recorder.Flight {
		f := &recorder.Flight{ID: recorder.Flights.NextID.Add(1), Start: time.Now()}
		resp := &http.Response{StatusCode: 200, Header: http.Header{}, Body: io.NopCloser(body)}
		rec := httptest.NewRecorder()
		forward(rec, resp, nil, bufio.NewReader(resp.Body), f, false)
		return f
	}

	if f := run(strings.NewReader(sseFull)); !f.Delivered.Load() {
		t.Error("含 message_stop 的完整流应标记 delivered")
	}
	// Stream breaks midway (non-EOF error read): not marked (the wrap-up defer re-marks such streams as 499).
	if f := run(&errAfterReader{b: []byte("event: message_start\ndata: {\"type\":\"message_start\"}\n\n"), err: io.ErrUnexpectedEOF}); f.Delivered.Load() {
		t.Error("上游流中途出错不应标记 delivered")
	}
}

// errAfterReader returns the given error after b is fully read, simulating a mid-stream upstream break (not a clean EOF).
type errAfterReader struct {
	b   []byte
	err error
}

func (r *errAfterReader) Read(p []byte) (int, error) {
	if len(r.b) == 0 {
		return 0, r.err
	}
	n := copy(p, r.b)
	r.b = r.b[n:]
	return n, nil
}

// TestParseToolCallName locks SSE-line tool-name extraction: content_block_start of tool_use/server_tool_use
// returns the name; text blocks, web_search_tool_result (contains a tool_use_id substring but the block type isn't a call),
// non-data lines, [DONE], and bad JSON all return empty.
func TestParseToolCallName(t *testing.T) {
	cases := []struct{ line, want string }{
		{`data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"Read","input":{}}}`, "Read"},
		{`data: {"type":"content_block_start","index":0,"content_block":{"type":"server_tool_use","id":"s1","name":"web_search","input":{}}}`, "web_search"},
		{`data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}`, ""},
		{`data: {"type":"content_block_start","index":2,"content_block":{"type":"web_search_tool_result","tool_use_id":"s1","content":[]}}`, ""},
		{`data: {"type":"message_stop"}`, ""},
		{`data: [DONE]`, ""},
		{`event: content_block_start`, ""},
		{`data: {garbage content_block_start tool_use`, ""},
		{"", ""},
	}
	for _, c := range cases {
		if got := recorder.ParseToolCallName([]byte(c.line)); got != c.want {
			t.Errorf("parseToolCallName(%q)=%q, want %q", c.line, got, c.want)
		}
	}
}

// TestParseToolEmptySignals locks the *0 empty-args detection across parsers: start carrying index/input,
// input_json_delta fragments, content_block_stop's index, and the terminal empty-args state of Responses output_item.done's
// three item kinds (function_call looks at arguments, custom_tool_call at input,
// web_search_call at action's query+sources).
func TestParseToolEmptySignals(t *testing.T) {
	// start: index and start's own input must both be captured (a complete server_tool_use block directly concludes non-empty)
	ts, ok := recorder.ParseToolCallStart([]byte(`data: {"type":"content_block_start","index":3,"content_block":{"type":"server_tool_use","id":"s1","name":"web_search","input":{"query":"q"}}}`))
	if !ok || ts.Index != 3 || ts.Name != "web_search" || recorder.IsEmptyArgsJSON(string(ts.Input)) {
		t.Errorf("parseToolCallStart 非空 input=%+v ok=%v", ts, ok)
	}
	// delta: only input_json_delta counts, text_delta doesn't
	idx, partial, ok := recorder.ParseToolArgsDelta([]byte(`data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"a\":"}}`))
	if !ok || idx != 2 || partial != `{"a":` {
		t.Errorf("parseToolArgsDelta=(%d,%q,%v)", idx, partial, ok)
	}
	if _, _, ok := recorder.ParseToolArgsDelta([]byte(`data: {"type":"content_block_delta","index":2,"delta":{"type":"text_delta","text":"x"}}`)); ok {
		t.Error("text_delta 不应认作参数 delta")
	}
	// stop: only the index is needed
	if idx, ok := recorder.ParseToolBlockStop([]byte(`data: {"type":"content_block_stop","index":2}`)); !ok || idx != 2 {
		t.Errorf("parseToolBlockStop=(%d,%v)", idx, ok)
	}
	// Responses done: terminal empty-args state of the three item kinds
	doneCases := []struct {
		line  string
		id    string
		empty bool
		ok    bool
	}{
		{`data: {"type":"response.output_item.done","item":{"id":"f1","type":"function_call","name":"Read","arguments":"{\"file_path\":\"/a\"}"}}`, "f1", false, true},
		{`data: {"type":"response.output_item.done","item":{"id":"f2","type":"function_call","name":"Ls","arguments":"{}"}}`, "f2", true, true},
		{`data: {"type":"response.output_item.done","item":{"id":"f3","type":"function_call","name":"Ls","arguments":""}}`, "f3", true, true},
		{`data: {"type":"response.output_item.done","item":{"id":"c1","type":"custom_tool_call","name":"apply_patch","input":"*** Patch"}}`, "c1", false, true},
		{`data: {"type":"response.output_item.done","item":{"id":"w1","type":"web_search_call","action":{"type":"search","query":"q","sources":[{"url":"https://a.cn"}]}}}`, "w1", false, true},
		{`data: {"type":"response.output_item.done","item":{"id":"w2","type":"web_search_call","action":{"type":"search"}}}`, "w2", true, true},
		{`data: {"type":"response.output_item.done","item":{"id":"m1","type":"message"}}`, "", false, false},
		{`data: {"type":"response.output_item.added","item":{"id":"f1","type":"function_call","name":"Read"}}`, "", false, false},
	}
	for _, c := range doneCases {
		id, empty, ok := recorder.ParseResponsesToolDone([]byte(c.line))
		if id != c.id || empty != c.empty || ok != c.ok {
			t.Errorf("parseResponsesToolDone(%q)=(%q,%v,%v), want (%q,%v,%v)", c.line, id, empty, ok, c.id, c.empty, c.ok)
		}
	}
	// isEmptyArgsJSON boundaries
	for _, s := range []string{"", "{}", " { } ", "null", "\n\t"} {
		if !recorder.IsEmptyArgsJSON(s) {
			t.Errorf("isEmptyArgsJSON(%q) 应为 true", s)
		}
	}
	for _, s := range []string{`{"a":1}`, `"{}"`, `["x"]`} {
		if recorder.IsEmptyArgsJSON(s) {
			t.Errorf("isEmptyArgsJSON(%q) 应为 false", s)
		}
	}
}

// TestForwardToolCallCount end-to-end pass-through path: each content_block_start of tool_use/server_tool_use
// counts once, same-name repeats merge; toolCallsTag outputs in first-appearance order — a single call shows *1 (arguments
// arriving via input_json_delta), a single call with an empty args object shows *0, multiple calls show the raw *N.
func TestForwardToolCallCount(t *testing.T) {
	resetStats()
	sse := "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\n" +
		"data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Read\",\"input\":{}}}\n\n" +
		"data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"file_path\\\":\\\"/a\\\"}\"}}\n\n" +
		"data: {\"type\":\"content_block_stop\",\"index\":0}\n\n" +
		"data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t2\",\"name\":\"Edit\",\"input\":{}}}\n\n" +
		"data: {\"type\":\"content_block_stop\",\"index\":1}\n\n" +
		"data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t3\",\"name\":\"Edit\",\"input\":{}}}\n\n" +
		"data: {\"type\":\"content_block_stop\",\"index\":2}\n\n" +
		"data: {\"type\":\"content_block_start\",\"index\":3,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"s1\",\"name\":\"web_search\",\"input\":{}}}\n\n" +
		"data: {\"type\":\"message_stop\"}\n\n"
	f := &recorder.Flight{ID: recorder.Flights.NextID.Add(1), Start: time.Now()}
	resp := &http.Response{StatusCode: 200, Header: http.Header{}, Body: io.NopCloser(strings.NewReader(sse))}
	rec := httptest.NewRecorder()
	forward(rec, resp, nil, bufio.NewReader(resp.Body), f, false)
	// Read single with args→*1; Edit twice with empty args still shows the raw count *2; web_search single empty-args→*0
	// (index 3 has no content_block_stop: at stream wrap-up, unclosed calls are judged empty from received content).
	if got, want := f.ToolCallsTag(), "[Read*1][Edit*2][web_search*0]"; got != want {
		t.Errorf("toolCallsTag=%q, want %q", got, want)
	}
}

// TestToolCallsTag locks formatting boundaries: no calls → empty string, empty names ignored, same-name counts merge keeping first-appearance order;
// a single call shows *1, a single empty-args call shows *0, multiple calls show the raw *N (empty-args marks don't affect it).
func TestToolCallsTag(t *testing.T) {
	f := &recorder.Flight{}
	if got := f.ToolCallsTag(); got != "" {
		t.Errorf("无工具调用 want 空串, got %q", got)
	}
	f.NoteToolCall("") // Empty names ignored
	f.NoteToolCall("Bash")
	f.NoteToolCall("Read")
	f.NoteToolCall("Bash")
	f.NoteToolCall("Bash")
	if got, want := f.ToolCallsTag(), "[Bash*3][Read*1]"; got != want {
		t.Errorf("toolCallsTag=%q, want %q", got, want)
	}
	f.NoteToolCallEmpty("Read")   // Single call with empty args → *0
	f.NoteToolCallEmpty("Bash")   // Multiple calls show the raw *N; empty-args marks don't affect it
	f.NoteToolCallEmpty("Nobody") // Uncounted tools: ignored
	if got, want := f.ToolCallsTag(), "[Bash*3][Read*0]"; got != want {
		t.Errorf("toolCallsTag=%q, want %q", got, want)
	}
}

// setCfg sets the test config (maybeRewriteClassifier reads config.Current): thinkingOff maps to
// classifier_route.classifier_thinking="off"; false leaves the classifier route unset (requests pass through untouched).
func setCfg(thinkingOff bool) {
	var cr *config.ClassifierRoute
	if thinkingOff {
		cr = &config.ClassifierRoute{ClassifierThinking: "off"}
	}
	config.Store(&config.Config{ClassifierRoute: cr})
}

// parseBody parses a JSON body into a map.
func parseBody(t *testing.T, b []byte) map[string]interface{} {
	t.Helper()
	var p map[string]interface{}
	if err := json.Unmarshal(b, &p); err != nil {
		t.Fatalf("unmarshal: %v", err)
	}
	return p
}

// TestMaybeRewriteClassifierString verifies a string system matching the classifier disables thinking.
func TestMaybeRewriteClassifierString(t *testing.T) {
	resetStats()
	setCfg(true)
	body := []byte(`{"model":"x","system":"You are a security monitor. Check this.","thinking":{"type":"enabled","budget_tokens":1024},"reasoning_effort":"high","reasoning":{"effort":"high"},"max_tokens":2048,"messages":[]}`)
	rw, _ := maybeRewriteClassifier(body)
	p := parseBody(t, rw)
	if th, _ := p["thinking"].(map[string]interface{}); th["type"] != "disabled" {
		t.Errorf("thinking=%v want type=disabled", p["thinking"])
	}
	if p["reasoning_effort"] != "none" {
		t.Errorf("reasoning_effort=%v want none", p["reasoning_effort"])
	}
	if _, ok := p["reasoning"]; ok {
		t.Errorf("reasoning 应被删除，got %v", p["reasoning"])
	}
	// max_tokens is never touched: the original value is kept.
	if mt, _ := p["max_tokens"].(float64); mt != 2048 {
		t.Errorf("max_tokens=%v want 2048（不动）", p["max_tokens"])
	}
}

// TestMaybeRewriteClassifierArray verifies an array system matching the classifier disables thinking.
func TestMaybeRewriteClassifierArray(t *testing.T) {
	resetStats()
	setCfg(true)
	body := []byte(`{"system":[{"type":"text","text":"You are a security monitor."}],"thinking":{"type":"enabled"},"max_tokens":1024}`)
	out, _ := maybeRewriteClassifier(body)
	p := parseBody(t, out)
	if th, _ := p["thinking"].(map[string]interface{}); th["type"] != "disabled" {
		t.Errorf("thinking=%v want type=disabled", p["thinking"])
	}
	// The original body has no reasoning_effort; the rewrite should append it.
	if p["reasoning_effort"] != "none" {
		t.Errorf("reasoning_effort=%v want none（应追加到 body）", p["reasoning_effort"])
	}
	// Key order preserved: original fields first, reasoning_effort appended at the end.
	want := []string{"system", "thinking", "max_tokens", "reasoning_effort"}
	if keys := topLevelKeys(t, out); !reflect.DeepEqual(keys, want) {
		t.Errorf("key 顺序:\n got %v\nwant %v", keys, want)
	}
}

// TestMaybeRewriteClassifierNonClassifier verifies ordinary requests (system doesn't match) aren't rewritten.
func TestMaybeRewriteClassifierNonClassifier(t *testing.T) {
	resetStats()
	setCfg(true)
	body := []byte(`{"system":"You are a helpful assistant.","thinking":{"type":"enabled"},"max_tokens":1024}`)
	if out, _ := maybeRewriteClassifier(body); !bytes.Equal(body, out) {
		t.Errorf("普通请求不应被改写")
	}
}

// TestMaybeRewriteClassifierDisabled verifies no rewriting when the toggle is off.
func TestMaybeRewriteClassifierDisabled(t *testing.T) {
	resetStats()
	setCfg(false)
	body := []byte(`{"system":"You are a security monitor.","thinking":{"type":"enabled"},"max_tokens":1024}`)
	if out, _ := maybeRewriteClassifier(body); !bytes.Equal(body, out) {
		t.Errorf("classifier_thinking 未配 off 时不应改写")
	}
}

// TestMaybeRewriteClassifierPreservesOrder verifies the rewrite preserves original key order (no reordering).
// This is the core of the bug fix: the old implementation's json.Unmarshal into a map + Marshal reordered keys alphabetically.
func TestMaybeRewriteClassifierPreservesOrder(t *testing.T) {
	resetStats()
	setCfg(true)
	// Deliberately uses a non-alphabetical key order (model first, messages after).
	body := []byte(`{"model":"x","system":"You are a security monitor.","thinking":{"type":"enabled"},"reasoning_effort":"high","reasoning":{"effort":"high"},"max_tokens":2048,"messages":[]}`)
	out, _ := maybeRewriteClassifier(body)
	// reasoning is deleted; the rest keep their original order.
	want := []string{"model", "system", "thinking", "reasoning_effort", "max_tokens", "messages"}
	if keys := topLevelKeys(t, out); !reflect.DeepEqual(keys, want) {
		t.Errorf("key 顺序:\n got %v\nwant %v", keys, want)
	}
}

// TestDetectClassifierSource locks the per-source fingerprint split: Claude Code's safety classifier
// (system prefix "You are a security monitor"), Codex's two auto-review requests (blocking guardian
// "You are judging one planned coding-agent action." and the async reviewer "You are acting as a
// first-step asynchronous security reviewer."), and Grok Build's auto-mode permission classifier
// ("You review a command that a coding agent wants to run on its user's machine.") are recognized as
// classifier sources; ordinary requests match none.
func TestDetectClassifierSource(t *testing.T) {
	tests := []struct {
		name string
		body string
		want config.ClassifierSource
	}{
		{"cc string system", `{"system":"You are a security monitor. Check this.","messages":[]}`, config.ClassifierCC},
		{"cc array system", `{"system":[{"type":"text","text":"You are a security monitor."}],"messages":[]}`, config.ClassifierCC},
		{"codex guardian", `{"system":"You are judging one planned coding-agent action.\nAssess the exact action.","messages":[]}`, config.ClassifierCodex},
		{"codex guardian array", `{"system":[{"type":"text","text":"You are judging one planned coding-agent action."}],"messages":[]}`, config.ClassifierCodex},
		{"codex async reviewer", `{"system":"You are acting as a first-step asynchronous security reviewer. Your decisions are non-blocking.","messages":[]}`, config.ClassifierCodex},
		{"grok auto mode", `{"system":"You review a command that a coding agent wants to run on its user's machine. Decide whether it can run now.","messages":[]}`, config.ClassifierGrok},
		{"grok auto mode array", `{"system":[{"type":"text","text":"You review a command that a coding agent wants to run on its user's machine."}],"messages":[]}`, config.ClassifierGrok},
		{"prefix not at start", `{"system":"Note: You are a security monitor.","messages":[]}`, config.ClassifierNone},
		{"ordinary system", `{"system":"You are a helpful assistant.","messages":[]}`, config.ClassifierNone},
		{"no system field", `{"messages":[]}`, config.ClassifierNone},
	}
	for _, tc := range tests {
		if got := detectClassifier([]byte(tc.body)); got != tc.want {
			t.Errorf("%s: detectClassifier=%v, want %v", tc.name, got, tc.want)
		}
	}
}

// TestMaybeRewriteClassifierLow verifies the "low" policy's off phase: requests already thinking-off pass through
// byte-identical and uncounted (the mode is already enforced — under "low" the upgrade point owns that one real
// rewrite), and requests already thinking-low pass through untouched and uncounted, both judged by the
// Anthropic-native thinking knobs alone; everything else is normalized to thinking-off (the post-route quiet
// upgrade then raises it to low upstream).
func TestMaybeRewriteClassifierLow(t *testing.T) {
	setLow := func() {
		config.Store(&config.Config{ClassifierRoute: &config.ClassifierRoute{ClassifierThinking: "low"}})
	}

	// "low" = first normalize to thinking-off (the same edit as "off"), then the post-route quiet upgrade
	// raises it to low upstream. maybeRewriteClassifier only performs the off phase.
	t.Run("adaptive with high effort normalized to off", func(t *testing.T) {
		resetStats()
		setLow()
		body := []byte(`{"model":"x","system":"You are a security monitor.","thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"reasoning":{"effort":"high"},"reasoning_effort":"high","max_tokens":2048,"messages":[]}`)
		out, _ := maybeRewriteClassifier(body)
		p := parseBody(t, out)
		if th, _ := p["thinking"].(map[string]interface{}); th["type"] != "disabled" {
			t.Errorf("thinking=%v want disabled (off phase)", p["thinking"])
		}
		if p["reasoning_effort"] != "none" {
			t.Errorf("reasoning_effort=%v want none", p["reasoning_effort"])
		}
		if _, ok := p["reasoning"]; ok {
			t.Errorf("reasoning should be deleted, got %v", p["reasoning"])
		}
		if mt, _ := p["max_tokens"].(float64); mt != 2048 {
			t.Errorf("max_tokens=%v want 2048 (untouched)", p["max_tokens"])
		}
		if rw := recorder.Stats.ClassifierRewrites.Load(); rw != 1 {
			t.Errorf("rewrites=%d want 1", rw)
		}
		if rwCC := recorder.Stats.ClassifierRewritesCC.Load(); rwCC != 1 {
			t.Errorf("rewritesCC=%d want 1", rwCC)
		}
	})

	t.Run("codex adaptive gets off fields appended", func(t *testing.T) {
		resetStats()
		setLow()
		body := []byte(`{"system":"You are judging one planned coding-agent action.","thinking":{"type":"adaptive"},"messages":[]}`)
		out, _ := maybeRewriteClassifier(body)
		p := parseBody(t, out)
		if th, _ := p["thinking"].(map[string]interface{}); th["type"] != "disabled" {
			t.Errorf("thinking=%v want disabled", p["thinking"])
		}
		if p["reasoning_effort"] != "none" {
			t.Errorf("reasoning_effort=%v want none (appended)", p["reasoning_effort"])
		}
		want := []string{"system", "thinking", "messages", "reasoning_effort"}
		if keys := topLevelKeys(t, out); !reflect.DeepEqual(keys, want) {
			t.Errorf("key order:\n got %v\nwant %v", keys, want)
		}
		if rwCodex := recorder.Stats.ClassifierRewritesCodex.Load(); rwCodex != 1 {
			t.Errorf("rewritesCodex=%d want 1", rwCodex)
		}
	})

	t.Run("already-off and already-low pass through; only a bare body is normalized", func(t *testing.T) {
		resetStats()
		setLow()
		// Already thinking-off: byte-identical pass-through, no count (under "low" the upgrade
		// point performs and counts the one real rewrite). Already thinking-low (an enabled budget
		// at/below the low default, judged by the thinking field alone): same full pass-through,
		// for both classifier signatures.
		for _, body := range []string{
			`{"system":"You are a security monitor.","thinking":{"type":"disabled"},"messages":[]}`,
			`{"system":"You are a security monitor.","thinking":{"type":"enabled","budget_tokens":2048},"messages":[]}`,
			`{"system":"You are judging one planned coding-agent action.","thinking":{"type":"enabled","budget_tokens":2048},"messages":[]}`,
		} {
			if out, _ := maybeRewriteClassifier([]byte(body)); !bytes.Equal(out, []byte(body)) {
				t.Errorf("want byte-identical passthrough, got %s", out)
			}
		}
		// thinking absent is neither off nor low (adaptive models think by default): normalized.
		bare := `{"system":"You are a security monitor.","messages":[]}`
		out, _ := maybeRewriteClassifier([]byte(bare))
		p := parseBody(t, out)
		if th, _ := p["thinking"].(map[string]interface{}); th["type"] != "disabled" {
			t.Errorf("thinking=%v want disabled: %s", p["thinking"], bare)
		}
		if p["reasoning_effort"] != "none" {
			t.Errorf("reasoning_effort=%v want none: %s", p["reasoning_effort"], bare)
		}
		if rw := recorder.Stats.ClassifierRewrites.Load(); rw != 1 {
			t.Errorf("rewrites=%d want 1 (only the bare body is rewritten)", rw)
		}
	})
}

// TestClassifierHitCounting end-to-end verifies the classifier dual-count semantics, split by source:
// hits count on match (whether or not rerouted/rewritten); rewrites only +1 when the body is actually
// rewritten; Claude Code (security-monitor prefix), Codex (guardian + async-review prefixes) and Grok
// Build (auto-mode permission classifier prefix) tally separately.
func TestClassifierHitCounting(t *testing.T) {
	resetStats()
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		fmt.Fprint(w, `{"id":"m1","usage":{"input_tokens":10,"output_tokens":1}}`)
	}))
	defer mock.Close()
	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	post := func(body string) {
		resp, err := http.Post(proxy.URL+"/v1/messages", "application/json", strings.NewReader(body))
		if err != nil {
			t.Fatalf("post failed: %v", err)
		}
		io.Copy(io.Discard, resp.Body)
		resp.Body.Close()
	}
	// ccCls: Claude Code classifier with budget-shaped thinking. codexCls: Codex guardian with adaptive
	// thinking. codexAsyncCls: Codex async reviewer (its own opening line, same Codex source). grokCls:
	// Grok Build auto-mode permission classifier with adaptive thinking.
	ccCls := `{"model":"x","system":"You are a security monitor.","thinking":{"type":"enabled"},"max_tokens":100,"messages":[{"role":"user","content":"hi"}]}`
	codexCls := `{"model":"x","system":"You are judging one planned coding-agent action.","thinking":{"type":"adaptive"},"max_tokens":100,"messages":[{"role":"user","content":"hi"}]}`
	codexAsyncCls := `{"model":"x","system":"You are acting as a first-step asynchronous security reviewer.","thinking":{"type":"adaptive"},"max_tokens":100,"messages":[{"role":"user","content":"hi"}]}`
	grokCls := `{"model":"x","system":"You review a command that a coding agent wants to run on its user's machine.","thinking":{"type":"adaptive"},"max_tokens":100,"messages":[{"role":"user","content":"hi"}]}`
	postAll := func() { post(ccCls); post(codexCls); post(codexAsyncCls); post(grokCls) }

	check := func(h, rw, hCC, rwCC, hCX, rwCX, hG, rwG int64, note string) {
		t.Helper()
		got := []int64{recorder.Stats.ClassifierHits.Load(), recorder.Stats.ClassifierRewrites.Load(), recorder.Stats.ClassifierHitsCC.Load(), recorder.Stats.ClassifierRewritesCC.Load(), recorder.Stats.ClassifierHitsCodex.Load(), recorder.Stats.ClassifierRewritesCodex.Load(), recorder.Stats.ClassifierHitsGrok.Load(), recorder.Stats.ClassifierRewritesGrok.Load()}
		want := []int64{h, rw, hCC, rwCC, hCX, rwCX, hG, rwG}
		if !reflect.DeepEqual(got, want) {
			t.Errorf("%s: counters (hits,rewrites,hitsCC,rewritesCC,hitsCodex,rewritesCodex,hitsGrok,rewritesGrok)=%v, want %v", note, got, want)
		}
	}

	// No classifier route: hits tally per source, no rewrites.
	config.Store(&config.Config{Upstream: mock.URL, MaxRetries: 0, TotalBudgetSec: 10})
	postAll()
	check(4, 0, 1, 0, 2, 0, 1, 0, "no rewrite policy")

	// "off": every source gets thinking disabled (the adaptive shapes included).
	config.Store(&config.Config{Upstream: mock.URL, MaxRetries: 0, TotalBudgetSec: 10, ClassifierRoute: &config.ClassifierRoute{URL: mock.URL, ClassifierThinking: "off"}})
	postAll()
	check(8, 4, 2, 1, 4, 2, 2, 1, "off rewrites every source")

	// "low": every source is off-normalized and its rewrite is counted. (The bodies carry max_tokens 100, far under
	// what low thinking needs, so the upgrade itself is abandoned: max_tokens is never raised.)
	config.Store(&config.Config{Upstream: mock.URL, MaxRetries: 0, TotalBudgetSec: 10, ClassifierRoute: &config.ClassifierRoute{URL: mock.URL, ClassifierThinking: "low"}})
	postAll()
	check(12, 8, 3, 2, 6, 4, 3, 2, "low off-normalizes every source")

	// Non-classifier request: no counter rises.
	post(`{"model":"x","messages":[{"role":"user","content":"hi"}]}`)
	check(12, 8, 3, 2, 6, 4, 3, 2, "ordinary request")
}

// topLevelKeys extracts the key order of a JSON top-level object.
func topLevelKeys(t *testing.T, b []byte) []string {
	t.Helper()
	dec := json.NewDecoder(bytes.NewReader(b))
	tok, err := dec.Token()
	if err != nil || tok != json.Delim('{') {
		t.Fatalf("不是 object: %v", tok)
	}
	var keys []string
	for dec.More() {
		k, err := dec.Token()
		if err != nil {
			t.Fatalf("读 key: %v", err)
		}
		keys = append(keys, k.(string))
		var v json.RawMessage
		dec.Decode(&v)
	}
	return keys
}

// TestExtractModel verifies lightweight model-field extraction from the request body (for the [请求] log display).
func TestExtractModel(t *testing.T) {
	cases := []struct {
		name string
		body string
		want string
	}{
		{"正常", `{"model":"glm-5.2","messages":[]}`, "glm-5.2"},
		{"带空格", `{ "model" : "claude-sonnet-5", "max_tokens": 100 }`, "claude-sonnet-5"},
		{"model在后", `{"max_tokens":100,"model":"deepseek-v3"}`, "deepseek-v3"},
		{"无model字段", `{"messages":[]}`, ""},
		{"model非字符串", `{"model":123}`, ""},
		{"转义引号不提前终止", `{"model":"a\"b","messages":[]}`, `a\"b`},
		// A nested model (an agent config echoed inside tool_use input) ahead of the top-level model must not hijack routing, the log, or the rewrite.
		{"历史中的model不劫持", `{"max_tokens":1,"messages":[{"role":"assistant","content":[{"type":"tool_use","input":{"description":"x","model":"gpt-Sol"}}]}],"model":"grok","stream":true}`, "grok"},
		{"仅嵌套model", `{"messages":[{"input":{"model":"gpt-Sol"}}]}`, ""},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := extractModel([]byte(tc.body)); got != tc.want {
				t.Errorf("got %q, want %q", got, tc.want)
			}
		})
	}
}

// TestExtractThinkMode locks the Anthropic-side vocabulary of the status page's 「API」 column thinking values: thinking.type=disabled shows "off",
// enabled shows "on <budget>" (just "on" without a budget), adaptive without effort shows "adaptive" (with effort only the effort word —
// which API family the vocabulary belongs to is carried by the column color), effort without thinking likewise shows only the effort word, no field returns empty.
func TestExtractThinkMode(t *testing.T) {
	cases := []struct {
		name string
		body string
		want string
	}{
		{"关思考", `{"model":"m","thinking":{"type":"disabled"}}`, "off"},
		{"开带预算", `{"model":"m","thinking":{"type":"enabled","budget_tokens":2048}}`, "on 2048"},
		{"开无预算", `{"thinking":{"type":"enabled"}}`, "on"},
		{"adaptive 无 effort", `{"thinking":{"type":"adaptive"}}`, "adaptive"},
		{"adaptive 带 effort 只显档位", `{"thinking":{"type":"adaptive"},"output_config":{"effort":"high"}}`, "high"},
		{"仅 output_config 只显档位", `{"output_config":{"effort":"low"}}`, "low"},
		{"未知 type 原样", `{"thinking":{"type":"future_mode"}}`, "future_mode"},
		{"无思考字段", `{"model":"m","messages":[]}`, ""},
		{"thinking 非对象", `{"thinking":true}`, ""},
		{"非 JSON", `not json`, ""},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := extractThinkMode([]byte(tc.body)); got != tc.want {
				t.Errorf("got %q, want %q", got, tc.want)
			}
		})
	}
}

// TestLoadConfigThinkingValidation locks validation of the route thinking parameter: ""/auto/adaptive/budget
// are legal, anything else fails at load — a misconfiguration isn't silently degraded to auto while the thinking shape keeps being misjudged from the client model name.
func TestLoadConfigThinkingValidation(t *testing.T) {
	writeCfg := func(t *testing.T, thinking string) string {
		body := `{"upstream":"http://x","routes":[{"pattern":"m*","url":"http://y","thinking":"` + thinking + `"}]}`
		p := filepath.Join(t.TempDir(), "config.json")
		if err := os.WriteFile(p, []byte(body), 0644); err != nil {
			t.Fatal(err)
		}
		return p
	}
	for _, v := range []string{"", "auto", "adaptive", "budget"} {
		if _, _, err := config.LoadConfig(writeCfg(t, v)); err != nil {
			t.Errorf("thinking=%q 应合法: %v", v, err)
		}
	}
	if _, _, err := config.LoadConfig(writeCfg(t, "turbo")); err == nil {
		t.Errorf("thinking=turbo 应报错")
	}
}

// TestLoadConfigRemovedKeys locks the degraded-migration semantics: the three removed top-level keys no longer fail
// loadConfig — the config loads and runs (the keys stay inert), and each removed key comes back as a non-fatal warning
// that drives the red tray icon. (Only the web save handler still rejects them, see TestConfigPostRemovedKeysRejected.)
func TestLoadConfigRemovedKeys(t *testing.T) {
	cases := []struct{ key, hint string }{
		{"classifier_thinking_disabled", `"classifier_thinking": "off"`},
		{"classifier_max_tokens", "no longer modified"},
		{"translateNone2Low", "convertOff2Low"},
	}
	for _, tc := range cases {
		body := `{"upstream":"http://x","` + tc.key + `":true}`
		p := filepath.Join(t.TempDir(), "config.json")
		if err := os.WriteFile(p, []byte(body), 0644); err != nil {
			t.Fatal(err)
		}
		c, warns, err := config.LoadConfig(p)
		if err != nil {
			t.Errorf("旧键 %q 不应再拒载（降级启动）: %v", tc.key, err)
			continue
		}
		if c == nil || c.Upstream != "http://x" {
			t.Errorf("旧键 %q：配置应正常加载: %+v", tc.key, c)
		}
		if len(warns) != 1 || warns[0] != tc.key {
			t.Errorf("旧键 %q 应产生对应警告: %v", tc.key, warns)
			continue
		}
		if got := config.RemovedKeyWarningEN(tc.key); !strings.Contains(got, tc.hint) {
			t.Errorf("旧键 %q 的英文警告应含迁移提示 %q: %s", tc.key, tc.hint, got)
		}
	}
}

// TestLoadConfigEnumValidation locks the new enums: classifier_route.classifier_thinking accepts only ""/"off"/"low",
// and convertOff2Low on all four route kinds (routes[]/fast_route/multimodal_fallback/search_fallback) accepts
// only ""/"translate"/"all" — anything else fails at load instead of silently degrading to off.
// TestParseConfigVars locks the config vars feature: a top-level "vars" object defines named strings that any
// string value in the file can reference as $NAME or ${NAME}. Resolution happens at load inside parseConfig;
// a well-formed reference to an undefined name fails with the config path; $ not introducing a well-formed
// reference stays literal; vars values must be strings and may reference other vars (one level).
func TestParseConfigVars(t *testing.T) {
	mustParse := func(t *testing.T, body string) *config.Config {
		t.Helper()
		c, _, err := config.ParseConfig([]byte(body))
		if err != nil {
			t.Fatalf("parseConfig: %v", err)
		}
		return c
	}

	t.Run("basic braced and url", func(t *testing.T) {
		c := mustParse(t, `{"vars": {"KIMI_KEY": "sk-real", "KIMI_BASE": "https://api.moonshot.cn"},
			"routes": [{"pattern": "kimi*", "url": "$KIMI_BASE", "api": "${KIMI_KEY}"}]}`)
		if got := c.Routes[0].API; got != "sk-real" {
			t.Errorf("routes[0].api = %q, want sk-real", got)
		}
		if got := c.Routes[0].URL; got != "https://api.moonshot.cn" {
			t.Errorf("routes[0].url = %q, want https://api.moonshot.cn", got)
		}
	})

	t.Run("shared reference and nesting", func(t *testing.T) {
		c := mustParse(t, `{"vars": {"A": "$B-x", "B": "sk", "K": "smoke"},
			"search_fallback": {"url": "http://h", "api": "$K"},
			"routes": [{"pattern": "a", "url": "http://h", "api": "$A"},
				{"pattern": "b", "url": "http://h", "api": "$K"}]}`)
		if got := c.Routes[0].API; got != "sk-x" {
			t.Errorf("routes[0].api = %q, want sk-x (var referencing a var)", got)
		}
		if got := c.Routes[1].API; got != "smoke" {
			t.Errorf("routes[1].api = %q, want smoke", got)
		}
		if c.SearchFallback == nil || c.SearchFallback.API != "smoke" {
			t.Errorf("search_fallback.api = %v, want smoke", c.SearchFallback)
		}
		if got := c.Vars["A"]; got != "sk-x" {
			t.Errorf("c.Vars[A] = %q, want sk-x", got)
		}
	})

	t.Run("undefined variable names the path", func(t *testing.T) {
		_, _, err := config.ParseConfig([]byte(`{"routes": [{"pattern": "a", "url": "http://h", "api": "$KIMI_KET"}]}`))
		if err == nil {
			t.Fatal("want error for undefined variable")
		}
		for _, sub := range []string{`undefined variable "KIMI_KET"`, "routes[0].api"} {
			if !strings.Contains(err.Error(), sub) {
				t.Errorf("error %q missing %q", err.Error(), sub)
			}
		}
	})

	t.Run("undefined inside vars names vars path", func(t *testing.T) {
		_, _, err := config.ParseConfig([]byte(`{"vars": {"A": "$NOPE"}, "routes": []}`))
		if err == nil || !strings.Contains(err.Error(), "vars.A") {
			t.Fatalf("want error naming vars.A, got %v", err)
		}
	})

	t.Run("non-string var value", func(t *testing.T) {
		_, _, err := config.ParseConfig([]byte(`{"vars": {"KIMI_KEY": 123}, "routes": []}`))
		if err == nil || !strings.Contains(err.Error(), "vars.KIMI_KEY must be a string") {
			t.Fatalf("want vars.KIMI_KEY must be a string, got %v", err)
		}
	})

	t.Run("literal dollar preserved", func(t *testing.T) {
		c := mustParse(t, `{"vars": {}, "upstream": "http://u/$5/x$",
			"routes": [{"pattern": "a", "url": "http://h?a=$ x", "api": "sk"}]}`)
		if got := c.Upstream; got != "http://u/$5/x$" {
			t.Errorf("upstream = %q, want literal $ preserved", got)
		}
		if got := c.Routes[0].URL; got != "http://h?a=$ x" {
			t.Errorf("routes[0].url = %q, want literal $ preserved", got)
		}
	})

	t.Run("empty var value", func(t *testing.T) {
		c := mustParse(t, `{"vars": {"E": ""}, "routes": [{"pattern": "a", "url": "http://h", "api": "$E"}]}`)
		if got := c.Routes[0].API; got != "" {
			t.Errorf("routes[0].api = %q, want empty", got)
		}
	})

	t.Run("vars absent leaves values alone", func(t *testing.T) {
		c := mustParse(t, `{"upstream": "http://u", "routes": [{"pattern": "a", "url": "http://h", "api": "sk-plain"}]}`)
		if got := c.Routes[0].API; got != "sk-plain" {
			t.Errorf("routes[0].api = %q, want sk-plain", got)
		}
	})
}

// TestForwardNoStopBadge: a 200 SSE stream that ends without a terminal event (message_stop on the Anthropic port)
// sets f.noStop — the web status column shows a red [无stop] badge as direct evidence of an upstream-side cutoff.
// Complete streams, non-SSE JSON responses, and client disconnects (cancelled upstream request context = the 499
// scenario) must NOT set it.
func TestForwardNoStopBadge(t *testing.T) {
	resetStats()
	sseHead := "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\n" +
		"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n"
	sseStop := "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"

	run := func(body, contentType string, cancel bool) *recorder.Flight {
		f := &recorder.Flight{ID: recorder.Flights.NextID.Add(1), Start: time.Now()}
		req := httptest.NewRequest("POST", "http://upstream.test/v1/messages", nil)
		if cancel {
			ctx, stop := context.WithCancel(req.Context())
			stop()
			req = req.WithContext(ctx)
		}
		resp := &http.Response{StatusCode: 200, Header: http.Header{"Content-Type": []string{contentType}}, Body: io.NopCloser(strings.NewReader(body)), Request: req}
		rec := httptest.NewRecorder()
		forward(rec, resp, nil, bufio.NewReader(resp.Body), f, false)
		return f
	}

	if f := run(sseHead, "text/event-stream", false); !f.NoStop {
		t.Error("200 SSE 流结束但没收到 message_stop 应置 noStop")
	}
	if f := run(sseHead+sseStop, "text/event-stream", false); f.NoStop {
		t.Error("含 message_stop 的完整流不应置 noStop")
	}
	if f := run(`{"usage":{"input_tokens":1,"output_tokens":2}}`, "application/json", false); f.NoStop {
		t.Error("非 SSE JSON 响应没有 message_stop 概念，不应置 noStop")
	}
	if f := run(sseHead, "text/event-stream", true); f.NoStop {
		t.Error("下游取消导致的断流（499 场景）不应置 noStop")
	}
}

func TestParseConfigPatternArray(t *testing.T) {

	t.Run("array expands in place preserving order and fields", func(t *testing.T) {
		data := []byte(`{
				"upstream": "http://default",
				"routes": [
						{"pattern": "pre*", "url": "http://pre"},
						{"pattern": ["*fable*", "*opus*"], "url": "http://kimi", "api": "k", "model": "k3"},
						{"pattern": "post*", "url": "http://post"}
				]
		}`)
		c, _, err := config.ParseConfig(data)
		if err != nil {
			t.Fatalf("parseConfig: %v", err)
		}
		if len(c.Routes) != 4 {
			t.Fatalf("want 4 routes after expansion, got %d", len(c.Routes))
		}
		want := []string{"pre*", "*fable*", "*opus*", "post*"}
		for i, p := range want {
			if c.Routes[i].Pattern != p {
				t.Errorf("route #%d pattern = %q, want %q", i+1, c.Routes[i].Pattern, p)
			}
		}
		for _, i := range []int{1, 2} {
			if c.Routes[i].URL != "http://kimi" || c.Routes[i].API != "k" || c.Routes[i].Model != "k3" {
				t.Errorf("copy %d lost fields: %+v", i, c.Routes[i])
			}
		}
	})

	t.Run("both patterns match the same upstream", func(t *testing.T) {
		data := []byte(`{
				"upstream": "http://default",
				"routes": [{"pattern": ["*fable*", "*opus*"], "url": "http://kimi", "api": "k"}]
		}`)
		c, _, err := config.ParseConfig(data)
		if err != nil {
			t.Fatalf("parseConfig: %v", err)
		}
		for _, model := range []string{"claude-fable-5", "claude-opus-4-8"} {
			rr := config.MatchRouteRule(c, model)
			if rr == nil || rr.URL != "http://kimi" {
				t.Errorf("config.MatchRouteRule(%q) = %+v, want http://kimi route", model, rr)
			}
		}
		if rr := config.MatchRouteRule(c, "gpt-5"); rr != nil {
			t.Errorf("unrelated model unexpectedly matched: %+v", rr)
		}
	})

	t.Run("empty array rejected", func(t *testing.T) {
		data := []byte(`{"upstream": "http://d", "routes": [{"pattern": [], "url": "http://x"}]}`)
		_, _, err := config.ParseConfig(data)
		if err == nil || !strings.Contains(err.Error(), "route #1 pattern array is empty") {
			t.Fatalf("want empty-array error, got %v", err)
		}
	})

	t.Run("non-string member rejected", func(t *testing.T) {
		for _, bad := range []string{`["a", 5]`, `["a", null]`, `["a", ["b"]]`, `["a", true]`} {
			data := []byte(`{"upstream": "http://d", "routes": [{"pattern": ` + bad + `, "url": "http://x"}]}`)
			_, _, err := config.ParseConfig(data)
			if err == nil || !strings.Contains(err.Error(), "route #1 pattern must be a string or an array of strings") {
				t.Fatalf("pattern %s: want member-type error, got %v", bad, err)
			}
		}
	})

	t.Run("single missing and null patterns untouched", func(t *testing.T) {
		data := []byte(`{
				"upstream": "http://d",
				"routes": [{"pattern": "a", "url": "http://x"}, {"url": "http://y"}, {"pattern": null, "url": "http://z"}]
		}`)
		c, _, err := config.ParseConfig(data)
		if err != nil {
			t.Fatalf("parseConfig: %v", err)
		}
		if len(c.Routes) != 3 || c.Routes[0].Pattern != "a" || c.Routes[1].Pattern != "" || c.Routes[2].Pattern != "" {
			t.Fatalf("unexpected routes: %+v", c.Routes)
		}
	})

	t.Run("catch-all inside array counts", func(t *testing.T) {
		data := []byte(`{"routes": [{"pattern": ["a", "*"], "url": "http://x"}]}`)
		c, _, err := config.ParseConfig(data)
		if err != nil {
			t.Fatalf("parseConfig: %v", err)
		}
		if !config.HasCatchAllRoute(c.Routes) {
			t.Fatal("array member * should satisfy hasCatchAllRoute")
		}
	})

	t.Run("reserved name disables only that copy", func(t *testing.T) {
		data := []byte(`{"upstream": "http://d", "routes": [{"pattern": ["Fallback", "*opus*"], "url": "http://kimi"}]}`)
		c, _, err := config.ParseConfig(data)
		if err != nil {
			t.Fatalf("parseConfig: %v", err)
		}
		if len(c.Routes) != 2 {
			t.Fatalf("want 2 copies, got %d", len(c.Routes))
		}
		if rr := config.MatchRouteRule(c, "Fallback"); rr != nil {
			t.Errorf("reserved copy should be skipped, got %+v", rr)
		}
		if rr := config.MatchRouteRule(c, "claude-opus-4"); rr == nil || rr.URL != "http://kimi" {
			t.Errorf("sibling copy should still match, got %+v", rr)
		}
	})

	t.Run("vars inside pattern array resolved before expansion", func(t *testing.T) {
		data := []byte(`{
				"vars": {"P1": "*fable*"},
				"upstream": "http://d",
				"routes": [{"pattern": ["$P1", "*opus*"], "url": "http://kimi"}]
		}`)
		c, _, err := config.ParseConfig(data)
		if err != nil {
			t.Fatalf("parseConfig: %v", err)
		}
		if len(c.Routes) != 2 || c.Routes[0].Pattern != "*fable*" || c.Routes[1].Pattern != "*opus*" {
			t.Fatalf("vars not resolved in pattern array: %+v", c.Routes)
		}
	})
}

func TestLoadConfigEnumValidation(t *testing.T) {
	writeCfg := func(t *testing.T, body string) string {
		p := filepath.Join(t.TempDir(), "config.json")
		if err := os.WriteFile(p, []byte(body), 0644); err != nil {
			t.Fatal(err)
		}
		return p
	}
	// classifier_thinking: "off", "low" and "inherit" are legal; anything else is rejected.
	if _, _, err := config.LoadConfig(writeCfg(t, `{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking":"off"}}`)); err != nil {
		t.Errorf("classifier_thinking=off should be legal: %v", err)
	}
	if _, _, err := config.LoadConfig(writeCfg(t, `{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking":"low"}}`)); err != nil {
		t.Errorf("classifier_thinking=low should be legal: %v", err)
	}
	if _, _, err := config.LoadConfig(writeCfg(t, `{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking":"inherit"}}`)); err != nil {
		t.Errorf("classifier_thinking=inherit should be legal: %v", err)
	}
	if _, _, err := config.LoadConfig(writeCfg(t, `{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking":"medium"}}`)); err == nil {
		t.Errorf("classifier_thinking=medium should be rejected (only off/low/inherit)")
	}
	// Per-source overrides accept ""/"off"/"low"/"inherit" as well; anything else is rejected.
	if _, _, err := config.LoadConfig(writeCfg(t, `{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking_cc":"off","classifier_thinking_codex":"low","classifier_thinking_grok":"inherit"}}`)); err != nil {
		t.Errorf("per-source overrides off/low/inherit should be legal: %v", err)
	}
	if _, _, err := config.LoadConfig(writeCfg(t, `{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking_codex":"medium"}}`)); err == nil {
		t.Errorf("classifier_thinking_codex=medium should be rejected (only off/low/inherit)")
	}
	if _, _, err := config.LoadConfig(writeCfg(t, `{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking_grok":"medium"}}`)); err == nil {
		t.Errorf("classifier_thinking_grok=medium should be rejected (only off/low/inherit)")
	}
	if _, _, err := config.LoadConfig(writeCfg(t, `{"upstream":"http://x","classifier_route":{"url":"http://y","classifier_thinking_cc":"medium"}}`)); err == nil {
		t.Errorf("classifier_thinking_cc=medium should be rejected (only off/low/inherit)")
	}
	// convertOff2Low: translate/all legal on all four kinds...
	good := []string{
		`{"upstream":"http://x","routes":[{"pattern":"m*","url":"http://y","convertOff2Low":"translate"}]}`,
		`{"upstream":"http://x","fast_route":{"url":"http://y","convertOff2Low":"all"}}`,
		`{"upstream":"http://x","multimodal_fallback":{"url":"http://y","convertOff2Low":"translate"}}`,
		`{"upstream":"http://x","search_fallback":{"url":"http://y","model":"m","convertOff2Low":"all"}}`,
	}
	for _, body := range good {
		if _, _, err := config.LoadConfig(writeCfg(t, body)); err != nil {
			t.Errorf("应合法: %v (%s)", err, body)
		}
	}
	// ...anything else rejected on all four kinds.
	bad := []string{
		`{"upstream":"http://x","routes":[{"pattern":"m*","url":"http://y","convertOff2Low":"yes"}]}`,
		`{"upstream":"http://x","fast_route":{"url":"http://y","convertOff2Low":"native"}}`,
		`{"upstream":"http://x","multimodal_fallback":{"url":"http://y","convertOff2Low":"1"}}`,
		`{"upstream":"http://x","search_fallback":{"url":"http://y","model":"m","convertOff2Low":"on"}}`,
	}
	for _, body := range bad {
		if _, _, err := config.LoadConfig(writeCfg(t, body)); err == nil {
			t.Errorf("应报错拒载: %s", body)
		}
	}
}

// TestReplaceModelValue verifies replacing the model field value, with length change and still-legal JSON; no model field returns as-is.
func TestReplaceModelValue(t *testing.T) {
	out := replaceModelValue([]byte(`{"model":"a","x":1}`), "bb")
	if got := extractModel(out); got != "bb" {
		t.Errorf("model got %q want bb", got)
	}
	var p map[string]interface{}
	if err := json.Unmarshal(out, &p); err != nil {
		t.Errorf("改写后非合法 JSON: %v (out=%s)", err, out)
	}
	out2 := replaceModelValue([]byte(`{"messages":[]}`), "x")
	if string(out2) != `{"messages":[]}` {
		t.Errorf("无 model 字段应原样返回，got %s", out2)
	}
	// Top level only: a nested model earlier in history keeps its exact bytes.
	nested := `{"messages":[{"input":{"model":"gpt-Sol"}}],"model":"grok"}`
	out3 := replaceModelValue([]byte(nested), "kimi-for-coding")
	want3 := `{"messages":[{"input":{"model":"gpt-Sol"}}],"model":"kimi-for-coding"}`
	if string(out3) != want3 {
		t.Errorf("只应改顶层 model，got %s", out3)
	}
}

// TestRewriteResponseModel verifies the response-side model write-back per wire protocol (top-level chat chunk,
// Anthropic message.model, Responses response.model) and that a "model" echoed inside streamed content is left alone.
func TestRewriteResponseModel(t *testing.T) {
	cases := []struct {
		name      string
		line      string
		orig      string
		want      string
		wantModel string
		mod       bool
	}{
		{
			"chat分块顶层model",
			`data: {"id":"c1","object":"chat.completion.chunk","model":"kimi-for-coding","choices":[]}`,
			"gpt-Sol",
			`data: {"id":"c1","object":"chat.completion.chunk","model":"gpt-Sol","choices":[]}`,
			"kimi-for-coding", true,
		},
		{
			"anthropic message_start 嵌套model",
			`data: {"type":"message_start","message":{"id":"m1","type":"message","role":"assistant","model":"deepseek-flash","content":[],"usage":{"input_tokens":5}}}`,
			"gpt-Sol",
			`data: {"type":"message_start","message":{"id":"m1","type":"message","role":"assistant","model":"gpt-Sol","content":[],"usage":{"input_tokens":5}}}`,
			"deepseek-flash", true,
		},
		{
			"responses response.created 嵌套model",
			`data: {"type":"response.created","response":{"id":"resp_1","object":"response","status":"in_progress","model":"grok-4.6","output":[]},"sequence_number":1}`,
			"gpt-Sol",
			`data: {"type":"response.created","response":{"id":"resp_1","object":"response","status":"in_progress","model":"gpt-Sol","output":[]},"sequence_number":1}`,
			"grok-4.6", true,
		},
		{
			// A "model" echoed inside streamed tool-argument text is not a protocol field: not recognized, not rewritten (the old first-substring scan corrupted it).
			"响应内容中的model原样",
			`data: {"type":"response.function_call_arguments.delta","item_id":"item_1","output_index":0,"delta":"{\"description\":\"x\",\"model\":\"gpt-Sol\"}"}`,
			"mapped-model",
			`data: {"type":"response.function_call_arguments.delta","item_id":"item_1","output_index":0,"delta":"{\"description\":\"x\",\"model\":\"gpt-Sol\"}"}`,
			"", false,
		},
		{
			"已等于原模型",
			`data: {"model":"gpt-Sol"}`,
			"gpt-Sol",
			`data: {"model":"gpt-Sol"}`,
			"", false,
		},
		{
			"非data行原样",
			`event: message_start`,
			"gpt-Sol",
			`event: message_start`,
			"", false,
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got, m, mod := rewriteResponseModel([]byte(tc.line), tc.orig)
			if string(got) != tc.want || m != tc.wantModel || mod != tc.mod {
				t.Errorf("got (%s, %q, %v), want (%s, %q, %v)", got, m, mod, tc.want, tc.wantModel, tc.mod)
			}
		})
	}
}

// TestRouteHandler end-to-end: requests matching a route rule go to the target upstream with model and Authorization replaced; the default upstream is not hit.
func TestRouteHandler(t *testing.T) {
	resetStats()
	var rg struct {
		mu     sync.Mutex
		model  string
		auth   string
		called bool
	}
	routeMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		rg.mu.Lock()
		rg.called = true
		rg.model = extractModel(body)
		rg.auth = r.Header.Get("Authorization")
		rg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer routeMock.Close()

	defaultCalled := false
	defaultMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		defaultCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer defaultMock.Close()

	config.Store(&config.Config{
		Upstream:           defaultMock.URL,
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: routeMock.URL, API: "sk-route-xxx", Model: "deepseek-V4-pro"},
		},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","messages":[{"role":"user","content":"hi"}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if defaultCalled {
		t.Errorf("不应命中默认上游（应被路由到目标）")
	}
	rg.mu.Lock()
	defer rg.mu.Unlock()
	if !rg.called {
		t.Fatalf("应命中路由目标上游")
	}
	if rg.model != "deepseek-V4-pro" {
		t.Errorf("目标上游收到的 model = %q, want deepseek-V4-pro", rg.model)
	}
	if rg.auth != "Bearer sk-route-xxx" {
		t.Errorf("目标上游 Authorization = %q, want Bearer sk-route-xxx", rg.auth)
	}
}

// TestReservedRoutePattern verifies reserved-name rules: routes whose pattern exactly equals a reserved name ("Fallback"=Codex menu * catch-all,
// "fast_route"=fast lane) don't take effect — colliding requests are caught by later legal routes; wildcards like Fall* are unaffected.
func TestReservedRoutePattern(t *testing.T) {
	resetStats()
	var mu sync.Mutex
	hit := map[string]bool{}
	mk := func(name string) *httptest.Server {
		return httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			mu.Lock()
			hit[name] = true
			mu.Unlock()
			w.WriteHeader(200)
			fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
		}))
	}
	srvFB := mk("fb")     // pattern exactly Fallback (reserved name, ineffective)
	srvFR := mk("fr")     // pattern exactly fast_route (reserved name, ineffective)
	srvWild := mk("wild") // Fall* legal wildcard
	srvAll := mk("all")   // * catch-all
	defer srvFB.Close()
	defer srvFR.Close()
	defer srvWild.Close()
	defer srvAll.Close()

	config.Store(&config.Config{
		MaxRetries: 0, TotalBudgetSec: 10, RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "Fallback", URL: srvFB.URL},
			{Pattern: "fast_route", URL: srvFR.URL},
			{Pattern: "Fall*", URL: srvWild.URL},
			{Pattern: "*", URL: srvAll.URL},
		},
	})
	defer config.Store(&config.Config{})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	post := func(model string) {
		mu.Lock()
		hit = map[string]bool{}
		mu.Unlock()
		resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
			strings.NewReader(`{"model":"`+model+`","messages":[{"role":"user","content":"hi"}]}`))
		if err != nil {
			t.Fatalf("model=%s 请求失败: %v", model, err)
		}
		io.Copy(io.Discard, resp.Body)
		resp.Body.Close()
		if resp.StatusCode != 200 {
			t.Fatalf("model=%s code=%d, want 200", model, resp.StatusCode)
		}
	}
	check := func(model string, want map[string]bool) {
		mu.Lock()
		got := hit
		mu.Unlock()
		for _, name := range []string{"fb", "fr", "wild", "all"} {
			if got[name] != want[name] {
				t.Errorf("model=%s %s 命中=%v, want %v（全量 hit=%v）", model, name, got[name], want[name], got)
			}
		}
	}

	// The reserved-name route is skipped; the Fall* wildcard catches it
	post("Fallback")
	check("Fallback", map[string]bool{"wild": true})

	// The reserved-name route is ineffective (the request has no speed field, so the fast branch doesn't trigger); the * catch-all catches it
	post("fast_route")
	check("fast_route", map[string]bool{"all": true})

	// Reserved-name patterns don't act as wildcards; the * catch-all catches it
	post("claude-x")
	check("claude-x", map[string]bool{"all": true})
}

// TestNoRouteFallback end-to-end: without routes configured, requests go to the default upstream with model unchanged and client token passed through.
func TestNoRouteFallback(t *testing.T) {
	resetStats()
	var g struct {
		mu     sync.Mutex
		model  string
		auth   string
		called bool
	}
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		g.mu.Lock()
		g.called = true
		g.model = extractModel(body)
		g.auth = r.Header.Get("Authorization")
		g.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer mock.Close()

	config.Store(&config.Config{
		Upstream:           mock.URL,
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		// No Routes set: default upstream, client token passed through
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	req, _ := http.NewRequest("POST", proxy.URL+"/v1/messages", strings.NewReader(`{"model":"glm-5.2","messages":[]}`))
	req.Header.Set("Authorization", "Bearer client-token-xxx")
	req.Header.Set("Content-Type", "application/json")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	g.mu.Lock()
	defer g.mu.Unlock()
	if !g.called {
		t.Fatalf("应命中默认上游")
	}
	if g.model != "glm-5.2" {
		t.Errorf("model = %q, want glm-5.2（未路由不应改 model）", g.model)
	}
	if g.auth != "Bearer client-token-xxx" {
		t.Errorf("Authorization = %q, want 透传客户端 token", g.auth)
	}
}

// TestClassifierRouteHit end-to-end: when a request matches the classifier and classifier_route is configured,
// it routes to the classifier target regardless of the original model, taking priority over model routing (the model-route target must not be hit).
func TestClassifierRouteHit(t *testing.T) {
	resetStats()
	var cg struct {
		mu     sync.Mutex
		model  string
		auth   string
		called bool
	}
	// Classifier route target
	clfMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		cg.mu.Lock()
		cg.called = true
		cg.model = extractModel(body)
		cg.auth = r.Header.Get("Authorization")
		cg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer clfMock.Close()

	// Model route target (must not be hit: classifier route takes priority)
	modelRouteCalled := false
	modelRouteMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		modelRouteCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer modelRouteMock.Close()

	defaultCalled := false
	defaultMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		defaultCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer defaultMock.Close()

	config.Store(&config.Config{
		Upstream:           defaultMock.URL,
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		ClassifierRoute: &config.ClassifierRoute{
			URL:   clfMock.URL,
			API:   "sk-clf-xxx",
			Model: "deepseek-v4-flash",
		},
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: modelRouteMock.URL, API: "sk-model-xxx", Model: "glm-5.2"},
		},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	// Classifier request: system prefix matches; the original model is claude-opus-4-8 (would have hit the model route, but classifier route takes priority)
	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","system":"You are a security monitor. Check this.","messages":[]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if defaultCalled {
		t.Errorf("不应命中默认上游")
	}
	if modelRouteCalled {
		t.Errorf("不应命中 model 路由目标（分类器路由应优先）")
	}
	cg.mu.Lock()
	defer cg.mu.Unlock()
	if !cg.called {
		t.Fatalf("应命中分类器路由目标")
	}
	if cg.model != "deepseek-v4-flash" {
		t.Errorf("分类器目标收到的 model = %q, want deepseek-v4-flash", cg.model)
	}
	if cg.auth != "Bearer sk-clf-xxx" {
		t.Errorf("分类器目标 Authorization = %q, want Bearer sk-clf-xxx", cg.auth)
	}
}

// TestClassifierRouteFallback end-to-end: when the classifier matches but no classifier_route is configured,
// it still follows the original model's routes (backwards compatible, unchanged by the new feature).
func TestClassifierRouteFallback(t *testing.T) {
	resetStats()
	var mg struct {
		mu     sync.Mutex
		model  string
		called bool
	}
	modelMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		mg.mu.Lock()
		mg.called = true
		mg.model = extractModel(body)
		mg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer modelMock.Close()

	defaultCalled := false
	defaultMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		defaultCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer defaultMock.Close()

	config.Store(&config.Config{
		Upstream:           defaultMock.URL,
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		// ClassifierRoute deliberately unset: classifier requests should fall back to model routing
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: modelMock.URL, API: "sk-model-xxx", Model: "glm-5.2"},
		},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","system":"You are a security monitor. Check this.","messages":[]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if defaultCalled {
		t.Errorf("不应命中默认上游（未配 classifier_route 应按 model 路由）")
	}
	mg.mu.Lock()
	defer mg.mu.Unlock()
	if !mg.called {
		t.Fatalf("应命中 model 路由目标（未配 classifier_route 时回退）")
	}
	if mg.model != "glm-5.2" {
		t.Errorf("model 路由目标 model = %q, want glm-5.2", mg.model)
	}
}

// TestClassifierRouteNotClassifier end-to-end: a non-classifier request doesn't take the classifier route even with classifier_route configured,
// still following model routing.
func TestClassifierRouteNotClassifier(t *testing.T) {
	resetStats()
	clfCalled := false
	clfMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		clfCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer clfMock.Close()

	var mg struct {
		mu     sync.Mutex
		model  string
		called bool
	}
	modelMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		mg.mu.Lock()
		mg.called = true
		mg.model = extractModel(body)
		mg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer modelMock.Close()

	defaultCalled := false
	defaultMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		defaultCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer defaultMock.Close()

	config.Store(&config.Config{
		Upstream:           defaultMock.URL,
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		ClassifierRoute: &config.ClassifierRoute{
			URL:   clfMock.URL,
			API:   "sk-clf-xxx",
			Model: "deepseek-v4-flash",
		},
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: modelMock.URL, API: "sk-model-xxx", Model: "glm-5.2"},
		},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	// Ordinary request: system lacks the classifier prefix; should follow model routing, not trigger the classifier route
	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","system":"You are a helpful assistant.","messages":[]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if clfCalled {
		t.Errorf("不应命中分类器路由目标（非分类器请求）")
	}
	if defaultCalled {
		t.Errorf("不应命中默认上游（应按 model 路由）")
	}
	mg.mu.Lock()
	defer mg.mu.Unlock()
	if !mg.called {
		t.Fatalf("应命中 model 路由目标")
	}
	if mg.model != "glm-5.2" {
		t.Errorf("model 路由目标 model = %q, want glm-5.2", mg.model)
	}
}

// TestFastRouteHit end-to-end: a fast request (non-classifier request containing "speed":"fast") hits fast_route,
// the speed field is removed, the Anthropic-Beta header deleted, the model route must not be hit, and the response carries fast rate-limit headers.
func TestFastRouteHit(t *testing.T) {
	resetStats()
	var cg struct {
		mu     sync.Mutex
		model  string
		auth   string
		body   []byte
		beta   string
		called bool
	}
	fastMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		cg.mu.Lock()
		cg.called = true
		cg.model = extractModel(body)
		cg.auth = r.Header.Get("Authorization")
		cg.body = body
		cg.beta = r.Header.Get("Anthropic-Beta")
		cg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer fastMock.Close()

	modelRouteCalled := false
	modelRouteMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		modelRouteCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer modelRouteMock.Close()

	defaultCalled := false
	defaultMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		defaultCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer defaultMock.Close()

	config.Store(&config.Config{
		Upstream:           defaultMock.URL,
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		FastRoute: &config.FastRoute{
			URL:   fastMock.URL,
			API:   "sk-fast-xxx",
			Model: "deepseek-v4-pro",
		},
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: modelRouteMock.URL, API: "sk-model-xxx", Model: "glm-5.2"},
		},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	reqBody := `{"model":"claude-opus-4-8","speed":"fast","max_tokens":100,"stream":true,"messages":[]}`
	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json", strings.NewReader(reqBody))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if defaultCalled {
		t.Errorf("不应命中默认上游")
	}
	if modelRouteCalled {
		t.Errorf("不应命中 model 路由目标（fast 路由应优先）")
	}
	cg.mu.Lock()
	defer cg.mu.Unlock()
	if !cg.called {
		t.Fatalf("应命中 fast 路由目标")
	}
	if cg.model != "deepseek-v4-pro" {
		t.Errorf("fast 目标收到的 model = %q, want deepseek-v4-pro", cg.model)
	}
	if cg.auth != "Bearer sk-fast-xxx" {
		t.Errorf("fast 目标 Authorization = %q, want Bearer sk-fast-xxx", cg.auth)
	}
	if bytes.Contains(cg.body, []byte(`"speed":"fast"`)) {
		t.Errorf("上游收到的 body 不应含 speed 字段，got: %s", cg.body)
	}
	if cg.beta != "" {
		t.Errorf("上游不应收到 Anthropic-Beta 头，got: %q", cg.beta)
	}
	if v := resp.Header.Get("anthropic-fast-output-tokens-remaining"); v != "999999" {
		t.Errorf("响应头 anthropic-fast-output-tokens-remaining = %q, want 999999", v)
	}
	if v := resp.Header.Get("anthropic-fast-input-tokens-remaining"); v != "999999" {
		t.Errorf("响应头 anthropic-fast-input-tokens-remaining = %q, want 999999", v)
	}
}

// TestFastRouteNotConfigured end-to-end: a fast request without fast_route configured
// still follows the original model's routes (backwards compatible), the speed field passing through unchanged.
func TestFastRouteNotConfigured(t *testing.T) {
	resetStats()
	var mg struct {
		mu     sync.Mutex
		model  string
		body   []byte
		called bool
	}
	modelRouteMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		mg.mu.Lock()
		mg.called = true
		mg.model = extractModel(b)
		mg.body = b
		mg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer modelRouteMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default-should-not-hit.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: modelRouteMock.URL, API: "sk-model-xxx", Model: "glm-5.2"},
		},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","speed":"fast","messages":[]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	mg.mu.Lock()
	defer mg.mu.Unlock()
	if !mg.called {
		t.Fatalf("应走 model 路由（未配 fast_route 时回退）")
	}
	if mg.model != "glm-5.2" {
		t.Errorf("model 路由目标 model = %q, want glm-5.2", mg.model)
	}
	if !bytes.Contains(mg.body, []byte(`"speed":"fast"`)) {
		t.Errorf("未配 fast_route 时 speed 字段应原样透传，got: %s", mg.body)
	}
}

// TestFastRouteClassifierPriority end-to-end: a classifier request (system prefix match) doesn't take the fast route
// even with "speed":"fast" present (classifier route takes priority).
func TestFastRouteClassifierPriority(t *testing.T) {
	resetStats()
	clfCalled := false
	clfMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		clfCalled = true
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer clfMock.Close()

	fastCalled := false
	fastMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		fastCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer fastMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default-should-not-hit.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		ClassifierRoute: &config.ClassifierRoute{
			URL:   clfMock.URL,
			API:   "sk-clf-xxx",
			Model: "deepseek-v4-flash",
		},
		FastRoute: &config.FastRoute{
			URL:   fastMock.URL,
			API:   "sk-fast-xxx",
			Model: "deepseek-v4-pro",
		},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","speed":"fast","system":"You are a security monitor. Check this.","messages":[]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if !clfCalled {
		t.Errorf("应命中分类器路由（分类器优先于 fast）")
	}
	if fastCalled {
		t.Errorf("不应命中 fast 路由（分类器应优先）")
	}
}

// TestFastRouteHeaderOnly header-only trigger: only the Anthropic-Beta header (no "speed":"fast" body field),
// simulating the leftover header after Claude Code /fast off. Verifies the fast route must not be hit.
func TestFastRouteHeaderOnly(t *testing.T) {
	resetStats()
	fastCalled := false
	fastMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		fastCalled = true
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer fastMock.Close()

	modelRouteCalled := false
	modelRouteMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		modelRouteCalled = true
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer modelRouteMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default-should-not-hit.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		FastRoute: &config.FastRoute{
			URL:   fastMock.URL,
			API:   "sk-fast-xxx",
			Model: "deepseek-v4-pro",
		},
		Routes: []config.RouteRule{
			{Pattern: "claude-sonnet*", URL: modelRouteMock.URL, API: "sk-model-xxx", Model: "glm-5.2"},
		},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	// The body has no "speed":"fast"; the Anthropic-Beta request header alone must not trigger the fast route
	req, _ := http.NewRequest("POST", proxy.URL+"/v1/messages",
		strings.NewReader(`{"model":"claude-sonnet-5","messages":[]}`))
	req.Header.Set("Anthropic-Beta", "fast-mode-2026-02-01")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if fastCalled {
		t.Errorf("不应命中 fast 路由（仅靠 header 不应触发）")
	}
	if !modelRouteCalled {
		t.Errorf("应按 model 路由回退")
	}
}

// TestFastRouteBodyWhitespace verifies "speed": "fast" with whitespace, not in first position, still hits and is correctly removed.
func TestFastRouteBodyWhitespace(t *testing.T) {
	resetStats()
	var cg struct {
		mu     sync.Mutex
		model  string
		body   []byte
		called bool
	}
	fastMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		cg.mu.Lock()
		cg.called = true
		cg.model = extractModel(body)
		cg.body = body
		cg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer fastMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default-should-not-hit.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		FastRoute: &config.FastRoute{
			URL:   fastMock.URL,
			API:   "sk-fast-xxx",
			Model: "deepseek-v4-pro",
		},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	// speed field with whitespace and not in first position
	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-sonnet-5", "speed": "fast", "messages":[]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	cg.mu.Lock()
	defer cg.mu.Unlock()
	if !cg.called {
		t.Fatalf("应命中 fast 路由目标")
	}
	if cg.model != "deepseek-v4-pro" {
		t.Errorf("fast 目标收到的 model = %q, want deepseek-v4-pro", cg.model)
	}
	if bytes.Contains(cg.body, []byte("speed")) {
		t.Errorf("上游 body 不应含 speed 字段，got: %s", cg.body)
	}
}

// TestHasImage unit-tests hasImage: true with an image block, false for pure text.
func TestHasImage(t *testing.T) {
	cases := []struct {
		name string
		body string
		want bool
	}{
		{"图片块", `{"messages":[{"content":[{"type":"text","text":"看图"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}`, true},
		{"历史引用的转义形态", `{"messages":[{"content":[{"type":"text","text":"pasted source: {\"type\":\"image\",\"source\":{}}"}]}]}`, false}, // conversation history quotes the structural token; JSON escaping keeps the raw scan honest
		{"纯文本字符串content", `{"messages":[{"role":"user","content":"hi"}]}`, false},
		{"纯文本数组content", `{"messages":[{"content":[{"type":"text","text":"hi"}]}]}`, false},
		{"空body", ``, false},
		{"image_url不误判", `{"messages":[{"content":[{"type":"image_url","image_url":{"url":"x"}}]}]}`, false},
	}
	for _, tc := range cases {
		if got := hasImage([]byte(tc.body)); got != tc.want {
			t.Errorf("hasImage(%s) = %v, want %v", tc.name, got, tc.want)
		}
	}
}

// TestImageFallbackRoute end-to-end: image + text_only model + multimodal_fallback configured
// should switch to the fallback upstream, model changed to fallback.model, and the original route upstream must not be hit.
func TestImageFallbackRoute(t *testing.T) {
	resetStats()
	var fg struct {
		mu     sync.Mutex
		model  string
		auth   string
		called bool
	}
	fbMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		fg.mu.Lock()
		fg.called = true
		fg.model = extractModel(body)
		fg.auth = r.Header.Get("Authorization")
		fg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"model\":\"mm-actual-1\",\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer fbMock.Close()

	routeCalled := false
	routeMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		routeCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer routeMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: routeMock.URL, API: "sk-route-xxx", Model: "deepseek-V4-pro", TextOnly: true},
		},
		MultimodalFallback: &config.MultimodalRoute{URL: fbMock.URL, API: "sk-mm-xxx", Model: "glm-4.5v"},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	// Contains an image block
	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","messages":[{"role":"user","content":[{"type":"text","text":"看图"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if routeCalled {
		t.Errorf("不应命中原 text_only 路由上游（应改走多模态兜底）")
	}
	fg.mu.Lock()
	defer fg.mu.Unlock()
	if !fg.called {
		t.Fatalf("应命中多模态兜底上游")
	}
	if fg.model != "glm-4.5v" {
		t.Errorf("兜底上游收到的 model = %q, want glm-4.5v", fg.model)
	}
	if fg.auth != "Bearer sk-mm-xxx" {
		t.Errorf("兜底上游 Authorization = %q, want Bearer sk-mm-xxx", fg.auth)
	}
}

// TestImageFallbackNoImage end-to-end: no image + text_only model + fallback configured
// should go to the original route upstream (fallback not triggered).
func TestImageFallbackNoImage(t *testing.T) {
	resetStats()
	var rg struct {
		mu     sync.Mutex
		called bool
		model  string
	}
	routeMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		rg.mu.Lock()
		rg.called = true
		rg.model = extractModel(body)
		rg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer routeMock.Close()

	fbCalled := false
	fbMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		fbCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer fbMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: routeMock.URL, API: "sk-route-xxx", Model: "deepseek-V4-pro", TextOnly: true},
		},
		MultimodalFallback: &config.MultimodalRoute{URL: fbMock.URL, API: "sk-mm-xxx", Model: "glm-4.5v"},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	// Pure-text request
	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","messages":[{"role":"user","content":"hi"}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if fbCalled {
		t.Errorf("不应命中多模态兜底（请求无图片）")
	}
	rg.mu.Lock()
	defer rg.mu.Unlock()
	if !rg.called {
		t.Fatalf("应命中原 route 上游")
	}
	if rg.model != "deepseek-V4-pro" {
		t.Errorf("原 route 上游收到的 model = %q, want deepseek-V4-pro", rg.model)
	}
}

// TestImageFallbackNotTextOnly end-to-end: image + non-text_only model + fallback configured
// should go to the original route upstream (the target model supports multimodal itself; no fallback).
func TestImageFallbackNotTextOnly(t *testing.T) {
	resetStats()
	var rg struct {
		mu     sync.Mutex
		called bool
	}
	routeMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		rg.mu.Lock()
		rg.called = true
		rg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer routeMock.Close()

	fbCalled := false
	fbMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		fbCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer fbMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: routeMock.URL, API: "sk-route-xxx", Model: "deepseek-V4-pro", TextOnly: false},
		},
		MultimodalFallback: &config.MultimodalRoute{URL: fbMock.URL, API: "sk-mm-xxx", Model: "glm-4.5v"},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","messages":[{"role":"user","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if fbCalled {
		t.Errorf("不应命中多模态兜底（目标模型非 text_only）")
	}
	rg.mu.Lock()
	defer rg.mu.Unlock()
	if !rg.called {
		t.Fatalf("应命中原 route 上游")
	}
}

// TestImageFallbackNotConfigured end-to-end: image + text_only model + no fallback configured
// degrades to the original route upstream (the upstream handles the image itself, may error, but the proxy must not crash).
func TestImageFallbackNotConfigured(t *testing.T) {
	resetStats()
	var rg struct {
		mu     sync.Mutex
		called bool
	}
	routeMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		rg.mu.Lock()
		rg.called = true
		rg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer routeMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: routeMock.URL, API: "sk-route-xxx", Model: "deepseek-V4-pro", TextOnly: true},
		},
		// MultimodalFallback not configured
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","messages":[{"role":"user","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	rg.mu.Lock()
	defer rg.mu.Unlock()
	if !rg.called {
		t.Fatalf("未配兜底时应降级走原 route 上游")
	}
}

// TestHasWebSearch unit-tests hasWebSearch: both server-side web_search and client-side WebSearch are recognized; pure text is false.
func TestHasWebSearch(t *testing.T) {
	cases := []struct {
		name string
		body string
		want bool
	}{
		{"server-side web_search", `{"tools":[{"type":"web_search_20250305","name":"web_search","max_uses":5}]}`, true},
		{"client-side WebSearch", `{"tools":[{"name":"WebSearch","description":"x","input_schema":{}}]}`, false},                                     // Client-side tool definitions are not recognized (every Code request carries them; would false-positive)
		{"历史引用的转义形态", `{"messages":[{"role":"user","content":"pasted source: {\"type\":\"web_search_20250305\",\"name\":\"web_search\"}"}]}`, false}, // conversation history quotes the structural token; JSON escaping keeps the raw scan honest
		{"纯文本无工具", `{"messages":[{"role":"user","content":"hi"}]}`, false},
		{"普通工具非搜索", `{"tools":[{"name":"computer","input_schema":{}}]}`, false},
		{"空body", ``, false},
	}
	for _, tc := range cases {
		if got := hasWebSearch([]byte(tc.body)); got != tc.want {
			t.Errorf("hasWebSearch(%s) = %v, want %v", tc.name, got, tc.want)
		}
	}
}

// TestSearchFallbackRoute end-to-end: pure search request + no_search model + search_fallback configured
// should switch to the search-fallback upstream, model changed to sf.model, and the original route upstream must not be hit.
func TestSearchFallbackRoute(t *testing.T) {
	resetStats()
	var fg struct {
		mu     sync.Mutex
		model  string
		auth   string
		called bool
	}
	sfMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		fg.mu.Lock()
		fg.called = true
		fg.model = extractModel(body)
		fg.auth = r.Header.Get("Authorization")
		fg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"model\":\"ds-search-1\",\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer sfMock.Close()

	routeCalled := false
	routeMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		routeCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer routeMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: routeMock.URL, API: "sk-route-xxx", Model: "ark-opus", NoSearch: true},
		},
		SearchFallback: &config.SearchRoute{URL: sfMock.URL, API: "sk-sf-xxx", Model: "deepseek-search"},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","tools":[{"type":"web_search_20250305","name":"web_search","max_uses":5}],"messages":[{"role":"user","content":"搜一下"}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if routeCalled {
		t.Errorf("不应命中原 no_search 路由上游（应改走搜索兜底）")
	}
	fg.mu.Lock()
	defer fg.mu.Unlock()
	if !fg.called {
		t.Fatalf("应命中搜索兜底上游")
	}
	if fg.model != "deepseek-search" {
		t.Errorf("兜底上游收到的 model = %q, want deepseek-search", fg.model)
	}
	if fg.auth != "Bearer sk-sf-xxx" {
		t.Errorf("兜底上游 Authorization = %q, want Bearer sk-sf-xxx", fg.auth)
	}
}

// TestSearchFallbackNoSearch end-to-end: no search tool + no_search model + sf configured
// should go to the original route upstream (search fallback not triggered).
func TestSearchFallbackNoSearch(t *testing.T) {
	resetStats()
	var rg struct {
		mu     sync.Mutex
		called bool
		model  string
	}
	routeMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		rg.mu.Lock()
		rg.called = true
		rg.model = extractModel(body)
		rg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer routeMock.Close()

	sfCalled := false
	sfMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		sfCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer sfMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: routeMock.URL, API: "sk-route-xxx", Model: "ark-opus", NoSearch: true},
		},
		SearchFallback: &config.SearchRoute{URL: sfMock.URL, API: "sk-sf-xxx", Model: "deepseek-search"},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","messages":[{"role":"user","content":"hi"}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if sfCalled {
		t.Errorf("不应命中搜索兜底（请求无搜索工具）")
	}
	rg.mu.Lock()
	defer rg.mu.Unlock()
	if !rg.called {
		t.Fatalf("应命中原 route 上游")
	}
	if rg.model != "ark-opus" {
		t.Errorf("原 route 上游收到的 model = %q, want ark-opus", rg.model)
	}
}

// TestSearchFallbackNotNoSearch end-to-end: with search + non-no_search model + sf configured
// should go to the original route upstream (the target model supports search itself; no fallback).
func TestSearchFallbackNotNoSearch(t *testing.T) {
	resetStats()
	var rg struct {
		mu     sync.Mutex
		called bool
	}
	routeMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		rg.mu.Lock()
		rg.called = true
		rg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer routeMock.Close()

	sfCalled := false
	sfMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		sfCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer sfMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: routeMock.URL, API: "sk-route-xxx", Model: "ark-opus", NoSearch: false},
		},
		SearchFallback: &config.SearchRoute{URL: sfMock.URL, API: "sk-sf-xxx", Model: "deepseek-search"},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"搜一下"}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if sfCalled {
		t.Errorf("不应命中搜索兜底（目标模型非 no_search）")
	}
	rg.mu.Lock()
	defer rg.mu.Unlock()
	if !rg.called {
		t.Fatalf("应命中原 route 上游")
	}
}

// TestEnhanceSearchRoute end-to-end: route.EnhanceSearch non-nil + a standalone search sub-agent request
// (marker + search tool) gets the legacy summary instruction injected into the search request itself and is
// forwarded ONCE to the route's own upstream (single-request mode), whose SSE passes through untouched.
func TestEnhanceSearchRoute(t *testing.T) {
	resetStats()
	var rg struct {
		mu     sync.Mutex
		called int
		body   []byte
	}
	mux := http.NewServeMux()
	mux.HandleFunc("/v1/messages", func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		rg.mu.Lock()
		rg.called++
		rg.body = body
		rg.mu.Unlock()
		w.Header().Set("content-type", "text/event-stream")
		w.WriteHeader(http.StatusOK)
		fmt.Fprintf(w, "event: message_start\ndata: %s\n\n", `{"type":"message_start","message":{"model":"deepseek-V4-pro"}}`)
		fmt.Fprintf(w, "event: content_block_start\ndata: %s\n\n", `{"type":"content_block_start","index":0,"content_block":{"type":"server_tool_use","id":"srvtoolu_enh","name":"web_search"}}`)
		fmt.Fprintf(w, "event: content_block_stop\ndata: %s\n\n", `{"type":"content_block_stop","index":0}`)
		fmt.Fprintf(w, "event: content_block_start\ndata: %s\n\n", `{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}`)
		fmt.Fprintf(w, "event: content_block_delta\ndata: %s\n\n", `{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Result 1: summary"}}`)
		fmt.Fprintf(w, "event: content_block_stop\ndata: %s\n\n", `{"type":"content_block_stop","index":1}`)
		fmt.Fprintf(w, "event: message_delta\ndata: %s\n\n", `{"type":"message_delta","delta":{"stop_reason":"end_turn"}}`)
		fmt.Fprintf(w, "event: message_stop\ndata: %s\n\n", `{"type":"message_stop"}`)
	})
	routeMock := httptest.NewServer(mux)
	defer routeMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "claude-haiku*", URL: routeMock.URL, API: "sk-route-xxx", Model: "deepseek-V4-pro", EnhanceSearch: &config.EnhanceSearchConfig{SummaryLevel: "mid"}},
		},
	})
	defer config.Store(&config.Config{})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-haiku-4-5","stream":true,"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"Perform a web search for the query: 广州天气"}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	out, _ := io.ReadAll(resp.Body)
	resp.Body.Close()

	rg.mu.Lock()
	defer rg.mu.Unlock()
	if rg.called != 1 {
		t.Fatalf("单请求模式应只打 1 次上游，实际 %d 次", rg.called)
	}
	sb := string(rg.body)
	if !strings.Contains(sb, `Perform a web search for the query: 广州天气\n\nCurrent date and time is`) {
		t.Errorf("摘要指令应注入到标记所在字符串内，实际请求体: %s", sb)
	}
	if !strings.Contains(sb, "medium-detail plaintext summary") {
		t.Errorf("enhance_search 的 mid 档指令未注入")
	}
	s := string(out)
	if !strings.Contains(s, "server_tool_use") {
		t.Errorf("响应缺 server_tool_use 块（上游 SSE 应原样透传）")
	}
	if !strings.Contains(s, "Result 1: summary") {
		t.Errorf("响应缺上游摘要文本（上游 SSE 应原样透传）")
	}
}

// TestSearchFallbackWithImage end-to-end: search requests with images always take search_fallback (image or not), multimodal_fallback must not be hit.
func TestSearchFallbackWithImage(t *testing.T) {
	resetStats()
	var mg struct {
		mu     sync.Mutex
		model  string
		called bool
	}
	mfMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		mg.mu.Lock()
		mg.called = true
		mg.model = extractModel(body)
		mg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer mfMock.Close()

	sfCalled := false
	sfMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		sfCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer sfMock.Close()

	routeCalled := false
	routeMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		routeCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer routeMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: routeMock.URL, API: "sk-route-xxx", Model: "ark-opus", TextOnly: true, NoSearch: true},
		},
		SearchFallback:     &config.SearchRoute{URL: sfMock.URL, API: "sk-sf-xxx", Model: "deepseek-search"},
		MultimodalFallback: &config.MultimodalRoute{URL: mfMock.URL, API: "sk-mf-xxx", Model: "kimi-vl"}, // NoSearch defaults to false; search supported
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	// Carries both an image and a search tool
	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":[{"type":"text","text":"搜图里的"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if !sfCalled {
		t.Fatalf("应命中 search_fallback（带图搜索一律走 sf）")
	}
	if routeCalled {
		t.Errorf("不应命中原 route 上游")
	}
	mg.mu.Lock()
	defer mg.mu.Unlock()
	if mg.called {
		t.Errorf("不应命中 multimodal_fallback（搜索请求不走 mf）")
	}
}

// TestSearchFallbackWithImageSfSupports end-to-end: image search takes search_fallback (mf not hit).
func TestSearchFallbackWithImageSfSupports(t *testing.T) {
	resetStats()
	var fg struct {
		mu     sync.Mutex
		called bool
		model  string
	}
	sfMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		fg.mu.Lock()
		fg.called = true
		fg.model = extractModel(body)
		fg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer sfMock.Close()

	mfCalled := false
	mfMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mfCalled = true
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer mfMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: "http://no-route.example.com", API: "sk-route-xxx", Model: "ark-opus", TextOnly: true, NoSearch: true},
		},
		SearchFallback:     &config.SearchRoute{URL: sfMock.URL, API: "sk-sf-xxx", Model: "kimi-vl"},
		MultimodalFallback: &config.MultimodalRoute{URL: mfMock.URL, API: "sk-mf-xxx", Model: "kimi-vl"},
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	if mfCalled {
		t.Errorf("不应命中 multimodal_fallback（search_fallback 两个能力都满足，应优先）")
	}
	fg.mu.Lock()
	defer fg.mu.Unlock()
	if !fg.called {
		t.Fatalf("应命中 search_fallback")
	}
	if fg.model != "kimi-vl" {
		t.Errorf("search_fallback 收到的 model = %q, want kimi-vl", fg.model)
	}
}

// TestSearchFallbackNotConfigured end-to-end: with search + no_search + neither sf/mf configured,
// degrades to the original route upstream.
func TestSearchFallbackNotConfigured(t *testing.T) {
	resetStats()
	var rg struct {
		mu     sync.Mutex
		called bool
	}
	routeMock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		rg.mu.Lock()
		rg.called = true
		rg.mu.Unlock()
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: [DONE]\n\n")
	}))
	defer routeMock.Close()

	config.Store(&config.Config{
		Upstream:           "http://no-default.example.com",
		MaxRetries:         0,
		TotalBudgetSec:     10,
		RecentSampleWindow: 5,
		Routes: []config.RouteRule{
			{Pattern: "claude-opus*", URL: routeMock.URL, API: "sk-route-xxx", Model: "ark-opus", NoSearch: true},
		},
		// Neither SearchFallback nor MultimodalFallback configured
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"搜一下"}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	io.Copy(io.Discard, resp.Body)
	resp.Body.Close()

	rg.mu.Lock()
	defer rg.mu.Unlock()
	if !rg.called {
		t.Fatalf("未配兜底时应降级走原 route 上游")
	}
}

// TestRetryPingKeepalive end-to-end: upstream 429s twice, then 200 on the third.
// The proxy should send SSE pings during retries and finally pass through the 200 message_start stream.
func TestRetryPingKeepalive(t *testing.T) {
	resetStats()
	var mu sync.Mutex
	count := 0
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		count++
		n := count
		mu.Unlock()
		if n < 3 {
			w.WriteHeader(429)
			return
		}
		w.Header().Set("Content-Type", "text/event-stream")
		w.WriteHeader(200)
		fmt.Fprint(w, "data: {\"type\":\"message_start\",\"message\":{\"model\":\"x\",\"usage\":{\"output_tokens\":1}}}\n\ndata: [DONE]\n\n")
	}))
	defer mock.Close()

	config.Store(&config.Config{
		Upstream:           mock.URL,
		RetryStatusCodes:   []int{429, 500, 502, 503, 504},
		MaxRetries:         5,
		BaseDelaySec:       0.1,
		MaxDelaySec:        0.3,
		TotalBudgetSec:     10,
		PingIntervalSec:    0.03,
		RecentSampleWindow: 5,
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"claude-opus-4-8","messages":[{"role":"user","content":"hi"}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()

	if resp.StatusCode != 200 {
		t.Errorf("状态码 = %d, want 200", resp.StatusCode)
	}
	s := string(body)
	if !strings.Contains(s, "event: ping") {
		t.Errorf("重试期间应发 SSE ping 保活, got: %q", s)
	}
	if !strings.Contains(s, "message_start") {
		t.Errorf("重试成功后应透传 message_start, got: %q", s)
	}
}

// TestRetryBackoffCancellable end-to-end: persistent upstream 429 + long backoff,
// client cancels midway; the proxy should stop fast via sleepWithPing's ctx.Done, not sleep the full backoff.
func TestRetryBackoffCancellable(t *testing.T) {
	resetStats()
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(429)
	}))
	defer mock.Close()

	config.Store(&config.Config{
		Upstream:           mock.URL,
		RetryStatusCodes:   []int{429, 500, 502, 503, 504},
		MaxRetries:         50,
		BaseDelaySec:       10, // Long backoff, to ensure it doesn't end via that
		MaxDelaySec:        20,
		TotalBudgetSec:     120,
		PingIntervalSec:    1,
		RecentSampleWindow: 5,
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	ctx, cancel := context.WithCancel(context.Background())
	req, _ := http.NewRequestWithContext(ctx, "POST", proxy.URL+"/v1/messages",
		strings.NewReader(`{"model":"x","messages":[{"role":"user","content":"hi"}]}`))
	req.Header.Set("Content-Type", "application/json")

	start := time.Now()
	go func() {
		time.Sleep(200 * time.Millisecond)
		cancel()
	}()
	resp, err := http.DefaultClient.Do(req)
	elapsed := time.Since(start)
	if err == nil {
		io.Copy(io.Discard, resp.Body)
		resp.Body.Close()
	}
	// After the client cancels, sleepWithPing should immediately detect ctx.Done and return; it must not sleep the full 10s backoff.
	if elapsed > 2*time.Second {
		t.Errorf("客户端取消后代理耗时 %v，应快速停止(<2s)", elapsed)
	}
}

// TestRetryExhaustedSSEError end-to-end: persistent upstream 429, retries exhausted.
// The first retry already sent 200 keepalive headers, so the 429 can't be passed through; an SSE error (overloaded_error) is sent instead.
func TestRetryExhaustedSSEError(t *testing.T) {
	resetStats()
	mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(429)
	}))
	defer mock.Close()

	config.Store(&config.Config{
		Upstream:           mock.URL,
		RetryStatusCodes:   []int{429, 500, 502, 503, 504},
		MaxRetries:         1,
		BaseDelaySec:       0.05,
		MaxDelaySec:        0.1,
		TotalBudgetSec:     10,
		PingIntervalSec:    0.02,
		RecentSampleWindow: 5,
	})
	recorder.Stats.ResetSampleCap(5)

	proxy := httptest.NewServer(http.HandlerFunc(handler))
	defer proxy.Close()

	resp, err := http.Post(proxy.URL+"/v1/messages", "application/json",
		strings.NewReader(`{"model":"x","messages":[{"role":"user","content":"hi"}]}`))
	if err != nil {
		t.Fatalf("请求失败: %v", err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()

	// 200 keepalive headers already sent; an SSE error is sent at exhaustion instead of 429.
	if resp.StatusCode != 200 {
		t.Errorf("状态码 = %d, want 200(已发保活头)", resp.StatusCode)
	}
	s := string(body)
	if !strings.Contains(s, "event: error") {
		t.Errorf("用尽应发 SSE error 事件, got: %q", s)
	}
	if !strings.Contains(s, "overloaded_error") {
		t.Errorf("SSE error 应含 overloaded_error, got: %q", s)
	}
}

// TestWriteSSEErrorGaveUp: the retry-exhaustion fallback writeSSEError sets flight.gaveUp,
// which the finished-stream status column shows as [重试尽]; the Anthropic port sends overloaded_error,
// the Responses native passthrough port sends response.failed.
func TestWriteSSEErrorGaveUp(t *testing.T) {
	f := &recorder.Flight{}
	rec := httptest.NewRecorder()
	writeSSEError(rec, nil, "upstream status 429", f)
	if !f.GaveUp {
		t.Error("writeSSEError 未置 gaveUp")
	}
	if s := rec.Body.String(); !strings.Contains(s, "overloaded_error") || !strings.Contains(s, "upstream status 429") {
		t.Errorf("Anthropic 兜底事件形态不对: %q", s)
	}

	f2 := &recorder.Flight{Translated: translate.TranslatedResponsesRaw}
	rec2 := httptest.NewRecorder()
	writeSSEError(rec2, nil, "x", f2)
	if !f2.GaveUp {
		t.Error("responses-raw 未置 gaveUp")
	}
	if s := rec2.Body.String(); !strings.Contains(s, "response.failed") {
		t.Errorf("responses-raw 兜底事件形态不对: %q", s)
	}
}

// TestClassifierThinkingPerSource verifies the per-source overrides: classifier_thinking_cc / classifier_thinking_codex
// win over the shared classifier_thinking for their own source; an unset override falls back to the shared value,
// and with neither set the source's requests pass through with thinking untouched.
func TestClassifierThinkingPerSource(t *testing.T) {
	ccAdaptive := []byte(`{"system":"You are a security monitor.","thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[]}`)
	codexAdaptive := []byte(`{"system":"You are judging one planned coding-agent action.","thinking":{"type":"adaptive"},"messages":[]}`)

	t.Run("cc override off wins over shared low", func(t *testing.T) {
		resetStats()
		config.Store(&config.Config{ClassifierRoute: &config.ClassifierRoute{ClassifierThinking: "low", ClassifierThinkingCC: "off"}})
		out, _ := maybeRewriteClassifier(ccAdaptive)
		p := parseBody(t, out)
		if th, _ := p["thinking"].(map[string]interface{}); th["type"] != "disabled" {
			t.Errorf("cc override off should disable thinking, got %v", p["thinking"])
		}
		out, _ = maybeRewriteClassifier(codexAdaptive)
		p = parseBody(t, out)
		// Shared "low" fallback: the off phase runs here; the low upgrade happens post-routing in the handler.
		if th, _ := p["thinking"].(map[string]interface{}); th["type"] != "disabled" {
			t.Errorf("codex falls back to shared low: thinking=%v want disabled (off phase)", p["thinking"])
		}
		if rwCC, rwCX := recorder.Stats.ClassifierRewritesCC.Load(), recorder.Stats.ClassifierRewritesCodex.Load(); rwCC != 1 || rwCX != 1 {
			t.Errorf("rewrites CC/Codex = %d/%d, want 1/1", rwCC, rwCX)
		}
	})

	t.Run("codex-only policy leaves cc untouched", func(t *testing.T) {
		resetStats()
		config.Store(&config.Config{ClassifierRoute: &config.ClassifierRoute{ClassifierThinkingCodex: "low"}})
		if out, _ := maybeRewriteClassifier(ccAdaptive); !bytes.Equal(out, ccAdaptive) {
			t.Errorf("cc has no effective policy (shared unset, cc override unset): should pass through untouched")
		}
		out, _ := maybeRewriteClassifier(codexAdaptive)
		p := parseBody(t, out)
		if th, _ := p["thinking"].(map[string]interface{}); th["type"] != "disabled" {
			t.Errorf("codex override low: thinking=%v want disabled (off phase)", p["thinking"])
		}
		if p["reasoning_effort"] != "none" {
			t.Errorf("codex override low: reasoning_effort=%v want none (appended)", p["reasoning_effort"])
		}
	})

	t.Run("empty override falls back to shared, not to empty", func(t *testing.T) {
		resetStats()
		config.Store(&config.Config{ClassifierRoute: &config.ClassifierRoute{ClassifierThinking: "off", ClassifierThinkingCodex: "low"}})
		out, _ := maybeRewriteClassifier(ccAdaptive)
		p := parseBody(t, out)
		if th, _ := p["thinking"].(map[string]interface{}); th["type"] != "disabled" {
			t.Errorf("cc falls back to shared off: thinking=%v want disabled", p["thinking"])
		}
	})
}

// TestClassifierLowOffThenUpgrade locks the redefined classifier "low" policy end-to-end: any thinking shape is
// first normalized to off, then the post-routing quiet upgrade sends low thinking upstream (adaptive-class model:
// adaptive + effort low; budget-class: enabled + 2048) while thinking blocks are stripped from the response — the
// client sees a thinking-off reply. max_tokens is never rewritten: a ceiling too small for low thinking (under 2048
// for either shape) leaves the request thinking-off.
func TestClassifierLowOffThenUpgrade(t *testing.T) {
	const thinkSSE = "event: message_start\n" +
		"data: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"model\":\"x\",\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n" +
		"event: content_block_start\n" +
		"data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"hmm\"}}\n\n" +
		"event: content_block_delta\n" +
		"data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"...\"}}\n\n" +
		"event: content_block_stop\n" +
		"data: {\"type\":\"content_block_stop\",\"index\":0}\n\n" +
		"event: content_block_start\n" +
		"data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n" +
		"event: content_block_delta\n" +
		"data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"OK\"}}\n\n" +
		"event: content_block_stop\n" +
		"data: {\"type\":\"content_block_stop\",\"index\":1}\n\n" +
		"event: message_delta\n" +
		"data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n" +
		"event: message_stop\n" +
		"data: {\"type\":\"message_stop\"}\n\n"

	run := func(t *testing.T, body string) (map[string]interface{}, []byte) {
		t.Helper()
		resetStats()
		var upBody map[string]interface{}
		mock := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			b, _ := io.ReadAll(r.Body)
			_ = json.Unmarshal(b, &upBody)
			w.Header().Set("Content-Type", "text/event-stream")
			w.WriteHeader(200)
			io.WriteString(w, thinkSSE)
		}))
		defer mock.Close()
		config.Store(&config.Config{Upstream: mock.URL, MaxRetries: 0, TotalBudgetSec: 10,
			ClassifierRoute: &config.ClassifierRoute{URL: mock.URL, ClassifierThinking: "low"}})
		defer config.Store(&config.Config{})
		proxy := httptest.NewServer(http.HandlerFunc(handler))
		defer proxy.Close()
		resp, err := http.Post(proxy.URL+"/v1/messages", "application/json", strings.NewReader(body))
		if err != nil {
			t.Fatalf("post failed: %v", err)
		}
		respBody, _ := io.ReadAll(resp.Body)
		resp.Body.Close()
		return upBody, respBody
	}

	t.Run("adaptive model: upgraded to adaptive low and stripped", func(t *testing.T) {
		up, respBody := run(t, `{"model":"claude-fable-5","system":"You are a security monitor.","thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"max_tokens":4096,"messages":[{"role":"user","content":"hi"}]}`)
		th := jsonutil.AsObj(up["thinking"])
		if jsonutil.ObjStr(th, "type") != "adaptive" {
			t.Errorf("upstream thinking type=%v want adaptive", up["thinking"])
		}
		if jsonutil.ObjStr(jsonutil.AsObj(up["output_config"]), "effort") != "low" {
			t.Errorf("upstream output_config=%v want effort low", up["output_config"])
		}
		if up["reasoning_effort"] != "low" {
			t.Errorf("upstream reasoning_effort=%v want low", up["reasoning_effort"])
		}
		if bytes.Contains(respBody, []byte("thinking_delta")) {
			t.Errorf("response should be stripped of thinking blocks, got: %s", respBody)
		}
		if !bytes.Contains(respBody, []byte("text_delta")) {
			t.Errorf("response should keep the text block, got: %s", respBody)
		}
	})

	t.Run("budget model: upgraded to enabled 2048 and stripped", func(t *testing.T) {
		up, respBody := run(t, `{"model":"x","system":"You are a security monitor.","thinking":{"type":"enabled","budget_tokens":8192},"max_tokens":4096,"messages":[{"role":"user","content":"hi"}]}`)
		th := jsonutil.AsObj(up["thinking"])
		if jsonutil.ObjStr(th, "type") != "enabled" || jsonutil.ToInt64(th["budget_tokens"]) != 2048 {
			t.Errorf("upstream thinking=%v want enabled/2048", up["thinking"])
		}
		if bytes.Contains(respBody, []byte("thinking_delta")) {
			t.Errorf("response should be stripped of thinking blocks, got: %s", respBody)
		}
	})

	t.Run("tiny ceiling: upgrade abandoned, max_tokens untouched, stays thinking-off", func(t *testing.T) {
		up, _ := run(t, `{"model":"x","system":"You are a security monitor.","thinking":{"type":"enabled","budget_tokens":8192},"max_tokens":1000,"messages":[{"role":"user","content":"hi"}]}`)
		th := jsonutil.AsObj(up["thinking"])
		if jsonutil.ObjStr(th, "type") != "disabled" {
			t.Errorf("upstream thinking=%v want disabled (1000 cannot fit low thinking; upgrade abandoned)", up["thinking"])
		}
		if jsonutil.ToInt64(up["max_tokens"]) != 1000 {
			t.Errorf("upstream max_tokens=%v want 1000 untouched (never raised)", up["max_tokens"])
		}
		if up["reasoning_effort"] != "none" {
			t.Errorf("abandoned upgrade leaves the classifier off phase's reasoning_effort=none, got %v", up["reasoning_effort"])
		}
	})

	t.Run("already thinking-off: off phase passes through, upgrade counts the one real rewrite", func(t *testing.T) {
		up, respBody := run(t, `{"model":"x","system":"You are a security monitor.","thinking":{"type":"disabled"},"max_tokens":4096,"messages":[{"role":"user","content":"hi"}]}`)
		th := jsonutil.AsObj(up["thinking"])
		if jsonutil.ObjStr(th, "type") != "enabled" || jsonutil.ToInt64(th["budget_tokens"]) != 2048 {
			t.Errorf("upstream thinking=%v want enabled/2048", up["thinking"])
		}
		if jsonutil.ToInt64(up["max_tokens"]) != 4096 {
			t.Errorf("upstream max_tokens=%v want 4096 untouched", up["max_tokens"])
		}
		if up["reasoning_effort"] != "low" {
			t.Errorf("upstream reasoning_effort=%v want low (set by the upgrade, not the skipped off phase)", up["reasoning_effort"])
		}
		if bytes.Contains(respBody, []byte("thinking_delta")) {
			t.Errorf("upgraded response must be stripped, got: %s", respBody)
		}
		if got := recorder.Stats.ClassifierRewrites.Load(); got != 1 {
			t.Errorf("classifierRewrites=%d want 1 (the upgrade is the one real rewrite; the skipped off phase must not count)", got)
		}
	})

	t.Run("already thinking-off, tiny ceiling: stays off, no rewrite counted", func(t *testing.T) {
		up, _ := run(t, `{"model":"x","system":"You are a security monitor.","thinking":{"type":"disabled"},"max_tokens":64,"messages":[{"role":"user","content":"hi"}]}`)
		th := jsonutil.AsObj(up["thinking"])
		if jsonutil.ObjStr(th, "type") != "disabled" {
			t.Errorf("upstream thinking=%v want disabled (64 cannot fit low thinking; upgrade abandoned, client ceiling untouched)", up["thinking"])
		}
		if jsonutil.ToInt64(up["max_tokens"]) != 64 {
			t.Errorf("upstream max_tokens=%v want 64 untouched (never raised)", up["max_tokens"])
		}
		if got := recorder.Stats.ClassifierRewrites.Load(); got != 0 {
			t.Errorf("classifierRewrites=%d want 0 (nothing was rewritten)", got)
		}
	})

	t.Run("already low: full pass-through, thinking kept in the response, no count", func(t *testing.T) {
		up, respBody := run(t, `{"model":"x","system":"You are a security monitor.","thinking":{"type":"enabled","budget_tokens":2048},"max_tokens":4096,"messages":[{"role":"user","content":"hi"}]}`)
		th := jsonutil.AsObj(up["thinking"])
		if jsonutil.ObjStr(th, "type") != "enabled" || jsonutil.ToInt64(th["budget_tokens"]) != 2048 {
			t.Errorf("upstream thinking=%v want the client's own enabled/2048, untouched", up["thinking"])
		}
		if _, ok := up["reasoning_effort"]; ok {
			t.Errorf("pass-through must not append reasoning_effort, got %v", up["reasoning_effort"])
		}
		if !bytes.Contains(respBody, []byte("thinking_delta")) {
			t.Errorf("the client asked for thinking (low): the response must keep thinking blocks, got: %s", respBody)
		}
		if got := recorder.Stats.ClassifierRewrites.Load(); got != 0 {
			t.Errorf("classifierRewrites=%d want 0 (no rewrite happened)", got)
		}
	})
}

// TestClassifierAlreadyTargetPassThrough verifies the classifier rewrite's idempotence, judged by the
// Anthropic-native thinking knobs alone (the thinking field, plus output_config's effort for adaptive models):
// already-off under "off" and already-low under "low" pass through byte-identical and uncounted. The
// belt-and-braces fields the proxy itself would add when forcing a mode (reasoning_effort, reasoning) are never
// judgment criteria — their presence or absence doesn't change what the request's thinking mode already is.
// thinking absent is neither off nor low (adaptive models think by default), so bare bodies still normalize.
func TestClassifierAlreadyTargetPassThrough(t *testing.T) {
	const sys = `"system":"You are a security monitor. Check this."`
	cases := []struct {
		name      string
		mode      string // classifier_thinking value
		body      string
		wantPass  bool  // byte-identical passthrough
		wantCount int64 // classifierRewrites delta
	}{
		{"off policy, already disabled", "off",
			`{"model":"x",` + sys + `,"thinking":{"type":"disabled"},"max_tokens":64,"messages":[]}`, true, 0},
		{"off policy, disabled + effort none (aux field irrelevant)", "off",
			`{"model":"x",` + sys + `,"thinking":{"type":"disabled"},"reasoning_effort":"none","max_tokens":64,"messages":[]}`, true, 0},
		{"off policy, disabled + reasoning present (aux field irrelevant)", "off",
			`{"model":"x",` + sys + `,"thinking":{"type":"disabled"},"reasoning":{"effort":"none"},"max_tokens":64,"messages":[]}`, true, 0},
		{"off policy, off word but thinking absent (not enforceably off)", "off",
			`{"model":"x",` + sys + `,"reasoning_effort":"off","max_tokens":64,"messages":[]}`, false, 1},
		{"off policy, no thinking fields at all (adaptive default thinks)", "off",
			`{"model":"x",` + sys + `,"max_tokens":64,"messages":[]}`, false, 1},
		{"low policy, already disabled (off phase skips; the upgrade owns the rewrite)", "low",
			`{"model":"x",` + sys + `,"thinking":{"type":"disabled"},"max_tokens":64,"messages":[]}`, true, 0},
		{"low policy, disabled + effort high (aux contradiction ignored; the upgrade fixes it)", "low",
			`{"model":"x",` + sys + `,"thinking":{"type":"disabled"},"reasoning_effort":"high","max_tokens":64,"messages":[]}`, true, 0},
		{"low policy, effort low word alone (thinking absent: not enforceably low)", "low",
			`{"model":"x",` + sys + `,"reasoning_effort":"low","max_tokens":64,"messages":[]}`, false, 1},
		{"low policy, adaptive + output_config low", "low",
			`{"model":"x",` + sys + `,"thinking":{"type":"adaptive"},"output_config":{"effort":"low"},"max_tokens":4096,"messages":[]}`, true, 0},
		{"low policy, enabled budget 1024", "low",
			`{"model":"x",` + sys + `,"thinking":{"type":"enabled","budget_tokens":1024},"max_tokens":4096,"messages":[]}`, true, 0},
		{"low policy, enabled budget 2048", "low",
			`{"model":"x",` + sys + `,"thinking":{"type":"enabled","budget_tokens":2048},"max_tokens":4096,"messages":[]}`, true, 0},
		{"low policy, enabled budget 1024 + native effort high (contradicting native knobs)", "low",
			`{"model":"x",` + sys + `,"thinking":{"type":"enabled","budget_tokens":1024},"output_config":{"effort":"high"},"max_tokens":4096,"messages":[]}`, false, 1},
		{"low policy, enabled budget 8192", "low",
			`{"model":"x",` + sys + `,"thinking":{"type":"enabled","budget_tokens":8192},"max_tokens":4096,"messages":[]}`, false, 1},
		{"low policy, adaptive + effort high", "low",
			`{"model":"x",` + sys + `,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"max_tokens":4096,"messages":[]}`, false, 1},
		{"low policy, bare adaptive (default effort is not low)", "low",
			`{"model":"x",` + sys + `,"thinking":{"type":"adaptive"},"max_tokens":4096,"messages":[]}`, false, 1},
		{"off policy, enabled 1024 (low is not off)", "off",
			`{"model":"x",` + sys + `,"thinking":{"type":"enabled","budget_tokens":1024},"max_tokens":4096,"messages":[]}`, false, 1},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			resetStats()
			config.Store(&config.Config{ClassifierRoute: &config.ClassifierRoute{ClassifierThinking: tc.mode}})
			defer config.Store(&config.Config{})
			out, _ := maybeRewriteClassifier([]byte(tc.body))
			if tc.wantPass && !bytes.Equal(out, []byte(tc.body)) {
				t.Errorf("want byte-identical passthrough, got %s", out)
			}
			if !tc.wantPass && bytes.Equal(out, []byte(tc.body)) {
				t.Errorf("want a rewrite, body unchanged")
			}
			if got := recorder.Stats.ClassifierRewrites.Load(); got != tc.wantCount {
				t.Errorf("classifierRewrites=%d want %d", got, tc.wantCount)
			}
		})
	}
}

// TestNoTrayFlagRegistered: the -no-tray flag must exist and default to false — headless runs
// (CI runners, the smoke rig) rely on it to skip the system tray.
func TestNoTrayFlagRegistered(t *testing.T) {
	f := flag.Lookup("no-tray")
	if f == nil {
		t.Fatal("缺少 -no-tray 标志：无头模式（CI/冒烟）需要它关闭托盘")
	}
	if f.DefValue != "false" {
		t.Errorf("-no-tray 默认值应为 false，实际为 %q", f.DefValue)
	}
}

// TestLoadConfigSearchFallbackThinkingValidation locks search_fallback.thinking to the same enum as
// routes[].thinking: the fallback is a route for diverted search requests, so a misconfigured shape
// must fail at load instead of silently falling back to the client model's mapping.
func TestLoadConfigSearchFallbackThinkingValidation(t *testing.T) {
	writeCfg := func(t *testing.T, thinking string) string {
		body := `{"upstream":"http://x","search_fallback":{"url":"http://y","thinking":"` + thinking + `"}}`
		p := filepath.Join(t.TempDir(), "config.json")
		if err := os.WriteFile(p, []byte(body), 0644); err != nil {
			t.Fatal(err)
		}
		return p
	}
	for _, v := range []string{"", "auto", "adaptive", "budget"} {
		if _, _, err := config.LoadConfig(writeCfg(t, v)); err != nil {
			t.Errorf("search_fallback thinking=%q should be legal: %v", v, err)
		}
	}
	if _, _, err := config.LoadConfig(writeCfg(t, "turbo")); err == nil {
		t.Error("search_fallback thinking=turbo should fail")
	}
}

// TestDeleteFieldSpanWhitespace pins the byte-exact deletion of a top-level field across comma and
// whitespace shapes: the surviving document must stay valid JSON and keep the other fields' bytes.
// The whitespace-before-comma form ("speed":1 , ...) regressed the fast-route rewrite to "{ , ...}".
func TestDeleteFieldSpanWhitespace(t *testing.T) {
	cases := []struct{ in, want string }{
		{`{"speed":"fast","model":"x"}`, `{"model":"x"}`},
		{`{"speed":"fast" , "model":"x"}`, `{ "model":"x"}`},
		{`{"model":"x" , "speed":"fast"}`, `{"model":"x" }`},
		{`{"a":1,"speed":"fast" ,"b":2}`, `{"a":1 ,"b":2}`},
		{`{"speed":"fast"}`, `{}`},
	}
	for _, c := range cases {
		got := string(removeSpeedField([]byte(c.in)))
		if got != c.want {
			t.Errorf("removeSpeedField(%s) = %q（应为 %q）", c.in, got, c.want)
		}
		if !json.Valid([]byte(got)) {
			t.Errorf("removeSpeedField(%s) 产出非法 JSON: %s", c.in, got)
		}
	}
}
