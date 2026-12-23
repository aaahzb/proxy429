use crate::support::*;

macro_rules! compaction_case {
    ($name:ident, $label:expr, $body:expr, $want:expr) => {
        #[test]
        fn $name() {
            let got = test_internals::isCompactionRequest($body.as_bytes());
            assert_eq!(
                got, $want,
                "isCompactionRequest({}) = {}, want {}",
                $label, got, $want
            );
        }
    };
}

compaction_case!(
    test_is_compaction_request_claude_code_compact_prompt,
    "claude code compact prompt",
    r#"{"messages":[{"role":"user","content":"CRITICAL: Respond with TEXT ONLY. Do NOT call any tools."}]}"#,
    true
);
compaction_case!(
    test_is_compaction_request_claude_code_legacy_compact_prompt,
    "claude code legacy compact prompt",
    r#"{"messages":[{"role":"user","content":"Your task is to create a detailed summary of the conversation so far, paying close attention to the user's explicit requests."}]}"#,
    true
);
compaction_case!(
    test_is_compaction_request_codex_checkpoint_compaction,
    "codex checkpoint compaction",
    r#"{"input":[{"role":"user","content":"You are performing a CONTEXT CHECKPOINT COMPACTION. Create a handoff summary for another LLM."}]}"#,
    true
);
compaction_case!(
    test_is_compaction_request_grok_build_compact_prompt,
    "grok build compact prompt",
    r#"{"input":[{"type":"message","role":"user","content":"Your task is to produce a faithful, concise summary of the conversation so far so that a successor assistant can continue the work seamlessly after the earlier turns are discarded. The successor will see the user's original query plus this summary."}]}"#,
    true
);
compaction_case!(
    test_is_compaction_request_grok_compact_prompt_after_consecutive_user_items,
    "grok compact prompt after consecutive user items",
    r#"{"input":[{"type":"message","role":"system","content":"You are Grok released by xAI."},{"type":"message","role":"user","content":"<user_info>\nOS Version: test"},{"type":"message","role":"user","content":"Your task is to produce a faithful, concise summary of the conversation so far"}]}"#,
    true
);
compaction_case!(
    test_is_compaction_request_grok_build_compact_prompt_in_content_blocks,
    "grok build compact prompt in content blocks",
    r#"{"messages":[{"role":"user","content":[{"type":"text","text":"Your task is to produce a faithful, concise summary of the conversation so far so that a successor assistant can continue the work seamlessly."}]}]}"#,
    true
);
compaction_case!(
    test_is_compaction_request_grok_short_prompt_summary_request_prompt,
    "grok short-prompt summary_request prompt",
    r#"{"messages":[{"role":"user","content":"<summary_request>\nPlease summarize the conversation so far. This summary (everything after your thinking) will be provided to another AI assistant to continue working on the task."}]}"#,
    true
);
compaction_case!(
    test_is_compaction_request_grok_build_2_0_summarizer_side_call,
    "grok build 2.0 summarizer side call",
    r#"{"model":"grok-4.6","stream":true,"input":[{"type":"message","role":"system","content":"You are an intelligent assistant, tasked with summarizing the following conversation. You MUST follow the instructions given in the <summarization_request> tags and summarize the conversation."},{"type":"message","role":"user","content":"user: [Previous conversation summary]: <summary>\nfix the proxy\n</summary>\n\nassistant: working on it\n\n<summarization_request>\nYour task is to create a detailed summary of the conversation so far.\n</summarization_request>"}]}"#,
    true
);
compaction_case!(
    test_is_compaction_request_grok_build_2_0_summarizer_side_call_content_blocks,
    "grok build 2.0 summarizer side call, content blocks",
    r#"{"input":[{"type":"message","role":"system","content":[{"type":"text","text":"You are an intelligent assistant, tasked with summarizing the following conversation."}]},{"type":"message","role":"user","content":[{"type":"text","text":"user: hi\n\n<summarization_request>\nsummarize\n</summarization_request>"}]}]}"#,
    true
);
compaction_case!(
    test_is_compaction_request_compact_prompt_in_content_blocks,
    "compact prompt in content blocks",
    r#"{"messages":[{"role":"user","content":[{"type":"text","text":"CRITICAL: Respond with TEXT ONLY. Do NOT call any tools."}]}]}"#,
    true
);
compaction_case!(
    test_is_compaction_request_compact_prompt_with_custom_instructions,
    "compact prompt with custom instructions",
    r#"{"messages":[{"role":"user","content":"CRITICAL: Respond with TEXT ONLY. Do NOT call any tools.\n\nAdditional instructions: focus on the API decisions."}]}"#,
    true
);
compaction_case!(
    test_is_compaction_request_responses_plain_string_input,
    "responses plain-string input",
    r#"{"input":"You are performing a CONTEXT CHECKPOINT COMPACTION. Create a handoff summary."}"#,
    true
);
compaction_case!(
    test_is_compaction_request_normal_message,
    "normal message",
    r#"{"model":"claude-opus-4-8","messages":[{"role":"user","content":"refactor this function"}]}"#,
    false
);
compaction_case!(
    test_is_compaction_request_post_compaction_resume_injection,
    "post-compaction resume injection",
    r#"{"messages":[{"role":"user","content":"This session is being continued from a previous conversation that ran out of context. The summary below covers the earlier portion."}]}"#,
    false
);
compaction_case!(
    test_is_compaction_request_grok_post_compaction_summary_injection,
    "grok post-compaction summary injection",
    r#"{"messages":[{"role":"user","content":"Your conversation was summarized due to context constraints. Here is the summary of the conversation so far:\n\n<summary_content>\nThe work continues.\n</summary_content>"}]}"#,
    false
);
compaction_case!(
    test_is_compaction_request_grok_compact_prompt_quoted_mid_sentence_in_final_turn,
    "grok compact prompt quoted mid-sentence in final turn",
    r#"{"messages":[{"role":"user","content":"why does the client start its compact turn with 'Your task is to produce a faithful, concise summary of the conversation so far'?"}]}"#,
    false
);
compaction_case!(
    test_is_compaction_request_summary_request_tag_in_a_quoted_turn,
    "summary_request tag in a quoted turn",
    r#"{"messages":[{"role":"user","content":"the compact request opens <summary_request> then the instruction"},{"role":"assistant","content":"noted"},{"role":"user","content":"what should we do next?"}]}"#,
    false
);
compaction_case!(
    test_is_compaction_request_grok_build_2_0_prompts_quoted_in_history,
    "grok build 2.0 prompts quoted in history",
    r#"{"input":[{"type":"message","role":"system","content":"You are an intelligent assistant, tasked with summarizing the following conversation."},{"type":"message","role":"user","content":"user: what is <summarization_request> in the log?\n\nassistant: the summarizer's block\n\n<summarization_request>\nsummarize\n</summarization_request>"},{"type":"message","role":"assistant","content":"noted"},{"type":"message","role":"user","content":"正常追问"}]}"#,
    false
);
compaction_case!(
    test_is_compaction_request_closing_tag_without_the_system_prompt,
    "closing tag without the system prompt",
    r#"{"messages":[{"role":"user","content":"paste the tail of the prompt: <summarization_request>\nsummarize\n</summarization_request>"}]}"#,
    false
);
compaction_case!(
    test_is_compaction_request_grok_main_turn_quoting_the_summarizer_closing_tag_pasted,
    "grok main turn quoting the summarizer, closing tag pasted",
    r#"{"input":[{"type":"message","role":"system","content":"You are an AI coding assistant, powered by Grok 4.6."},{"type":"message","role":"user","content":"<user_info>\nOS Version: win32"},{"type":"message","role":"assistant","content":"the side call opens You are an intelligent assistant, tasked with summarizing the following conversation."},{"type":"message","role":"user","content":"<user_query>\n把它贴完: <summarization_request>\nsummarize\n</summarization_request>"}]}"#,
    false
);
compaction_case!(
    test_is_compaction_request_empty_body,
    "empty body",
    "",
    false
);
compaction_case!(
    test_is_compaction_request_prompts_quoted_in_conversation_history,
    "prompts quoted in conversation history",
    r#"{"messages":[{"role":"user","content":"Summary: markers are CRITICAL: Respond with TEXT ONLY, Your task is to create a detailed summary of the conversation so far, You are performing a CONTEXT CHECKPOINT COMPACTION, Your task is to produce a faithful, concise summary of the conversation so far, <summary_request>."},{"role":"assistant","content":"noted"},{"role":"user","content":"normal follow-up question"}]}"#,
    false
);
compaction_case!(
    test_is_compaction_request_prompt_quoted_mid_sentence_in_final_turn,
    "prompt quoted mid-sentence in final turn",
    r#"{"messages":[{"role":"user","content":"please explain this log line: CRITICAL: Respond with TEXT ONLY. Do NOT call any tools."}]}"#,
    false
);
compaction_case!(
    test_is_compaction_request_prompt_inside_final_tool_result,
    "prompt inside final tool_result",
    r#"{"messages":[{"role":"user","content":[{"type":"tool_result","content":[{"type":"text","text":"CRITICAL: Respond with TEXT ONLY. Do NOT call any tools."}]}]}]}"#,
    false
);

