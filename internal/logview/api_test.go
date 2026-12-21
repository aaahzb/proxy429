package logview

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"proxy429/internal/config"
	"proxy429/internal/recorder"
	"strconv"
	"strings"
	"testing"
	"time"
)

// TestLogDataHeat pins the console contract: /__logs/data carries heatBase (the absolute slot number of
// heat[0]) and a 192-entry heat array ordered oldest-first, each entry
// [requests, output tokens, input tokens, bytes up, bytes down].
func TestLogDataHeat(t *testing.T) {
	recorder.HeatMu.Lock()
	recorder.Heat = [recorder.HeatSlots]recorder.HeatSlot{}
	recorder.HeatMu.Unlock()
	now := time.Now()
	recorder.HeatAdd(now, 3, 30, 300, 3000, 30000)

	rec := httptest.NewRecorder()
	req := httptest.NewRequest("GET", "/__logs/data", nil)
	req.RemoteAddr = "127.0.0.1:1234" // isLocalRequest gate
	logDataHandler(rec, req)
	var d struct {
		HeatBase int64      `json:"heatBase"`
		Heat     [][5]int64 `json:"heat"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &d); err != nil {
		t.Fatalf("logData JSON: %v", err)
	}
	cur := now.Unix() / 900
	if d.HeatBase != cur-recorder.HeatSlots+1 {
		t.Errorf("heatBase=%d, want %d", d.HeatBase, cur-recorder.HeatSlots+1)
	}
	if len(d.Heat) != recorder.HeatSlots {
		t.Fatalf("heat 长度=%d, want %d", len(d.Heat), recorder.HeatSlots)
	}
	if got := d.Heat[recorder.HeatSlots-1]; got != [5]int64{3, 30, 300, 3000, 30000} {
		t.Errorf("最新槽=%v, want [3 30 300 3000 30000]", got)
	}
}

// TestLogDataClassifierSplit verifies /__logs/data exposes the per-source classifier counters
// (the status card's hover tooltip / click modal read them for the per-source breakdown).
func TestLogDataClassifierSplit(t *testing.T) {
	resetStats()
	recorder.Stats.ClassifierHits.Store(9)
	recorder.Stats.ClassifierRewrites.Store(6)
	recorder.Stats.ClassifierHitsCC.Store(3)
	recorder.Stats.ClassifierRewritesCC.Store(1)
	recorder.Stats.ClassifierHitsCodex.Store(2)
	recorder.Stats.ClassifierRewritesCodex.Store(2)
	recorder.Stats.ClassifierHitsGrok.Store(4)
	recorder.Stats.ClassifierRewritesGrok.Store(3)

	req := httptest.NewRequest("GET", "/__logs/data", nil)
	req.RemoteAddr = "127.0.0.1:1234" // isLocalRequest gate
	rec := httptest.NewRecorder()
	logDataHandler(rec, req)
	if rec.Code != 200 {
		t.Fatalf("status=%d, want 200", rec.Code)
	}
	var d map[string]interface{}
	if err := json.NewDecoder(rec.Body).Decode(&d); err != nil {
		t.Fatalf("decode: %v", err)
	}
	for k, want := range map[string]float64{
		"classifiers": 9, "classifierNoThink": 6,
		"classifiersCC": 3, "classifierRewritesCC": 1,
		"classifiersCodex": 2, "classifierRewritesCodex": 2,
		"classifiersGrok": 4, "classifierRewritesGrok": 3,
	} {
		if got, ok := d[k].(float64); !ok || got != want {
			t.Errorf("%s=%v, want %v", k, d[k], want)
		}
	}
}

// TestRecentFlightsNoStopField verifies the finished-streams JSON carries the noStop flag for the web badge.
func TestRecentFlightsNoStopField(t *testing.T) {
	resetStats()
	oldFinished := recorder.Finished
	defer func() { recorder.Finished = oldFinished }()
	recorder.Finished = []recorder.FinishedFlight{{ID: 1, NoStop: true}}

	req := httptest.NewRequest("GET", "/__recentflights", nil)
	req.RemoteAddr = "127.0.0.1:1"
	rec := httptest.NewRecorder()
	RecentFlightsHandler(rec, req)
	var d struct {
		List []struct {
			NoStop bool `json:"noStop"`
		} `json:"list"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &d); err != nil {
		t.Fatalf("响应非 JSON: %v", err)
	}
	if len(d.List) != 1 || !d.List[0].NoStop {
		t.Errorf("recentFlights 应带 noStop:true，实际 %s", rec.Body.String())
	}
}

