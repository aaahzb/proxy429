package proxy

import (
	"bytes"
	"encoding/json"
	"fmt"
	"log"
	"net/http"
	"sort"
	"strings"
	"time"

	"proxy429/internal/config"
	"proxy429/internal/jsonutil"
	"proxy429/internal/recorder"
	"proxy429/internal/translate"
)

// classifierSystemPrefix is the fixed system-field prefix of Claude Code classifier (safety check) requests.
// The proxy uses it to recognize classifier requests, route them to a cheap model, and disable thinking. Hardcoded: a client implementation detail that users shouldn't configure.
const classifierSystemPrefix = "You are a security monitor"

// codexGuardianSystemPrefix is the fixed system-field prefix of Codex's guardian (approval-assessment) requests.
// Codex sends it as a developer input message; the Responses->Anthropic translation moves developer texts into system, so the same prefix-match mechanism recognizes it. Hardcoded: a client implementation detail that users shouldn't configure.
const codexGuardianSystemPrefix = "You are judging one planned coding-agent action."

// codexAsyncReviewSystemPrefix is the fixed system-field prefix of Codex's asynchronous auto-review classifier (guardian v2),
// which scores every planned action in auto mode before the blocking guardian runs. Same developer-message path as the guardian. Hardcoded.
const codexAsyncReviewSystemPrefix = "You are acting as a first-step asynchronous security reviewer."

// grokAutoModeSystemPrefix is the fixed system-field prefix of Grok Build's auto-mode permission classifier.
// Grok sends it as the first Chat Completions system message; the chat lane's translation maps it to system. Hardcoded.
const grokAutoModeSystemPrefix = "You review a command that a coding agent wants to run on its user's machine."

// classifierSystemMatches reports whether the system field (raw bytes) starts with the given prefix.
// system may be a string or an Anthropic-style [{type,text}] array.
func classifierSystemMatches(body []byte, spans []jsonutil.FieldSpan, prefix string) bool {
	for _, s := range spans {
		if s.Name != "system" {
			continue
		}
		sysRaw := body[s.ValStart:s.ValEnd]
		var str string
		if err := json.Unmarshal(sysRaw, &str); err == nil {
			return strings.HasPrefix(str, prefix)
		}
		var arr []map[string]interface{}
		if err := json.Unmarshal(sysRaw, &arr); err == nil {
			for _, m := range arr {
				if t, _ := m["text"].(string); strings.HasPrefix(t, prefix) {
					return true
				}
			}
		}
		return false
	}
	return false
}

// fieldDeleteRange computes the byte span for deleting a field (key, colon, value included), handling the surrounding commas correctly:
// if a comma follows the field, delete through it; otherwise if a comma precedes the field (after skipping whitespace), delete from that comma.
// This avoids leaving illegal shapes like ,, / {, / ,} behind.
func fieldDeleteRange(body []byte, f *jsonutil.FieldSpan) (int, int) {
	start := f.KeyStart
	end := f.ValEnd
	if end < len(body) && body[end] == ',' {
		return start, end + 1 // Delete through the trailing comma
	}
	// A } follows the field (or whitespace + }): search backwards for the previous field's trailing comma
	i := start - 1
	for i >= 0 && (body[i] == ' ' || body[i] == '\t' || body[i] == '\n' || body[i] == '\r') {
		i--
	}
	if i >= 0 && body[i] == ',' {
		return i, end
	}
	return start, end
}

// lastCloseBrace returns the position of the last } in body (skipping trailing whitespace), or -1 if none.
func lastCloseBrace(body []byte) int {
	for i := len(body) - 1; i >= 0; i-- {
		if body[i] == '}' {
			return i
		}
		if body[i] != ' ' && body[i] != '\t' && body[i] != '\n' && body[i] != '\r' {
			return -1
		}
	}
	return -1
}

// applyClassifierEdits performs text replacements/deletions/appends on the original body, touching only the target fields and preserving every other byte.
// thinking->{"type":"disabled"}, reasoning_effort->"none", reasoning->deleted.
// Fields absent from the original are appended before the top-level closing }. Edits are spliced by ascending start, all based on the original body, without interfering with each other.
func applyClassifierEdits(body []byte, spans []jsonutil.FieldSpan) []byte {
	have := map[string]*jsonutil.FieldSpan{}
	for i := range spans {
		s := &spans[i]
		switch s.Name {
		case "thinking", "reasoning_effort", "reasoning":
			have[s.Name] = s
		}
	}

	type edit struct {
		start, end int
		repl       []byte
	}
	var edits []edit

	// Replace/delete existing target fields
	if r, ok := have["reasoning"]; ok {
		ds, de := fieldDeleteRange(body, r)
		edits = append(edits, edit{ds, de, nil})
	}
	if t, ok := have["thinking"]; ok {
		edits = append(edits, edit{t.ValStart, t.ValEnd, []byte(`{"type":"disabled"}`)})
	}
	if re, ok := have["reasoning_effort"]; ok {
		edits = append(edits, edit{re.ValStart, re.ValEnd, []byte(`"none"`)})
	}

	// Append fields absent from the original body: inserted before the top-level closing } (original field order preserved, new fields at the end)
	var appendFields []byte
	if _, ok := have["thinking"]; !ok {
		appendFields = append(appendFields, []byte(`"thinking":{"type":"disabled"}`)...)
	}
	if _, ok := have["reasoning_effort"]; !ok {
		if len(appendFields) > 0 {
			appendFields = append(appendFields, ',')
		}
		appendFields = append(appendFields, []byte(`"reasoning_effort":"none"`)...)
	}
	if len(appendFields) > 0 {
		braceOff := bytes.IndexByte(body, '{')
		closeOff := lastCloseBrace(body)
		if braceOff < 0 || closeOff <= braceOff {
			return body
		}
		// If the object is empty (only whitespace between { }), insert after {; otherwise insert before } with a leading comma
		empty := true
		for i := braceOff + 1; i < closeOff; i++ {
			if c := body[i]; c != ' ' && c != '\t' && c != '\n' && c != '\r' {
				empty = false
				break
			}
		}
		if empty {
			edits = append(edits, edit{braceOff + 1, braceOff + 1, appendFields})
		} else {
			edits = append(edits, edit{closeOff, closeOff, append([]byte{','}, appendFields...)})
		}
	}

	if len(edits) == 0 {
		return body
	}

	// Splice in segments by ascending start (based on the original body, edits don't interfere with each other)
	sort.Slice(edits, func(i, j int) bool { return edits[i].start < edits[j].start })
	var buf bytes.Buffer
	prev := 0
	for _, e := range edits {
		if e.start < prev {
			continue // Defensive: skip overlapping edits
		}
		buf.Write(body[prev:e.start])
		buf.Write(e.repl)
		prev = e.end
	}
	buf.Write(body[prev:])
	return buf.Bytes()
}

// isFastRequest reports whether a request comes from Claude Code's /fast mode.
// The explicit top-level "speed":"fast" field in the request body is authoritative; the Anthropic-Beta request header is only a pre-check hint
// and never triggers routing, so a lingering header after /fast off doesn't keep traffic on the fast route.
func isFastRequest(body []byte, r *http.Request) bool {
	return getStringField(body, "speed") == "fast"
}

