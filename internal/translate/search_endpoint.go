package translate

// search_endpoint.go — Codex CLI's standalone web-search endpoint (POST alpha/search, i.e. /v1/alpha/search
// under the provider base_url used by the setup scripts).
//
// Codex's built-in web-search extension (ext/web-search) is what makes internet access work with the client's
// own built-in model names: with provider capability supports_standalone_web_search = true and the top-level
// web_search = "live" mode, the client declares its native web.run tool and POSTs a SearchRequest here
// instead of asking the model for a hosted web_search tool. No model name is involved in that wiring.
//
// A SearchRequest carries commands (search_query / literature_search_query / image_query / open / find /
// click / ...) plus recent conversation input. This endpoint answers exactly like the service Codex expects:
//   {"output": "<tool text for the model>", "results": [{"type":"text_result","ref_id":...,"url":...}]}
//
// search queries are executed by the model through the normal translation pipeline (the synthesized Responses
// request declares the hosted web_search tool, which the upstream executes); literal-URL open/find/click
// commands are fetched directly. Results use the URL as ref_id, so a follow-up open/find can resolve a source
// without server-side state.

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"html"
	"io"
	"net/http"
	"net/url"
	"proxy429/internal/jsonutil"
	"proxy429/internal/platform"
	"regexp"
	"strconv"
	"strings"
	"time"
)

// alphaSearchMaxBody bounds the incoming SearchRequest body (Codex sends small JSON; this is a safety net).
const alphaSearchMaxBody = 8 << 20

// alphaSearchCaptureMax bounds the buffered Responses JSON produced by the internal translation call.
const alphaSearchCaptureMax = 32 << 20

// alphaSearchPageMax bounds one fetched page before tag stripping (2 MiB of HTML).
const alphaSearchPageMax = 2 << 20

// alphaSearchTextMax bounds one opened page's extracted text included in the tool output.
const alphaSearchTextMax = 20000

// alphaSearchHTTPTimeout bounds one literal-URL fetch.
const alphaSearchHTTPTimeout = 20 * time.Second

// alphaSearchInstructions is the internal turn's system prompt. It must produce tool text, not a chat reply:
// Codex feeds the returned output to its main model as the function-call output.
const alphaSearchInstructions = `You are the web-search backend of a coding agent. Execute the requested web searches now with the web_search tool, then reply with a concise, factual summary of what you found. Include the source URLs inline. Do not ask clarifying questions. Write the summary in the same language as the user's request.`

// CtxKeyAlphaSearch marks the internal request synthesized by AlphaSearchHandler for the main handler: it
// identifies Codex's standalone search turn as a standalone search request even when the SearchRequest
// carries conversation input (which defeats the structural Grok detection). This is what makes a route's
// or search_fallback's claudeSearchThinking apply to Codex's <base_url>/alpha/search path. Context, not a
// header or a body field, so nothing leaks upstream.
type ctxKeyAlphaSearchT struct{}

var CtxKeyAlphaSearch ctxKeyAlphaSearchT

// alphaSearchRequest mirrors the fields of Codex's SearchRequest that this endpoint consumes; unknown fields
// are ignored so newer clients keep working.
type alphaSearchRequest struct {
	ID              string               `json:"id"`
	Model           string               `json:"model"`
	Reasoning       json.RawMessage      `json:"reasoning"`
	Input           json.RawMessage      `json:"input"`
	Commands        *alphaSearchCommands `json:"commands"`
	MaxOutputTokens int64                `json:"max_output_tokens"`
}

type alphaSearchQuery struct {
	Q       string   `json:"q"`
	Recency int64    `json:"recency"`
	Domains []string `json:"domains"`
}

type alphaOpenOp struct {
	RefID  string `json:"ref_id"`
	Lineno int64  `json:"lineno"`
}

type alphaClickOp struct {
	RefID string `json:"ref_id"`
	ID    int64  `json:"id"`
}

type alphaFindOp struct {
	RefID   string `json:"ref_id"`
	Pattern string `json:"pattern"`
}

type alphaScreenshotOp struct {
	RefID  string `json:"ref_id"`
	Pageno int64  `json:"pageno"`
}

