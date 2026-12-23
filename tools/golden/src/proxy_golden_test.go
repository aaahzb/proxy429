package proxy

import (
	"bufio"
	"encoding/base64"
	"encoding/json"
	"math"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"

	"proxy429/internal/config"
	"proxy429/internal/jsonutil"
	"proxy429/internal/platform"
)

func pWrite(t *testing.T, name string, rows []map[string]any) {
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

func pTry(f func() any) (res any) {
	defer func() {
		if r := recover(); r != nil {
			res = map[string]any{"__panic__": true}
		}
	}()
	return f()
}

func pB64b(b []byte) string { return base64.StdEncoding.EncodeToString(b) }

func TestPortGoldenProxy(t *testing.T) {
	if os.Getenv("PORT_GOLDEN_OUT") == "" {
		t.Skip("PORT_GOLDEN_OUT not set")
	}
	corpusRaw, err := os.ReadFile(os.Getenv("PORT_GOLDEN_CORPUS"))
	if err != nil {
		t.Fatal(err)
	}
	var corpus struct {
		JSONDocs    []string `json:"json_docs"`
		TextSamples []string `json:"text_samples"`
	}
	if err := json.Unmarshal(corpusRaw, &corpus); err != nil {
		t.Fatal(err)
	}

	oldCfg := config.Current()
	defer config.Store(oldCfg)
	platform.ApplyUILang("en")
	defer platform.ApplyUILang("")

	// 1. Retry codes & backoff
	cfgs := []config.Config{
		{RetryStatusCodes: []int{429, 500, 502, 503, 504}, BaseDelaySec: 1, MaxDelaySec: 60, RespectRetryAfter: true},
		{RetryStatusCodes: []int{400, 429}, BaseDelaySec: 0.5, MaxDelaySec: 5, RespectRetryAfter: false},
		{RetryStatusCodes: nil, BaseDelaySec: 0, MaxDelaySec: 0, RespectRetryAfter: true},
	}
	var retryRows []map[string]any
	raHeaders := []string{"", "0", "2", "15", "-1", "abc", " 5 ", "1.5"}
	for ci, c := range cfgs {
		cc := c
		config.Store(&cc)
		for code := 100; code <= 599; code++ {
			code := code
			sr := shouldRetry(code)
			d4 := deterministic4xx(code)
			var backoffs []map[string]any
			for _, ra := range raHeaders {
				var hdr http.Header
				if ra != "" {
					hdr = http.Header{}
					hdr.Set("Retry-After", ra)
				}
			resp := &http.Response{StatusCode: code, Header: hdr}
			for _, att := range []int{0, 1, 3, 10} {
				d := computeBackoff(resp, att)
				// Exact only when Retry-After integer branch matched; otherwise record deterministic bounds.
				backoffSec := cc.BaseDelaySec * math.Pow(2, float64(att))
				if backoffSec > cc.MaxDelaySec {
					backoffSec = cc.MaxDelaySec
				}
				minNS := int64(backoffSec * float64(time.Second))
				maxNS := int64(backoffSec * 1.3 * float64(time.Second))
				isRA := false
				if cc.RespectRetryAfter && hdr != nil {
					if _, err := strconv.Atoi(ra); err == nil {
						isRA = true
					}
				}
				var nsVal any
				if isRA {
					nsVal = int64(d)
				}
				backoffs = append(backoffs, map[string]any{"ra": ra, "attempt": att, "is_ra": isRA, "ns": nsVal, "min_ns": minNS, "max_ns": maxNS})
			}
			}
			retryRows = append(retryRows, map[string]any{
				"cfg": ci, "code": code, "should_retry": sr, "det4xx": d4, "backoff": backoffs,
			})
		}
	}
	pWrite(t, "proxy__retry_backoff", retryRows)

	// 2. peekHead and copyHeaders
	heads := []string{
		"event: message_start\ndata: {}\n\ndata: next",
		"event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\"}}\n\nrest",
		"line1\nline2\nline3",
		"",
		"a",
		"\n\n\n",
		strings.Repeat("x", 5000) + "\n\n",
	}
	var phRows []map[string]any
	for _, h := range heads {
		for _, mb := range []int{1, 16, 64, 4096} {
			h, mb := h, mb
			res := pTry(func() any {
				br := bufio.NewReader(strings.NewReader(h))
				out := peekHead(br, mb)
				rest, _ := ioReadAll(br)
				return map[string]any{"peek_b64": pB64b(out), "rest_b64": pB64b(rest)}
			})
			phRows = append(phRows, map[string]any{"in_b64": pB64b([]byte(h)), "max_bytes": mb, "want": res})
		}
	}
	hdr := http.Header{}
	hdr.Set("Content-Type", "text/event-stream")
	hdr.Set("Connection", "keep-alive")
	hdr.Set("Keep-Alive", "timeout=5")
	hdr.Set("Transfer-Encoding", "chunked")
	hdr.Set("Upgrade", "websocket")
	hdr.Set("Content-Length", "123")
	hdr.Add("X-Multi", "one")
	hdr.Add("X-Multi", "two")
	hdr.Set("Authorization", "Bearer tok")
	dst := http.Header{}
	copyHeaders(dst, hdr)
	phRows = append(phRows, map[string]any{"copy_headers": dst})
	pWrite(t, "proxy__peek_and_headers", phRows)

	// 3. Body analysis functions on all object docs + trigger bodies
	triggerBodies := []string{
		`{"model":"claude-opus-4-5","system":"` + classifierSystemPrefix + ` extra details","messages":[{"role":"user","content":"hi"}],"thinking":{"type":"enabled","budget_tokens":2000},"max_tokens":4000}`,
		`{"model":"gpt-5","system":[{"type":"text","text":"` + codexGuardianSystemPrefix + ` check"}],"messages":[{"role":"user","content":"hi"}]}`,
		`{"model":"gpt-5","system":[{"type":"text","text":"` + codexAsyncReviewSystemPrefix + `"}],"thinking":{"type":"adaptive"}}`,
		`{"model":"grok-4","system":"` + grokAutoModeSystemPrefix + `","thinking":{"type":"enabled"}}`,
		`{"model":"m","speed":"fast","stream":false}`,
		`{"model":"m","speed":"fast","thinking":{"type":"adaptive"},"output_config":{"effort":"high"}}`,
	}
	for _, b := range triggerBodies {
		corpus.JSONDocs = append(corpus.JSONDocs, b)
	}

	var bodyRows []map[string]any
	for i, doc := range corpus.JSONDocs {
		if !strings.HasPrefix(strings.TrimSpace(doc), "{") {
			continue
		}
		i, doc := i, doc
		res := pTry(func() any {
			b := []byte(doc)
			spans, _ := jsonutil.LocateTopFields(b)
			r := httptestNewRequest("POST", "/v1/messages", strings.NewReader(doc))
			gb, gbOk := getBoolField(b, "stream")
			dt, dtOk := disableThinkingInBody(b)
			feOut, feLvl, feChg := forceAdaptiveEffort(b, "high")
			mOut, mR := maybeRewriteClassifier(b)
			lrmV, lrmS, lrmE, lrmOk := locateResponseModel(b)
			injOut, injOk := injectAfterMarker(b, "INSTRUCTION")
			lvls := map[string]any{}
			for _, lv := range []string{"", "off", "low", "mid", "high", "max"} {
				lv := lv
				o, l, ok := rewriteSearchThinking(b, lv)
				lvls[lv] = map[string]any{"out_b64": pB64b(o), "level": l, "ok": ok}
			}
			locM := map[string]any{}
			for _, lv := range []string{"", "low", "mid", "high", "max", "weird"} {
				locM[lv] = summaryLevelConfig(lv, "Q")
			}
			tags := map[string]string{}
			for k := 0; k <= 6; k++ {
				tags[itoa(k)] = classifierTag(config.ClassifierSource(k))
			}
			return map[string]any{
				"get_model": getStringField(b, "model"),
				"get_stream": map[string]any{"val": gb, "ok": gbOk},
				"force_stream_b64": pB64b(forceStreamTrue(b)),
				"remove_speed_b64": pB64b(removeSpeedField(b)),
				"disable_thinking": map[string]any{"out_b64": pB64b(dt), "ok": dtOk},
				"detect_classifier": int(detectClassifier(b)),
				"cls_tags": tags,
				"cls_shape": classifierThinkingShape(b, spans),
				"apply_cls_edits_b64": pB64b(applyClassifierEdits(b, spans)),
				"extract_model": extractModel(b),
				"extract_conv_id": extractConvID(b),
				"extract_think_mode": extractThinkMode(b),
				"replace_model_b64": pB64b(replaceModelValue(b, "replaced-model")),
				"has_image": hasImage(b),
				"has_web_search": hasWebSearch(b),
				"is_fast_request": isFastRequest(b, r),
				"is_standalone_search": isStandaloneSearchRequest(b),
				"has_search_marker": hasSearchSubagentMarker(b),
				"is_compaction": isCompactionRequest(b),
				"is_title_refresh": isTitleRefreshRequest(b),
				"is_legacy_title": isLegacyTitleRefreshRequest(b),
				"first_sys_text": firstSystemItemText(b),
				"last_user_text": lastUserMessageText(b),
				"search_query": searchMarkerQuery(b),
				"inject_after_marker": map[string]any{"out_b64": pB64b(injOut), "ok": injOk},
				"rewrite_search_thinking": lvls,
				"summary_level_config": locM,
				"locate_resp_model": map[string]any{"value": lrmV, "start": lrmS, "end": lrmE, "ok": lrmOk},
				"rewrite_resp_model": (func() any {
					o, m, ok := rewriteResponseModel(b, "orig-model")
					return map[string]any{"out_b64": pB64b(o), "model": m, "ok": ok}
				})(),
				"only_empty_search": onlyEmptySearchResults(b),
				"force_adaptive_high": map[string]any{"out_b64": pB64b(feOut), "level": feLvl, "changed": feChg},
				"maybe_rewrite_cls": map[string]any{"out_b64": pB64b(mOut), "rewritten": mR},
			}
		})
		bodyRows = append(bodyRows, map[string]any{"idx": i, "in_b64": pB64b([]byte(doc)), "want": res})
	}
	pWrite(t, "proxy__body_analysis", bodyRows)

	// 4. maybeRewriteClassifier under classifier_route policies
	policies := []string{
		`{"upstream":"https://u"}`,
		`{"classifier_route":{"url":"https://c","classifier_thinking":"off"}}`,
		`{"classifier_route":{"url":"https://c","classifier_thinking":"low"}}`,
		`{"classifier_route":{"url":"https://c","classifier_thinking":"inherit"}}`,
		`{"classifier_route":{"url":"https://c","classifier_thinking":"off","classifier_thinking_cc":"inherit","classifier_thinking_codex":"low","classifier_thinking_grok":"off"}}`,
	}
	var polRows []map[string]any
	for _, praw := range policies {
		c, _, err := config.ParseConfig([]byte(praw))
		if err != nil {
			continue
		}
		config.Store(c)
		for _, doc := range triggerBodies[:4] {
			for _, tf := range []string{`"thinking":{"type":"adaptive"}`, `"thinking":{"type":"enabled","budget_tokens":1024}`, `"thinking":{"type":"disabled"}`, `""`} {
				bodyStr := strings.Replace(doc, `"thinking":{"type":"enabled","budget_tokens":2000}`, tf, 1)
				if tf == `""` {
					bodyStr = strings.Replace(doc, `,"thinking":{"type":"enabled","budget_tokens":2000}`, "", 1)
				}
				bodyStr = strings.Replace(bodyStr, `"thinking":{"type":"adaptive"}`, tf, 1)
				bodyStr = strings.Replace(bodyStr, `"thinking":{"type":"enabled"}}`, strings.TrimPrefix(tf, `"thinking":`)+`}`, 1)
				praw, bodyStr := praw, bodyStr
				res := pTry(func() any {
					o, r := maybeRewriteClassifier([]byte(bodyStr))
					return map[string]any{"out_b64": pB64b(o), "rewritten": r, "tag": classifierTag(detectClassifier([]byte(bodyStr)))}
				})
				polRows = append(polRows, map[string]any{"policy": praw, "in_b64": pB64b([]byte(bodyStr)), "want": res})
			}
		}
	}
	config.Store(oldCfg)
	pWrite(t, "proxy__classifier_policies", polRows)

	// 5. Misc URL / string / wire / UI helpers
	urls := []string{
		"https://api.openai.com", "https://api.openai.com/", "https://api.openai.com/v1", "https://api.openai.com/v1/",
		"https://api.openai.com/v1/responses", "https://api.openai.com/v1/responses/", "http://127.0.0.1:8080", "http://127.0.0.1:8080/openai",
		"", "/", "/v1",
	}
	var miscRows []map[string]any
	for _, u := range urls {
		u := u
		miscRows = append(miscRows, map[string]any{"kind": "responses_api_path", "in": u, "out": responsesAPIPath(u)})
	}
	for _, e := range []string{"", "mid", "medium", "low", "high", "max"} {
		e := e
		miscRows = append(miscRows, map[string]any{"kind": "wire_effort", "in": e, "out": wireEffort(e)})
	}
	for _, s := range []string{"", "a\nb", "abc", strings.Repeat("x", 200), "第一行\n第二行"} {
		for _, n := range []int{0, 1, 5, 20} {
			s, n := s, n
			miscRows = append(miscRows, map[string]any{"kind": "truncate", "in": s, "n": n, "out": truncate(s, n)})
		}
		miscRows = append(miscRows, map[string]any{"kind": "first_line", "in": s, "out": firstLine([]byte(s)), "head_err": headHasError([]byte(s))})
	}
	for _, h := range []string{"DeepSeek-Harness/1.0", "deepseek-harness/2.3 (+cli)", "curl/8.0", "claude-cli/1.0"} {
		miscRows = append(miscRows, map[string]any{"kind": "ds_ua", "in": h, "out": isDeepSeekHarnessUA(h)})
	}
	for _, st := range []int{0, 1, 2, 3, 4} {
		// Test pure icon generators
		iconRes := pTry(func() any {
			ic := makeStatusIcon(st)
			return map[string]any{"ico_len": len(ic), "ico_hdr_hex": hexPrefix(ic, 22)}
		})
		miscRows = append(miscRows, map[string]any{"kind": "icon", "state": st, "want": iconRes})
	}
	for _, px := range []struct{ s int; r, g, b byte }{{16, 255, 0, 0}, {32, 0, 200, 0}, {1, 1, 2, 3}} {
		px := px
		miscRows = append(miscRows, map[string]any{
			"kind": "pixels", "s": px.s, "r": px.r, "g": px.g, "b": px.b,
			"pix_b64": pB64b(statusCirclePixels(px.s, px.r, px.g, px.b)),
		})
	}
	tText := map[string]string{}
	for _, lang := range []string{"zh", "en"} {
		platform.ApplyUILang(lang)
		for _, pair := range [][2]string{{"配置", "Config"}, {"", ""}} {
			k := lang + ":" + pair[0]
			tText[k] = trayText(pair[0], pair[1])
		}
	}
	miscRows = append(miscRows, map[string]any{"kind": "tray_text", "vals": tText})
	for _, tip := range [][3]any{{0, 0, "ok"}, {3, 1, "ok"}, {1, 2, "warn"}, {0, 0, "err"}} {
		_ = tip
	}
	for _, args := range [][3]interface{}{{0, 0, "ok"}, {3, 1, "ok"}, {2, 0, "warn"}, {0, 0, "degraded"}} {
		active := args[0].(int)
		waiting := args[1].(int)
		cs := args[2].(string)
		miscRows = append(miscRows, map[string]any{
			"kind": "tray_tip", "active": active, "waiting": waiting, "cs": cs,
			"zh": func() string { platform.ApplyUILang("zh"); return trayTip(active, waiting, cs) }(),
			"en": func() string { platform.ApplyUILang("en"); return trayTip(active, waiting, cs) }(),
		})
	}
	platform.ApplyUILang("en")
	_ = time.Now
	pWrite(t, "proxy__misc_pure", miscRows)
}
