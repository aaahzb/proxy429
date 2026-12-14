package logview

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// extractJSFunc returns the source of a top-level function declaration, brace-matched. String literals
// (single and double quoted) are skipped while matching so a brace inside copy never unbalances the scan.
func extractJSFunc(src, name string) (string, bool) {
	start := strings.Index(src, "function "+name+"(")
	if start < 0 {
		return "", false
	}
	depth := 0
	for i := start; i < len(src); i++ {
		switch src[i] {
		case '\'', '"':
			q := src[i]
			for i++; i < len(src); i++ {
				if src[i] == '\\' {
					i++
					continue
				}
				if src[i] == q {
					break
				}
			}
		case '{':
			depth++
		case '}':
			depth--
			if depth == 0 {
				return src[start : i+1], true
			}
		}
	}
	return "", false
}

// TestParseSSEHTMLRendersSearchBlocks runs the page's real parser in node (skipped when node is absent,
// like the English syntax check) and pins the block types the output viewer must render — including the
// standalone search sub-agent's non-streaming shape, which used to drop server_tool_use and
// web_search_tool_result outright (live flight #107 rendered thinking + answer, no search block at all).
func TestParseSSEHTMLRendersSearchBlocks(t *testing.T) {
	node, err := exec.LookPath("node")
	if err != nil {
		t.Skip("node not on PATH; the string assertions in TestLogViewerParserCoversSearchBlocks are the backstop")
	}
	fn, ok := extractJSFunc(logViewerHTML, "parseSSEHTML")
	if !ok {
		t.Fatal("parseSSEHTML not found in the page source")
	}

	// Non-streaming Anthropic message, the live #107 shape: thinking, server_tool_use, two search
	// results, answer text.
	const nonStreaming = `{"id":"msg_1","type":"message","role":"assistant","model":"deepseek-flash","content":[{"type":"thinking","thinking":"let me search"},{"type":"server_tool_use","id":"call_1","name":"web_search","input":{"query":"上海 天气预报"},"caller":{"type":"direct"}},{"type":"web_search_tool_result","tool_use_id":"call_1","content":[{"type":"web_search_result","title":"上海当前天气","url":"https://example.com/a"},{"type":"web_search_result","title":"墨迹天气","url":"https://example.com/b"}]},{"type":"text","text":"以下是结果汇总"}]}`

	// The same response as an SSE stream.
	streaming := "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_2\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"usage\":{\"input_tokens\":10}}}\n\n" +
		"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n" +
		"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"let me search\"}}\n\n" +
		"event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n" +
		"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"call_1\",\"name\":\"web_search\",\"input\":{}}}\n\n" +
		"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"query\\\": \\\"上海 天气预报\\\"}\"}}\n\n" +
		"event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n" +
		"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"web_search_tool_result\",\"tool_use_id\":\"call_1\",\"content\":[{\"type\":\"web_search_result\",\"title\":\"上海当前天气\",\"url\":\"https://example.com/a\"},{\"type\":\"web_search_result\",\"title\":\"墨迹天气\",\"url\":\"https://example.com/b\"}]}}\n\n" +
		"event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":2}\n\n" +
		"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":3,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n" +
		"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":3,\"delta\":{\"type\":\"text_delta\",\"text\":\"以下是结果汇总\"}}\n\n" +
		"event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":3}\n\n" +
		"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"

	// A failed search: Anthropic sends the error object in place of the results array. Must render an
	// error block instead of throwing on a non-array map/length.
	const failedSearch = `{"type":"message","content":[{"type":"web_search_tool_result","tool_use_id":"call_9","content":{"type":"web_search_tool_result_error","error_code":"max_uses_exceeded"}}]}`

	// Responses passthrough, non-streaming: web_search_call with sources.
	const responsesSearch = `{"object":"response","output":[{"type":"web_search_call","id":"ws_1","action":{"query":"上海 天气","sources":[{"url":"https://example.com/c"}]}}]}`

	harness := fn + "\n" +
		"function esc(s){ return String(s).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;'); }\n" +
		"const cases = " + mustJSON(t, []map[string]any{
		{"name": "nonstream", "body": nonStreaming},
		{"name": "stream", "body": streaming},
		{"name": "failed", "body": failedSearch},
		{"name": "responses", "body": responsesSearch},
	}) + ";\n" +
		"process.stdout.write(JSON.stringify(cases.map(c => ({name: c.name, html: parseSSEHTML(c.body)}))));\n"

	dir := t.TempDir()
	path := filepath.Join(dir, "parse.js")
	if err := os.WriteFile(path, []byte(harness), 0o644); err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command(node, path).Output()
	if err != nil {
		t.Fatalf("node run failed: %v", err)
	}
	var got []struct {
		Name string `json:"name"`
		HTML string `json:"html"`
	}
	if err := json.Unmarshal(out, &got); err != nil {
		t.Fatalf("harness output is not JSON: %v (%s)", err, out)
	}
	byName := map[string]string{}
	for _, g := range got {
		byName[g.Name] = g.HTML
	}

	want := map[string][]string{
		// Both shapes must show the tool call and every search result, in order, plus the answer.
		"nonstream": {"ss-think", "ss-tool", "web_search", "上海 天气预报", "ss-search", "(2)", "上海当前天气", "墨迹天气", "ss-text", "以下是结果汇总"},
		"stream":    {"ss-think", "ss-tool", "web_search", "上海 天气预报", "ss-search", "(2)", "上海当前天气", "墨迹天气", "ss-text", "以下是结果汇总"},
		// A failed search is an error line naming the code, not a crash and not a silent drop.
		"failed":    {"ss-error", "max_uses_exceeded"},
		"responses": {"ss-search", "上海 天气", "https://example.com/c"},
	}
	for name, subs := range want {
		html := byName[name]
		if html == "" {
			t.Errorf("%s: no HTML produced", name)
			continue
		}
		for _, s := range subs {
			if !strings.Contains(html, s) {
				t.Errorf("%s: rendered output is missing %q: %s", name, s, html)
			}
		}
	}
}

func mustJSON(t *testing.T, v any) string {
	t.Helper()
	b, err := json.Marshal(v)
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}

// TestLogViewerParserCoversSearchBlocks is the no-node backstop: the parser source itself must carry
// the non-streaming search mappings and the defensive array checks.
func TestLogViewerParserCoversSearchBlocks(t *testing.T) {
	for _, want := range []string{
		`else if(c.type === 'tool_use' || c.type === 'server_tool_use') blocks.push({type:'tool', name:c.name||c.type, input: JSON.stringify(c.input||{})});`,
		`else if(c.type === 'web_search_tool_result') blocks.push(searchBlock(c.content));`,
		`function searchBlock(content){`,
		`if(Array.isArray(content)) return {type:'search', results: content};`,
		`var rs = Array.isArray(b.results) ? b.results : [];`,
	} {
		if !strings.Contains(logViewerHTML, want) {
			t.Errorf("parser is missing %q", want)
		}
	}
}
