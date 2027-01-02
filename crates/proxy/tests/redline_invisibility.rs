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
        prefer_native_protocol: true,
        upstream: "http://unused.invalid".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-resp*".to_string(),
            response_api_url: mock.base_url.clone(),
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
        json!("max"),
        "upstream must receive pinned max effort verbatim"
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
        prefer_native_protocol: true,
        upstream: "http://unused.invalid".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-resp*".to_string(),
            response_api_url: json_mock.base_url.clone(),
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

    // Client omitted reasoning so pin does not rewrite; upstream response reasoning passes through verbatim.
    let rj_none = post_json_to_server(
        &srv_j,
        "/v1/responses",
        r#"{"model":"client-resp","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(rj_none.status, 200, "{}", rj_none.text());
    let vj_none: Value = serde_json::from_str(&rj_none.text()).unwrap();
    assert_eq!(vj_none["model"], json!("client-resp"));
    assert_eq!(vj_none["reasoning"]["effort"], json!("xhigh"), "when client omitted reasoning and upstream request reasoning was not rewritten, upstream reasoning passes through verbatim: {vj_none}");
    // No pin: upstream request reasoning untouched -> response.reasoning passes through upstream-verbatim.
    let mock_np = spawn_sync_upstream(|_req| {
        MockResp::sse(
            "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"status\":\"completed\",\"model\":\"up-m\",\"reasoning\":{\"effort\":\"custom-upstream-value\"}}}\n\n",
        )
    })
    .await;
    let rig_np = ProxyRig::new_with_cfg(Config {
        prefer_native_protocol: true,
        upstream: "http://unused.invalid".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-resp*".to_string(),
            response_api_url: mock_np.base_url.clone(),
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
        prefer_native_protocol: true,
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
            response_api_url: mock.base_url.clone(),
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

fn joined_anthropic_text(v: &Value) -> String {
    v["content"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

async fn wait_finished_rows(rig: &ProxyRig, min_len: usize) -> Vec<FinishedFlight> {
    for _ in 0..150 {
        let rows = rig.app.recorder.finished.snapshot();
        if rows.len() >= min_len {
            return rows;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    rig.app.recorder.finished.snapshot()
}

#[tokio::test]
async fn redline_non200_error_model_writeback_slug_swap_and_vendor_headers() {
    let upstream_msg = "Rate limit hit for model (up-secret-model): see foo-up-secret-model, up-secret-model-2 and super_up-secret-model unaffected; retry after 20s";
    let upstream_body = format!(
        "{{\"type\":\"error\",\"model\":\"up-secret-model\",\"error\":{{\"type\":\"rate_limit_error\",\"code\":\"rate_limit_exceeded\",\"message\":{}}}}}",
        serde_json::to_string(upstream_msg).unwrap()
    );
    let mock = spawn_sync_upstream(move |_req| {
        MockResp::json(429, &upstream_body)
            .with_header("Server", "upstream-nginx-secret")
            .with_header("Set-Cookie", "session=secret_cookie_value")
            .with_header("Via", "1.1 upstream-cdn-secret")
            .with_header("X-Msh-Trace", "msh-trace-secret")
            .with_header("X-Kimi-Foo", "kimi-secret")
            .with_header("Moonshot-Request-Id", "ms-req-secret")
            .with_header("Anthropic-Organization-Id", "org-secret-123")
            .with_header("Request-Id", "req_keep_me_123")
            .with_header("Anthropic-Ratelimit-Requests-Remaining", "0")
    })
    .await;

    let cfg = Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 5.0,
        routes: vec![RouteRule {
            pattern: "*".to_string(),
            url: mock.base_url.clone(),
            model: "up-secret-model".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;
    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"client-visible-model","max_tokens":64,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;

    assert_eq!(
        resp.status,
        429,
        "HTTP status must stay real 429: {}",
        resp.text()
    );
    let ct = resp.header("content-type");
    assert!(
        ct.contains("application/json") && !ct.contains("text/event-stream"),
        "non-stream 429 must be application/json, got {ct}"
    );
    let text = resp.text();
    assert!(
        !text.contains("event:") && !text.contains("data:"),
        "non-200 JSON must not carry SSE framing: {text}"
    );
    let v: Value = serde_json::from_str(&text).expect("429 JSON body");
    assert_eq!(v["type"], json!("error"));
    assert_eq!(v["error"]["type"], json!("rate_limit_error"));
    assert_eq!(
        v["error"]["code"],
        json!("rate_limit_exceeded"),
        "upstream error.code must stay verbatim"
    );
    assert_eq!(
        v["model"],
        json!("client-visible-model"),
        "non-200 top-level model must write back client's model: {v}"
    );
    assert_eq!(
        v["error"]["message"],
        json!(
            "Rate limit hit for model (client-visible-model): see foo-up-secret-model, up-secret-model-2 and super_up-secret-model unaffected; retry after 20s"
        ),
        "only whole-token model slug replaced; error reason, punctuation and longer slugs verbatim"
    );

    // Vendor-identifying and cookie headers never reach downstream; standard protocol headers survive.
    assert_eq!(resp.header("set-cookie"), "", "set-cookie must be filtered");
    assert_eq!(
        resp.header("via"),
        "",
        "upstream via header must be filtered"
    );
    assert_eq!(resp.header("x-msh-trace"), "", "x-msh-* must be filtered");
    assert_eq!(resp.header("x-kimi-foo"), "", "x-kimi-* must be filtered");
    assert_eq!(
        resp.header("moonshot-request-id"),
        "",
        "moonshot-* must be filtered"
    );
    assert_eq!(
        resp.header("anthropic-organization-id"),
        "",
        "anthropic-organization-id must be filtered"
    );
    assert!(
        !resp.header("server").contains("upstream-nginx-secret"),
        "upstream Server header must not leak: {:?}",
        resp.header("server")
    );
    assert_eq!(resp.header("request-id"), "req_keep_me_123");
    assert_eq!(resp.header("anthropic-ratelimit-requests-remaining"), "0");
}

#[tokio::test]
async fn redline_native_instream_error_three_exit_paths_swap_model_slug_only() {
    let error_sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_up_err1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-secret-model\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"too many requests for up-secret-model (code 429)\"}}\n\n"
    );

    // 1) Non-stream client on HTTP 200 SSE in-band error -> send_native_json_error (HTTP 429 JSON).
    {
        let sse = error_sse.to_string();
        let mock = spawn_sync_upstream(move |_req| MockResp::sse(&sse)).await;
        let rig = ProxyRig::new_with_cfg(Config {
            upstream: mock.base_url.clone(),
            max_retries: 0,
            total_budget_s: 5.0,
            routes: vec![RouteRule {
                pattern: "*".to_string(),
                url: mock.base_url.clone(),
                model: "up-secret-model".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_handler(&rig.app).await;
        let resp = post_json_to_server(
            &srv,
            "/v1/messages",
            r#"{"model":"client-visible-model","max_tokens":64,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(
            resp.status,
            429,
            "rate_limit_error maps to real 429 status, not fake 200 or 503: {}",
            resp.text()
        );
        assert!(
            resp.header("content-type").contains("application/json"),
            "send_native_json_error must be application/json: {}",
            resp.header("content-type")
        );
        let v: Value = serde_json::from_str(&resp.text()).expect("error JSON");
        assert_eq!(v["type"], json!("error"));
        assert_eq!(v["error"]["type"], json!("rate_limit_error"));
        assert_eq!(
            v["error"]["message"],
            json!("too many requests for client-visible-model (code 429)")
        );
    }

    // 2) Plain stream:true client SSE pass-through via ForwardProcessor (in-band error data: frame sanitized).
    {
        let sse = error_sse.to_string();
        let mock = spawn_sync_upstream(move |_req| MockResp::sse(&sse)).await;
        let rig = ProxyRig::new_with_cfg(Config {
            upstream: mock.base_url.clone(),
            max_retries: 0,
            total_budget_s: 5.0,
            routes: vec![RouteRule {
                pattern: "*".to_string(),
                url: mock.base_url.clone(),
                model: "up-secret-model".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_handler(&rig.app).await;
        let resp = post_json_to_server(
            &srv,
            "/v1/messages",
            r#"{"model":"client-visible-model","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(
            resp.status, 200,
            "SSE stream started or in-band passthrough"
        );
        assert!(resp.header("content-type").contains("text/event-stream"));
        let body = resp.text();
        assert!(
            !body.contains("up-secret-model"),
            "upstream model slug must not appear in client SSE: {body}"
        );
        assert_every_data_line_is_single_line_json(&body);
        assert_no_orphan_event_lines(&body);
        let evs = parse_sse_events(&body);
        let err = evs
            .iter()
            .find(|(e, _)| e == "error")
            .expect("in-stream error event delivered");
        assert_eq!(err.1["error"]["type"], json!("rate_limit_error"));
        assert_eq!(
            err.1["error"]["message"],
            json!("too many requests for client-visible-model (code 429)")
        );
        for (_, v) in &evs {
            if let Some(m) = v.get("model").and_then(|m| m.as_str()) {
                assert_eq!(m, "client-visible-model");
            } else if let Some(m) = v["message"]["model"].as_str() {
                assert_eq!(m, "client-visible-model");
            }
        }
    }

    // 3) Keepalive committed stream:true client on exhausted 429 retries -> write_typed_sse_error.
    {
        let mock = spawn_sync_upstream(|_req| {
            MockResp::json(
                429,
                r#"{"type":"error","error":{"type":"rate_limit_error","message":"quota exhausted on up-secret-model"}}"#,
            )
        })
        .await;
        let rig = ProxyRig::new_with_cfg(Config {
            upstream: mock.base_url.clone(),
            max_retries: 1,
            retry_status_codes: vec![429],
            base_delay_s: 0.08,
            max_delay_s: 0.08,
            ping_interval_s: 0.01,
            respect_retry_after: false,
            total_budget_s: 5.0,
            routes: vec![RouteRule {
                pattern: "*".to_string(),
                url: mock.base_url.clone(),
                model: "up-secret-model".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_handler(&rig.app).await;
        let resp = post_json_to_server(
            &srv,
            "/v1/messages",
            r#"{"model":"client-visible-model","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(resp.status, 200, "keepalive committed HTTP 200 SSE");
        assert!(resp.header("content-type").contains("text/event-stream"));
        let body = resp.text();
        assert!(
            !body.contains("up-secret-model"),
            "keepalive terminal error message must not leak target model slug: {body}"
        );
        let evs = parse_sse_events(&body);
        let err = evs
            .iter()
            .find(|(e, _)| e == "error")
            .expect("in-band typed error after keepalive");
        assert_eq!(
            err.1["error"]["type"],
            json!("rate_limit_error"),
            "must never hardcode overloaded_error for rate_limit_error"
        );
        assert_eq!(
            err.1["error"]["message"],
            json!("quota exhausted on client-visible-model")
        );
    }
}

#[test]
fn redline_guard_stream_early_release_predicate_unit() {
    let msg_start = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n";
    let text_pre = "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Searching...\"}}\n\n";

    let mut g = SearchGuardWriter::new(false);
    g.sse = true;
    g.observe_upstream(msg_start.as_bytes());
    g.observe_upstream(text_pre.as_bytes());
    assert!(
        !g.should_release_stream_now(),
        "text preamble alone cannot release before search result outcome (empty search could follow)"
    );

    // Empty content:[] -> must NOT release (early cut/replace owns it).
    let mut g_empty = SearchGuardWriter::new(false);
    g_empty.sse = true;
    g_empty.observe_upstream(msg_start.as_bytes());
    g_empty.observe_upstream(text_pre.as_bytes());
    g_empty.observe_upstream(
        b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"web_search_tool_result\",\"content\":[]}}\n\n",
    );
    assert!(!g_empty.should_release_stream_now());

    // Non-empty result -> release immediately (guard can never trigger).
    let mut g_ok = SearchGuardWriter::new(false);
    g_ok.sse = true;
    g_ok.observe_upstream(msg_start.as_bytes());
    g_ok.observe_upstream(text_pre.as_bytes());
    g_ok.observe_upstream(
        b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"web_search_tool_result\",\"content\":[{\"type\":\"web_search_result\",\"url\":\"https://example.com\"}]}}\n\n",
    );
    assert!(g_ok.should_release_stream_now());

    // Client tool_use before any search result -> turn ends with client tool call -> safe to release.
    let mut g_tool = SearchGuardWriter::new(false);
    g_tool.sse = true;
    g_tool.observe_upstream(msg_start.as_bytes());
    g_tool.observe_upstream(
        b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"Bash\"}}\n\n",
    );
    assert!(g_tool.should_release_stream_now());
}

#[tokio::test]
async fn redline_guard_native_nonstream_sse_upstream_gets_json_and_early_cut() {
    // Case A: non-stream client, guard armed, convert_all_to_stream=false, upstream healthy SSE -> complete JSON.
    let healthy_sse = search_guard_upstream_sse(
        r#"[{"type":"web_search_result","url":"https://example.com/a","title":"A"}]"#,
        "HEALTHY_REAL_ANSWER_777",
    );
    {
        let up = healthy_sse.clone();
        let mock = spawn_sync_upstream(move |_req| MockResp::sse(&up)).await;
        let rig = ProxyRig::new_with_cfg(Config {
            upstream: mock.base_url.clone(),
            convert_all_to_stream: false,
            max_retries: 0,
            total_budget_s: 10.0,
            routes: vec![RouteRule {
                pattern: "claude-opus*".to_string(),
                url: mock.base_url.clone(),
                model: "k3.2-flash".to_string(),
                no_bullshit_on_empty_standalone_search: Some(true),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_handler(&rig.app).await;
        let non_stream_req = SEARCH_SUBAGENT_REQ.replace("\"stream\":true", "\"stream\":false");
        let resp = post_json_to_server(&srv, "/v1/messages", &non_stream_req).await;
        assert_eq!(
            resp.status,
            200,
            "healthy guard-armed non-stream: {}",
            resp.text()
        );
        assert!(
            resp.header("content-type").contains("application/json")
                && !resp.header("content-type").contains("text/event-stream"),
            "guard-armed native non-stream client must receive application/json, got {}",
            resp.header("content-type")
        );
        let text = resp.text();
        assert!(
            !text.contains("event:") && !text.contains("data:"),
            "no SSE frames allowed on non-stream response: {text}"
        );
        let v: Value = serde_json::from_str(&text).expect("complete non-stream message JSON");
        assert_eq!(v["type"], json!("message"));
        assert_eq!(v["stop_reason"], json!("end_turn"));
        assert_eq!(v["model"], json!("claude-opus-4-8"));
        assert!(joined_anthropic_text(&v).contains("HEALTHY_REAL_ANSWER_777"));
        assert!(!text.contains(SEARCH_GUARD_FIXED_TEXT));
        let rows = wait_finished_rows(&rig, 1).await;
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].search_guard, "healthy search must not be badged");
        assert_eq!(rows[0].status, 200);
        assert_eq!(
            rows[0].content_down, resp.body,
            "downstream recording must equal actual JSON bytes received by client"
        );
    }

    // Case B: non-stream client, guard armed, upstream empty search SSE -> 200 JSON fixed text + real usage.
    {
        let empty_sse = kimi_empty_search_refusal_sse();
        let mock = spawn_sync_upstream(move |_req| MockResp::sse(&empty_sse)).await;
        let rig = ProxyRig::new_with_cfg(Config {
            upstream: mock.base_url.clone(),
            convert_all_to_stream: false,
            max_retries: 0,
            total_budget_s: 10.0,
            routes: vec![RouteRule {
                pattern: "claude-opus*".to_string(),
                url: mock.base_url.clone(),
                model: "k3.2-flash".to_string(),
                no_bullshit_on_empty_standalone_search: Some(true),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_handler(&rig.app).await;
        let non_stream_req = SEARCH_SUBAGENT_REQ.replace("\"stream\":true", "\"stream\":false");
        let resp = post_json_to_server(&srv, "/v1/messages", &non_stream_req).await;
        assert_eq!(
            resp.status,
            200,
            "client HTTP status is 200 on synthesized fixed answer: {}",
            resp.text()
        );
        assert!(
            resp.header("content-type").contains("application/json")
                && !resp.header("content-type").contains("text/event-stream"),
            "empty search to non-stream client must be application/json, got {}",
            resp.header("content-type")
        );
        let text = resp.text();
        assert!(
            !text.contains("event:") && !text.contains("data:"),
            "never SSE on stream:false: {text}"
        );
        assert!(!text.contains(KIMI_REFUSAL_SNIPPET));
        let v: Value = serde_json::from_str(&text).expect("fixed no-results JSON");
        assert_eq!(
            v["content"],
            json!([{"type": "text", "text": SEARCH_GUARD_FIXED_TEXT}])
        );
        assert_eq!(
            v["stop_reason"],
            json!("end_turn"),
            "explicit opt-in guard exemption"
        );
        assert_eq!(
            v["usage"]["output_tokens"],
            json!(0),
            "usage.output_tokens must be REAL pre-cut upstream count (0 from message_start), never fabricated: {v}"
        );
        assert_eq!(v["usage"]["input_tokens"], json!(112));
        let rows = wait_finished_rows(&rig, 1).await;
        let gr = rows
            .iter()
            .find(|r| r.search_guard)
            .expect("archived search_guard row");
        assert_eq!(
            gr.status, 499,
            "early cut archives 499 while client got 200"
        );
        assert_eq!(gr.in_tokens, 112);
        assert_eq!(
            gr.content_down, resp.body,
            "content_down equals exact JSON bytes sent"
        );
    }
}

#[tokio::test]
async fn redline_guard_healthy_stream_releases_live_before_slow_upstream_eof() {
    let answer = "LIVE_REAL_SEARCH_ANSWER_98765";
    let healthy_sse = search_guard_upstream_sse(
        r#"[{"type":"web_search_result","url":"https://example.com/live","title":"Live"}]"#,
        answer,
    );
    let marker = "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2";
    let parts: Vec<&str> = healthy_sse.splitn(2, marker).collect();
    assert_eq!(parts.len(), 2);
    let prelude = parts[0].as_bytes().to_vec();
    let tail = format!("{marker}{}", parts[1]).into_bytes();
    assert!(String::from_utf8_lossy(&prelude).contains("web_search_tool_result"));

    let up = spawn_custom_upstream(move |_req| {
        let prelude = prelude.clone();
        let tail = tail.clone();
        async move {
            MockResp {
                status: 200,
                headers: vec![("Content-Type".to_string(), "text/event-stream".to_string())],
                body: Vec::new(),
                chunks: vec![
                    (prelude, Duration::ZERO),
                    (tail, Duration::from_millis(1600)),
                ],
                close_early: false,
            }
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: up.base_url.clone(),
        convert_all_to_stream: false,
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: up.base_url.clone(),
            model: "k3.2-flash".to_string(),
            no_bullshit_on_empty_standalone_search: Some(true),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv = serve_handler(&rig.app).await;

    let t0 = std::time::Instant::now();
    let mut resp = http_send(
        "POST",
        &srv.endpoint("/v1/messages"),
        &[("Content-Type", "application/json")],
        SEARCH_SUBAGENT_REQ.as_bytes(),
    )
    .await;
    assert_eq!(resp.status().as_u16(), 200);
    assert!(resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("text/event-stream"));

    let first = tokio::time::timeout(Duration::from_millis(900), resp.chunk())
        .await
        .expect("healthy guard stream must emit live before the 1.6s slow tail arrives (no EOF holdback)")
        .expect("stream chunk ok")
        .expect("non-empty first body chunk");
    let first_elapsed = t0.elapsed();
    assert!(
        first_elapsed < Duration::from_millis(1200),
        "first bytes arrived after {first_elapsed:?}, which means guard held stream until slow tail"
    );
    let first_text = String::from_utf8_lossy(&first).into_owned();
    assert!(
        first_text.contains("message_start") || first_text.contains("web_search_tool_result"),
        "first released chunk should contain buffered upstream preamble/search events: {first_text}"
    );

    let mut buf = first.to_vec();
    while let Ok(Ok(Some(chunk))) = tokio::time::timeout(Duration::from_secs(5), resp.chunk()).await
    {
        buf.extend_from_slice(&chunk);
    }
    let body = String::from_utf8(buf).expect("utf8 SSE body");
    assert!(
        body.contains(answer),
        "full answer streamed after release: {body}"
    );
    assert!(!body.contains(SEARCH_GUARD_FIXED_TEXT));
    assert_eq!(
        body.matches("event: message_start").count(),
        1,
        "stream must have exactly one message_start (no duplicate prefix): {body}"
    );
    assert_eq!(body.matches("event: message_stop").count(), 1);

    let rows = wait_finished_rows(&rig, 1).await;
    let r = &rows[0];
    assert!(
        !r.search_guard,
        "healthy released stream must not trigger guard"
    );
    assert_eq!(r.status, 200);
}

#[tokio::test]
async fn redline_non_sse_json_to_native_sse_responses_full_lifecycle() {
    let hit = Arc::new(AtomicUsize::new(0));
    let hit_up = hit.clone();
    let upstream_json = concat!(
        "{\"id\":\"msg_upstream_99\",\"object\":\"response\",\"created_at\":1700000000,\"status\":\"completed\",",
        "\"model\":\"up-secret-resp-model\",\"output\":[",
        "{\"id\":\"msg_up_item_1\",\"type\":\"message\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hello wrapped\",\"annotations\":[]}]},",
        "{\"id\":\"fc_up_1\",\"type\":\"function_call\",\"status\":\"completed\",\"call_id\":\"call_abc123\",\"name\":\"get_time\",\"arguments\":\"{\\\"tz\\\":\\\"UTC\\\"}\"}",
        "],\"usage\":{\"input_tokens\":5,\"output_tokens\":7,\"total_tokens\":12}}"
    )
    .to_string();

    let up = spawn_custom_upstream(move |_req| {
        let n = hit_up.fetch_add(1, Ordering::SeqCst);
        let upstream_json = upstream_json.clone();
        async move {
            if n == 0 {
                MockResp::json(
                    429,
                    r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
                )
            } else {
                MockResp::json(200, &upstream_json)
            }
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        prefer_native_protocol: true,
        upstream: "http://unused.invalid".to_string(),
        max_retries: 1,
        retry_status_codes: vec![429],
        base_delay_s: 0.08,
        max_delay_s: 0.08,
        ping_interval_s: 0.01,
        respect_retry_after: false,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-raw*".to_string(),
            response_api_url: up.base_url.clone(),
            model: "up-secret-resp-model".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv = serve_responses_router(&rig.app).await;
    let resp = post_json_to_server(
        &srv,
        "/v1/responses",
        r#"{"model":"client-raw","input":"hi","stream":true,"max_output_tokens":32}"#,
    )
    .await;

    assert_eq!(
        resp.status,
        200,
        "keepalive started on retry so client HTTP 200: {}",
        resp.text()
    );
    assert!(resp.header("content-type").contains("text/event-stream"));
    assert_eq!(hit.load(Ordering::SeqCst), 2, "one 429 + one retry");
    let body = resp.text();
    assert!(
        !body.contains("up-secret-resp-model"),
        "wrapped Responses model must be client original: {body}"
    );
    assert_every_data_line_is_single_line_json(&body);
    assert_no_orphan_event_lines(&body);

    let evs = parse_sse_events(&body);
    assert_eq!(
        evs.len(),
        13,
        "exact native Responses lifecycle event count: {evs:?}"
    );
    for (name, v) in &evs {
        assert_eq!(
            v["type"],
            json!(name.as_str()),
            "SSE event: name and data.type must match: {v}"
        );
    }
    let seqs: Vec<i64> = evs
        .iter()
        .map(|(_, v)| {
            v["sequence_number"]
                .as_i64()
                .expect("every response.* frame has sequence_number")
        })
        .collect();
    assert_eq!(
        seqs,
        (0..seqs.len() as i64).collect::<Vec<_>>(),
        "sequence_number 0..N contiguous"
    );

    assert_eq!(evs[0].0, "response.created");
    assert_eq!(evs[1].0, "response.in_progress");
    assert_eq!(evs[0].1["response"]["output"], json!([]));
    assert_eq!(evs[0].1["response"]["status"], json!("in_progress"));
    let resp_id = evs[0].1["response"]["id"].as_str().unwrap().to_string();
    assert!(resp_id.starts_with("resp_"));
    assert!(
        resp_id[5..].bytes().all(|b| b.is_ascii_hexdigit()),
        "response id must be clean resp_<hex>, got {resp_id}"
    );
    assert_ne!(evs[0].1["response"]["model"], json!("up-secret-resp-model"));
    assert_eq!(evs[0].1["response"]["model"], json!("client-raw"));

    // Find ordered event positions by type and item identity.
    let names: Vec<&str> = evs.iter().map(|(e, _)| e.as_str()).collect();
    let find_after = |start: usize, name: &str| -> usize {
        (start..names.len())
            .find(|&i| names[i] == name)
            .unwrap_or_else(|| panic!("missing {name} after index {start}: {names:?}"))
    };

    // Message item lifecycle at output_index 0
    let m_added = find_after(2, "response.output_item.added");
    assert_eq!(evs[m_added].1["output_index"], json!(0));
    assert_eq!(evs[m_added].1["item"]["content"], json!([]));
    assert_eq!(evs[m_added].1["item"]["status"], json!("in_progress"));
    let msg_item_id = evs[m_added].1["item"]["id"].as_str().unwrap().to_string();
    let m_cp_added = find_after(m_added + 1, "response.content_part.added");
    let m_delta = find_after(m_cp_added + 1, "response.output_text.delta");
    let m_txt_done = find_after(m_delta + 1, "response.output_text.done");
    let m_cp_done = find_after(m_txt_done + 1, "response.content_part.done");
    let m_item_done = find_after(m_cp_done + 1, "response.output_item.done");
    assert!(
        m_added < m_cp_added
            && m_cp_added < m_delta
            && m_delta < m_txt_done
            && m_txt_done < m_cp_done
            && m_cp_done < m_item_done
    );
    assert_eq!(evs[m_cp_added].1["item_id"], json!(msg_item_id));
    assert_eq!(evs[m_cp_added].1["part"]["text"], json!(""));
    assert_eq!(evs[m_delta].1["delta"], json!("Hello wrapped"));
    assert_eq!(evs[m_txt_done].1["text"], json!("Hello wrapped"));
    assert_eq!(evs[m_item_done].1["item"]["id"], json!(msg_item_id));
    assert_eq!(evs[m_item_done].1["item"]["status"], json!("completed"));

    // Function call item lifecycle at output_index 1
    let f_added = find_after(m_item_done + 1, "response.output_item.added");
    assert_eq!(evs[f_added].1["output_index"], json!(1));
    assert_eq!(evs[f_added].1["item"]["arguments"], json!(""));
    let f_delta = find_after(f_added + 1, "response.function_call_arguments.delta");
    let f_done = find_after(f_delta + 1, "response.function_call_arguments.done");
    let f_item_done = find_after(f_done + 1, "response.output_item.done");
    assert_eq!(evs[f_delta].1["delta"], json!("{\"tz\":\"UTC\"}"));
    assert_eq!(evs[f_done].1["arguments"], json!("{\"tz\":\"UTC\"}"));
    assert_eq!(evs[f_item_done].1["item"]["call_id"], json!("call_abc123"));

    // Terminal completed matches real status and mirrors created ID, with real usage and max_output_tokens echo.
    let last = evs.last().unwrap();
    assert_eq!(last.0, "response.completed");
    assert_eq!(last.1["response"]["status"], json!("completed"));
    assert_eq!(last.1["response"]["id"], json!(resp_id));
    assert_eq!(last.1["response"]["model"], json!("client-raw"));
    assert_eq!(last.1["response"]["usage"]["output_tokens"], json!(7));
    assert_eq!(last.1["response"]["max_output_tokens"], json!(32));
    let final_out = last.1["response"]["output"].as_array().unwrap();
    assert_eq!(final_out.len(), 2);
    assert_eq!(final_out[0]["id"], json!(msg_item_id));
}

#[tokio::test]
async fn redline_native_responses_raw_incomplete_max_echo_skips_small_override() {
    let now = chrono::Utc::now().timestamp();
    let sse = format!(
        concat!(
            "event: response.created\ndata: {{\"type\":\"response.created\",\"response\":{{\"id\":\"resp_cleanup123\",\"object\":\"response\",\"created_at\":{now},\"status\":\"in_progress\",\"model\":\"up-secret-resp-model\",\"output\":[],\"max_output_tokens\":131072}}}}\n\n",
            "event: response.in_progress\ndata: {{\"type\":\"response.in_progress\",\"response\":{{\"id\":\"resp_cleanup123\",\"object\":\"response\",\"created_at\":{now},\"status\":\"in_progress\",\"model\":\"up-secret-resp-model\",\"output\":[],\"max_output_tokens\":131072}}}}\n\n",
            "event: response.incomplete\ndata: {{\"type\":\"response.incomplete\",\"response\":{{\"id\":\"resp_cleanup123\",\"object\":\"response\",\"created_at\":{now},\"status\":\"incomplete\",\"incomplete_details\":{{\"reason\":\"max_output_tokens\"}},\"model\":\"up-secret-resp-model\",\"output\":[],\"max_output_tokens\":131072,\"usage\":{{\"input_tokens\":5,\"output_tokens\":131072,\"total_tokens\":131077}}}}}}\n\n"
        ),
        now = now
    );

    let mock = spawn_sync_upstream(move |_req| MockResp::sse(&sse)).await;
    let rig = ProxyRig::new_with_cfg(Config {
        prefer_native_protocol: true,
        upstream: "http://unused.invalid".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-raw*".to_string(),
            response_api_url: mock.base_url.clone(),
            model: "up-secret-resp-model".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv = serve_responses_router(&rig.app).await;
    let resp = post_json_to_server(
        &srv,
        "/v1/responses",
        r#"{"model":"client-raw","input":"hi","stream":true,"max_output_tokens":16}"#,
    )
    .await;

    assert_eq!(resp.status, 200, "{}", resp.text());
    assert!(resp.header("content-type").contains("text/event-stream"));
    let body = resp.text();
    assert!(
        !body.contains("up-secret-resp-model"),
        "model echoed back to client model: {body}"
    );
    assert_every_data_line_is_single_line_json(&body);
    let evs = parse_sse_events(&body);
    let mut by_type = std::collections::HashMap::new();
    for (ev, v) in &evs {
        by_type.insert(ev.as_str(), v);
    }
    let created = by_type.get("response.created").expect("response.created");
    assert_eq!(
        created["response"]["max_output_tokens"],
        json!(16),
        "non-terminal response.created echoes client max_output_tokens"
    );
    let term = by_type
        .get("response.incomplete")
        .expect("terminal must be response.incomplete (never fake completed)");
    assert_eq!(term["response"]["status"], json!("incomplete"));
    assert_eq!(
        term["response"]["incomplete_details"]["reason"],
        json!("max_output_tokens")
    );
    assert_eq!(
        term["response"]["max_output_tokens"],
        json!(131072),
        "incomplete(max_output_tokens) frame must keep upstream's max_output_tokens, not small 16 override"
    );
    assert_eq!(term["response"]["usage"]["output_tokens"], json!(131072));
    assert!(!by_type.contains_key("response.completed"));
}
#[tokio::test]
async fn redline_collector_late_inband_error_never_faked_200_and_preserves_rate_limit() {
    // 1a: Clean substantive text prefix exits the lifecycle peek; late `event: error` is followed by
    // message_delta + message_stop. Must NEVER be laundered into 200 `type:"message"`.
    {
        let prefix = concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_late1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-secret-model\",\"content\":[],\"usage\":{\"input_tokens\":11,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial text before upstream error\"}}\n\n",
        )
        .to_string();
        let tail = concat!(
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"code\":\"rate_limit_exceeded\",\"message\":\"Quota exhausted for up-secret-model: see foo-up-secret-model and up-secret-model-2; retry after 9s\"}}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":99}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        )
        .to_string();
        let mock = spawn_custom_upstream(move |_req| {
            let p = prefix.clone();
            let t = tail.clone();
            async move {
                MockResp {
                    status: 200,
                    headers: vec![("Content-Type".to_string(), "text/event-stream".to_string())],
                    body: Vec::new(),
                    chunks: vec![
                        (p.into_bytes(), Duration::ZERO),
                        (t.into_bytes(), Duration::from_millis(150)),
                    ],
                    close_early: false,
                }
            }
        })
        .await;
        let rig = ProxyRig::new_with_cfg(Config {
            upstream: mock.base_url.clone(),
            max_retries: 0,
            total_budget_s: 10.0,
            routes: vec![RouteRule {
                pattern: "*".to_string(),
                url: mock.base_url.clone(),
                model: "up-secret-model".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_handler(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/messages",
            r#"{"model":"client-visible-model","max_tokens":64,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(
            r.status,
            429,
            "late in-band rate_limit_error must map to real 429, not fake 200: {}",
            r.text()
        );
        assert!(
            r.header("content-type").contains("application/json")
                && !r.header("content-type").contains("text/event-stream")
        );
        assert!(!r.text().contains("event:") && !r.text().contains("data:"));
        let v: Value = serde_json::from_str(&r.text()).unwrap();
        assert_eq!(
            v,
            json!({
                "type": "error",
                "error": {
                    "type": "rate_limit_error",
                    "message": "Quota exhausted for client-visible-model: see foo-up-secret-model and up-secret-model-2; retry after 9s"
                }
            })
        );
        assert_eq!(
            mock.hit_count(),
            1,
            "max_retries:0 must hit upstream exactly once"
        );
    }

    // 1b: Streamify (`convertAlltoStream`) in-band rate_limit_error with NO message_stop must NOT be
    // treated as silent EOF incompleteness ending in generic 502 api_error "Internal server error".
    {
        let prefix = concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_late2\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-secret-model\",\"content\":[],\"usage\":{\"input_tokens\":11,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\n",
        )
        .to_string();
        let tail = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"quota exhausted for up-secret-model (code 429)\"}}\n\n".to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = hits.clone();
        let mock = spawn_custom_upstream(move |_req| {
            hits_c.fetch_add(1, Ordering::SeqCst);
            let p = prefix.clone();
            let t = tail.clone();
            async move {
                MockResp {
                    status: 200,
                    headers: vec![("Content-Type".to_string(), "text/event-stream".to_string())],
                    body: Vec::new(),
                    chunks: vec![
                        (p.into_bytes(), Duration::ZERO),
                        (t.into_bytes(), Duration::from_millis(120)),
                    ],
                    close_early: true,
                }
            }
        })
        .await;
        let rig = ProxyRig::new_with_cfg(Config {
            upstream: mock.base_url.clone(),
            convert_all_to_stream: true,
            max_retries: 1,
            retry_status_codes: vec![429, 500, 502, 503, 504],
            base_delay_s: 0.05,
            max_delay_s: 0.05,
            ping_interval_s: 0.01,
            respect_retry_after: false,
            total_budget_s: 10.0,
            routes: vec![RouteRule {
                pattern: "*".to_string(),
                url: mock.base_url.clone(),
                model: "up-secret-model".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_handler(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/messages",
            r#"{"model":"client-visible-model","max_tokens":64,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(
            hits.load(Ordering::SeqCst),
            2,
            "rate-limit in-band error retried per max_retries:1 then surfaced"
        );
        assert_eq!(
            r.status,
            429,
            "exhausted in-band rate_limit_error must stay 429, never hardcoded 502: {}",
            r.text()
        );
        assert!(
            r.header("content-type").contains("application/json")
                && !r.header("content-type").contains("text/event-stream")
        );
        assert!(!r.text().contains("event:") && !r.text().contains("data:"));
        let v: Value = serde_json::from_str(&r.text()).unwrap();
        assert_eq!(
            v,
            json!({
                "type": "error",
                "error": {
                    "type": "rate_limit_error",
                    "message": "quota exhausted for client-visible-model (code 429)"
                }
            })
        );
    }

    // 1c: Guard-armed native `stream:false` lane with upstream late `event: error` (no guard empty
    // search hit) -> real non-200 JSON error, never raw SSE, never 200 guard/fake message.
    {
        let prefix = concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_late3\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"up-guard\",\"content\":[],\"usage\":{\"input_tokens\":112,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"checking\"}}\n\n",
        )
        .to_string();
        let tail = concat!(
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"rate limited on up-guard\"}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        )
        .to_string();
        let mock = spawn_custom_upstream(move |_req| {
            let p = prefix.clone();
            let t = tail.clone();
            async move {
                MockResp {
                    status: 200,
                    headers: vec![("Content-Type".to_string(), "text/event-stream".to_string())],
                    body: Vec::new(),
                    chunks: vec![
                        (p.into_bytes(), Duration::ZERO),
                        (t.into_bytes(), Duration::from_millis(150)),
                    ],
                    close_early: false,
                }
            }
        })
        .await;
        let rig = ProxyRig::new_with_cfg(Config {
            upstream: mock.base_url.clone(),
            convert_all_to_stream: false,
            max_retries: 0,
            total_budget_s: 10.0,
            routes: vec![RouteRule {
                pattern: "claude-opus*".to_string(),
                url: mock.base_url.clone(),
                model: "up-guard".to_string(),
                no_bullshit_on_empty_standalone_search: Some(true),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_handler(&rig.app).await;
        let req = SEARCH_SUBAGENT_REQ.replace("\"stream\":true", "\"stream\":false");
        let r = post_json_to_server(&srv, "/v1/messages", &req).await;
        assert_eq!(
            r.status,
            429,
            "guard-armed non-stream in-band error must be real 429: {}",
            r.text()
        );
        assert!(
            r.header("content-type").contains("application/json")
                && !r.header("content-type").contains("text/event-stream")
        );
        let v: Value = serde_json::from_str(&r.text()).unwrap();
        assert_eq!(v["type"], json!("error"));
        assert_eq!(v["error"]["type"], json!("rate_limit_error"));
        assert_eq!(
            v["error"]["message"],
            json!("rate limited on claude-opus-4-8")
        );
        assert!(!r.text().contains(SEARCH_GUARD_FIXED_TEXT));
    }
}

#[tokio::test]
async fn redline_collector_responses_raw_failed_and_error_preserve_real_error() {
    // 2a: response.failed with code rate_limit_exceeded after non-substantive lifecycle + output item.
    {
        let prefix = concat!(
            "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_upf1\",\"object\":\"response\",\"status\":\"in_progress\",\"model\":\"up-secret-resp-model\",\"output\":[]}}\n\n",
            "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"msg_u1\",\"type\":\"message\",\"status\":\"in_progress\",\"role\":\"assistant\",\"content\":[]}}\n\n",
        )
        .to_string();
        let tail = "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"id\":\"resp_upf1\",\"object\":\"response\",\"status\":\"failed\",\"model\":\"up-secret-resp-model\",\"output\":[],\"error\":{\"code\":\"rate_limit_exceeded\",\"type\":\"rate_limit_error\",\"message\":\"Too many requests for up-secret-resp-model\"}}}\n\n".to_string();
        let mock = spawn_custom_upstream(move |_req| {
            let p = prefix.clone();
            let t = tail.clone();
            async move {
                MockResp {
                    status: 200,
                    headers: vec![("Content-Type".to_string(), "text/event-stream".to_string())],
                    body: Vec::new(),
                    chunks: vec![
                        (p.into_bytes(), Duration::ZERO),
                        (t.into_bytes(), Duration::from_millis(150)),
                    ],
                    close_early: false,
                }
            }
        })
        .await;
        let rig = ProxyRig::new_with_cfg(Config {
            prefer_native_protocol: true,
            upstream: "http://unused.invalid".to_string(),
            max_retries: 0,
            total_budget_s: 10.0,
            routes: vec![RouteRule {
                pattern: "client-raw*".to_string(),
                response_api_url: mock.base_url.clone(),
                model: "up-secret-resp-model".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_responses_router(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/responses",
            r#"{"model":"client-raw","input":"hi","stream":false,"max_output_tokens":64}"#,
        )
        .await;
        assert_eq!(
            r.status,
            429,
            "response.failed rate_limit_exceeded must surface real 429, not 200 or generic 502: {}",
            r.text()
        );
        assert!(
            r.header("content-type").contains("application/json")
                && !r.header("content-type").contains("text/event-stream")
        );
        assert!(!r.text().contains("event:") && !r.text().contains("data:"));
        let v: Value = serde_json::from_str(&r.text()).unwrap();
        assert_eq!(v["error"]["code"], json!("rate_limit_exceeded"), "{v}");
        assert_eq!(
            v["error"]["message"],
            json!("Too many requests for client-raw"),
            "{v}"
        );
    }

    // 2b: native Responses SSE `event: error` with top-level code/message.
    {
        let prefix = concat!(
            "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_upe2\",\"object\":\"response\",\"status\":\"in_progress\",\"model\":\"up-secret-resp-model\",\"output\":[]}}\n\n",
            "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"msg_u2\",\"type\":\"message\",\"status\":\"in_progress\",\"role\":\"assistant\",\"content\":[]}}\n\n",
        )
        .to_string();
        let tail = "event: error\ndata: {\"type\":\"error\",\"code\":\"rate_limit_exceeded\",\"message\":\"slow down up-secret-resp-model\"}\n\n".to_string();
        let mock = spawn_custom_upstream(move |_req| {
            let p = prefix.clone();
            let t = tail.clone();
            async move {
                MockResp {
                    status: 200,
                    headers: vec![("Content-Type".to_string(), "text/event-stream".to_string())],
                    body: Vec::new(),
                    chunks: vec![
                        (p.into_bytes(), Duration::ZERO),
                        (t.into_bytes(), Duration::from_millis(150)),
                    ],
                    close_early: false,
                }
            }
        })
        .await;
        let rig = ProxyRig::new_with_cfg(Config {
            prefer_native_protocol: true,
            upstream: "http://unused.invalid".to_string(),
            max_retries: 0,
            total_budget_s: 10.0,
            routes: vec![RouteRule {
                pattern: "client-raw*".to_string(),
                response_api_url: mock.base_url.clone(),
                model: "up-secret-resp-model".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_responses_router(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/responses",
            r#"{"model":"client-raw","input":"hi","stream":false,"max_output_tokens":64}"#,
        )
        .await;
        assert_eq!(
            r.status,
            429,
            "Responses SSE event:error rate_limit_exceeded must map to 429: {}",
            r.text()
        );
        assert!(
            r.header("content-type").contains("application/json")
                && !r.header("content-type").contains("text/event-stream")
        );
        let v: Value = serde_json::from_str(&r.text()).unwrap();
        assert_eq!(v["error"]["code"], json!("rate_limit_exceeded"), "{v}");
        assert_eq!(v["error"]["message"], json!("slow down client-raw"), "{v}");
    }
}

#[tokio::test]
async fn redline_non_sse_json_to_native_sse_status_and_skeleton_consistency() {
    // 3a: upstream keepalive then 200 non-SSE Responses JSON with status:"cancelled" ->
    // must NOT emit response.completed, created/in_progress must not carry final usage.
    for (status_field, expected_event, expected_status) in [
        (Some("cancelled"), "response.failed", "cancelled"),
        (None, "response.completed", "completed"),
    ] {
        let status_part = match status_field {
            Some(st) => format!("\"status\":\"{st}\","),
            None => String::new(),
        };
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = hits.clone();
        let mock = spawn_custom_upstream(move |_req| {
            let n = hits_c.fetch_add(1, Ordering::SeqCst) + 1;
            let status_part = status_part.clone();
            async move {
                if n == 1 {
                    MockResp::json(429, r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#)
                } else {
                    let body = format!(
                        r#"{{"id":"msg_nonterm_{n}",{status_part}"object":"response","created_at":1700000123,"model":"up-secret-resp-model","output":[{{"id":"msg_item_z","type":"message","role":"assistant","status":"completed","content":[{{"type":"output_text","text":"body text","annotations":[]}}]}}],"usage":{{"input_tokens":5,"output_tokens":7,"total_tokens":12}}}}"#
                    );
                    MockResp::json(200, &body)
                }
            }
        })
        .await;
        let rig = ProxyRig::new_with_cfg(Config {
            prefer_native_protocol: true,
            upstream: "http://unused.invalid".to_string(),
            max_retries: 1,
            retry_status_codes: vec![429],
            base_delay_s: 0.08,
            max_delay_s: 0.08,
            ping_interval_s: 0.01,
            respect_retry_after: false,
            total_budget_s: 10.0,
            routes: vec![RouteRule {
                pattern: "client-raw*".to_string(),
                response_api_url: mock.base_url.clone(),
                model: "up-secret-resp-model".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_responses_router(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/responses",
            r#"{"model":"client-raw","input":"hi","stream":true,"max_output_tokens":32}"#,
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.text());
        assert!(r.header("content-type").contains("text/event-stream"));
        let text = r.text();
        assert_every_data_line_is_single_line_json(&text);
        assert_no_orphan_event_lines(&text);
        let evs: Vec<(String, Value)> = parse_sse_events(&text)
            .into_iter()
            .filter(|(n, v)| {
                n.starts_with("response.")
                    || v.get("type")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                        .starts_with("response.")
            })
            .collect();
        assert!(!evs.is_empty());
        for (name, v) in &evs {
            assert_eq!(v["type"], json!(name.as_str()));
        }
        let seqs: Vec<i64> = evs
            .iter()
            .map(|(_, v)| v["sequence_number"].as_i64().unwrap())
            .collect();
        assert_eq!(seqs, (0..seqs.len() as i64).collect::<Vec<_>>());
        let names: Vec<&str> = evs.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names[0], "response.created");
        assert_eq!(names[1], "response.in_progress");
        assert_eq!(
            evs[0].1["response"]["usage"],
            Value::Null,
            "created skeleton must not carry final usage: {}",
            evs[0].1
        );
        assert_eq!(
            evs[1].1["response"]["usage"],
            Value::Null,
            "in_progress skeleton must not carry final usage: {}",
            evs[1].1
        );
        assert_eq!(evs[0].1["response"]["output"], json!([]));
        let last = &evs[evs.len() - 1];
        assert_eq!(
            last.0, expected_event,
            "terminal event must match real status without faking completed: {names:?}"
        );
        assert_eq!(last.1["response"]["status"], json!(expected_status));
        assert_eq!(last.1["response"]["usage"]["output_tokens"], json!(7));
        assert_eq!(last.1["response"]["model"], json!("client-raw"));
        assert_eq!(last.1["response"]["max_output_tokens"], json!(32));
        assert_eq!(last.1["response"]["id"], evs[0].1["response"]["id"]);
    }
}

#[tokio::test]
async fn redline_cc4_keepalive_responses_json_error_bearing_objects_never_fake_completed() {
    // Pretty-printed JSON puts the trailing `error` object past the 8192-byte head peek, so
    // these bodies reach `non_sse_json_to_native_sse` (keepalive -> non-SSE JSON conversion).
    let big = "x".repeat(9000);
    let cases: Vec<(&str, String, &str, &str, bool)> = vec![
        (
            "completed-with-error-empty-output",
            format!(
                "{{\n\"id\":\"resp_err_completed\",\n\"object\":\"response\",\n\"created_at\":1700000123,\n\"status\":\"completed\",\n\"model\":\"up-secret-resp-model\",\n\"output\":[],\n\"metadata\":\"{big}\",\n\"error\":{{\"code\":\"rate_limit_exceeded\",\"message\":\"quota gone for up-secret-resp-model\"}}\n}}"
            ),
            "response.failed",
            "failed",
            true,
        ),
        (
            "cancelled-with-error-and-output",
            format!(
                "{{\n\"id\":\"resp_err_cancelled\",\n\"object\":\"response\",\n\"created_at\":1700000123,\n\"status\":\"cancelled\",\n\"model\":\"up-secret-resp-model\",\n\"output\":[\n{{\"id\":\"msg_part\",\"type\":\"message\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{{\"type\":\"output_text\",\"text\":\"partial answer {big}\",\"annotations\":[]}}]}}\n],\n\"error\":{{\"code\":\"rate_limit_exceeded\",\"message\":\"cancelled for up-secret-resp-model\"}}\n}}"
            ),
            "response.failed",
            "cancelled",
            true,
        ),
        (
            "cancelled-with-error-empty-output",
            format!(
                "{{\n\"id\":\"resp_err_cancelled2\",\n\"object\":\"response\",\n\"created_at\":1700000123,\n\"status\":\"cancelled\",\n\"model\":\"up-secret-resp-model\",\n\"output\":[],\n\"metadata\":\"{big}\",\n\"error\":{{\"message\":\"cancelled for up-secret-resp-model\"}}\n}}"
            ),
            "response.failed",
            "cancelled",
            true,
        ),
        (
            "failed-with-error",
            format!(
                "{{\n\"id\":\"resp_err_failed\",\n\"object\":\"response\",\n\"created_at\":1700000123,\n\"status\":\"failed\",\n\"model\":\"up-secret-resp-model\",\n\"output\":[],\n\"metadata\":\"{big}\",\n\"error\":{{\"code\":\"server_error\",\"message\":\"upstream failed for up-secret-resp-model\"}}\n}}"
            ),
            "response.failed",
            "failed",
            true,
        ),
    ];
    for (label, body_200, want_event, want_status, want_error) in cases {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = hits.clone();
        let body_owned = body_200.clone();
        let mock = spawn_custom_upstream(move |_req| {
            let n = hits_c.fetch_add(1, Ordering::SeqCst) + 1;
            let b = body_owned.clone();
            async move {
                if n == 1 {
                    MockResp::json(429, r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#)
                } else {
                    MockResp::json(200, &b)
                }
            }
        })
        .await;
        let rig = ProxyRig::new_with_cfg(Config {
            prefer_native_protocol: true,
            upstream: "http://unused.invalid".to_string(),
            max_retries: 1,
            retry_status_codes: vec![429],
            base_delay_s: 0.05,
            max_delay_s: 0.05,
            ping_interval_s: 0.01,
            respect_retry_after: false,
            total_budget_s: 10.0,
            routes: vec![RouteRule {
                pattern: "client-raw-err*".to_string(),
                response_api_url: mock.base_url.clone(),
                model: "up-secret-resp-model".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_responses_router(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/responses",
            r#"{"model":"client-raw-err","input":"hi","stream":true,"max_output_tokens":32}"#,
        )
        .await;
        assert_eq!(r.status, 200, "{label}: {}", r.text());
        assert!(r.header("content-type").contains("text/event-stream"));
        let text = r.text();
        assert_no_orphan_event_lines(&text);
        assert_every_data_line_is_single_line_json(&text);
        assert!(
            !text.contains("response.completed"),
            "{label}: error-bearing body must never emit response.completed: {text}"
        );
        assert!(
            !text.contains("up-secret-resp-model"),
            "{label}: upstream slug leaked: {text}"
        );
        let evs: Vec<(String, Value)> = parse_sse_events(&text)
            .into_iter()
            .filter(|(n, v)| {
                n.starts_with("response.")
                    || v.get("type")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                        .starts_with("response.")
            })
            .collect();
        assert!(!evs.is_empty(), "{label}: no events: {text}");
        for (name, v) in &evs {
            assert_eq!(v["type"], json!(name.as_str()), "{label}: {v}");
        }
        let seqs: Vec<i64> = evs
            .iter()
            .map(|(_, v)| v["sequence_number"].as_i64().unwrap())
            .collect();
        assert_eq!(
            seqs,
            (0..seqs.len() as i64).collect::<Vec<_>>(),
            "{label}: contiguous seq: {text}"
        );
        let last = evs.last().unwrap();
        assert_eq!(last.0, want_event, "{label}: terminal event: {text}");
        assert_eq!(
            last.1["response"]["status"],
            json!(want_status),
            "{label}: terminal response.status must stay truthful: {text}"
        );
        if want_error {
            assert!(
                last.1["response"]
                    .get("error")
                    .is_some_and(|e| !e.is_null()),
                "{label}: error object must be preserved: {text}"
            );
        }
        assert_eq!(
            last.1["response"]["model"],
            json!("client-raw-err"),
            "{label}: model echo: {text}"
        );
        if label == "cancelled-with-error-and-output" {
            let out = last.1["response"]["output"].as_array().unwrap();
            assert_eq!(
                out.len(),
                1,
                "{label}: real output must be preserved: {text}"
            );
            let txt = out[0]["content"][0]["text"].as_str().unwrap();
            assert_eq!(txt.len(), "partial answer ".len() + 9000);
            assert!(txt.starts_with("partial answer "));
        }
    }
}

#[tokio::test]
async fn redline_model_slug_swap_preserves_version_dots_and_sentence_punctuation() {
    let upstream_msg = "gpt-5 quota exceeded for gpt-5.1; also v1.gpt-5. Sentence ends with gpt-5. Next: (gpt-5) ['gpt-5']";
    let upstream_body = format!(
        "{{\"type\":\"error\",\"model\":\"gpt-5\",\"error\":{{\"type\":\"rate_limit_error\",\"code\":\"rate_limit_exceeded\",\"message\":{}}}}}",
        serde_json::to_string(upstream_msg).unwrap()
    );
    let mock = spawn_sync_upstream(move |_req| MockResp::json(429, &upstream_body)).await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        total_budget_s: 5.0,
        routes: vec![RouteRule {
            pattern: "*".to_string(),
            url: mock.base_url.clone(),
            model: "gpt-5".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv = serve_handler(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"client-alias","max_tokens":64,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r.status, 429);
    let v: Value = serde_json::from_str(&r.text()).unwrap();
    assert_eq!(v["type"], json!("error"));
    assert_eq!(v["error"]["type"], json!("rate_limit_error"));
    assert_eq!(v["error"]["code"], json!("rate_limit_exceeded"));
    assert_eq!(v["model"], json!("client-alias"));
    assert_eq!(
        v["error"]["message"],
        json!("client-alias quota exceeded for gpt-5.1; also v1.gpt-5. Sentence ends with client-alias. Next: (client-alias) ['client-alias']")
    );
}
#[tokio::test]
async fn redline_responses_raw_nonstream_upstream_sse_collected_to_json_and_invalid_json_no_fake_status(
) {
    // Part 1: `responses-raw` client `stream:false` when upstream ignores it and replies SSE ->
    // collector rebuilds complete non-stream `application/json` Responses object (never SSE).
    {
        let sse = concat!(
            "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_upclean1\",\"object\":\"response\",\"status\":\"in_progress\",\"model\":\"up-secret-resp-model\",\"output\":[]}}\n\n",
            "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"msg_rc1\",\"type\":\"message\",\"status\":\"in_progress\",\"role\":\"assistant\",\"content\":[]}}\n\n",
            "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_upclean1\",\"object\":\"response\",\"status\":\"completed\",\"model\":\"up-secret-resp-model\",\"output\":[{\"id\":\"msg_rc1\",\"type\":\"message\",\"status\":\"completed\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"clean non-stream answers only\",\"annotations\":[]}]}],\"usage\":{\"input_tokens\":13,\"output_tokens\":9,\"total_tokens\":22}}}\n\n",
        );
        let mock = spawn_sync_upstream(move |_req| MockResp::sse(sse)).await;
        let rig = ProxyRig::new_with_cfg(Config {
            prefer_native_protocol: true,
            upstream: "http://unused.invalid".to_string(),
            max_retries: 0,
            total_budget_s: 10.0,
            routes: vec![RouteRule {
                pattern: "client-raw*".to_string(),
                response_api_url: mock.base_url.clone(),
                model: "up-secret-resp-model".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_responses_router(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/responses",
            r#"{"model":"client-raw-nonstream","input":"hi","stream":false,"max_output_tokens":32}"#,
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.text());
        assert!(
            r.header("content-type").contains("application/json")
                && !r.header("content-type").contains("text/event-stream"),
            "responses-raw stream:false must get application/json even when upstream replies SSE, got {}",
            r.header("content-type")
        );
        assert!(!r.text().contains("event:") && !r.text().contains("data:"));
        let v: Value = serde_json::from_str(&r.text()).unwrap();
        assert_eq!(v["object"], json!("response"));
        assert_eq!(v["status"], json!("completed"));
        assert_eq!(v["model"], json!("client-raw-nonstream"));
        assert_eq!(v["usage"]["output_tokens"], json!(9));
        assert_eq!(v["usage"]["input_tokens"], json!(13));
        assert_eq!(v["max_output_tokens"], json!(32));
        assert!(v["id"].as_str().unwrap_or("").starts_with("resp_"));
    }

    // Part 2: keepalive committed HTTP 200 SSE on `responses-raw`, then upstream returns HTTP 200
    // non-SSE error JSON body (or non-JSON garbage). Must emit native `response.failed` with real
    // error code/message (never a fake `response.completed` wrapping garbage as assistant text).
    for (body_200, expected_code, expected_msg_substr) in [
        (
            r#"{"error":{"code":"rate_limit_exceeded","message":"upstream says quota gone for up-secret-resp-model"}}"#,
            "rate_limit_exceeded",
            "upstream says quota gone for client-raw-bad",
        ),
        (
            "<html>not json</html>",
            "server_error",
            "invalid response body",
        ),
    ] {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = hits.clone();
        let body_owned = body_200.to_string();
        let mock = spawn_custom_upstream(move |_req| {
            let n = hits_c.fetch_add(1, Ordering::SeqCst) + 1;
            let b = body_owned.clone();
            async move {
                if n == 1 {
                    MockResp::json(429, r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#)
                } else {
                    MockResp::json(200, &b)
                }
            }
        })
        .await;
        let rig = ProxyRig::new_with_cfg(Config {
            prefer_native_protocol: true,
            upstream: "http://unused.invalid".to_string(),
            max_retries: 1,
            retry_status_codes: vec![429],
            base_delay_s: 0.08,
            max_delay_s: 0.08,
            ping_interval_s: 0.01,
            respect_retry_after: false,
            total_budget_s: 10.0,
            routes: vec![RouteRule {
                pattern: "client-raw-bad*".to_string(),
                response_api_url: mock.base_url.clone(),
                model: "up-secret-resp-model".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_responses_router(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/responses",
            r#"{"model":"client-raw-bad","input":"hi","stream":true,"max_output_tokens":32}"#,
        )
        .await;
        assert_eq!(
            r.status,
            200,
            "keepalive already committed HTTP 200: {}",
            r.text()
        );
        assert!(r.header("content-type").contains("text/event-stream"));
        let text = r.text();
        assert_no_orphan_event_lines(&text);
        assert_every_data_line_is_single_line_json(&text);
        assert!(
            !text.contains("response.completed"),
            "must NEVER fake response.completed on error/invalid body: {text}"
        );
        assert!(
            !text.contains("up-secret-resp-model"),
            "upstream model slug must not leak in failed message: {text}"
        );
        let evs = parse_sse_events(&text);
        let failed: Vec<&Value> = evs
            .iter()
            .filter(|(n, _)| n == "response.failed")
            .map(|(_, v)| v)
            .collect();
        assert_eq!(
            failed.len(),
            1,
            "exactly one response.failed expected: {text}"
        );
        let err = &failed[0]["response"]["error"];
        assert_eq!(err["code"], json!(expected_code));
        assert!(
            err["message"]
                .as_str()
                .unwrap_or("")
                .contains(expected_msg_substr),
            "expected message containing {expected_msg_substr:?}, got {err:?}"
        );
        assert_eq!(failed[0]["response"]["status"], json!("failed"));
    }
}

fn r1_assert_json_error_no_sse(label: &str, r: &support::RespOut) -> Value {
    assert!(
        r.header("content-type").contains("application/json")
            && !r.header("content-type").contains("text/event-stream"),
        "{label}: expected application/json (never SSE), got {:?}: {}",
        r.header("content-type"),
        r.text()
    );
    let text = r.text();
    assert!(
        !text
            .lines()
            .any(|l| l.starts_with("event:") || l.starts_with("data:")),
        "{label}: SSE framing leaked to non-stream client: {text}"
    );
    assert!(
        !text.contains("event: ping") && !text.contains("\"type\":\"ping\""),
        "{label}: retry keepalive ping leaked into non-stream JSON body: {text}"
    );
    serde_json::from_str::<Value>(&text)
        .unwrap_or_else(|e| panic!("{label}: body must be valid JSON ({e}): {text}"))
}

fn r1_collect_responses_text(resp: &Value) -> String {
    let mut s = String::new();
    if let Some(items) = resp.get("output").and_then(|o| o.as_array()) {
        for item in items {
            if let Some(parts) = item.get("content").and_then(|c| c.as_array()) {
                for p in parts {
                    if p.get("type").and_then(|t| t.as_str()) == Some("output_text") {
                        if let Some(t) = p.get("text").and_then(|t| t.as_str()) {
                            s.push_str(t);
                        }
                    }
                }
            }
        }
    }
    s
}

#[tokio::test]
async fn redline_r1_proxy_nonstream_non200_sse_early_returns_never_emit_sse() {
    // Sub-case 1: Case A `should_retry_with` exhausted, HTTP 429 SSE `event: error` to stream:false.
    {
        let mock = spawn_sync_upstream(|_req| {
            MockResp::sse_with_status(
                429,
                "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"slow down\"}}\n\n",
            )
        })
        .await;
        let cfg = Config {
            upstream: mock.base_url.clone(),
            convert_all_to_stream: false,
            max_retries: 0,
            retry_status_codes: vec![429],
            total_budget_s: 5.0,
            ..Default::default()
        };
        let rig = ProxyRig::new_with_cfg(cfg);
        let srv = serve_handler(&rig.app).await;
        for body in [
            r#"{"model":"m","max_tokens":32,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
            r#"{"model":"m","max_tokens":32,"messages":[{"role":"user","content":"hi"}]}"#,
        ] {
            let r = post_json_to_server(&srv, "/v1/messages", body).await;
            assert_eq!(
                r.status,
                429,
                "Case A non-200 SSE must keep 429: {}",
                r.text()
            );
            let v = r1_assert_json_error_no_sse("Case A 429 SSE", &r);
            assert_eq!(v["error"]["type"], json!("rate_limit_error"), "{v}");
            assert_eq!(v["error"]["message"], json!("slow down"), "{v}");
        }
        assert_eq!(
            mock.hit_count(),
            2,
            "max_retries:0 must make one upstream call per request"
        );
    }

    // Sub-case 2: deterministic 4xx HTTP 400 SSE `invalid_request_error` to stream:false.
    {
        let mock = spawn_sync_upstream(|_req| {
            MockResp::sse_with_status(
                400,
                "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"bad param for up-secret-400\"}}\n\n",
            )
        })
        .await;
        let cfg = Config {
            upstream: mock.base_url.clone(),
            convert_all_to_stream: false,
            max_retries: 3,
            retry_status_codes: vec![429],
            total_budget_s: 5.0,
            routes: vec![RouteRule {
                pattern: "*".to_string(),
                url: mock.base_url.clone(),
                model: "up-secret-400".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let rig = ProxyRig::new_with_cfg(cfg);
        let srv = serve_handler(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/messages",
            r#"{"model":"client-400","max_tokens":32,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(
            r.status,
            400,
            "deterministic 400 SSE must keep HTTP 400: {}",
            r.text()
        );
        let v = r1_assert_json_error_no_sse("deterministic 400 SSE", &r);
        assert_eq!(v["error"]["type"], json!("invalid_request_error"), "{v}");
        assert_eq!(
            v["error"]["message"],
            json!("bad param for client-400"),
            "real reason text kept with model slug swapped only: {v}"
        );
        assert_eq!(mock.hit_count(), 1, "deterministic 4xx must not be retried");
    }

    // Sub-case 3: Case B in-body error (non-2xx SSE `status != 200`, not on retry list and not 4xx
    // deterministic) exhaustion `else` branch: HTTP 503 SSE `overloaded_error` to stream:false.
    {
        let mock = spawn_sync_upstream(|_req| {
            MockResp::sse_with_status(
                503,
                "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"upstream capacity full\"}}\n\n",
            )
        })
        .await;
        let cfg = Config {
            upstream: mock.base_url.clone(),
            convert_all_to_stream: false,
            max_retries: 0,
            retry_status_codes: Vec::new(),
            total_budget_s: 5.0,
            ..Default::default()
        };
        let rig = ProxyRig::new_with_cfg(cfg);
        let srv = serve_handler(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/messages",
            r#"{"model":"m","max_tokens":32,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(
            r.status,
            503,
            "Case B 503 SSE must keep real 503: {}",
            r.text()
        );
        let v = r1_assert_json_error_no_sse("Case B 503 SSE", &r);
        assert_eq!(v["error"]["type"], json!("overloaded_error"), "{v}");
        assert_eq!(
            v["error"]["message"],
            json!("upstream capacity full"),
            "{v}"
        );
        assert_eq!(mock.hit_count(), 1);
    }
}

#[tokio::test]
async fn redline_r1_proxy_nonstream_responses_raw_case_a_sse_429_json_error() {
    let mock = spawn_sync_upstream(|_req| {
        MockResp::sse_with_status(
            429,
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"code\":\"rate_limit_exceeded\",\"message\":\"slow down up-secret-raw\"}}\n\n",
        )
    })
    .await;
    let cfg = Config {
        prefer_native_protocol: true,
        upstream: mock.base_url.clone(),
        convert_all_to_stream: false,
        max_retries: 0,
        retry_status_codes: vec![429],
        total_budget_s: 5.0,
        routes: vec![RouteRule {
            pattern: "client-raw*".to_string(),
            response_api_url: mock.base_url.clone(),
            model: "up-secret-raw".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/responses",
        r#"{"model":"client-raw","input":"hi","stream":false}"#,
    )
    .await;
    assert_eq!(
        r.status,
        429,
        "responses-raw Case A 429 SSE must return HTTP 429: {}",
        r.text()
    );
    let v = r1_assert_json_error_no_sse("responses-raw Case A 429 SSE", &r);
    assert_eq!(v["error"]["code"], json!("rate_limit_exceeded"), "{v}");
    assert_eq!(v["error"]["type"], json!("rate_limit_error"), "{v}");
    assert_eq!(v["error"]["message"], json!("slow down client-raw"), "{v}");
    assert_eq!(mock.hit_count(), 1);
}

#[tokio::test]
async fn redline_r1_proxy_keepalive_then_non_sse_500_native_stream_typed_error() {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    let mock = spawn_sync_upstream(move |_req| {
        let n = calls_c.fetch_add(1, Ordering::SeqCst) + 1;
        if n == 1 {
            MockResp::json(
                429,
                r#"{"type":"error","error":{"type":"rate_limit_error","message":"try again"}}"#,
            )
        } else {
            MockResp::text(500, "Internal Server Error")
        }
    })
    .await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        convert_all_to_stream: false,
        max_retries: 1,
        retry_status_codes: vec![429],
        base_delay_s: 0.08,
        max_delay_s: 0.08,
        ping_interval_s: 0.01,
        respect_retry_after: false,
        total_budget_s: 5.0,
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"m","max_tokens":32,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(
        r.status,
        200,
        "keepalive already committed 200 SSE: {}",
        r.text()
    );
    assert!(r.header("content-type").contains("text/event-stream"));
    let text = r.text();
    assert_no_orphan_event_lines(&text);
    assert_every_data_line_is_single_line_json(&text);
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        assert!(
            line.starts_with("event:") || line.starts_with("data:") || line.starts_with(':'),
            "no raw unframed upstream bytes may be injected into committed SSE stream: {line:?} in {text}"
        );
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "attempt 1 retried once into attempt 2"
    );
    let evs = parse_sse_events(&text);
    let last = evs
        .last()
        .expect("stream must end with a typed error event");
    assert_eq!(last.0, "error", "terminal event must be error, got {text}");
    assert_eq!(last.1["type"], json!("error"), "{text}");
    assert_eq!(
        last.1["error"]["type"],
        json!("overloaded_error"),
        "fallback type for unparseable HTTP 500 error body must reflect 5xx: {text}"
    );
    assert_eq!(
        last.1["error"]["message"],
        json!("Overloaded"),
        "must emit native neutral message rather than bare text/plain body: {text}"
    );
}

#[tokio::test]
async fn redline_r1_proxy_keepalive_non_sse_json_cache_usage_native_and_translated() {
    let anth_json = r#"{"id":"msg_up_json","type":"message","role":"assistant","model":"up-anthropic-secret","content":[{"type":"text","text":"recovered ok"}],"stop_reason":"end_turn","stop_sequence":null,"usage":{"input_tokens":11,"cache_read_input_tokens":33,"cache_creation_input_tokens":5,"output_tokens":9}}"#;

    // A3: translated `/v1/responses` stream:true keepalive then HTTP 200 application/json Anthropic
    // message must be translated by `tw` (already Mode::SSE) into native Responses SSE success.
    {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();
        let mock = spawn_sync_upstream(move |_req| {
            let n = calls_c.fetch_add(1, Ordering::SeqCst) + 1;
            if n == 1 {
                MockResp::json(
                    429,
                    r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
                )
            } else {
                MockResp::json(200, anth_json)
            }
        })
        .await;
        let cfg = Config {
            upstream: mock.base_url.clone(),
            max_retries: 1,
            retry_status_codes: vec![429],
            base_delay_s: 0.08,
            max_delay_s: 0.08,
            ping_interval_s: 0.01,
            respect_retry_after: false,
            total_budget_s: 5.0,
            routes: vec![RouteRule {
                pattern: "client-trans*".to_string(),
                url: mock.base_url.clone(),
                model: "up-anthropic-secret".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let rig = ProxyRig::new_with_cfg(cfg);
        let srv = serve_responses_router(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/responses",
            r#"{"model":"client-trans-json","input":"hi","stream":true}"#,
        )
        .await;
        assert_eq!(
            r.status,
            200,
            "translated keepalive must keep 200 SSE: {}",
            r.text()
        );
        assert!(
            r.header("content-type").contains("text/event-stream"),
            "translated stream must be text/event-stream: {}",
            r.header("content-type")
        );
        let text = r.text();
        assert_no_orphan_event_lines(&text);
        assert_every_data_line_is_single_line_json(&text);
        let evs = parse_sse_events(&text);
        assert!(
            !evs.iter().any(|(e, _)| e == "response.failed")
                && !text.contains("upstream stream interrupted"),
            "real upstream 200 JSON must never be turned into fabricated 502/stream failure: {text}"
        );
        let resp_evs: Vec<&Value> = evs
            .iter()
            .filter(|(e, _)| e.starts_with("response."))
            .map(|(_, v)| v)
            .collect();
        let seqs: Vec<i64> = resp_evs
            .iter()
            .map(|v| {
                v["sequence_number"]
                    .as_i64()
                    .expect("sequence_number on response event")
            })
            .collect();
        assert_eq!(
            seqs,
            (0..seqs.len() as i64).collect::<Vec<_>>(),
            "response sequence_number must be contiguous from 0: {seqs:?}"
        );
        let completed: Vec<&Value> = resp_evs
            .iter()
            .copied()
            .filter(|v| v.get("type").and_then(|t| t.as_str()) == Some("response.completed"))
            .collect();
        assert_eq!(
            completed.len(),
            1,
            "exactly one response.completed expected: {text}"
        );
        let resp = &completed[0]["response"];
        assert_eq!(resp["status"], json!("completed"), "{resp}");
        assert_eq!(resp["model"], json!("client-trans-json"), "{resp}");
        assert!(
            r1_collect_responses_text(resp).contains("recovered ok"),
            "assistant text must survive translation: {resp}"
        );
        assert_eq!(resp["usage"]["output_tokens"], json!(9), "{resp}");
        assert_eq!(resp["usage"]["input_tokens"], json!(11 + 33 + 5), "{resp}");
        assert_eq!(
            resp["usage"]["total_tokens"],
            json!(11 + 33 + 5 + 9),
            "total_tokens must sum real input/cache/output tokens: {resp}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    // A9/C3: native `stream:true` keepalive then HTTP 200 Anthropic JSON carries cache usage fields
    // into `message_start.usage` (with initial output_tokens 0) and real final usage in message_delta.
    {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();
        let mock = spawn_sync_upstream(move |_req| {
            let n = calls_c.fetch_add(1, Ordering::SeqCst) + 1;
            if n == 1 {
                MockResp::json(
                    429,
                    r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
                )
            } else {
                MockResp::json(200, anth_json)
            }
        })
        .await;
        let cfg = Config {
            upstream: mock.base_url.clone(),
            convert_all_to_stream: false,
            max_retries: 1,
            retry_status_codes: vec![429],
            base_delay_s: 0.08,
            max_delay_s: 0.08,
            ping_interval_s: 0.01,
            respect_retry_after: false,
            total_budget_s: 5.0,
            routes: vec![RouteRule {
                pattern: "client-native*".to_string(),
                url: mock.base_url.clone(),
                model: "up-anthropic-secret".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let rig = ProxyRig::new_with_cfg(cfg);
        let srv = serve_handler(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/messages",
            r#"{"model":"client-native-json","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.text());
        assert!(r.header("content-type").contains("text/event-stream"));
        let text = r.text();
        assert_no_orphan_event_lines(&text);
        assert_every_data_line_is_single_line_json(&text);
        assert!(
            !text.contains("up-anthropic-secret"),
            "upstream model slug must be written back to client model: {text}"
        );
        let evs = parse_sse_events(&text);
        let start = evs
            .iter()
            .find(|(e, _)| e == "message_start")
            .expect("message_start present");
        assert_eq!(start.1["message"]["model"], json!("client-native-json"));
        assert_eq!(start.1["message"]["usage"]["input_tokens"], json!(11));
        assert_eq!(
            start.1["message"]["usage"]["cache_read_input_tokens"],
            json!(33)
        );
        assert_eq!(
            start.1["message"]["usage"]["cache_creation_input_tokens"],
            json!(5)
        );
        assert_eq!(start.1["message"]["usage"]["output_tokens"], json!(0));
        let delta = evs
            .iter()
            .find(|(e, _)| e == "message_delta")
            .expect("message_delta present");
        assert_eq!(delta.1["delta"]["stop_reason"], json!("end_turn"));
        assert_eq!(delta.1["usage"]["output_tokens"], json!(9));
        assert!(evs.iter().any(|(e, _)| e == "message_stop"));
        assert!(
            evs.iter().all(|(e, _)| e != "error"),
            "no error event on real success: {text}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}

#[tokio::test]
async fn redline_r1_proxy_responses_raw_nonstream_error_code_preservation() {
    // 1) 200 SSE `response.failed` with `code: "context_length_exceeded"` to stream:false ->
    // HTTP 400 application/json with `error.code` verbatim (NOT generic server_error).
    {
        let mock = spawn_sync_upstream(|_req| {
            MockResp::sse(
                "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"id\":\"resp_fail_ctx\",\"object\":\"response\",\"status\":\"failed\",\"model\":\"up-secret\",\"output\":[],\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"max context for up-secret reached\"}}}\n\n",
            )
        })
        .await;
        let cfg = Config {
            prefer_native_protocol: true,
            upstream: mock.base_url.clone(),
            convert_all_to_stream: false,
            max_retries: 0,
            retry_status_codes: vec![429],
            total_budget_s: 5.0,
            routes: vec![RouteRule {
                pattern: "client-raw*".to_string(),
                response_api_url: mock.base_url.clone(),
                model: "up-secret".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let rig = ProxyRig::new_with_cfg(cfg);
        let srv = serve_responses_router(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/responses",
            r#"{"model":"client-raw","input":"hi","stream":false}"#,
        )
        .await;
        assert_eq!(
            r.status,
            400,
            "context_length_exceeded maps to HTTP 400: {}",
            r.text()
        );
        let v = r1_assert_json_error_no_sse("response.failed context_length_exceeded", &r);
        assert_eq!(v["error"]["code"], json!("context_length_exceeded"), "{v}");
        assert_eq!(
            v["error"]["message"],
            json!("max context for client-raw reached"),
            "message keeps reason text with upstream model slug swapped: {v}"
        );
        assert!(
            !r.text().contains("up-secret"),
            "upstream model slug leaked: {}",
            r.text()
        );
    }

    // 2) 200 SSE `data:` with `"error"` object (no top-level `"type":"error"`) and code
    // `insufficient_quota` -> HTTP 429 JSON with `code` verbatim `"insufficient_quota"`.
    {
        let mock = spawn_sync_upstream(|_req| {
            MockResp::sse(
                "data: {\"error\":{\"code\":\"insufficient_quota\",\"type\":\"insufficient_quota\",\"message\":\"quota for up-secret exhausted\"}}\n\n",
            )
        })
        .await;
        let cfg = Config {
            prefer_native_protocol: true,
            upstream: mock.base_url.clone(),
            convert_all_to_stream: false,
            max_retries: 0,
            retry_status_codes: vec![429],
            total_budget_s: 5.0,
            routes: vec![RouteRule {
                pattern: "client-raw*".to_string(),
                response_api_url: mock.base_url.clone(),
                model: "up-secret".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let rig = ProxyRig::new_with_cfg(cfg);
        let srv = serve_responses_router(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/responses",
            r#"{"model":"client-raw","input":"hi","stream":false}"#,
        )
        .await;
        assert_eq!(
            r.status,
            429,
            "insufficient_quota maps to HTTP 429: {}",
            r.text()
        );
        let v = r1_assert_json_error_no_sse("envelope insufficient_quota", &r);
        assert_eq!(v["error"]["code"], json!("insufficient_quota"), "{v}");
        assert!(
            !r.text().contains("up-secret"),
            "upstream model slug leaked: {}",
            r.text()
        );
    }
}

#[tokio::test]
async fn redline_r1_proxy_responses_raw_keepalive_failed_code_sequence_and_slug() {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    let mock = spawn_sync_upstream(move |_req| {
        let n = calls_c.fetch_add(1, Ordering::SeqCst) + 1;
        if n == 1 {
            MockResp::json(
                429,
                r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
            )
        } else {
            MockResp::sse(
                "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"id\":\"resp_up_keep_fail\",\"object\":\"response\",\"status\":\"failed\",\"model\":\"up-secret\",\"output\":[],\"error\":{\"code\":\"invalid_prompt\",\"message\":\"bad input for up-secret\"}}}\n\n",
            )
        }
    })
    .await;
    let cfg = Config {
        prefer_native_protocol: true,
        upstream: mock.base_url.clone(),
        max_retries: 1,
        retry_status_codes: vec![429],
        base_delay_s: 0.08,
        max_delay_s: 0.08,
        ping_interval_s: 0.01,
        respect_retry_after: false,
        total_budget_s: 5.0,
        routes: vec![RouteRule {
            pattern: "client-raw*".to_string(),
            response_api_url: mock.base_url.clone(),
            model: "up-secret".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/responses",
        r#"{"model":"client-raw","input":"hi","stream":true}"#,
    )
    .await;
    assert_eq!(
        r.status,
        200,
        "keepalive committed HTTP 200 SSE: {}",
        r.text()
    );
    assert!(r.header("content-type").contains("text/event-stream"));
    let text = r.text();
    assert_no_orphan_event_lines(&text);
    assert_every_data_line_is_single_line_json(&text);
    assert!(
        !text.contains("up-secret") && !text.contains("overloaded_error"),
        "upstream model slug must be swapped and rate/error family never turned into overload: {text}"
    );
    let evs = parse_sse_events(&text);
    let failed: Vec<&Value> = evs
        .iter()
        .filter(|(e, _)| e == "response.failed")
        .map(|(_, v)| v)
        .collect();
    assert_eq!(
        failed.len(),
        1,
        "exactly one response.failed expected: {text}"
    );
    let ev = failed[0];
    assert_eq!(
        ev["sequence_number"],
        json!(0),
        "standalone failed after pings starts at seq 0: {ev}"
    );
    assert_eq!(ev["type"], json!("response.failed"));
    let resp = &ev["response"];
    assert_eq!(resp["status"], json!("failed"));
    assert_eq!(resp["model"], json!("client-raw"));
    assert_eq!(
        resp["error"]["code"],
        json!("invalid_prompt"),
        "official Literal code preserved: {ev}"
    );
    assert_eq!(resp["error"]["message"], json!("bad input for client-raw"));
    assert!(
        resp["created_at"].as_i64().unwrap_or(0) > 0,
        "real created_at required: {ev}"
    );
    let id = resp["id"].as_str().unwrap_or("");
    assert!(
        id.starts_with("resp_") && !id.contains("p429") && !id.contains("proxy429"),
        "clean branded-free resp id required: {id}"
    );
    let suffix = id.trim_start_matches("resp_");
    assert_eq!(
        suffix.len(),
        24,
        "expected 24 hex suffix in clean resp id: {id}"
    );
    assert!(
        suffix.chars().all(|c| c.is_ascii_hexdigit()),
        "hex suffix required: {id}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn redline_r1_proxy_keepalive_responses_failed_json_normal_path_slug_and_status() {
    // Pretty-print a >8192-byte body with `error` AFTER the 8192-byte head peek so `head_has_error`
    // is false on the peek and keepalive falls through to `non_sse_json_to_native_sse`'s normal
    // `status:"failed"` branch (rather than the in-body error branch).
    let pad = "x".repeat(9200);
    let pretty = format!(
        "{{\n  \"id\": \"resp_up_failed_json\",\n  \"object\": \"response\",\n  \"created_at\": 1700000999,\n  \"status\": \"failed\",\n  \"model\": \"up-secret-resp-model\",\n  \"padding_field\": \"{pad}\",\n  \"output\": [],\n  \"error\": {{\"code\": \"rate_limit_exceeded\", \"message\": \"quota hit for up-secret-resp-model\"}}\n}}\n"
    );
    let err_pos = pretty.find("\"error\"").expect("error key in body json");
    assert!(
        err_pos > 8300,
        "error key must lie beyond the 8192-byte peek (pos={err_pos})"
    );

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    let pretty_c = pretty.clone();
    let mock = spawn_sync_upstream(move |_req| {
        let n = calls_c.fetch_add(1, Ordering::SeqCst) + 1;
        if n == 1 {
            MockResp::json(
                429,
                r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
            )
        } else {
            MockResp::json(200, &pretty_c)
        }
    })
    .await;
    let cfg = Config {
        prefer_native_protocol: true,
        upstream: mock.base_url.clone(),
        max_retries: 1,
        retry_status_codes: vec![429],
        base_delay_s: 0.08,
        max_delay_s: 0.08,
        ping_interval_s: 0.01,
        respect_retry_after: false,
        total_budget_s: 5.0,
        routes: vec![RouteRule {
            pattern: "client-failed*".to_string(),
            response_api_url: mock.base_url.clone(),
            model: "up-secret-resp-model".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/responses",
        r#"{"model":"client-failed-1","input":"hi","stream":true}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.header("content-type").contains("text/event-stream"));
    let text = r.text();
    assert_no_orphan_event_lines(&text);
    assert_every_data_line_is_single_line_json(&text);
    assert!(
        !text.contains("up-secret-resp-model"),
        "upstream model slug leaked in failed JSON SSE: {text}"
    );
    let evs: Vec<(String, Value)> = parse_sse_events(&text)
        .into_iter()
        .filter(|(e, _)| e.starts_with("response."))
        .collect();
    let names: Vec<&str> = evs.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "response.created",
            "response.in_progress",
            "response.failed"
        ],
        "expected lifecycle skeleton plus failed terminal (never completed): {names:?}"
    );
    let seqs: Vec<i64> = evs
        .iter()
        .map(|(_, v)| v["sequence_number"].as_i64().unwrap())
        .collect();
    assert_eq!(seqs, vec![0, 1, 2], "contiguous sequence numbers: {seqs:?}");
    assert_eq!(evs[0].1["response"]["usage"], Value::Null);
    assert_eq!(evs[1].1["response"]["usage"], Value::Null);
    let term = &evs[2].1["response"];
    assert_eq!(term["status"], json!("failed"));
    assert_eq!(term["model"], json!("client-failed-1"));
    assert_eq!(term["error"]["code"], json!("rate_limit_exceeded"));
    assert_eq!(
        term["error"]["message"],
        json!("quota hit for client-failed-1"),
        "error.message upstream model slug swapped while preserving reason and code: {term}"
    );
}

#[tokio::test]
async fn redline_r1_proxy_keepalive_responses_output_filter_matches_done_items() {
    let body_obj = json!({
        "id": "resp_filter_align",
        "object": "response",
        "created_at": 1700000888,
        "status": "completed",
        "model": "up-secret-filter-model",
        "output": [
            {
                "id": "rs_filter_1",
                "type": "reasoning",
                "summary": [
                    {"type": "summary_text", "text": "summary ok"},
                    {"type": "unknown_summary_part", "text": "must not be an extra summary part"}
                ]
            },
            {
                "id": "msg_filter_1",
                "type": "message",
                "role": "assistant",
                "status": "completed",
                "content": [
                    {"type": "output_text", "text": "answer text", "annotations": []},
                    {"type": "refusal", "refusal": "must not occupy content_index"}
                ]
            }
        ],
        "usage": {"input_tokens": 4, "output_tokens": 6, "total_tokens": 10}
    });
    let raw_json = serde_json::to_string(&body_obj).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    let mock = spawn_sync_upstream(move |_req| {
        let n = calls_c.fetch_add(1, Ordering::SeqCst) + 1;
        if n == 1 {
            MockResp::json(
                429,
                r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
            )
        } else {
            MockResp::json(200, &raw_json)
        }
    })
    .await;
    let cfg = Config {
        prefer_native_protocol: true,
        upstream: mock.base_url.clone(),
        max_retries: 1,
        retry_status_codes: vec![429],
        base_delay_s: 0.08,
        max_delay_s: 0.08,
        ping_interval_s: 0.01,
        respect_retry_after: false,
        total_budget_s: 5.0,
        routes: vec![RouteRule {
            pattern: "client-filter*".to_string(),
            response_api_url: mock.base_url.clone(),
            model: "up-secret-filter-model".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_responses_router(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/responses",
        r#"{"model":"client-filter","input":"hi","stream":true}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let text = r.text();
    assert_no_orphan_event_lines(&text);
    assert_every_data_line_is_single_line_json(&text);
    let evs = parse_sse_events(&text);
    let completed = evs
        .iter()
        .find(|(e, _)| e == "response.completed")
        .expect("response.completed present");
    let out = completed.1["response"]["output"].as_array().unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!(out[0]["summary"].as_array().unwrap().len(), 1);
    assert_eq!(out[0]["summary"][0]["type"], json!("summary_text"));
    assert_eq!(out[1]["content"].as_array().unwrap().len(), 1);
    assert_eq!(out[1]["content"][0]["type"], json!("output_text"));
    assert_eq!(completed.1["response"]["model"], json!("client-filter"));
    for (ev_name, v) in &evs {
        if ev_name == "response.output_item.done" {
            let idx = v["output_index"].as_i64().unwrap() as usize;
            let done_item = &v["item"];
            if done_item["type"] == json!("reasoning") {
                assert_eq!(
                    done_item["summary"], out[idx]["summary"],
                    "done reasoning summary must match final response.output item: {done_item}"
                );
            } else if done_item["type"] == json!("message") {
                assert_eq!(
                    done_item["content"], out[idx]["content"],
                    "done message content must match final response.output item: {done_item}"
                );
            }
        }
    }
}

#[tokio::test]
async fn redline_r1_proxy_model_writeback_duplicate_and_escaped_keys() {
    // A) stream:true native `responses-raw` SSE with duplicate `model` keys (first=client, last=up
    // secret on created; first=up secret, last=client on completed).
    {
        let sse = concat!(
            "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_dup1\",\"model\":\"client-raw\",\"model\":\"up-secret-A\",\"object\":\"response\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
            "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_dup1\",\"model\":\"up-secret-A\",\"model\":\"client-raw\",\"object\":\"response\",\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":2,\"total_tokens\":3}}}\n\n",
        );
        let mock = spawn_sync_upstream(move |_req| MockResp::sse(sse)).await;
        let cfg = Config {
            prefer_native_protocol: true,
            upstream: mock.base_url.clone(),
            max_retries: 0,
            total_budget_s: 5.0,
            routes: vec![RouteRule {
                pattern: "client-raw*".to_string(),
                response_api_url: mock.base_url.clone(),
                model: "up-secret-A".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let rig = ProxyRig::new_with_cfg(cfg);
        let srv = serve_responses_router(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/responses",
            r#"{"model":"client-raw","input":"hi","stream":true}"#,
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.text());
        assert!(r.header("content-type").contains("text/event-stream"));
        let text = r.text();
        assert_every_data_line_is_single_line_json(&text);
        assert_no_orphan_event_lines(&text);
        assert!(
            !text.contains("up-secret"),
            "no duplicate model key may retain upstream slug: {text}"
        );
        let mut response_events = 0;
        for line in text.lines().filter_map(|l| l.strip_prefix("data:")) {
            let v: Value = serde_json::from_str(line.trim()).unwrap();
            if v.get("response").is_some() {
                response_events += 1;
                assert_eq!(
                    v["response"]["model"],
                    json!("client-raw"),
                    "last-wins model: {line}"
                );
            }
            let key_cnt = line.matches("\"model\"").count();
            let client_kv_cnt = line.matches("\"model\":\"client-raw\"").count();
            assert_eq!(
                key_cnt, client_kv_cnt,
                "every literal model key occurrence must carry client model: {line}"
            );
        }
        assert_eq!(
            response_events, 2,
            "both response.created and response.completed seen"
        );
    }

    // B) Non-stream JSON with escaped `"mo\u0064el"` plus plain `"model"` upstream slug.
    {
        let raw_body = "{\"id\":\"resp_dup2\",\"object\":\"response\",\"status\":\"completed\",\"model\":\"up-secret-A\",\"mo\\u0064el\":\"client-raw\",\"output\":[{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"dup ok\",\"annotations\":[]}]}],\"usage\":{\"input_tokens\":1,\"output_tokens\":2,\"total_tokens\":3}}";
        let mock = spawn_sync_upstream(move |_req| MockResp::json(200, raw_body)).await;
        let cfg = Config {
            prefer_native_protocol: true,
            upstream: mock.base_url.clone(),
            convert_all_to_stream: false,
            max_retries: 0,
            total_budget_s: 5.0,
            routes: vec![RouteRule {
                pattern: "client-raw*".to_string(),
                response_api_url: mock.base_url.clone(),
                model: "up-secret-A".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let rig = ProxyRig::new_with_cfg(cfg);
        let srv = serve_responses_router(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/responses",
            r#"{"model":"client-raw","input":"hi","stream":false}"#,
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.text());
        assert!(r.header("content-type").contains("application/json"));
        assert!(
            !r.text().contains("up-secret"),
            "escaped duplicate model key must not leak upstream slug: {}",
            r.text()
        );
        let v: Value = serde_json::from_str(&r.text()).unwrap();
        assert_eq!(v["model"], json!("client-raw"), "{v}");
        assert_eq!(v["status"], json!("completed"), "{v}");
    }
}

#[tokio::test]
async fn redline_r1_proxy_main_router_oversized_body_returns_json_not_plain() {
    use tower::ServiceExt;

    let mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            r#"{"id":"msg_should_not_run","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"no"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#,
        )
    })
    .await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: mock.base_url.clone(),
        max_retries: 0,
        ..Default::default()
    });
    let router = main_router(rig.app.clone());
    let big = vec![b'a'; p429_proxy::MAX_BODY + 1024];

    for (path, expected_type) in [
        ("/v1/messages", "request_too_large"),
        ("/v1/responses", "request_too_large"),
        ("/custom/nonmodel/route", "request_too_large"),
    ] {
        let addr: SocketAddr = "127.0.0.1:45678".parse().unwrap();
        let mut req = axum::extract::Request::builder()
            .method("POST")
            .uri(path)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(big.clone()))
            .expect("build oversized request");
        req.extensions_mut()
            .insert(axum::extract::ConnectInfo(addr));

        let resp = router
            .clone()
            .oneshot(req)
            .await
            .expect("router oneshot infallible");
        let status = resp.status().as_u16();
        let ct = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        assert_eq!(
            status, 413,
            "{path}: oversized body must return HTTP 413, ct={ct}"
        );
        assert!(
            ct.contains("application/json") && !ct.contains("text/plain"),
            "{path}: oversized body error must be application/json, got {ct:?}"
        );
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("read error body");
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains("failed to read request body:") && !text.contains("http"),
            "{path}: internal read error Display must not leak downstream: {text}"
        );
        let v: Value = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("{path}: error body must be JSON ({e}): {text}"));
        assert_eq!(v["error"]["type"], json!(expected_type), "{path}: {v}");
        assert_eq!(
            v["error"]["message"],
            json!("request body too large"),
            "{path}: {v}"
        );
        assert!(v.get("error").is_some());
    }
    assert_eq!(
        mock.hit_count(),
        0,
        "oversized client bodies must never be forwarded upstream"
    );
}

#[tokio::test]
async fn redline_r1_proxy_fast_route_without_client_model_keeps_upstream_model() {
    let mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            r#"{"id":"msg_fast_nom","type":"message","role":"assistant","model":"upstream-default-model","content":[{"type":"text","text":"fast ok"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":2}}"#,
        )
    })
    .await;
    let cfg = Config {
        upstream: mock.base_url.clone(),
        convert_all_to_stream: false,
        max_retries: 0,
        total_budget_s: 5.0,
        fast_route: Some(FastRoute {
            url: mock.base_url.clone(),
            model: "fast-up-model".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;

    // Without a client `model` key, request `model` is never rewritten -> `target_model` stays
    // empty and upstream's real response `model` passes through untouched (never "").
    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"speed":"fast","max_tokens":32,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let v = r.json();
    assert_eq!(
        v["model"],
        json!("upstream-default-model"),
        "unrewritten request model must not blank out response model: {v}"
    );
    assert_eq!(v["content"][0]["text"], json!("fast ok"));
    let up0: Value = serde_json::from_slice(&mock.bodies()[0]).unwrap();
    assert!(
        up0.get("model").is_none(),
        "upstream request must still have no model key: {up0}"
    );
    assert!(
        up0.get("speed").is_none(),
        "speed field removed before forwarding: {up0}"
    );

    // Control: with a client model that differs from fast_route.model, model IS rewritten upstream
    // and echoed back to the client model downstream.
    let r2 = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"client-fast-alias","speed":"fast","max_tokens":32,"stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r2.status, 200, "{}", r2.text());
    assert_eq!(
        r2.json()["model"],
        json!("client-fast-alias"),
        "model echo: {}",
        r2.text()
    );
    let up1: Value = serde_json::from_slice(&mock.bodies()[1]).unwrap();
    assert_eq!(
        up1["model"],
        json!("fast-up-model"),
        "upstream gets pinned fast model: {up1}"
    );
    assert_eq!(mock.hit_count(), 2);
}

#[tokio::test]
async fn redline_r1_proxy_anthropic_fast_headers_only_on_200_fast_hit() {
    let normal_up = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            r#"{"id":"msg_n1","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"normal"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#,
        )
        .with_header("anthropic-fast-output-tokens-remaining", "123")
        .with_header("anthropic-fast-input-tokens-remaining", "456")
        .with_header("anthropic-fast-custom", "upstream-added")
    })
    .await;
    let fast_up = spawn_sync_upstream(|_req| {
        MockResp::json(
            200,
            r#"{"id":"msg_f1","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"fast"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#,
        )
        .with_header("anthropic-fast-output-tokens-remaining", "123")
        .with_header("anthropic-fast-custom", "upstream-added")
    })
    .await;
    let cfg = Config {
        upstream: normal_up.base_url.clone(),
        convert_all_to_stream: false,
        max_retries: 0,
        total_budget_s: 5.0,
        fast_route: Some(FastRoute {
            url: fast_up.base_url.clone(),
            model: String::new(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let rig = ProxyRig::new_with_cfg(cfg);
    let srv = serve_handler(&rig.app).await;

    // Non-fast request: upstream-sent anthropic-fast-* headers must be stripped on downstream.
    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"m","max_tokens":16,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(
        r.headers
            .keys()
            .all(|k| !k.as_str().starts_with("anthropic-fast-")),
        "non-fast request must never carry anthropic-fast-* headers, got {:?}",
        r.headers.keys().collect::<Vec<_>>()
    );
    assert_eq!(fast_up.hit_count(), 0);

    // Real fast_route hit with 200: proxy's own 999999 injection still reaches downstream
    // (upstream's 123 value is replaced by proxy's 999999, never upstream value).
    let rf = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"m","speed":"fast","max_tokens":16,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(rf.status, 200, "{}", rf.text());
    assert_eq!(
        rf.header("anthropic-fast-output-tokens-remaining"),
        "999999",
        "proxy fast header injection must survive on 200 fast_route hit"
    );
    assert_eq!(rf.header("anthropic-fast-input-tokens-remaining"), "999999");
    assert_eq!(
        rf.header("anthropic-fast-custom"),
        "",
        "upstream custom fast header must never leak even on fast hit"
    );
    assert_eq!(fast_up.hit_count(), 1);
}

#[tokio::test]
async fn redline_cc1_keepalive_responses_json_id_only_body_fails_not_completed() {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    let mock = spawn_sync_upstream(move |_req| {
        let n = calls_c.fetch_add(1, Ordering::SeqCst) + 1;
        if n == 1 {
            MockResp::json(
                429,
                r#"{"type":"error","error":{"type":"rate_limit_error","message":"try again"}}"#,
            )
        } else {
            MockResp::json(200, r#"{"id":"resp_x","object":"response"}"#)
        }
    })
    .await;
    let rig = ProxyRig::new_with_cfg(Config {
        prefer_native_protocol: true,
        upstream: "http://unused.invalid".to_string(),
        max_retries: 1,
        retry_status_codes: vec![429],
        base_delay_s: 0.15,
        max_delay_s: 0.15,
        ping_interval_s: 0.02,
        respect_retry_after: false,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "client-raw*".to_string(),
            response_api_url: mock.base_url.clone(),
            model: "up-secret-resp-model".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv = serve_responses_router(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/responses",
        r#"{"model":"client-raw","input":"hi","stream":true,"max_output_tokens":32}"#,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.header("content-type").contains("text/event-stream"));
    let text = r.text();
    assert_no_orphan_event_lines(&text);
    assert_every_data_line_is_single_line_json(&text);
    let evs = parse_sse_events(&text);
    let names: Vec<&str> = evs.iter().map(|(n, _)| n.as_str()).collect();
    assert!(
        names.contains(&"response.failed"),
        "id-only responses JSON must fail, never complete: {text}"
    );
    assert!(!names.contains(&"response.completed"), "{text}");
    assert!(!text.contains("\"status\":\"completed\""), "{text}");
}

#[tokio::test]
async fn redline_cc1_keepalive_exhausted_429_sse_with_leading_keepalive_keeps_real_message() {
    let mock = spawn_sync_upstream(|_req| {
        MockResp::sse_with_status(
            429,
            ": keepalive\n\nevent: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"RPM quota of 50 exceeded for org X, retry after 12s\"}}\n\n",
        )
    })
    .await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: mock.base_url.clone(),
        max_retries: 1,
        retry_status_codes: vec![429],
        base_delay_s: 0.2,
        max_delay_s: 0.2,
        ping_interval_s: 0.02,
        respect_retry_after: false,
        total_budget_s: 5.0,
        routes: vec![RouteRule {
            pattern: "*".to_string(),
            url: mock.base_url.clone(),
            model: "up-secret-model".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv = serve_handler(&rig.app).await;
    let resp = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"client-visible-model","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(resp.status, 200, "keepalive committed HTTP 200 SSE");
    assert!(resp.header("content-type").contains("text/event-stream"));
    let body = resp.text();
    assert!(
        !body.contains("up-secret-model"),
        "message slug must be cleaned: {body}"
    );
    let evs = parse_sse_events(&body);
    let err = evs
        .iter()
        .find(|(e, _)| e == "error")
        .expect("in-band typed error after keepalive");
    assert_eq!(err.1["error"]["type"], json!("rate_limit_error"), "{body}");
    assert_eq!(
        err.1["error"]["message"],
        json!("RPM quota of 50 exceeded for org X, retry after 12s"),
        "real upstream error text after leading keepalive block must be preserved: {body}"
    );
}

#[tokio::test]
async fn redline_cc12_native_keepalive_incomplete_message_json_never_fabricates_end_turn_or_zero_usage(
) {
    let invalid_bodies = [
        (
            "missing stop_reason and usage",
            r#"{"type":"message","id":"msg_partial","role":"assistant","content":[]}"#,
        ),
        (
            "missing usage",
            r#"{"type":"message","id":"msg_partial","role":"assistant","content":[{"type":"text","text":"partial"}],"stop_reason":"end_turn"}"#,
        ),
        (
            "missing stop_reason",
            r#"{"type":"message","id":"msg_partial","role":"assistant","content":[{"type":"text","text":"partial"}],"usage":{"input_tokens":5,"output_tokens":2}}"#,
        ),
        (
            "null stop_reason",
            r#"{"type":"message","id":"msg_partial","role":"assistant","content":[],"stop_reason":null,"usage":{"input_tokens":5,"output_tokens":2}}"#,
        ),
    ];
    for (label, body_200) in invalid_bodies {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();
        let body_owned = body_200.to_string();
        let mock = spawn_custom_upstream(move |_req| {
            let n = calls_c.fetch_add(1, Ordering::SeqCst);
            let b = body_owned.clone();
            async move {
                if n == 0 {
                    MockResp::json(
                        429,
                        r#"{"type":"error","error":{"type":"rate_limit_error","message":"try again"}}"#,
                    )
                } else {
                    MockResp::json(200, &b)
                }
            }
        })
        .await;
        let rig = ProxyRig::new_with_cfg(Config {
            upstream: mock.base_url.clone(),
            max_retries: 1,
            base_delay_s: 0.02,
            max_delay_s: 0.02,
            ping_interval_s: 0.01,
            total_budget_s: 5.0,
            retry_status_codes: vec![429],
            routes: vec![RouteRule {
                pattern: "*".to_string(),
                url: mock.base_url.clone(),
                model: "upstream-model-name".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let srv = serve_handler(&rig.app).await;
        let r = post_json_to_server(
            &srv,
            "/v1/messages",
            r#"{"model":"client-model","stream":true,"max_tokens":64,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(r.status, 200, "{label}: {}", r.text());
        assert!(
            r.header("content-type").contains("text/event-stream"),
            "{label}: keepalive committed SSE"
        );
        let text = r.text();
        assert_no_orphan_event_lines(&text);
        assert_every_data_line_is_single_line_json(&text);
        let evs = parse_sse_events(&text);
        let err = evs
            .iter()
            .find(|(e, v)| e == "error" || v.get("type").and_then(|t| t.as_str()) == Some("error"))
            .unwrap_or_else(|| {
                panic!("{label}: incomplete message JSON must emit an error event: {text}")
            });
        let err_type = err.1["error"]["type"].as_str().unwrap_or("");
        assert!(
            !err_type.is_empty(),
            "{label}: error type must be a real typed error: {text}"
        );
        assert!(
            !text.contains("\"stop_reason\":\"end_turn\""),
            "{label}: missing stop_reason must not be fabricated as end_turn: {text}"
        );
        assert!(
            !text.contains("\"message_stop\"") && !text.contains("\"message_delta\""),
            "{label}: incomplete message JSON must not be completed with message_delta/message_stop: {text}"
        );
        assert!(
            !text.contains("\"input_tokens\":0,\"output_tokens\":0"),
            "{label}: missing usage must not be fabricated as zero tokens: {text}"
        );
    }

    // Control: a complete native message JSON still wraps into valid SSE with truthful stop/usage.
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    let mock = spawn_custom_upstream(move |_req| {
        let n = calls_c.fetch_add(1, Ordering::SeqCst);
        async move {
            if n == 0 {
                MockResp::json(
                    429,
                    r#"{"type":"error","error":{"type":"rate_limit_error","message":"try again"}}"#,
                )
            } else {
                MockResp::json(
                    200,
                    r#"{"type":"message","id":"msg_ok","role":"assistant","model":"upstream-model-name","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":9,"output_tokens":6}}"#,
                )
            }
        }
    })
    .await;
    let rig = ProxyRig::new_with_cfg(Config {
        upstream: mock.base_url.clone(),
        max_retries: 1,
        base_delay_s: 0.02,
        max_delay_s: 0.02,
        ping_interval_s: 0.01,
        total_budget_s: 5.0,
        retry_status_codes: vec![429],
        routes: vec![RouteRule {
            pattern: "*".to_string(),
            url: mock.base_url.clone(),
            model: "upstream-model-name".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let srv = serve_handler(&rig.app).await;
    let r = post_json_to_server(
        &srv,
        "/v1/messages",
        r#"{"model":"client-model","stream":true,"max_tokens":64,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(r.status, 200);
    let text = r.text();
    let evs = parse_sse_events(&text);
    let md = evs
        .iter()
        .find(|(e, _)| e == "message_delta")
        .expect("valid message JSON wraps with message_delta");
    assert_eq!(md.1["delta"]["stop_reason"], json!("end_turn"));
    assert_eq!(md.1["usage"]["output_tokens"], json!(6));
    assert!(
        evs.iter().any(|(e, _)| e == "message_stop"),
        "valid message JSON ends with message_stop: {text}"
    );
    assert!(
        !evs.iter().any(|(e, _)| e == "error"),
        "valid message JSON must not emit an error: {text}"
    );
}