// removeSpeedField removes the top-level "speed" field from a JSON body, preserving a legal JSON structure.
// Upstreams don't support the speed field; passing it through could cause rejection or undefined behavior. Uses streaming field locating,
// unaffected by field order or whitespace.
func removeSpeedField(body []byte) []byte {
	spans, ok := jsonutil.LocateTopFields(body)
	if !ok {
		return body
	}
	for i, s := range spans {
		if s.Name != "speed" {
			continue
		}
		return deleteFieldSpan(body, spans, i)
	}
	return body
}

// getStringField reads a field's string value from the body's top-level JSON object; missing or non-string returns empty.
func getStringField(body []byte, key string) string {
	spans, ok := jsonutil.LocateTopFields(body)
	if !ok {
		return ""
	}
	for _, s := range spans {
		if s.Name != key {
			continue
		}
		var v string
		if err := json.Unmarshal(body[s.ValStart:s.ValEnd], &v); err != nil {
			return ""
		}
		return v
	}
	return ""
}

// getBoolField reads a field's boolean value from the body's top-level JSON object; missing or non-boolean returns ok=false.
func getBoolField(body []byte, key string) (val bool, ok bool) {
	spans, ok2 := jsonutil.LocateTopFields(body)
	if !ok2 {
		return false, false
	}
	for _, s := range spans {
		if s.Name != key {
			continue
		}
		var b bool
		if err := json.Unmarshal(body[s.ValStart:s.ValEnd], &b); err != nil {
			return false, false
		}
		return b, true
	}
	return false, false
}

// forceStreamTrue rewrites the request body's top-level "stream" field to true, appending it at the object's end if missing.
// Uses streaming field locating + text replacement without wholesale re-serialization; untouched fields keep their exact bytes (key order and formatting included),
// preserving upstream cache hits. body: the original request body. Returns the rewritten body.
func forceStreamTrue(body []byte) []byte {
	spans, ok := jsonutil.LocateTopFields(body)
	if !ok {
		return body
	}
	for _, s := range spans {
		if s.Name != "stream" {
			continue
		}
		// Already true: return the original body, avoiding a pointless rewrite.
		if bytes.Equal(bytes.TrimSpace(body[s.ValStart:s.ValEnd]), []byte("true")) {
			return body
		}
		out := make([]byte, 0, len(body))
		out = append(out, body[:s.ValStart]...)
		out = append(out, "true"...)
		out = append(out, body[s.ValEnd:]...)
		return out
	}
	// stream field missing: append ,"stream":true before the object's closing } (no comma for an empty object).
	if len(body) == 0 || body[len(body)-1] != '}' {
		return body
	}
	sep := ","
	if len(spans) == 0 {
		sep = ""
	}
	out := make([]byte, 0, len(body)+len(sep)+len(`"stream":true}`))
	out = append(out, body[:len(body)-1]...)
	out = append(out, sep...)
	out = append(out, `"stream":true}`...)
	return out
}

// deleteFieldSpan deletes the idx-th field of a top-level JSON object, keeping the other fields' order and formatting.
func deleteFieldSpan(body []byte, spans []jsonutil.FieldSpan, idx int) []byte {
	if len(spans) == 0 || idx < 0 || idx >= len(spans) {
		return body
	}
	s := spans[idx]
	// Span to delete: from this field's keyStart to its valEnd.
	// The surrounding commas are handled afterwards to keep the JSON legal.
	start := s.KeyStart
	end := s.ValEnd

	if idx == 0 {
		// First field: after deletion, drop the following comma (if any), skipping whitespace in between.
		j := end
		for j < len(body) && (body[j] == ' ' || body[j] == '\t' || body[j] == '\r' || body[j] == '\n') {
			j++
		}
		if j < len(body) && body[j] == ',' {
			end = j + 1
		}
	} else {
		// Non-first field: a comma precedes it (possibly with whitespace in between); delete the comma too.
		for start > 0 && (body[start-1] == ' ' || body[start-1] == '\t' || body[start-1] == '\r' || body[start-1] == '\n') {
			start--
		}
		if start > 0 && body[start-1] == ',' {
			start--
		}
	}

	out := make([]byte, 0, len(body)-(end-start))
	out = append(out, body[:start]...)
	out = append(out, body[end:]...)
	return out
}

// disableThinkingInBody rewrites the request body's top-level thinking to {"type":"disabled"} and deletes
// output_config: the one-shot fallback surgery after a convertOff2Low upgrade is rejected by an upstream 400
// (the downstream wanted thinking off anyway, so the fallback is semantically lossless). Text-level editing; all other fields preserved.
func disableThinkingInBody(body []byte) ([]byte, bool) {
	nb, ok := jsonutil.SetTopLevelJSONValue(body, "thinking", []byte(`{"type":"disabled"}`))
	if !ok {
		return nil, false
	}
	return jsonutil.SetTopLevelJSONValue(nb, "output_config", nil)
}

// detectClassifier reports which classifier signature the body's system field matches (prefix at the very start of the system text).
// A bytes.Contains pre-filter keeps normal requests (without any known prefix substring) away from JSON parsing — near-zero cost.
// Codex's guardian and async-review prefixes arrive as developer input messages that the Responses port's translation collects into
// the system field; Grok Build's arrives as the Chat lane's first system message. One check covers every port.
func detectClassifier(body []byte) config.ClassifierSource {
	hasCC := bytes.Contains(body, []byte(classifierSystemPrefix))
	hasCodexGuardian := bytes.Contains(body, []byte(codexGuardianSystemPrefix))
	hasCodexAsync := bytes.Contains(body, []byte(codexAsyncReviewSystemPrefix))
	hasGrok := bytes.Contains(body, []byte(grokAutoModeSystemPrefix))
	if !hasCC && !hasCodexGuardian && !hasCodexAsync && !hasGrok {
		return config.ClassifierNone
	}
	spans, ok := jsonutil.LocateTopFields(body)
	if !ok {
		return config.ClassifierNone
	}
	if hasCC && classifierSystemMatches(body, spans, classifierSystemPrefix) {
		return config.ClassifierCC
	}
	if hasCodexGuardian && classifierSystemMatches(body, spans, codexGuardianSystemPrefix) {
		return config.ClassifierCodex
	}
	if hasCodexAsync && classifierSystemMatches(body, spans, codexAsyncReviewSystemPrefix) {
		return config.ClassifierCodex
	}
	if hasGrok && classifierSystemMatches(body, spans, grokAutoModeSystemPrefix) {
		return config.ClassifierGrok
	}
	return config.ClassifierNone
}

// classifierTag returns the per-source log tag fragment ("(codex)" / "(grok)", "" for Claude Code).
func classifierTag(kind config.ClassifierSource) string {
	switch kind {
	case config.ClassifierCodex:
		return "(codex)"
	case config.ClassifierGrok:
		return "(grok)"
	}
	return ""
}

