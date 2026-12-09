package translate

// chat.go — OpenAI Chat Completions translation lane on the Responses listener port.
// Grok Build's built-in models, when pointed at a custom endpoint via
// [endpoints] xai_api_base_url, speak OpenAI Chat Completions (captured from 1.0.100:
// POST /v1/chat/completions, SSE with stream_options.include_usage, nested
// function tools). This front end converts the request into the Responses shape
// and reuses responsesToAnthropicTriple, so routing, thinking decisions, tool
// conversion and convertOff2Low all behave exactly like the Responses lane; the
// return side lives in chat_stream.go.

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"proxy429/internal/config"
	"proxy429/internal/jsonutil"
	"proxy429/internal/platform"
	"strings"
)

// ChatCompletionsHandler returns the Chat Completions entry point, with the main proxy pipeline injected as next.
func ChatCompletionsHandler(next http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		serveChatCompletions(next, w, r)
	}
}

func serveChatCompletions(next http.HandlerFunc, w http.ResponseWriter, r *http.Request) {
	c := config.Current()
	if !platform.IsLocalRequest(r) {
		http.Error(w, "forbidden (local only)", http.StatusForbidden)
		return
	}
	if r.Method == http.MethodHead {
		w.WriteHeader(http.StatusOK)
		return
	}
	if r.Method != http.MethodPost {
		writeChatError(w, http.StatusMethodNotAllowed, "invalid_request_error", "only POST is supported")
		return
	}
	raw, err := io.ReadAll(r.Body)
	if err != nil {
		writeChatError(w, http.StatusBadRequest, "invalid_request_error", "read body failed")
		return
	}
	r.Body.Close()
	var body map[string]interface{}
	if err := json.Unmarshal(raw, &body); err != nil {
		writeChatError(w, http.StatusBadRequest, "invalid_request_error", "invalid JSON: "+err.Error())
		return
	}

	clientStream, _ := body["stream"].(bool)
	includeUsage := false
	if so := jsonutil.AsObj(body["stream_options"]); so != nil {
		includeUsage, _ = so["include_usage"].(bool)
	}
	origModel, _ := body["model"].(string)

	// Same route-declared thinking shape and convertOff2Low scope as the Responses lane
	// (the decision inputs are only the client model name and the matched route).
	thinkStyle := ""
	off2Low := ""
	if rr := config.MatchRouteRule(c, origModel); rr != nil {
		thinkStyle = config.EffectiveRouteThinking(c, rr)
		off2Low = config.EffectiveConvertOff2Low(c, rr.ConvertOff2Low, rr.Presence.Written("convertOff2Low", rr.ConvertOff2Low != ""), rr.NoLazyApply)
	}
	if origModel == "fast_route" && c.FastRoute != nil {
		off2Low = config.EffectiveConvertOff2Low(c, c.FastRoute.ConvertOff2Low, c.FastRoute.Presence.Written("convertOff2Low", c.FastRoute.ConvertOff2Low != ""), c.FastRoute.NoLazyApply)
	}

	// Chat → Responses shape → the shared Anthropic conversion. No search replay context:
	// Chat clients never receive search envelopes, so there is nothing to restore from
	// history; the envelope prediction triple is likewise unnecessary (nil = no envelopes).
	anth, _, n2l, err := responsesToAnthropicTriple(chatToResponses(body), nil, nil, thinkStyle, off2Low == "translate" || off2Low == "all", config.AllowNoThinkBlock4Anthropic(c), c != nil && c.KeepMidConversationDeveloper)
	if err != nil {
		writeChatError(w, http.StatusBadRequest, "invalid_request_error", err.Error())
		return
	}
	anth["stream"] = true
	if fr := c.FastRoute; fr != nil && fr.URL != "" && fr.Model != "" && origModel == "fast_route" {
		anth["speed"] = "fast"
	}
	newBody, err := json.Marshal(anth)
	if err != nil {
		writeChatError(w, http.StatusInternalServerError, "api_error", "marshal converted body failed")
		return
	}

	r2 := r.Clone(r.Context())
	r2 = r2.WithContext(context.WithValue(r2.Context(), CtxKeyTranslated, TranslatedChat))
	if n2l != N2LNone {
		r2 = r2.WithContext(context.WithValue(r2.Context(), CtxKeyNone2Low, n2l))
	}
	// Dual-link recording: the downstream Chat original rides along for reqDown (always
	// different from the translated Anthropic body, so always stored).
	r2 = r2.WithContext(context.WithValue(r2.Context(), CtxKeyReqDown, raw))
	r2.Method = http.MethodPost
	r2.URL.Path = "/v1/messages"
	r2.Body = io.NopCloser(bytes.NewReader(newBody))
	r2.ContentLength = int64(len(newBody))
	r2.Header = http.Header{}
	r2.Header.Set("Content-Type", "application/json")
	r2.Header.Set("Anthropic-Version", "2023-06-01")
	if v := r.Header.Get("Authorization"); v != "" {
		r2.Header.Set("Authorization", v)
	}
	if v := r.Header.Get("X-Api-Key"); v != "" {
		r2.Header.Set("X-Api-Key", v)
	}

	tw := newChatTranslatingWriter(w, clientStream, includeUsage, origModel)
	tw.conv.stripThinking = n2l == N2LStealth
	next(tw, r2)
	tw.finish()
	if tw.downFlight != nil {
		tw.downFlight.RefreshArchivedDown()
	}
}

