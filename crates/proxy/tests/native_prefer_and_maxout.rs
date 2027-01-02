#![allow(dead_code, unused_imports)]

//! Strict end-to-end tests for `maxOutputToken`, `preferNativeProtocol` + `responseAPI_URL`,
//! uncapped live thinking budgets, self-made envelope session cut, and native reasoning stripping.

mod support;

use serde_json::{json, Value};
use support::*;

fn cfg_from_json(raw: &str) -> Config {
    p429_config::parse_config(raw.as_bytes())
        .unwrap_or_else(|e| panic!("parse_config failed: {e}\nraw: {raw}"))
        .0
}

fn anth_text_sse(text: &str, out_tokens: i64) -> String {
    anth_text_sse_with_stop("end_turn", text, out_tokens)
}

fn anth_text_sse_with_stop(stop_reason: &str, text: &str, out_tokens: i64) -> String {
    let text_json = serde_json::to_string(text).unwrap();
    format!(
        "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_nat\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"anth-up-model\",\"content\":[],\"usage\":{{\"input_tokens\":12,\"output_tokens\":1}}}}}}\n\n\
         event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n\
         event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":{text_json}}}}}\n\n\
         event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
         event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{stop_reason}\",\"stop_sequence\":null}},\"usage\":{{\"output_tokens\":{out_tokens}}}}}\n\n\
         event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
    )
}

fn anth_think_sse() -> String {
    concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_th\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"anth-up-model\",\"content\":[],\"usage\":{\"input_tokens\":12,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"thought step\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig123\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"final answer\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":40}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    )
    .to_string()
}

fn anth_nonstream_json() -> String {
    "{\"id\":\"msg_j1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"anth-up-model\",\"content\":[{\"type\":\"text\",\"text\":\"done body\"}],\"stop_reason\":\"end_turn\",\"stop_sequence\":null,\"usage\":{\"input_tokens\":12,\"output_tokens\":25}}".to_string()
}

fn r_reason_item() -> Value {
    json!({
        "type": "reasoning",
        "id": "rs_up_1",
        "summary": [{"type": "summary_text", "text": "internal chain"}],
        "encrypted_content": "gAAAAAopaqueupstreamciphertext0123456789"
    })
}

fn r_msg_item(text: &str) -> Value {
    json!({
        "type": "message",
        "id": "msg_up_1",
        "status": "completed",
        "role": "assistant",
        "content": [{"type": "output_text", "text": text, "annotations": []}]
    })
}

fn resp_json_full(
    model: &str,
    status: &str,
    output: Vec<Value>,
    reasoning: Value,
    max_out: Option<i64>,
) -> String {
    let mut r = json!({
        "id": "resp_up_json1",
        "object": "response",
        "created_at": 1700001000,
        "status": status,
        "model": model,
        "output": output,
        "usage": {"input_tokens": 30, "output_tokens": 80, "total_tokens": 110}
    });
    if !reasoning.is_null() {
        r["reasoning"] = reasoning;
    }
    if let Some(mo) = max_out {
        r["max_output_tokens"] = json!(mo);
    }
    if status == "incomplete" {
        r["incomplete_details"] = json!({"reason": "max_output_tokens"});
    }
    r.to_string()
}

fn push_resp_ev(buf: &mut String, name: &str, mut payload: Value) {
    payload["type"] = json!(name);
    buf.push_str(&format!("event: {name}\ndata: {payload}\n\n"));
}

fn resp_sse_items(
    model: &str,
    reasoning_effort: &str,
    items: Vec<Value>,
    terminal_status: &str,
    seq_offset: i64,
) -> String {
    let mut s = String::new();
    let mut seq = seq_offset;
    let mut next_seq = || {
        let cur = seq;
        seq += 1;
        cur
    };
    let base_resp = json!({
        "id": "resp_up_sse1",
        "object": "response",
        "created_at": 1700001000,
        "status": "in_progress",
        "model": model,
        "output": [],
        "reasoning": {"effort": reasoning_effort}
    });
    push_resp_ev(
        &mut s,
        "response.created",
        json!({"sequence_number": next_seq(), "response": base_resp}),
    );
    push_resp_ev(
        &mut s,
        "response.in_progress",
        json!({"sequence_number": next_seq(), "response": base_resp}),
    );

    for (idx, item) in items.iter().enumerate() {
        let oi = idx as i64;
        let mut added_item = item.clone();
        added_item["status"] = json!("in_progress");
        if item["type"] == "message" {
            added_item["content"] = json!([]);
        } else if item["type"] == "reasoning" {
            added_item["summary"] = json!([]);
        }
        push_resp_ev(
            &mut s,
            "response.output_item.added",
            json!({
                "sequence_number": next_seq(),
                "output_index": oi,
                "item": added_item
            }),
        );
        if item["type"] == "message" {
            if let Some(parts) = item["content"].as_array() {
                for (ci, part) in parts.iter().enumerate() {
                    push_resp_ev(
                        &mut s,
                        "response.content_part.added",
                        json!({
                            "sequence_number": next_seq(),
                            "item_id": item["id"],
                            "output_index": oi,
                            "content_index": ci as i64,
                            "part": {"type": "output_text", "text": "", "annotations": []}
                        }),
                    );
                    let txt = part["text"].as_str().unwrap_or("");
                    if !txt.is_empty() {
                        push_resp_ev(
                            &mut s,
                            "response.output_text.delta",
                            json!({
                                "sequence_number": next_seq(),
                                "item_id": item["id"],
                                "output_index": oi,
                                "content_index": ci as i64,
                                "delta": txt
                            }),
                        );
                    }
                    push_resp_ev(
                        &mut s,
                        "response.output_text.done",
                        json!({
                            "sequence_number": next_seq(),
                            "item_id": item["id"],
                            "output_index": oi,
                            "content_index": ci as i64,
                            "text": txt
                        }),
                    );
                    push_resp_ev(
                        &mut s,
                        "response.content_part.done",
                        json!({
                            "sequence_number": next_seq(),
                            "item_id": item["id"],
                            "output_index": oi,
                            "content_index": ci as i64,
                            "part": part
                        }),
                    );
                }
            }
        } else if item["type"] == "reasoning" {
            push_resp_ev(
                &mut s,
                "response.reasoning_summary_text.delta",
                json!({
                    "sequence_number": next_seq(),
                    "item_id": item["id"],
                    "output_index": oi,
                    "summary_index": 0,
                    "delta": "internal chain"
                }),
            );
        }
        push_resp_ev(
            &mut s,
            "response.output_item.done",
            json!({
                "sequence_number": next_seq(),
                "output_index": oi,
                "item": item
            }),
        );
    }

    let mut final_resp = base_resp.clone();
    final_resp["status"] = json!(terminal_status);
    final_resp["output"] = json!(items);
    final_resp["usage"] = json!({
        "input_tokens": 30,
        "output_tokens": 80,
        "total_tokens": 110,
        "output_tokens_details": {"reasoning_tokens": 12}
    });
    push_resp_ev(
        &mut s,
        if terminal_status == "incomplete" {
            "response.incomplete"
        } else {
            "response.completed"
        },
        json!({
            "sequence_number": next_seq(),
            "response": final_resp
        }),
    );
    s
}

struct ParsedSse {
    names: Vec<String>,
    datas: Vec<Value>,
}