// TestRecentFlightsCompactionFields verifies the finished-streams JSON carries the compaction badge flag and the
// compact result derived from the stream's usage: the badge percent plus the full hover description. A row without
// parsed usage keeps both empty (no numbers), and a non-compaction row never carries a result even when its usage
// would produce one.
func TestRecentFlightsCompactionFields(t *testing.T) {
	resetStats()
	oldFinished := recorder.Finished
	defer func() { recorder.Finished = oldFinished }()
	recorder.Finished = []recorder.FinishedFlight{
		{ID: 1, Compaction: true, InTokens: 1000, CacheRead: 169000, OutTokens: 20000},
		{ID: 2, Compaction: true},
		{ID: 3, InTokens: 1000, CacheRead: 169000, OutTokens: 20000},
	}

	req := httptest.NewRequest("GET", "/__recentflights", nil)
	req.RemoteAddr = "127.0.0.1:1"
	rec := httptest.NewRecorder()
	RecentFlightsHandler(rec, req)
	var d struct {
		List []struct {
			ID             uint64 `json:"id"`
			Compaction     bool   `json:"compaction"`
			CompactSave    string `json:"compactSave"`
			CompactSavePct string `json:"compactSavePct"`
		} `json:"list"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &d); err != nil {
		t.Fatalf("响应非 JSON: %v", err)
	}
	if len(d.List) != 3 {
		t.Fatalf("recentFlights 应有 3 行，实际 %s", rec.Body.String())
	}
	// Newest first: ID 3 (plain), ID 2 (no usage), ID 1 (170k->20k, 88% / 88%).
	if got := d.List[0]; got.ID != 3 || got.Compaction || got.CompactSave != "" || got.CompactSavePct != "" {
		t.Errorf("non-compaction row = %+v, want compaction false and empty compact result", got)
	}
	if got := d.List[1]; got.ID != 2 || !got.Compaction || got.CompactSave != "" || got.CompactSavePct != "" {
		t.Errorf("row without usage = %+v, want compaction true and empty compact result", got)
	}
	if got := d.List[2]; got.ID != 1 || !got.Compaction || got.CompactSave != "170k->20k, 88%" || got.CompactSavePct != "88%" {
		t.Errorf("row with usage = %+v, want compaction true, compactSave 170k->20k, 88%% and compactSavePct 88%%", got)
	}
}

// TestRecentFlightsTokensField verifies the finished-streams JSON carries the token in/out column:
// "-" when nothing was received, "input/-" for a stream cancelled before the usage delta, and
// "input/output" for a complete one. bytes stays on the row for the cell's hover title.
func TestRecentFlightsTokensField(t *testing.T) {
	resetStats()
	oldFinished := recorder.Finished
	defer func() { recorder.Finished = oldFinished }()
	recorder.Finished = []recorder.FinishedFlight{
		{ID: 1, Bytes: 394000, TokIn: 107000, TokInSeen: true},
		{ID: 2, TokIn: 18, TokInSeen: true, TokOut: 10, TokOutSeen: true},
		{ID: 3},
	}

	req := httptest.NewRequest("GET", "/__recentflights", nil)
	req.RemoteAddr = "127.0.0.1:1"
	rec := httptest.NewRecorder()
	RecentFlightsHandler(rec, req)
	var d struct {
		List []struct {
			ID     uint64 `json:"id"`
			Tokens string `json:"tokens"`
			Bytes  int64  `json:"bytes"`
		} `json:"list"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &d); err != nil {
		t.Fatalf("响应非 JSON: %v", err)
	}
	if len(d.List) != 3 {
		t.Fatalf("recentFlights 应有 3 行，实际 %s", rec.Body.String())
	}
	// Newest first: ID 3 (nothing received), ID 2 (complete), ID 1 (cancelled before the delta).
	if got := d.List[0]; got.ID != 3 || got.Tokens != "-" {
		t.Errorf("row without usage = %+v, want tokens -", got)
	}
	if got := d.List[1]; got.ID != 2 || got.Tokens != "18/10" {
		t.Errorf("complete row = %+v, want tokens 18/10", got)
	}
	if got := d.List[2]; got.ID != 1 || got.Tokens != "107k/-" || got.Bytes != 394000 {
		t.Errorf("cancelled row = %+v, want tokens 107k/- with bytes kept for the hover title", got)
	}
}

