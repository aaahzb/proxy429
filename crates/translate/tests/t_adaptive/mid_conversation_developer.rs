//! Port of `.baseline/go-src/internal/translate/mid_conversation_developer_test.go`.

use p429_translate::{responses_to_anthropic_triple, Map};
use serde_json::{json, Value};

use crate::{go_arr, go_str, obj_map};

fn codex_world_state_body(snapshots: &[&str]) -> Map {
    let mut items = vec![
        json!({
            "type": "additional_tools",
            "role": "developer",
            "tools": [{
                "type": "function",
                "name": "exec",
                "description": "run a command",
                "parameters": {"type": "object", "properties": {}}
            }]
        }),
        json!({
            "type": "message", "role": "developer",
            "content": [{"type": "input_text", "text": "You are Codex, an agent based on GPT-6."}]
        }),
        json!({
            "type": "message", "role": "user",
            "content": [{"type": "input_text", "text": "<environment_context><cwd>/w</cwd></environment_context>"}]
        }),
        json!({
            "type": "message", "role": "developer",
            "content": [{"type": "input_text", "text": "<codex_apps_client_time_context>2026-12-09</codex_apps_client_time_context>"}]
        }),
        json!({
            "type": "message", "role": "user",
            "content": [{"type": "input_text", "text": "fix the failing test"}]
        }),
        json!({
            "type": "message", "role": "assistant",
            "content": [{"type": "output_text", "text": "checking"}]
        }),
        json!({"type": "function_call", "call_id": "c1", "name": "exec", "arguments": "{\"cmd\":\"ls\"}"}),
        json!({"type": "function_call_output", "call_id": "c1", "output": "a\nb"}),
    ];
    for snapshot in snapshots {
        items.push(json!({
            "type": "message",
            "role": "developer",
            "content": [{"type": "input_text", "text": format!("<command_sessions>{snapshot}</command_sessions>")}]
        }));
    }
    obj_map(json!({"model": "gpt-6.2-sol", "input": items, "stream": false}))
}

fn translate_world_state(body: &Map, keep_mid: bool) -> Map {
    let (out, _, _) = responses_to_anthropic_triple(body, None, None, "", false, true, keep_mid)
        .unwrap_or_else(|e| panic!("translate: {e}"));
    out
}

fn system_of(out: &Map) -> &str {
    go_str(out.get("system"))
}

fn messages_of(out: &Map) -> Vec<&Map> {
    let raw = out.get("messages");
    let arr = raw
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("messages has unexpected type: {raw:?}"));
    arr.iter()
        .map(|m| m.as_object().expect("message must be an object"))
        .collect()
}

fn message_json(msgs: &[&Map]) -> Vec<String> {
    msgs.iter()
        .map(|m| serde_json::to_string(m).expect("marshal message"))
        .collect()
}

fn rendered_prompt(out: &Map) -> Vec<String> {
    let mut seq = Vec::new();
    for m in messages_of(out) {
        seq.push(format!("role:{}", go_str(m.get("role"))));
        for b in go_arr(m.get("content")) {
            seq.push(serde_json::to_string(b).expect("marshal block"));
        }
    }
    seq
}

#[test]
fn test_mid_conversation_developer_hoisted_by_default() {
    let out = translate_world_state(&codex_world_state_body(&["16832: running"]), false);
    let sys = system_of(&out);
    assert!(
        sys.contains("codex_apps_client_time_context") && sys.contains("command_sessions"),
        "default translation should hoist every developer text into system:\n{sys}"
    );
    for m in messages_of(&out) {
        let role = go_str(m.get("role"));
        if role == "user" || role == "assistant" {
            let b = serde_json::to_string(m).expect("marshal message");
            assert!(
                !b.contains("command_sessions"),
                "default translation should not also keep the snapshot in messages: {b}"
            );
        }
    }
}

