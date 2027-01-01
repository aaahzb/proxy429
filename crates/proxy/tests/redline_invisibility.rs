#![allow(dead_code, unused_imports)]

//! End-to-end red-line invisibility regressions across native and translated lanes.
//! Runs only against ephemeral localhost mock upstreams (never external services).

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use support::*;

fn parse_sse_events(text: &str) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        if block.trim().is_empty() {
            continue;
        }
        let mut ev = String::new();
        let mut data_lines = Vec::new();
        for line in block.lines() {
            if let Some(e) = line.strip_prefix("event:") {
                ev = e.trim().to_string();
            } else if let Some(d) = line.strip_prefix("data:") {
                data_lines.push(d.trim_start());
            }
        }
        if data_lines.is_empty() {
            continue;
        }
        let payload = data_lines.join("\n");
        let v: Value = serde_json::from_str(&payload).unwrap_or_else(|e| {
            panic!("SSE data must be valid JSON, got {payload:?} ({e}) in block {block:?}")
        });
        out.push((ev, v));
    }
    out
}

fn assert_no_orphan_event_lines(text: &str) {
    for block in text.split("\n\n") {
        if block.trim().is_empty() {
            continue;
        }
        let has_event = block.lines().any(|l| l.starts_with("event:"));
        let has_data = block.lines().any(|l| l.starts_with("data:"));
        assert!(
            !has_event || has_data,
            "orphan event: line without data:: {block:?}"
        );
    }
}

fn assert_every_data_line_is_single_line_json(text: &str) {
    for line in text.lines() {
        if let Some(d) = line.strip_prefix("data:") {
            let t = d.trim();
            if t.is_empty() || t == "[DONE]" {
                continue;
            }
            serde_json::from_str::<Value>(t).unwrap_or_else(|e| {
                panic!("data: line is not self-contained valid JSON: {t:?} ({e})")
            });
        }
    }
}

fn anthropic_sse_with_blocks(stop_reason: &str, content_events: &str) -> String {
    format!(
        "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_up1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-secret-model\",\"content\":[],\"usage\":{{\"input_tokens\":7,\"output_tokens\":1}}}}}}\n\n{content_events}event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{stop_reason}\"}},\"usage\":{{\"output_tokens\":12}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
    )
}

#[tokio::test]
async fn redline_nonstream_retry_is_silent_and_returns_real_upstream_error() {
    let mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            429,
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"quota exceeded"}}"#,
        )
    })
    .await;

    let cfg = Config {
        upstream: mock.base_url.clone(),
        max_retries: 2,
        retry_status_codes: vec![429],
        base_delay_s: 0.01,
        max_delay_s: 0.02,
        total_budget_s: 5.0,
        ping_interval_s: 0.005,
        respect_retry_after: false,
        recent_sample_window: 5,
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg.clone());
    let srv = serve_handler(&rig.app).await;

    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"m","max_tokens":32,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;

    assert_eq!(
        resp.status,
        429,
        "non-stream client must get real HTTP 429, body: {}",
        resp.text()
    );
    assert!(
        resp.header("content-type").contains("application/json"),
        "non-stream error content-type must be application/json, got {}",
        resp.header("content-type")
    );
    let text = resp.text();
    assert!(
        !text.contains("event:") && !text.contains("data:"),
        "non-stream client must never see SSE framing during or after retries: {text}"
    );
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["error"]["type"], json!("rate_limit_error"));
    assert_eq!(v["error"]["message"], json!("quota exceeded"));
    assert_eq!(mock.hit_count(), 3, "1 initial + 2 retries expected");

    // Control: stream:true client keeps SSE ping keepalive and gets typed error after exhaustion.
    let smock = spawn_sync_upstream(|_req| {
        MockResp::json(
            429,
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"quota exceeded"}}"#,
        )
    })
    .await;
    let mut scfg = cfg.clone();
    scfg.upstream = smock.base_url.clone();
    let srig = ProxyRig::new_with_cfg(scfg);
    let ssrv = serve_handler(&srig.app).await;
    let sresp = post_json_to_server(
        &ssrv,
        "/v1/messages",
        r#"{"model":"m","max_tokens":32,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(sresp.status, 200);
    let st = sresp.text();
    assert!(
        st.contains("event: ping"),
        "stream client should get keepalive pings: {st}"
    );
    assert!(
        st.contains("rate_limit_error")
            && st.contains("quota exceeded")
            && !st.contains("overloaded_error"),
        "stream in-band error must preserve real rate_limit_error and message: {st}"
    );
}

#[tokio::test]
async fn redline_convert_all_to_stream_incomplete_returns_json_not_sse() {
    let mock = spawn_sync_upstream(|_req| {
        MockResp::sse(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        )
    })
    .await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        convert_all_to_stream: true,
        max_retries: 1,
        retry_status_codes: vec![429, 503],
        base_delay_s: 0.01,
        max_delay_s: 0.02,
        total_budget_s: 5.0,
        ping_interval_s: 0.005,
        respect_retry_after: false,
        recent_sample_window: 5,
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;
    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"m","max_tokens":64,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;

    assert_eq!(
        resp.status,
        502,
        "streamified incomplete after retries must return HTTP 502, got {} {}",
        resp.status,
        resp.text()
    );
    assert!(resp.header("content-type").contains("application/json"));
    let text = resp.text();
    assert!(
        !text.contains("event: ping") && !text.contains("data:"),
        "streamified non-stream failure must not contain SSE frames: {text}"
    );
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["type"], json!("error"));
    assert!(v["error"]["message"]
        .as_str()
        .is_some_and(|m| !m.is_empty()));
    assert_eq!(mock.hit_count(), 2);
}