fn parse_resp_sse_strict(text: &str) -> ParsedSse {
    let mut names = Vec::new();
    let mut datas = Vec::new();
    for block in text.replace("\r\n", "\n").split("\n\n") {
        if block.trim().is_empty() || block.trim_start().starts_with(':') {
            continue;
        }
        let mut ev_name: Option<String> = None;
        let mut data_lines: Vec<&str> = Vec::new();
        for line in block.lines() {
            if let Some(rest) = line.strip_prefix("event:") {
                assert!(ev_name.is_none(), "duplicate event: in block: {block}");
                ev_name = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("data:") {
                data_lines.push(rest.trim_start_matches(' '));
            } else if line.trim().is_empty() {
                continue;
            } else {
                panic!("unexpected non-field line in SSE block: {line:?} in {block:?}");
            }
        }
        if data_lines.is_empty() {
            assert!(ev_name.is_none(), "orphan event: without data:: {block:?}");
            continue;
        }
        assert_eq!(
            data_lines.len(),
            1,
            "multi-line data: not normalized to one line: {block}"
        );
        let payload = data_lines[0];
        let v: Value = serde_json::from_str(payload)
            .unwrap_or_else(|e| panic!("SSE data must be single-line JSON: {payload:?} ({e})"));
        let ty = v["type"].as_str().unwrap_or("").to_string();
        if let Some(en) = &ev_name {
            assert_eq!(en, &ty, "event: line matches data.type: {block}");
        }
        names.push(ev_name.unwrap_or(ty));
        datas.push(v);
    }
    ParsedSse { names, datas }
}

fn assert_contiguous_seq(datas: &[Value]) {
    let mut saw_any = false;
    for (i, d) in datas.iter().enumerate() {
        if let Some(sn) = d.get("sequence_number") {
            saw_any = true;
            assert_eq!(
                sn.as_i64(),
                Some(i as i64),
                "sequence_number must be contiguous from 0 at index {i}: {d}"
            );
        }
    }
    assert!(saw_any, "test expects sequence_number fields present");
}

async fn post_srv(srv: &RunningServer, path: &str, body: &str) -> RespOut {
    post_json_to_server(srv, path, body).await
}

// ---------------------------------------------------------------------------
// Group A: maxOutputToken
// ---------------------------------------------------------------------------

#[tokio::test]
async fn maxout_anthropic_passthrough_default_custom_larger_and_cap_drop_stepdown() {
    let mock = spawn_sync_upstream(|req| {
        let b = req.json().unwrap_or(json!({}));
        let mt = b["max_tokens"].as_i64().unwrap_or(0);
        if req.path.ends_with("count_tokens") {
            return MockResp::json(200, r#"{"input_tokens":42}"#);
        }
        if b["model"].as_str().unwrap_or("").starts_with("m-32k") && mt > 16384 {
            return MockResp::json(
                400,
                r#"{"type":"error","error":{"type":"invalid_request_error","message":"max_tokens exceeds the maximum allowed limit of 16384 tokens"}}"#,
            );
        }
        MockResp::json(200, &anth_nonstream_json())
    })
    .await;

    let cfg = cfg_from_json(&format!(
        r#"{{
            "upstream": "{u}",
            "convertAlltoStream": false,
            "max_retries": 0,
            "retry_status_codes": [],
            "total_budget_s": 15,
            "routes": [
                {{"pattern": "m-def*", "url": "{u}"}},
                {{"pattern": "m-big*", "url": "{u}", "maxOutputToken": 128000}},
                {{"pattern": "m-32k*", "url": "{u}", "maxOutputToken": 32768}}
            ]
        }}"#,
        u = mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;

    // Default target 131072.
    let r = post_srv(
        &srv,
        "/v1/messages",
        r#"{"model":"m-def-1","max_tokens":4096,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.header("content-type").contains("application/json"));
    let j = r.json();
    assert_eq!(j["stop_reason"], json!("end_turn"));
    assert!(
        j.get("max_tokens").is_none(),
        "Anthropic response never invents max_tokens"
    );

    // Custom maxOutputToken 128000 beats default 131072, not stuck at 131072.
    let r = post_srv(
        &srv,
        "/v1/messages",
        r#"{"model":"m-big-1","max_tokens":4096,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    // Client larger max_tokens (150000) preserved over 128000 target and upstream allows up to 32768? 150000 > 32768 -> mock 400!
    // Use a non-400 mock for the >32768 check below; here assert 128000 was attempted.
    let bodies = mock.bodies_str();
    let b0: Value = serde_json::from_str(&bodies[0]).unwrap();
    let b1: Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(b0["max_tokens"], json!(131072));
    assert_eq!(b1["max_tokens"], json!(128000));

    // Client larger max_tokens (150000) preserved over 128000 target.
    let r = post_srv(
        &srv,
        "/v1/messages",
        r#"{"model":"m-big-1","max_tokens":150000,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let last_big: Value = serde_json::from_slice(&mock.bodies()[2]).unwrap();
    assert_eq!(last_big["max_tokens"], json!(150000));

    // m-32k*: maxOutputToken 32768 lifted; client 1000; mock rejects >16384 -> silent non-backoff 400 stepdown to 16384.
    let r = post_srv(&srv, "/v1/messages", r#"{"model":"m-32k-1","max_tokens":1000,"thinking":{"type":"enabled","budget_tokens":1024},"messages":[{"role":"user","content":"hi"}]}"#).await;
    assert_eq!(
        r.status,
        200,
        "max_tokens 400 stepdown must succeed: {}",
        r.text()
    );
    assert!(
        r.header("content-type").contains("application/json"),
        "non-stream client must get JSON, got {}",
        r.header("content-type")
    );
    assert!(
        !r.text().contains("event:"),
        "non-stream body must contain no SSE frames"
    );
    assert_eq!(r.json()["stop_reason"], json!("end_turn"));

    let all_b: Vec<Value> = mock
        .bodies()
        .iter()
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect();
    let m32_calls: Vec<&Value> = all_b
        .iter()
        .filter(|b| b["model"] == json!("m-32k-1"))
        .collect();
    assert_eq!(
        m32_calls.len(),
        2,
        "expected exactly one internal stepdown retry: {m32_calls:?}"
    );
    assert_eq!(m32_calls[0]["max_tokens"], json!(32768));
    assert_eq!(m32_calls[1]["max_tokens"], json!(16384));
    let bt1 = m32_calls[1]["thinking"]["budget_tokens"]
        .as_i64()
        .unwrap_or(0);
    assert!(
        (1024..16384).contains(&bt1),
        "reconciled budget_tokens {bt1} must stay < max_tokens 16384"
    );

    // count_tokens probe exempt from maxOutputToken lift.
    let rc = post_srv(
        &srv,
        "/v1/messages/count_tokens",
        r#"{"model":"m-big-1","max_tokens":500,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(rc.status, 200, "{}", rc.text());
    let last_ct = mock.bodies_str().last().unwrap().to_string();
    let ctj: Value = serde_json::from_str(&last_ct).unwrap();
    assert_eq!(
        ctj["max_tokens"],
        json!(500),
        "count_tokens probe must keep client max_tokens"
    );

    let recent = poll_recent_flights_until(&rig.app, |s| s.contains("32768-"), 100).await;
    let rj: Value = serde_json::from_str(&recent).expect("recent flights valid JSON");
    let entry = rj["list"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["model"] == json!("m-32k-1"))
        .expect("m-32k-1 flight in recent list");
    assert_eq!(
        entry["tokenCapDrop"],
        json!("32768->16384"),
        "tokenCapDrop badge recorded internally: {entry}"
    );
}

#[tokio::test]
async fn maxout_client_larger_ceiling_preserved_and_lazy_apply_inheritance() {
    let mock = spawn_sync_upstream(|_req| MockResp::json(200, &anth_nonstream_json())).await;
    let cfg = cfg_from_json(&format!(
        r#"{{
            "upstream": "{u}",
            "convertAlltoStream": false,
            "max_retries": 0,
            "retry_status_codes": [],
            "lazyApply": {{
                "url": "{u}",
                "api": "la-key",
                "maxOutputToken": 64000
            }},
            "routes": [
                {{"pattern": "la-inherit*", "model": "up-la-1"}},
                {{"pattern": "la-override*", "model": "up-la-2", "maxOutputToken": 96000}},
                {{"pattern": "la-optout*", "model": "up-la-3", "noLazyApply": true}},
                {{"pattern": "la-null*", "model": "up-la-4", "maxOutputToken": null}}
            ]
        }}"#,
        u = mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;

    for (model, want_mt) in [
        ("la-inherit-x", 64000i64),
        ("la-override-x", 96000),
        ("la-optout-x", 131072),
        ("la-null-x", 64000),
    ] {
        mock.clear();
        let body = format!(
            r#"{{"model":"{model}","max_tokens":2000,"messages":[{{"role":"user","content":"hi"}}]}}"#
        );
        let r = post_srv(&srv, "/v1/messages", &body).await;
        assert_eq!(r.status, 200, "{model}: {}", r.text());
        let u = mock.bodies().first().cloned().expect("upstream called");
        let uj: Value = serde_json::from_slice(&u).unwrap();
        assert_eq!(
            uj["max_tokens"],
            json!(want_mt),
            "{model} max_tokens target"
        );
    }

    // Client max_tokens larger than target stays larger.
    mock.clear();
    let r = post_srv(&srv, "/v1/messages", r#"{"model":"la-override-x","max_tokens":200000,"messages":[{"role":"user","content":"hi"}]}"#).await;
    assert_eq!(r.status, 200);
    let uj: Value = serde_json::from_slice(&mock.bodies()[0]).unwrap();
    assert_eq!(uj["max_tokens"], json!(200000));
}

#[tokio::test]
async fn maxout_translated_responses_and_chat_exact_target_and_budget_ceiling() {
    let mock = spawn_sync_upstream(|_req| MockResp::sse(&anth_think_sse())).await;
    let cfg = cfg_from_json(&format!(
        r#"{{
            "upstream": "{u}",
            "max_retries": 0,
            "retry_status_codes": [],
            "total_budget_s": 15,
            "routes": [
                {{"pattern": "gpt-b*", "url": "{u}", "model": "deepseek-budget", "thinking": "budget", "maxOutputToken": 128000}},
                {{"pattern": "gpt-32*", "url": "{u}", "model": "deepseek-budget32", "thinking": "budget", "maxOutputToken": 32768}}
            ]
        }}"#,
        u = mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;

    // Route maxOutputToken 128000 -> exact 128000 upstream max_tokens (not 131072), budget = max_tokens - 1.
    let r = post_srv(&srv, "/v1/responses", r#"{"model":"gpt-b-codex","input":"hi","max_output_tokens":1000,"stream":false,"reasoning":{"effort":"medium"}}"#).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["status"], json!("completed"));
    assert_eq!(r.json()["max_output_tokens"], json!(1000));
    let u0: Value = serde_json::from_slice(&mock.bodies()[0]).unwrap();
    assert_eq!(
        u0["max_tokens"],
        json!(128000),
        "translated max_tokens must equal route target: {u0}"
    );
    assert_eq!(u0["thinking"]["type"], json!("enabled"));
    assert_eq!(
        u0["thinking"]["budget_tokens"],
        json!(127999),
        "budget uses theoretical max_tokens-1"
    );

    // Client bigger max_output_tokens (200000) wins over 128000 target and budget reconciles to max_tokens-1.
    mock.clear();
    let r = post_srv(&srv, "/v1/responses", r#"{"model":"gpt-b-codex","input":"hi","max_output_tokens":200000,"stream":false,"reasoning":{"effort":"medium"}}"#).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let u1: Value = serde_json::from_slice(&mock.bodies()[0]).unwrap();
    assert_eq!(u1["max_tokens"], json!(200000));
    assert_eq!(u1["thinking"]["budget_tokens"], json!(199999));

    // maxOutputToken 32768 on Chat lane -> upstream max_tokens 32768 (not stuck at 131072).
    mock.clear();
    let rc = post_srv(&srv, "/v1/chat/completions", r#"{"model":"gpt-32-codex","messages":[{"role":"user","content":"hi"}],"max_tokens":500,"reasoning_effort":"medium","stream":false}"#).await;
    assert_eq!(rc.status, 200, "chat: {}", rc.text());
    let uc: Value = serde_json::from_slice(&mock.bodies()[0]).unwrap();
    assert_eq!(
        uc["max_tokens"],
        json!(32768),
        "chat upstream max_tokens must be max(client, target)=32768: {uc}"
    );

    // Chat client larger max_completion_tokens preserved.
    mock.clear();
    let rc2 = post_srv(&srv, "/v1/chat/completions", r#"{"model":"gpt-b-codex","messages":[{"role":"user","content":"hi"}],"max_completion_tokens":150000,"stream":false}"#).await;
    assert_eq!(rc2.status, 200, "chat2: {}", rc2.text());
    let uc2: Value = serde_json::from_slice(&mock.bodies()[0]).unwrap();
    assert_eq!(uc2["max_tokens"], json!(150000));
}

#[tokio::test]
async fn maxout_thinking_budget_400_stepdown_keeps_thinking_enabled_and_json_nonstream() {
    let mock = spawn_sync_upstream(|req| {
        let b = req.json().unwrap_or(json!({}));
        let bt = b["thinking"]["budget_tokens"].as_i64().unwrap_or(0);
        if bt > 16384 {
            return MockResp::json(
                400,
                r#"{"type":"error","error":{"type":"invalid_request_error","message":"Invalid thinking.budget_tokens: budget_tokens must be at most 16384"}}"#,
            );
        }
        MockResp::sse(&anth_think_sse())
    })
    .await;

    let cfg = cfg_from_json(&format!(
        r#"{{
            "upstream": "{u}",
            "max_retries": 0,
            "retry_status_codes": [],
            "total_budget_s": 15,
            "routes": [{{"pattern": "gpt-b*", "url": "{u}", "model": "deepseek-budget", "thinking": "budget", "maxOutputToken": 128000}}]
        }}"#,
        u = mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;

    let r = post_srv(&srv, "/v1/responses", r#"{"model":"gpt-b-codex","input":"hi","max_output_tokens":1000,"stream":false,"reasoning":{"effort":"medium"}}"#).await;
    assert_eq!(
        r.status,
        200,
        "budget 400 stepdown must recover: {}",
        r.text()
    );
    assert!(
        r.header("content-type").contains("application/json"),
        "non-stream gets JSON: {}",
        r.header("content-type")
    );
    let j = r.json();
    assert_eq!(j["status"], json!("completed"));
    assert_eq!(j["model"], json!("gpt-b-codex"));

    let bs: Vec<Value> = mock
        .bodies()
        .iter()
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect();
    assert!(
        bs.len() >= 2,
        "expected budget 400 internal retry, got {} calls",
        bs.len()
    );
    assert_eq!(bs[0]["max_tokens"], json!(128000));
    assert_eq!(bs[0]["thinking"]["budget_tokens"], json!(127999));
    let last = bs.last().unwrap();
    assert_eq!(
        last["thinking"]["type"],
        json!("enabled"),
        "budget 400 stepdown must NOT disable thinking: {last}"
    );
    assert_eq!(
        last["thinking"]["budget_tokens"],
        json!(16384),
        "upstream hint 16384 used on retry: {last}"
    );
    assert!(
        last["thinking"]["budget_tokens"].as_i64().unwrap() < last["max_tokens"].as_i64().unwrap()
    );
}

#[tokio::test]
async fn maxout_ignored_by_native_responses_passthrough() {
    let native_mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            &resp_json_full(
                "up-native",
                "completed",
                vec![r_msg_item("native ok")],
                json!({"effort": "low"}),
                None,
            ),
        )
    })
    .await;
    let cfg = cfg_from_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "http://unused.invalid",
            "max_retries": 0,
            "retry_status_codes": [],
            "routes": [{{"pattern": "np-*", "url": "http://anth-unused.invalid", "responseAPI_URL": "{}", "maxOutputToken": 32000}}]
        }}"#,
        native_mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;

    let r = post_srv(
        &srv,
        "/v1/responses",
        r#"{"model":"np-test","input":"hi","max_output_tokens":2048,"stream":false}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let uj: Value = serde_json::from_slice(&native_mock.bodies()[0]).unwrap();
    assert!(
        uj.get("max_tokens").is_none(),
        "native Responses never gets Anthropic max_tokens"
    );
    assert!(
        uj.get("max_output_tokens").is_none(),
        "native Responses strips max_output_tokens upstream"
    );
    assert_eq!(
        r.json()["max_output_tokens"],
        json!(2048),
        "downstream echoes client max_output_tokens"
    );
}

// ---------------------------------------------------------------------------
// Group B: preferNativeProtocol + responseAPI_URL gate E2E
// ---------------------------------------------------------------------------

#[tokio::test]
async fn native_full_blood_developer_tools_text_and_headers_and_model_echo() {
    let native_mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            &resp_json_full(
                "up-native-secret",
                "completed",
                vec![r_reason_item(), r_msg_item("native full blood answer")],
                json!({"effort": "high"}),
                Some(1234),
            ),
        )
    })
    .await;
    let anth_mock =
        spawn_sync_upstream(|_req| MockResp::sse(&anth_text_sse("anth answer", 10))).await;

    let cfg = cfg_from_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "http://default.invalid",
            "max_retries": 0,
            "retry_status_codes": [],
            "routes": [{{
                "pattern": "np-model*",
                "url": "{}",
                "responseAPI_URL": "{}/v1",
                "api": "native-route-key",
                "model": "up-native-secret"
            }}]
        }}"#,
        anth_mock.base_url, native_mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;

    let client_input = json!([
        {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "Be concise developer rule"}]},
        {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hello native"}]},
        {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "mid conversation developer note"}]},
        {"type": "function_call", "name": "read_file", "arguments": "{\"path\":\"Cargo.toml\"}", "call_id": "call_abc"},
        {"type": "function_call_output", "call_id": "call_abc", "output": "workspace members"}
    ]);
    let body = json!({
        "model": "np-model-client",
        "instructions": "Global system instruction",
        "input": client_input,
        "tools": [{"type": "function", "name": "read_file", "description": "read a file", "parameters": {"type": "object", "properties": {"path": {"type": "string"}}}}],
        "text": {"format": {"type": "json_schema", "name": "answer", "strict": true, "schema": {"type": "object", "properties": {"a": {"type": "string"}}}}},
        "reasoning": {"effort": "high", "summary": "concise"},
        "max_output_tokens": 4096,
        "stream": false
    });
    let raw_req = serde_json::to_string(&body).unwrap();
    let r = http_client_call(
        "POST",
        &srv.endpoint("/v1/responses"),
        &[
            ("Content-Type", "application/json"),
            ("anthropic-version", "2023-06-01"),
            ("anthropic-beta", "context-1m-2025-08-07"),
            ("Authorization", "Bearer client-bearer"),
        ],
        raw_req.as_bytes(),
    )
    .await;

    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.header("content-type").contains("application/json"));
    let j = r.json();
    assert_eq!(
        j["model"],
        json!("np-model-client"),
        "client model echoed back, upstream model hidden: {j}"
    );
    assert_eq!(j["status"], json!("completed"));
    assert_eq!(
        j["max_output_tokens"],
        json!(4096),
        "client max_output_tokens echoed"
    );
    assert_eq!(
        j["reasoning"]["effort"],
        json!("high"),
        "client reasoning echoed (not rewritten upstream)"
    );
    let out_arr = j["output"].as_array().unwrap();
    assert!(
        out_arr.iter().any(|it| it["type"] == "reasoning"),
        "native full blood keeps reasoning items when proxy did not enable off->low"
    );
    assert!(r.text().contains("native full blood answer"));

    // Upstream received native Responses body on /v1/responses with byte-equivalent input and native extras.
    let reqs = native_mock.requests_snapshot();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0].path, "/v1/responses",
        "responseAPI_URL ending /v1 maps to /v1/responses"
    );
    let uj: Value = serde_json::from_slice(&reqs[0].body).unwrap();
    assert_eq!(
        uj["input"], client_input,
        "input items (developer positions, tools, calls) unchanged on native full-blood"
    );
    assert_eq!(uj["model"], json!("up-native-secret"));
    assert_eq!(uj["instructions"], json!("Global system instruction"));
    assert_eq!(uj["tools"], body["tools"]);
    assert_eq!(uj["text"], body["text"]);
    assert!(
        uj.get("max_output_tokens").is_none(),
        "max_output_tokens stripped upstream"
    );
    assert!(
        uj.get("messages").is_none()
            && uj.get("thinking").is_none()
            && uj.get("output_config").is_none()
    );
    assert_eq!(
        reqs[0]
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok()),
        Some("Bearer native-route-key")
    );
    assert!(
        reqs[0].headers.get("anthropic-version").is_none(),
        "anthropic-version stripped for native upstream"
    );
    assert!(
        reqs[0].headers.get("anthropic-beta").is_none(),
        "anthropic-beta stripped for native upstream"
    );

    assert_eq!(
        anth_mock.hit_count(),
        0,
        "translation Anthropic upstream must stay untouched"
    );
}

