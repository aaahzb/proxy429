package translate

// responses_stream.go — real-time Anthropic Messages SSE → OpenAI Responses SSE translation.
// Mirrors cc-switch streaming_codex_anthropic.rs's state machine and codex_responses_sse.rs's event
// shapes, plus the Responses API's per-event sequence_number (cc-switch never sends it; strict clients
// require it, so a future "re-align with cc-switch" must not drop it).
//
// The translating ResponseWriter sits between the new listener-port handler and the main handler: the main pipeline writes
// Anthropic SSE (or JSON/error bodies on anomalies) into it; here it's parsed block by block and transcribed live per the Responses event lifecycle
// (client stream:true) or collected and assembled into a one-shot JSON (stream:false).

import (
	"bytes"
	"encoding/json"
	"fmt"
	"log"
	"net/http"
	"proxy429/internal/jsonutil"
	"strings"
)

// ---- Responses SSE event construction (shapes mirror cc-switch codex_responses_sse.rs) ----

func respSSEEvent(event string, data map[string]interface{}) string {
	b, _ := json.Marshal(data)
	return "event: " + event + "\ndata: " + string(b) + "\n\n"
}

// event formats one SSE block and stamps its sequence_number. The Responses API numbers every
// streamed event from 0, +1 per event, and strict clients deserialize it as required (Grok
// CLI/pager's Rust serde hard-fails without it). Every synthesized event passes through here,
// including the backfilled one-shot path.
func (s *anthToRespStream) event(event string, data map[string]interface{}) string {
	data["sequence_number"] = s.seq
	s.seq++
	return respSSEEvent(event, data)
}

func (s *anthToRespStream) outputItemAdded(outputIndex int, item map[string]interface{}) string {
	return s.event("response.output_item.added", map[string]interface{}{
		"type": "response.output_item.added", "output_index": outputIndex, "item": item,
	})
}

func (s *anthToRespStream) outputItemDone(outputIndex int, item map[string]interface{}) string {
	return s.event("response.output_item.done", map[string]interface{}{
		"type": "response.output_item.done", "output_index": outputIndex, "item": item,
	})
}

func respMessageItem(itemID, status, text string, annotations []interface{}) map[string]interface{} {
	if annotations == nil {
		annotations = []interface{}{}
	}
	content := []interface{}{}
	if status == "completed" {
		content = []interface{}{map[string]interface{}{
			"type": "output_text", "text": text, "annotations": annotations,
		}}
	}
	return map[string]interface{}{
		"id": itemID, "type": "message", "status": status, "role": "assistant", "content": content,
	}
}

func respReasoningItem(itemID, text, encrypted string) map[string]interface{} {
	summary := []interface{}{}
	if text != "" {
		summary = []interface{}{map[string]interface{}{"type": "summary_text", "text": text}}
	}
	item := map[string]interface{}{"id": itemID, "type": "reasoning", "summary": summary}
	if encrypted != "" {
		item["encrypted_content"] = encrypted
	}
	return item
}

// ---- State machine ----

// blockKind content-block category.
type blockKind int

const (
	bkText blockKind = iota
	bkThinking
	bkRedactedThinking
	bkToolUse
	bkSearchUse   // server_tool_use: the query may arrive via input_json_delta (Kimi often sends only id/name in the field), so the item ships only after stop completes it
	bkInstantDone // web_search_tool_result and unknown blocks: complete at start; add+done already sent
	bkDropped     // convertOff2Low stripped thinking block: a placeholder keeps index alignment; no events, no items
)

type blockState struct {
	kind        blockKind
	outputIndex int
	itemID      string
	callID      string
	name        string
	accum       string                 // text/thinking/input_json accumulation
	signature   string                 // signature_delta accumulation
	startInput  string                 // content_block_start's own tool_use input (fallback when no delta arrives)
	searchBlk   map[string]interface{} // server_tool_use block original text (item shipped + envelope paired after stop completes input)
	heldText    bool                   // text block pending a Kimi empty-search-preamble decision: deltas held back until the verdict
	rawText     string                 // text block input while heldText is pending (search-echo verdict needs the whole run)
	dsml        *dsmlScanner           // text block's DSML tool-call splitter (see dsml.go)
	textStarted bool                   // the current output message item's added/content_part.added events were sent
}

// anthToRespStream translates an Anthropic SSE event stream into a Responses SSE event stream.
// When emit is nil (client stream:false) it only maintains internal state and assembles the JSON with buildFinalResponse at the end.
// reg is the request-side tool registry: tool_use blocks recover their custom/namespace/tool_search identities from it.
type anthToRespStream struct {
	emit             func(string)
	model            string
	reg              *toolRegistry
	responseID       string
	responseStarted  bool
	completed        bool
	nextOutputIndex  int
	blocks           map[int]*blockState
	items            []map[string]interface{} // Completed output items (in completion order)
	usage            map[string]interface{}
	stopReason       string
	triple           *SearchTriple          // Search-envelope attribution triple (injected by translatingWriter after routing is settled; nil = no envelopes)
	lastSearchUse    map[string]interface{} // The most recent server_tool_use block: envelope pairing and the result item's query source
	pendingCitations []webCitation          // Sources from the result blocks since the last completed text block, attached to it as url_citation annotations
	stripThinking    bool                   // convertOff2Low: strip thinking/redacted_thinking blocks (the downstream sees a thinking-off response)
	reasoning        map[string]interface{} // Reasoning configuration echoed back in the response object (client effort/summary, or the route-pinned level actually applied)
	dsmlCallSeq      int                    // recovered DSML tool calls in this response (call_id suffix)
	seq              int                    // sequence_number for the next event (Responses streams number every event from 0)
	searchUsed       bool                   // the upstream demonstrably ran the web_search server tool (server_tool_use or a result block); the empty-search guard's "the search happened" evidence
	searchSources    int                    // distinct source URLs the upstream's search result blocks carried (0 = the search came back empty)
}

