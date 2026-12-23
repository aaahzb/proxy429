//! Ports of `internal/proxy/title_refresh_test.go`.

use crate::support::*;
use crate::wait_finished_count;
use p429_proxy::{is_legacy_title_refresh_request, is_title_refresh_request, restore_title_tools};

/// titlePrompt is a fuller form of Grok Build's title-refresh prompt; the detector matches only its opening.
const TITLE_PROMPT: &str = "<system-reminder>Generate a session title for the conversation above, then respond with only the title.</system-reminder>";

/// Grok Build 2.0's title side calls: a dedicated system item, one small user turn, and — for the first-prompt
/// call — the session_title tool. Neither replays the conversation, so neither is a tools-miss refresh.
const TITLE_FIRST_PROMPT_BODY: &str = r#"{"model":"grok-4.6","input":[{"type":"message","role":"system","content":"You are tasked with generating the session title. The user is asking almost always software engineering related questions on their codebase.\nWe describe the session title below\n# Session Title"},{"type":"message","role":"user","content":"<user_query>\nReply with the single word OK\n</user_query>"}],"tools":[{"type":"function","name":"session_title","parameters":{"type":"object"}}],"tool_choice":"auto"}"#;

const TITLE_CONVERSATION_BODY: &str = r#"{"model":"grok-4.6","input":[{"type":"message","role":"system","content":"Generate a session title for the conversation in <conversation></conversation>. It should be a short and distinctive 5-10 word descriptive title."},{"type":"message","role":"user","content":"<conversation>\nuser: fix the proxy\nassistant: on it\n</conversation>"}]}"#;

const TITLE_PARENT_BODY: &str = r#"{"model":"m","max_tokens":128,"tools":[{"name":"Read","description":"Read a file","input_schema":{"type":"object","properties":{"file_path":{"type":"string"}},"required":["file_path"]}},{"name":"Bash","description":"Run a command","input_schema":{"type":"object"}}],"messages":[{"role":"user","content":"hello"}]}"#;

/// titleRefreshBody is the refresh's translated shape: the whole conversation, no tools.
fn title_refresh_body() -> String {
    format!(
        r#"{{"model":"m","max_tokens":128,"stream":true,"messages":[{{"role":"user","content":"hello"}},{{"role":"assistant","content":"hi"}},{{"role":"user","content":"{TITLE_PROMPT}"}}]}}"#
    )
}

/// titleE2EParent / titleE2ERefresh are Grok Build's wire shape (Responses input items, prompt_cache_key as
/// the session id).
const TITLE_E2E_PARENT: &str = r#"{"model":"grok-4.6","stream":true,"store":false,"prompt_cache_key":"conv-title-e2e","tools":[{"type":"function","name":"Read","description":"Read a file","parameters":{"type":"object","properties":{"file_path":{"type":"string"}},"required":["file_path"]}}],"input":[{"type":"message","role":"user","content":"hello"},{"type":"message","role":"assistant","content":"hi"},{"type":"message","role":"user","content":"what is 2+2?"}]}"#;

fn title_e2e_refresh() -> String {
    format!(
        r#"{{"model":"grok-4.6","stream":true,"store":false,"prompt_cache_key":"conv-title-e2e","input":[{{"type":"message","role":"user","content":"hello"}},{{"type":"message","role":"assistant","content":"hi"}},{{"type":"message","role":"user","content":"what is 2+2?"}},{{"type":"message","role":"assistant","content":"4"}},{{"type":"message","role":"user","content":"{TITLE_PROMPT}"}}]}}"#
    )
}

/// Split the raw bytes of a top-level JSON array value into its element byte slices (strings/escapes aware).
fn split_json_array_elements(raw: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    if raw.first() != Some(&b'[') || raw.last() != Some(&b']') {
        return out;
    }
    let inner = &raw[1..raw.len() - 1];
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    let mut start = 0usize;
    for (i, &c) in inner.iter().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if c == b'\\' {
                esc = true;
            } else if c == b'"' {
                in_str = false;
            }
            continue;
        }
        match c {
            b'"' => in_str = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            b',' if depth == 0 => {
                out.push(inner[start..i].to_vec());
                start = i + 1;
            }
            _ => {}
        }
    }
    if !inner.is_empty() {
        out.push(inner[start..].to_vec());
    }
    out
}