// effortWordOf extracts the lowercase effort word from a raw output_config object value ("" when absent or unparseable).
func effortWordOf(v []byte) string {
	var r struct {
		Effort string `json:"effort"`
	}
	if err := json.Unmarshal(v, &r); err != nil {
		return ""
	}
	return strings.ToLower(strings.TrimSpace(r.Effort))
}

// classifierThinkingShape reads the request's thinking mode from the Anthropic-native thinking knobs alone (the
// thinking field, plus output_config's effort word for adaptive models): "off" (explicitly disabled), "low"
// (adaptive at low/minimal effort, or an enabled budget at/below the low default), or "" (anything else, including
// thinking absent — adaptive models think by default, and an effort word alone does not enforce a mode upstream).
// The belt-and-braces fields the proxy itself would add when forcing a mode (reasoning_effort, reasoning) are never
// read here: their presence or absence doesn't change what the request's thinking mode already is.
func classifierThinkingShape(body []byte, spans []jsonutil.FieldSpan) string {
	var thinkVal, ocVal []byte
	for i := range spans {
		s := &spans[i]
		switch s.Name {
		case "thinking":
			thinkVal = body[s.ValStart:s.ValEnd]
		case "output_config":
			ocVal = body[s.ValStart:s.ValEnd]
		}
	}
	if len(thinkVal) == 0 {
		return ""
	}
	if bytes.Contains(thinkVal, []byte(`"disabled"`)) {
		return "off"
	}
	effort := ""
	if len(ocVal) > 0 {
		effort = effortWordOf(ocVal)
	}
	if bytes.Contains(thinkVal, []byte(`"adaptive"`)) {
		if effort == "low" || effort == "minimal" {
			return "low"
		}
		return "" // Adaptive at default or higher effort is not low
	}
	if bytes.Contains(thinkVal, []byte(`"enabled"`)) {
		if effort != "" && effort != "low" && effort != "minimal" {
			return "" // A contradicting native effort word means not clearly low
		}
		var th struct {
			BudgetTokens int64 `json:"budget_tokens"`
		}
		if json.Unmarshal(thinkVal, &th) != nil || th.BudgetTokens <= 0 || th.BudgetTokens > translate.EffortToThinkingBudget("low") {
			return ""
		}
		return "low"
	}
	return ""
}

// wireEffort normalizes a route effort enum to the upstream vocabulary (mid is written upstream as medium).
func wireEffort(effort string) string {
	if effort == "mid" {
		return "medium"
	}
	return effort
}

// forceAdaptiveEffort rewrites the top-level output_config of an adaptive-thinking request body to exactly
// {"effort":"<level>"} whatever effort the body carried. mid normalizes to medium. Returns the new body and the
// wire level; changed=false means body is returned untouched (thinking not adaptive, malformed body, unknown
// level, or already at that level — no pointless badge). A non-empty level means the pin holds either way (a
// rewrite happened, or the adaptive body already sat at the target); an empty level means it does not apply,
// so callers must not claim it.
func forceAdaptiveEffort(body []byte, effort string) (out []byte, level string, changed bool) {
	if effort == "" {
		return body, "", false
	}
	effort = wireEffort(effort)
	switch effort {
	case "low", "medium", "high", "max":
	default:
		return body, "", false
	}
	if !bytes.Contains(body, []byte(`"adaptive"`)) { // Fast path: most bodies never carry the marker, skip the span scan then
		return body, "", false
	}
	spans, ok := jsonutil.LocateTopFields(body)
	if !ok {
		return body, "", false
	}
	var thinkVal, ocVal []byte
	for i := range spans {
		s := &spans[i]
		switch s.Name {
		case "thinking":
			thinkVal = body[s.ValStart:s.ValEnd]
		case "output_config":
			ocVal = body[s.ValStart:s.ValEnd]
		}
	}
	var think struct {
		Type string `json:"type"`
	}
	if json.Unmarshal(thinkVal, &think) != nil || think.Type != "adaptive" {
		return body, "", false
	}
	if len(ocVal) > 0 && effortWordOf(ocVal) == effort {
		return body, effort, false
	}
	if !json.Valid(body) {
		return body, "", false
	}
	nb, ok := jsonutil.SetTopLevelJSONValue(body, "output_config", []byte(`{"effort":"`+effort+`"}`))
	if !ok {
		return body, "", false
	}
	return nb, effort, true
}

// maybeRewriteClassifier applies the configured thinking policy when a classifier request matches, so classification returns fast.
// Both rewriting policies first normalize thinking to off; under "low" the post-routing upgrade point then quietly raises it
// to low upstream (that step needs the final model, which routing settles later) and thinking blocks are stripped from the
// response. "inherit" (and unset) perform no classifier rewrite at all: the body reaches the classifier upstream exactly as the
// client and the translation pipeline shaped it, so the classifier only reroutes (handler: "inherit" additionally lets the
// classified request take its route's convertOff2Low quiet upgrade, for upstreams that reject thinking-off).
// Idempotence, judged by the Anthropic-native thinking knobs alone (the thinking field, plus output_config's
// effort for adaptive models): a request already thinking-off (explicit thinking:"disabled") passes through
// byte-identical and uncounted — the mode is already enforced (under "low" the upgrade point then performs and
// counts the one real rewrite); under "low" a request already thinking-low (adaptive at low/minimal effort, or
// an enabled budget at/below the low default) also passes through untouched and uncounted. The belt-and-braces
// fields the proxy itself would add when forcing a mode (reasoning_effort, reasoning) are never judgment
// criteria: their presence or absence doesn't change what the request's thinking mode already is.
// thinking absent is neither off nor low (adaptive models think by default), so bare bodies still normalize.
// A bytes.Contains pre-filter keeps normal requests away from JSON parsing — near-zero cost.
// On a rewrite, json.Decoder streaming-locates the target fields' byte positions, then text replacement — no wholesale re-serialization;
// untouched fields keep their exact bytes (key order and formatting included), preserving upstream cache hits.
// rewritten reports whether a real rewrite happened (and was counted); false covers non-hits, pass-throughs, and no-op edits.
func maybeRewriteClassifier(body []byte) (newBody []byte, rewritten bool) {
	kind := detectClassifier(body)
	if kind == config.ClassifierNone {
		return body, false
	}
	mode := config.ClassifierThinkingModeFor(config.Current(), kind)
	if mode == "" || mode == "inherit" {
		return body, false
	}
	spans, ok := jsonutil.LocateTopFields(body)
	if !ok {
		return body, false
	}
	switch classifierThinkingShape(body, spans) {
	case "off":
		// Already thinking-off: pass through byte-identical and uncounted (under "low" the post-route
		// upgrade performs and counts the one real rewrite).
		return body, false
	case "low":
		if mode == "low" {
			// Already thinking-low under the low policy: pass through untouched and uncounted — no off
			// detour, and the response keeps its thinking blocks (the client asked for them).
			return body, false
		}
	}
	newBody = applyClassifierEdits(body, spans)
	if len(newBody) == len(body) && bytes.Equal(newBody, body) {
		return body, false
	}
	log.Printf("[rewrite] classifier%s signature hit; thinking disabled (body %d->%d bytes)", classifierTag(kind), len(body), len(newBody))
	recorder.Stats.ClassifierRewrites.Add(1) // Live status row count: classifier thinking rewrites (off, or the off phase of low)
	switch kind {
	case config.ClassifierCodex:
		recorder.Stats.ClassifierRewritesCodex.Add(1)
	case config.ClassifierGrok:
		recorder.Stats.ClassifierRewritesGrok.Add(1)
	default:
		recorder.Stats.ClassifierRewritesCC.Add(1)
	}
	return newBody, true
}