func newAnthToRespStream(emit func(string), model string, reg *toolRegistry) *anthToRespStream {
	return &anthToRespStream{
		emit:       emit,
		model:      model,
		reg:        reg,
		responseID: "resp_p429",
		blocks:     map[int]*blockState{},
		usage:      map[string]interface{}{},
	}
}

func (s *anthToRespStream) send(ev string) {
	if s.emit != nil {
		s.emit(ev)
	}
}

// responseSkeleton builds the response skeleton carried by response.created/in_progress.
func (s *anthToRespStream) responseSkeleton(status string) map[string]interface{} {
	skeleton := map[string]interface{}{
		"id": s.responseID, "object": "response", "created_at": 0,
		"status": status, "model": s.model, "output": []interface{}{},
	}
	if s.reasoning != nil {
		skeleton["reasoning"] = s.reasoning
	}
	return skeleton
}

// handleEvent handles one Anthropic SSE event block (event name + data JSON).
func (s *anthToRespStream) handleEvent(event string, data map[string]interface{}) {
	typ := jsonutil.ObjStr(data, "type")
	if typ == "" {
		typ = event
	}
	switch typ {
	case "message_start":
		s.handleMessageStart(jsonutil.AsObj(data["message"]))
	case "content_block_start":
		s.handleBlockStart(int(jsonutil.ToInt64(data["index"])), jsonutil.AsObj(data["content_block"]))
	case "content_block_delta":
		s.handleBlockDelta(int(jsonutil.ToInt64(data["index"])), jsonutil.AsObj(data["delta"]))
	case "content_block_stop":
		s.handleBlockStop(int(jsonutil.ToInt64(data["index"])))
	case "message_delta":
		if d := jsonutil.AsObj(data["delta"]); d != nil {
			if sr := jsonutil.ObjStr(d, "stop_reason"); sr != "" {
				s.stopReason = sr
			}
		}
		for k, v := range jsonutil.AsObj(data["usage"]) {
			s.usage[k] = v
		}
	case "message_stop":
		s.handleMessageStop()
	case "error":
		s.handleError(data)
	case "ping":
		// Keepalive frame, ignored.
	}
}

func (s *anthToRespStream) handleMessageStart(msg map[string]interface{}) {
	id := jsonutil.ObjStr(msg, "id")
	switch {
	case id == "":
		s.responseID = "resp_p429"
	case strings.HasPrefix(id, "resp_"):
		s.responseID = id
	default:
		s.responseID = "resp_" + id
	}
	if m := jsonutil.ObjStr(msg, "model"); m != "" {
		s.model = m
	}
	for k, v := range jsonutil.AsObj(msg["usage"]) {
		s.usage[k] = v
	}
	if s.responseStarted {
		return
	}
	s.responseStarted = true
	s.send(s.event("response.created", map[string]interface{}{
		"type": "response.created", "response": s.responseSkeleton("in_progress"),
	}))
	s.send(s.event("response.in_progress", map[string]interface{}{
		"type": "response.in_progress", "response": s.responseSkeleton("in_progress"),
	}))
}

func (s *anthToRespStream) allocOutputIndex() int {
	i := s.nextOutputIndex
	s.nextOutputIndex++
	return i
}

// emitTextStart emits a text block's output_item.added + content_part.added.
// These two events are deferred from content_block_start to the first preamble-diverging delta (or back-filled at block end),
// so a Kimi empty-search preamble can be silently dropped wholesale (see kimiSearchPreamble).
func (s *anthToRespStream) emitTextStart(bs *blockState) {
	if bs.textStarted {
		return
	}
	if bs.outputIndex < 0 {
		bs.outputIndex = s.allocOutputIndex()
	}
	if bs.itemID == "" {
		bs.itemID = fmt.Sprintf("%s_msg_%d", s.responseID, bs.outputIndex)
	}
	bs.textStarted = true
	s.send(s.outputItemAdded(bs.outputIndex, respMessageItem(bs.itemID, "in_progress", "", nil)))
	s.send(s.event("response.content_part.added", map[string]interface{}{
		"type": "response.content_part.added", "item_id": bs.itemID,
		"output_index": bs.outputIndex, "content_index": 0,
		"part": map[string]interface{}{"type": "output_text", "text": "", "annotations": []interface{}{}},
	}))
}

// emitTextChunk appends plain text to the current message item and ships it as one delta,
// starting the item on first use.
func (s *anthToRespStream) emitTextChunk(bs *blockState, t string) {
	if t == "" {
		return
	}
	s.emitTextStart(bs)
	bs.accum += t
	s.emitTextDelta(bs, t)
}