fn raw_top_field(body: &[u8], name: &str) -> Option<Vec<u8>> {
    let spans = p429_jsonutil::locate_top_fields(body)?;
    for s in spans {
        if s.name == name {
            let st = s.val_start.min(body.len());
            let en = s.val_end.min(body.len());
            return Some(body[st..en].to_vec());
        }
    }
    None
}

/// recentTitleRows decodes /__recentflights into id -> titleRefresh.
async fn recent_title_rows(rig: &ProxyRig) -> BTreeMap<i64, bool> {
    let recent = recent_flights_json(&rig.app).await;
    let decoded: Value =
        serde_json::from_str(&recent).unwrap_or_else(|e| panic!("recentFlights is not JSON: {e}"));
    let mut out = BTreeMap::new();
    if let Some(list) = decoded.get("list").and_then(|l| l.as_array()) {
        for r in list {
            let id = r.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            let flagged = r
                .get("titleRefresh")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            out.insert(id, flagged);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// TestIsTitleRefreshRequest (title_refresh_test.go:35-82)
// ---------------------------------------------------------------------------

#[test]
fn test_is_title_refresh_request() {
    let tp = TITLE_PROMPT;
    let marker = test_internals::titleRefreshMarker;
    let cases: Vec<(&str, String, bool)> = vec![
        (
            "responses input, reminder opens the final user item",
            format!(
                r#"{{"input":[{{"type":"message","role":"user","content":"hello"}},{{"type":"message","role":"assistant","content":"hi"}},{{"type":"message","role":"user","content":"{tp}"}}]}}"#
            ),
            true,
        ),
        (
            "anthropic messages, reminder as final user string",
            format!(
                r#"{{"messages":[{{"role":"user","content":"hello"}},{{"role":"assistant","content":"hi"}},{{"role":"user","content":"{tp}"}}]}}"#
            ),
            true,
        ),
        (
            "anthropic content blocks",
            format!(r#"{{"messages":[{{"role":"user","content":[{{"type":"text","text":"{tp}"}}]}}]}}"#),
            true,
        ),
        (
            "leading whitespace before the reminder",
            format!(r#"{{"messages":[{{"role":"user","content":"\n\n  {tp}"}}]}}"#),
            true,
        ),
        ("responses plain string input", format!(r#"{{"input":"{tp}"}}"#), true),
        (
            "reminder only in history",
            format!(
                r#"{{"messages":[{{"role":"user","content":"{tp}"}},{{"role":"assistant","content":"A title"}},{{"role":"user","content":"normal follow-up question"}}]}}"#
            ),
            false,
        ),
        (
            "reminder mid-sentence in the final turn",
            format!(
                r#"{{"messages":[{{"role":"user","content":"why does the client start its turn with {marker} ?"}}]}}"#
            ),
            false,
        ),
        (
            "reminder inside the final tool_result",
            format!(
                r#"{{"messages":[{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t1","content":"{tp}"}}]}}]}}"#
            ),
            false,
        ),
        (
            "reminder quoted by the final assistant turn",
            format!(
                r#"{{"messages":[{{"role":"user","content":"ordinary question"}},{{"role":"assistant","content":"{tp}"}}]}}"#
            ),
            false,
        ),
        (
            "reminder inside a tool description",
            format!(
                r#"{{"model":"m","tools":[{{"name":"t","description":"{tp}"}}],"messages":[{{"role":"user","content":"hi"}}]}}"#
            ),
            false,
        ),
        (
            "grok build 2.0 first-prompt title side call",
            TITLE_FIRST_PROMPT_BODY.to_string(),
            true,
        ),
        (
            "grok build 2.0 whole-conversation title refresh",
            TITLE_CONVERSATION_BODY.to_string(),
            true,
        ),
        (
            "user_query turn without the title system prompt",
            r#"{"input":[{"type":"message","role":"system","content":"You are an AI coding assistant."},{"type":"message","role":"user","content":"<user_query>\nfix the bug\n</user_query>"}]}"#
                .to_string(),
            false,
        ),
        (
            "conversation block without the title system prompt",
            r#"{"input":[{"type":"message","role":"user","content":"<conversation>\nuser: hi\n</conversation>"}]}"#
                .to_string(),
            false,
        ),
        (
            "title system prompt quoted in a normal turn",
            r#"{"input":[{"type":"message","role":"system","content":"You are an AI coding assistant."},{"type":"message","role":"user","content":"what does You are tasked with generating the session title. mean?"},{"type":"message","role":"assistant","content":"it is a side-call prompt"},{"type":"message","role":"user","content":"正常追问"}]}"#
                .to_string(),
            false,
        ),
        (
            "grok main turn quoting both title prompts",
            r#"{"model":"grok-4.6","input":[{"type":"message","role":"system","content":"You are an AI coding assistant, powered by Grok 4.6.\n\nYou are an interactive CLI tool."},{"type":"message","role":"user","content":"<user_info>\nOS Version: win32"},{"type":"message","role":"assistant","content":"The side call's system says You are tasked with generating the session title. and the refresh names Generate a session title for the conversation in <conversation>."},{"type":"message","role":"user","content":"<user_query>\n可以的，测试和CICD做了吗帮我\n</user_query>"}]}"#
                .to_string(),
            false,
        ),
        (
            "grok main turn quoting the legacy reminder",
            format!(
                r#"{{"input":[{{"type":"message","role":"system","content":"You are an AI coding assistant."}},{{"type":"message","role":"user","content":"the badge prompt is {tp}"}},{{"type":"message","role":"assistant","content":"noted"}},{{"type":"message","role":"user","content":"<user_query>\n继续\n</user_query>"}}]}}"#
            ),
            false,
        ),
        ("empty body", String::new(), false),
        ("non-JSON body", "not json".to_string(), false),
    ];
    for (name, body, want) in cases {
        let got = is_title_refresh_request(body.as_bytes());
        assert_eq!(
            got, want,
            "{name}: isTitleRefreshRequest({body:?}) = {got}, want {want}"
        );
    }

    // Reminder letters sent as JSON escapes decode to the prompt's opening but never appear as literal
    // bytes; the raw-byte pre-filter reads them as no refresh, matching the other markers' stance.
    let bs = '\\';
    let escaped = format!(
        r#"{{"messages":[{{"role":"user","content":"{bs}u003csystem-reminder{bs}u003eGenerate a session title for the conversation above"}}]}}"#
    );
    assert!(
        !is_title_refresh_request(escaped.as_bytes()),
        "escaped reminder letters must read as no title refresh"
    );
}

// ---------------------------------------------------------------------------
// TestIsLegacyTitleRefreshRequest (title_refresh_test.go:83-105)
// ---------------------------------------------------------------------------

#[test]
fn test_is_legacy_title_refresh_request() {
    let legacy = format!(
        r#"{{"messages":[{{"role":"user","content":"hi"}},{{"role":"assistant","content":"hello"}},{{"role":"user","content":"{TITLE_PROMPT}"}}]}}"#
    );
    assert!(
        is_legacy_title_refresh_request(legacy.as_bytes()),
        "the 1.x replay must count as legacy"
    );
    for (name, body) in [
        ("2.0 first-prompt title", TITLE_FIRST_PROMPT_BODY),
        ("2.0 whole-conversation title", TITLE_CONVERSATION_BODY),
    ] {
        assert!(
            !is_legacy_title_refresh_request(body.as_bytes()),
            "{name}: a 2.0 side call must not count as the legacy replay"
        );
    }
}

// ---------------------------------------------------------------------------
// TestRestoreTitleTools (title_refresh_test.go:119-244)
// ---------------------------------------------------------------------------

#[test]
fn test_restore_title_tools() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let rows = vec![
        FinishedFlight {
            id: 41,
            req_body: Some(TITLE_PARENT_BODY.as_bytes().to_vec()),
            ..Default::default()
        },
        FinishedFlight {
            id: 42,
            req_body: Some(br#"{"model":"m","tools":[],"messages":[]}"#.to_vec()),
            ..Default::default()
        },
        FinishedFlight {
            id: 43,
            req_body: Some(br#"{"model":"m","tools":null,"messages":[]}"#.to_vec()),
            ..Default::default()
        },
        FinishedFlight {
            id: 44,
            req_body: Some(br#"{"model":"m","messages":[]}"#.to_vec()),
            ..Default::default()
        },
        FinishedFlight {
            id: 45,
            req_body: Some(b"not json".to_vec()),
            ..Default::default()
        },
        FinishedFlight {
            id: 46,
            req_body: Some(br#"{"model":"m","tools":[ ],"messages":[]}"#.to_vec()),
            ..Default::default()
        },
        FinishedFlight {
            id: 47,
            translated: "responses-raw".into(),
            req_body: Some(TITLE_PARENT_BODY.as_bytes().to_vec()),
            ..Default::default()
        },
    ];
    rig.app.recorder.finished.replace_rows_for_test(rows);

    let refresh = title_refresh_body();
    let (out, n, ok, _reason) = restore_title_tools(
        &rig.app.recorder.flights,
        &rig.app.recorder.finished,
        refresh.as_bytes(),
        41,
        "responses",
    );
    assert!(
        ok && n == 2,
        "restoreTitleTools = (ok {ok}, tools {n}), want (true, 2)"
    );
    let got: Value = serde_json::from_slice(&out)
        .unwrap_or_else(|e| panic!("restored body is not valid JSON: {e}"));
    let parent: Value = serde_json::from_str(TITLE_PARENT_BODY)
        .unwrap_or_else(|e| panic!("parent fixture is not valid JSON: {e}"));
    let orig: Value = serde_json::from_str(&refresh)
        .unwrap_or_else(|e| panic!("refresh fixture is not valid JSON: {e}"));
    assert_eq!(
        got["tools"], parent["tools"],
        "restored tools = {}, want the parent's tools verbatim",
        got["tools"]
    );
    assert_eq!(
        got["messages"], orig["messages"],
        "the splice must leave the messages untouched"
    );
    assert_eq!(
        got["model"], "m",
        "model = {} want m (other fields untouched)",
        got["model"]
    );

    // Anything short of a clean restore returns the body untouched, with a skip reason for the log.
    let keep = |name: &str, body: &str, parent_id: u64| {
        let (got_body, n, ok, reason) = restore_title_tools(
            &rig.app.recorder.flights,
            &rig.app.recorder.finished,
            body.as_bytes(),
            parent_id,
            "responses",
        );
        assert!(
            !ok && n == 0 && !reason.is_empty() && got_body.as_slice() == body.as_bytes(),
            "{name}: restoreTitleTools = (ok {ok}, tools {n}, reason {reason:?}), want the body untouched with a skip reason"
        );
    };
    keep(
        "refresh already carries tools",
        r#"{"model":"m","tools":[{"name":"Own"}],"messages":[{"role":"user","content":"hi"}]}"#,
        41,
    );
    keep(
        "refresh carries an empty tools array",
        r#"{"model":"m","tools":[],"messages":[{"role":"user","content":"hi"}]}"#,
        41,
    );
    keep("parent without tools", &refresh, 44);
    keep("parent with an empty tools array", &refresh, 42);
    keep("parent with a whitespace-only tools array", &refresh, 46);
    keep("parent with tools null", &refresh, 43);
    keep("parent body unparsable", &refresh, 45);
    keep("parent gone", &refresh, 999);
    keep("refresh body unparsable", "not json", 41);
    // A parent stored on the responses-raw lane carries Responses-format tools; splicing them into an
    // Anthropic body would send the upstream the wrong schema. The reverse direction must bail too.
    keep("parent on the other protocol lane", &refresh, 47);
    let (got_body, n, ok, reason) = restore_title_tools(
        &rig.app.recorder.flights,
        &rig.app.recorder.finished,
        refresh.as_bytes(),
        41,
        "responses-raw",
    );
    assert!(
        !ok && n == 0 && !reason.is_empty() && got_body.as_slice() == refresh.as_bytes(),
        "refresh on the raw lane must not take Anthropic-shaped tools: (ok {ok}, tools {n}, reason {reason:?})"
    );
}

// ---------------------------------------------------------------------------
// TestTitleRefreshToolsRestoreEndToEnd (title_refresh_test.go:245-408)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_title_refresh_tools_restore_end_to_end() {
    let up_count = Arc::new(AtomicUsize::new(0));
    let captured = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());

    let (uc, cap, st, rel) = (
        up_count.clone(),
        captured.clone(),
        started.clone(),
        release.clone(),
    );
    let up = spawn_custom_upstream(move |req| {
        let uc = uc.clone();
        let cap = cap.clone();
        let st = st.clone();
        let rel = rel.clone();
        async move {
            cap.lock().push(req.body.clone());
            let n = uc.fetch_add(1, Ordering::SeqCst);
            if n + 1 > 1 {
                // The refresh (second upstream hit) is gated so the in-flight badge can be observed.
                st.notify_one();
                let _ = tokio::time::timeout(Duration::from_secs(15), rel.notified()).await;
            }
            MockResp::sse(COMPACTION_UPSTREAM_SSE)
        }
    })
    .await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        fix_grok_title_tools_miss: true,
        ..Default::default()
    });
    let proxy = serve_responses_lane(&rig.app).await;
    let console = serve_logview_only(&rig.app).await;

    // Parent turn: archived with its tools before the refresh starts (the refresh's lineage resolves it).
    let _ = post_json_to_server(&proxy, "/v1/responses", TITLE_E2E_PARENT).await;
    wait_finished_count(&rig, 1).await;

    let parent_up = captured.lock()[0].clone();
    let parent_doc: Value = serde_json::from_slice(&parent_up)
        .unwrap_or_else(|e| panic!("parent upstream body is not JSON: {e}"));
    let parent_tools = parent_doc.get("tools").cloned().unwrap_or_else(|| {
        panic!(
            "parent upstream body carries no tools (fixture or translation broken): {}",
            String::from_utf8_lossy(&parent_up)
        )
    });

    let refresh = title_e2e_refresh();
    let refresh_url = proxy.endpoint("/v1/responses");
    let client_task = tokio::spawn(async move { http_post_json(&refresh_url, &refresh).await });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the upstream never received the title refresh");

    // In-flight badge: /__logs/data must flag the gated refresh.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut in_flight = String::new();
    loop {
        let r = http_client_call("GET", &console.endpoint("/__logs/data"), &[], &[]).await;
        if r.status == 200 {
            in_flight = r.text();
            if in_flight.contains(r#""titleRefresh":true"#) {
                break;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("in-flight JSON never exposed titleRefresh:true; last response: {in_flight}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    release.notify_one();
    let joined = tokio::time::timeout(Duration::from_secs(10), client_task)
        .await
        .expect("the refresh request did not finish after releasing the gate");
    let _refresh_resp = joined.unwrap_or_else(|e| panic!("refresh request failed: {e}"));
    wait_finished_count(&rig, 2).await;

    // The upstream refresh body: the parent's tools restored verbatim, the history untouched.
    let refresh_up = captured.lock()[1].clone();
    let refresh_doc: Value = serde_json::from_slice(&refresh_up)
        .unwrap_or_else(|e| panic!("refresh upstream body is not JSON: {e}"));
    let refresh_tools = refresh_doc.get("tools").cloned().unwrap_or_else(|| {
        panic!(
            "the refresh reached the upstream without the restored tools: {}",
            String::from_utf8_lossy(&refresh_up)
        )
    });
    assert_eq!(
        refresh_tools, parent_tools,
        "restored tools = {refresh_tools}, want the parent's {parent_tools}"
    );
    let parent_msgs: Vec<Value> = parent_doc
        .get("messages")
        .and_then(|m| m.as_array())
        .cloned()
        .unwrap_or_default();
    let refresh_msgs: Vec<Value> = refresh_doc
        .get("messages")
        .and_then(|m| m.as_array())
        .cloned()
        .unwrap_or_default();
    assert!(
        parent_msgs.len() == 3 && refresh_msgs.len() == 5,
        "message counts = {}/{} , want 3/5 (parent/refresh)",
        parent_msgs.len(),
        refresh_msgs.len()
    );
    for i in 0..parent_msgs.len() {
        assert_eq!(
            parent_msgs[i], refresh_msgs[i],
            "message {i} diverged from the parent; the cached prefix would break"
        );
    }
    // Strict form of Go's bytes.Equal on []json.RawMessage: the raw serialized message elements match byte-for-byte.
    let parent_msgs_raw = raw_top_field(&parent_up, "messages").expect("parent messages raw bytes");
    let refresh_msgs_raw =
        raw_top_field(&refresh_up, "messages").expect("refresh messages raw bytes");
    let parent_elems = split_json_array_elements(&parent_msgs_raw);
    let refresh_elems = split_json_array_elements(&refresh_msgs_raw);
    assert_eq!(
        parent_elems.len(),
        3,
        "raw parent message count = {}, want 3",
        parent_elems.len()
    );
    assert_eq!(
        refresh_elems.len(),
        5,
        "raw refresh message count = {}, want 5",
        refresh_elems.len()
    );
    for i in 0..parent_elems.len() {
        assert_eq!(
            parent_elems[i], refresh_elems[i],
            "raw message {i} bytes diverged from the parent; the cached prefix would break"
        );
    }

    // Finished rows: the refresh flagged, the parent not.
    let rows = recent_title_rows(&rig).await;
    assert_eq!(rows.len(), 2, "finished rows = {}, want 2", rows.len());
    let mut parent_id = 0i64;
    let mut refresh_id = 0i64;
    for (&id, &flagged) in &rows {
        if flagged {
            refresh_id = id;
        } else {
            parent_id = id;
        }
    }
    assert!(
        refresh_id != 0 && parent_id != 0 && refresh_id > parent_id,
        "finished rows = {rows:?}, want the newer row flagged as the title refresh"
    );
}

// ---------------------------------------------------------------------------
// TestTitleRefreshRestoreDisabled (title_refresh_test.go:409-478)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_title_refresh_restore_disabled() {
    let up = spawn_sync_upstream(|_req| MockResp::sse(COMPACTION_UPSTREAM_SSE)).await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        ..Default::default()
    });
    let proxy = serve_responses_lane(&rig.app).await;

    let _ = post_json_to_server(&proxy, "/v1/responses", TITLE_E2E_PARENT).await;
    wait_finished_count(&rig, 1).await;
    let _ = post_json_to_server(&proxy, "/v1/responses", &title_e2e_refresh()).await;
    wait_finished_count(&rig, 2).await;

    let bodies = up.bodies();
    assert_eq!(
        bodies.len(),
        2,
        "upstream should receive parent + refresh, got {}",
        bodies.len()
    );
    let refresh_up = String::from_utf8_lossy(bodies.last().unwrap()).into_owned();
    let refresh_doc: Value = serde_json::from_str(&refresh_up)
        .unwrap_or_else(|e| panic!("refresh upstream body is not JSON: {e}"));
    assert!(
        refresh_doc.get("tools").is_none(),
        "fixGrokTitleToolsMiss=false must not inject tools: {refresh_up}"
    );

    let rows = recent_title_rows(&rig).await;
    assert_eq!(rows.len(), 2, "finished rows = {}, want 2", rows.len());
    let flagged = rows.values().filter(|&&v| v).count();
    assert_eq!(
        flagged, 1,
        "finished rows = {rows:?}, want exactly one titleRefresh flag (the badge is detection-only)"
    );
}

// ---------------------------------------------------------------------------
// TestGrok20TitleSideCalls (title_refresh_test.go:479-561)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_grok20_title_side_calls() {
    let up = spawn_sync_upstream(|_req| MockResp::sse(COMPACTION_UPSTREAM_SSE)).await;

    let rig = ProxyRig::new_with_cfg(Config {
        upstream: up.base_url.clone(),
        max_retries: 0,
        total_budget_s: 10.0,
        fix_grok_title_tools_miss: true,
        ..Default::default()
    });
    let proxy = serve_responses_lane(&rig.app).await;

    // A parent with a real tool list gives the restore something it could wrongly splice.
    let _ = post_json_to_server(&proxy, "/v1/responses", TITLE_E2E_PARENT).await;
    wait_finished_count(&rig, 1).await;

    // 2.0's first-prompt title: its own single-tool list must reach the upstream untouched.
    let _ = post_json_to_server(&proxy, "/v1/responses", TITLE_FIRST_PROMPT_BODY).await;
    wait_finished_count(&rig, 2).await;
    let first_up = String::from_utf8_lossy(&up.bodies()[1]).into_owned();
    let first_doc: Value = serde_json::from_str(&first_up)
        .unwrap_or_else(|e| panic!("first-prompt upstream body is not JSON: {e}"));
    let tools = first_doc
        .get("tools")
        .and_then(|t| t.as_array())
        .cloned()
        .unwrap_or_default();
    let names: Vec<String> = tools
        .iter()
        .map(|t| {
            t.get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string()
        })
        .collect();
    assert!(
        tools.len() == 1 && names == vec!["session_title".to_string()],
        "first-prompt upstream tools = {tools:?}, want exactly the session_title tool (no parent splice)"
    );

    // 2.0's whole-conversation refresh is tool-free by design and must stay that way.
    let _ = post_json_to_server(&proxy, "/v1/responses", TITLE_CONVERSATION_BODY).await;
    wait_finished_count(&rig, 3).await;
    let refresh_up = String::from_utf8_lossy(&up.bodies()[2]).into_owned();
    let refresh_doc: Value = serde_json::from_str(&refresh_up)
        .unwrap_or_else(|e| panic!("title-refresh upstream body is not JSON: {e}"));
    assert!(
        refresh_doc.get("tools").is_none(),
        "2.0 title refresh must stay tool-free: {refresh_up}"
    );

    let rows = recent_title_rows(&rig).await;
    assert_eq!(rows.len(), 3, "finished rows = {}, want 3", rows.len());
    let flagged = rows.values().filter(|&&v| v).count();
    assert_eq!(
        flagged, 2,
        "finished rows = {rows:?}, want the two side calls flagged and the parent not"
    );
}
