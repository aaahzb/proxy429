package translate

// chat_stream.go — Anthropic Messages SSE → OpenAI Chat Completions SSE translation.
// The return side of the Chat Completions lane (chat.go). Mirrors responses_stream.go's
// machinery: the same pending/buffered mode switch on the writer, the same Kimi
// empty-search-preamble hold on text, the same tap-based downstream recording.
// Every emitted chunk is "data: {chat.completion.chunk}\n\n"; a completed stream ends
// with "data: [DONE]\n\n", an interrupted or errored one with a single
// "data: {\"error\":{...}}" event instead. A stream:false client gets one collected
// chat.completion JSON, or a JSON error body when the upstream failed or broke off.

import (
	"bytes"
	"encoding/json"
	"fmt"
	"log"
	"net/http"
	"proxy429/internal/jsonutil"
	"strings"
)

// chatCompletionIDPrefix prefixes the upstream message id to form a chatcmpl id.
const chatCompletionIDPrefix = "chatcmpl-"

type chatBlockKind int

const (
	cbkText chatBlockKind = iota
	cbkThinking
	cbkToolUse
	cbkDropped // stripped thinking or a block kind with no Chat Completions representation (server_tool_use, web search results)
)

type chatBlockState struct {
	kind       chatBlockKind
	toolIndex  int    // tool_calls[].index of this block
	callID     string // tool call id (synthesized when the upstream sent none)
	name       string
	accum      string // text/thinking/input_json accumulation
	startInput string // content_block_start's own tool_use input (fallback when no delta arrives)
	sentArgs   bool   // argument fragments already streamed
	heldText   bool   // text block pending the empty-search-preamble decision
}

// anthToChatStream translates an Anthropic SSE event stream into a Chat Completions
// chunk stream. When emit is nil (stream:false client) it only accumulates state and
// buildChatCompletion assembles the one-shot JSON.
type anthToChatStream struct {
	emit          func(string)
	model         string
	id            string
	includeUsage  bool
	started       bool
	completed     bool
	errorType     string
	errorMsg      string
	blocks        map[int]*chatBlockState
	nextToolIndex int
	content       strings.Builder
	reasoning     strings.Builder
	toolCalls     []map[string]interface{} // completed tool calls, for non-streaming assembly
	usage         map[string]interface{}
	stopReason    string
	stripThinking bool // convertOff2Low: thinking blocks stripped (downstream sees a thinking-off response)
}

func newAnthToChatStream(emit func(string), model string, includeUsage bool) *anthToChatStream {
	return &anthToChatStream{
		emit:         emit,
		model:        model,
		id:           chatCompletionIDPrefix + "p429",
		includeUsage: includeUsage,
		blocks:       map[int]*chatBlockState{},
		usage:        map[string]interface{}{},
	}
}

// chunk builds one chat.completion.chunk envelope around a delta.
func (s *anthToChatStream) chunk(delta map[string]interface{}, finish interface{}) map[string]interface{} {
	return map[string]interface{}{
		"id": s.id, "object": "chat.completion.chunk", "created": 0, "model": s.model,
		"choices": []interface{}{map[string]interface{}{
			"index": 0, "delta": delta, "finish_reason": finish,
		}},
	}
}

func (s *anthToChatStream) send(m map[string]interface{}) {
	if s.emit == nil {
		return
	}
	b, _ := json.Marshal(m)
	s.emit("data: " + string(b) + "\n\n")
}

func (s *anthToChatStream) sendDone() {
	if s.emit == nil {
		return
	}
	s.emit("data: [DONE]\n\n")
}