// logRequestDetail parses the request body and prints the stream/tools/system prefixes, for diagnosing classifier fingerprints.
// Called only when log_request_detail=true; off by default.
func logRequestDetail(r *http.Request, body []byte) {
	var p map[string]interface{}
	if err := json.Unmarshal(body, &p); err != nil {
		log.Printf("[detail] %s %s (non-JSON)", r.Method, r.URL.Path)
		return
	}
	stream, _ := p["stream"].(bool)
	tools := 0
	toolNames := []string{}
	if arr, ok := p["tools"].([]interface{}); ok {
		tools = len(arr)
		for _, t := range arr {
			if m, ok := t.(map[string]interface{}); ok {
				name, _ := m["name"].(string)
				typ, _ := m["type"].(string)
				if name != "" {
					toolNames = append(toolNames, name)
				} else if typ != "" {
					toolNames = append(toolNames, typ)
				}
			}
		}
	}
	sysPrefix := ""
	switch s := p["system"].(type) {
	case string:
		sysPrefix = truncate(s, 60)
	case []interface{}:
		for _, blk := range s {
			if m, ok := blk.(map[string]interface{}); ok {
				if t, _ := m["text"].(string); t != "" {
					sysPrefix = truncate(t, 60)
					break
				}
			}
		}
	}
	log.Printf("[detail] %s %s stream=%v tools=%d %v sys=%q image=%v search=%v", r.Method, r.URL.Path, stream, tools, toolNames, sysPrefix, hasImage(body), hasWebSearch(body))
}

// locateModel locates the string value span of the request body's top-level "model" field.
// Only the top-level field counts: translated bodies carry conversation history whose tool_use inputs echo
// agent configs with their own "model" keys, and a first-substring scan lets that history hijack route
// matching, the [request] log display, and replaceModelValue's in-place rewrite. jsonutil.LocateTopFields
// walks the top-level members, keeping each member's span and raw value — nothing is decoded into typed values.
// body: the request body bytes. Returns value=model name, start/end=the value's byte span in body (quotes excluded), ok=whether it was located.
func locateModel(body []byte) (value string, start, end int, ok bool) {
	spans, ok := jsonutil.LocateTopFields(body)
	if !ok {
		return "", 0, 0, false
	}
	for _, s := range spans {
		if s.Name != "model" {
			continue
		}
		return modelInSpan(body, s)
	}
	return "", 0, 0, false
}

// modelInSpan reads a JSON string value off a located top-level span; a non-string value yields ok=false.
func modelInSpan(body []byte, s jsonutil.FieldSpan) (value string, start, end int, ok bool) {
	if s.ValEnd-s.ValStart < 2 || body[s.ValStart] != '"' || body[s.ValEnd-1] != '"' {
		return "", 0, 0, false
	}
	return string(body[s.ValStart+1 : s.ValEnd-1]), s.ValStart + 1, s.ValEnd - 1, true
}

// extractModel extracts the request body's top-level "model" field value; it drives route matching, the [请求] log line, and replaceModelValue's in-place rewrite. Returns empty on failure.
func extractModel(body []byte) string {
	v, _, _, ok := locateModel(body)
	if !ok {
		return ""
	}
	return v
}

// isDeepSeekHarnessUA reports whether the client is DeepSeek Harness (DSH). DSH's pi-ai lane identifies itself
// only through the harness User-Agent (deepseek-harness/<version> (+https://github.com/deepseek-ai/deepseek-harness))
// and sends no session identifier in headers or body, so this UA is the signal to fall back to content-inferred
// anonymous lineage for it; other clients without metadata keep the existing parentless behavior.
func isDeepSeekHarnessUA(ua string) bool {
	return strings.Contains(strings.ToLower(ua), "deepseek-harness/")
}

// extractConvID extracts the session identifier of an Anthropic-port request body, anchoring the status page's "缓存年龄" column per session.
// Claude Code always carries a top-level metadata.user_id whose value is a JSON string
// ({"device_id":"...","account_uuid":"...","session_id":"<uuid>"}); the session_id inside is used.
// Free text stuffed by a bare API caller is used as-is (stability is enough for correlation). No metadata → empty.
// jsonutil.LocateTopFields locates the top-level metadata and only that small object is unmarshaled — the body is never fully parsed; read-only.
func extractConvID(body []byte) string {
	spans, ok := jsonutil.LocateTopFields(body)
	if !ok {
		return ""
	}
	for _, s := range spans {
		if s.Name != "metadata" {
			continue
		}
		var md struct {
			UserID string `json:"user_id"`
		}
		if err := json.Unmarshal(body[s.ValStart:s.ValEnd], &md); err != nil || md.UserID == "" {
			return ""
		}
		if strings.HasPrefix(md.UserID, "{") {
			var inner struct {
				SessionID string `json:"session_id"`
			}
			if err := json.Unmarshal([]byte(md.UserID), &inner); err == nil && inner.SessionID != "" {
				return inner.SessionID
			}
		}
		return md.UserID
	}
	return ""
}

// extractThinkMode extracts the thinking config of an Anthropic-format request body, so the status page's 「API」 column thinking value shows
// the shape actually sent upstream (the call site is after the classifier's thinking-off rewrite; the translation port passes in the already-mapped body).
// Values take the shortest form (which API family the vocabulary belongs to is carried by the column color, not by prefix text):
// thinking.type=disabled → "off"; enabled → "on <budget_tokens>" (just "on" without a budget);
// adaptive without effort → "adaptive"; with output_config.effort → just the effort word ("high"/"max"…);
// output_config.effort without thinking → likewise just the effort word; unknown types display as-is.
// No thinking/output_config field → empty (column shows -).
// jsonutil.LocateTopFields locates the relevant small objects for unmarshaling; the body is never fully parsed; read-only.
func extractThinkMode(body []byte) string {
	spans, ok := jsonutil.LocateTopFields(body)
	if !ok {
		return ""
	}
	mode := ""
	effort := ""
	for _, s := range spans {
		switch s.Name {
		case "thinking":
			var t struct {
				Type   string `json:"type"`
				Budget int64  `json:"budget_tokens"`
			}
			if err := json.Unmarshal(body[s.ValStart:s.ValEnd], &t); err != nil {
				continue
			}
			switch t.Type {
			case "disabled":
				mode = "off"
			case "enabled":
				if t.Budget > 0 {
					mode = fmt.Sprintf("on %d", t.Budget)
				} else {
					mode = "on"
				}
			default:
				mode = t.Type // adaptive and unknown types display as-is
			}
		case "output_config":
			var oc struct {
				Effort string `json:"effort"`
			}
			if err := json.Unmarshal(body[s.ValStart:s.ValEnd], &oc); err == nil {
				effort = oc.Effort
			}
		}
	}
	// Effort word alone: adaptive-with-effort and effort-only both collapse to the effort itself (a prefix like "adaptive·high" would be redundant;
	// the web uses color to tell which API family the vocabulary belongs to).
	if effort != "" && (mode == "" || mode == "adaptive") {
		return effort
	}
	return mode
}