type alphaFinanceOp struct {
	Ticker string `json:"ticker"`
	Type   string `json:"type"`
	Market string `json:"market"`
}

type alphaWeatherOp struct {
	Location string `json:"location"`
	Start    string `json:"start"`
	Duration int64  `json:"duration"`
}

type alphaSportsOp struct {
	Tool     string `json:"tool"`
	Fn       string `json:"fn"`
	League   string `json:"league"`
	Team     string `json:"team"`
	Opponent string `json:"opponent"`
	DateFrom string `json:"date_from"`
	DateTo   string `json:"date_to"`
	NumGames int64  `json:"num_games"`
	Locale   string `json:"locale"`
}

type alphaTimeOp struct {
	UTCOffset string `json:"utc_offset"`
}

type alphaSearchCommands struct {
	SearchQuery           []alphaSearchQuery  `json:"search_query"`
	LiteratureSearchQuery []alphaSearchQuery  `json:"literature_search_query"`
	ImageQuery            []alphaSearchQuery  `json:"image_query"`
	Open                  []alphaOpenOp       `json:"open"`
	Click                 []alphaClickOp      `json:"click"`
	Find                  []alphaFindOp       `json:"find"`
	Screenshot            []alphaScreenshotOp `json:"screenshot"`
	Finance               []alphaFinanceOp    `json:"finance"`
	Weather               []alphaWeatherOp    `json:"weather"`
	Sports                []alphaSportsOp     `json:"sports"`
	Time                  []alphaTimeOp       `json:"time"`
	ResponseLength        string              `json:"response_length"`
}

// alphaSearchResult is one structured source returned to Codex. ref_id is the URL: Codex accepts a literal
// URL wherever it accepts a search ref id, so follow-up open/find commands stay stateless here.
type alphaSearchResult struct {
	Type  string `json:"type"`
	RefID string `json:"ref_id"`
	URL   string `json:"url"`
}

// AlphaSearchHandler serves Codex's standalone search endpoint. next is the main proxy pipeline, the same
// one the Responses listener hands to ResponsesHandler.
func AlphaSearchHandler(next http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if !platform.IsLocalRequest(r) {
			http.Error(w, "forbidden (local only)", http.StatusForbidden)
			return
		}
		if r.Method == http.MethodHead {
			w.WriteHeader(http.StatusOK)
			return
		}
		if r.Method != http.MethodPost {
			http.Error(w, "only POST is supported", http.StatusMethodNotAllowed)
			return
		}
		raw, err := io.ReadAll(io.LimitReader(r.Body, alphaSearchMaxBody+1))
		if err != nil {
			http.Error(w, "read body failed", http.StatusBadRequest)
			return
		}
		if len(raw) > alphaSearchMaxBody {
			http.Error(w, "request body too large", http.StatusRequestEntityTooLarge)
			return
		}
		var req alphaSearchRequest
		if err := json.Unmarshal(raw, &req); err != nil {
			http.Error(w, "invalid JSON: "+err.Error(), http.StatusBadRequest)
			return
		}
		if strings.TrimSpace(req.Model) == "" {
			http.Error(w, "model is required", http.StatusBadRequest)
			return
		}

		var outParts []string
		var results []alphaSearchResult
		addResults := func(urls ...string) {
			for _, u := range urls {
				if u != "" && !alphaHasResult(results, u) {
					results = append(results, alphaSearchResult{Type: "text_result", RefID: u, URL: u})
				}
			}
		}

		direct, directURLs := runAlphaDirectCommands(r.Context(), req.Commands)
		if direct != "" {
			outParts = append(outParts, direct)
		}
		addResults(directURLs...)

		queries := alphaModelQueries(req.Commands)
		if len(queries) > 0 {
			modelOut, modelURLs, err := runAlphaModelSearch(next, r, &req, queries)
			if err != nil {
				http.Error(w, "search upstream failed: "+err.Error(), http.StatusBadGateway)
				return
			}
			if strings.TrimSpace(modelOut) != "" {
				outParts = append(outParts, modelOut)
			}
			addResults(modelURLs...)
		}

		output := strings.TrimSpace(strings.Join(outParts, "\n\n"))
		if output == "" {
			if len(results) > 0 {
				var b strings.Builder
				b.WriteString("The search completed; sources:")
				for _, res := range results {
					fmt.Fprintf(&b, "\n- %s", res.URL)
				}
				output = b.String()
			} else {
				http.Error(w, "no supported search command in the request", http.StatusBadRequest)
				return
			}
		}
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(map[string]interface{}{
			"output":  output,
			"results": results,
		})
	}
}