// writeChatError returns an OpenAI-style error JSON ({"error":{type,message}}).
func writeChatError(w http.ResponseWriter, status int, typ, msg string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]interface{}{
		"error": map[string]interface{}{"type": typ, "message": msg},
	})
}

// ---- Request translation: Chat Completions → Responses shape ----

// chatToResponses converts a Chat Completions request body into the Responses-shaped
// body consumed by responsesToAnthropicTriple: messages become role items plus
// function_call/function_call_output items, nested function tools flatten, and the
// sampling/reasoning fields carry over.
func chatToResponses(body map[string]interface{}) map[string]interface{} {
	out := map[string]interface{}{}
	if m := jsonutil.ObjStr(body, "model"); m != "" {
		out["model"] = m
	}

	var input []interface{}
	for _, it := range jsonutil.AsArr(body["messages"]) {
		m := jsonutil.AsObj(it)
		if m == nil {
			continue
		}
		switch role := jsonutil.ObjStr(m, "role"); role {
		case "system", "developer":
			if text := chatTextContent(m["content"]); isMeaningfulText(text) {
				input = append(input, map[string]interface{}{"role": "system", "content": text})
			}
		case "user", "assistant":
			if parts := chatContentParts(m["content"]); len(parts) > 0 {
				input = append(input, map[string]interface{}{"role": role, "content": parts})
			}
			if role == "assistant" {
				// Assistant tool_calls replay as function_call items (the shared converter merges them
				// into the preceding assistant turn and resolves arguments from the JSON string).
				for _, tc := range jsonutil.AsArr(m["tool_calls"]) {
					tcm := jsonutil.AsObj(tc)
					if tcm == nil {
						continue
					}
					fn := jsonutil.AsObj(tcm["function"])
					input = append(input, map[string]interface{}{
						"type":      "function_call",
						"call_id":   jsonutil.ObjStr(tcm, "id"),
						"name":      jsonutil.ObjStr(fn, "name"),
						"arguments": jsonutil.ObjStr(fn, "arguments"),
					})
				}
			}
		case "tool":
			input = append(input, map[string]interface{}{
				"type":    "function_call_output",
				"call_id": jsonutil.ObjStr(m, "tool_call_id"),
				"output":  chatToolOutput(m["content"]),
			})
		}
	}
	if len(input) > 0 {
		out["input"] = input
	}

	// Tools: Chat's only tool kind is the nested function definition; flatten to the
	// Responses function shape the shared registry consumes. Other kinds (hosted
	// tools) have no Chat representation and are left out.
	tools := jsonutil.AsArr(body["tools"])
	if len(tools) > 0 {
		var conv []interface{}
		for _, ti := range tools {
			t := jsonutil.AsObj(ti)
			if t == nil || jsonutil.ObjStr(t, "type") != "function" {
				continue
			}
			fn := jsonutil.AsObj(t["function"])
			name := jsonutil.ObjStr(fn, "name")
			if name == "" {
				continue
			}
			ct := map[string]interface{}{"type": "function", "name": name, "parameters": map[string]interface{}{"type": "object"}}
			if d := jsonutil.ObjStr(fn, "description"); d != "" {
				ct["description"] = d
			}
			if p := jsonutil.AsObj(fn["parameters"]); p != nil {
				ct["parameters"] = p
			}
			if v, ok := fn["strict"]; ok {
				ct["strict"] = v
			}
			conv = append(conv, ct)
		}
		if len(conv) > 0 {
			out["tools"] = conv
		}
	}
	if tc, ok := body["tool_choice"]; ok && tc != nil {
		out["tool_choice"] = chatToolChoiceToResponses(tc)
	}
	if v, ok := body["parallel_tool_calls"]; ok {
		out["parallel_tool_calls"] = v
	}

	maxTokens := jsonutil.ToInt64(body["max_completion_tokens"])
	if maxTokens <= 0 {
		maxTokens = jsonutil.ToInt64(body["max_tokens"])
	}
	if maxTokens > 0 {
		out["max_output_tokens"] = maxTokens
	}
	if v, ok := body["temperature"]; ok {
		out["temperature"] = v
	}
	if v, ok := body["top_p"]; ok {
		out["top_p"] = v
	}
	if r := jsonutil.AsObj(body["reasoning"]); r != nil {
		out["reasoning"] = r
	}
	if e := jsonutil.ObjStr(body, "reasoning_effort"); e != "" {
		out["reasoning"] = map[string]interface{}{"effort": e}
	}
	return out
}