// replaceModelValue replaces the request body's top-level "model" field value with newModel, for rewriting on route hits.
// locateModel locates the top-level value span (never a "model" echoed inside conversation history), then byte splicing; the length change is picked up when bytes.NewReader recomputes Content-Length later.
// body: original request body; newModel: target model name. Returns the rewritten body. Returns the original when no model field is located.
func replaceModelValue(body []byte, newModel string) []byte {
	_, start, end, ok := locateModel(body)
	if !ok {
		return body
	}
	out := make([]byte, 0, len(body)-end+start+len(newModel))
	out = append(out, body[:start]...)
	out = append(out, []byte(newModel)...)
	out = append(out, body[end:]...)
	return out
}

// hasImage reports whether the request body contains an Anthropic image content block.
// An Anthropic image block looks like {"type":"image","source":{"type":"base64",...}}; "type":"image" appears only in image blocks within a request body.
// Uses bytes.Contains for zero-allocation substring detection instead of full deserialization, following the streaming-locate/text-replace forwarding-safety principle.
// body: the request body. Returns whether an image block is present.
func hasImage(body []byte) bool {
	return bytes.Contains(body, []byte(`"type":"image"`))
}

// hasWebSearch reports whether the request body carries an Anthropic server-side web_search tool (the upstream performs the search).
// Only "type":"web_search_YYYYMMDD" server-side tools are recognized; the client-side WebSearch tool is deliberately not recognized
// (Claude Code carries its definition in every request, so it can't distinguish a real intent to search and would misjudge every request as a search request).
// body: the request body. Returns whether a server-side web_search tool is present.
func hasWebSearch(body []byte) bool {
	return bytes.Contains(body, []byte(`"type":"web_search`))
}

// nonNullJSON reports whether an optional JSON field is present and not null.
func nonNullJSON(raw json.RawMessage) bool {
	return len(raw) > 0 && !bytes.Equal(bytes.TrimSpace(raw), []byte("null"))
}

// isStandaloneSearchRequest reports whether the client's own body is a standalone web-search request in the
// shape Grok Build sends for its search sub-agent: the tools list is non-empty and every entry is a hosted
// web_search variant, while the input is one fresh user query (a plain string or a one-item user message
// array) with no conversation history. The signature is structural because Grok's sub-request carries no
// marker text — its input is already the rewritten search query. Requiring the whole tool list to be hosted
// search keeps the known clients on the shared Responses port out of the match: Codex declares function tools
// in every turn, and Grok's main turn and title requests declare their own tool sets.
// body: the client's own request body, pre-translation (the Responses original on the shared port). Returns
// whether the body is a standalone search request.
func isStandaloneSearchRequest(body []byte) bool {
	if !bytes.Contains(body, []byte(`"web_search`)) || !bytes.Contains(body, []byte(`"input"`)) {
		return false
	}
	var req struct {
		Input json.RawMessage `json:"input"`
		Tools []struct {
			Type string `json:"type"`
		} `json:"tools"`
		PreviousResponseID json.RawMessage `json:"previous_response_id"`
		Conversation       json.RawMessage `json:"conversation"`
	}
	if json.Unmarshal(body, &req) != nil || len(req.Tools) == 0 {
		return false
	}
	// A client chaining server-side state (previous_response_id / conversation) carries history outside the
	// body, so its single new item is not a fresh standalone query.
	if nonNullJSON(req.PreviousResponseID) || nonNullJSON(req.Conversation) {
		return false
	}
	for _, tool := range req.Tools {
		if tool.Type != "web_search" && tool.Type != "web_search_preview" {
			return false
		}
	}
	raw := bytes.TrimSpace(req.Input)
	if len(raw) == 0 {
		return false
	}
	if raw[0] == '"' {
		var query string
		if json.Unmarshal(raw, &query) != nil {
			return false
		}
		return strings.TrimSpace(query) != ""
	}
	var items []struct {
		Type    string          `json:"type"`
		Role    string          `json:"role"`
		Content json.RawMessage `json:"content"`
	}
	if json.Unmarshal(raw, &items) != nil || len(items) != 1 || items[0].Role != "user" {
		return false
	}
	if t := items[0].Type; t != "" && t != "message" {
		return false
	}
	return strings.TrimSpace(messageText(items[0].Content)) != ""
}

// summaryLevelConfig returns the summary instruction injected into a standalone search sub-agent request
// (single-request mode: the searching upstream summarizes its own results within the same request).
// low=brief summary (default), mid=medium detail (key facts included), high=thorough (all data points/citations/context),
// max=high plus steps/methods/code/formulas reproduced verbatim.
// level: the configured summary level; query: the user's original question (search intent), carried into the instruction so the summary focuses on relevant content. Returns the instruction text.
func summaryLevelConfig(level, query string) string {
	// The instruction carries the user's original question (search intent): the summary focuses on question-relevant content while still covering each result's key information,
	// avoiding a brainless generic summary. An empty query degrades to a generic summary.
	q := strings.TrimSpace(query)
	if q == "" {
		q = "search"
	}
	// Search results often contain multiple dates/times ("today/latest/recent/now"); carrying the current date-time lets the model weight time-sensitive content correctly.
	now := time.Now().In(time.FixedZone("UTC+8", 8*60*60)).Format("2006-01-02 15:04")
	base := "Current date and time is " + now + " (UTC+8, Beijing time).\n" +
		"The user's original question (the search intent) is: \"%s\".\n" +
		"After performing the web search, %s IN ORDER. " +
		"While summarizing each result, pay special attention to and explicitly call out information that addresses or relates to the user's question above, but still cover the other key content of each result. " +
		"Format each as 'Result N: <summary>' where N starts at 1 and goes in order across all search results. " +
		"Do not answer the original question, just summarize each result."
	switch strings.ToLower(strings.TrimSpace(level)) {
	case "mid", "medium":
		return fmt.Sprintf(base, q, "write a medium-detail plaintext summary for EACH search result, including key facts and relevant data points")
	case "max", "full":
		// max: on top of high, steps/methods/code/formulas must be reproduced verbatim in full.
		return fmt.Sprintf(base, q, "write a detailed comprehensive plaintext summary for EACH search result, including all key facts, data points, direct quotes, dates, numbers, and relevant context; be thorough. When you encounter any steps, methods, code, or formulas, you MUST reproduce them completely and verbatim in full detail")
	case "high":
		return fmt.Sprintf(base, q, "write a detailed comprehensive plaintext summary for EACH search result, including all key facts, data points, direct quotes, dates, numbers, and relevant context; be thorough")
	default: // low / empty / unknown
		return fmt.Sprintf(base, q, "write a short plaintext summary for EACH search result")
	}
}