#[tokio::test]
async fn native_prefer_switch_opt_out_and_lazy_apply_variants_e2e() {
    let anth_sse = anth_text_sse("translated lane answer", 11);

    // a. preferNativeProtocol false -> translation.
    let anth_a = spawn_sync_upstream(move |_req| MockResp::sse(&anth_sse)).await;
    let nat_a = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            &resp_json_full("u", "completed", vec![r_msg_item("nat")], Value::Null, None),
        )
    })
    .await;
    let rig_a = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{"preferNativeProtocol": false, "upstream": "{}", "max_retries": 0, "retry_status_codes": [], "routes": [{{"pattern": "np-*", "url": "{}", "responseAPI_URL": "{}"}}]}}"#,
        anth_a.base_url, anth_a.base_url, nat_a.base_url
    )));
    let srv_a = serve_responses_router(&rig_a.app).await;
    let ra = post_srv(
        &srv_a,
        "/v1/responses",
        r#"{"model":"np-a","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(ra.status, 200, "{}", ra.text());
    assert!(
        anth_a.hit_count() >= 1 && nat_a.hit_count() == 0,
        "preferNativeProtocol=false must translate"
    );

    // b. local "responseAPI_URL": "" blocks lazyApply.responseAPI_URL -> translation.
    let anth_b =
        spawn_sync_upstream(|_req| MockResp::sse(&anth_text_sse("b translated", 11))).await;
    let nat_b = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            &resp_json_full("u", "completed", vec![r_msg_item("nat")], Value::Null, None),
        )
    })
    .await;
    let rig_b = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{"preferNativeProtocol": true, "upstream": "{}", "max_retries": 0, "retry_status_codes": [], "lazyApply": {{"responseAPI_URL": "{}"}}, "routes": [{{"pattern": "np-*", "url": "{}", "responseAPI_URL": ""}}]}}"#,
        anth_b.base_url, nat_b.base_url, anth_b.base_url
    )));
    let srv_b = serve_responses_router(&rig_b.app).await;
    let rb = post_srv(
        &srv_b,
        "/v1/responses",
        r#"{"model":"np-b","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(rb.status, 200, "{}", rb.text());
    assert!(
        anth_b.hit_count() >= 1 && nat_b.hit_count() == 0,
        "local empty responseAPI_URL must block lazyApply"
    );

    // c. noLazyApply blocks lazyApply.responseAPI_URL -> translation.
    let anth_c =
        spawn_sync_upstream(|_req| MockResp::sse(&anth_text_sse("c translated", 11))).await;
    let nat_c = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            &resp_json_full("u", "completed", vec![r_msg_item("nat")], Value::Null, None),
        )
    })
    .await;
    let rig_c = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{"preferNativeProtocol": true, "upstream": "{}", "max_retries": 0, "retry_status_codes": [], "lazyApply": {{"responseAPI_URL": "{}"}}, "routes": [{{"pattern": "np-*", "url": "{}", "noLazyApply": true}}]}}"#,
        anth_c.base_url, nat_c.base_url, anth_c.base_url
    )));
    let srv_c = serve_responses_router(&rig_c.app).await;
    let rc = post_srv(
        &srv_c,
        "/v1/responses",
        r#"{"model":"np-c","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(rc.status, 200, "{}", rc.text());
    assert!(
        anth_c.hit_count() >= 1 && nat_c.hit_count() == 0,
        "noLazyApply must block lazyApply responseAPI_URL"
    );

    // d. Positive control: route inherits lazyApply.responseAPI_URL -> native.
    let anth_d =
        spawn_sync_upstream(|_req| MockResp::sse(&anth_text_sse("d should not run", 11))).await;
    let nat_d = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            &resp_json_full(
                "u",
                "completed",
                vec![r_msg_item("native inherited")],
                Value::Null,
                None,
            ),
        )
    })
    .await;
    let rig_d = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{"preferNativeProtocol": true, "upstream": "{}", "max_retries": 0, "retry_status_codes": [], "lazyApply": {{"responseAPI_URL": "{}"}}, "routes": [{{"pattern": "np-*", "url": "{}"}}]}}"#,
        anth_d.base_url, nat_d.base_url, anth_d.base_url
    )));
    let srv_d = serve_responses_router(&rig_d.app).await;
    let rd = post_srv(
        &srv_d,
        "/v1/responses",
        r#"{"model":"np-d","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(rd.status, 200, "{}", rd.text());
    assert!(
        nat_d.hit_count() == 1 && anth_d.hit_count() == 0,
        "inherited lazyApply.responseAPI_URL must enable native"
    );
    assert!(rd.text().contains("native inherited"));
}

#[tokio::test]
async fn native_prefer_must_translate_gates_classifier_fast_and_fallbacks() {
    // 1. Classifier prompt in developer item + classifier_route configured -> translation (classifier route hit).
    let cls_anth =
        spawn_sync_upstream(|_req| MockResp::sse(&anth_text_sse("classifier lane answer", 9)))
            .await;
    let nat_cls = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            &resp_json_full("u", "completed", vec![r_msg_item("nat")], Value::Null, None),
        )
    })
    .await;
    let cfg_cls = cfg_from_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "{}",
            "max_retries": 0,
            "retry_status_codes": [],
            "classifier_route": {{"url": "{}", "thinking": "low"}},
            "routes": [{{"pattern": "np-*", "url": "{}", "responseAPI_URL": "{}"}}]
        }}"#,
        cls_anth.base_url, cls_anth.base_url, cls_anth.base_url, nat_cls.base_url
    ));
    let rig_cls = ProxyRig::new_with_cfg(cfg_cls);
    let srv_cls = serve_responses_router(&rig_cls.app).await;
    let rcls = post_srv(&srv_cls, "/v1/responses", r#"{"model":"np-cls","input":[{"type":"message","role":"developer","content":[{"type":"input_text","text":"You are judging one planned coding-agent action. Approve?"}]},{"role":"user","content":"run rm"}],"stream":false}"#).await;
    assert_eq!(rcls.status, 200, "classifier translate: {}", rcls.text());
    assert!(
        cls_anth.hit_count() >= 1 && nat_cls.hit_count() == 0,
        "classifier prompt in developer must go translation"
    );

    // 2. model == "fast_route" with fast_route url+model -> fast translation lane; ordinary speed:"fast" stays native.
    let fast_mock =
        spawn_sync_upstream(|_req| MockResp::sse(&anth_text_sse("fast lane answer", 9))).await;
    let nat_fast = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            &resp_json_full(
                "up-np",
                "completed",
                vec![r_msg_item("native normal")],
                Value::Null,
                None,
            ),
        )
    })
    .await;
    let cfg_fast = cfg_from_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "{}",
            "max_retries": 0,
            "retry_status_codes": [],
            "fast_route": {{"url": "{}", "model": "fast-up-model"}},
            "routes": [{{"pattern": "np-*", "url": "{}", "responseAPI_URL": "{}"}}]
        }}"#,
        fast_mock.base_url, fast_mock.base_url, fast_mock.base_url, nat_fast.base_url
    ));
    let rig_fast = ProxyRig::new_with_cfg(cfg_fast);
    let srv_fast = serve_responses_router(&rig_fast.app).await;
    let rf = post_srv(
        &srv_fast,
        "/v1/responses",
        r#"{"model":"fast_route","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(rf.status, 200, "fast_route translate: {}", rf.text());
    assert_eq!(
        rf.json()["model"],
        json!("fast_route"),
        "client model fast_route echoed"
    );
    assert!(
        fast_mock.hit_count() >= 1 && nat_fast.hit_count() == 0,
        "fast_route alias must take fast lane, never native"
    );

    fast_mock.clear();
    let rf2 = post_srv(
        &srv_fast,
        "/v1/responses",
        r#"{"model":"np-normal","input":"hi","speed":"fast","stream":false}"#,
    )
    .await;
    assert_eq!(rf2.status, 200, "speed field native: {}", rf2.text());
    assert_eq!(
        nat_fast.hit_count(),
        1,
        "ordinary model with speed:fast goes native"
    );
    assert_eq!(fast_mock.hit_count(), 0);
    let ufast: Value = serde_json::from_slice(&nat_fast.bodies()[0]).unwrap();
    assert_eq!(
        ufast["speed"],
        json!("fast"),
        "speed field preserved verbatim on native lane"
    );

    // 3. no_search + web_search + search_fallback url -> search_fallback hit, native untouched.
    //    text_only + input_image + multimodal_fallback url -> multimodal_fallback hit, native untouched.
    //    Negative control: empty multimodal_fallback url -> native preferred.
    let sf_mock =
        spawn_sync_upstream(|_req| MockResp::sse(&anth_text_sse("search fallback answer", 12)))
            .await;
    let mf_mock =
        spawn_sync_upstream(|_req| MockResp::sse(&anth_text_sse("multimodal fallback answer", 13)))
            .await;
    let rr_anth =
        spawn_sync_upstream(|_req| MockResp::sse(&anth_text_sse("route answer", 14))).await;
    let nat_fb = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            &resp_json_full(
                "u",
                "completed",
                vec![r_msg_item("native route ok")],
                Value::Null,
                None,
            ),
        )
    })
    .await;
    let cfg_fb_clean = cfg_from_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "{}",
            "max_retries": 0,
            "retry_status_codes": [],
            "search_fallback": {{"url": "{}", "model": "sf-model"}},
            "multimodal_fallback": {{"url": "{}", "model": "mf-model"}},
            "routes": [
                {{"pattern": "ns-*", "url": "{}", "responseAPI_URL": "{}", "no_search": true}},
                {{"pattern": "to-*", "url": "{}", "responseAPI_URL": "{}", "text_only": true}}
            ]
        }}"#,
        rr_anth.base_url,
        sf_mock.base_url,
        mf_mock.base_url,
        rr_anth.base_url,
        nat_fb.base_url,
        rr_anth.base_url,
        nat_fb.base_url,
    ));
    let rig_fb = ProxyRig::new_with_cfg(cfg_fb_clean);
    let srv_fb = serve_responses_router(&rig_fb.app).await;

    let rns = post_srv(
        &srv_fb,
        "/v1/responses",
        r#"{"model":"ns-1","input":"hi","tools":[{"type":"web_search"}],"stream":false}"#,
    )
    .await;
    assert_eq!(rns.status, 200, "no_search fallback: {}", rns.text());
    assert!(
        sf_mock.hit_count() >= 1 && nat_fb.hit_count() == 0,
        "search_fallback takeover must go translation"
    );

    let rto = post_srv(&srv_fb, "/v1/responses", r#"{"model":"to-1","input":[{"role":"user","content":[{"type":"input_text","text":"what is this"},{"type":"input_image","image_url":"data:image/png;base64,iVBORw0KGgo="}]}],"stream":false}"#).await;
    assert_eq!(rto.status, 200, "text_only fallback: {}", rto.text());
    assert!(
        mf_mock.hit_count() >= 1 && nat_fb.hit_count() == 0,
        "multimodal_fallback takeover must go translation"
    );

    // Negative control for multimodal fallback url empty: swap config with empty mf url -> native takes it.
    let mut c2 = rig_fb.current_config();
    c2.multimodal_fallback.as_mut().unwrap().url = String::new();
    rig_fb.store_config(c2);
    let rto2 = post_srv(&srv_fb, "/v1/responses", r#"{"model":"to-2","input":[{"role":"user","content":[{"type":"input_text","text":"what is this"},{"type":"input_image","image_url":"data:image/png;base64,iVBORw0KGgo="}]}],"stream":false}"#).await;
    assert_eq!(
        rto2.status,
        200,
        "empty mf fallback native: {}",
        rto2.text()
    );
    assert_eq!(
        nat_fb.hit_count(),
        1,
        "when multimodal_fallback url is empty gate must not treat it as takeover"
    );
}

#[tokio::test]
async fn native_prefer_standalone_search_guard_and_alpha_search_stay_translation() {
    let anth_guard =
        spawn_sync_upstream(|_req| MockResp::sse(&anth_text_sse("guard search answer", 15))).await;
    let nat_guard = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            &resp_json_full(
                "u",
                "completed",
                vec![r_msg_item("native search answer")],
                Value::Null,
                None,
            ),
        )
    })
    .await;

    // Guard true -> standalone search goes translation; guard false -> native.
    let rig = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "{}",
            "max_retries": 0,
            "retry_status_codes": [],
            "routes": [{{"pattern": "np-*", "url": "{}", "responseAPI_URL": "{}"}}]
        }}"#,
        anth_guard.base_url, anth_guard.base_url, nat_guard.base_url
    )));
    let srv = serve_responses_router(&rig.app).await;
    let q = r#"{"model":"np-s","input":"latest rust release notes","tools":[{"type":"web_search"}],"stream":false}"#;

    // Default guard false -> native.
    let r_off = post_srv(&srv, "/v1/responses", q).await;
    assert_eq!(r_off.status, 200, "{}", r_off.text());
    assert_eq!(
        nat_guard.hit_count(),
        1,
        "standalone search with guard false goes native"
    );

    // Enable noBullshitOnEmptyStandaloneSearch -> translation.
    rig.store_config_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "{}",
            "max_retries": 0,
            "retry_status_codes": [],
            "routes": [{{"pattern": "np-*", "url": "{}", "responseAPI_URL": "{}", "noBullshitOnEmptyStandaloneSearch": true}}]
        }}"#,
        anth_guard.base_url, anth_guard.base_url, nat_guard.base_url
    ));
    let r_on = post_srv(&srv, "/v1/responses", q).await;
    assert_eq!(r_on.status, 200, "guard true translate: {}", r_on.text());
    assert!(
        anth_guard.hit_count() >= 1,
        "standalone search with guard true must use translation"
    );
    assert_eq!(
        nat_guard.hit_count(),
        1,
        "native hit count unchanged after guard=true fallback"
    );

    // /alpha/search internal model round stays translation and returns native plain JSON search result.
    let alpha_anth = spawn_sync_upstream(|_req| {
        MockResp::sse(&anth_text_sse("alpha search summary findings", 21))
    })
    .await;
    let alpha_nat = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            &resp_json_full(
                "u",
                "completed",
                vec![r_msg_item("native should not be used")],
                Value::Null,
                None,
            ),
        )
    })
    .await;
    let rig_alpha = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "{}",
            "max_retries": 0,
            "retry_status_codes": [],
            "routes": [{{"pattern": "np-*", "url": "{}", "responseAPI_URL": "{}"}}]
        }}"#,
        alpha_anth.base_url, alpha_anth.base_url, alpha_nat.base_url
    )));
    let srv_alpha = serve_responses_router(&rig_alpha.app).await;
    let ra = post_srv(
        &srv_alpha,
        "/alpha/search",
        r#"{"model":"np-alpha","commands":{"search_query":[{"q":"rust borrow checker"}]}}"#,
    )
    .await;
    assert_eq!(ra.status, 200, "alpha/search status: {}", ra.text());
    assert!(
        ra.header("content-type").contains("application/json"),
        "alpha/search content-type: {}",
        ra.header("content-type")
    );
    let ja = ra.json();
    assert!(
        ja["output"]
            .as_str()
            .unwrap_or("")
            .contains("alpha search summary findings"),
        "alpha output from translated model round: {ja}"
    );
    assert!(
        alpha_anth.hit_count() >= 1 && alpha_nat.hit_count() == 0,
        "/alpha/search must stay translation, never native prefer lane"
    );
}