// finishTextItem closes the current message item (a DSML call at this point ordered after the
// prose) and leaves bs ready for a fresh item if more text follows in the same block.
func (s *anthToRespStream) finishTextItem(bs *blockState) {
	if !bs.textStarted {
		return
	}
	s.send(s.event("response.output_text.done", map[string]interface{}{
		"type": "response.output_text.done", "item_id": bs.itemID,
		"output_index": bs.outputIndex, "content_index": 0, "text": bs.accum,
	}))
	annotations := citationAnnotations(s.pendingCitations, bs.accum)
	s.pendingCitations = nil
	s.send(s.event("response.content_part.done", map[string]interface{}{
		"type": "response.content_part.done", "item_id": bs.itemID,
		"output_index": bs.outputIndex, "content_index": 0,
		"part": map[string]interface{}{"type": "output_text", "text": bs.accum, "annotations": annotations},
	}))
	item := respMessageItem(bs.itemID, "completed", bs.accum, annotations)
	s.send(s.outputItemDone(bs.outputIndex, item))
	s.items = append(s.items, item)
	bs.textStarted = false
	bs.outputIndex = -1
	bs.itemID = ""
	bs.accum = ""
}

// consumeDSML sends a batch of text/call events in document order: prose streams as message
// deltas; a recovered tool call closes the message first, then ships a function_call item.
func (s *anthToRespStream) consumeDSML(bs *blockState, evs []dsmlEvent) {
	for _, ev := range evs {
		switch ev.kind {
		case dsmlTextEvent:
			s.emitTextChunk(bs, ev.text)
		case dsmlCallEvent:
			s.finishTextItem(bs)
			idx := bs.outputIndex
			if idx < 0 {
				idx = s.allocOutputIndex()
			}
			bs.outputIndex = -1
			bs.itemID = ""
			s.emitDSMLCall(ev.call, idx)
		}
	}
}

// emitDSMLCall emits one recovered tool call as a completed Responses output item.
func (s *anthToRespStream) emitDSMLCall(call dsmlCall, idx int) {
	if call.Name == "" {
		return
	}
	s.dsmlCallSeq++
	tc := buildDSMLToolCallItem(s.reg, s.responseID, s.dsmlCallSeq, call)
	s.send(s.outputItemAdded(idx, toolCallItemFromRegistry(s.reg, tc.itemID, "in_progress", tc.callID, call.Name, "")))
	if s.reg.isCustomTool(call.Name) {
		s.send(s.event("response.custom_tool_call_input.done", map[string]interface{}{
			"type": "response.custom_tool_call_input.done", "item_id": tc.itemID,
			"output_index": idx, "input": jsonutil.ObjStr(tc.item, "input"),
		}))
	} else {
		s.send(s.event("response.function_call_arguments.delta", map[string]interface{}{
			"type": "response.function_call_arguments.delta", "item_id": tc.itemID,
			"output_index": idx, "delta": tc.args,
		}))
		s.send(s.event("response.function_call_arguments.done", map[string]interface{}{
			"type": "response.function_call_arguments.done", "item_id": tc.itemID,
			"output_index": idx, "arguments": tc.args,
		}))
	}
	s.send(s.outputItemDone(idx, tc.item))
	s.items = append(s.items, tc.item)
}

// emitTextDelta emits one output_text.delta.
func (s *anthToRespStream) emitTextDelta(bs *blockState, t string) {
	s.send(s.event("response.output_text.delta", map[string]interface{}{
		"type": "response.output_text.delta", "item_id": bs.itemID,
		"output_index": bs.outputIndex, "content_index": 0, "delta": t,
	}))
}