// alphaHasResult reports whether the URL already appears in results.
func alphaHasResult(results []alphaSearchResult, u string) bool {
	for _, res := range results {
		if res.URL == u {
			return true
		}
	}
	return false
}

// runAlphaDirectCommands handles commands that don't need a model turn: literal-URL open/find/click and time.
// It returns the tool text and the URLs that should appear as structured results.
func runAlphaDirectCommands(ctx context.Context, cmds *alphaSearchCommands) (string, []string) {
	if cmds == nil {
		return "", nil
	}
	var parts []string
	var urls []string
	fetch := func(ref string) (string, string, error) {
		u, err := alphaLiteralURL(ref)
		if err != nil {
			return "", "", err
		}
		title, text, err := alphaFetchPage(ctx, u)
		if err != nil {
			return "", "", err
		}
		return title, text, nil
	}

	for _, op := range cmds.Open {
		title, text, err := fetch(op.RefID)
		if err != nil {
			parts = append(parts, fmt.Sprintf("Could not open %q: %v", op.RefID, err))
			continue
		}
		urls = append(urls, op.RefID)
		header := "Opened " + op.RefID
		if title != "" {
			header += " (" + title + ")"
		}
		parts = append(parts, header+":\n"+alphaClip(text, alphaSearchTextMax))
	}
	for _, op := range cmds.Click {
		title, text, err := fetch(op.RefID)
		if err != nil {
			parts = append(parts, fmt.Sprintf("Could not open link %d from %q: %v", op.ID, op.RefID, err))
			continue
		}
		urls = append(urls, op.RefID)
		header := "Opened " + op.RefID
		if title != "" {
			header += " (" + title + ")"
		}
		parts = append(parts, header+":\n"+alphaClip(text, alphaSearchTextMax))
	}
	for _, op := range cmds.Find {
		title, text, err := fetch(op.RefID)
		if err != nil {
			parts = append(parts, fmt.Sprintf("Could not search in %q: %v", op.RefID, err))
			continue
		}
		urls = append(urls, op.RefID)
		header := "Matches in " + op.RefID
		if title != "" {
			header += " (" + title + ")"
		}
		parts = append(parts, header+":\n"+alphaFindSnippets(text, op.Pattern))
	}
	for _, op := range cmds.Screenshot {
		parts = append(parts, fmt.Sprintf("Screenshots are not supported by this proxy (requested %q page %d).", op.RefID, op.Pageno))
	}
	for _, op := range cmds.Time {
		parts = append(parts, alphaTimeAt(op.UTCOffset))
	}
	return strings.Join(parts, "\n\n"), urls
}

// alphaLiteralURL accepts only a literal http(s) URL. Codex's own backend also accepts ref ids minted by
// earlier searches; this proxy returns URLs as ref ids, so anything else is unresolvable here.
func alphaLiteralURL(ref string) (string, error) {
	ref = strings.TrimSpace(ref)
	u, err := url.Parse(ref)
	if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Host == "" {
		return "", fmt.Errorf("unsupported reference %q (only literal http(s) URLs are resolvable)", ref)
	}
	return u.String(), nil
}

