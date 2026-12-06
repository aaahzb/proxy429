package translate

// off2low.go: the Anthropic native-port half of convertOff2Low ("all"). An explicit downstream thinking-off is quietly
// sent upstream as low thinking (MaybeUpgradeOffToLow), and the response's thinking blocks are stripped on the way back
// (ThinkingStripper) so the client stays unaware — it asked for thinking off and sees a thinking-off response.
// The translation-port half lives in responses.go (responsesToAnthropicTriple + the anthToRespStream/translatingWriter strip wiring).

import (
	"bytes"
	"encoding/json"
	"fmt"
	"proxy429/internal/jsonutil"
	"strconv"
	"strings"
)

// lowBudgetFloor is the Anthropic API's minimum budget_tokens; the budget counts inside max_tokens, so a budget
// model needs max_tokens > 1024 to think at all. lowThinkingBudget refuses below it; the classifier-low path
// (floorBump in MaybeUpgradeOffToLow) instead raises max_tokens by exactly this much, the client's answer room
// riding on top untouched.
const lowBudgetFloor = 1024

// lowThinkingBudget computes budget_tokens for a quiet low upgrade: 2048 capped at max_tokens/2;
// ok=false when even the 1024 floor doesn't fit (the caller keeps thinking off — or, on the classifier-low
// path, raises max_tokens by the floor and upgrades anyway). maxTokens<=0 (field absent or unparseable)
// means no ceiling. Shared by the translation port (upgradeNoneToLow) and the native port
// (MaybeUpgradeOffToLow) so both ports pick the same shape.
func lowThinkingBudget(maxTokens int64) (budget int64, ok bool) {
	b := EffortToThinkingBudget("low")
	if maxTokens > 0 {
		if ceiling := maxTokens / 2; b > ceiling {
			b = ceiling
		}
	}
	if b < lowBudgetFloor {
		return 0, false
	}
	return b, true
}