func (s *anthToRespStream) handleBlockStart(index int, cb map[string]interface{}) {
	if cb == nil {
		return
	}
	bs := &blockState{outputIndex: s.allocOutputIndex()}
	itemNum := bs.outputIndex
	switch jsonutil.ObjStr(cb, "type") {
	case "text":
		bs.kind = bkText
		bs.heldText = true
		bs.rawText = jsonutil.ObjStr(cb, "text")
		if dsmlRecoveryEnabled(s.reg) {
			bs.dsml = newDSMLScanner()
		}
		// item.added / content_part.added are deferred to emitTextStart: the Kimi preamble/query echo
		// (kimiSearchPreamble, stripSearchQueryEcho) needs whole-block judgment (echo lines deleted whole /
		// repeated bare preambles stripped bare / pure preamble dropped), so it must wait for the text to diverge from the prefix (or the block to end).
	case "thinking", "redacted_thinking":
		if s.stripThinking {
			// convertOff2Low: wholesale strip — no events, no items, and the pre-allocated
			// outputIndex is reclaimed to keep later block indices contiguous; delta/stop skip on bkDropped.
			bs.kind = bkDropped
			s.nextOutputIndex--
			break
		}
		if jsonutil.ObjStr(cb, "type") == "thinking" {
			bs.kind = bkThinking
			bs.accum = jsonutil.ObjStr(cb, "thinking")
			bs.signature = jsonutil.ObjStr(cb, "signature")
		} else {
			bs.kind = bkRedactedThinking
			bs.signature = jsonutil.ObjStr(cb, "data")
		}
		bs.itemID = fmt.Sprintf("rs_%s_%d", s.responseID, itemNum)
		s.send(s.outputItemAdded(bs.outputIndex, map[string]interface{}{
			"id": bs.itemID, "type": "reasoning", "status": "in_progress", "summary": []interface{}{},
		}))
		if bs.kind == bkThinking {
			s.send(s.event("response.reasoning_summary_part.added", map[string]interface{}{
				"type": "response.reasoning_summary_part.added", "item_id": bs.itemID,
				"output_index": bs.outputIndex, "summary_index": 0,
				"part": map[string]interface{}{"type": "summary_text", "text": ""},
			}))
		}
	case "tool_use":
		bs.kind = bkToolUse
		bs.callID = jsonutil.ObjStr(cb, "id")
		bs.name = jsonutil.ObjStr(cb, "name")
		bs.itemID = toolCallItemID(s.reg, bs.callID, bs.name)
		if bs.callID == "" {
			// When call_id is empty the id degenerates to a bare prefix: back-fill the output index to keep it unique.
			bs.itemID = fmt.Sprintf("%s%s_%d", bs.itemID, s.responseID, itemNum)
		}
		if inp := cb["input"]; inp != nil {
			if b := canonicalJSON(inp); b != "" && b != "{}" {
				bs.startInput = b
			}
		}
		s.send(s.outputItemAdded(bs.outputIndex,
			toolCallItemFromRegistry(s.reg, bs.itemID, "in_progress", bs.callID, bs.name, "")))
	case "server_tool_use":
		// The query may not be given at start (Kimi often sends only id/name in the field, the query arriving
		// via later input_json_delta): hold until stop completes input, then ship the item + record the pairing.
		bs.kind = bkSearchUse
		bs.searchBlk = cb
		if jsonutil.ObjStr(cb, "name") == "web_search" {
			s.searchUsed = true
		}
		if inp := cb["input"]; inp != nil {
			if b := canonicalJSON(inp); b != "" && b != "{}" {
				bs.startInput = b
			}
		}
	case "web_search_tool_result":
		// Complete at start: added+done sent immediately; nothing more at stop.
		bs.kind = bkInstantDone
		s.searchUsed = true
		s.searchSources += countSearchSourceURLs(cb)
		pairedQuery := jsonutil.ObjStr(jsonutil.AsObj(s.lastSearchUse["input"]), "query")
		if item := webSearchCallItem(cb, s.responseID, itemNum, pairedQuery); item != nil {
			s.send(s.outputItemAdded(bs.outputIndex, item))
			s.send(s.outputItemDone(bs.outputIndex, item))
			s.items = append(s.items, item)
		}
		s.pendingCitations = mergeCitations(s.pendingCitations, citationsFromSearchResult(cb))
		// Search-block envelope: when the result block arrives it's bagged with the preceding server_tool_use, riding along as an extra
		// reasoning item (kept by the client, restored on next-turn replay; see searchEnvelopePrefix).
		if s.lastSearchUse != nil {
			if enc := encodeSearchEnvelope(s.triple, s.lastSearchUse, cb); enc != "" {
				envItem := map[string]interface{}{
					"id":                fmt.Sprintf("rs_%s_env%d", s.responseID, itemNum),
					"type":              "reasoning",
					"summary":           []interface{}{},
					"encrypted_content": enc,
				}
				envIdx := s.allocOutputIndex()
				s.send(s.outputItemAdded(envIdx, envItem))
				s.send(s.outputItemDone(envIdx, envItem))
				s.items = append(s.items, envItem)
			}
			s.lastSearchUse = nil
		}
	default:
		// Unknown block type: dropped but placeholder-kept, preserving index alignment.
		bs.kind = bkInstantDone
	}
	s.blocks[index] = bs
}

func (s *anthToRespStream) handleBlockDelta(index int, delta map[string]interface{}) {
	bs := s.blocks[index]
	if bs == nil || delta == nil {
		return
	}
	if bs.kind == bkDropped {
		return // Stripped thinking block: deltas dropped directly
	}
	switch jsonutil.ObjStr(delta, "type") {
	case "text_delta":
		t := jsonutil.ObjStr(delta, "text")
		if bs.heldText {
			bs.rawText += t
			// Preamble fragments not all in yet, or stripped-empty per stripSearchQueryEcho (echo lines not fully received /
			// no body text yet in the block) → keep holding; otherwise hand the whole held run to the DSML splitter, which
			// streams the safe prose and holds any tool-call envelope (see dsml.go).
			if holdSearchQueryEchoText(bs.rawText) {
				return
			}
			rest := stripSearchQueryEcho(bs.rawText)
			bs.rawText = ""
			bs.heldText = false
			if bs.dsml != nil {
				s.consumeDSML(bs, bs.dsml.feed(rest))
			} else {
				s.emitTextChunk(bs, rest)
			}
			return
		}
		if t != "" {
			if bs.dsml != nil {
				s.consumeDSML(bs, bs.dsml.feed(t))
			} else {
				s.emitTextChunk(bs, t)
			}
		}
	case "thinking_delta":
		t := jsonutil.ObjStr(delta, "thinking")
		bs.accum += t
		if t != "" {
			s.send(s.event("response.reasoning_summary_text.delta", map[string]interface{}{
				"type": "response.reasoning_summary_text.delta", "item_id": bs.itemID,
				"output_index": bs.outputIndex, "summary_index": 0, "delta": t,
			}))
		}
	case "signature_delta":
		bs.signature += jsonutil.ObjStr(delta, "signature")
	case "input_json_delta":
		t := jsonutil.ObjStr(delta, "partial_json")
		bs.accum += t
		// custom tools and Read don't forward argument deltas midway: custom must unwrap into a bare
		// string at closing time for custom_tool_call_input.done, and Read must do the pages:"" sanitize
		// at closing time (midway sends would leak unsanitized fragments to the client). Mirrors cc-switch's same suppression.
		// bkSearchUse argument fragments only accumulate (web_search_call has no argument-stream concept; they're
		// assembled into action.query at stop), they can't go through function_call_arguments.delta.
		if t != "" && bs.kind == bkToolUse && bs.name != "Read" && !s.reg.isCustomTool(bs.name) {
			s.send(s.event("response.function_call_arguments.delta", map[string]interface{}{
				"type": "response.function_call_arguments.delta", "item_id": bs.itemID,
				"output_index": bs.outputIndex, "delta": t,
			}))
		}
	}
}