// alphaFetchPage GETs one page and turns it into plain text (scripts/styles/tags removed, entities decoded).
func alphaFetchPage(ctx context.Context, u string) (title, text string, err error) {
	cctx, cancel := context.WithTimeout(ctx, alphaSearchHTTPTimeout)
	defer cancel()
	r, err := http.NewRequestWithContext(cctx, http.MethodGet, u, nil)
	if err != nil {
		return "", "", err
	}
	r.Header.Set("User-Agent", "Mozilla/5.0 (compatible; proxy429-search/1.0)")
	r.Header.Set("Accept", "text/html,application/xhtml+xml,text/plain,application/json;q=0.9,*/*;q=0.1")
	resp, err := http.DefaultClient.Do(r)
	if err != nil {
		return "", "", err
	}
	defer resp.Body.Close()
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return "", "", fmt.Errorf("HTTP %d", resp.StatusCode)
	}
	ct := strings.ToLower(resp.Header.Get("Content-Type"))
	if ct != "" && !strings.Contains(ct, "text/html") && !strings.Contains(ct, "application/xhtml") &&
		!strings.Contains(ct, "text/plain") && !strings.Contains(ct, "application/json") {
		return "", "", fmt.Errorf("unsupported content type %q", resp.Header.Get("Content-Type"))
	}
	b, err := io.ReadAll(io.LimitReader(resp.Body, alphaSearchPageMax+1))
	if err != nil {
		return "", "", err
	}
	if len(b) > alphaSearchPageMax {
		return "", "", fmt.Errorf("page is larger than %d bytes", alphaSearchPageMax)
	}
	body := string(b)
	if strings.Contains(ct, "html") || strings.Contains(body, "<html") || strings.Contains(body, "<!doctype") {
		title = alphaHTMLTitle(body)
		body = alphaHTMLToText(body)
	}
	body = strings.Join(strings.Fields(body), " ")
	return title, body, nil
}

var alphaTitleRe = regexp.MustCompile(`(?is)<title[^>]*>(.*?)</title>`)

// alphaHTMLTitle extracts <title> text.
func alphaHTMLTitle(page string) string {
	m := alphaTitleRe.FindStringSubmatch(page)
	if len(m) < 2 {
		return ""
	}
	return strings.Join(strings.Fields(html.UnescapeString(m[1])), " ")
}

var (
	alphaScriptRe = regexp.MustCompile(`(?is)<(script|style|noscript|template)\b[^>]*>.*?</(script|style|noscript|template)>`)
	alphaTagRe    = regexp.MustCompile(`(?s)<[^>]*>`)
)

// alphaHTMLToText strips scripts/styles and tags, decodes entities, and collapses whitespace.
func alphaHTMLToText(page string) string {
	page = alphaScriptRe.ReplaceAllString(page, " ")
	page = alphaTagRe.ReplaceAllString(page, " ")
	page = html.UnescapeString(page)
	return strings.Join(strings.Fields(page), " ")
}

// alphaFindSnippets returns up to 10 case-insensitive matches with context.
func alphaFindSnippets(text, pattern string) string {
	pattern = strings.TrimSpace(pattern)
	if pattern == "" {
		return "No search pattern was provided."
	}
	lowerText := strings.ToLower(text)
	lowerPat := strings.ToLower(pattern)
	var out []string
	from := 0
	for len(out) < 10 {
		i := strings.Index(lowerText[from:], lowerPat)
		if i < 0 {
			break
		}
		pos := from + i
		lo := pos - 120
		if lo < 0 {
			lo = 0
		}
		hi := pos + len(pattern) + 120
		if hi > len(text) {
			hi = len(text)
		}
		out = append(out, "…"+strings.TrimSpace(text[lo:hi])+"…")
		from = pos + len(pattern)
	}
	if len(out) == 0 {
		return fmt.Sprintf("No match for %q.", pattern)
	}
	return strings.Join(out, "\n---\n")
}

// alphaTimeAt renders the current time at a UTC offset ("+03:00").
func alphaTimeAt(offset string) string {
	offset = strings.TrimSpace(offset)
	if offset == "" || offset == "Z" || strings.EqualFold(offset, "UTC") {
		offset = "+00:00"
	}
	secs, ok := alphaUTCOffsetSeconds(offset)
	if !ok {
		return fmt.Sprintf("Invalid UTC offset %q (expected the form +03:00).", offset)
	}
	zone := time.FixedZone(offset, secs)
	now := time.Now().In(zone)
	return fmt.Sprintf("Current time at UTC%s: %s (%s)", offset, now.Format(time.RFC3339), now.Weekday())
}

