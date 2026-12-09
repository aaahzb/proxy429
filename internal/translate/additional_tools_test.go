package translate

// additional_tools_test.go pins Codex's deferred-tool container: tool declarations arriving in a
// developer input item (type additional_tools) must join the registry and the upstream tools
// array exactly like the top-level tools field; namespace children may be function or custom.

import (
	"testing"

	"proxy429/internal/jsonutil"
)

func additionalToolsBody() (map[string]interface{}, []interface{}) {
	namespace := map[string]interface{}{
		"type": "namespace", "name": "functions", "description": "",
		"tools": []interface{}{
			map[string]interface{}{
				"type": "custom", "name": "exec", "description": "run js",
				"format": map[string]interface{}{"type": "grammar"},
			},
			map[string]interface{}{
				"type": "function", "name": "wait",
				"parameters": map[string]interface{}{
					"type":       "object",
					"properties": map[string]interface{}{"ms": map[string]interface{}{"type": "number"}},
				},
			},
		},
	}
	clock := map[string]interface{}{
		"type": "namespace", "name": "clock", "description": "",
		"tools": []interface{}{
			map[string]interface{}{
				"type": "function", "name": "sleep",
				"parameters": map[string]interface{}{"type": "object"},
			},
		},
	}
	body := map[string]interface{}{
		"model": "gpt-6.2-sol",
		"input": []interface{}{
			map[string]interface{}{"type": "additional_tools", "role": "developer", "tools": []interface{}{namespace, clock}},
			map[string]interface{}{
				"type": "message", "role": "user",
				"content": []interface{}{map[string]interface{}{"type": "input_text", "text": "hi"}},
			},
		},
	}
	return body, []interface{}{namespace, clock}
}

func TestResponsesToolsMergesAdditionalTools(t *testing.T) {
	body, _ := additionalToolsBody()
	top := map[string]interface{}{"type": "function", "name": "top_level", "parameters": map[string]interface{}{"type": "object"}}
	body["tools"] = []interface{}{top, map[string]interface{}{"type": "function", "name": "functions"}} // second: dedupe victim
	got := responsesTools(body)
	if len(got) != 3 {
		t.Fatalf("tools = %d, want 3 (top_level + functions + clock)", len(got))
	}
	if jsonutil.ObjStr(jsonutil.AsObj(got[0]), "name") != "top_level" ||
		jsonutil.ObjStr(jsonutil.AsObj(got[1]), "name") != "functions" ||
		jsonutil.ObjStr(jsonutil.AsObj(got[2]), "name") != "clock" {
		t.Fatalf("tool order = %#v", got)
	}
}

func TestResponsesToolsDedupesAdditionalAgainstTopLevel(t *testing.T) {
	body, namespaces := additionalToolsBody()
	body["tools"] = []interface{}{namespaces[0]} // same namespace at top level
	if got := responsesTools(body); len(got) != 2 {
		t.Fatalf("tools = %d, want 2 (namespace deduped, clock kept)", len(got))
	}
}

func TestNamespaceCustomToolRegistryAndReplay(t *testing.T) {
	body, _ := additionalToolsBody()
	reg := buildToolRegistry(responsesTools(body))

	anthNames := map[string]bool{}
	for _, raw := range reg.tools {
		anthNames[jsonutil.ObjStr(jsonutil.AsObj(raw), "name")] = true
	}
	for _, want := range []string{"functions__exec", "functions__wait", "clock__sleep"} {
		if !anthNames[want] {
			t.Errorf("upstream tools missing %q: %v", want, anthNames)
		}
	}
	spec, ok := reg.lookup("functions__exec")
	if !ok || spec.kind != tkCustom || spec.name != "exec" || spec.namespace != "functions" {
		t.Fatalf("functions__exec spec = %#v, ok=%v", spec, ok)
	}

	item := toolCallItemFromRegistry(reg, "ctc_1", "completed", "call_1", "functions__exec", `{"input":"text(1)"}`)
	if item["type"] != "custom_tool_call" || item["name"] != "exec" || item["namespace"] != "functions" || item["input"] != "text(1)" {
		t.Fatalf("custom call item = %#v", item)
	}

	msgs, err := convertInputToMessages([]interface{}{
		map[string]interface{}{"type": "custom_tool_call", "call_id": "call_1", "name": "exec", "namespace": "functions", "input": "text(1)"},
	}, reg, nil, nil)
	if err != nil {
		t.Fatalf("convert: %v", err)
	}
	blk := jsonutil.AsObj(jsonutil.AsArr(jsonutil.AsObj(msgs[0])["content"])[0])
	if jsonutil.ObjStr(blk, "name") != "functions__exec" {
		t.Errorf("replayed tool_use name = %q, want functions__exec", jsonutil.ObjStr(blk, "name"))
	}
}

func TestResponsesTranslationSendsAdditionalTools(t *testing.T) {
	body, _ := additionalToolsBody()
	out, reg, _, err := responsesToAnthropicTriple(body, nil, nil, "", false, true, false)
	if err != nil {
		t.Fatalf("translate: %v", err)
	}
	tools := jsonutil.AsArr(out["tools"])
	if len(tools) != 3 {
		t.Fatalf("upstream tools = %d, want 3", len(tools))
	}
	if _, ok := reg.lookup("functions__exec"); !ok {
		t.Error("registry lost functions__exec")
	}
	if !dsmlRecoveryEnabled(reg) {
		t.Error("DSML recovery stayed disabled after additional_tools registration")
	}
	msgs := out["messages"].([]map[string]interface{})
	if len(msgs) != 1 {
		t.Fatalf("messages = %#v", out["messages"])
	}
	if jsonutil.ObjStr(msgs[0], "role") != "user" {
		t.Errorf("additional_tools item leaked into messages: %#v", msgs)
	}
	if sys := jsonutil.ObjStr(out, "system"); sys != "" {
		t.Errorf("additional_tools item leaked into system: %q", sys)
	}
}

func TestResponsesHasWebSearchFromAdditionalTools(t *testing.T) {
	body := map[string]interface{}{
		"input": []interface{}{
			map[string]interface{}{
				"type": "additional_tools",
				"tools": []interface{}{
					map[string]interface{}{"type": "web_search_preview", "name": "web_search"},
				},
			},
		},
	}
	if !responsesHasWebSearch(body) {
		t.Fatal("web_search inside additional_tools was not detected")
	}
}