func (s *anthToRespStream) handleBlockStop(index int) {
	bs := s.blocks[index]
	if bs == nil {
		return
	}
	delete(s.blocks, index)
	if bs.kind == bkDropped {
		return // Stripped thinking block: no done event, no items
	}
	switch bs.kind {
	case bkText:
		if bs.heldText {
			// Held until block end: hand the whole held run to the DSML splitter. A pure preamble/echo
			// strips to nothing and produces no events; a DSML envelope flushes its recovered calls.
			rest := stripSearchQueryEcho(bs.rawText)
			bs.rawText = ""
			bs.heldText = false
			if bs.dsml != nil {
				s.consumeDSML(bs, bs.dsml.feed(rest))
			} else {
				s.emitTextChunk(bs, rest)
			}
		}
		if bs.dsml != nil {
			s.consumeDSML(bs, bs.dsml.flush())
		}
		s.finishTextItem(bs)
	case bkThinking, bkRedactedThinking:
		if bs.kind == bkThinking {
			s.send(s.event("response.reasoning_summary_text.done", map[string]interface{}{
				"type": "response.reasoning_summary_text.done", "item_id": bs.itemID,
				"output_index": bs.outputIndex, "summary_index": 0, "text": bs.accum,
			}))
			s.send(s.event("response.reasoning_summary_part.done", map[string]interface{}{
				"type": "response.reasoning_summary_part.done", "item_id": bs.itemID,
				"output_index": bs.outputIndex, "summary_index": 0,
				"part": map[string]interface{}{"type": "summary_text", "text": bs.accum},
			}))
		}
		// Signature sealed into an envelope: restored to a thinking block when the client replays reasoning.encrypted_content next turn.
		var blk map[string]interface{}
		if bs.kind == bkThinking {
			blk = map[string]interface{}{"type": "thinking", "thinking": bs.accum, "signature": bs.signature}
		} else {
			blk = map[string]interface{}{"type": "redacted_thinking", "data": bs.signature}
		}
		item := respReasoningItem(bs.itemID, bs.accum, encodeThinkingEnvelope(blk))
		s.send(s.outputItemDone(bs.outputIndex, item))
		s.items = append(s.items, item)
	case bkSearchUse:
		// Completing input: input_json_delta accumulation first, falling back to start's own (same priority as bkToolUse).
		raw := bs.accum
		if raw == "" {
			raw = bs.startInput
		}
		if raw != "" {
			var inp interface{}
			if json.Unmarshal([]byte(raw), &inp) == nil {
				bs.searchBlk["input"] = inp
			}
		}
		// The block is complete only once input finalizes: the web_search_call item ships now (only with a query),
		// and it's recorded as the most recent search call, feeding the following result block's envelope pairing and its item's query.
		if item := webSearchCallItem(bs.searchBlk, s.responseID, bs.outputIndex, ""); item != nil {
			s.send(s.outputItemAdded(bs.outputIndex, item))
			s.send(s.outputItemDone(bs.outputIndex, item))
			s.items = append(s.items, item)
		}
		s.lastSearchUse = bs.searchBlk
	case bkToolUse:
		// Prefer the streaming input_json_delta accumulation; when the gateway sent no deltas, fall back to
		// content_block_start's own input (mirrors cc-switch close_block's priority).
		args := bs.accum
		if args == "" {
			args = bs.startInput
		}
		if args == "" {
			args = "{}"
		} else if bs.name == "Read" {
			args = sanitizeToolUseInputJSON(bs.name, args)
		} else {
			args = canonicalizeToolArguments(args)
		}
		item := toolCallItemFromRegistry(s.reg, bs.itemID, "completed", bs.callID, bs.name, args)
		if s.reg.isCustomTool(bs.name) {
			// custom tool: unwrapped into a bare string at closing time, sent as custom_tool_call_input.done.
			s.send(s.event("response.custom_tool_call_input.done", map[string]interface{}{
				"type": "response.custom_tool_call_input.done", "item_id": bs.itemID,
				"output_index": bs.outputIndex, "input": jsonutil.ObjStr(item, "input"),
			}))
		} else {
			s.send(s.event("response.function_call_arguments.done", map[string]interface{}{
				"type": "response.function_call_arguments.done", "item_id": bs.itemID,
				"output_index": bs.outputIndex, "arguments": args,
			}))
		}
		s.send(s.outputItemDone(bs.outputIndex, item))
		s.items = append(s.items, item)
	}
}

func (s *anthToRespStream) handleMessageStop() {
	if s.completed || !s.responseStarted {
		return
	}
	s.completed = true
	s.send(s.event("response.completed", map[string]interface{}{
		"type": "response.completed", "response": s.buildFinalResponse(),
	}))
}

func (s *anthToRespStream) handleError(data map[string]interface{}) {
	errObj := jsonutil.AsObj(data["error"])
	msg := jsonutil.ObjStr(errObj, "message")
	if msg == "" {
		msg = "upstream stream error"
	}
	typ := jsonutil.ObjStr(errObj, "type")
	if typ == "" {
		typ = "api_error"
	}
	resp := s.responseSkeleton("failed")
	// The Responses spec's ErrorObject is {code, message}; strict clients (Grok Build's serde) require
	// code, so the Anthropic error type travels as code.
	resp["error"] = map[string]interface{}{"code": typ, "message": msg}
	s.completed = true
	s.send(s.event("response.failed", map[string]interface{}{
		"type": "response.failed", "response": resp,
	}))
}