// searchSubagentMarker opens the final user message of Claude Code's marker shape (it spins one search sub-agent
// request off per web search): the request's only job is "Perform a web search for the query: ...", with a
// server-side web_search tool attached.
const searchSubagentMarker = "Perform a web search for the query"

// hasSearchSubagentMarker reports whether the request carries Claude Code's marker shape (one kind of standalone
// search sub-agent request): its final user message opens with the marker. The marker is plain prose, so a raw
// body scan would also hit every
// later request of a conversation that quotes it once (a source dump, a transcript, a pasted request body).
// body: the request body. Returns whether the final user message opens with the marker.
func hasSearchSubagentMarker(body []byte) bool {
	// The span search only succeeds when the raw literal contains the marker bytes (escaped marker letters read
	// as no marker), so this byte pre-filter is exact and keeps ordinary requests on the zero-allocation path.
	if !bytes.Contains(body, []byte(searchSubagentMarker)) {
		return false
	}
	_, _, ok := searchMarkerSpan(body)
	return ok
}

// compactionMarkers are the openings of the known client context-compaction prompts: Claude Code's current
// compact prompt, Claude Code's legacy compact prompt, Codex CLI's checkpoint compaction prompt, and Grok
// Build's summary prompt (the short-prompt harness's form opens with the <summary_request> tag).
var compactionMarkers = []string{
	"CRITICAL: Respond with TEXT ONLY",
	"Your task is to create a detailed summary of the conversation so far",
	"You are performing a CONTEXT CHECKPOINT COMPACTION",
	"Your task is to produce a faithful, concise summary of the conversation so far",
	"<summary_request>",
}

// Grok Build 2.0's agent-host compact lane (xai-grok-agent-host.cjs, `buildSummarizationPrompt`): the
// summarizer instruction is the request's own leading system item (SUMMARIZATION_SYSTEM_PROMPT) and the
// conversation, rendered as a "role: text" transcript, ends with a closing <summarization_request> tag. Both
// halves are judged structurally: a session that merely discussed this prompt carries the client's own
// system item first, so history text can never satisfy the leading-system half.
const (
	compactionSideCallSystem = "You are an intelligent assistant, tasked with summarizing the following conversation"
	compactionSideCallClose  = "</summarization_request>"
)

// isCompactionRequest reports whether the request is a known client context-compaction prompt. The prompt's
// opening counts only where the client puts it: the opening of the final user turn (Claude Code, Codex CLI,
// Grok Build 1.x), or — for Grok Build 2.0's side call — the request's own leading system item plus a final
// user turn closing with the tag. Once a conversation has been compacted, its history (and any file dump or
// summary inside it) can quote these prompts verbatim, so a whole-body scan would flag every later request.
func isCompactionRequest(body []byte) bool {
	// Grok Build 2.0's side call carries its instruction outside the final user turn, so the opening-marker
	// rule below never matches it. The leading system item plus the trailing closing tag pin it, and a
	// conversation that quotes the block satisfies neither.
	if bytes.Contains(body, []byte("tasked with summarizing the following conversation")) &&
		strings.HasPrefix(firstSystemItemText(body), compactionSideCallSystem) &&
		strings.HasSuffix(strings.TrimSpace(lastUserMessageText(body)), compactionSideCallClose) {
		return true
	}
	// Same pre-filter principle as the search marker: the prompts are plain ASCII, so a body whose raw bytes lack
	// every prompt keeps the zero-allocation fast path. A client escaping the prompt's letters would read as no
	// compaction, the conservative stance markerInString takes for the search marker.
	found := false
	for _, marker := range compactionMarkers {
		if bytes.Contains(body, []byte(marker)) {
			found = true
			break
		}
	}
	if !found {
		return false
	}
	text := strings.TrimSpace(lastUserMessageText(body))
	for _, marker := range compactionMarkers {
		if strings.HasPrefix(text, marker) {
			return true
		}
	}
	return false
}

// titleRefreshMarker is the exact opening of Grok Build 1.x's title-refresh prompt: the client replays the
// whole conversation without the tools list and appends this system-reminder as the final user turn,
// asking for a plain-text session title. Only that final turn is judged, so the same words merely
// quoted in history (or in a tool description) don't count.
const titleRefreshMarker = "<system-reminder>Generate a session title for the conversation above"

// Grok Build 2.0's agent-host titles through two dedicated side calls (session_summary.rs, and the agent-host's
// SESSION_TITLE_SYSTEM / TITLE_REFRESH_SYSTEM): a first-prompt title whose system is "You are tasked with
// generating the session title." and whose sole user turn is <user_query>..., and a whole-conversation refresh
// whose system names <conversation> and whose sole user turn is that tag. Neither replays the conversation.
const (
	titleFirstPromptSystem  = "You are tasked with generating the session title."
	titleConversationSystem = "Generate a session title for the conversation in <conversation>"
)

// isTitleRefreshRequest reports whether the request is one of Grok Build's title side calls: the 1.x
// whole-conversation replay, or 2.0's first-prompt / whole-conversation side calls. Mirrors
// isCompactionRequest: byte pre-filters keep ordinary requests on the zero-allocation path, then the client's
// own placement decides. 2.0's calls are judged on the request's leading system item, never on a body-wide
// search: a main turn's final user message is itself wrapped in <user_query>, and its history can quote either
// system prompt verbatim, so a looser rule flags every turn of a session that once discussed them.
func isTitleRefreshRequest(body []byte) bool {
	firstPrompt := bytes.Contains(body, []byte(titleFirstPromptSystem))
	conversation := bytes.Contains(body, []byte(titleConversationSystem))
	if firstPrompt || conversation {
		system := firstSystemItemText(body)
		if firstPrompt && strings.HasPrefix(system, titleFirstPromptSystem) &&
			strings.HasPrefix(strings.TrimSpace(lastUserMessageText(body)), "<user_query>") {
			return true
		}
		if conversation && strings.HasPrefix(system, titleConversationSystem) &&
			strings.HasPrefix(strings.TrimSpace(lastUserMessageText(body)), "<conversation>") {
			return true
		}
	}
	return isLegacyTitleRefreshRequest(body)
}

// isLegacyTitleRefreshRequest reports Grok Build 1.x's refresh alone: the whole conversation replayed as the
// prompt with the tools list dropped. Only that shape diverges from the parent chain at token 0, so only it
// takes the fixGrokTitleToolsMiss restore; 2.0's side calls carry their own tools or none by design.
func isLegacyTitleRefreshRequest(body []byte) bool {
	if !bytes.Contains(body, []byte(titleRefreshMarker)) {
		return false
	}
	return strings.HasPrefix(strings.TrimSpace(lastUserMessageText(body)), titleRefreshMarker)
}