#[tokio::test]
async fn redline_nonstream_json_model_written_back_to_client_model() {
    let mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            r#"{"id":"msg_1","type":"message","role":"assistant","model":"upstream-secret-model","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":5,"output_tokens":2}}"#,
        )
    })
    .await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        convert_all_to_stream: false,
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-alias*".to_string(),
            url: mock.base_url.clone(),
            model: "upstream-secret-model".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;
    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"client-alias","max_tokens":64,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;

    assert_eq!(resp.status, 200, "{}", resp.text());
    let v: Value = serde_json::from_str(&resp.text()).unwrap();
    assert_eq!(
        v["model"],
        json!("client-alias"),
        "non-stream JSON model must echo client's model, got: {v}"
    );
    assert_eq!(v["content"][0]["text"], json!("ok"));
    assert_eq!(v["id"], json!("msg_1"));
    let up_bodies = mock.bodies();
    assert_eq!(up_bodies.len(), 1);
    let up_v: Value = serde_json::from_slice(&up_bodies[0]).unwrap();
    assert_eq!(
        up_v["model"],
        json!("upstream-secret-model"),
        "upstream must still receive rewritten target model"
    );
}

#[tokio::test]
async fn redline_translated_nonstream_sse_error_returns_real_non200_openai_error() {
    let mock = spawn_sync_upstream(|_req| {
        MockResp::sse(
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"upstream rate limited\"}}\n\n",
        )
    })
    .await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 5.0,
        routes: vec![RouteRule {
            pattern: "client-model*".to_string(),
            url: mock.base_url.clone(),
            model: "up-secret".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;

    for body in [
        r#"{"model":"client-model","input":"hi","stream":false}"#,
        r#"{"model":"client-model","input":"hi"}"#,
    ] {
        let resp = post_json_to_server(&srv, "/v1/responses", body).await;
        assert_ne!(
            resp.status,
            200,
            "non-stream /v1/responses must never return fake 200 on upstream SSE error: {}",
            resp.text()
        );
        assert!(
            resp.header("content-type").contains("application/json"),
            "expected JSON content-type, got {}",
            resp.header("content-type")
        );
        let v: Value = serde_json::from_str(&resp.text()).unwrap();
        assert!(
            v.get("status").is_none(),
            "error body must not be a response object with status completed: {v}"
        );
        let err = v.get("error").expect("OpenAI error object");
        assert_eq!(err["type"], json!("rate_limit_error"));
        assert_eq!(err["message"], json!("upstream rate limited"));
        assert_eq!(err["code"], json!("rate_limit_exceeded"));
        assert!(err.get("param").is_some() && err["param"].is_null());
        assert_eq!(
            err.as_object().unwrap().len(),
            4,
            "error object must have exactly code/message/param/type: {err}"
        );
    }

    // Upstream HTTP 429 JSON non-200 passes its status through to non-streaming Responses clients too.
    let mock429 = spawn_sync_upstream(|_req| {
        MockResp::json(
            429,
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"too many requests"}}"#,
        )
    })
    .await;
    let mut cfg2 = Config {
        upstream: mock429.base_url.clone(),
        max_retries: 0,
        total_budget_s: 5.0,
        routes: vec![RouteRule {
            pattern: "client-model*".to_string(),
            url: mock429.base_url.clone(),
            ..Default::default()
        }],
        ..Default::default()
    };
    cfg2.retry_status_codes = vec![];
    let rig2 = ProxyRig::new_with_cfg(cfg2);
    let srv2 = serve_responses_router(&rig2.app).await;
    let r429 = post_json_to_server(
        &srv2,
        "/v1/responses",
        r#"{"model":"client-model","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(
        r429.status,
        429,
        "upstream HTTP 429 should reach non-stream client as 429, got {} {}",
        r429.status,
        r429.text()
    );
    let v429: Value = serde_json::from_str(&r429.text()).unwrap();
    assert_eq!(v429["error"]["type"], json!("rate_limit_error"));
    assert_eq!(v429["error"]["message"], json!("too many requests"));

    // Chat Completions non-stream client receiving upstream SSE error gets non-200 OpenAI JSON error.
    let mock_chat = spawn_sync_upstream(|_req| {
        MockResp::sse(
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n",
        )
    })
    .await;
    let rig_c = ProxyRig::new_with_cfg(Config {
        upstream: mock_chat.base_url.clone(),
        max_retries: 0,
        total_budget_s: 5.0,
        routes: vec![RouteRule {
            pattern: "grok*".to_string(),
            url: mock_chat.base_url.clone(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv_c = serve_responses_router(&rig_c.app).await;
    let rc = post_json_to_server(
        &srv_c,
        "/v1/chat/completions",
        r#"{"model":"grok-test","messages":[{"role":"user","content":"hi"}],"stream":false}"#,
    )
    .await;
    assert_ne!(rc.status, 200);
    assert!(rc.header("content-type").contains("application/json"));
    let vc: Value = serde_json::from_str(&rc.text()).unwrap();
    assert_eq!(vc["error"]["type"], json!("overloaded_error"));
    assert_eq!(vc["error"]["message"], json!("Overloaded"));
    assert!(
        vc.get("object").is_none(),
        "must not emit chat.completion on upstream error: {vc}"
    );
}

#[tokio::test]
async fn redline_responses_raw_reasoning_conditional_echo_and_model_writeback() {
    let sse_with_reason = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"status\":\"in_progress\",\"model\":\"upstream-resp-secret\",\"reasoning\":{\"effort\":\"xhigh\"}}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"status\":\"completed\",\"model\":\"upstream-resp-secret\",\"output\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":2,\"total_tokens\":7},\"reasoning\":{\"effort\":\"xhigh\"}}}\n\n",
    );
    let mock = spawn_sync_upstream(move |_req| MockResp::sse(sse_with_reason)).await;
    let cfg = Config {
        upstream: "http://unused.invalid".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-resp*".to_string(),
            url_response_api: mock.base_url.clone(),
            model: "upstream-resp-secret".to_string(),
            effort: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;

    let r = post_json_to_server(
        &srv,
        "/v1/responses",
        r#"{"model":"client-resp","input":"hi","stream":true,"reasoning":{"effort":"low","summary":"concise"}}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_every_data_line_is_single_line_json(&r.text());
    let evs = parse_sse_events(&r.text());
    let mut checked = 0;
    for (ev_name, v) in &evs {
        if let Some(resp) = v.get("response") {
            assert_eq!(
                resp["model"],
                json!("client-resp"),
                "responses-raw SSE model must be client's model: {resp}"
            );
            if let Some(rn) = resp.get("reasoning") {
                assert_eq!(
                    rn["effort"],
                    json!("low"),
                    "reasoning.effort must echo client's low, not pinned xhigh ({ev_name}): {rn}"
                );
                checked += 1;
            }
        }
    }
    assert!(
        checked >= 1,
        "upstream emitted reasoning in response objects, so restored echo must be present: {}",
        r.text()
    );
    let up_bodies = mock.bodies();
    let up_req: Value = serde_json::from_slice(&up_bodies[0]).unwrap();
    assert_eq!(
        up_req["reasoning"]["effort"],
        json!("xhigh"),
        "upstream must still receive pinned xhigh effort"
    );

    // Non-stream JSON passthrough on responses-raw: model and reasoning both client-original.
    let json_mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            r#"{"id":"resp_9","object":"response","status":"completed","model":"upstream-resp-secret","reasoning":{"effort":"xhigh"},"output":[],"usage":{"input_tokens":5,"output_tokens":2,"total_tokens":7}}"#,
        )
    })
    .await;
    let rig_j = ProxyRig::new_with_cfg(Config {
        upstream: "http://unused.invalid".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-resp*".to_string(),
            url_response_api: json_mock.base_url.clone(),
            model: "upstream-resp-secret".to_string(),
            effort: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv_j = serve_responses_router(&rig_j.app).await;
    let rj = post_json_to_server(
        &srv_j,
        "/v1/responses",
        r#"{"model":"client-resp","input":"hi","stream":false,"reasoning":{"effort":"low","summary":"concise"}}"#,
    )
    .await;
    assert_eq!(rj.status, 200, "{}", rj.text());
    let vj: Value = serde_json::from_str(&rj.text()).unwrap();
    assert_eq!(
        vj["model"],
        json!("client-resp"),
        "responses-raw non-stream JSON model must be client's model: {vj}"
    );
    assert_eq!(
        vj["reasoning"]["effort"],
        json!("low"),
        "responses-raw non-stream JSON reasoning must echo client original: {vj}"
    );
    assert_eq!(vj["reasoning"]["summary"], json!("concise"));

    // Pin creates upstream reasoning when client sent none: downstream must NOT see fabricated reasoning.
    let rj_none = post_json_to_server(
        &srv_j,
        "/v1/responses",
        r#"{"model":"client-resp","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(rj_none.status, 200, "{}", rj_none.text());
    let vj_none: Value = serde_json::from_str(&rj_none.text()).unwrap();
    assert_eq!(vj_none["model"], json!("client-resp"));
    assert!(vj_none.get("reasoning").is_none(), "client sent no reasoning so downstream reasoning must be removed when our pin fabricated it: {vj_none}");

    // No pin: upstream request reasoning untouched -> response.reasoning passes through upstream-verbatim.
    let mock_np = spawn_sync_upstream(|_req| {
        MockResp::sse(
            "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"status\":\"completed\",\"model\":\"up-m\",\"reasoning\":{\"effort\":\"custom-upstream-value\"}}}\n\n",
        )
    })
    .await;
    let rig_np = ProxyRig::new_with_cfg(Config {
        upstream: "http://unused.invalid".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-resp*".to_string(),
            url_response_api: mock_np.base_url.clone(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv_np = serve_responses_router(&rig_np.app).await;
    let rnp = post_json_to_server(
        &srv_np,
        "/v1/responses",
        r#"{"model":"client-resp","input":"hi","stream":true,"reasoning":{"effort":"low"}}"#,
    )
    .await;
    assert_eq!(rnp.status, 200);
    let evs_np = parse_sse_events(&rnp.text());
    let comp = evs_np
        .iter()
        .find(|(e, _)| e == "response.completed")
        .expect("response.completed present");
    assert_eq!(comp.1["response"]["reasoning"]["effort"], json!("custom-upstream-value"),
        "when proxy did not change upstream reasoning, response.reasoning passes upstream-verbatim: {}", comp.1);
}

#[tokio::test]
async fn redline_translated_incomplete_uses_response_incomplete_event() {
    let content_events = concat!(
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    );
    let sse = anthropic_sse_with_blocks("max_tokens", content_events);
    let mock = spawn_sync_upstream(move |_req| MockResp::sse(&sse)).await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-*".to_string(),
            url: mock.base_url.clone(),
            model: "up-secret-model".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;

    let r = post_json_to_server(
        &srv,
        "/v1/responses",
        r#"{"model":"client-gpt","input":"hi","stream":true}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let text = r.text();
    assert!(
        text.contains("event: response.incomplete"),
        "expected event: response.incomplete header: {text}"
    );
    assert!(
        !text.contains("event: response.completed\n"),
        "must not emit response.completed when status is incomplete: {text}"
    );
    let evs = parse_sse_events(&text);
    assert!(!evs.iter().any(|(e, _)| e == "response.completed"));
    let (last_name, last_v) = evs.last().expect("at least one SSE event");
    assert_eq!(last_name, "response.incomplete");
    assert_eq!(last_v["type"], json!("response.incomplete"));
    assert_eq!(last_v["response"]["status"], json!("incomplete"));
    assert_eq!(
        last_v["response"]["incomplete_details"]["reason"],
        json!("max_output_tokens")
    );
    assert_eq!(last_v["response"]["model"], json!("client-gpt"));

    // Non-stream client: status incomplete in JSON body, model echoed back to client.
    let rj = post_json_to_server(
        &srv,
        "/v1/responses",
        r#"{"model":"client-gpt","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(rj.status, 200, "{}", rj.text());
    assert!(rj.header("content-type").contains("application/json"));
    let vj: Value = serde_json::from_str(&rj.text()).unwrap();
    assert_eq!(vj["status"], json!("incomplete"));
    assert_eq!(
        vj["incomplete_details"]["reason"],
        json!("max_output_tokens")
    );
    assert_eq!(vj["model"], json!("client-gpt"));

    // Buffered non-SSE upstream JSON for a streaming client also terminates with response.incomplete.
    let json_mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            r#"{"id":"msg_buf","type":"message","role":"assistant","model":"up-secret-model","content":[{"type":"text","text":"part"}],"stop_reason":"max_tokens","usage":{"input_tokens":3,"output_tokens":10}}"#,
        )
    })
    .await;
    let rig_b = ProxyRig::new_with_cfg(Config {
        upstream: json_mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-*".to_string(),
            url: json_mock.base_url.clone(),
            model: "up-secret-model".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv_b = serve_responses_router(&rig_b.app).await;
    let rb = post_json_to_server(
        &srv_b,
        "/v1/responses",
        r#"{"model":"client-gpt","input":"hi","stream":true}"#,
    )
    .await;
    assert_eq!(rb.status, 200, "{}", rb.text());
    let evs_b = parse_sse_events(&rb.text());
    let (last_b_name, last_b_v) = evs_b.last().expect("buffered events emitted");
    assert_eq!(
        last_b_name, "response.incomplete",
        "finish_buffered must emit response.incomplete for incomplete status"
    );
    assert_eq!(last_b_v["type"], json!("response.incomplete"));
    assert_eq!(last_b_v["response"]["status"], json!("incomplete"));
    assert_eq!(last_b_v["response"]["model"], json!("client-gpt"));
}

#[tokio::test]
async fn redline_off2low_strips_whole_blocks_and_keeps_content_nonempty() {
    let only_thinking = concat!(
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"secret thought\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    );
    let sse = anthropic_sse_with_blocks("end_turn", only_thinking);
    let mock = spawn_sync_upstream(move |_req| MockResp::sse(&sse)).await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-*".to_string(),
            url: mock.base_url.clone(),
            model: "up-low-model".to_string(),
            convert_off2low: "all".to_string(),
            thinking: "budget".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg.clone());
    let srv = serve_handler(&rig.app).await;

    // Stream client
    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"client-alias","max_tokens":4096,"thinking":{"type":"disabled"},"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let text = r.text();
    assert_no_orphan_event_lines(&text);
    assert!(
        !text.contains("secret thought") && !text.contains("thinking_delta"),
        "thinking leaked: {text}"
    );
    assert!(
        text.contains("\"type\":\"text\"") && text.contains("\"text\":\" \""),
        "all-thinking stream must emit a minimal non-empty text block: {text}"
    );
    let evs = parse_sse_events(&text);
    let mut cb_indices: Vec<i64> = Vec::new();
    for (_, v) in &evs {
        if v.get("type")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .starts_with("content_block_")
        {
            cb_indices.push(v["index"].as_i64().unwrap());
        }
    }
    assert_eq!(
        cb_indices,
        vec![0, 0, 0],
        "all content_block_* events must use contiguous index 0: {cb_indices:?}"
    );

    // Non-stream client: non-SSE JSON with only thinking -> content non-empty, model client-original.
    let json_mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            r#"{"id":"msg_j","type":"message","role":"assistant","model":"up-low-model","content":[{"type":"thinking","thinking":"only think","signature":"s"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":7}}"#,
        )
    })
    .await;
    let mut cfg2 = cfg.clone();
    cfg2.upstream = json_mock.base_url.clone();
    cfg2.routes[0].url = json_mock.base_url.clone();
    let rig2 = ProxyRig::new_with_cfg(cfg2);
    let srv2 = serve_handler(&rig2.app).await;
    let rj = post_json_to_server(
        &srv2,
        "/v1/messages",
        r#"{"model":"client-alias","max_tokens":4096,"thinking":{"type":"disabled"},"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(rj.status, 200, "{}", rj.text());
    assert!(rj.header("content-type").contains("application/json"));
    let vj: Value = serde_json::from_str(&rj.text()).unwrap();
    let content = vj["content"].as_array().expect("content array");
    assert_eq!(
        content.len(),
        1,
        "non-stream all-thinking JSON must keep one non-empty text item: {vj}"
    );
    assert_eq!(content[0]["type"], json!("text"));
    assert_eq!(
        vj["model"],
        json!("client-alias"),
        "non-stream model must echo client model: {vj}"
    );
    assert_eq!(vj["stop_reason"], json!("end_turn"));
}

#[tokio::test]
async fn redline_fast_headers_only_on_hit_and_no_brand_in_guard_ids() {
    let fast_up = spawn_sync_upstream(|_req| MockResp::sse("data: [DONE]\n\n")).await;
    let normal_up = spawn_sync_upstream(|_req| {
        MockResp::sse("event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_n\",\"model\":\"normal\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n")
    })
    .await;
    let cfg = Config {
        upstream: normal_up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        fast_route: Some(FastRoute {
            url: fast_up.base_url.clone(),
            model: "fast-target".to_string(),
            ..Default::default()
        }),
        routes: vec![RouteRule {
            pattern: "normal*".to_string(),
            url: normal_up.base_url.clone(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"normal-model","stream":true,"max_tokens":16,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("anthropic-fast-output-tokens-remaining"), "");
    assert_eq!(r.header("anthropic-fast-input-tokens-remaining"), "");
    assert_eq!(fast_up.hit_count(), 0);
    assert_eq!(normal_up.hit_count(), 1);

    // Guard-synthesized message IDs carry no proxy brand literal.
    let raw_json = p429_proxy::synthesize_search_guard_json(
        77,
        "client-m",
        p429_proxy::search_guard::SearchGuardUsage {
            input: 1,
            cache_read: 0,
            cache_creation: 0,
            output: 2,
        },
    );
    let v: Value = serde_json::from_slice(&raw_json).unwrap();
    let id = v["id"].as_str().unwrap_or("");
    assert!(
        id.starts_with("msg_") && !id.contains("p429") && !id.contains("proxy429"),
        "guard id must be clean msg_ id: {id}"
    );
}

#[tokio::test]
async fn redline_streamify_all_thinking_strip_keeps_content_nonempty() {
    let only_thinking = concat!(
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"hidden-only\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    );
    let sse = anthropic_sse_with_blocks("end_turn", only_thinking);
    let mock = spawn_sync_upstream(move |_req| MockResp::sse(&sse)).await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        convert_all_to_stream: true,
        max_retries: 1,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "streamify-*".to_string(),
            url: mock.base_url.clone(),
            model: "up-think-secret".to_string(),
            convert_off2low: "all".to_string(),
            thinking: "budget".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"streamify-client","max_tokens":4096,"thinking":{"type":"disabled"},"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.header("content-type").contains("application/json"));
    let v = r.json();
    let content = v["content"].as_array().expect("content array");
    assert!(
        !content.is_empty(),
        "streamify+strip must never emit content: []: {v}"
    );
    assert!(content
        .iter()
        .all(|b| b.get("type").and_then(|t| t.as_str()) != Some("thinking")));
    assert_eq!(v["stop_reason"], json!("end_turn"));
    assert_eq!(v["model"], json!("streamify-client"));
}

#[tokio::test]
async fn redline_prose_with_rate_limit_keywords_is_not_swallowed() {
    let prose = "When a server returns HTTP 429 too many requests, it sets rate_limit headers; overloaded providers also emit response.failed or type: error.";
    let json_body = format!(
        "{{\"id\":\"msg_prose\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[{{\"type\":\"text\",\"text\":{}}}],\"stop_reason\":\"end_turn\",\"usage\":{{\"input_tokens\":5,\"output_tokens\":30}}}}",
        serde_json::to_string(prose).unwrap()
    );
    let sse_body = format!(
        "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_prose\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"usage\":{{\"input_tokens\":5,\"output_tokens\":1}}}}}}\n\nevent: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\nevent: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":{}}}}}\n\nevent: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\nevent: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":30}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        serde_json::to_string(prose).unwrap()
    );
    let jb = json_body.clone();
    let sb = sse_body.clone();
    let mock = spawn_sync_upstream(move |req| {
        if req
            .json()
            .and_then(|v| v.get("stream").and_then(|s| s.as_bool()))
            .unwrap_or(false)
        {
            MockResp::sse(&sb)
        } else {
            MockResp::json(200, &jb)
        }
    })
    .await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        max_retries: 2,
        base_delay_s: 0.01,
        max_delay_s: 0.01,
        total_budget_s: 10.0,
        ping_interval_s: 0.01,
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;

    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"m","max_tokens":100,"messages":[{"role":"user","content":"explain rate limits"}]}"#,
    )
    .await;
    assert_eq!(
        r.status,
        200,
        "prose mentioning rate_limit must not become HTTP 503: {}",
        r.text()
    );
    assert!(r.header("content-type").contains("application/json"));
    assert!(r.text().contains("HTTP 429 too many requests"));
    assert!(!r.text().contains("\"type\":\"error\""));

    let rs = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"m","stream":true,"max_tokens":100,"messages":[{"role":"user","content":"explain rate limits"}]}"#,
    )
    .await;
    assert_eq!(rs.status, 200);
    assert!(
        !rs.text().contains("event: error"),
        "stream prose must not emit event: error: {}",
        rs.text()
    );
    assert!(rs.text().contains("message_stop"));
    assert_eq!(
        mock.hit_count(),
        2,
        "no retry should run on valid 200 answers containing rate_limit prose"
    );
}

#[tokio::test]
async fn redline_network_exhaustion_error_leaks_no_url_or_retry_details() {
    let closed_port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let cfg = Config {
        upstream: format!("http://127.0.0.1:{closed_port}"),
        max_retries: 1,
        base_delay_s: 0.01,
        max_delay_s: 0.01,
        total_budget_s: 5.0,
        ping_interval_s: 0.02,
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;

    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"m","max_tokens":64,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r.status, 503, "{}", r.text());
    assert!(r.header("content-type").contains("application/json"));
    let v = r.json();
    assert_eq!(v["type"], json!("error"));
    assert_eq!(v["error"]["type"], json!("overloaded_error"));
    let msg = v["error"]["message"].as_str().unwrap_or("").to_lowercase();
    assert!(
        !msg.contains("127.0.0.1")
            && !msg.contains("http://")
            && !msg.contains("upstream")
            && !msg.contains("retr"),
        "proxy internals leaked in message: {msg}"
    );

    let rs = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"m","stream":true,"max_tokens":64,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(rs.status, 200);
    let text = rs.text();
    assert!(text.contains("event: error"), "{text}");
    let evs = parse_sse_events(&text);
    let last_err = evs
        .iter()
        .rev()
        .find(|(e, _)| e == "error")
        .expect("error event");
    let emsg = last_err.1["error"]["message"]
        .as_str()
        .unwrap_or("")
        .to_lowercase();
    assert_eq!(last_err.1["error"]["type"], json!("overloaded_error"));
    assert!(
        !emsg.contains("127.0.0.1") && !emsg.contains("upstream") && !emsg.contains("retr"),
        "stream error leaked internals: {emsg}"
    );
}

#[tokio::test]
async fn redline_keepalive_then_json_200_wrapped_in_valid_sse() {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    let json_200 = r#"{"id":"msg_json_after_ka","type":"message","role":"assistant","model":"upstream-model-name","content":[{"type":"text","text":"wrapped cleanly after retry"}],"stop_reason":"end_turn","usage":{"input_tokens":9,"output_tokens":6}}"#;
    let mock = spawn_sync_upstream(move |_req| {
        let n = calls_c.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            MockResp::json(
                429,
                r#"{"type":"error","error":{"type":"rate_limit_error","message":"try again"}}"#,
            )
        } else {
            MockResp::json(200, json_200)
        }
    })
    .await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        max_retries: 2,
        base_delay_s: 0.01,
        max_delay_s: 0.01,
        total_budget_s: 5.0,
        ping_interval_s: 0.02,
        retry_status_codes: vec![429],
        routes: vec![RouteRule {
            pattern: "*".to_string(),
            url: mock.base_url.clone(),
            model: "upstream-model-name".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"client-model","stream":true,"max_tokens":64,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r.status, 200);
    assert!(r.header("content-type").contains("text/event-stream"));
    let text = r.text();
    assert_no_orphan_event_lines(&text);
    assert_every_data_line_is_single_line_json(&text);
    let evs = parse_sse_events(&text);
    let types: Vec<&str> = evs
        .iter()
        .map(|(_, v)| v.get("type").and_then(|t| t.as_str()).unwrap_or(""))
        .collect();
    assert!(
        types.contains(&"message_start"),
        "must have message_start: {text}"
    );
    assert!(
        types.contains(&"content_block_delta") && types.contains(&"message_stop"),
        "must wrap JSON as native SSE blocks: {text}"
    );
    assert!(text.contains("wrapped cleanly after retry"));
    assert!(
        !text.contains("upstream-model-name"),
        "model name leaked in wrapped SSE: {text}"
    );
    assert!(
        !text.contains("\"type\":\"error\""),
        "retry 429 error must not be emitted before success: {text}"
    );
}

const LATE_ERR_SSE_NO_THINKING: &str = concat!(
    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_e\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":0}}}\n\n",
    "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"parameter budget_tokens rejected\"}}\n\n",
);

#[tokio::test]
async fn redline_n2l_late_sse_error_after_message_start_fallback_once() {
    let ok_sse = anthropic_sse_with_blocks(
        "end_turn",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"recovered without proxy trace\"}}\n\nevent: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    let ok_sse_first = ok_sse.clone();
    let mock = spawn_custom_upstream(move |req: MockReq| {
        let n = calls_c.fetch_add(1, Ordering::SeqCst) + 1;
        let ok_sse = ok_sse_first.clone();
        let up_stream = serde_json::from_slice::<Value>(&req.body)
            .ok()
            .and_then(|v| v.get("stream").and_then(|s| s.as_bool()))
            .unwrap_or(false);
        async move {
            if n == 1 {
                MockResp::sse(LATE_ERR_SSE_NO_THINKING)
            } else if up_stream {
                MockResp::sse(&ok_sse)
            } else {
                MockResp::json(
                    200,
                    r#"{"id":"msg_ok2","type":"message","role":"assistant","model":"up","content":[{"type":"text","text":"recovered without proxy trace"}],"stop_reason":"end_turn","usage":{"input_tokens":7,"output_tokens":4}}"#,
                )
            }
        }
    })
    .await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-*".to_string(),
            url: mock.base_url.clone(),
            convert_off2low: "all".to_string(),
            thinking: "budget".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg.clone());
    let srv = serve_handler(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"client-alias","max_tokens":4096,"thinking":{"type":"disabled"},"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(
        r.header("content-type").contains("application/json"),
        "non-stream client must get JSON after internal fallback, got {}",
        r.header("content-type")
    );
    let v = r.json();
    assert_eq!(v["type"], json!("message"), "{v}");
    assert_eq!(v["stop_reason"], json!("end_turn"), "{v}");
    assert!(r.text().contains("recovered without proxy trace"));
    assert!(!r.text().contains("budget_tokens rejected"));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "n2l fallback must run at most once on non-stream"
    );

    let calls_s = Arc::new(AtomicUsize::new(0));
    let calls_s_c = calls_s.clone();
    let mock_s = spawn_custom_upstream(move |_req: MockReq| {
        let n = calls_s_c.fetch_add(1, Ordering::SeqCst) + 1;
        let ok_sse = ok_sse.clone();
        async move {
            if n == 1 {
                MockResp::sse(LATE_ERR_SSE_NO_THINKING)
            } else {
                MockResp::sse(&ok_sse)
            }
        }
    })
    .await;
    let mut cfg_s = cfg.clone();
    cfg_s.upstream = mock_s.base_url.clone();
    cfg_s.routes[0].url = mock_s.base_url.clone();
    let rig_s = ProxyRig::new_with_cfg(cfg_s);
    let srv_s = serve_handler(&rig_s.app).await;
    let r_s = post_json_to_server(
        &srv_s,
        "/v1/messages",
        r#"{"model":"client-alias","max_tokens":4096,"thinking":{"type":"disabled"},"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r_s.status, 200, "{}", r_s.text());
    assert!(r_s.header("content-type").contains("text/event-stream"));
    let st = r_s.text();
    assert!(
        st.contains("recovered without proxy trace") && st.contains("message_stop"),
        "{st}"
    );
    assert!(
        !st.contains("event: error") && !st.contains("budget_tokens rejected"),
        "upstream error leaked to stream client after fallback: {st}"
    );
    assert_eq!(
        calls_s.load(Ordering::SeqCst),
        2,
        "stream n2l fallback must run at most once"
    );
}

#[tokio::test]
async fn redline_nonstream_sse_inband_rate_limit_exhaustion_maps_real_status_and_type() {
    // Case A: after one n2l fallback, upstream returns rate_limit_error inside HTTP 200 SSE.
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    let mock = spawn_custom_upstream(move |_req: MockReq| {
        let n = calls_c.fetch_add(1, Ordering::SeqCst) + 1;
        async move {
            if n == 1 {
                MockResp::sse(LATE_ERR_SSE_NO_THINKING)
            } else {
                MockResp::sse(
                    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_e2\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":0}}}\n\nevent: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"Slow down please\"}}\n\n",
                )
            }
        }
    })
    .await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-*".to_string(),
            url: mock.base_url.clone(),
            convert_off2low: "all".to_string(),
            thinking: "budget".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"client-alias","max_tokens":4096,"thinking":{"type":"disabled"},"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        r.status,
        429,
        "in-body rate_limit_error must map to HTTP 429, got {}: {}",
        r.status,
        r.text()
    );
    assert!(r.header("content-type").contains("application/json"));
    assert!(!r
        .text()
        .lines()
        .any(|l| l.starts_with("event:") || l.starts_with("data:")));
    assert_eq!(r.json()["error"]["type"], json!("rate_limit_error"));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "fallback must never loop a second time"
    );

    // Case B: OpenAI-shaped `type:"tokens", code:"rate_limit_exceeded"` inside 200 SSE must not leak `"tokens"` type.
    let mock2 = spawn_sync_upstream(|_req| {
        MockResp::sse(
            "event: error\ndata: {\"error\":{\"type\":\"tokens\",\"code\":\"rate_limit_exceeded\",\"message\":\"Rate limit reached\",\"param\":null}}\n\n",
        )
    })
    .await;
    let cfg2 = Config {
        upstream: mock2.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    };
    let rig2 = ProxyRig::new_with_cfg(cfg2);
    let srv2 = serve_handler(&rig2.app).await;
    let r2 = post_json_to_server(
        &srv2,
        "/v1/messages",
        r#"{"model":"m","max_tokens":64,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        r2.status,
        429,
        "code rate_limit_exceeded with type tokens must map to 429: {}",
        r2.text()
    );
    assert!(r2.header("content-type").contains("application/json"));
    assert_eq!(r2.json()["error"]["type"], json!("rate_limit_error"));
    assert_eq!(r2.json()["error"]["message"], json!("Rate limit reached"));
}

#[tokio::test]
async fn redline_negative_max_retries_still_answers_real_status_json() {
    let mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            500,
            r#"{"type":"error","error":{"type":"api_error","message":"upstream internal failure"}}"#,
        )
    })
    .await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        max_retries: -1,
        retry_status_codes: vec![500],
        total_budget_s: 5.0,
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"m","max_tokens":64,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        r.status,
        500,
        "max_retries<0 must never produce headerless 200: {}",
        r.text()
    );
    assert!(r.header("content-type").contains("application/json"));
    assert!(r.text().contains("upstream internal failure"));
    assert_eq!(
        mock.hit_count(),
        1,
        "negative max_retries behaves as zero retries after one attempt"
    );
}