// handleEvent handles one Anthropic SSE event block (event name + data JSON).
func (s *anthToChatStream) handleEvent(event string, data map[string]interface{}) {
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

func (s *anthToChatStream) handleMessageStart(msg map[string]interface{}) {
	if id := jsonutil.ObjStr(msg, "id"); id != "" {
		s.id = chatCompletionIDPrefix + id
	}
	if m := jsonutil.ObjStr(msg, "model"); m != "" {
		s.model = m
	}
	for k, v := range jsonutil.AsObj(msg["usage"]) {
		s.usage[k] = v
	}
	if s.started {
		return
	}
	s.started = true
	// OpenAI streams open with the assistant role delta.
	s.send(s.chunk(map[string]interface{}{"role": "assistant", "content": ""}, nil))
}

func (s *anthToChatStream) handleBlockStart(index int, cb map[string]interface{}) {
	if cb == nil {
		return
	}
	bs := &chatBlockState{}
	switch jsonutil.ObjStr(cb, "type") {
	case "text":
		bs.kind = cbkText
		bs.heldText = true
		bs.accum = jsonutil.ObjStr(cb, "text")
	case "thinking", "redacted_thinking":
		if s.stripThinking {
			bs.kind = cbkDropped
			break
		}
		bs.kind = cbkThinking
		if jsonutil.ObjStr(cb, "type") == "thinking" {
			bs.accum = jsonutil.ObjStr(cb, "thinking")
		}
	case "tool_use":
		bs.kind = cbkToolUse
		bs.callID = jsonutil.ObjStr(cb, "id")
		if bs.callID == "" {
			bs.callID = fmt.Sprintf("call_p429_%d", s.nextToolIndex)
		}
		bs.name = jsonutil.ObjStr(cb, "name")
		bs.toolIndex = s.nextToolIndex
		s.nextToolIndex++
		if inp := cb["input"]; inp != nil {
			if b := canonicalJSON(inp); b != "" && b != "{}" {
				bs.startInput = b
			}
		}
		// Announce the tool call once; arguments follow as fragments (or whole at stop).
		s.send(s.chunk(map[string]interface{}{"tool_calls": []interface{}{map[string]interface{}{
			"index": bs.toolIndex, "id": bs.callID, "type": "function",
			"function": map[string]interface{}{"name": bs.name, "arguments": ""},
		}}}, nil))
	default:
		// server_tool_use / web_search_tool_result / unknown: no Chat Completions
		// representation, dropped.
		bs.kind = cbkDropped
	}
	s.blocks[index] = bs
}

// emitText appends to the assembled content and streams it as one content delta.
func (s *anthToChatStream) emitText(t string) {
	if t == "" {
		return
	}
	s.content.WriteString(t)
	s.send(s.chunk(map[string]interface{}{"content": t}, nil))
}

func (s *anthToChatStream) handleBlockDelta(index int, delta map[string]interface{}) {
	bs := s.blocks[index]
	if bs == nil || delta == nil || bs.kind == cbkDropped {
		return
	}
	switch jsonutil.ObjStr(delta, "type") {
	case "text_delta":
		t := jsonutil.ObjStr(delta, "text")
		bs.accum += t
		if bs.heldText {
			// Preamble fragments not all in yet → keep holding; once diverged, strip and send the remainder as one delta.
			if holdSearchQueryEchoText(bs.accum) {
				return
			}
			rest := stripSearchQueryEcho(bs.accum)
			bs.heldText = false
			s.emitText(rest)
			return
		}
		s.emitText(t)
	case "thinking_delta":
		t := jsonutil.ObjStr(delta, "thinking")
		bs.accum += t
		if t != "" {
			s.reasoning.WriteString(t)
			// xAI convention: reasoning travels as reasoning_content deltas.
			s.send(s.chunk(map[string]interface{}{"reasoning_content": t}, nil))
		}
	case "input_json_delta":
		if bs.kind != cbkToolUse {
			return
		}
		t := jsonutil.ObjStr(delta, "partial_json")
		bs.accum += t
		if t != "" {
			bs.sentArgs = true
			s.send(s.chunk(map[string]interface{}{"tool_calls": []interface{}{map[string]interface{}{
				"index": bs.toolIndex, "function": map[string]interface{}{"arguments": t},
			}}}, nil))
		}
	case "signature_delta":
		// Signatures only matter for Anthropic replay; Chat has no envelope.
	}
}

func (s *anthToChatStream) handleBlockStop(index int) {
	bs := s.blocks[index]
	if bs == nil {
		return
	}
	delete(s.blocks, index)
	switch bs.kind {
	case cbkText:
		if bs.heldText {
			// Held until block end: stripped echo/preamble empty → the whole block is dropped;
			// otherwise the full text ships as one delta.
			if rest := stripSearchQueryEcho(bs.accum); strings.TrimSpace(rest) != "" {
				s.emitText(rest)
			}
			bs.heldText = false
		}
	case cbkThinking:
		// Nothing to close: reasoning_content has no terminator event.
	case cbkToolUse:
		args := bs.accum
		if args == "" {
			args = bs.startInput
		}
		if args == "" {
			args = "{}"
		}
		if !bs.sentArgs {
			// No argument fragments went out (non-streaming upstream or start-only input):
			// send the complete arguments as one fragment so streaming clients see them.
			s.send(s.chunk(map[string]interface{}{"tool_calls": []interface{}{map[string]interface{}{
				"index": bs.toolIndex, "function": map[string]interface{}{"arguments": args},
			}}}, nil))
		}
		s.toolCalls = append(s.toolCalls, map[string]interface{}{
			"id": bs.callID, "type": "function",
			"function": map[string]interface{}{"name": bs.name, "arguments": args},
		})
	}
}

func (s *anthToChatStream) handleMessageStop() {
	if s.completed || !s.started {
		return
	}
	s.completed = true
	s.send(s.chunk(map[string]interface{}{}, s.finishReason()))
	if s.includeUsage {
		// OpenAI's canonical usage chunk: empty choices, usage only.
		s.send(map[string]interface{}{
			"id": s.id, "object": "chat.completion.chunk", "created": 0, "model": s.model,
			"choices": []interface{}{}, "usage": buildChatUsage(s.usage),
		})
	}
	s.sendDone()
}

func (s *anthToChatStream) handleError(data map[string]interface{}) {
	errObj := jsonutil.AsObj(data["error"])
	msg := jsonutil.ObjStr(errObj, "message")
	if msg == "" {
		msg = "upstream stream error"
	}
	typ := jsonutil.ObjStr(errObj, "type")
	if typ == "" {
		typ = "api_error"
	}
	s.errorType, s.errorMsg = typ, msg
	s.completed = true
	s.send(map[string]interface{}{"error": map[string]interface{}{"type": typ, "message": msg}})
}

// finishReason maps the Anthropic stop_reason to Chat's finish_reason.
func (s *anthToChatStream) finishReason() string {
	switch s.stopReason {
	case "tool_use":
		return "tool_calls"
	case "max_tokens", "model_context_window_exceeded":
		return "length"
	case "refusal":
		return "content_filter"
	}
	return "stop"
}

// buildChatCompletion assembles the one-shot chat.completion object for stream:false clients.
func (s *anthToChatStream) buildChatCompletion() map[string]interface{} {
	msg := map[string]interface{}{"role": "assistant"}
	if content := s.content.String(); content != "" {
		msg["content"] = content
	} else if len(s.toolCalls) > 0 {
		msg["content"] = nil
	} else {
		msg["content"] = ""
	}
	if s.reasoning.Len() > 0 {
		msg["reasoning_content"] = s.reasoning.String()
	}
	if len(s.toolCalls) > 0 {
		tcs := make([]interface{}, 0, len(s.toolCalls))
		for _, tc := range s.toolCalls {
			tcs = append(tcs, tc)
		}
		msg["tool_calls"] = tcs
	}
	return map[string]interface{}{
		"id": s.id, "object": "chat.completion", "created": 0, "model": s.model,
		"choices": []interface{}{map[string]interface{}{
			"index": 0, "message": msg, "finish_reason": s.finishReason(),
		}},
		"usage": buildChatUsage(s.usage),
	}
}

// buildChatUsage converts Anthropic usage to Chat usage. Anthropic's input_tokens
// excludes cache; Chat reports the total prompt with cache as a details subset.
func buildChatUsage(usage map[string]interface{}) map[string]interface{} {
	fresh := jsonutil.ToInt64(usage["input_tokens"])
	output := jsonutil.ToInt64(usage["output_tokens"])
	cacheRead := jsonutil.ToInt64(usage["cache_read_input_tokens"])
	cacheCreation := jsonutil.ToInt64(usage["cache_creation_input_tokens"])
	prompt := fresh + cacheRead + cacheCreation
	result := map[string]interface{}{
		"prompt_tokens":     prompt,
		"completion_tokens": output,
		"total_tokens":      prompt + output,
	}
	promptDetails := map[string]interface{}{"cached_tokens": cacheRead}
	if cacheCreation > 0 {
		promptDetails["cache_write_tokens"] = cacheCreation
	}
	result["prompt_tokens_details"] = promptDetails
	var reasoning int64
	if d := jsonutil.AsObj(usage["output_tokens_details"]); d != nil {
		reasoning = jsonutil.ToInt64(d["thinking_tokens"])
	}
	result["completion_tokens_details"] = map[string]interface{}{"reasoning_tokens": reasoning}
	return result
}

// feedAnthropicMessage replays a complete Anthropic message JSON through the state
// machine as synthesized events, for the buffered path (the upstream answered a
// streaming request with one-shot JSON). With emit active this produces the full
// chunk sequence live; otherwise it only fills the state for buildChatCompletion.
func feedAnthropicMessage(conv *anthToChatStream, msg map[string]interface{}) {
	conv.handleEvent("message_start", map[string]interface{}{"message": msg})
	for i, b := range jsonutil.AsArr(msg["content"]) {
		blk := jsonutil.AsObj(b)
		if blk == nil {
			continue
		}
		typ := jsonutil.ObjStr(blk, "type")
		startBlk := blk
		if typ == "text" || typ == "thinking" {
			// The text arrives through a synthesized delta below; an empty start block
			// keeps the state machine from counting the content twice.
			startBlk = map[string]interface{}{"type": typ}
			if sig := jsonutil.ObjStr(blk, "signature"); sig != "" && typ == "thinking" {
				startBlk["signature"] = sig
			}
		}
		conv.handleEvent("content_block_start", map[string]interface{}{
			"index": i, "content_block": startBlk,
		})
		switch typ {
		case "text":
			if t := jsonutil.ObjStr(blk, "text"); t != "" {
				conv.handleEvent("content_block_delta", map[string]interface{}{
					"index": i, "delta": map[string]interface{}{"type": "text_delta", "text": t},
				})
			}
		case "thinking":
			if t := jsonutil.ObjStr(blk, "thinking"); t != "" {
				conv.handleEvent("content_block_delta", map[string]interface{}{
					"index": i, "delta": map[string]interface{}{"type": "thinking_delta", "thinking": t},
				})
			}
		}
		conv.handleEvent("content_block_stop", map[string]interface{}{"index": i})
	}
	md := map[string]interface{}{"type": "message_delta"}
	if sr := jsonutil.ObjStr(msg, "stop_reason"); sr != "" {
		md["delta"] = map[string]interface{}{"stop_reason": sr}
	}
	if u := jsonutil.AsObj(msg["usage"]); u != nil {
		md["usage"] = u
	}
	conv.handleEvent("message_delta", md)
	conv.handleEvent("message_stop", map[string]interface{}{})
}

// ---- Translating ResponseWriter ----

// chatTranslatingWriter sits between the main pipeline and the Chat Completions
// client: 200+SSE → live chunk translation; 200+JSON → buffered wholesale
// conversion; non-200 → Anthropic error JSON converted to a Chat error JSON.
type chatTranslatingWriter struct {
	dst          http.ResponseWriter
	clientStream bool
	model        string

	header http.Header
	status int

	mode    int
	buf     []byte
	conv    *anthToChatStream
	flusher http.Flusher

	headWritten bool

	downFlight FlightTap
}

func newChatTranslatingWriter(dst http.ResponseWriter, clientStream, includeUsage bool, model string) *chatTranslatingWriter {
	tw := &chatTranslatingWriter{
		dst:          dst,
		clientStream: clientStream,
		model:        model,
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
	tw.conv = newAnthToChatStream(emit, model, includeUsage)
	return tw
}

func (tw *chatTranslatingWriter) Header() http.Header { return tw.header }

// SetDownTap mirrors translatingWriter.SetDownTap: the main handler injects the
// downstream-side recording hooks after flight creation.
func (tw *chatTranslatingWriter) SetDownTap(f FlightTap) {
	tw.dst = tapResponseWriter{ResponseWriter: tw.dst, tap: f.AppendContentDown}
	tw.downFlight = f
}

func (tw *chatTranslatingWriter) WriteHeader(status int) { tw.status = status }

func (tw *chatTranslatingWriter) writeDstHeader(status int, contentType string) {
	h := tw.dst.Header()
	h.Set("Content-Type", contentType)
	if strings.HasPrefix(contentType, "text/event-stream") {
		h.Set("Cache-Control", "no-cache")
		h.Set("Connection", "keep-alive")
	}
	tw.dst.WriteHeader(status)
}

func (tw *chatTranslatingWriter) Write(p []byte) (int, error) {
	if tw.status == 0 {
		tw.status = http.StatusOK
	}
	if tw.mode == modeUndecided {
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

func (tw *chatTranslatingWriter) handleSSEBlock(block []byte) {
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
		log.Printf("[Chat] failed to parse SSE data (event=%s): %v", event, err)
		return
	}
	tw.conv.handleEvent(event, data)
}

// finish is called after the main pipeline returns: flush the remainder, wrap up per mode.
func (tw *chatTranslatingWriter) finish() {
	switch tw.mode {
	case modeSSE:
		if len(bytes.TrimSpace(tw.buf)) > 0 {
			tw.handleSSEBlock(tw.buf)
			tw.buf = nil
		}
		if !tw.conv.completed {
			if tw.headWritten {
				// Stream broke midway: the client gets a definite terminal error event.
				tw.conv.handleError(map[string]interface{}{
					"error": map[string]interface{}{"type": "api_error", "message": "upstream stream interrupted"},
				})
			} else {
				// Nothing reached the client (the stream died before message_start):
				// answer with a real HTTP error instead of an empty 200 that the
				// client renders as an empty turn.
				writeChatError(tw.dst, http.StatusBadGateway, "api_error", "upstream stream interrupted")
				return
			}
		}
		if !tw.clientStream {
			if tw.conv.errorType != "" || !tw.conv.completed {
				typ, msg := tw.conv.errorType, tw.conv.errorMsg
				if typ == "" {
					typ, msg = "api_error", "upstream stream interrupted"
				}
				writeChatError(tw.dst, http.StatusBadGateway, typ, msg)
				return
			}
			b, _ := json.Marshal(tw.conv.buildChatCompletion())
			tw.writeDstHeader(http.StatusOK, "application/json")
			_, _ = tw.dst.Write(b)
		}
	case modeBuffered:
		tw.finishBuffered()
	default:
		writeChatError(tw.dst, http.StatusBadGateway, "api_error", "no upstream response")
	}
}

// finishBuffered handles the buffered path: error bodies convert to Chat errors;
// 200 JSON converts wholesale to a chat.completion (or the full chunk sequence for
// streaming clients).
func (tw *chatTranslatingWriter) finishBuffered() {
	if tw.status != http.StatusOK {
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
		writeChatError(tw.dst, tw.status, typ, msg)
		return
	}
	var msg map[string]interface{}
	if err := json.Unmarshal(tw.buf, &msg); err != nil {
		writeChatError(tw.dst, http.StatusBadGateway, "api_error", "invalid upstream JSON: "+err.Error())
		return
	}
	feedAnthropicMessage(tw.conv, msg)
	if !tw.clientStream {
		b, _ := json.Marshal(tw.conv.buildChatCompletion())
		tw.writeDstHeader(http.StatusOK, "application/json")
		_, _ = tw.dst.Write(b)
	}
}