// chatTextContent flattens a Chat content value (string or text-parts array) into
// one string, used for system/developer messages.
func chatTextContent(content interface{}) string {
	switch c := content.(type) {
	case string:
		return c
	case []interface{}:
		var parts []string
		for _, p := range c {
			pm := jsonutil.AsObj(p)
			switch jsonutil.ObjStr(pm, "type") {
			case "text", "input_text":
				if t := jsonutil.ObjStr(pm, "text"); isMeaningfulText(t) {
					parts = append(parts, t)
				}
			}
		}
		return strings.Join(parts, "\n")
	}
	return ""
}

// chatContentParts converts a Chat content value (string or parts array) into the
// Responses parts the shared converter accepts: text → input_text, image_url →
// input_image (either {url} or a bare URL string).
func chatContentParts(content interface{}) []interface{} {
	switch c := content.(type) {
	case string:
		if !isMeaningfulText(c) {
			return nil
		}
		return []interface{}{map[string]interface{}{"type": "input_text", "text": c}}
	case []interface{}:
		var parts []interface{}
		for _, p := range c {
			pm := jsonutil.AsObj(p)
			if pm == nil {
				continue
			}
			switch jsonutil.ObjStr(pm, "type") {
			case "text", "input_text":
				if t := jsonutil.ObjStr(pm, "text"); isMeaningfulText(t) {
					parts = append(parts, map[string]interface{}{"type": "input_text", "text": t})
				}
			case "image_url":
				url := jsonutil.ObjStr(pm, "image_url")
				if url == "" {
					url = jsonutil.ObjStr(jsonutil.AsObj(pm["image_url"]), "url")
				}
				if url != "" {
					parts = append(parts, map[string]interface{}{"type": "input_image", "image_url": url})
				}
			}
		}
		return parts
	}
	return nil
}

// chatToolOutput converts a tool-role message's content into a function_call_output
// output: strings pass through; part arrays keep their text parts.
func chatToolOutput(content interface{}) interface{} {
	switch c := content.(type) {
	case string:
		return c
	case []interface{}:
		var parts []interface{}
		for _, p := range c {
			pm := jsonutil.AsObj(p)
			switch jsonutil.ObjStr(pm, "type") {
			case "text", "input_text":
				if t := jsonutil.ObjStr(pm, "text"); t != "" {
					parts = append(parts, map[string]interface{}{"type": "input_text", "text": t})
				}
			}
		}
		if len(parts) > 0 {
			return parts
		}
		return ""
	}
	return ""
}

// chatToolChoiceToResponses converts Chat's tool_choice ({type:"function",function:{name}}
// or a bare keyword) into the Responses shape mapToolChoiceToAnthropic consumes.
func chatToolChoiceToResponses(tc interface{}) interface{} {
	switch v := tc.(type) {
	case string:
		return v
	case map[string]interface{}:
		if fn := jsonutil.AsObj(v["function"]); fn != nil {
			if n := jsonutil.ObjStr(fn, "name"); n != "" {
				return map[string]interface{}{"type": "function", "name": n}
			}
		}
	}
	return tc
}