#[tokio::test]
async fn redline_responses_raw_failed_code_model_and_output_complete() {
    let mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            429,
            r#"{"error":{"type":"tokens","code":"rate_limit_exceeded","message":"Too many tokens","param":null}}"#,
        )
    })
    .await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        max_retries: 1,
        retry_status_codes: vec![429],
        base_delay_s: 0.02,
        max_delay_s: 0.02,
        total_budget_s: 10.0,
        ping_interval_s: 0.01,
        respect_retry_after: false,
        routes: vec![RouteRule {
            pattern: "client-resp*".to_string(),
            url_response_api: mock.base_url.clone(),
            model: "upstream-resp-secret".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/responses",
        r#"{"model":"client-resp","input":"hi","stream":true}"#,
    )
    .await;
    assert_eq!(r.status, 200);
    assert!(r.header("content-type").contains("text/event-stream"));
    let text = r.text();
    assert_every_data_line_is_single_line_json(&text);
    let evs = parse_sse_events(&text);
    let failed: Vec<&Value> = evs
        .iter()
        .filter(|(e, _)| e == "response.failed")
        .map(|(_, v)| v)
        .collect();
    assert_eq!(
        failed.len(),
        1,
        "expected one response.failed event: {text}"
    );
    let resp = &failed[0]["response"];
    assert_eq!(resp["status"], json!("failed"));
    assert_eq!(resp["error"]["code"], json!("rate_limit_exceeded"));
    assert_ne!(resp["error"]["code"], json!("rate_limit_error"));
    assert_eq!(resp["model"], json!("client-resp"));
    assert!(
        resp["output"].is_array(),
        "response.failed must carry output array: {text}"
    );
    assert!(resp["created_at"].as_i64().unwrap_or(0) > 0);
}