// alphaUTCOffsetSeconds parses "+03:00" / "-05:30" into seconds east of UTC.
func alphaUTCOffsetSeconds(offset string) (int, bool) {
	if len(offset) != 6 || (offset[0] != '+' && offset[0] != '-') || offset[3] != ':' {
		return 0, false
	}
	h, errH := strconv.Atoi(offset[1:3])
	m, errM := strconv.Atoi(offset[4:6])
	if errH != nil || errM != nil || h > 14 || m > 59 {
		return 0, false
	}
	secs := h*3600 + m*60
	if offset[0] == '-' {
		secs = -secs
	}
	return secs, true
}

// alphaClip truncates text to at most n runes, marking the cut.
func alphaClip(s string, n int) string {
	r := []rune(s)
	if len(r) <= n {
		return s
	}
	return string(r[:n]) + "\n… [truncated]"
}

// alphaModelQueries turns paid search-like commands into natural-language queries for the internal model turn.
func alphaModelQueries(cmds *alphaSearchCommands) []string {
	if cmds == nil {
		return nil
	}
	var out []string
	addQuery := func(qs []alphaSearchQuery) {
		for _, q := range qs {
			q.Q = strings.TrimSpace(q.Q)
			if q.Q == "" {
				continue
			}
			var extra []string
			if q.Recency > 0 {
				extra = append(extra, fmt.Sprintf("within the last %d days", q.Recency))
			}
			if len(q.Domains) > 0 {
				extra = append(extra, "prefer these domains: "+strings.Join(q.Domains, ", "))
			}
			if len(extra) > 0 {
				q.Q += " (" + strings.Join(extra, "; ") + ")"
			}
			out = append(out, q.Q)
		}
	}
	addQuery(cmds.SearchQuery)
	for _, q := range cmds.LiteratureSearchQuery {
		if s := strings.TrimSpace(q.Q); s != "" {
			out = append(out, "scientific papers and primary sources: "+s)
		}
	}
	for _, q := range cmds.ImageQuery {
		if s := strings.TrimSpace(q.Q); s != "" {
			out = append(out, "images and descriptions: "+s)
		}
	}
	for _, op := range cmds.Finance {
		if op.Ticker == "" {
			continue
		}
		q := fmt.Sprintf("current %s price for ticker %s", op.Type, op.Ticker)
		if op.Market != "" {
			q += " in market " + op.Market
		}
		out = append(out, q)
	}
	for _, op := range cmds.Weather {
		if op.Location == "" {
			continue
		}
		q := "weather forecast for " + op.Location
		if op.Start != "" {
			q += " starting " + op.Start
		}
		if op.Duration > 0 {
			q += fmt.Sprintf(" for %d days", op.Duration)
		}
		out = append(out, q)
	}
	for _, op := range cmds.Sports {
		fields := []string{"sports", op.League, op.Fn, op.Team, op.Opponent, op.DateFrom, op.DateTo}
		var kept []string
		for _, f := range fields {
			if s := strings.TrimSpace(f); s != "" {
				kept = append(kept, s)
			}
		}
		if len(kept) > 2 {
			out = append(out, strings.Join(kept, " "))
		}
	}
	return out
}

// alphaCaptureWriter buffers the internal Responses call's output.
type alphaCaptureWriter struct {
	h        http.Header
	code     int
	buf      bytes.Buffer
	overflow bool
}

func (c *alphaCaptureWriter) Header() http.Header {
	if c.h == nil {
		c.h = http.Header{}
	}
	return c.h
}

func (c *alphaCaptureWriter) WriteHeader(code int) {
	if c.code == 0 {
		c.code = code
	}
}

func (c *alphaCaptureWriter) Write(b []byte) (int, error) {
	if c.code == 0 {
		c.code = http.StatusOK
	}
	if c.buf.Len()+len(b) > alphaSearchCaptureMax {
		c.overflow = true
		return len(b), nil
	}
	return c.buf.Write(b)
}