// TestLogDataFlightTokens verifies the in-flight JSON always carries the live token in/out value,
// which is a bare "-" when neither side has been received.
func TestLogDataFlightTokens(t *testing.T) {
	resetStats()
	defer func() {
		recorder.Flights.Mu.Lock()
		delete(recorder.Flights.M, 7)
		delete(recorder.Flights.M, 8)
		recorder.Flights.Mu.Unlock()
	}()
	f := &recorder.Flight{ID: 7}
	f.NoteLiveUsage(107000, 0, 0, 4, true)
	blank := &recorder.Flight{ID: 8}
	recorder.Flights.Mu.Lock()
	recorder.Flights.M[7] = f
	recorder.Flights.M[8] = blank
	recorder.Flights.Mu.Unlock()

	req := httptest.NewRequest("GET", "/__logs/data", nil)
	req.RemoteAddr = "127.0.0.1:1234" // isLocalRequest gate
	rec := httptest.NewRecorder()
	logDataHandler(rec, req)
	var d struct {
		Flights []struct {
			ID     uint64 `json:"id"`
			Tokens string `json:"tokens"`
		} `json:"flights"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &d); err != nil {
		t.Fatalf("响应非 JSON: %v", err)
	}
	if len(d.Flights) != 2 {
		t.Fatalf("在途流应有 2 行，实际 %s", rec.Body.String())
	}
	if got := d.Flights[0]; got.ID != 7 || got.Tokens != "107k/4" {
		t.Errorf("stream with usage = %+v, want tokens 107k/4", got)
	}
	if got := d.Flights[1]; got.ID != 8 || got.Tokens != "-" {
		t.Errorf("stream without usage = %+v, want tokens -", got)
	}
}

// TestLogDataFlightTotal verifies a live row's 总时间 is the elapsed time since the downstream request
// arrived (the 总时间 column shows the total for in-flight rows too, nothing else), and that a zero
// Start (test fixture without one) renders "-" instead of a 50-year stopwatch.
func TestLogDataFlightTotal(t *testing.T) {
	resetStats()
	oldM := recorder.Flights.M
	defer func() {
		recorder.Flights.Mu.Lock()
		recorder.Flights.M = oldM
		recorder.Flights.Mu.Unlock()
	}()
	running := &recorder.Flight{ID: 9, Start: time.Now().Add(-1500 * time.Millisecond)}
	blank := &recorder.Flight{ID: 10}
	recorder.Flights.Mu.Lock()
	recorder.Flights.M = map[uint64]*recorder.Flight{9: running, 10: blank}
	recorder.Flights.Mu.Unlock()

	rec := httptest.NewRecorder()
	req := httptest.NewRequest("GET", "/__logs/data", nil)
	req.RemoteAddr = "127.0.0.1:1234" // isLocalRequest gate
	logDataHandler(rec, req)
	var d struct {
		Flights []struct {
			ID    uint64 `json:"id"`
			Total string `json:"total"`
		} `json:"flights"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &d); err != nil {
		t.Fatalf("响应非 JSON: %v", err)
	}
	if len(d.Flights) != 2 {
		t.Fatalf("在途流应有 2 行，实际 %s", rec.Body.String())
	}
	if got := d.Flights[0]; got.ID != 9 || !strings.HasSuffix(got.Total, "s") {
		t.Errorf("running stream total = %+v, want a seconds string", got)
	} else if secs, err := strconv.ParseFloat(strings.TrimSuffix(got.Total, "s"), 64); err != nil || secs < 1.4 || secs > 60 {
		t.Errorf("running stream total = %q, want ≈1.5s", got.Total)
	}
	if got := d.Flights[1]; got.ID != 10 || got.Total != "-" {
		t.Errorf("stream without Start = %+v, want total -", got)
	}
}