// MaybeUpgradeOffToLow rewrites an explicit downstream thinking-off into low thinking (native port, convertOff2Low:"all").
// Detection: the thinking value contains "disabled", or thinking is absent and reasoning_effort carries an explicit off
// word (none/off/disabled). A request carrying no explicit off signal passes through untouched.
// Shape: adaptive-class targets get thinking:{"type":"adaptive"}+output_config:{"effort":"low"}; budget-class targets get
// thinking:{"type":"enabled","budget_tokens":N} from lowThinkingBudget — when the 1024 floor doesn't fit, the upgrade is
// abandoned (abandoned=true, body untouched, the caller logs and stays off), UNLESS floorBump is on (the classifier-lane
// paths; plain convertOff2Low passes false): then max_tokens is raised by exactly lowBudgetFloor upstream-side and the
// budget is the floor itself (the half-max cap would clamp below it, so it does not apply to a bumped request; the
// client's answer room rides on top untouched and never sees the raised cap). Adaptive-class targets get the same raise
// under the same <2*floor size threshold so low thinking can't starve the answer.
// thinkStyle is the route-declared thinking shape (routes[].thinking after lazyApply: "adaptive" / "budget" / "auto" /
// ""), mirroring the translation port's parameter of the same name so both ports pick the same shape for the same target:
// "adaptive"/"budget" override the model-name lookup; ""/"auto" keep it. The classifier lane passes it so a route that
// declared adaptive (the usual way to describe an adaptive-class target) is served adaptive here too, instead of the
// budget shape a lookup against a non-antthropic target model would otherwise pick — budget spends answer space, and an
// upstream that ignores budget_tokens spends all of it on thinking, leaving an empty verdict.
// bumped reports the raise.
// On upgrade: reasoning deleted, reasoning_effort set to "low" (set or appended — belt-and-braces for
// OpenAI-vocabulary upstreams, mirroring the classifier rewrite's "none"), temperature/top_p deleted
// (thinking-on forbids sampling knobs, same rule as the translation port). All edits go through
// jsonutil.SetTopLevelJSONValue: positional, every other field's bytes and order preserved.
// Returns (newBody, upgraded, abandoned, bumped); newBody is the original body when upgraded=false.
func MaybeUpgradeOffToLow(body []byte, effModel, thinkStyle string, floorBump bool) (newBody []byte, upgraded, abandoned, bumped bool) {
	spans, ok := jsonutil.LocateTopFields(body)
	if !ok {
		return body, false, false, false
	}
	var thinkVal, effortVal []byte
	var maxTokens int64
	for _, s := range spans {
		switch s.Name {
		case "thinking":
			thinkVal = body[s.ValStart:s.ValEnd]
		case "reasoning_effort":
			effortVal = body[s.ValStart:s.ValEnd]
		case "max_tokens":
			mt, _ := strconv.ParseInt(strings.TrimSpace(string(body[s.ValStart:s.ValEnd])), 10, 64)
			maxTokens = mt // Unparseable = no ceiling (the request is broken anyway; the upstream will complain)
		}
	}
	// Explicit-off detection: thinking disabled, or (thinking absent) reasoning_effort carrying an off word.
	explicitOff := false
	if len(thinkVal) > 0 {
		explicitOff = bytes.Contains(thinkVal, []byte(`"disabled"`))
	} else if len(effortVal) > 0 {
		explicitOff = reasoningExplicitlyDisabled(strings.Trim(string(effortVal), `"`))
	}
	if !explicitOff {
		return body, false, false, false
	}
	var thinkingJSON, outputConfigJSON []byte
	var raisedMaxTokens int64
	adaptiveShape := usesAdaptiveThinking(effModel)
	switch thinkStyle {
	case "adaptive":
		adaptiveShape = true
	case "budget":
		adaptiveShape = false
	}
	if adaptiveShape {
		thinkingJSON = []byte(`{"type":"adaptive"}`)
		outputConfigJSON = []byte(`{"effort":"low"}`)
		// No budget floor on this shape, but a tiny max_tokens would let even low thinking starve the answer:
		// the classifier-low path raises it by the floor, same size threshold as the budget branch.
		if floorBump && maxTokens > 0 && maxTokens < 2*lowBudgetFloor {
			raisedMaxTokens = maxTokens + lowBudgetFloor
		}
	} else {
		b, ok := lowThinkingBudget(maxTokens)
		if !ok {
			if !floorBump {
				return body, false, true, false
			}
			// Classifier-low path (guardian requests arrive with max_tokens as small as 64): raise max_tokens
			// by the floor instead of abandoning; budget = the floor itself, answer room untouched on top.
			b = lowBudgetFloor
			raisedMaxTokens = maxTokens + lowBudgetFloor
		}
		thinkingJSON = []byte(fmt.Sprintf(`{"type":"enabled","budget_tokens":%d}`, b))
	}
	nb, ok := jsonutil.SetTopLevelJSONValue(body, "thinking", thinkingJSON)
	if !ok {
		return body, false, false, false
	}
	if raisedMaxTokens > 0 {
		nb, _ = jsonutil.SetTopLevelJSONValue(nb, "max_tokens", []byte(strconv.FormatInt(raisedMaxTokens, 10)))
	}
	if outputConfigJSON != nil {
		nb, _ = jsonutil.SetTopLevelJSONValue(nb, "output_config", outputConfigJSON)
	} else {
		nb, _ = jsonutil.SetTopLevelJSONValue(nb, "output_config", nil) // Budget shape: a stale output_config would contradict the budget form
	}
	nb, _ = jsonutil.SetTopLevelJSONValue(nb, "reasoning_effort", []byte(`"low"`))
	nb, _ = jsonutil.SetTopLevelJSONValue(nb, "reasoning", nil)   // Responses-vocabulary field: gone
	nb, _ = jsonutil.SetTopLevelJSONValue(nb, "temperature", nil) // Thinking-on forbids sampling knobs upstream-side
	nb, _ = jsonutil.SetTopLevelJSONValue(nb, "top_p", nil)
	return nb, true, false, raisedMaxTokens > 0
}

// ThinkingStripper removes thinking/redacted_thinking blocks from an Anthropic response (the response half of a
// convertOff2Low off->low upgrade: the upstream thought at low; the client asked for thinking off and must see exactly that).
// Two modes, picked from the response Content-Type:
//   - SSE (text/event-stream): line-wise. content_block_start/delta/stop events of thinking blocks are dropped (their
//     thinking_delta/signature_delta vanish with them); kept blocks get their index renumbered gapless from 0 so the
//     client sees a well-formed stream. All other lines (event: lines, message_*, ping, usage) pass through untouched —
//     until the first drop happens, the whole stream is byte-exact; afterwards only the renumbered content_block_* data
//     lines are re-marshaled (their key order inside that one event may change; semantics unchanged).
//   - JSON (anything else): the whole body is buffered and stripped at flush (content[] filtered); malformed JSON
//     passes through byte-identical.
type ThinkingStripper struct {
	SSE      bool         // text/event-stream body: line-wise stripping (false: whole-document JSON mode)
	pending  []byte       // SSE: an unterminated partial line carried over to the next chunk
	dropped  map[int]bool // SSE: indexes of stripped thinking blocks
	renum    map[int]int  // SSE: kept blocks, old index -> new index
	nextNew  int          // SSE: next new index to assign
	buf      []byte       // JSON: whole-body accumulation
	Stripped int          // Thinking blocks removed (for the log line at stream end)
}

// NewThinkingStripper picks the mode from the response Content-Type.
func NewThinkingStripper(contentType string) *ThinkingStripper {
	return &ThinkingStripper{
		SSE:     strings.Contains(contentType, "text/event-stream"),
		dropped: map[int]bool{},
		renum:   map[int]int{},
	}
}