// firstSystemItemText returns the text of the request's leading item when it is a system message. Grok
// Build's 2.0 side calls are the only requests that open with their own small system prompt; a main turn
// opens with the client's own harness prompt, so this separates a side call from a conversation that only
// quotes one of its prompts in history.
func firstSystemItemText(body []byte) string {
	var req struct {
		Messages []chatMessage   `json:"messages"`
		Input    json.RawMessage `json:"input"`
	}
	if json.Unmarshal(body, &req) != nil {
		return ""
	}
	items := req.Messages
	if len(items) == 0 && len(req.Input) > 0 {
		if json.Unmarshal(req.Input, &items) != nil {
			return ""
		}
	}
	if len(items) == 0 || items[0].Role != "system" {
		return ""
	}
	return strings.TrimSpace(messageText(items[0].Content))
}

// reqShape classifies a recorded body's protocol shape for the tools splice: the responses-raw
// passthrough stores the client's Responses original (Responses tool objects), every other lane
// (native Anthropic port, translated Responses, Chat Completions) stores Anthropic-format bodies.
func reqShape(translated string) string {
	if translated == translate.TranslatedResponsesRaw {
		return "responses"
	}
	return "anthropic"
}

// restoreTitleTools re-inserts the tools block of a title refresh's lineage parent into the refresh
// body. Grok Build's refresh replays the conversation WITHOUT the tools list, so the rendered prompt
// (tools -> system -> messages) diverges from the main chain's cached prefix at token 0 and the whole
// history is billed at full price again. Copying the parent's tools value verbatim restores the prefix
// match (measured: parent turn 99.8% cached vs refresh 1.3%). A body that already carries tools keeps
// them — nothing to restore, and a parent recorded on the other protocol lane (Responses tools vs
// Anthropic tools) must not be spliced in. Returns the rewritten body, the tool count, whether an
// injection happened, and on failure the reason for the log ("" on success); on any doubt the original
// body comes back untouched.
func restoreTitleTools(body []byte, parentID uint64, refreshTranslated string) ([]byte, int, bool, string) {
	spans, ok := jsonutil.LocateTopFields(body)
	if !ok {
		return body, 0, false, "refresh body unparsable"
	}
	for _, s := range spans {
		if s.Name == "tools" {
			return body, 0, false, "refresh already carries tools"
		}
	}
	parent, parentTranslated := recorder.FindReqBody(parentID)
	if len(parent) == 0 {
		return body, 0, false, "parent body not recorded"
	}
	if reqShape(parentTranslated) != reqShape(refreshTranslated) {
		return body, 0, false, "parent recorded on the other protocol lane"
	}
	pspans, ok := jsonutil.LocateTopFields(parent)
	if !ok {
		return body, 0, false, "parent body unparsable"
	}
	var tools []byte
	for _, s := range pspans {
		if s.Name == "tools" {
			tools = parent[s.ValStart:s.ValEnd]
			break
		}
	}
	var arr []json.RawMessage
	if json.Unmarshal(tools, &arr) != nil || len(arr) == 0 {
		return body, 0, false, "parent has no usable tools"
	}
	out, ok := jsonutil.SetTopLevelJSONValue(body, "tools", tools)
	if !ok {
		return body, 0, false, "splice failed"
	}
	return out, len(arr), true, ""
}

// chatMessage is one entry of an Anthropic messages array or a Responses input array.
type chatMessage struct {
	Role    string          `json:"role"`
	Content json.RawMessage `json:"content"`
}

// lastUserMessageText returns the text of the last user-role message, flattened by messageText.
func lastUserMessageText(body []byte) string {
	return messageText(finalUserMessageContent(body))
}

// finalUserMessageContent returns the raw content value of the last user-role message: the Anthropic messages
// array first, then the Responses input (a plain string input is a user turn by itself). Non-text blocks
// contribute nothing to the flattened text. Nil when no user message exists or the body is not JSON.
func finalUserMessageContent(body []byte) json.RawMessage {
	var req struct {
		Messages []chatMessage   `json:"messages"`
		Input    json.RawMessage `json:"input"`
	}
	if json.Unmarshal(body, &req) != nil {
		return nil
	}
	items := req.Messages
	if len(items) == 0 && len(req.Input) > 0 {
		var s string
		if json.Unmarshal(req.Input, &s) == nil {
			return req.Input
		}
		if json.Unmarshal(req.Input, &items) != nil {
			return nil
		}
	}
	for i := len(items) - 1; i >= 0; i-- {
		if items[i].Role == "user" {
			return items[i].Content
		}
	}
	return nil
}

// messageText flattens a message content: a plain string, or an array of blocks whose "text" fields are joined.
func messageText(raw json.RawMessage) string {
	if len(raw) == 0 {
		return ""
	}
	var s string
	if json.Unmarshal(raw, &s) == nil {
		return s
	}
	var blocks []struct {
		Text string `json:"text"`
	}
	if json.Unmarshal(raw, &blocks) != nil {
		return ""
	}
	parts := make([]string, 0, len(blocks))
	for _, b := range blocks {
		parts = append(parts, b.Text)
	}
	return strings.Join(parts, "\n")
}

// searchMarkerSpan locates the marker that opens the request's final user message: the marker's absolute
// offset in body and the offset of the closing quote of the JSON string holding it.
// body: the request body. Returns (markerAt, strEnd, ok); ok=false means no standalone-search marker.
func searchMarkerSpan(body []byte) (markerAt, strEnd int, ok bool) {
	strRaw, at, end, ok := markerInContent(finalUserMessageContent(body))
	if !ok {
		return 0, 0, false
	}
	// The marker sits in the final user-role message, the last user message of the array. The bodies these clients
	// send serialize it last, so its content literal's last occurrence in the body is the one to read and edit.
	// A body that echoes the exact literal in a field serialized after it would anchor on that copy instead.
	base := bytes.LastIndex(body, strRaw)
	if base < 0 {
		return 0, 0, false
	}
	return base + at, base + end, true
}

// markerInContent locates the marker in one message content value: a plain JSON string, or a block array
// whose first non-blank text block opens with it (that block opens the messageText-flattened text too).
// Returns the raw JSON string literal holding the marker and the marker/closing-quote offsets relative to it.
func markerInContent(content json.RawMessage) (strRaw json.RawMessage, markerAt, strEnd int, ok bool) {
	if len(content) == 0 {
		return nil, 0, 0, false
	}
	if content[0] == '"' {
		return markerInString(content)
	}
	var blocks []struct {
		Text json.RawMessage `json:"text"`
	}
	if json.Unmarshal(content, &blocks) != nil {
		return nil, 0, 0, false
	}
	for _, b := range blocks {
		var s string
		if len(b.Text) == 0 || json.Unmarshal(b.Text, &s) != nil {
			continue
		}
		if strings.TrimSpace(s) == "" {
			continue // Blank blocks contribute nothing to the flattened text
		}
		return markerInString(b.Text)
	}
	return nil, 0, 0, false
}

// markerInString reports whether a JSON string literal opens with the marker (leading whitespace allowed),
// returning the literal and the marker/closing-quote offsets relative to it. A client that escapes the
// marker's letters reads as no marker: conservative, nothing gets injected.
func markerInString(raw json.RawMessage) (strRaw json.RawMessage, markerAt, strEnd int, ok bool) {
	if len(raw) < 2 || raw[0] != '"' || raw[len(raw)-1] != '"' {
		return nil, 0, 0, false
	}
	var s string
	if json.Unmarshal(raw, &s) != nil || !strings.HasPrefix(strings.TrimSpace(s), searchSubagentMarker) {
		return nil, 0, 0, false
	}
	at := bytes.Index(raw[1:len(raw)-1], []byte(searchSubagentMarker))
	if at < 0 {
		return nil, 0, 0, false
	}
	return raw, 1 + at, len(raw) - 1, true
}