// TestLogDataFlightCacheAgeFreeze pins the in-flight row's frozen cache age: once a same-key stream is forwarding
// (stage=3) it shows [m:ss], the previous anchor's age at this stream's start — the same frozen bracket the
// newest finished row shows through /__recentflights; before forwarding starts (stage<3), without a previous
// same-key row, or without a session key the cell stays empty (rendered as "-").
func TestLogDataFlightCacheAgeFreeze(t *testing.T) {
	resetStats()
	oldFinished := recorder.Finished
	defer func() { recorder.Finished = oldFinished }()
	oldM := recorder.Flights.M
	defer func() {
		recorder.Flights.Mu.Lock()
		recorder.Flights.M = oldM
		recorder.Flights.Mu.Unlock()
	}()

	t0 := time.Now()
	recorder.Finished = []recorder.FinishedFlight{{ID: 1, ConvKey: "s1|route:a", Start: t0.Add(-3 * time.Minute)}}

	fwd := &recorder.Flight{ID: 2, ConvID: "s1", ConvAnchor: "route:a", Start: t0.Add(-40 * time.Second), LastFlight: 1}
	fwd.Stage.Store(recorder.StageForward)
	waiting := &recorder.Flight{ID: 3, ConvID: "s2", ConvAnchor: "route:a", Start: t0.Add(-20 * time.Second)}
	waiting.Stage.Store(recorder.StageAttempt)
	noPrev := &recorder.Flight{ID: 4, ConvID: "s3", ConvAnchor: "route:a", Start: t0.Add(-10 * time.Second)}
	noPrev.Stage.Store(recorder.StageForward)
	recorder.Flights.Mu.Lock()
	recorder.Flights.M = map[uint64]*recorder.Flight{2: fwd, 3: waiting, 4: noPrev}
	recorder.Flights.Mu.Unlock()

	rec := httptest.NewRecorder()
	req := httptest.NewRequest("GET", "/__logs/data", nil)
	req.RemoteAddr = "127.0.0.1:1234" // isLocalRequest gate
	logDataHandler(rec, req)
	var d struct {
		Flights []struct {
			ID       uint64 `json:"id"`
			CacheAge string `json:"cacheAge"`
		} `json:"flights"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &d); err != nil {
		t.Fatalf("响应非 JSON: %v", err)
	}
	got := map[uint64]string{}
	for _, f := range d.Flights {
		got[f.ID] = f.CacheAge
	}
	if got[2] != "[2:20]" {
		t.Errorf("在途行开始转发后应显示冻结的旧锚年龄 [2:20]，实际 %q", got[2])
	}
	// The newest finished row freezes to the same value through /__recentflights.
	rf := httptest.NewRecorder()
	rreq := httptest.NewRequest("GET", "/__recentflights", nil)
	rreq.RemoteAddr = "127.0.0.1:1"
	RecentFlightsHandler(rf, rreq)
	var rd struct {
		List []struct {
			ID            uint64 `json:"id"`
			CacheAge      string `json:"cacheAge"`
			CacheAgeFinal bool   `json:"cacheAgeFinal"`
		} `json:"list"`
	}
	if err := json.Unmarshal(rf.Body.Bytes(), &rd); err != nil {
		t.Fatalf("recentflights 非 JSON: %v", err)
	}
	if len(rd.List) != 1 || rd.List[0].CacheAge != got[2] || rd.List[0].CacheAgeFinal {
		t.Errorf("完成行冻结值应与在途行一致且不是灰色永久行：%+v vs %q", rd.List, got[2])
	}
	if got[3] != "" {
		t.Errorf("尚未开始转发的在途行不应显示缓存年龄，实际 %q", got[3])
	}
	if got[4] != "" {
		t.Errorf("无同键上一条完成行的在途行不应显示缓存年龄，实际 %q", got[4])
	}
}

// TestLogDataFlightCacheAgeLineageParent pins the lineage anchor of an in-flight row: its frozen bracket comes from
// its predecessor (LastFlight) on the same session+route key, not from a newer same-key row such as a [Title] side
// call; side-call rows themselves show no cache age.
func TestLogDataFlightCacheAgeLineageParent(t *testing.T) {
	resetStats()
	oldFinished := recorder.Finished
	defer func() { recorder.Finished = oldFinished }()
	oldM := recorder.Flights.M
	defer func() {
		recorder.Flights.Mu.Lock()
		recorder.Flights.M = oldM
		recorder.Flights.Mu.Unlock()
	}()

	t0 := time.Now()
	recorder.Finished = []recorder.FinishedFlight{
		{ID: 1, ConvKey: "s1|route:a", Start: t0.Add(-3 * time.Minute)},
		{ID: 2, ConvKey: "s1|route:a", TitleRefresh: true, Start: t0.Add(-1 * time.Minute)},
	}
	fwd := &recorder.Flight{ID: 3, ConvID: "s1", ConvAnchor: "route:a", Start: t0.Add(-10 * time.Second), LastFlight: 1}
	fwd.Stage.Store(recorder.StageForward)
	titleLive := &recorder.Flight{ID: 4, ConvID: "s1", ConvAnchor: "route:a", Start: t0.Add(-5 * time.Second)}
	titleLive.TitleRefresh.Store(true)
	titleLive.Stage.Store(recorder.StageForward)
	recorder.Flights.Mu.Lock()
	recorder.Flights.M = map[uint64]*recorder.Flight{3: fwd, 4: titleLive}
	recorder.Flights.Mu.Unlock()

	rec := httptest.NewRecorder()
	req := httptest.NewRequest("GET", "/__logs/data", nil)
	req.RemoteAddr = "127.0.0.1:1234"
	logDataHandler(rec, req)
	var d struct {
		Flights []struct {
			ID       uint64 `json:"id"`
			CacheAge string `json:"cacheAge"`
		} `json:"flights"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &d); err != nil {
		t.Fatalf("响应非 JSON: %v", err)
	}
	got := map[uint64]string{}
	for _, f := range d.Flights {
		got[f.ID] = f.CacheAge
	}
	if got[3] != "[2:50]" {
		t.Errorf("在途行应按前置 #1 的开始显示冻结年龄 [2:50]（不被更新的同键 [Title] #2 干扰），实际 %q", got[3])
	}
	if got[4] != "" {
		t.Errorf("[Title] 在途旁路请求不显示缓存年龄，实际 %q", got[4])
	}
}