#[test]
fn test_keep_mid_conversation_developer_demotes_in_place() {
    let out = translate_world_state(&codex_world_state_body(&["16832: running"]), true);
    let sys = system_of(&out);
    assert!(
        sys.starts_with("You are Codex"),
        "leading developer text must stay in system, got:\n{sys}"
    );
    for banned in ["command_sessions", "codex_apps_client_time_context"] {
        assert!(
            !sys.contains(banned),
            "mid-conversation developer text {banned:?} must stay out of system:\n{sys}"
        );
    }
    let raw_tools = out
        .get("tools")
        .and_then(Value::as_array)
        .expect("tools must be an array");
    let mut tool_names: Vec<String> = Vec::new();
    for raw in raw_tools {
        if let Some(m) = raw.as_object() {
            let n = go_str(m.get("name"));
            if !n.is_empty() {
                tool_names.push(n.to_string());
            }
        }
    }
    assert!(
        tool_names.iter().any(|n| n == "exec"),
        "additional_tools declarations must still reach the upstream tools array, got {tool_names:?}"
    );
    let msgs = messages_of(&out);
    let last = msgs.last().expect("at least one message");
    assert_eq!(
        go_str(last.get("role")),
        "user",
        "the trailing snapshot must become a trailing user turn, got role {:?}",
        last.get("role")
    );
    let b = serde_json::to_string(last).expect("marshal last message");
    assert!(
        b.contains("Operator note (not from the user)") && b.contains("command_sessions"),
        "demoted snapshot must carry the operator note and its text: {b}"
    );
    assert!(
        !b.contains("additional_tools"),
        "the tool container must never be demoted into a message: {b}"
    );
}

#[test]
fn test_keep_mid_conversation_developer_keeps_prompt_prefix_stable() {
    let turn1 = translate_world_state(&codex_world_state_body(&["14121: exited"]), true);
    let turn2 = translate_world_state(
        &codex_world_state_body(&["14121: exited", "70096: running"]),
        true,
    );
    assert_eq!(
        system_of(&turn1),
        system_of(&turn2),
        "system must stay byte-identical across turns"
    );
    let seq1 = rendered_prompt(&turn1);
    let seq2 = rendered_prompt(&turn2);
    assert!(
        seq2.len() > seq1.len(),
        "turn2 should extend turn1: {} -> {} segments",
        seq1.len(),
        seq2.len()
    );
    for i in 0..seq1.len() {
        assert_eq!(
            seq1[i], seq2[i],
            "turn1 segment {i} is not a prefix of turn2's:\n{}\n{}",
            seq1[i], seq2[i]
        );
    }
}

#[test]
fn test_keep_mid_conversation_developer_leaves_leading_only_requests_alone() {
    let body = || {
        obj_map(json!({
            "model": "grok-4.6",
            "input": [
                {"type": "message", "role": "system", "content": [{"type": "input_text", "text": "You are an AI coding assistant, powered by Grok 4.6."}]},
                {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<user_info>OS: win32</user_info>"}]},
                {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "ok"}]}
            ]
        }))
    };
    let off = translate_world_state(&body(), false);
    let on = translate_world_state(&body(), true);
    assert_eq!(
        system_of(&off),
        system_of(&on),
        "system changed for a leading-only request:\noff={:?}\non={:?}",
        system_of(&off),
        system_of(&on)
    );
    let off_msgs = message_json(&messages_of(&off));
    let on_msgs = message_json(&messages_of(&on));
    assert_eq!(
        off_msgs.len(),
        on_msgs.len(),
        "message count changed for a leading-only request: {} -> {}",
        off_msgs.len(),
        on_msgs.len()
    );
    for i in 0..off_msgs.len() {
        assert_eq!(
            off_msgs[i], on_msgs[i],
            "message {i} changed for a leading-only request:\noff={}\non={}",
            off_msgs[i], on_msgs[i]
        );
    }
}

#[test]
fn test_keep_mid_conversation_developer_demotes_string_content() {
    let body = obj_map(json!({
        "model": "gpt-6.2-sol",
        "input": [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hello"}]},
            {"type": "message", "role": "developer", "content": "This is an incremental tools update."}
        ]
    }));
    let out = translate_world_state(&body, true);
    let sys = system_of(&out);
    assert!(
        !sys.contains("incremental tools update"),
        "string-content developer item must leave system:\n{sys}"
    );
    let msgs = messages_of(&out);
    let last = serde_json::to_string(msgs.last().expect("at least one message"))
        .expect("marshal last message");
    assert!(
        last.contains("incremental tools update"),
        "string-content developer item must survive as user text: {last}"
    );
}