// runAlphaModelSearch synthesizes a Responses request with the hosted web_search tool and runs it through the
// normal translation pipeline; it returns the final assistant text and every source URL the search produced.
func runAlphaModelSearch(next http.HandlerFunc, r *http.Request, req *alphaSearchRequest, queries []string) (string, []string, error) {
	var b strings.Builder
	b.WriteString("Run the following web search request(s) and summarize the findings with source URLs:\n")
	for i, q := range queries {
		fmt.Fprintf(&b, "%d. %s\n", i+1, q)
	}
	body := map[string]interface{}{
		"model":        req.Model,
		"stream":       false,
		"instructions": alphaSearchInstructions,
		"tools":        []interface{}{map[string]interface{}{"type": "web_search"}},
	}
	input, err := alphaSearchInput(req, b.String())
	if err != nil {
		return "", nil, err
	}
	body["input"] = input
	if req.MaxOutputTokens > 0 {
		body["max_output_tokens"] = req.MaxOutputTokens
	}
	bodyJSON, err := json.Marshal(body)
	if err != nil {
		return "", nil, err
	}

	capture := &alphaCaptureWriter{}
	r2 := r.Clone(r.Context())
	r2 = r2.WithContext(context.WithValue(r2.Context(), CtxKeyAlphaSearch, true))
	r2.Method = http.MethodPost
	r2.URL.Path = "/v1/responses"
	r2.Body = io.NopCloser(bytes.NewReader(bodyJSON))
	r2.ContentLength = int64(len(bodyJSON))
	serveResponses(next, capture, r2)
	if capture.overflow {
		return "", nil, fmt.Errorf("search response exceeded %d bytes", alphaSearchCaptureMax)
	}
	if capture.code != 0 && capture.code != http.StatusOK {
		return "", nil, fmt.Errorf("HTTP %d: %s", capture.code, alphaClip(strings.TrimSpace(capture.buf.String()), 500))
	}
	var resp struct {
		Output []map[string]interface{} `json:"output"`
	}
	if err := json.Unmarshal(capture.buf.Bytes(), &resp); err != nil {
		return "", nil, fmt.Errorf("invalid search response: %v", err)
	}
	var textParts []string
	var urls []string
	for _, item := range resp.Output {
		switch jsonutil.ObjStr(item, "type") {
		case "message":
			for _, c := range jsonutil.AsArr(item["content"]) {
				cm := jsonutil.AsObj(c)
				switch jsonutil.ObjStr(cm, "type") {
				case "output_text", "text":
					if t := jsonutil.ObjStr(cm, "text"); strings.TrimSpace(t) != "" {
						textParts = append(textParts, t)
					}
				}
			}
		case "web_search_call":
			for _, s := range jsonutil.AsArr(jsonutil.AsObj(item["action"])["sources"]) {
				if u := jsonutil.ObjStr(jsonutil.AsObj(s), "url"); u != "" && !alphaHasResultURL(urls, u) {
					urls = append(urls, u)
				}
			}
		}
	}
	return strings.Join(textParts, "\n"), urls, nil
}

// alphaSearchInput merges Codex's recent input with the command prompt. The recent input may be a plain
// string or a Responses item array (the SearchRequest's untagged SearchInput); both are passed through.
func alphaSearchInput(req *alphaSearchRequest, prompt string) (interface{}, error) {
	var items []interface{}
	raw := bytes.TrimSpace(req.Input)
	if len(raw) > 0 && string(raw) != "null" {
		var s string
		if err := json.Unmarshal(raw, &s); err == nil {
			if strings.TrimSpace(s) != "" {
				items = append(items, map[string]interface{}{
					"type": "message", "role": "user", "content": s,
				})
			}
		} else {
			var arr []interface{}
			if err := json.Unmarshal(raw, &arr); err != nil {
				return nil, fmt.Errorf("invalid search input: %v", err)
			}
			for _, it := range arr {
				if jsonutil.AsObj(it) != nil {
					items = append(items, it)
				}
			}
		}
	}
	items = append(items, map[string]interface{}{
		"type": "message", "role": "user", "content": prompt,
	})
	return items, nil
}

func alphaHasResultURL(urls []string, u string) bool {
	for _, x := range urls {
		if x == u {
			return true
		}
	}
	return false
}