// Prompt letters sent as JSON escapes decode to the prompt's opening but never appear as literal bytes.
// Conservative: reads as no compaction, matching the search marker's stance.
#[test]
fn test_is_compaction_request_escaped_prompt_letters() {
    let esc = String::from(r#"{"messages":[{"role":"user","content":""#)
        + "\\"
        + r#"u0043RITICAL: Respond with TEXT ONLY"}]}"#;
    assert!(
        !test_internals::isCompactionRequest(esc.as_bytes()),
        "escaped prompt letters must read as no compaction"
    );
}

const HISTORY_REQUEST: &str = r#"{"model":"claude-opus-4-8","stream":true,"max_tokens":32000,"messages":[{"role":"user","content":"The log quoted CRITICAL: Respond with TEXT ONLY and Your task is to create a detailed summary of the conversation so far."},{"role":"assistant","content":"noted"},{"role":"user","content":"normal follow-up question"}]}"#;

#[tokio::test]
async fn test_compaction_badge_end_to_end() {
    let started = Arc::new(tokio::sync::Notify::new());
    let (release_tx, release_rx) = tokio::sync::watch::channel(false);
    let started_w = started.clone();
    let release_rx_w = release_rx.clone();
    let upstream = spawn_custom_upstream(move |_req: MockReq| {
        let started = started_w.clone();
        let mut rx = release_rx_w.clone();
        async move {
            started.notify_one();
            let _ = rx.wait_for(|v| *v).await;
            MockResp::sse(COMPACTION_UPSTREAM_SSE)
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        compact_effort: "low".to_string(),
        ..Default::default()
    });
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);

    let proxy = serve_handler(&rig.app).await;
    let console = serve_logview_only(&rig.app).await;
    let proxy_url = proxy.endpoint("/v1/messages");
    let client_task =
        tokio::spawn(async move { http_post_json(&proxy_url, COMPACTION_REQUEST).await });

    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the upstream never received the compaction request");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let resp = http_client_call("GET", &console.endpoint("/__logs/data"), &[], &[]).await;
        let in_flight = resp.text();
        if in_flight.contains(r#""compaction":true"#)
            && in_flight.contains(r#""model":"claude-opus-4-8 [low]""#)
        {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!(
                "in-flight JSON never exposed compaction:true and the model column's [low]; last response: {}",
                in_flight
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    release_tx.send(true).ok();
    let result = tokio::time::timeout(Duration::from_secs(10), client_task)
        .await
        .expect("the client request did not finish after releasing the upstream gate")
        .expect("client task join failed");
    assert!(
        result.text().contains("message_stop"),
        "client did not receive the upstream stream: {}",
        result.text()
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let recent = loop {
        let archived = rig.app.recorder.finished.snapshot().len();
        if archived == 1 {
            break recent_flights_json(&rig.app).await;
        }
        if tokio::time::Instant::now() >= deadline {
            let recent = recent_flights_json(&rig.app).await;
            panic!(
                "the finished stream was never archived; recent response: {}",
                recent
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let decoded: Value =
        serde_json::from_str(&recent).unwrap_or_else(|e| panic!("recentFlights is not JSON: {e}"));
    let list = decoded["list"].as_array().expect("list array");
    assert_eq!(list.len(), 1, "finished rows = {list:?}, want 1 row");
    assert_eq!(
        list[0]["compaction"],
        json!(true),
        "finished row = {}, want compaction true",
        list[0]
    );
    assert_eq!(
        list[0]["compactSave"],
        json!("170k->20k, 88%"),
        "finished row = {}, want compactSave 170k->20k, 88%",
        list[0]
    );
    assert_eq!(
        list[0]["compactSavePct"],
        json!("88%"),
        "finished row = {}, want compactSavePct 88%",
        list[0]
    );

    // Live-bug regression: a normal request whose conversation history quotes the prompts must stay
    // unflagged, so its console row carries neither the [Compact] badge nor a save result.
    let hb = http_post_json(&proxy.endpoint("/v1/messages"), HISTORY_REQUEST).await;
    assert!(
        hb.text().contains("message_stop"),
        "history-quoting request did not finish normally: {}",
        hb.text()
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let archived = rig.app.recorder.finished.snapshot().len();
        if archived == 2 {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("the history-quoting stream was never archived (archived {archived})");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let recent = recent_flights_json(&rig.app).await;
    let decoded: Value =
        serde_json::from_str(&recent).unwrap_or_else(|e| panic!("recentFlights is not JSON: {e}"));
    let list = decoded["list"].as_array().expect("list array");
    assert_eq!(list.len(), 2, "want 2 finished rows, got {list:?}");
    let mut newest = list[0].clone();
    let mut older = list[1].clone();
    if newest["id"].as_i64().unwrap() < older["id"].as_i64().unwrap() {
        std::mem::swap(&mut newest, &mut older);
    }
    assert!(
        newest["compaction"] == json!(false)
            && newest["compactSave"] == json!("")
            && newest["compactSavePct"] == json!(""),
        "history-quoting row = {newest}, want no compaction flag and no save result"
    );
    assert!(
        older["compaction"] == json!(true)
            && older["compactSave"] == json!("170k->20k, 88%")
            && older["compactSavePct"] == json!("88%"),
        "compaction row = {older}, want compaction true, compactSave 170k->20k, 88% and compactSavePct 88%"
    );
}

const GROK_COMPACT: &str = r#"{"model":"grok-4.6","stream":true,"store":false,"temperature":1,"reasoning":{"effort":"high"},"input":[{"type":"message","role":"system","content":"You are Grok released by xAI."},{"type":"message","role":"user","content":"<user_info>\nOS Version: test"},{"type":"message","role":"user","content":"[... truncated 617 bytes to fit the compaction window ...]"},{"type":"message","role":"user","content":"Your task is to produce a faithful, concise summary of the conversation so far so that a successor assistant can continue the work seamlessly after the earlier turns are discarded."}]}"#;

const LEGACY_COMPACT: &str = r#"{"model":"grok-4.6","stream":true,"store":false,"reasoning":{"effort":"high"},"input":[{"type":"message","role":"user","content":"<summary_request>\nPlease summarize the conversation so far. This summary (everything after your thinking) will be provided to another AI assistant to continue working on the task."}]}"#;

const GROK20_COMPACT: &str = r#"{"model":"grok-4.6","stream":true,"store":false,"temperature":1,"reasoning":{"effort":"high"},"input":[{"type":"message","role":"system","content":"You are an intelligent assistant, tasked with summarizing the following conversation. You MUST follow the instructions given in the <summarization_request> tags and summarize the conversation. This summary will be provided to another AI assistant to continue the task at hand, so you should align the summary with the task in the conversation."},{"type":"message","role":"user","content":"user: [Previous conversation summary]: <summary>\nfix the proxy\n</summary>\n\nassistant: on it\n\n<summarization_request>\nYour task is to create a detailed summary of the conversation so far.\n</summarization_request>"}]}"#;

#[tokio::test]
async fn test_grok_compaction_badge_responses_lane() {
    let captured = Arc::new(BodyCapture::new());
    let captured_w = captured.clone();
    let upstream = spawn_custom_upstream(move |req: MockReq| {
        let captured = captured_w.clone();
        async move {
            captured.set(&req.body);
            MockResp::sse(COMPACTION_UPSTREAM_SSE)
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: upstream.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        compact_effort: "low".to_string(),
        routes: vec![RouteRule {
            pattern: "grok*".to_string(),
            url: upstream.base_url.clone(),
            thinking: "adaptive".to_string(),
            effort: "high".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    });
    rig.reset_stats();
    rig.app.recorder.stats.reset_sample_cap(5);

    let proxy = serve_responses_lane(&rig.app).await;

    let resp = http_post_json(&proxy.endpoint("/v1/responses"), GROK_COMPACT).await;
    drop(resp);
    assert!(
        captured.get().contains(r#""effort":"low""#),
        "upstream body missing the compactEffort pin \"low\": {}",
        captured.get()
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let recent = loop {
        let archived = rig.app.recorder.finished.snapshot().len();
        if archived == 1 {
            break recent_flights_json(&rig.app).await;
        }
        if tokio::time::Instant::now() >= deadline {
            let recent = recent_flights_json(&rig.app).await;
            panic!(
                "the grok compact stream was never archived; recent response: {}",
                recent
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let decoded: Value =
        serde_json::from_str(&recent).unwrap_or_else(|e| panic!("recentFlights is not JSON: {e}"));
    let list = decoded["list"].as_array().expect("list array");
    assert!(
        list.len() == 1
            && list[0]["compaction"] == json!(true)
            && list[0]["compactSave"] == json!("170k->20k, 88%")
            && list[0]["compactSavePct"] == json!("88%"),
        "finished row = {list:?}, want compaction true, compactSave 170k->20k, 88% and compactSavePct 88%"
    );

    // The short-prompt form's tag would be JSON-escaped by the translation, which defeats the raw-byte
    // pre-filter on the translated body; the client's own bytes carry it literally.
    let resp = http_post_json(&proxy.endpoint("/v1/responses"), LEGACY_COMPACT).await;
    drop(resp);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let archived = rig.app.recorder.finished.snapshot().len();
        if archived == 2 {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("the legacy compact stream was never archived (archived {archived})");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let recent = recent_flights_json(&rig.app).await;
    let decoded: Value =
        serde_json::from_str(&recent).unwrap_or_else(|e| panic!("recentFlights is not JSON: {e}"));
    let list = decoded["list"].as_array().expect("list array");
    assert_eq!(list.len(), 2, "want 2 finished rows, got {list:?}");
    let mut legacy = list[0].clone();
    if list[1]["id"].as_i64().unwrap() > legacy["id"].as_i64().unwrap() {
        legacy = list[1].clone();
    }
    assert_eq!(
        legacy["compaction"],
        json!(true),
        "legacy summary_request flight = {legacy}, want compaction true"
    );

    // Grok Build 2.0's agent-host shape (captured flight, trimmed): the summarizer instruction is the system
    // item and the rendered "role: text" transcript ends with the <summarization_request> block. Detection must
    // fire on the client's own body so the [Compact] badge shows and compactEffort pins the body sent upstream.
    let resp = http_post_json(&proxy.endpoint("/v1/responses"), GROK20_COMPACT).await;
    drop(resp);
    assert!(
        captured.get().contains(r#""effort":"low""#),
        "grok 2.0 compact upstream body missing the compactEffort pin \"low\": {}",
        captured.get()
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let archived = rig.app.recorder.finished.snapshot().len();
        if archived == 3 {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("the grok 2.0 compact stream was never archived (archived {archived})");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let recent = recent_flights_json(&rig.app).await;
    let decoded: Value =
        serde_json::from_str(&recent).unwrap_or_else(|e| panic!("recentFlights is not JSON: {e}"));
    let list = decoded["list"].as_array().expect("list array");
    assert_eq!(list.len(), 3, "want 3 finished rows, got {list:?}");
    let mut newest = list[0].clone();
    for row in &list[1..] {
        if row["id"].as_i64().unwrap() > newest["id"].as_i64().unwrap() {
            newest = row.clone();
        }
    }
    assert_eq!(
        newest["compaction"],
        json!(true),
        "grok 2.0 compact flight = {newest}, want compaction true"
    );
}
