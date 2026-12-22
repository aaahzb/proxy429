package translate

import (
	"encoding/json"
	"fmt"
	"io"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestPortGoldenTranslateStreams(t *testing.T) {
	if tSkipGoldenEnv() {
		return
	}

	dsmlText := `<｜DSML｜tool_calls><｜DSML｜invoke name="get_weather"><｜DSML｜parameter name="city" string="true">北京</｜DSML｜parameter></｜DSML｜invoke></｜DSML｜tool_calls>`
	mkTextStream := func(text string) string {
		var sb strings.Builder
		sb.WriteString("event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_dsml\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"deepseek-v3.2\",\"content\":[],\"usage\":{\"input_tokens\":12,\"output_tokens\":1}}}\n\n")
		sb.WriteString("event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n")
		runes := []rune(text)
		for i := 0; i < len(runes); i += 9 {
			end := i + 9
			if end > len(runes) {
				end = len(runes)
			}
			b, _ := json.Marshal(map[string]any{"type": "content_block_delta", "index": 0, "delta": map[string]any{"type": "text_delta", "text": string(runes[i:end])}})
			sb.WriteString("event: content_block_delta\ndata: " + string(b) + "\n\n")
		}
		sb.WriteString("event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n")
		sb.WriteString("event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":60}}\n\n")
		sb.WriteString("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n")
		return sb.String()
	}

	interrupted := "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_p\",\"model\":\"m\",\"usage\":{\"input_tokens\":1}}}\n\n" +
		"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n" +
		"data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"半\"}}\n\n"

	toolsForReg := []interface{}{
		map[string]interface{}{"type": "function", "name": "get_weather", "parameters": map[string]interface{}{"type": "object"}},
		map[string]interface{}{"type": "namespace", "name": "ns", "tools": []interface{}{map[string]interface{}{"type": "function", "name": "doit"}}},
		map[string]interface{}{"type": "custom", "name": "apply_patch"},
	}
	reg := buildToolRegistry(toolsForReg)

	streams := map[string]string{
		"all_blocks":       testSSEAllBlocks(),
		"chat_test":        chatTestSSE(),
		"interrupted":      interrupted,
		"dsml_text":        mkTextStream(dsmlText),
		"dsml_prose_mix":   mkTextStream("Let me check. " + dsmlText + " Done."),
		"empty_search_tri": testSSEEmptySearchTriplet(),
		"streamed_search":  testSSEStreamedQuerySearch(),
	}

	models := []string{"gpt-5-codex", "grok-4.6"}
	chunkSizes := []int{-1, 1, 37} // -1 = whole body

	var rows []map[string]any
	addRow := func(r map[string]any) {
		rows = append(rows, r)
	}

	sKeys := []string{"all_blocks", "chat_test", "interrupted", "dsml_text", "dsml_prose_mix", "empty_search_tri", "streamed_search"}
	for _, sname := range sKeys {
		sbody := streams[sname]
		// Skip raw search envelope fixtures for non-deterministic time if they seal envelopes;
		// triple is nil on default writer so sealing is skipped, making output deterministic.
		for _, model := range models {
			for _, cs := range chunkSizes {
				for _, stripThink := range []bool{false, true} {
					for _, clientStream := range []bool{true, false} {
						sname, sbody, model, cs, stripThink, clientStream := sname, sbody, model, cs, stripThink, clientStream

						// Responses writer
						func() {
							defer func() { _ = recover() }()
							rec := httptest.NewRecorder()
							tw := newTranslatingWriter(rec, clientStream, model, reg)
							tw.stripThinking = stripThink
							tw.conv.stripThinking = stripThink
							tw.Header().Set("Content-Type", "text/event-stream")
							tw.WriteHeader(200)
							b := []byte(sbody)
							if cs <= 0 {
								_, _ = tw.Write(b)
							} else {
								for i := 0; i < len(b); i += cs {
									end := i + cs
									if end > len(b) {
										end = len(b)
									}
									_, _ = tw.Write(b[i:end])
								}
							}
							tw.finish()
							res := rec.Result()
							body, _ := io.ReadAll(res.Body)
							addRow(map[string]any{
								"writer": "responses", "stream": sname, "model": model, "chunk_size": cs,
								"strip_thinking": stripThink, "client_stream": clientStream,
								"want": map[string]any{
									"status": res.StatusCode, "headers": map[string][]string(res.Header),
									"body_b64": tB64b(body),
								},
							})
						}()

						// Chat writer (only stripThink=false to bound volume, plus one strip variant)
						if !stripThink || clientStream {
							for _, incUsage := range []bool{false, true} {
								func() {
									defer func() { _ = recover() }()
									rec := httptest.NewRecorder()
									tw := newChatTranslatingWriter(rec, clientStream, incUsage, model)
									tw.conv.stripThinking = stripThink
									tw.Header().Set("Content-Type", "text/event-stream")
									tw.WriteHeader(200)
									b := []byte(sbody)
									if cs <= 0 {
										_, _ = tw.Write(b)
									} else {
										for i := 0; i < len(b); i += cs {
											end := i + cs
											if end > len(b) {
												end = len(b)
											}
											_, _ = tw.Write(b[i:end])
										}
									}
									tw.finish()
									res := rec.Result()
									body, _ := io.ReadAll(res.Body)
									addRow(map[string]any{
										"writer": "chat", "stream": sname, "model": model, "chunk_size": cs,
										"strip_thinking": stripThink, "client_stream": clientStream, "include_usage": incUsage,
										"want": map[string]any{
											"status": res.StatusCode, "headers": map[string][]string(res.Header),
											"body_b64": tB64b(body),
										},
									})
								}()
							}
						}
					}
				}
			}
		}
	}

	// Buffered JSON responses (non-SSE content type) incl error status
	bufCases := []struct {
		ct   string
		code int
		body string
	}{
		{"application/json", 200, `{"id":"msg_x","type":"message","role":"assistant","model":"deepseek-v4","content":[{"type":"text","text":"hi"},{"type":"tool_use","id":"t1","name":"get_weather","input":{"a":1}}],"stop_reason":"tool_use","usage":{"input_tokens":5,"output_tokens":2}}`},
		{"application/json", 200, `{"id":"msg_t","type":"message","role":"assistant","model":"m","content":[{"type":"thinking","thinking":"th","signature":"sg"},{"type":"text","text":"out"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":4}}`},
		{"application/json", 400, `{"error":{"type":"invalid_request_error","message":"nope"}}`},
		{"text/event-stream", 429, `event: error` + "\n" + `data: {"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}` + "\n\n"},
	}
	for bi, bc := range bufCases {
		for _, clientStream := range []bool{true, false} {
			for _, mode := range []string{"responses", "chat"} {
				bi, bc, clientStream, mode := bi, bc, clientStream, mode
				func() {
					defer func() { _ = recover() }()
					rec := httptest.NewRecorder()
					var w interface {
						Header() httpHeader
					}
					_ = w
					if mode == "responses" {
						tw := newTranslatingWriter(rec, clientStream, "gpt-5-codex", reg)
						tw.Header().Set("Content-Type", bc.ct)
						tw.WriteHeader(bc.code)
						_, _ = tw.Write([]byte(bc.body))
						tw.finish()
					} else {
						tw := newChatTranslatingWriter(rec, clientStream, true, "grok-4.6")
						tw.Header().Set("Content-Type", bc.ct)
						tw.WriteHeader(bc.code)
						_, _ = tw.Write([]byte(bc.body))
						tw.finish()
					}
					res := rec.Result()
					body, _ := io.ReadAll(res.Body)
					addRow(map[string]any{
						"writer": mode, "buf_case": bi, "ct": bc.ct, "upstream_status": bc.code, "client_stream": clientStream,
						"body_in_b64": tB64b([]byte(bc.body)),
						"want": map[string]any{
							"status": res.StatusCode, "headers": map[string][]string(res.Header), "body_b64": tB64b(body),
						},
					})
				}()
			}
		}
	}

	tWrite(t, "translate__stream_traces", rows)
	_ = fmt.Sprint
}
