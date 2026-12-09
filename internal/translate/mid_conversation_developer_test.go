package translate

// mid_conversation_developer_test.go pins the keepMidConversationDeveloper option: Codex appends per-turn
// world-state snapshots as developer input messages, and hoisting them into the top-level system moves the
// turn's change point to the head of the prompt, so the provider re-bills the whole history every turn.
// The option keeps every later one in place as a user block so turn N stays a prompt prefix of turn N+1.

import (
	"encoding/json"
	"strings"
	"testing"
)

// codexWorldStateBody builds a Codex-shaped request: the deferred-tool container and the identity developer
// message, the environment user turn, a developer time-context item, the real user request, one tool round,
// then the <command_sessions> snapshots Codex appends whenever a background shell changes state.
func codexWorldStateBody(snapshots ...string) map[string]interface{} {
	items := []interface{}{
		map[string]interface{}{
			"type": "additional_tools", "role": "developer",
			"tools": []interface{}{map[string]interface{}{
				"type": "function", "name": "exec", "description": "run a command",
				"parameters": map[string]interface{}{"type": "object", "properties": map[string]interface{}{}},
			}},
		},
		map[string]interface{}{"type": "message", "role": "developer", "content": []interface{}{
			map[string]interface{}{"type": "input_text", "text": "You are Codex, an agent based on GPT-6."},
		}},
		map[string]interface{}{"type": "message", "role": "user", "content": []interface{}{
			map[string]interface{}{"type": "input_text", "text": "<environment_context><cwd>/w</cwd></environment_context>"},
		}},
		map[string]interface{}{"type": "message", "role": "developer", "content": []interface{}{
			map[string]interface{}{"type": "input_text", "text": "<codex_apps_client_time_context>2026-12-09</codex_apps_client_time_context>"},
		}},
		map[string]interface{}{"type": "message", "role": "user", "content": []interface{}{
			map[string]interface{}{"type": "input_text", "text": "fix the failing test"},
		}},
		map[string]interface{}{"type": "message", "role": "assistant", "content": []interface{}{
			map[string]interface{}{"type": "output_text", "text": "checking"},
		}},
		map[string]interface{}{"type": "function_call", "call_id": "c1", "name": "exec", "arguments": `{"cmd":"ls"}`},
		map[string]interface{}{"type": "function_call_output", "call_id": "c1", "output": "a\nb"},
	}
	for _, snapshot := range snapshots {
		items = append(items, map[string]interface{}{
			"type": "message", "role": "developer",
			"content": []interface{}{map[string]interface{}{
				"type": "input_text", "text": "<command_sessions>" + snapshot + "</command_sessions>",
			}},
		})
	}
	return map[string]interface{}{"model": "gpt-6.2-sol", "input": items, "stream": false}
}

func translateWorldState(t *testing.T, body map[string]interface{}, keepMid bool) map[string]interface{} {
	t.Helper()
	out, _, _, err := responsesToAnthropicTriple(body, nil, nil, "", false, true, keepMid)
	if err != nil {
		t.Fatalf("translate: %v", err)
	}
	return out
}

func systemOf(t *testing.T, out map[string]interface{}) string {
	t.Helper()
	s, _ := out["system"].(string)
	return s
}

func messagesOf(t *testing.T, out map[string]interface{}) []map[string]interface{} {
	t.Helper()
	msgs, ok := out["messages"].([]map[string]interface{})
	if !ok {
		raw, _ := json.Marshal(out["messages"])
		t.Fatalf("messages has unexpected type: %s", raw)
	}
	return msgs
}

func messageJSON(t *testing.T, msgs []map[string]interface{}) []string {
	t.Helper()
	out := make([]string, len(msgs))
	for i, m := range msgs {
		b, err := json.Marshal(m)
		if err != nil {
			t.Fatalf("marshal message %d: %v", i, err)
		}
		out[i] = string(b)
	}
	return out
}

// default behavior: every developer text is hoisted into system, which is what makes each snapshot a
// whole-prompt change point.
func TestMidConversationDeveloperHoistedByDefault(t *testing.T) {
	out := translateWorldState(t, codexWorldStateBody("16832: running"), false)
	sys := systemOf(t, out)
	if !strings.Contains(sys, "codex_apps_client_time_context") || !strings.Contains(sys, "command_sessions") {
		t.Fatalf("default translation should hoist every developer text into system:\n%s", sys)
	}
	for _, m := range messagesOf(t, out) {
		if role, _ := m["role"].(string); role == "user" || role == "assistant" {
			if b, _ := json.Marshal(m); strings.Contains(string(b), "command_sessions") {
				t.Fatalf("default translation should not also keep the snapshot in messages: %s", b)
			}
		}
	}
}