// TestStreamLineageCacheFields pins the raw per-stream usage fields the stream-number lineage popup sums:
// an in-flight row carries realModel and the live cache split (cacheRead / cacheCreation, uncached input =
// total input − cache read − cache write, output) from the last-seen usage event, and a finished row carries
// realModel and outTokens alongside cacheRead / cacheCreation / inTokens.
func TestStreamLineageCacheFields(t *testing.T) {
	resetStats()
	oldFinished := recorder.Finished
	defer func() { recorder.Finished = oldFinished }()
	oldM := recorder.Flights.M
	defer func() {
		recorder.Flights.Mu.Lock()
		recorder.Flights.M = oldM
		recorder.Flights.Mu.Unlock()
	}()

	live := &recorder.Flight{ID: 7, OrigModel: "claude-x", TargetModel: "deepseek-flash"}
	live.NoteLiveUsage(10, 90, 5, 7, true) // input 10 + cacheRead 90 + cacheWrite 5 = total input 105; output 7
	recorder.Flights.Mu.Lock()
	recorder.Flights.M = map[uint64]*recorder.Flight{7: live}
	recorder.Flights.Mu.Unlock()

	rec := httptest.NewRecorder()
	req := httptest.NewRequest("GET", "/__logs/data", nil)
	req.RemoteAddr = "127.0.0.1:1234"
	logDataHandler(rec, req)
	var d struct {
		Flights []struct {
			ID            uint64 `json:"id"`
			RealModel     string `json:"realModel"`
			CacheRead     int64  `json:"cacheRead"`
			CacheCreation int64  `json:"cacheCreation"`
			InTokens      int64  `json:"inTokens"`
			OutTokens     int64  `json:"outTokens"`
		} `json:"flights"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &d); err != nil {
		t.Fatalf("logData 非 JSON: %v", err)
	}
	if len(d.Flights) != 1 {
		t.Fatalf("在途流应有 1 行，实际 %s", rec.Body.String())
	}
	lf := d.Flights[0]
	if lf.RealModel != "deepseek-flash" || lf.CacheRead != 90 || lf.CacheCreation != 5 || lf.InTokens != 10 || lf.OutTokens != 7 {
		t.Errorf("在途行分项用量不对: %+v", lf)
	}

	recorder.Finished = []recorder.FinishedFlight{{
		ID: 1, ConvKey: "s1|route:a", Start: time.Now(),
		RealModel: "deepseek-flash", CacheRead: 900, CacheCreation: 100, InTokens: 20, OutTokens: 30,
	}}
	rf := httptest.NewRecorder()
	rreq := httptest.NewRequest("GET", "/__recentflights", nil)
	rreq.RemoteAddr = "127.0.0.1:1"
	RecentFlightsHandler(rf, rreq)
	var rd struct {
		List []struct {
			ID            uint64 `json:"id"`
			RealModel     string `json:"realModel"`
			CacheRead     int64  `json:"cacheRead"`
			CacheCreation int64  `json:"cacheCreation"`
			InTokens      int64  `json:"inTokens"`
			OutTokens     int64  `json:"outTokens"`
		} `json:"list"`
	}
	if err := json.Unmarshal(rf.Body.Bytes(), &rd); err != nil {
		t.Fatalf("recentflights 非 JSON: %v", err)
	}
	if len(rd.List) != 1 {
		t.Fatalf("完成流应有 1 行，实际 %s", rf.Body.String())
	}
	ff := rd.List[0]
	if ff.RealModel != "deepseek-flash" || ff.CacheRead != 900 || ff.CacheCreation != 100 || ff.InTokens != 20 || ff.OutTokens != 30 {
		t.Errorf("完成行分项用量不对: %+v", ff)
	}
}

// TestLineageHandlerSumsWholeSeries verifies GET /__lineage aggregates a chain far beyond the finished-list cap:
// the lineage archive supplies usage of rows already trimmed out of Finished, an in-flight member contributes its
// live usage (uncached input = total input − cache read − cache write), models are summed, and a chain reaching
// past the archive reports partial with the missing parent id.
func TestLineageHandlerSumsWholeSeries(t *testing.T) {
	resetStats()
	oldFinished, oldArchive := recorder.Finished, recorder.LineageArchive
	defer func() {
		recorder.FinishedMu.Lock()
		recorder.Finished = oldFinished
		recorder.LineageArchive = oldArchive
		recorder.FinishedMu.Unlock()
	}()
	oldM := recorder.Flights.M
	defer func() {
		recorder.Flights.Mu.Lock()
		recorder.Flights.M = oldM
		recorder.Flights.Mu.Unlock()
	}()

	recorder.FinishedMu.Lock()
	recorder.Finished = nil // every finished row has been trimmed out of the kept list
	recorder.LineageArchive = nil
	for i := uint64(1); i <= 30; i++ {
		recorder.LineageArchive = append(recorder.LineageArchive, recorder.ArchivedLineage{
			ID: i, LastFlight: i - 1, RealModel: "deepseek-flash",
			CacheRead: int64(i), CacheCreation: 1, InTokens: 2, OutTokens: 3,
		})
	}
	recorder.FinishedMu.Unlock()
	live := &recorder.Flight{ID: 31, OrigModel: "grok-4.6", TargetModel: "deepseek-flash", LastFlight: 30}
	live.NoteLiveUsage(5, 100, 10, 7, true) // total input 115 = uncached 5 + cache read 100 + cache write 10
	recorder.Flights.Mu.Lock()
	recorder.Flights.M = map[uint64]*recorder.Flight{31: live}
	recorder.Flights.Mu.Unlock()

	type modelTotal struct {
		Model         string `json:"model"`
		CacheRead     int64  `json:"cacheRead"`
		CacheCreation int64  `json:"cacheCreation"`
		Input         int64  `json:"input"`
		Output        int64  `json:"output"`
	}
	type lineageResp struct {
		ID      uint64       `json:"id"`
		IDs     []uint64     `json:"ids"`
		Count   int          `json:"count"`
		Partial bool         `json:"partial"`
		Missing uint64       `json:"missing"`
		Models  []modelTotal `json:"models"`
	}
	call := func(id string) (int, lineageResp) {
		req := httptest.NewRequest("GET", "/__lineage?id="+id, nil)
		req.RemoteAddr = "127.0.0.1:1234" // isLocalRequest gate
		rec := httptest.NewRecorder()
		LineageHandler(rec, req)
		var d lineageResp
		if rec.Code == http.StatusOK {
			if err := json.Unmarshal(rec.Body.Bytes(), &d); err != nil {
				t.Fatalf("lineage 非 JSON: %v", err)
			}
		}
		return rec.Code, d
	}

	if code, d := call("31"); code != http.StatusOK {
		t.Fatalf("status = %d", code)
	} else {
		if d.ID != 31 || d.Count != 31 || len(d.IDs) != 31 || d.IDs[0] != 1 || d.IDs[30] != 31 {
			t.Errorf("整条链应含 #1..#31（归档 30 条 + 在途 1 条）：ids=%v count=%d", d.IDs, d.Count)
		}
		if d.Partial || d.Missing != 0 {
			t.Errorf("完整链不应标 partial/missing：partial=%v missing=%d", d.Partial, d.Missing)
		}
		want := modelTotal{Model: "deepseek-flash", CacheRead: 565, CacheCreation: 40, Input: 65, Output: 97}
		if len(d.Models) != 1 || d.Models[0] != want {
			t.Errorf("按模型汇总不对: got %+v want %+v", d.Models, want)
		}
	}

	// Root row: its own series only, no partial flag.
	if code, d := call("1"); code != http.StatusOK || d.Count != 1 || d.Partial || d.IDs[0] != 1 {
		t.Errorf("根行 #1 系列应为 [1] 且完整，实际 code=%d %+v", code, d)
	}

	// A chain link missing from both the ring and the archive: ids up to the gap, partial names the gap.
	recorder.FinishedMu.Lock()
	recorder.LineageArchive = append(recorder.LineageArchive, recorder.ArchivedLineage{ID: 500, LastFlight: 499, RealModel: "m"})
	recorder.FinishedMu.Unlock()
	if code, d := call("500"); code != http.StatusOK || !d.Partial || d.Missing != 499 || d.Count != 1 || d.IDs[0] != 500 {
		t.Errorf("断链应标 partial 并给出缺失前置 #499，实际 code=%d %+v", code, d)
	}

	// Unknown id: empty chain, partial with the requested id as missing.
	if code, d := call("9999"); code != http.StatusOK || !d.Partial || d.Missing != 9999 || len(d.IDs) != 0 || len(d.Models) != 0 {
		t.Errorf("未知流应返回空链并标 missing=9999，实际 code=%d %+v", code, d)
	}
	if code, _ := call("abc"); code != http.StatusBadRequest {
		t.Errorf("非法 id 应 400，实际 %d", code)
	}
}

// TestLogDataConfigError pins the banner contract: when the config file is not in effect, /__logs/data carries the
// reason so the Status tab can show it and link to the Config tab; a healthy file leaves the field out entirely.
func TestLogDataConfigError(t *testing.T) {
	prev := config.ConfigLoadError()
	defer config.SetConfigLoadError(prev)

	config.SetConfigLoadError(`work.json: lazyApply: json: unknown field "x"`)

	rec := httptest.NewRecorder()
	req := httptest.NewRequest("GET", "/__logs/data", nil)
	req.RemoteAddr = "127.0.0.1:1234" // isLocalRequest gate
	logDataHandler(rec, req)
	var d struct {
		ConfigError string `json:"configError"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &d); err != nil {
		t.Fatalf("logData JSON: %v", err)
	}
	if d.ConfigError == "" {
		t.Error("configError must name the problem so the banner can explain it")
	}

	config.SetConfigLoadError("")
	rec = httptest.NewRecorder()
	req = httptest.NewRequest("GET", "/__logs/data", nil)
	req.RemoteAddr = "127.0.0.1:1234"
	logDataHandler(rec, req)
	if strings.Contains(rec.Body.String(), "configError") {
		t.Errorf("a healthy config must not emit the field: %s", rec.Body.String())
	}
}