// emptySearch reports whether the upstream demonstrably ran the web_search server tool and produced no
// source URL at all. Both halves matter: without the "search happened" evidence (an upstream that never
// ran the tool, a request that was never a search) the guard must stay off.
func (s *anthToRespStream) emptySearch() bool { return s.searchUsed && s.searchSources == 0 }

// buildFinalResponse assembles the final Responses object from the state machine's accumulation
// (used for both the response.completed payload and the one-shot JSON for stream:false clients).
func (s *anthToRespStream) buildFinalResponse() map[string]interface{} {
	status, incompleteReason := mapStopReasonToStatus(s.stopReason)
	output := make([]interface{}, 0, len(s.items))
	for _, it := range s.items {
		output = append(output, it)
	}
	result := map[string]interface{}{
		"id":         s.responseID,
		"object":     "response",
		"created_at": 0,
		"status":     status,
		"model":      s.model,
		"output":     output,
		"usage":      buildResponsesUsage(s.usage),
		"error":      nil,
	}
	if s.reasoning != nil {
		// The Responses spec puts the reasoning configuration on the response object itself;
		// Grok Build reads response.reasoning.effort back as each assistant item's per-turn
		// effort (conversation_responses.rs), and without it the conversation shows none.
		result["reasoning"] = s.reasoning
	}
	if incompleteReason != "" {
		result["incomplete_details"] = map[string]interface{}{"reason": incompleteReason}
	}
	return result
}

// ---- Translating ResponseWriter ----

// translatingWriter implements http.ResponseWriter, sitting between the main pipeline and the Responses client.
// Whatever the main pipeline writes is accepted: 200+SSE → state-machine live translation; 200+JSON (upstream answered a
// streaming request with non-streaming) → buffered wholesale conversion; non-200 → buffered error body converted to Responses error JSON.
type translatingWriter struct {
	dst           http.ResponseWriter
	clientStream  bool
	model         string
	reg           *toolRegistry
	triple        *SearchTriple // Search-envelope attribution triple (injected by the main handler via SetSearchTriple after routing is settled)
	stripThinking bool          // convertOff2Low upgrade stream: non-streaming wholesale conversion (finishBuffered) strips thinking blocks; streaming is handled by conv.stripThinking

	header http.Header
	status int

	mode    int // 0=undecided 1=SSE 2=buffered
	buf     []byte
	conv    *anthToRespStream
	flusher http.Flusher

	headWritten bool // Whether the streaming client's response headers have been sent

	downFlight FlightTap // downstream-side recording hooks (injected by the main handler via SetDownTap), for back-flushing the downstream-side archive after archiving

	guardText  string            // Non-empty: the empty-search guard is armed with this fixed answer for a client that asked for a standalone search
	guardOnHit func(discard int) // Called when the guard actually replaces an all-empty search response, with the discarded byte count
}

// FlightTap is the downstream-side recording surface the main proxy injects into the translating writer:
// the tee for client-bound bytes plus the post-archive back-fill of the downstream-side content.
type FlightTap interface {
	AppendContentDown(data []byte)
	RefreshArchivedDown()
}

const (
	modeUndecided = iota
	modeSSE
	modeBuffered
)

func newTranslatingWriter(dst http.ResponseWriter, clientStream bool, model string, reg *toolRegistry) *translatingWriter {
	tw := &translatingWriter{
		dst:          dst,
		clientStream: clientStream,
		model:        model,
		reg:          reg,
		header:       http.Header{},
	}
	tw.flusher, _ = dst.(http.Flusher)
	emit := func(ev string) {
		if !clientStream {
			return
		}
		if !tw.headWritten {
			tw.headWritten = true
			tw.writeDstHeader(http.StatusOK, "text/event-stream")
		}
		_, _ = tw.dst.Write([]byte(ev))
		if tw.flusher != nil {
			tw.flusher.Flush()
		}
	}
	tw.conv = newAnthToRespStream(emit, model, reg)
	return tw
}

func (tw *translatingWriter) Header() http.Header { return tw.header }

// tapResponseWriter wraps the downstream ResponseWriter: before Write it tees the bytes into the flight's
// contentDown (the proxy→downstream side record); Flush and other behaviors pass through to the original writer.
type tapResponseWriter struct {
	http.ResponseWriter
	tap func([]byte)
}

func (t tapResponseWriter) Write(p []byte) (int, error) {
	t.tap(p)
	return t.ResponseWriter.Write(p)
}

// Flush passes through the underlying http.Flusher (tw.flusher in emit still holds the original dst, unaffected).
func (t tapResponseWriter) Flush() {
	if f, ok := t.ResponseWriter.(http.Flusher); ok {
		f.Flush()
	}
}

// SetDownTap is injected by the main handler after flight creation as the downstream-side record point: with dst swapped for the tap wrapper,
// all dst.Write paths — emit/finish/finishBuffered/error writes — are naturally teed
// (same type-assertion injection as SetSearchTriple; the Anthropic port's writer lacks this method and is naturally skipped).
func (tw *translatingWriter) SetDownTap(f FlightTap) {
	tw.dst = tapResponseWriter{ResponseWriter: tw.dst, tap: f.AppendContentDown}
	tw.downFlight = f // For the handler's post-archive tail back-fill (flushing finish's downstream-side bytes into the archive)
}