func TestKeepMidConversationDeveloperDemotesInPlace(t *testing.T) {
	out := translateWorldState(t, codexWorldStateBody("16832: running"), true)
	sys := systemOf(t, out)
	if !strings.HasPrefix(sys, "You are Codex") {
		t.Fatalf("leading developer text must stay in system, got:\n%s", sys)
	}
	for _, banned := range []string{"command_sessions", "codex_apps_client_time_context"} {
		if strings.Contains(sys, banned) {
			t.Fatalf("mid-conversation developer text %q must stay out of system:\n%s", banned, sys)
		}
	}
	var toolNames []string
	for _, raw := range out["tools"].([]interface{}) {
		if m, ok := raw.(map[string]interface{}); ok {
			if n, _ := m["name"].(string); n != "" {
				toolNames = append(toolNames, n)
			}
		}
	}
	found := false
	for _, n := range toolNames {
		if n == "exec" {
			found = true
		}
	}
	if !found {
		t.Fatalf("additional_tools declarations must still reach the upstream tools array, got %v", toolNames)
	}
	msgs := messagesOf(t, out)
	last := msgs[len(msgs)-1]
	if role, _ := last["role"].(string); role != "user" {
		t.Fatalf("the trailing snapshot must become a trailing user turn, got role %v", last["role"])
	}
	b, _ := json.Marshal(last)
	if !strings.Contains(string(b), "Operator note (not from the user)") || !strings.Contains(string(b), "command_sessions") {
		t.Fatalf("demoted snapshot must carry the operator note and its text: %s", b)
	}
	if strings.Contains(string(b), "additional_tools") {
		t.Fatalf("the tool container must never be demoted into a message: %s", b)
	}
}

// The point of the option: appending this turn's snapshots must leave the next turn's prompt a strict
// extension of the previous one, which is what keeps the provider's prefix cache readable. The invariant is
// over the rendered prompt (role markers plus content blocks in order), not raw JSON: a snapshot appended
// after a tool result joins that same user message, which lengthens it without touching a single earlier
// token.
func TestKeepMidConversationDeveloperKeepsPromptPrefixStable(t *testing.T) {
	turn1 := translateWorldState(t, codexWorldStateBody("14121: exited"), true)
	turn2 := translateWorldState(t, codexWorldStateBody("14121: exited", "70096: running"), true)

	if s1, s2 := systemOf(t, turn1), systemOf(t, turn2); s1 != s2 {
		t.Fatalf("system must stay byte-identical across turns:\nturn1=%q\nturn2=%q", s1, s2)
	}
	seq1 := renderedPrompt(t, turn1)
	seq2 := renderedPrompt(t, turn2)
	if len(seq2) <= len(seq1) {
		t.Fatalf("turn2 should extend turn1: %d -> %d segments", len(seq1), len(seq2))
	}
	for i := range seq1 {
		if seq1[i] != seq2[i] {
			t.Fatalf("turn1 segment %d is not a prefix of turn2's:\n%s\n%s", i, seq1[i], seq2[i])
		}
	}
}

// renderedPrompt flattens the translated body into the order the upstream renders it: one segment per role
// marker and one per content block.
func renderedPrompt(t *testing.T, out map[string]interface{}) []string {
	t.Helper()
	var seq []string
	for _, m := range messagesOf(t, out) {
		role, _ := m["role"].(string)
		seq = append(seq, "role:"+role)
		blocks, _ := m["content"].([]interface{})
		for _, b := range blocks {
			raw, err := json.Marshal(b)
			if err != nil {
				t.Fatalf("marshal block: %v", err)
			}
			seq = append(seq, string(raw))
		}
	}
	return seq
}

// Grok Build and plain Responses clients carry a single leading system item; the option must leave them
// byte-identical.
func TestKeepMidConversationDeveloperLeavesLeadingOnlyRequestsAlone(t *testing.T) {
	body := func() map[string]interface{} {
		return map[string]interface{}{
			"model": "grok-4.6",
			"input": []interface{}{
				map[string]interface{}{"type": "message", "role": "system", "content": []interface{}{
					map[string]interface{}{"type": "input_text", "text": "You are an AI coding assistant, powered by Grok 4.6."},
				}},
				map[string]interface{}{"type": "message", "role": "user", "content": []interface{}{
					map[string]interface{}{"type": "input_text", "text": "<user_info>OS: win32</user_info>"},
				}},
				map[string]interface{}{"type": "message", "role": "assistant", "content": []interface{}{
					map[string]interface{}{"type": "output_text", "text": "ok"},
				}},
			},
		}
	}
	off := translateWorldState(t, body(), false)
	on := translateWorldState(t, body(), true)
	if systemOf(t, off) != systemOf(t, on) {
		t.Fatalf("system changed for a leading-only request:\noff=%q\non=%q", systemOf(t, off), systemOf(t, on))
	}
	offMsgs, onMsgs := messageJSON(t, messagesOf(t, off)), messageJSON(t, messagesOf(t, on))
	if len(offMsgs) != len(onMsgs) {
		t.Fatalf("message count changed for a leading-only request: %d -> %d", len(offMsgs), len(onMsgs))
	}
	for i := range offMsgs {
		if offMsgs[i] != onMsgs[i] {
			t.Fatalf("message %d changed for a leading-only request:\noff=%s\non=%s", i, offMsgs[i], onMsgs[i])
		}
	}
}

// A mid-conversation developer item whose content is a plain string is demoted too, not dropped.
func TestKeepMidConversationDeveloperDemotesStringContent(t *testing.T) {
	body := map[string]interface{}{
		"model": "gpt-6.2-sol",
		"input": []interface{}{
			map[string]interface{}{"type": "message", "role": "user", "content": []interface{}{
				map[string]interface{}{"type": "input_text", "text": "hello"},
			}},
			map[string]interface{}{"type": "message", "role": "developer", "content": "This is an incremental tools update."},
		},
	}
	out := translateWorldState(t, body, true)
	sys := systemOf(t, out)
	if strings.Contains(sys, "incremental tools update") {
		t.Fatalf("string-content developer item must leave system:\n%s", sys)
	}
	msgs := messagesOf(t, out)
	last, _ := json.Marshal(msgs[len(msgs)-1])
	if !strings.Contains(string(last), "incremental tools update") {
		t.Fatalf("string-content developer item must survive as user text: %s", last)
	}
}