// resetStats clears the global recorder state so tests don't affect each other.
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
	recorder.Stats.ClassifierRewritesCC.Store(0)
	recorder.Stats.ClassifierRewritesCodex.Store(0)
	recorder.Stats.ResetSampleCap(0)
	recorder.Stats.Mu.Unlock()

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

// TestHijackDismissHandlerRefusesWithoutRisk: the dismiss endpoint only applies while the
// watchdog has a system-proxy note on screen; with no risk armed it answers 409 and changes
// nothing. Wrong method / non-local callers are rejected first.
func TestHijackDismissHandlerRefusesWithoutRisk(t *testing.T) {
	call := func(method, addr string) int {
		req := httptest.NewRequest(method, "/__hijackdismiss", nil)
		req.RemoteAddr = addr
		rec := httptest.NewRecorder()
		hijackDismissHandler(rec, req)
		return rec.Code
	}
	if code := call("POST", "10.0.0.9:1"); code != 403 {
		t.Errorf("non-local POST=%d want 403", code)
	}
	if code := call("GET", "127.0.0.1:1"); code != 405 {
		t.Errorf("local GET=%d want 405", code)
	}
	if code := call("POST", "127.0.0.1:1"); code != 409 {
		t.Errorf("local POST without risk=%d want 409", code)
	}
}