// SetSearchTriple is injected by the main handler after routing is settled with the search envelope's attribution triple (Responses
// translation port only; the Anthropic port's ResponseWriter lacks this method, so the handler's type assertion naturally skips).
// The api parameter is the actually-effective auth token (same semantics as effectiveKey); only its hash and
// derived mask are stored, never the plaintext.
func (tw *translatingWriter) SetSearchTriple(url, api, model string) {
	tw.triple = NewSearchTriple(url, model, api)
	tw.conv.triple = tw.triple
}

// SetReasoningEcho installs the client's reasoning configuration (effort/summary) to echo
// back in every translated response object. The Responses spec carries the reasoning
// configuration on the response, and Grok Build's client records response.reasoning.effort
// as each assistant item's per-turn effort — omitting it leaves the conversation without
// any effort display. Called before the main pipeline runs.
func (tw *translatingWriter) SetReasoningEcho(reasoning map[string]interface{}) {
	tw.conv.reasoning = reasoning
}

// SetReasoningEffort overrides the echoed effort with the level actually applied upstream
// (route effort pin / compactEffort rewriting the body). The main handler injects it after
// routing settles, mirroring SetSearchTriple; the Anthropic port's writer lacks this method
// so the handler's type assertion skips it naturally.
func (tw *translatingWriter) SetReasoningEffort(level string) {
	if level == "" {
		return
	}
	if tw.conv.reasoning == nil {
		tw.conv.reasoning = map[string]interface{}{}
	}
	tw.conv.reasoning["effort"] = level
}

// ClearReasoningEffort removes the echoed effort when a later body-side rewrite makes it stale:
// the one-shot thinking-off fallback turns thinking off after the echo was installed, so claiming
// an effort would misreport what the upstream ran. A reasoning object left with other keys
// (summary) still echoes; an empty one is dropped entirely.
func (tw *translatingWriter) ClearReasoningEffort() {
	if tw.conv.reasoning == nil {
		return
	}
	delete(tw.conv.reasoning, "effort")
	if len(tw.conv.reasoning) == 0 {
		tw.conv.reasoning = nil
	}
}

func (tw *translatingWriter) WriteHeader(status int) { tw.status = status }

// writeDstHeader sends response headers to the real client (only once).
func (tw *translatingWriter) writeDstHeader(status int, contentType string) {
	h := tw.dst.Header()
	h.Set("Content-Type", contentType)
	if strings.HasPrefix(contentType, "text/event-stream") {
		h.Set("Cache-Control", "no-cache")
		h.Set("Connection", "keep-alive")
	}
	tw.dst.WriteHeader(status)
}

// ArmSearchGuard installs the empty-search guard on this writer: a standalone search request (see the
// handler's marker/structural/alpha detections) whose upstream ran the web_search server tool but got
// zero source URLs back gets the whole translated answer replaced by fixedText. onHit runs once on a
// replacement with the discarded client-bound byte count. Only non-streaming clients are covered — the
// bytes are replaced before the one-shot JSON leaves the proxy, so nothing already-sent can be rewritten.
func (tw *translatingWriter) ArmSearchGuard(fixedText string, onHit func(discard int)) {
	tw.guardText = fixedText
	tw.guardOnHit = onHit
}

// applySearchGuard replaces a translated response's search-derived answer with the fixed no-results text.
// The response skeleton (id/model/status/usage/reasoning echo) is kept: usage describes the upstream
// work that really happened, so accounting stays truthful. origLen is the byte size of the answer being
// discarded, handed to the onHit callback for the flight/log record.
func (tw *translatingWriter) applySearchGuard(resp map[string]interface{}, origLen int) map[string]interface{} {
	resp["output"] = []interface{}{map[string]interface{}{
		"id":     fmt.Sprintf("msg_%v_guard", resp["id"]),
		"type":   "message",
		"status": "completed",
		"role":   "assistant",
		"content": []interface{}{map[string]interface{}{
			"type": "output_text", "text": tw.guardText, "annotations": []interface{}{},
		}},
	}}
	resp["status"] = "completed"
	delete(resp, "incomplete_details")
	if tw.guardOnHit != nil {
		tw.guardOnHit(origLen)
	}
	return resp
}

// guardBody swaps an already-marshaled client-bound Responses body for the fixed no-results body.
// resp is the same object before marshaling; orig is what the client would otherwise have received.
// An unarmed writer and an unmarshalable replacement both keep the real answer.
func (tw *translatingWriter) guardBody(resp map[string]interface{}, orig []byte) []byte {
	if tw.guardText == "" {
		return orig
	}
	nb, err := json.Marshal(tw.applySearchGuard(resp, len(orig)))
	if err != nil {
		return orig
	}
	return nb
}

func (tw *translatingWriter) Write(p []byte) (int, error) {
	if tw.status == 0 {
		tw.status = http.StatusOK
	}
	if tw.mode == modeUndecided {
		// First write decides the mode: non-200 or non-SSE Content-Type → buffered path.
		if tw.status != http.StatusOK ||
			!strings.Contains(tw.header.Get("Content-Type"), "text/event-stream") {
			tw.mode = modeBuffered
		} else {
			tw.mode = modeSSE
		}
	}
	if tw.mode == modeBuffered {
		tw.buf = append(tw.buf, p...)
		return len(p), nil
	}
	// SSE mode: accumulate and cut complete event blocks at blank lines, keeping the remainder for next time.
	tw.buf = append(tw.buf, p...)
	for {
		idx := bytes.Index(tw.buf, []byte("\n\n"))
		if idx < 0 {
			break
		}
		block := tw.buf[:idx]
		tw.buf = tw.buf[idx+2:]
		tw.handleSSEBlock(block)
	}
	return len(p), nil
}