// ---------------------------------------------------------------------------
// Group C: self-made envelope session cut (user's exact semantics)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn envelope_cut_self_made_thinking_and_search_fallback_to_translation_and_decode() {
    let anth_mock = spawn_sync_upstream(|_req| {
        MockResp::sse(&anth_text_sse("translation decoded fallback ok", 22))
    })
    .await;
    let native_mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            &resp_json_full(
                "u",
                "completed",
                vec![r_msg_item("native should not see self envelopes")],
                Value::Null,
                None,
            ),
        )
    })
    .await;

    let cfg_json = format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "{}",
            "max_retries": 0,
            "retry_status_codes": [],
            "routes": [{{"pattern": "np-*", "url": "{}", "responseAPI_URL": "{}", "api": "route-key-alpha", "model": "up-model"}}]
        }}"#,
        anth_mock.base_url, anth_mock.base_url, native_mock.base_url
    );
    let cfg = cfg_from_json(&cfg_json);
    let rig = ProxyRig::new_with_cfg(cfg.clone());
    let srv = serve_responses_router(&rig.app).await;

    // Mint real proxy envelopes exactly as translation does.
    let think_blk = json!({"type": "thinking", "thinking": "prior self envelope secret thought", "signature": "sig-self-999"})
        .as_object()
        .unwrap()
        .clone();
    let think_env = p429_translate::encode_thinking_envelope(&think_blk);

    let tri = p429_translate::match_search_triple_for_request(&cfg, "np-codex", "", "")
        .expect("search triple");
    let use_blk = json!({"type": "server_tool_use", "id": "toolu_1", "name": "web_search", "input": {"query": "prior query"}})
        .as_object()
        .unwrap()
        .clone();
    let res_blk = json!({"type": "web_search_tool_result", "tool_use_id": "srvtoolu_1", "content": [{"type": "web_search_result", "url": "https://example.com/r", "title": "R"}]})
        .as_object()
        .unwrap()
        .clone();
    let search_env =
        p429_translate::encode_search_envelope_at(&tri, &use_blk, &res_blk, 1700000200);

    // Case 1: thinking self-envelope in history -> translation lane, decoded thinking block replayed.
    let body1 = json!({
        "model": "np-codex",
        "input": [
            {"role": "user", "content": "first question"},
            {"type": "reasoning", "summary": [], "encrypted_content": think_env},
            {"type": "function_call", "name": "f", "arguments": "{}", "call_id": "c1"},
            {"type": "function_call_output", "call_id": "c1", "output": "out"},
            {"role": "user", "content": "continue"}
        ],
        "stream": false
    })
    .to_string();
    let r1 = post_srv(&srv, "/v1/responses", &body1).await;
    assert_eq!(
        r1.status,
        200,
        "thinking envelope translation fallback: {}",
        r1.text()
    );
    assert_eq!(
        native_mock.hit_count(),
        0,
        "self-made thinking envelope history must NEVER go native"
    );
    assert_eq!(
        anth_mock.hit_count(),
        1,
        "self-made thinking envelope history must go translation"
    );
    let u1_str = String::from_utf8(anth_mock.bodies()[0].clone()).unwrap();
    assert!(
        u1_str.contains("prior self envelope secret thought") && u1_str.contains("sig-self-999"),
        "self thinking envelope losslessly decoded into upstream thinking block: {u1_str}"
    );
    assert_eq!(r1.json()["status"], json!("completed"));

    // Case 2: search self-envelope in history -> translation lane, native still untouched.
    let body2 = json!({
        "model": "np-codex",
        "input": [
            {"role": "user", "content": "search then ask"},
            {"type": "reasoning", "summary": [], "encrypted_content": search_env},
            {"role": "user", "content": "summarize result"}
        ],
        "stream": false
    })
    .to_string();
    let r2 = post_srv(&srv, "/v1/responses", &body2).await;
    assert_eq!(
        r2.status,
        200,
        "search envelope translation fallback: {}",
        r2.text()
    );
    assert_eq!(
        native_mock.hit_count(),
        0,
        "self-made search envelope history must NEVER go native"
    );
    assert_eq!(anth_mock.hit_count(), 2);

    // Case 3: legacy p429-ant-* prefix self-envelope also cuts to translation.
    let legacy_body = json!({
        "model": "np-codex",
        "input": [
            {"type": "reasoning", "summary": [], "encrypted_content": format!("p429-ant-thinking-v1:{think_env}")},
            {"role": "user", "content": "continue legacy"}
        ],
        "stream": false
    })
    .to_string();
    let r3 = post_srv(&srv, "/v1/responses", &legacy_body).await;
    assert_eq!(r3.status, 200, "legacy prefix fallback: {}", r3.text());
    assert_eq!(native_mock.hit_count(), 0);
    assert_eq!(anth_mock.hit_count(), 3);
}

#[tokio::test]
async fn envelope_cut_pure_openai_ciphertext_and_new_conversations_native_byte_identical() {
    let anth_mock =
        spawn_sync_upstream(|_req| MockResp::sse(&anth_text_sse("should not translate", 5))).await;
    let native_mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            &resp_json_full(
                "np-pure",
                "completed",
                vec![r_reason_item(), r_msg_item("native pure reply")],
                json!({"effort": "high"}),
                None,
            ),
        )
    })
    .await;

    // Route has NO `model` override, NO `effort` pin so nothing rewrites upstream body.
    let cfg = cfg_from_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "convertAlltoStream": false,
            "upstream": "{}",
            "max_retries": 0,
            "retry_status_codes": [],
            "routes": [{{"pattern": "np-*", "url": "{}", "responseAPI_URL": "{}"}}]
        }}"#,
        anth_mock.base_url, anth_mock.base_url, native_mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;

    // Case 1: brand-new plain string input, no max_output_tokens -> upstream body byte-identical.
    let raw1 = r#"{"model":"np-new","input":"brand new pure conversation","reasoning":{"effort":"high"},"stream":false}"#;
    let r1 = post_srv(&srv, "/v1/responses", raw1).await;
    assert_eq!(r1.status, 200, "{}", r1.text());
    assert_eq!(native_mock.hit_count(), 1);
    assert_eq!(
        native_mock.bodies()[0],
        raw1.as_bytes(),
        "pure new conversation native body must be byte-for-byte identical upstream"
    );

    // Case 2: multi-turn history containing ONLY genuine OpenAI encrypted_content + developer messages + tool calls.
    // Keep developer items in their original positions: native full blood must not strip or reorder them.
    let raw2 = r#"{"model":"np-pure","instructions":"stay pure","input":[{"type":"message","role":"developer","content":[{"type":"input_text","text":"dev rule 1"}]},{"type":"reasoning","id":"rs_oa1","summary":[],"encrypted_content":"gAAAAABkF2x9OpaqueOpenAIciphertext_0123456789abcdefghijklmnopqrstuvwxyzABCDEFG"},{"type":"message","role":"user","content":[{"type":"input_text","text":"continue"}]},{"type":"message","role":"developer","content":[{"type":"input_text","text":"mid-turn developer instruction"}]},{"type":"function_call","name":"exec","arguments":"{\"cmd\":\"ls\"}","call_id":"call_9"},{"type":"function_call_output","call_id":"call_9","output":"ok"}],"reasoning":{"effort":"high","summary":"auto"},"stream":false}"#;
    let r2 = post_srv(&srv, "/v1/responses", raw2).await;
    assert_eq!(r2.status, 200, "{}", r2.text());
    assert_eq!(native_mock.hit_count(), 2);
    assert_eq!(native_mock.bodies()[1], raw2.as_bytes(), "OpenAI ciphertext history native body must be byte-for-byte identical (no envelope stripping!)");
    let j2 = r2.json();
    assert_eq!(j2["model"], json!("np-pure"));
    assert!(
        j2["output"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["type"] == "reasoning"),
        "native pure history response reasoning not stripped"
    );
    assert_eq!(
        anth_mock.hit_count(),
        0,
        "translation upstream never touched for pure histories"
    );

    // Case 3: stream:true pure history -> also native and upstream input byte-identical.
    let raw3 = r#"{"model":"np-pure","input":[{"type":"reasoning","id":"rs_oa2","summary":[],"encrypted_content":"gAAAAABkF2x9AnotherOpenAICiphertextPayload9876543210zyxwvutsrqponmlkjihgfedcba"},{"role":"user","content":"next turn"}],"stream":true}"#;
    // Upstream mock returns JSON for stream:true too? Native lane non-SSE upstream JSON with stream:true client:
    // ForwardProcessor handles non-SSE; instead give SSE mock for stream test in dedicated mock below.
    let native_sse_mock = spawn_sync_upstream(|_req| {
        MockResp::sse(&resp_sse_items(
            "np-pure",
            "high",
            vec![r_reason_item(), r_msg_item("sse native ok")],
            "completed",
            0,
        ))
    })
    .await;
    rig.store_config_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "{}",
            "max_retries": 0,
            "retry_status_codes": [],
            "convertAlltoStream": false,
            "routes": [{{"pattern": "np-*", "url": "{}", "responseAPI_URL": "{}"}}]
        }}"#,
        anth_mock.base_url, anth_mock.base_url, native_sse_mock.base_url
    ));
    let r3 = post_srv(&srv, "/v1/responses", raw3).await;
    assert_eq!(r3.status, 200, "stream pure: {}", r3.text());
    assert_eq!(
        native_sse_mock.bodies()[0],
        raw3.as_bytes(),
        "stream:true pure history native body byte-identical"
    );
    assert!(r3.text().contains("response.completed"));
    assert_eq!(anth_mock.hit_count(), 0);
}

