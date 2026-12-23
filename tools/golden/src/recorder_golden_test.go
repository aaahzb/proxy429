package recorder

import (
	"encoding/base64"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func rWrite(t *testing.T, name string, rows []map[string]any) {
	t.Helper()
	outDir := os.Getenv("PORT_GOLDEN_OUT")
	f, err := os.Create(filepath.Join(outDir, name+".jsonl"))
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	enc := json.NewEncoder(f)
	for _, r := range rows {
		if err := enc.Encode(r); err != nil {
			t.Fatal(err)
		}
	}
}

func rTry(f func() any) (res any) {
	defer func() {
		if r := recover(); r != nil {
			res = map[string]any{"__panic__": true}
		}
	}()
	return f()
}

func rB64b(b []byte) string { return base64.StdEncoding.EncodeToString(b) }
func rStrList(s []string) []string {
	if s == nil {
		return []string{}
	}
	return s
}

func TestPortGoldenRecorder(t *testing.T) {
	if os.Getenv("PORT_GOLDEN_OUT") == "" {
		t.Skip("PORT_GOLDEN_OUT not set")
	}
	corpusRaw, err := os.ReadFile(os.Getenv("PORT_GOLDEN_CORPUS"))
	if err != nil {
		t.Fatal(err)
	}
	var corpus struct {
		JSONDocs    []string `json:"json_docs"`
		SSESamples  []string `json:"sse_samples"`
		TextSamples []string `json:"text_samples"`
	}
	if err := json.Unmarshal(corpusRaw, &corpus); err != nil {
		t.Fatal(err)
	}

	// Build a rich sequence of SSE lines: corpus SSE samples split into lines, plus multi-line data blocks.
	var seq []string
	for _, s := range corpus.SSESamples {
		for _, ln := range strings.Split(strings.ReplaceAll(s, "\r\n", "\n"), "\n") {
			if strings.TrimSpace(ln) != "" {
				seq = append(seq, ln)
			}
		}
	}

	// 1. Cumulative ParseSSEStats and ParseResponsesStreamStats over the sequence (and shuffled slices)
	type statSnap struct {
		Line            string `json:"line"`
		LastOut         int64  `json:"last_out"`
		LastIn          int64  `json:"last_in"`
		LastCR          int64  `json:"last_cr"`
		LastCC          int64  `json:"last_cc"`
		SawDelta        bool   `json:"saw_delta"`
	}
	var anthSeq, respSeq []statSnap
	{
		var lo, li, lcr, lcc int64
		var sd bool
		for _, ln := range seq {
			ParseSSEStats([]byte(ln), &lo, &li, &lcr, &lcc, &sd)
			anthSeq = append(anthSeq, statSnap{Line: ln, LastOut: lo, LastIn: li, LastCR: lcr, LastCC: lcc, SawDelta: sd})
		}
	}
	{
		var lo, li, lcr, lcc int64
		var sd bool
		for _, ln := range seq {
			ParseResponsesStreamStats([]byte(ln), &lo, &li, &lcr, &lcc, &sd)
			respSeq = append(respSeq, statSnap{Line: ln, LastOut: lo, LastIn: li, LastCR: lcr, LastCC: lcc, SawDelta: sd})
		}
	}
	rWrite(t, "recorder__sse_stats_sequence", []map[string]any{
		{"kind": "anthropic", "seq": anthSeq},
		{"kind": "responses", "seq": respSeq},
	})

	// 2. Per-line tool parsers
	var toolRows []map[string]any
	for _, ln := range seq {
		ln := ln
		res := rTry(func() any {
			ts, ok1 := ParseToolCallStart([]byte(ln))
			idx2, part, ok2 := ParseToolArgsDelta([]byte(ln))
			idx3, ok3 := ParseToolBlockStop([]byte(ln))
			rid1, rname1, ok4 := ParseResponsesToolStart([]byte(ln))
			rid3, rempty, ok6 := ParseResponsesToolDone([]byte(ln))
			return map[string]any{
				"start": map[string]any{"index": ts.Index, "name": ts.Name, "input_b64": rB64b(ts.Input), "ok": ok1},
				"name":  ParseToolCallName([]byte(ln)),
				"args_delta": map[string]any{"index": idx2, "partial": part, "ok": ok2},
				"block_stop": map[string]any{"index": idx3, "ok": ok3},
				"r_start": map[string]any{"item_id": rid1, "name": rname1, "ok": ok4},
				"r_name": ParseResponsesToolName([]byte(ln)),
				"r_done": map[string]any{"item_id": rid3, "args_empty": rempty, "ok": ok6},
			}
		})
		toolRows = append(toolRows, map[string]any{"line_b64": rB64b([]byte(ln)), "want": res})
	}
	rWrite(t, "recorder__tool_line_parsers", toolRows)

	// 3. Formatters and compact/cache-rate helpers
	nums := []int64{-100, -1, 0, 1, 9, 10, 99, 100, 999, 1000, 1024, 1500, 9999, 10000, 12345, 999999, 1000000, 1234567, 1000000000}
	var fmtRows []map[string]any
	for _, n := range nums {
		n := n
		fmtRows = append(fmtRows, map[string]any{
			"kind": "num", "n": n,
			"human_num": HumanNum(n), "human_bytes": HumanBytes(n), "fmt_ms": FmtMs(n), "fmt_fb": FmtFirstByte(n),
		})
	}
	for _, fb := range []float64{0, 0.1, 0.5, 1.0, 9.94, 9.95, 10.0, 12.34, 99.9, 100.0, 123.45} {
		fmtRows = append(fmtRows, map[string]any{"kind": "tps", "tps": fb, "v": FmtTps(fb)})
	}
	for _, in := range []int64{0, 100, 1000, 10000} {
		for _, cr := range []int64{0, 50, 500, 5000} {
			for _, cc := range []int64{0, 50, 500} {
				for _, out := range []int64{0, 20, 200} {
					in, cr, cc, out := in, cr, cc, out
					pct, detail := CompactResult(in, cr, cc, out)
					fmtRows = append(fmtRows, map[string]any{
						"kind": "compact", "in": in, "cr": cr, "cc": cc, "out": out,
						"pct": pct, "detail": detail, "hit_rate": CacheHitRate(cr, in, cc),
					})
				}
			}
		}
	}
	for _, in := range []int64{0, 123} {
		for _, out := range []int64{0, 45} {
			for _, is := range []bool{false, true} {
				for _, os_ := range []bool{false, true} {
					fmtRows = append(fmtRows, map[string]any{
						"kind": "fmt_tokens", "in": in, "out": out, "in_seen": is, "out_seen": os_,
						"v": FmtTokens(in, is, out, os_),
					})
				}
			}
		}
	}
	tokens := append([]string{`{"usage":{"input_tokens":12,"output_tokens":34,"cache_read_input_tokens":56,"cache_creation_input_tokens":78}}`, `{"usage":{"input_tokens":5,"output_tokens":6}}`, `{}`}, corpus.JSONDocs[:200]...)
	for _, tdoc := range tokens {
		tdoc := tdoc
		res := rTry(func() any {
			i, cr, cc, o, ok := ParseNonStreamUsage([]byte(tdoc))
			return map[string]any{"in": i, "cr": cr, "cc": cc, "out": o, "ok": ok}
		})
		fmtRows = append(fmtRows, map[string]any{"kind": "nonstream_usage", "in_b64": rB64b([]byte(tdoc)), "want": res})
	}
	for _, s := range []string{"", " ", "{}", "{ }", "null", "[]", `{"a":1}`, `{"a":""}`, "\n{}\t"} {
		fmtRows = append(fmtRows, map[string]any{"kind": "empty_args", "s": s, "v": IsEmptyArgsJSON(s)})
	}
	// OpenToolCall sequences
	seqs := [][]string{
		{},
		{""},
		{"{}"},
		{"{\"a\":"},
		{"{\"a\":", "1}"},
		{"{\"a\":" + strings.Repeat(" ", 80)},
	}
	for _, ss := range seqs {
		t := &OpenToolCall{Name: "fn"}
		for _, p := range ss {
			t.NotePartial(p)
		}
		fmtRows = append(fmtRows, map[string]any{"kind": "open_tool", "parts": ss, "args_empty": t.ArgsEmpty(), "has_args": t.HasArgs})
	}
	rWrite(t, "recorder__formatters", fmtRows)

	// 4. Cache observation classification
	durs := []time.Duration{0, time.Second, 30 * time.Second, 4 * time.Minute, 5 * time.Minute, 5*time.Minute + time.Second, 10 * time.Minute, 30 * time.Minute, time.Hour}
	ivs := []int64{0, 10, 100, 500, 1000}
	var coRows []map[string]any
	for _, p := range ivs {
		for _, c := range ivs {
			for _, ci := range []int64{0, 100, 1000} {
				for _, cc := range []int64{0, 100} {
					for _, d := range durs {
						p, c, ci, cc, d := p, c, ci, cc, d
						k, dur := ClassifyCacheObservation(p, c, ci, cc, d)
						coRows = append(coRows, map[string]any{
							"prev_cr": p, "cur_cr": c, "cur_in": ci, "cur_cc": cc, "interval_ns": int64(d),
							"kind": int(k), "out_dur_ns": int64(dur), "fmt_age": FmtCacheAge(dur),
						})
					}
				}
			}
		}
	}
	rWrite(t, "recorder__cache_obs", coRows)

	// 5. Lineage pure functions
	lineageBodies := append([]string{}, corpus.JSONDocs...)
	lineageBodies = append(lineageBodies,
		`{"system":[{"type":"text","text":"sys","cache_control":{"type":"ephemeral"}}],"messages":[{"role":"user","content":[{"type":"text","text":"git status output\nOn branch main","cache_control":{"type":"ephemeral"}}]}]}`,
		`{"messages":[{"role":"user","content":"Today's date: 2026-12-22\nHello"}]}`,
		`{"messages":[{"role":"user","content":"<system-reminder>git_status\nOn branch dev\nnothing to commit</system-reminder>"}]}`,
	)
	var linRows []map[string]any
	for _, b := range lineageBodies {
		b := b
		res := rTry(func() any {
			bb := []byte(b)
			elems, hashes := hashLineage(bb)
			b64elems := make([]string, 0, len(elems))
			for _, e := range elems {
				b64elems = append(b64elems, rB64b(e))
			}
			return map[string]any{
				"strip_cc_b64":    rB64b(stripCacheControl(bb)),
				"strip_vol_b64":   rB64b(stripVolatileEnvBlocks(bb)),
				"strip_git_b64":   rB64b(stripGitStatusBody(bb)),
				"strip_date_b64":  rB64b(stripDateStampValue(bb)),
				"hash_elems_b64":  b64elems,
				"hashes":          hashes,
			}
		})
		linRows = append(linRows, map[string]any{"in_b64": rB64b([]byte(b)), "want": res})
	}
	for i := 0; i < len(corpus.JSONDocs) && i < 100; i++ {
		var m map[string]any
		if err := json.Unmarshal([]byte(corpus.JSONDocs[i]), &m); err != nil {
			continue
		}
		if c, ok := m["content"]; ok {
			cb, _ := json.Marshal(c)
			cbs := cb
			res := rTry(func() any {
				return map[string]any{
					"reply_sigs": rStrList(extractReplySignatures(cbs)),
				}
			})
			linRows = append(linRows, map[string]any{"content_json": json.RawMessage(cbs), "sig_want": res})
		}
	}
	pairsC := [][2]string{{"abc", "abd"}, {"", "abc"}, {"same", "same"}, {"中文测试", "中文测试2"}, {"abc", "abc\ndef"}}
	for _, pr := range pairsC {
		a, bb := pr[0], pr[1]
		linRows = append(linRows, map[string]any{"common_a": a, "common_b": bb, "prefix_len": commonPrefixLen([]byte(a), []byte(bb))})
	}
	rWrite(t, "recorder__lineage_pure", linRows)
}