// handleSSEBlock parses one complete SSE block (possibly multi-line data/comment) and feeds the state machine.
func (tw *translatingWriter) handleSSEBlock(block []byte) {
	var event string
	var dataLines []string
	for _, line := range strings.Split(string(block), "\n") {
		line = strings.TrimSuffix(line, "\r")
		switch {
		case strings.HasPrefix(line, ":"):
			// Comment (keepalive), skipped.
		case strings.HasPrefix(line, "event:"):
			event = strings.TrimSpace(line[len("event:"):])
		case strings.HasPrefix(line, "data:"):
			dataLines = append(dataLines, strings.TrimPrefix(line[len("data:"):], " "))
		}
	}
	if len(dataLines) == 0 {
		return
	}
	var data map[string]interface{}
	if err := json.Unmarshal([]byte(strings.Join(dataLines, "\n")), &data); err != nil {
		log.Printf("[Responses] failed to parse SSE data (event=%s): %v", event, err)
		return
	}
	tw.conv.handleEvent(event, data)
}

// finish is called after the main pipeline returns: flush the remainder, wrap up per mode.
func (tw *translatingWriter) finish() {
	switch tw.mode {
	case modeSSE:
		// Tolerate a truncated trailing block missing its blank line.
		if len(bytes.TrimSpace(tw.buf)) > 0 {
			tw.handleSSEBlock(tw.buf)
			tw.buf = nil
		}
		if !tw.conv.completed {
			if tw.headWritten {
				// Stream broke midway (retries exhausted, etc.): append a failed so the client gets a definite terminal state.
				tw.conv.handleError(map[string]interface{}{
					"error": map[string]interface{}{"type": "api_error", "message": "upstream stream interrupted"},
				})
			} else if tw.clientStream {
				// The stream died before response.created: the client got no bytes, so a
				// real HTTP error beats an empty 200 that renders as an empty turn.
				writeResponsesError(tw.dst, http.StatusBadGateway, "api_error", "upstream stream interrupted")
				return
			}
		}
		if !tw.clientStream {
			if !tw.conv.completed {
				writeResponsesError(tw.dst, http.StatusBadGateway, "api_error", "upstream stream interrupted")
				return
			}
			respObj := tw.conv.buildFinalResponse()
			b, _ := json.Marshal(respObj)
			if tw.conv.emptySearch() {
				b = tw.guardBody(respObj, b)
			}
			tw.writeDstHeader(http.StatusOK, "application/json")
			_, _ = tw.dst.Write(b)
		}
	case modeBuffered:
		tw.finishBuffered()
	default:
		// The main pipeline wrote nothing (unreachable in theory): answer 502.
		writeResponsesError(tw.dst, http.StatusBadGateway, "api_error", "no upstream response")
	}
}

// finishBuffered handles the buffered path: error bodies convert to Responses errors; 200 JSON converts wholesale to a Responses object.
func (tw *translatingWriter) finishBuffered() {
	if tw.status != http.StatusOK {
		// Anthropic error JSON {error:{type,message}} → Responses error, status code as-is.
		var body map[string]interface{}
		typ, msg := "api_error", strings.TrimSpace(string(tw.buf))
		if json.Unmarshal(tw.buf, &body) == nil {
			if errObj := jsonutil.AsObj(body["error"]); errObj != nil {
				if t := jsonutil.ObjStr(errObj, "type"); t != "" {
					typ = t
				}
				if m := jsonutil.ObjStr(errObj, "message"); m != "" {
					msg = m
				}
			}
		}
		if msg == "" {
			msg = http.StatusText(tw.status)
		}
		writeResponsesError(tw.dst, tw.status, typ, msg)
		return
	}
	// 200 + non-SSE: the upstream answered a stream:true request with non-streaming JSON (rare); convert wholesale.
	var msg map[string]interface{}
	if err := json.Unmarshal(tw.buf, &msg); err != nil {
		writeResponsesError(tw.dst, http.StatusBadGateway, "api_error", "invalid upstream JSON: "+err.Error())
		return
	}
	respObj := anthropicToResponsesObject(msg, tw.model, tw.reg, tw.triple, tw.stripThinking)
	if tw.conv.reasoning != nil {
		respObj["reasoning"] = tw.conv.reasoning
	}
	if !tw.clientStream {
		b, _ := json.Marshal(respObj)
		if used, sources := anthropicSearchEvidence(msg); used && sources == 0 {
			b = tw.guardBody(respObj, b)
		}
		tw.writeDstHeader(http.StatusOK, "application/json")
		_, _ = tw.dst.Write(b)
		return
	}
	// The client wanted streaming but got a one-shot JSON: back-fill the canonical event sequence (created → item add/done → completed).
	emit := tw.conv.emit
	created := map[string]interface{}{
		"id": respObj["id"], "object": "response", "created_at": 0,
		"status": "in_progress", "model": respObj["model"], "output": []interface{}{},
	}
	if tw.conv.reasoning != nil {
		created["reasoning"] = tw.conv.reasoning
	}
	emit(tw.conv.event("response.created", map[string]interface{}{
		"type": "response.created", "response": created,
	}))
	for i, it := range jsonutil.AsArr(respObj["output"]) {
		item := jsonutil.AsObj(it)
		emit(tw.conv.outputItemAdded(i, item))
		emit(tw.conv.outputItemDone(i, item))
	}
	emit(tw.conv.event("response.completed", map[string]interface{}{
		"type": "response.completed", "response": respObj,
	}))
}