#[test]
fn redline_model_writeback_escapes_special_characters() {
    let orig = "m\"q\\z\n中";
    let (out, _, _) = p429_proxy::test_internals::rewrite_nonstream_response_model(
        b"{\"model\":\"up\",\"status\":\"completed\"}",
        orig,
    );
    let v: Value =
        serde_json::from_slice(&out).expect("rewritten model body must remain valid JSON");
    assert_eq!(v["model"], json!(orig));
}

#[tokio::test]
async fn redline_plain_stream_message_start_not_delayed_by_lifecycle_peek() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_url = format!("http://{}", listener.local_addr().unwrap());
    let (gate_tx, gate_rx) = tokio::sync::oneshot::channel::<()>();

    let msg_start = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_ttft1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"plain-stream-m\",\"content\":[],\"usage\":{\"input_tokens\":12,\"output_tokens\":1}}}\n\n";
    let msg_rest = concat!(
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"live delta arrived\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":7}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );

    let mock_task = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut req_buf = Vec::new();
        let mut tmp = [0u8; 4096];
        loop {
            let n = sock.read(&mut tmp).await.unwrap_or(0);
            if n == 0 {
                return;
            }
            req_buf.extend_from_slice(&tmp[..n]);
            if let Some(he) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let hdrs = String::from_utf8_lossy(&req_buf[..he]).to_string();
                let mut cl = 0usize;
                for ln in hdrs.lines() {
                    if let Some(v) = ln.to_ascii_lowercase().strip_prefix("content-length:") {
                        cl = v.trim().parse().unwrap_or(0);
                    }
                }
                if req_buf.len() >= he + 4 + cl {
                    break;
                }
            }
        }
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
        sock.write_all(head.as_bytes()).await.unwrap();
        sock.write_all(msg_start.as_bytes()).await.unwrap();
        sock.flush().await.unwrap();

        tokio::select! {
            _ = gate_rx => {}
            _ = tokio::time::sleep(Duration::from_secs(8)) => {}
        }
        sock.write_all(msg_rest.as_bytes()).await.unwrap();
        let _ = sock.flush().await;
        let _ = sock.shutdown().await;
    });

    let cfg = Config {
        upstream: mock_url.clone(),
        max_retries: 0,
        total_budget_s: 15.0,
        routes: vec![RouteRule {
            pattern: "*".to_string(),
            url: mock_url,
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;

    let client = reqwest::Client::new();
    let send_fut = client
        .post(srv.endpoint("/v1/messages"))
        .header("content-type", "application/json")
        .body(
            json!({
                "model": "plain-stream-m",
                "max_tokens": 64,
                "stream": true,
                "messages": [{"role": "user", "content": "hi"}]
            })
            .to_string(),
        )
        .send();

    let mut resp = tokio::time::timeout(Duration::from_secs(4), send_fut)
        .await
        .expect("proxy response head timed out (upstream message_start was held back)")
        .expect("send request failed");
    assert_eq!(resp.status().as_u16(), 200);
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(ct.contains("text/event-stream"), "content-type: {ct}");

    let mut buf = Vec::new();
    let read_start_fut = async {
        while !buf
            .windows(b"message_start".len())
            .any(|w| w == b"message_start")
        {
            match tokio::time::timeout(Duration::from_millis(1500), resp.chunk()).await {
                Ok(Ok(Some(c))) => buf.extend_from_slice(&c),
                Ok(Ok(None)) => break,
                Ok(Err(e)) => panic!("stream read error before message_start: {e}"),
                Err(_) => panic!("message_start not delivered while mock was still holding first content block; downstream saw a delayed start: {buf:?}"),
            }
        }
    };
    read_start_fut.await;
    let prefix_text = String::from_utf8_lossy(&buf);
    assert!(
        prefix_text.contains("message_start"),
        "expected message_start before first content: {prefix_text}"
    );
    assert!(
        !prefix_text.contains("live delta arrived"),
        "test invariant broken: content arrived before gate opened"
    );

    gate_tx.send(()).unwrap();

    loop {
        match tokio::time::timeout(Duration::from_secs(5), resp.chunk()).await {
            Ok(Ok(Some(c))) => buf.extend_from_slice(&c),
            Ok(Ok(None)) => break,
            Ok(Err(e)) => panic!("stream read error: {e}"),
            Err(_) => panic!("timed out waiting for remaining SSE after opening gate"),
        }
    }
    mock_task.await.unwrap();

    let all = String::from_utf8_lossy(&buf).to_string();
    assert!(all.contains("live delta arrived"), "missing content: {all}");
    assert!(all.contains("message_stop"), "missing message_stop: {all}");
    assert!(
        !all.contains("event: error"),
        "unexpected error event: {all}"
    );
    assert_no_orphan_event_lines(&all);
    let evs = parse_sse_events(&all);
    let types: Vec<&str> = evs.iter().map(|(e, _)| e.as_str()).collect();
    assert_eq!(types.first().copied(), Some("message_start"), "{types:?}");
    assert_eq!(types.last().copied(), Some("message_stop"), "{types:?}");
}

#[tokio::test]
async fn redline_native_nonstream_client_never_receives_upstream_sse_frames() {
    const FULL_SSE: &str = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_ns1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"ns-up-secret\",\"content\":[],\"usage\":{\"input_tokens\":4,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"assembled nonstream text\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );

    let assert_nonstream_json =
        |label: &str, status: u16, ct: &str, text: &str, client_model: &str| {
            assert_eq!(status, 200, "{label}: expected HTTP 200, body={text}");
            assert!(
                ct.contains("application/json") && !ct.contains("text/event-stream"),
                "{label}: non-stream client must get application/json, got {ct:?}"
            );
            assert!(
                !text
                    .lines()
                    .any(|l| l.starts_with("event:") || l.starts_with("data:")),
                "{label}: SSE framing leaked to non-stream client: {text}"
            );
            let v: Value = serde_json::from_str(text)
                .unwrap_or_else(|e| panic!("{label}: invalid JSON {e}: {text}"));
            assert_eq!(v["type"], "message", "{label}: {text}");
            assert_eq!(
                v["model"], client_model,
                "{label}: model not client model: {text}"
            );
            assert_eq!(
                v["content"][0]["text"], "assembled nonstream text",
                "{label}: wrong content: {text}"
            );
            assert_eq!(v["stop_reason"], "end_turn", "{label}: {text}");
            assert!(
                !text.contains("ns-up-secret"),
                "{label}: upstream model leaked: {text}"
            );
        };

    // A. Upstream ignores stream:false and returns SSE directly (convertAlltoStream is default false).
    let up_a = spawn_sync_upstream(|_req| MockResp::sse(FULL_SSE)).await;
    let rig_a = ProxyRig::new_with_cfg(Config {
        upstream: up_a.base_url.clone(),
        max_retries: 0,
        total_budget_s: 5.0,
        routes: vec![RouteRule {
            pattern: "ns-m".to_string(),
            url: up_a.base_url.clone(),
            model: "ns-up-secret".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv_a = serve_handler(&rig_a.app).await;
    for body in [
        r#"{"model":"ns-m","max_tokens":128,"messages":[{"role":"user","content":"hi"}]}"#,
        r#"{"model":"ns-m","max_tokens":128,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    ] {
        let resp = post_json_to_server(&srv_a, "/v1/messages", body).await;
        assert_nonstream_json(
            "direct SSE to non-stream",
            resp.status,
            resp.header("content-type"),
            &resp.text(),
            "ns-m",
        );
    }

    // B. Non-stream client retries silently on 429, then upstream returns 200 SSE.
    let count = Arc::new(AtomicUsize::new(0));
    let count_in = count.clone();
    let up_b = spawn_custom_upstream(move |_req: MockReq| {
        let n = count_in.fetch_add(1, Ordering::SeqCst) + 1;
        async move {
            if n == 1 {
                MockResp::json(
                    429,
                    r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
                )
            } else {
                MockResp::sse(FULL_SSE)
            }
        }
    })
    .await;
    let rig_b = ProxyRig::new_with_cfg(Config {
        upstream: up_b.base_url.clone(),
        max_retries: 3,
        retry_status_codes: vec![429, 500, 502, 503],
        base_delay_s: 0.05,
        max_delay_s: 0.05,
        total_budget_s: 5.0,
        ping_interval_s: 0.01,
        respect_retry_after: false,
        routes: vec![RouteRule {
            pattern: "ns-m".to_string(),
            url: up_b.base_url.clone(),
            model: "ns-up-secret".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv_b = serve_handler(&rig_b.app).await;
    let resp_b = post_json_to_server(
        &srv_b,
        "/v1/messages",
        r#"{"model":"ns-m","max_tokens":128,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        count.load(Ordering::SeqCst),
        2,
        "expected 1 silent retry before SSE recovery"
    );
    assert_nonstream_json(
        "post-retry SSE to non-stream",
        resp_b.status,
        resp_b.header("content-type"),
        &resp_b.text(),
        "ns-m",
    );
    assert!(
        !resp_b.text().contains("slow down"),
        "upstream 429 error text must not appear on recovered non-stream body"
    );
}