// ---------------------------------------------------------------------------
// Group D: Native upstream errors truthfulness and silent non-stream retries
// ---------------------------------------------------------------------------

#[tokio::test]
async fn native_upstream_http_errors_pass_through_truthfully_no_auto_translate() {
    for (code, err_code, err_type, msg) in [
        (
            404u16,
            "model_not_found",
            "invalid_request_error",
            "native endpoint model not found xyz",
        ),
        (
            400u16,
            "invalid_prompt",
            "invalid_request_error",
            "native input rejected by upstream abc",
        ),
        (
            500u16,
            "server_error",
            "server_error",
            "native internal failure 500 details",
        ),
    ] {
        let body = json!({"error": {"message": msg, "type": err_type, "param": Value::Null, "code": err_code}}).to_string();
        let native_mock = spawn_sync_upstream(move |_req| MockResp::json(code, &body)).await;
        let anth_mock = spawn_sync_upstream(|_req| {
            MockResp::sse(&anth_text_sse("should not translate on native error", 5))
        })
        .await;

        let cfg = cfg_from_json(&format!(
            r#"{{
                "preferNativeProtocol": true,
                "upstream": "{}",
                "max_retries": 0,
                "retry_status_codes": [],
                "total_budget_s": 15,
                "routes": [{{"pattern": "np-*", "url": "{}", "responseAPI_URL": "{}"}}]
            }}"#,
            anth_mock.base_url, anth_mock.base_url, native_mock.base_url
        ));
        let rig = ProxyRig::new_with_cfg(cfg);
        let srv = serve_responses_router(&rig.app).await;
        let r = post_srv(
            &srv,
            "/v1/responses",
            r#"{"model":"np-err","input":"hi","stream":false}"#,
        )
        .await;
        assert_eq!(
            r.status,
            code,
            "native {code} status must pass through verbatim, got {} {}",
            r.status,
            r.text()
        );
        assert!(
            r.header("content-type").contains("application/json"),
            "native {code} non-stream error must be JSON: {}",
            r.header("content-type")
        );
        assert!(
            r.text().contains(msg),
            "native {code} error message preserved: {}",
            r.text()
        );
        assert!(
            !r.text().contains("event: error")
                && !r.header("content-type").contains("text/event-stream")
        );
        assert_eq!(
            anth_mock.hit_count(),
            0,
            "native {code} must NEVER silently fall back to translation"
        );
    }
}

#[tokio::test]
async fn native_nonstream_silent_retry_429_and_exhaustion_never_sse() {
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls2 = calls.clone();
    let native_mock = spawn_sync_upstream(move |_req| {
        let n = calls2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if n < 2 {
            MockResp::json(429, r#"{"error":{"message":"Rate limit reached for native requests","type":"rate_limit_error","param":null,"code":"rate_limit_exceeded"}}"#)
        } else {
            MockResp::json(200, &resp_json_full("up-native", "completed", vec![r_msg_item("succeeded after silent retry")], Value::Null, None))
        }
    })
    .await;
    let cfg = cfg_from_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "http://unused.invalid",
            "max_retries": 3,
            "retry_status_codes": [429],
            "base_delay_s": 0.03,
            "max_delay_s": 0.05,
            "ping_interval_s": 0.005,
            "respect_retry_after": false,
            "total_budget_s": 15,
            "routes": [{{"pattern": "np-*", "responseAPI_URL": "{}"}}]
        }}"#,
        native_mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;
    let r = post_srv(
        &srv,
        "/v1/responses",
        r#"{"model":"np-retry","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(r.status, 200, "silent retry must succeed: {}", r.text());
    assert!(
        r.header("content-type").contains("application/json"),
        "non-stream retry success must be application/json, got {}",
        r.header("content-type")
    );
    assert!(!r.header("content-type").contains("text/event-stream"));
    assert!(
        !r.text().contains("event:") && !r.text().contains(": ping"),
        "non-stream retry body must not contain SSE keepalive or frames: {}",
        r.text()
    );
    assert_eq!(r.json()["object"], json!("response"));
    assert_eq!(native_mock.hit_count(), 3);

    // Exhaustion case: always 429, max_retries 1 -> real HTTP 429 JSON (never 200 SSE).
    let mock_always429 = spawn_sync_upstream(|_req| {
        MockResp::json(429, r#"{"error":{"message":"Persistent native 429 quota exhaustion","type":"rate_limit_error","param":null,"code":"rate_limit_exceeded"}}"#)
    })
    .await;
    let cfg2 = cfg_from_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "http://unused.invalid",
            "max_retries": 1,
            "retry_status_codes": [429],
            "base_delay_s": 0.02,
            "max_delay_s": 0.02,
            "ping_interval_s": 0.005,
            "respect_retry_after": false,
            "total_budget_s": 15,
            "routes": [{{"pattern": "np-*", "responseAPI_URL": "{}"}}]
        }}"#,
        mock_always429.base_url
    ));
    let rig2 = ProxyRig::new_with_cfg(cfg2);
    let srv2 = serve_responses_router(&rig2.app).await;
    let r2 = post_srv(
        &srv2,
        "/v1/responses",
        r#"{"model":"np-retry","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(
        r2.status,
        429,
        "exhausted retries must return real upstream 429, got {} {}",
        r2.status,
        r2.text()
    );
    assert!(
        r2.header("content-type").contains("application/json"),
        "exhausted 429 must be JSON: {}",
        r2.header("content-type")
    );
    assert!(
        !r2.text().contains("event:") && !r2.text().contains("data:"),
        "exhausted non-stream error has no SSE frames: {}",
        r2.text()
    );
    assert!(
        r2.text().contains("Persistent native 429 quota exhaustion")
            || r2.text().contains("rate_limit"),
        "real 429 detail preserved: {}",
        r2.text()
    );
}

// ---------------------------------------------------------------------------
// Group E: Native off->low (convertOff2Low) and claudeSearchThinking on native lane
// ---------------------------------------------------------------------------

#[tokio::test]
async fn native_off2low_stream_sse_strips_reasoning_renumbers_restores_reasoning_and_max_out() {
    let sse = resp_sse_items(
        "up-native-secret",
        "low",
        vec![r_reason_item(), r_msg_item("Visible answer text")],
        "completed",
        0,
    );
    let native_mock = spawn_sync_upstream(move |_req| MockResp::sse(&sse)).await;

    let cfg = cfg_from_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "http://unused.invalid",
            "max_retries": 0,
            "retry_status_codes": [],
            "total_budget_s": 15,
            "routes": [{{"pattern": "np-*", "responseAPI_URL": "{}", "model": "up-native-secret", "convertOff2Low": "translate"}}]
        }}"#,
        native_mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;

    let r = post_srv(&srv, "/v1/responses", r#"{"model":"np-client-model","input":"hi","stream":true,"max_output_tokens":1024,"reasoning":{"effort":"none"}}"#).await;
    assert_eq!(r.status, 200, "native off->low SSE: {}", r.text());
    assert!(
        r.header("content-type").contains("text/event-stream"),
        "stream:true client gets SSE: {}",
        r.header("content-type")
    );

    // Upstream got effort=low (not none), model rewritten, max_output_tokens stripped, no Anthropic thinking key.
    let uj: Value = serde_json::from_slice(&native_mock.bodies()[0]).unwrap();
    assert_eq!(
        uj["reasoning"]["effort"],
        json!("low"),
        "upstream effort upgraded off->low"
    );
    assert!(uj.get("max_output_tokens").is_none());
    assert_eq!(uj["model"], json!("up-native-secret"));
    assert!(uj.get("thinking").is_none() && uj.get("output_config").is_none());

    // Downstream SSE: no reasoning events, no secret chain, contiguous seq & output_index, restored reasoning/model/max_out.
    assert!(
        !r.text().contains("internal chain"),
        "reasoning delta text must be stripped: {}",
        r.text()
    );
    let parsed = parse_resp_sse_strict(&r.text());
    assert_contiguous_seq(&parsed.datas);
    for (name, d) in parsed.names.iter().zip(parsed.datas.iter()) {
        assert!(
            !name.starts_with("response.reasoning"),
            "no reasoning event leaked: {name}"
        );
        assert!(
            d["item"]["type"].as_str() != Some("reasoning"),
            "no reasoning item in event: {d}"
        );
        if let Some(oi) = d.get("output_index") {
            assert_eq!(
                oi.as_i64(),
                Some(0),
                "only surviving message item, renumbered output_index 0: {d}"
            );
        }
        if let Some(iid) = d.get("item_id").and_then(|v| v.as_str()) {
            assert_eq!(
                iid, "msg_up_1",
                "no events reference dropped reasoning item_id: {d}"
            );
        }
        if let Some(resp) = d.get("response") {
            assert_eq!(
                resp["model"],
                json!("np-client-model"),
                "model written back on response.* events: {resp}"
            );
            assert_eq!(
                resp["reasoning"]["effort"],
                json!("none"),
                "client original reasoning restored: {resp}"
            );
            assert_eq!(
                resp["max_output_tokens"],
                json!(1024),
                "client max_output_tokens echoed on response.* events"
            );
        }
    }
    let term = parsed.datas.last().unwrap();
    assert_eq!(term["type"], json!("response.completed"));
    let t_out = term["response"]["output"].as_array().unwrap();
    assert_eq!(
        t_out.len(),
        1,
        "terminal response.output has only surviving message: {t_out:?}"
    );
    assert_eq!(t_out[0]["type"], json!("message"));
    assert_eq!(term["response"]["status"], json!("completed"));
    assert_eq!(
        term["response"]["usage"]["output_tokens"],
        json!(80),
        "real upstream usage total preserved"
    );
    assert_eq!(
        term["response"]["usage"]["output_tokens_details"]["reasoning_tokens"],
        json!(12),
        "real numeric reasoning_tokens count preserved"
    );
}

#[tokio::test]
async fn native_off2low_nonstream_json_streamify_and_all_stripped_placeholder() {
    // Sub-run 1: non-stream upstream JSON with reasoning + message -> non-stream client gets clean JSON.
    let json_body = resp_json_full(
        "up-native",
        "completed",
        vec![r_reason_item(), r_msg_item("clean nonstream text")],
        json!({"effort": "low"}),
        None,
    );
    let nat_json = spawn_sync_upstream(move |_req| MockResp::json(200, &json_body)).await;
    let rig = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{"preferNativeProtocol": true, "upstream": "http://unused.invalid", "convertAlltoStream": false, "max_retries": 0, "retry_status_codes": [], "routes": [{{"pattern": "np-*", "responseAPI_URL": "{}", "model": "up-native", "convertOff2Low": "translate"}}]}}"#,
        nat_json.base_url
    )));
    let srv = serve_responses_router(&rig.app).await;
    let r = post_srv(&srv, "/v1/responses", r#"{"model":"np-client-ns","input":"hi","stream":false,"max_output_tokens":512,"reasoning":{"effort":"none"}}"#).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.header("content-type").contains("application/json"));
    let j = r.json();
    assert_eq!(j["status"], json!("completed"));
    assert_eq!(j["model"], json!("np-client-ns"));
    assert_eq!(j["max_output_tokens"], json!(512));
    assert_eq!(j["reasoning"]["effort"], json!("none"));
    assert_eq!(j["usage"]["output_tokens"], json!(80));
    let o = j["output"].as_array().unwrap();
    assert_eq!(o.len(), 1);
    assert_eq!(o[0]["type"], json!("message"));

    // Sub-run 2: non-stream client, upstream sends SSE with ONLY reasoning (all stripped) -> rebuilt JSON with minimal " " message.
    let sse_only_r = resp_sse_items("up-native", "low", vec![r_reason_item()], "completed", 0);
    let nat_sse_r = spawn_sync_upstream(move |_req| MockResp::sse(&sse_only_r)).await;
    let rig2 = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{"preferNativeProtocol": true, "upstream": "http://unused.invalid", "convertAlltoStream": true, "max_retries": 0, "retry_status_codes": [], "routes": [{{"pattern": "np-*", "responseAPI_URL": "{}", "convertOff2Low": "all"}}]}}"#,
        nat_sse_r.base_url
    )));
    let srv2 = serve_responses_router(&rig2.app).await;
    let r2 = post_srv(&srv2, "/v1/responses", r#"{"model":"np-np-client-ns2","input":"hi","stream":false,"max_output_tokens":512,"reasoning":{"effort":"none"}}"#).await;
    assert_eq!(r2.status, 200, "{}", r2.text());
    assert!(
        r2.header("content-type").contains("application/json"),
        "streamify non-stream returns JSON: {}",
        r2.header("content-type")
    );
    assert!(
        !r2.text().contains("event:"),
        "no SSE frames in non-stream body"
    );
    let j2 = r2.json();
    assert_eq!(j2["status"], json!("completed"));
    assert_eq!(j2["reasoning"]["effort"], json!("none"));
    let o2 = j2["output"].as_array().unwrap();
    assert_eq!(
        o2.len(),
        1,
        "minimal placeholder replaces all-stripped reasoning: {j2}"
    );
    assert_eq!(o2[0]["type"], json!("message"));
    assert_eq!(o2[0]["content"][0]["text"], json!(" "));
}

