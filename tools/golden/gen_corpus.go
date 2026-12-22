//go:build ignore

package main

import (
	"encoding/json"
	"fmt"
	"go/ast"
	"go/parser"
	"go/token"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
)

func main() {
	if len(os.Args) != 3 {
		fmt.Fprintln(os.Stderr, "usage: gen_corpus <go_repo> <out_corpus.json>")
		os.Exit(2)
	}
	repo := os.Args[1]
	outPath := os.Args[2]

	cmd := exec.Command("git", "-C", repo, "ls-files", "*_test.go")
	out, err := cmd.Output()
	if err != nil {
		panic(err)
	}
	fset := token.NewFileSet()

	jsonSet := map[string]bool{}
	sseSet := map[string]bool{}
	textSet := map[string]bool{}

	for _, rel := range strings.Split(strings.TrimSpace(string(out)), "\n") {
		if rel == "" {
			continue
		}
		p := filepath.Join(repo, filepath.FromSlash(rel))
		data, err := os.ReadFile(p)
		if err != nil {
			panic(err)
		}
		f, err := parser.ParseFile(fset, p, data, 0)
		if err != nil {
			fmt.Fprintf(os.Stderr, "skip parse %s: %v\n", rel, err)
			continue
		}
		ast.Inspect(f, func(n ast.Node) bool {
			lit, ok := n.(*ast.BasicLit)
			if !ok || lit.Kind != token.STRING {
				return true
			}
			s, err := strconv.Unquote(lit.Value)
			if err != nil {
				return true
			}
			trim := strings.TrimSpace(s)
			if len(s) > 0 && len(s) <= 200000 && (strings.HasPrefix(trim, "{") || strings.HasPrefix(trim, "[")) && json.Valid([]byte(s)) {
				jsonSet[s] = true
			}
			if len(s) > 0 && len(s) < 12000 && (strings.HasPrefix(trim, "data:") || strings.HasPrefix(trim, "event:") || strings.Contains(s, "\nevent:")) {
				sseSet[s] = true
			}
			if len(s) >= 1 && len(s) <= 4000 {
				textSet[s] = true
			}
			return true
		})
	}

	// Include the canonical example config verbatim.
	cfgPath := filepath.Join(repo, "internal", "config", "config.example.json")
	if b, err := os.ReadFile(cfgPath); err == nil && json.Valid(b) {
		jsonSet[string(b)] = true
	}

	// Add synthetic JSON documents exercising common proxy shapes.
	synthetic := []string{
		`{}`,
		`{"model":"claude-sonnet-4-5","max_tokens":1024,"messages":[{"role":"user","content":"hi"}]}`,
		`{"model":"claude-3-5-sonnet","max_tokens":2048,"stream":true,"thinking":{"type":"enabled","budget_tokens":1024},"messages":[{"role":"user","content":[{"type":"text","text":"hello"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo="}}]}]}`,
		`{"model":"claude-opus-4-5","thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"tools":[{"name":"web_search","type":"web_search_20250305"}],"messages":[{"role":"user","content":"search"}]}`,
		`{"model":"gpt-5.2","input":"hello","reasoning":{"effort":"high"},"tools":[{"type":"function","name":"f","parameters":{"type":"object"}}],"stream":true}`,
		`{"model":"gpt-5-codex","input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]},{"type":"reasoning","encrypted_content":"p429-ant-thinking-v1:AAAA"},{"type":"function_call","call_id":"c1","name":"ns__t","arguments":"{\"a\":1}"},{"type":"function_call_output","call_id":"c1","output":"ok"}],"tools":[{"type":"namespace","name":"ns","tools":[{"type":"function","name":"t","parameters":{"type":"object"}}]},{"type":"web_search"}]}`,
		"{\"a\":1,\"a\":2, \"b\" : [1, {\"model\":\"nested\"}], \"esc\\nkey\": \"x\\\"y\" }",
		"{\r\n  \"model\": \"m1\",\r\n  \"stream\": false,\r\n  \"metadata\": {\"user_id\": \"u1\"}\r\n}",
		`{"listen":"127.0.0.1:8080","upstream":"https://up.example.com","max_retries":3,"base_delay_s":1.5,"vars":{"U":"https://up.example.com"},"url":"$U"}`,
		`{"listen":"127.0.0.1:8080","upstream":"$UNDEF_VAR","vars":{}}`,
		`{"listen":"127.0.0.1:8080","vars":{"A":"x","B":"$A/y"},"upstream":"$B"}`,
		`{"listen":"127.0.0.1:8080","vars":{"A":"$B","B":"$A"},"upstream":"$A"}`,
		`{"routes":["claude-*","gpt-*"],"upstream":"https://up"}`,
		`{"routes":[{"pattern":"a*","pattern":"b*","url":"https://u1","text_only":false}],"lazyApply":{"url":"https://lazy","text_only":true}}`,
		`{"lazyApply":{"url":"https://lazy","model":"m"},"routes":[{"pattern":"a*"},{"pattern":"b*","noLazyApply":true},{"pattern":"c*","url":""}],"classifier_route":{},"fast_route":{"url":""}}`,
		`{"convertAlltoStream":true,"compactEffort":"mid","allowNoThinkBlock4Anthropic":false,"keepMidConversationDeveloper":true,"fixGrokTitleToolsMiss":true}`,
		`{"classifier_route":{"classifier_thinking":"low","classifier_thinking_cc":"off","classifier_thinking_codex":"inherit","classifier_thinking_grok":"high"},"convertOff2Low":"all"}`,
		`{"search_fallback":{"summary_mode":true,"summary_level":"high","summary_thinking":true,"claudeSearchThinking":"off","claudeSearchSummary":"forceMid","noBullshitOnEmptyStandaloneSearch":true}}`,
		`{"search_fallback":{"summary_mode":true,"claudeSearchSummary":"noForce","noBullshitOnEmptyStandaloneSearch":false},"routes":[{"pattern":"*","no_search":true,"claudeSearchSummary":"forceHigh","noBullshitOnEmptyStandaloneSearch":true}]}`,
		`{"upstream":"https://up","search_guard":true,"removedKey":1,"ui_lang":"zh","classifier_thinking_disabled":true,"translateNone2Low":true}`,
		`{"thinking":{"type":"disabled"},"max_tokens":4096,"model":"deepseek-v3.2","reasoning_effort":"none"}`,
		`{"thinking":{"type":"disabled"},"max_tokens":4096,"model":"glm-4.7"}`,
		`{"thinking":{"type":"disabled"},"max_tokens":2048,"model":"claude-opus-4-5"}`,
		`{"thinking":{"type":"enabled","budget_tokens":8000},"max_tokens":4096}`,
		`{"thinking":{"type":"enabled","budget_tokens":100},"max_tokens":4096}`,
		`{"system":"You are a helpful classifier. Answer only YES or NO.","messages":[{"role":"user","content":"ok"}]}`,
		`{"system":[{"type":"text","text":"You are Claude Code, Anthropic's official CLI."}],"metadata":{"user_id":"{\"device_id\":\"abc\",\"account_uuid\":\"def\",\"session_id\":\"sess-1\"}"},"messages":[{"role":"user","content":"<system-reminder>test</system-reminder>"}]}`,
		`{"metadata":{"user_id":"session_abc123"},"messages":[{"role":"user","content":"turn1"},{"role":"assistant","content":"reply1"},{"role":"user","content":"turn2"}]}`,
		`{"tools":[{"type":"web_search_20250305","name":"web_search","max_uses":3}],"messages":[{"role":"user","content":"search for rust"}]}`,
		`{"tools":[{"type":"function","function":{"name":"t","parameters":{}}}],"tool_choice":"auto"}`,
		`{"tools":[{"type":"web_search"}],"tool_choice":{"type":"web_search"},"input":[{"role":"developer","content":"snap1"},{"role":"user","content":"q"},{"role":"developer","content":"snap2"}]}`,
		`not json at all`,
		`[1,2,3]`,
		`{"unterminated":`,
		`{"a":1,"b":{"c":2},"d":`,
		`null`,
		`true`,
		`"just a string"`,
		`{"model":123,"stream":"yes","thinking":true}`,
		`{"pattern":"*","model":"claude-opus-4-5","api":"sk-route","url":"https://r.example.com/v1"}`,
	}
	for _, s := range synthetic {
		jsonSet[s] = true
	}

	textExtras := []string{
		"hello world", "<thinking>abc</thinking>answer", "claude-opus-4-5", "claude-sonnet-4-5-20250929",
		"gpt-5.2-codex", "gpt-5-mini", "kimi-k2-thinking", "deepseek-v3.2", "glm-4.7", "qwen3-max",
		"<｜DSML｜tool_calls>\n<｜DSML｜invoke name=\"get_weather\">\n<｜DSML｜parameter name=\"city\" string=\"true\">北京</｜DSML｜parameter>\n</｜DSML｜invoke>\n</｜DSML｜tool_calls>",
		"pre <DSML|tool_calls><DSML|invoke name=\"f\"><DSML|parameter name=\"x\">42</DSML|parameter></DSML|invoke></DSML|tool_calls> post",
		"<｜DSML｜tool_calls><｜DSML｜invoke name=\"f\"><｜DSML｜parameter name=\"obj\" string=\"false\">{\"a\":[1,2]}</｜DSML｜parameter></｜DSML｜invoke></｜DSML｜tool_calls>",
		"a < b and c <｜D not a tag <｜DSML｜too",
		"<html><head><title>Test Page</title><script>var x=1;</script><style>body{}</style></head><body><h1>Hello</h1><p>World &amp; Friends</p></body></html>",
		"2x rust borrow checker lifetime explained code",
		"UTC+8", "UTC-5", "+09:00", "-03:30", "Z", "GMT+2", "invalid",
	}
	for _, s := range textExtras {
		textSet[s] = true
		sseSet[s] = sseSet[s] // no-op
	}

	sseExtras := []string{
		`event: message_start`,
		`data: {"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-opus-4-5","content":[],"usage":{"input_tokens":100,"output_tokens":1,"cache_creation_input_tokens":20,"cache_read_input_tokens":300}}}`,
		`data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":42,"input_tokens":5}}`,
		`data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}`,
		`data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"think"}}`,
		`data: {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}`,
		`data: {"type":"content_block_stop","index":0}`,
		`data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}`,
		`data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hello"}}`,
		`data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"get_weather","input":{}}}`,
		`data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"city\":"}}`,
		`data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"BJ\"}"}}`,
		`data: {"type":"content_block_start","index":2,"content_block":{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search","input":{"query":"go"}}}`,
		`data: {"type":"response.created","response":{"id":"resp_1","created_at":1700000000,"model":"gpt-5","status":"in_progress","output":[]}}`,
		`data: {"type":"response.output_item.added","output_index":0,"item":{"id":"fc_1","type":"function_call","call_id":"call_1","name":"fn","arguments":""}}`,
		`data: {"type":"response.function_call_arguments.delta","item_id":"fc_1","output_index":0,"delta":"{\"a\":"}`,
		`data: {"type":"response.function_call_arguments.done","item_id":"fc_1","output_index":0,"arguments":"{\"a\":1}"}`,
		`data: {"type":"response.output_item.done","output_index":0,"item":{"id":"fc_1","type":"function_call","call_id":"call_1","name":"fn","arguments":"{\"a\":1}"}}`,
		`data: {"type":"response.completed","response":{"id":"resp_1","status":"completed","usage":{"input_tokens":120,"output_tokens":33,"input_tokens_details":{"cached_tokens":80},"output_tokens_details":{"reasoning_tokens":10}}}}`,
		`data: {"type":"response.output_item.done","output_index":1,"item":{"type":"web_search_call","id":"ws_1","status":"completed","action":{"type":"search","query":"rust"}}}`,
		`: ping`,
		`data: [DONE]`,
	}
	for _, s := range sseExtras {
		sseSet[s] = true
		textSet[s] = true
	}

	toSortedSlice := func(m map[string]bool) []string {
		out := make([]string, 0, len(m))
		for k := range m {
			out = append(out, k)
		}
		sort.Strings(out)
		return out
	}

	corpus := map[string][]string{
		"json_docs":     toSortedSlice(jsonSet),
		"sse_samples":   toSortedSlice(sseSet),
		"text_samples":  toSortedSlice(textSet),
	}
	b, err := json.Marshal(corpus)
	if err != nil {
		panic(err)
	}
	if err := os.MkdirAll(filepath.Dir(outPath), 0755); err != nil {
		panic(err)
	}
	if err := os.WriteFile(outPath, b, 0644); err != nil {
		panic(err)
	}
	fmt.Printf("corpus written: json_docs=%d sse_samples=%d text_samples=%d bytes=%d\n",
		len(corpus["json_docs"]), len(corpus["sse_samples"]), len(corpus["text_samples"]), len(b))
}