// searchMarkerQuery extracts the search intent: the text after the marker inside the same JSON string
// (a leading colon is stripped, JSON escapes decoded). Returns "" when no marker is present or decoding fails.
// body: the request body. Returns the query text (may be empty).
func searchMarkerQuery(body []byte) string {
	at, end, ok := searchMarkerSpan(body)
	if !ok {
		return ""
	}
	raw := body[at+len(searchSubagentMarker) : end]
	// raw contains no unescaped quote by construction, so wrapping it in quotes and unmarshalling decodes the escapes.
	var q string
	if err := json.Unmarshal([]byte(`"`+string(raw)+`"`), &q); err != nil {
		return ""
	}
	q = strings.TrimSpace(q)
	q = strings.TrimPrefix(q, ":")
	return strings.TrimSpace(q)
}

// injectAfterMarker appends the instruction to the JSON string holding the search sub-agent marker (pure byte
// surgery: the JSON-escaped instruction lands before the string's closing quote; every other byte is
// preserved; content in string or block-array form alike).
// body: the request body; instruction: the summary instruction to append. Returns (newBody, ok).
func injectAfterMarker(body []byte, instruction string) ([]byte, bool) {
	_, end, ok := searchMarkerSpan(body)
	if !ok {
		return body, false
	}
	esc, err := json.Marshal("\n\n" + instruction) // A JSON string literal; the insertion lands inside the existing string, so the quotes are stripped.
	if err != nil {
		return body, false
	}
	ins := esc[1 : len(esc)-1]
	out := make([]byte, 0, len(body)+len(ins))
	out = append(out, body[:end]...)
	out = append(out, ins...)
	out = append(out, body[end:]...)
	return out, true
}

// rewriteSearchThinking rewrites a standalone search sub-agent request's thinking per claudeSearchThinking,
// convertOff2Low-style: whatever shape the request carried, the upstream gets the configured level in the
// adaptive shape — "off" forces {"type":"disabled"} (output_config dropped, sampling knobs kept);
// low/mid/high/max set {"type":"adaptive"} + output_config {"effort":low|medium|high|max} (mid=medium),
// deleting temperature/top_p (thinking-on forbids sampling knobs, same rule as translate.MaybeUpgradeOffToLow). The
// response side lives with the caller: when the client never asked for thinking it flags stripThinking so the
// returning thinking blocks are stripped and the client keeps seeing a thinking-off response. All edits are
// positional via jsonutil.SetTopLevelJSONValue.
// body: the request body; level: the effective level. Returns (newBody, applied, rewritten), where applied is the
// effort word the rewritten body carries upstream ("off" when thinking was disabled) and "" when nothing applied.
func rewriteSearchThinking(body []byte, level string) ([]byte, string, bool) {
	if level == "" {
		return body, "", false
	}
	if level == "off" {
		nb, ok := jsonutil.SetTopLevelJSONValue(body, "thinking", []byte(`{"type":"disabled"}`))
		if !ok {
			return body, "", false
		}
		nb, _ = jsonutil.SetTopLevelJSONValue(nb, "output_config", nil)
		return nb, "off", true
	}
	if level == "mid" { // The user-facing enum says mid; the effort tables say medium.
		level = "medium"
	}
	effort := translate.CodexEffortToAnthropic(level)
	if effort == "" {
		return body, "", false // Unknown level (config validation should have caught it): leave the body alone
	}
	nb, ok := jsonutil.SetTopLevelJSONValue(body, "thinking", []byte(`{"type":"adaptive"}`))
	if !ok {
		return body, "", false
	}
	nb, _ = jsonutil.SetTopLevelJSONValue(nb, "output_config", []byte(fmt.Sprintf(`{"effort":%q}`, effort)))
	nb, _ = jsonutil.SetTopLevelJSONValue(nb, "temperature", nil) // Thinking-on forbids sampling knobs upstream-side
	nb, _ = jsonutil.SetTopLevelJSONValue(nb, "top_p", nil)
	return nb, effort, true
}

// locateResponseModel locates the model field one SSE data line carries, per wire protocol: Chat Completions
// chunks carry a top-level "model"; Anthropic message_start nests it under "message"; Responses events under
// "response". Only these structural positions count — a "model" string echoed inside streamed content
// (tool-call argument deltas writing agent configs) must not be mistaken for the field.
// payload: the JSON bytes after "data:". Returns value, start/end (relative to payload), ok.
func locateResponseModel(payload []byte) (value string, start, end int, ok bool) {
	spans, ok := jsonutil.LocateTopFields(payload)
	if !ok {
		return "", 0, 0, false
	}
	for _, s := range spans {
		switch s.Name {
		case "model":
			return modelInSpan(payload, s)
		case "message", "response":
			obj := payload[s.ValStart:s.ValEnd]
			if len(obj) >= 2 && obj[0] == '{' {
				if v, a, b, ok := locateModel(obj); ok {
					return v, s.ValStart + a, s.ValStart + b, true
				}
			}
		}
	}
	return "", 0, 0, false
}

// rewriteResponseModel rewrites the "model" field value in SSE data: lines back to origModel.
// It doesn't rely on the model name the upstream actually returned (which may differ from the targetModel written in the request); the protocol's model position (top-level chunk model, message.model, response.model) is rewritten.
// Non-data: lines are returned unchanged, as are lines where no model field is located or the value already equals origModel.
// Returns (rewritten line, model value actually returned by the upstream, whether a rewrite happened).
func rewriteResponseModel(line []byte, origModel string) ([]byte, string, bool) {
	prefix := []byte("data:")
	if !bytes.HasPrefix(line, prefix) {
		return line, "", false
	}
	jsonStart := len(prefix)
	for jsonStart < len(line) && (line[jsonStart] == ' ' || line[jsonStart] == '\t') {
		jsonStart++
	}
	curModel, start, end, ok := locateResponseModel(line[jsonStart:])
	if !ok || curModel == origModel {
		return line, "", false
	}
	out := make([]byte, 0, len(line)-(end-start)+len(origModel))
	out = append(out, line[:jsonStart]...)
	out = append(out, line[jsonStart:jsonStart+start]...)
	out = append(out, origModel...)
	out = append(out, line[jsonStart+end:]...)
	return out, curModel, true
}

// responsesAPIPath computes the join path for native passthrough: url_response_api may hold a base (…/coding),
// one with /v1, or a full …/v1/responses; only the missing difference is appended, never doubled. Used with upstream+upPath in the handler.
func responsesAPIPath(base string) string {
	b := strings.TrimRight(base, "/")
	if strings.HasSuffix(b, "/v1/responses") {
		return ""
	}
	if strings.HasSuffix(b, "/v1") {
		return "/responses"
	}
	return "/v1/responses"
}