#[tokio::test]
async fn native_off2low_stream_all_reasoning_placeholder_and_failed_no_placeholder() {
    // Stream:true all-reasoning -> exact 6-step lifecycle before response.completed with matching status.
    let sse_only = resp_sse_items("up-native", "low", vec![r_reason_item()], "completed", 0);
    let nat1 = spawn_sync_upstream(move |_req| MockResp::sse(&sse_only)).await;
    let rig1 = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{"preferNativeProtocol": true, "upstream": "http://unused.invalid", "max_retries": 0, "retry_status_codes": [], "routes": [{{"pattern": "np-*", "responseAPI_URL": "{}", "convertOff2Low": "translate"}}]}}"#,
        nat1.base_url
    )));
    let srv1 = serve_responses_router(&rig1.app).await;
    let r1 = post_srv(
        &srv1,
        "/v1/responses",
        r#"{"model":"np-client-ph","input":"hi","stream":true,"reasoning":{"effort":"none"}}"#,
    )
    .await;
    assert_eq!(r1.status, 200, "{}", r1.text());
    let p1 = parse_resp_sse_strict(&r1.text());
    assert_contiguous_seq(&p1.datas);
    let ph_types = [
        "response.output_item.added",
        "response.content_part.added",
        "response.output_text.delta",
        "response.output_text.done",
        "response.content_part.done",
        "response.output_item.done",
    ];
    let term_pos = p1
        .names
        .iter()
        .position(|n| n == "response.completed")
        .expect("response.completed present");
    assert!(
        term_pos >= 6,
        "6-step placeholder emitted before terminal: {:?}",
        p1.names
    );
    assert_eq!(
        &p1.names[term_pos - 6..term_pos],
        &ph_types[..],
        "exact 6-step minimal lifecycle order"
    );
    for (k, name) in ph_types.iter().enumerate() {
        let ev = &p1.datas[term_pos - 6 + k];
        assert_eq!(ev["output_index"], json!(0), "{name} output_index 0");
        if *name == "response.output_text.delta" {
            assert_eq!(ev["delta"], json!(" "));
        }
        if *name == "response.output_text.done" {
            assert_eq!(ev["text"], json!(" "));
        }
    }
    let last1 = p1.datas.last().unwrap();
    assert_eq!(last1["response"]["output"].as_array().unwrap().len(), 1);
    assert_eq!(
        last1["response"]["output"][0]["content"][0]["text"],
        json!(" ")
    );
    assert_eq!(last1["response"]["reasoning"]["effort"], json!("none"));

    // Non-stream upstream JSON status=failed with reasoning -> strip reasoning, NO fake success, NO placeholder.
    let failed_json = json!({
        "id": "resp_failed_up",
        "object": "response",
        "created_at": 1700001000,
        "status": "failed",
        "model": "up-native",
        "output": [r_reason_item()],
        "error": {"code": "server_error", "message": "native upstream failed hard"},
        "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}
    })
    .to_string();
    let nat2 = spawn_sync_upstream(move |_req| MockResp::json(200, &failed_json)).await;
    let rig2 = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{"preferNativeProtocol": true, "upstream": "http://unused.invalid", "convertAlltoStream": false, "max_retries": 0, "retry_status_codes": [], "routes": [{{"pattern": "np-*", "responseAPI_URL": "{}", "convertOff2Low": "translate"}}]}}"#,
        nat2.base_url
    )));
    let srv2 = serve_responses_router(&rig2.app).await;
    let r2 = post_srv(
        &srv2,
        "/v1/responses",
        r#"{"model":"np-client-f","input":"hi","stream":false,"reasoning":{"effort":"none"}}"#,
    )
    .await;
    assert!(
        r2.header("content-type").contains("application/json"),
        "non-stream failed body is JSON: {}",
        r2.header("content-type")
    );
    assert!(
        !r2.text().contains("event:") && !r2.text().contains("data:"),
        "no SSE frames for non-stream client"
    );
    let j2 = r2.json();
    assert_ne!(
        j2["status"],
        json!("completed"),
        "failed upstream body never faked into completed: {j2}"
    );
    assert_eq!(
        j2["error"]["code"],
        json!("server_error"),
        "real upstream error code preserved: {j2}"
    );
    assert_eq!(
        j2["error"]["message"],
        json!("native upstream failed hard"),
        "real upstream error message preserved: {j2}"
    );
    assert!(
        !r2.text().contains(r#""text":" ""#),
        "failed response must NEVER insert minimal space placeholder: {j2}"
    );
    assert!(
        !r2.text().contains(r#""type":"reasoning""#),
        "failed error envelope never leaks reasoning item: {j2}"
    );
    if let Some(out2) = j2.get("output").and_then(|v| v.as_array()) {
        assert!(
            out2.is_empty(),
            "failed response with stripped reasoning keeps output empty (no placeholder): {j2}"
        );
    }
}

#[tokio::test]
async fn native_off2low_400_fallback_restores_original_reasoning_and_disables_strip_both_paths() {
    // Two error body shapes:
    // A) mentions "reasoning effort" -> handled by next_responses_reasoning_fallback stage 0 (revert to client original).
    // B) avoids "reasoning"/"effort" words -> next_responses_reasoning_fallback returns None, handled by n2l_mode fallback.
    for err_msg in [
        "reasoning effort low is not supported on this model",
        "requested parameter configuration value is not allowed",
    ] {
        let eb = json!({"error": {"message": err_msg, "type": "invalid_request_error", "param": Value::Null, "code": "unsupported_value"}}).to_string();
        let sse_ok = resp_sse_items(
            "up-native",
            "none",
            vec![r_msg_item("clean none fallback answer")],
            "completed",
            0,
        );
        let mock = spawn_sync_upstream(move |req| {
            let b = req.json().unwrap_or(json!({}));
            let eff = b["reasoning"]["effort"].as_str().unwrap_or("").to_string();
            if eff == "low" {
                MockResp::json(400, &eb)
            } else {
                MockResp::sse(&sse_ok)
            }
        })
        .await;

        let cfg = cfg_from_json(&format!(
            r#"{{
                "preferNativeProtocol": true,
                "upstream": "http://unused.invalid",
                "max_retries": 0,
                "retry_status_codes": [],
                "total_budget_s": 15,
                "routes": [{{"pattern": "np-*", "responseAPI_URL": "{}", "convertOff2Low": "translate"}}]
            }}"#,
            mock.base_url
        ));
        let rig = ProxyRig::new_with_cfg(cfg);
        let srv = serve_responses_router(&rig.app).await;
        let r = post_srv(
            &srv,
            "/v1/responses",
            r#"{"model":"np-fb","input":"hi","stream":true,"reasoning":{"effort":"none"}}"#,
        )
        .await;
        assert_eq!(
            r.status,
            200,
            "off->low 400 fallback ({err_msg}) must succeed: {}",
            r.text()
        );

        let bs: Vec<Value> = mock
            .bodies()
            .iter()
            .map(|b| serde_json::from_slice(b).unwrap())
            .collect();
        assert_eq!(
            bs.len(),
            2,
            "exactly one internal fallback retry ({err_msg}): {bs:?}"
        );
        assert_eq!(bs[0]["reasoning"]["effort"], json!("low"));
        assert_eq!(
            bs[1]["reasoning"]["effort"],
            json!("none"),
            "second attempt restores client original effort none"
        );

        let parsed = parse_resp_sse_strict(&r.text());
        assert_contiguous_seq(&parsed.datas);
        let last = parsed.datas.last().unwrap();
        assert_eq!(last["type"], json!("response.completed"));
        assert_eq!(last["response"]["status"], json!("completed"));
        assert_eq!(
            last["response"]["reasoning"]["effort"],
            json!("none"),
            "client original reasoning echoed: {last}"
        );
        assert_eq!(last["response"]["usage"]["output_tokens"], json!(80));
        let out = last["response"]["output"].as_array().unwrap();
        assert!(out.iter().all(|i| i["type"] != "reasoning"));
        assert!(
            out.iter()
                .all(|i| i["content"][0]["text"].as_str() != Some(" ")),
            "fallback non-strip response must not contain synthetic space placeholder: {out:?}"
        );
        assert!(r.text().contains("clean none fallback answer"));
    }
}

#[tokio::test]
async fn native_claude_search_thinking_effort_mapping_and_strip() {
    let sse = resp_sse_items(
        "up-native",
        "xhigh",
        vec![r_reason_item(), r_msg_item("search summary answer")],
        "completed",
        0,
    );
    let native_mock = spawn_sync_upstream(move |_req| MockResp::sse(&sse)).await;

    let cfg = cfg_from_json(&format!(
        r#"{{
            "preferNativeProtocol": true,
            "upstream": "http://unused.invalid",
            "max_retries": 0,
            "retry_status_codes": [],
            "routes": [{{"pattern": "cs-*", "responseAPI_URL": "{}", "model": "up-native", "claudeSearchThinking": "max", "noBullshitOnEmptyStandaloneSearch": false}}]
        }}"#,
        native_mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;

    // Standalone search with guard false stays native; claudeSearchThinking=max -> reasoning.effort=xhigh upstream, reasoning stripped downstream.
    let r = post_srv(&srv, "/v1/responses", r#"{"model":"cs-model","input":"today AI news digest","tools":[{"type":"web_search"}],"stream":true}"#).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let uj: Value = serde_json::from_slice(&native_mock.bodies()[0]).unwrap();
    assert_eq!(
        uj["reasoning"]["effort"],
        json!("xhigh"),
        "claudeSearchThinking=max maps to native effort=xhigh: {uj}"
    );
    assert!(
        uj.get("thinking").is_none() && uj.get("output_config").is_none(),
        "native body never gets Anthropic thinking/output_config keys"
    );
    assert_eq!(uj["input"], json!("today AI news digest"));

    let parsed = parse_resp_sse_strict(&r.text());
    assert_contiguous_seq(&parsed.datas);
    assert!(!r.text().contains("internal chain"));
    let term = parsed.datas.last().unwrap();
    assert_eq!(term["type"], json!("response.completed"));
    assert!(
        term["response"]["output"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["type"] != "reasoning"),
        "search thinking stripped for thinking-off client: {term}"
    );
    assert!(
        term["response"].get("reasoning").is_none(),
        "client sent no reasoning -> no reasoning field leaked on native rewrite: {term}"
    );
    assert_eq!(term["response"]["model"], json!("cs-model"));
}

#[tokio::test]
async fn native_reasoning_pin_restore_vs_passthrough_and_incomplete_max_output_carveout() {
    // Case 1: route effort "max" pins upstream verbatim to "max"; downstream gets client's original reasoning back.
    let sse_pin = resp_sse_items(
        "up-native",
        "xhigh",
        vec![r_reason_item(), r_msg_item("pinned answer")],
        "completed",
        0,
    );
    let m1 = spawn_sync_upstream(move |_req| MockResp::sse(&sse_pin)).await;
    let rig1 = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{"preferNativeProtocol": true, "upstream": "http://unused.invalid", "max_retries": 0, "retry_status_codes": [], "routes": [{{"pattern": "np-*", "responseAPI_URL": "{}", "model": "up-native", "effort": "max"}}]}}"#,
        m1.base_url
    )));
    let srv1 = serve_responses_router(&rig1.app).await;
    let r1 = post_srv(&srv1, "/v1/responses", r#"{"model":"np-pin","input":"hi","stream":true,"reasoning":{"effort":"medium","summary":"concise"}}"#).await;
    assert_eq!(r1.status, 200, "{}", r1.text());
    let u1: Value = serde_json::from_slice(&m1.bodies()[0]).unwrap();
    assert_eq!(u1["reasoning"]["effort"], json!("max"));
    let p1 = parse_resp_sse_strict(&r1.text());
    let last1 = p1.datas.last().unwrap();
    assert_eq!(
        last1["response"]["reasoning"]["effort"],
        json!("medium"),
        "client original reasoning effort echoed"
    );
    assert_eq!(last1["response"]["reasoning"]["summary"], json!("concise"));
    assert_eq!(last1["response"]["model"], json!("np-pin"));
    // Reasoning items NOT stripped when only effort pin changed (client wanted medium thinking).
    assert!(last1["response"]["output"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["type"] == "reasoning"));

    // Case 2: route effort == client effort ("high") -> upstream reasoning unchanged -> upstream response reasoning passed verbatim.
    let sse_same = resp_sse_items(
        "up-native",
        "high",
        vec![r_msg_item("same effort answer")],
        "completed",
        0,
    );
    let m2 = spawn_sync_upstream(move |_req| MockResp::sse(&sse_same)).await;
    let rig2 = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{"preferNativeProtocol": true, "upstream": "http://unused.invalid", "max_retries": 0, "retry_status_codes": [], "routes": [{{"pattern": "np-*", "responseAPI_URL": "{}", "effort": "high"}}]}}"#,
        m2.base_url
    )));
    let srv2 = serve_responses_router(&rig2.app).await;
    let r2 = post_srv(
        &srv2,
        "/v1/responses",
        r#"{"model":"np-same","input":"hi","stream":false,"reasoning":{"effort":"high"}}"#,
    )
    .await;
    assert_eq!(r2.status, 200, "{}", r2.text());
    assert_eq!(r2.json()["reasoning"]["effort"], json!("high"));

    // Case 3: genuine upstream incomplete due to max_output_tokens -> status/incomplete_details truthful, max_output_tokens NOT echoed.
    let inc_json = resp_json_full(
        "up-native",
        "incomplete",
        vec![r_msg_item("partial cut by upstream")],
        json!({"effort": "low"}),
        None,
    );
    let m3 = spawn_sync_upstream(move |_req| MockResp::json(200, &inc_json)).await;
    let rig3 = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{"preferNativeProtocol": true, "upstream": "http://unused.invalid", "max_retries": 0, "retry_status_codes": [], "routes": [{{"pattern": "np-*", "responseAPI_URL": "{}"}}]}}"#,
        m3.base_url
    )));
    let srv3 = serve_responses_router(&rig3.app).await;
    let r3 = post_srv(&srv3, "/v1/responses", r#"{"model":"np-inc","input":"hi","stream":false,"max_output_tokens":64,"reasoning":{"effort":"low"}}"#).await;
    assert_eq!(r3.status, 200, "{}", r3.text());
    let j3 = r3.json();
    assert_eq!(
        j3["status"],
        json!("incomplete"),
        "genuine incomplete status never rewritten: {j3}"
    );
    assert_eq!(
        j3["incomplete_details"]["reason"],
        json!("max_output_tokens")
    );
    assert!(
        j3.get("max_output_tokens").is_none(),
        "incomplete max_output_tokens carveout must not echo client's max_output_tokens: {j3}"
    );
}