// Feed consumes one chunk and returns the bytes safe to write downstream right now (nil = fully buffered for now).
func (s *ThinkingStripper) Feed(data []byte) []byte {
	if !s.SSE {
		s.buf = append(s.buf, data...)
		return nil
	}
	chunk := make([]byte, 0, len(s.pending)+len(data))
	chunk = append(chunk, s.pending...)
	chunk = append(chunk, data...)
	s.pending = nil
	last := bytes.LastIndexByte(chunk, '\n')
	if last < 0 {
		s.pending = chunk
		return nil
	}
	if tail := chunk[last+1:]; len(tail) > 0 {
		s.pending = append([]byte(nil), tail...)
	}
	var out bytes.Buffer
	full := chunk[:last+1] // Complete lines only, newline included
	for len(full) > 0 {
		nl := bytes.IndexByte(full, '\n')
		if kept := s.feedLine(full[:nl+1]); kept != nil {
			out.Write(kept)
		}
		full = full[nl+1:]
	}
	return out.Bytes()
}

// feedLine processes one complete SSE line (newline included); nil return = the line is dropped.
func (s *ThinkingStripper) feedLine(line []byte) []byte {
	// Cheap filter: only data: lines of the three content_block_* event types can carry a block index worth rewriting.
	if !bytes.HasPrefix(line, []byte("data:")) || !bytes.Contains(line, []byte("content_block_")) {
		return line
	}
	var ev struct {
		Type         string `json:"type"`
		Index        *int   `json:"index"`
		ContentBlock struct {
			Type string `json:"type"`
		} `json:"content_block"`
	}
	if err := json.Unmarshal(bytes.TrimSpace(line[len("data:"):]), &ev); err != nil {
		return line // Unparseable data line: pass through untouched
	}
	switch ev.Type {
	case "content_block_start":
		if ev.Index == nil {
			return line
		}
		idx := *ev.Index
		if ev.ContentBlock.Type == "thinking" || ev.ContentBlock.Type == "redacted_thinking" {
			s.dropped[idx] = true
			s.Stripped++
			return nil // The block's start vanishes; its delta/stop lines drop on the dropped mark
		}
		s.renum[idx] = s.nextNew
		s.nextNew++
		if s.renum[idx] == idx {
			return line // Index unchanged (nothing dropped before it): byte-exact
		}
		return rewriteBlockIndex(line, s.renum[idx])
	case "content_block_delta", "content_block_stop":
		if ev.Index == nil {
			return line
		}
		idx := *ev.Index
		if s.dropped[idx] {
			return nil
		}
		if newIdx, ok := s.renum[idx]; ok && newIdx != idx {
			return rewriteBlockIndex(line, newIdx)
		}
		return line
	}
	return line
}

// rewriteBlockIndex returns the data: line with its top-level "index" field set to newIdx (re-marshaled — only ever
// called on a line whose JSON just parsed). Returns the original line on any surprise.
func rewriteBlockIndex(line []byte, newIdx int) []byte {
	hasNL := bytes.HasSuffix(line, []byte("\n"))
	trimmed := bytes.TrimRight(line, "\r\n")
	var obj map[string]interface{}
	if err := json.Unmarshal(trimmed[len("data:"):], &obj); err != nil {
		return line
	}
	obj["index"] = newIdx
	nb, err := json.Marshal(obj)
	if err != nil {
		return line
	}
	out := make([]byte, 0, len(nb)+8)
	out = append(out, []byte("data: ")...)
	out = append(out, nb...)
	if hasNL {
		out = append(out, '\n')
	}
	return out
}

// Flush returns what the stripper still holds at stream end: SSE mode yields the unterminated tail as-is;
// JSON mode strips the buffered document (malformed JSON passes through byte-identical).
func (s *ThinkingStripper) Flush() []byte {
	if s.SSE {
		return s.pending
	}
	if len(s.buf) == 0 {
		return nil
	}
	var obj map[string]interface{}
	if err := json.Unmarshal(s.buf, &obj); err != nil {
		return s.buf
	}
	arr, ok := obj["content"].([]interface{})
	if !ok {
		return s.buf
	}
	kept := make([]interface{}, 0, len(arr))
	for _, b := range arr {
		if m, ok := b.(map[string]interface{}); ok {
			if t, _ := m["type"].(string); t == "thinking" || t == "redacted_thinking" {
				s.Stripped++
				continue
			}
		}
		kept = append(kept, b)
	}
	if s.Stripped == 0 {
		return s.buf // Nothing stripped: byte-exact passthrough
	}
	obj["content"] = kept
	nb, err := json.Marshal(obj)
	if err != nil {
		return s.buf
	}
	return nb
}