#[tokio::test]
async fn translated_low_effort_uses_uncapped_budget_and_classifier_low_is_idempotent() {
    let mock = spawn_sync_upstream(|_req| MockResp::sse(&anth_think_sse())).await;

    // A) Ordinary budget-only model (route thinking="budget") with explicit effort low -> budget_tokens = max_tokens - 1,
    //    client thinking NOT stripped (client asked for low).
    let rig_a = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{
            "upstream": "{}",
            "max_retries": 0,
            "retry_status_codes": [],
            "total_budget_s": 15,
            "routes": [{{"pattern": "b-low*", "url": "{}", "model": "deepseek-budget", "thinking": "budget"}}]
        }}"#,
        mock.base_url, mock.base_url
    )));
    let srv_a = serve_responses_router(&rig_a.app).await;
    let ra = post_srv(
        &srv_a,
        "/v1/responses",
        r#"{"model":"b-low-1","input":"hi","stream":true,"reasoning":{"effort":"low"}}"#,
    )
    .await;
    assert_eq!(ra.status, 200, "budget low translate: {}", ra.text());
    let ua: Value = serde_json::from_slice(&mock.bodies()[0]).unwrap();
    assert_eq!(ua["thinking"]["type"], json!("enabled"));
    assert_eq!(
        ua["thinking"]["budget_tokens"],
        json!(131071),
        "explicit low effort uses uncapped budget_tokens = max_tokens - 1: {ua}"
    );
    assert!(
        ra.text().contains("thinking") || ra.text().contains("reasoning"),
        "client-requested low reasoning is not stripped on return"
    );

    // B) Exact g4 classifier case: codex=low policy + client effort low on budget-class model -> idempotent pass-through.
    mock.clear();
    let cls_stats_mock = mock.base_url.clone();
    let rig_b = ProxyRig::new_with_cfg(cfg_from_json(&format!(
        r#"{{
            "upstream": "{}",
            "max_retries": 0,
            "retry_status_codes": [],
            "total_budget_s": 15,
            "classifier_route": {{"url": "{}", "classifier_thinking_codex": "low"}},
            "routes": []
        }}"#,
        cls_stats_mock, cls_stats_mock
    )));
    let srv_b = serve_responses_router(&rig_b.app).await;
    let rb = post_srv(&srv_b, "/v1/responses", r#"{"model":"fable","instructions":"You are judging one planned coding-agent action.","reasoning":{"effort":"low"},"input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"approve?"}]}],"stream":true}"#).await;
    assert_eq!(rb.status, 200, "g4 classifier low: {}", rb.text());
    assert_eq!(
        mock.bodies().len(),
        1,
        "classifier low pass-through must not trigger internal retries"
    );
    let ub: Value = serde_json::from_slice(&mock.bodies()[0]).unwrap();
    assert_eq!(
        ub["thinking"]["type"],
        json!("enabled"),
        "already-low must NOT be off-normalized upstream: {ub}"
    );
    assert_eq!(
        ub["thinking"]["budget_tokens"],
        json!(131071),
        "upstream budget is uncapped max_tokens - 1: {ub}"
    );
    assert!(
        rb.text().contains(r#""type":"reasoning""#),
        "client-asked low reasoning passes through on classifier low: {}",
        rb.text()
    );

    let st = &rig_b.app.recorder.stats;
    assert_eq!(
        st.classifier_hits.load(Ordering::SeqCst),
        1,
        "classifier hit counted"
    );
    assert_eq!(
        st.classifier_hits_codex.load(Ordering::SeqCst),
        1,
        "codex classifier hit counted"
    );
    assert_eq!(
        st.classifier_rewrites.load(Ordering::SeqCst),
        0,
        "already-low must not count a thinking rewrite (classifierNoThink)"
    );
    assert_eq!(
        st.classifier_rewrites_codex.load(Ordering::SeqCst),
        0,
        "already-low must not count codex rewrite"
    );
}

#[tokio::test]
async fn all_uncapped_translation_budgets_equal_final_max_tokens_minus_one() {
    let cases = [
        (
            "explicit low",
            r#""thinking":"budget""#,
            r#""reasoning":{"effort":"low"}"#,
            99999i64,
            false,
        ),
        (
            "explicit minimal",
            r#""thinking":"budget""#,
            r#""reasoning":{"effort":"minimal"}"#,
            77777,
            false,
        ),
        (
            "explicit medium",
            r#""thinking":"budget""#,
            r#""reasoning":{"effort":"medium"}"#,
            88888,
            false,
        ),
        (
            "off->low Stealth",
            r#""thinking":"budget","convertOff2Low":"translate""#,
            r#""reasoning":{"effort":"none"}"#,
            123456,
            true,
        ),
        (
            "default 131072 low",
            r#""thinking":"budget""#,
            r#""reasoning":{"effort":"low"}"#,
            131072,
            false,
        ),
        (
            "TryOn tool continuation",
            r#""thinking":"budget""#,
            "",
            98765,
            false,
        ),
    ];
    for (name, route_extra, body_extra, target_mt, expect_strip) in cases {
        let mock = spawn_sync_upstream(|_req| MockResp::sse(&anth_think_sse())).await;
        let raw_cfg = format!(
            r#"{{"upstream":"{u}","max_retries":0,"retry_status_codes":[],"total_budget_s":15,"routes":[{{"pattern":"u-*","url":"{u}","model":"budget-target","maxOutputToken":{mt},{rextra}}}]}}"#,
            u = mock.base_url,
            mt = target_mt,
            rextra = route_extra
        );
        let cfg = cfg_from_json(&raw_cfg);
        let rig = ProxyRig::new_with_cfg(cfg);
        let srv = serve_responses_router(&rig.app).await;
        let input_part = if name == "TryOn tool continuation" {
            r#""input":[{"type":"function_call","call_id":"c1","name":"get_weather","arguments":"{}"},{"type":"function_call_output","call_id":"c1","output":"sunny"}],"reasoning":{"effort":"low"}"#.to_string()
        } else {
            format!("\"input\":\"hi\"")
                + &if body_extra.is_empty() {
                    String::new()
                } else {
                    format!(",{body_extra}")
                }
        };
        let body = format!(r#"{{"model":"u-1","stream":false,{input_part}}}"#);
        let r = post_srv(&srv, "/v1/responses", &body).await;
        assert_eq!(r.status, 200, "{name} failed: {}", r.text());
        let u: Value = serde_json::from_slice(&mock_last(&mock)).unwrap();
        assert_eq!(
            u["max_tokens"],
            json!(target_mt),
            "{name} upstream max_tokens: {u}"
        );
        assert_eq!(
            u["thinking"]["type"],
            json!("enabled"),
            "{name} thinking enabled: {u}"
        );
        assert_eq!(
            u["thinking"]["budget_tokens"],
            json!(target_mt - 1),
            "{name} budget_tokens must equal max_tokens - 1: {u}"
        );
        let has_reasoning_item = r.text().contains(r#""type":"reasoning""#);
        assert_eq!(
            has_reasoning_item,
            !expect_strip,
            "{name} leak/strip mismatch: {}",
            r.text()
        );
        assert_eq!(
            r.json()["status"],
            json!("completed"),
            "{name} status truth"
        );
    }
}

fn mock_last(mock: &RunningMockServer) -> Vec<u8> {
    let bs = mock.bodies();
    bs.last().cloned().expect("at least one upstream request")
}

#[tokio::test]
async fn native_route_effort_pin_survives_first_400_by_stepping_down_not_reverting_to_client() {
    let sse_ok = resp_sse_items(
        "up-native",
        "high",
        vec![r_reason_item(), r_msg_item("pin stepped down answer")],
        "completed",
        0,
    );
    let mock = spawn_sync_upstream(move |req| {
        let b = req.json().unwrap_or(Value::Null);
        let eff = b["reasoning"]["effort"].as_str().unwrap_or("");
        if eff == "max" {
            assert!(b.get("temperature").is_none(), "pin must strip temperature when thinking enabled: {b}");
            return MockResp::json(
                400,
                r#"{"error":{"message":"Unsupported value: reasoning.effort max is not supported","param":"reasoning.effort","code":"unsupported_value","type":"invalid_request_error"}}"#,
            );
        }
        MockResp::sse(&sse_ok)
    })
    .await;
    let cfg = cfg_from_json(&format!(
        r#"{{"preferNativeProtocol":true,"upstream":"http://unused.invalid","max_retries":0,"retry_status_codes":[],"routes":[{{"pattern":"np-*","responseAPI_URL":"{}","model":"up-native","effort":"max"}}]}}"#,
        mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;
    let r = post_srv(
        &srv,
        "/v1/responses",
        r#"{"model":"np-keep","input":"hi","stream":true,"temperature":0.5,"top_p":0.9,"reasoning":{"effort":"medium","summary":"auto"}}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let bs = mock.bodies();
    assert_eq!(
        bs.len(),
        2,
        "exactly 1 initial literal max + 1 stepped high retry: {bs:?}"
    );
    let b0: Value = serde_json::from_slice(&bs[0]).unwrap();
    let b1: Value = serde_json::from_slice(&bs[1]).unwrap();
    assert_eq!(b0["reasoning"]["effort"], json!("max"));
    assert_eq!(
        b1["reasoning"]["effort"],
        json!("high"),
        "must keep pin at high, not revert to medium: {b1}"
    );
    assert!(b1.get("temperature").is_none() && b1.get("top_p").is_none());

    let parsed = parse_resp_sse_strict(&r.text());
    let last = parsed.datas.last().unwrap();
    assert_eq!(last["type"], json!("response.completed"));
    assert_eq!(last["response"]["model"], json!("np-keep"));
    assert_eq!(
        last["response"]["reasoning"]["effort"],
        json!("medium"),
        "downstream echoes client's original reasoning.effort: {last}"
    );
}

#[tokio::test]
async fn native_pin_never_turns_thinking_on_when_client_reasoning_absent_or_off() {
    let sse_ok = resp_sse_items("up-native", "high", vec![r_msg_item("ok")], "completed", 0);
    let mock = spawn_sync_upstream(move |_req| MockResp::sse(&sse_ok)).await;
    let cfg = cfg_from_json(&format!(
        r#"{{"preferNativeProtocol":true,"upstream":"http://unused.invalid","max_retries":0,"retry_status_codes":[],"routes":[{{"pattern":"np-*","responseAPI_URL":"{}","effort":"max"}}]}}"#,
        mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;
    for body in [
        r#"{"model":"np-plain","input":"hi","stream":false}"#,
        r#"{"model":"np-none","input":"hi","stream":false,"reasoning":{"effort":"none"}}"#,
    ] {
        let r = post_srv(&srv, "/v1/responses", body).await;
        assert_eq!(r.status, 200, "{body}: {}", r.text());
        let u: Value = serde_json::from_slice(&mock_last(&mock)).unwrap();
        if body.contains(r#""none""#) {
            assert_eq!(
                u["reasoning"]["effort"],
                json!("none"),
                "client off stays off: {u}"
            );
        } else {
            assert!(
                u.get("reasoning").is_none(),
                "absent reasoning must NOT be fabricated by pin: {u}"
            );
        }
    }
}

#[tokio::test]
async fn native_search_thinking_nonoff_levels_drop_sampling() {
    for (level, want_eff) in [
        ("mid", "medium"),
        ("high", "high"),
        ("max", "xhigh"),
        ("off", "none"),
    ] {
        let body_items = if level == "off" {
            vec![r_msg_item("search done")]
        } else {
            vec![r_reason_item(), r_msg_item("search done")]
        };
        let sse_text = resp_sse_items("up-native", want_eff, body_items, "completed", 0);
        let mock = spawn_sync_upstream(move |_req| MockResp::sse(&sse_text)).await;
        let cfg = cfg_from_json(&format!(
            r#"{{"preferNativeProtocol":true,"upstream":"http://unused.invalid","max_retries":0,"retry_status_codes":[],"routes":[{{"pattern":"np-*","responseAPI_URL":"{}","claudeSearchThinking":"{level}"}}]}}"#,
            mock.base_url
        ));
        let rig = ProxyRig::new_with_cfg(cfg);
        let srv = serve_responses_router(&rig.app).await;
        let r = post_srv(
            &srv,
            "/v1/responses",
            r#"{"model":"np-search","tools":[{"type":"web_search"}],"temperature":0.4,"top_p":0.8,"input":"Perform a web search for the query: latest news","stream":true}"#,
        )
        .await;
        assert_eq!(r.status, 200, "level {level}: {}", r.text());
        let u: Value = serde_json::from_slice(&mock_last(&mock)).unwrap();
        assert_eq!(
            u["reasoning"]["effort"],
            json!(want_eff),
            "level {level}: {u}"
        );
        if level != "off" {
            assert!(
                u.get("temperature").is_none() && u.get("top_p").is_none(),
                "level {level} must drop temperature/top_p: {u}"
            );
        }
    }
}

#[tokio::test]
async fn native_tryon_tool_continuation_retries_thinking_off_on_rejection_without_strip() {
    let err_sse = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"sequence_number\":0,\"response\":{\"id\":\"r_e\",\"object\":\"response\",\"status\":\"in_progress\",\"model\":\"up-native\",\"output\":[],\"reasoning\":{\"effort\":\"high\"}}}\n\n",
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"code\":\"invalid_request_error\",\"message\":\"thinking requires signed history\"}}\n\n"
    );
    let ok_sse = resp_sse_items(
        "up-native",
        "none",
        vec![r_msg_item("continued answer")],
        "completed",
        0,
    );
    let mock = spawn_sync_upstream(move |req| {
        let b = req.json().unwrap_or(Value::Null);
        let eff = b["reasoning"]["effort"].as_str().unwrap_or("");
        if eff == "high" {
            MockResp::sse(err_sse)
        } else {
            MockResp::sse(&ok_sse)
        }
    })
    .await;
    let cfg = cfg_from_json(&format!(
        r#"{{"preferNativeProtocol":true,"upstream":"http://unused.invalid","max_retries":0,"retry_status_codes":[],"routes":[{{"pattern":"np-*","responseAPI_URL":"{}"}}]}}"#,
        mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;
    let r = post_srv(
        &srv,
        "/v1/responses",
        r#"{"model":"np-tryon","input":[{"type":"function_call","call_id":"c1","name":"f","arguments":"{}"},{"type":"function_call_output","call_id":"c1","output":"res"}],"reasoning":{"effort":"high"},"stream":true}"#,
    )
    .await;
    assert_eq!(r.status, 200, "tryon fallback should succeed: {}", r.text());
    let bs = mock.bodies();
    assert_eq!(
        bs.len(),
        2,
        "one TryOn attempt + one thinking-off retry: {bs:?}"
    );
    let u0: Vec<u8> = bs[0].clone();
    let u1: Vec<u8> = bs[1].clone();
    assert_eq!(
        serde_json::from_slice::<Value>(&u0).unwrap()["reasoning"]["effort"],
        json!("high")
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&u1).unwrap()["reasoning"]["effort"],
        json!("none")
    );
    let parsed = parse_resp_sse_strict(&r.text());
    let last = parsed.datas.last().unwrap();
    assert_eq!(last["type"], json!("response.completed"));
    assert_eq!(
        last["response"]["reasoning"]["effort"],
        json!("high"),
        "client original reasoning echoed even after TryOn fallback: {last}"
    );
    assert_eq!(
        last["response"]["output"][0]["content"][0]["text"],
        json!("continued answer"),
        "non-stripped fallback answer passes through without placeholder: {last}"
    );
}

#[tokio::test]
async fn route_and_compact_effort_abc_pass_verbatim_on_translate_and_native() {
    for pin_kind in ["route", "compact"] {
        for native in [false, true] {
            let mock = if native {
                let sse_up = resp_sse_items(
                    "up-secret",
                    "abc",
                    vec![r_reason_item(), r_msg_item("literal abc answer")],
                    "completed",
                    0,
                );
                spawn_sync_upstream(move |_req| MockResp::sse(&sse_up)).await
            } else {
                let sse_up = anth_think_sse();
                spawn_sync_upstream(move |_req| MockResp::sse(&sse_up)).await
            };
            let model = if native {
                "np-lit"
            } else {
                "claude-fable-5-abc"
            };
            let mut route = json!({
                "pattern": if native { "np-*" } else { "claude-fable-5*" },
                "model": "up-secret",
            });
            if native {
                route["responseAPI_URL"] = json!(mock.base_url);
            } else {
                route["url"] = json!(mock.base_url);
            }
            if pin_kind == "route" {
                route["effort"] = json!("abc");
            }
            let mut cfg_obj = json!({
                "preferNativeProtocol": native,
                "upstream": "http://unused.invalid",
                "max_retries": 0,
                "retry_status_codes": [],
                "routes": [route],
            });
            if pin_kind == "compact" {
                cfg_obj["compactEffort"] = json!("abc");
            }
            let rig = ProxyRig::new_with_cfg(cfg_from_json(&cfg_obj.to_string()));
            let srv = serve_responses_router(&rig.app).await;
            let body = if pin_kind == "compact" {
                json!({
                    "model": model,
                    "input": "CRITICAL: Respond with TEXT ONLY. Summarize.",
                    "stream": true,
                    "reasoning": {"effort": "medium"}
                })
                .to_string()
            } else {
                json!({
                    "model": model,
                    "input": "hi",
                    "stream": true,
                    "reasoning": {"effort": "medium"}
                })
                .to_string()
            };
            let r = post_srv(&srv, "/v1/responses", &body).await;
            assert_eq!(
                r.status,
                200,
                "pin={pin_kind} native={native}: {}",
                r.text()
            );
            assert_eq!(mock.bodies().len(), 1);
            let ub: Value = serde_json::from_slice(&mock.bodies()[0]).unwrap();
            if native {
                assert_eq!(
                    ub["reasoning"]["effort"],
                    json!("abc"),
                    "native reasoning.effort must be literal abc: {ub}"
                );
                assert_eq!(ub["model"], json!("up-secret"));
                assert_eq!(
                    ub["input"],
                    body_value_input(&body),
                    "native upstream input stays verbatim"
                );
            } else {
                assert_eq!(
                    ub["output_config"]["effort"],
                    json!("abc"),
                    "translated output_config.effort must be literal abc: {ub}"
                );
                assert_eq!(ub["thinking"]["type"], json!("adaptive"));
            }
            let parsed = parse_resp_sse_strict(&r.text());
            let term = parsed.datas.last().unwrap();
            assert_eq!(term["type"], json!("response.completed"));
            assert_eq!(term["response"]["model"], json!(model));
            assert_eq!(
                term["response"]["reasoning"]["effort"],
                json!("medium"),
                "downstream echoes client original reasoning.effort=medium: {term}"
            );
        }
    }
}

fn body_value_input(body: &str) -> Value {
    serde_json::from_str::<Value>(body).unwrap()["input"].clone()
}

#[tokio::test]
async fn native_keep_mid_conversation_developer_demotes_late_developer_items() {
    let sse_up = resp_sse_items(
        "up-native",
        "high",
        vec![r_msg_item("ok native dev")],
        "completed",
        0,
    );
    let mock = spawn_sync_upstream(move |_req| MockResp::sse(&sse_up)).await;
    let cfg = cfg_from_json(&format!(
        r#"{{"preferNativeProtocol":true,"keepMidConversationDeveloper":true,"upstream":"http://unused.invalid","max_retries":0,"retry_status_codes":[],"routes":[{{"pattern":"np-*","responseAPI_URL":"{}","model":"up-native"}}]}}"#,
        mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;
    let body = r#"{"model":"np-dev","stream":true,"input":[{"type":"message","role":"developer","content":"early rules"},{"type":"message","role":"user","content":"turn 1"},{"type":"message","role":"assistant","content":"reply 1"},{"type":"message","role":"developer","content":"<command_sessions>snap</command_sessions>"},{"type":"message","role":"user","content":"turn 2"}]}"#;
    let r = post_srv(&srv, "/v1/responses", body).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(mock.bodies().len(), 1);
    let ub: Value = serde_json::from_slice(&mock.bodies()[0]).unwrap();
    let input = ub["input"].as_array().expect("input array");
    assert_eq!(input.len(), 5);
    assert_eq!(input[0]["role"], json!("developer"));
    assert_eq!(input[0]["content"], json!("early rules"));
    assert_eq!(input[3]["role"], json!("user"));
    let text3 = input[3]["content"][0]["text"].as_str().unwrap_or("");
    assert!(
        text3.contains("<command_sessions>snap</command_sessions>")
            && text3.contains(p429_translate::MID_CONVERSATION_SYSTEM_NOTE),
        "late developer item must become an in-place user text block with operator note: {input:?}"
    );
    assert_eq!(input[4]["content"], json!("turn 2"));
    let parsed = parse_resp_sse_strict(&r.text());
    assert_eq!(
        parsed.datas.last().unwrap()["response"]["model"],
        json!("np-dev")
    );
}

#[tokio::test]
async fn native_compact_effort_detects_developer_instructions_and_trailing_tool_outputs() {
    let sse_up = resp_sse_items(
        "up-native",
        "medium",
        vec![r_msg_item("summary result")],
        "completed",
        0,
    );
    let mock = spawn_sync_upstream(move |_req| MockResp::sse(&sse_up)).await;
    let cfg = cfg_from_json(&format!(
        r#"{{"preferNativeProtocol":true,"compactEffort":"max","upstream":"http://unused.invalid","max_retries":0,"retry_status_codes":[],"routes":[{{"pattern":"np-*","responseAPI_URL":"{}","effort":"low"}}]}}"#,
        mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;

    // 1. Compact prompt with developer role prefix + trailing function_call_output after user item.
    let body1 = json!({
        "model": "np-c1",
        "stream": false,
        "reasoning": {"effort": "low"},
        "input": [
            {"type": "message", "role": "developer", "content": "You are Codex"},
            {"type": "message", "role": "user", "content": "You are performing a CONTEXT CHECKPOINT COMPACTION. Write a summary."},
            {"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "c1", "output": "ok"}
        ]
    })
    .to_string();
    let r1 = post_srv(&srv, "/v1/responses", &body1).await;
    assert_eq!(r1.status, 200, "{}", r1.text());
    let u1: Value = serde_json::from_slice(&mock_last(&mock)).unwrap();
    assert_eq!(
        u1["reasoning"]["effort"],
        json!("max"),
        "compactEffort must beat route effort and pin literally as max on native compaction with developer + tool items: {u1}"
    );

    // 2. Summarizer side-call via instructions + closing tag user text on native.
    let body2 = json!({
        "model": "np-c2",
        "stream": true,
        "reasoning": {"effort": "medium"},
        "instructions": "You are an intelligent assistant, tasked with summarizing the following conversation. Use tags.",
        "input": [
            {"type": "message", "role": "user", "content": "history...\n<summarization_request>\nsummary\n</summarization_request>"}
        ]
    })
    .to_string();
    let r2 = post_srv(&srv, "/v1/responses", &body2).await;
    assert_eq!(r2.status, 200, "{}", r2.text());
    let u2: Value = serde_json::from_slice(&mock_last(&mock)).unwrap();
    assert_eq!(
        u2["reasoning"]["effort"],
        json!("max"),
        "compactEffort must trigger on native summarizer side call via instructions: {u2}"
    );
}

#[tokio::test]
async fn native_forced_tool_choice_with_thinking_400_retries_with_reasoning_none() {
    let sse_ok = resp_sse_items(
        "up-native",
        "none",
        vec![r_msg_item("forced tool fallback answer")],
        "completed",
        0,
    );
    let mock = spawn_sync_upstream(move |req| {
        let b = req.json().unwrap_or(Value::Null);
        if b["reasoning"]["effort"] == json!("high") {
            MockResp::json(
                400,
                r#"{"error":{"message":"Tool choice is incompatible with thinking enabled (tool_choice)","type":"invalid_request_error","param":"tool_choice"}}"#,
            )
        } else {
            MockResp::sse(&sse_ok)
        }
    })
    .await;
    let cfg = cfg_from_json(&format!(
        r#"{{"preferNativeProtocol":true,"upstream":"http://unused.invalid","max_retries":0,"retry_status_codes":[],"routes":[{{"pattern":"np-*","responseAPI_URL":"{}"}}]}}"#,
        mock.base_url
    ));
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;
    let r = post_srv(
        &srv,
        "/v1/responses",
        r#"{"model":"np-tc","stream":true,"tool_choice":"required","reasoning":{"effort":"high"},"input":"call a tool"}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let bs = mock.bodies();
    assert_eq!(
        bs.len(),
        2,
        "1 initial thinking attempt + 1 reasoning-off retry: {}",
        bs.len()
    );
    let b0: Value = serde_json::from_slice(&bs[0]).unwrap();
    let b1: Value = serde_json::from_slice(&bs[1]).unwrap();
    assert_eq!(b0["reasoning"]["effort"], json!("high"));
    assert_eq!(b1["reasoning"]["effort"], json!("none"));
    assert_eq!(b1["tool_choice"], json!("required"));
    let parsed = parse_resp_sse_strict(&r.text());
    let term = parsed.datas.last().unwrap();
    assert_eq!(term["type"], json!("response.completed"));
    assert_eq!(term["response"]["reasoning"]["effort"], json!("high"));
    assert_eq!(
        term["response"]["output"][0]["content"][0]["text"],
        json!("forced tool fallback answer")
    );
}
