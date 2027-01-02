//! Ports of `.baseline/go-src/internal/translate/responses_grok_compat_test.go` (8 tests).

use std::sync::Arc;

use p429_jsonutil::{obj_str, to_int64};
use p429_translate::test_internals as ti;
use p429_translate::{anthropic_to_responses_object_opt, build_tool_registry, ToolRegistry};
use parking_lot::Mutex;
use serde_json::{json, Map, Value};

fn sub_obj<'a>(m: &'a Map<String, Value>, k: &str) -> Option<&'a Map<String, Value>> {
    m.get(k).and_then(|v| v.as_object())
}

fn sub_arr<'a>(m: &'a Map<String, Value>, k: &str) -> Option<&'a Vec<Value>> {
    m.get(k).and_then(|v| v.as_array())
}

fn grok_one_shot_search_msg(with_result: bool) -> Map<String, Value> {
    let mut content = vec![json!({
        "type": "server_tool_use", "id": "call_1", "name": "web_search",
        "input": {"query": "grok 查询"}
    })];
    if with_result {
        content.push(json!({
            "type": "web_search_tool_result", "tool_use_id": "call_1",
            "content": [
                {"type": "web_search_result", "title": "结果一", "url": "https://example.com/a"},
                {"type": "web_search_result", "title": "结果一镜像", "url": "https://example.com/a"},
                {"type": "web_search_result", "title": "", "url": "https://example.com/b"},
            ]
        }));
    }
    content.push(json!({"type": "text", "text": "答案😀"}));
    json!({
        "id": "msg_g1", "model": "k3-256k", "stop_reason": "end_turn", "content": content,
    })
    .as_object()
    .unwrap()
    .clone()
}

fn find_ws_call_items(output: &[Value]) -> Vec<Map<String, Value>> {
    let mut items = Vec::new();
    for it in output {
        if let Some(o) = it.as_object() {
            if obj_str(Some(o), "type") == "web_search_call" {
                items.push(o.clone());
            }
        }
    }
    items
}

// Go TestGrokResultItemCarriesPairedQuery (responses_grok_compat_test.go:47-74)
#[test]
fn test_grok_result_item_carries_paired_query() {
    let msg = grok_one_shot_search_msg(true);
    let resp = anthropic_to_responses_object_opt(&msg, "k3-256k", None, None, false);
    let items = find_ws_call_items(sub_arr(&resp, "output").expect("output array"));
    assert_eq!(
        items.len(),
        2,
        "web_search_call count = {}, want 2: {items:?}",
        items.len()
    );
    let call = &items[0];
    let result = &items[1];
    assert_eq!(
        obj_str(sub_obj(call, "action"), "query"),
        "grok 查询",
        "call query"
    );
    let action = sub_obj(result, "action").expect("result action object");
    assert_eq!(
        obj_str(Some(action), "type"),
        "search",
        "result action.type"
    );
    assert_eq!(
        obj_str(Some(action), "query"),
        "grok 查询",
        "result action.query"
    );
    assert!(
        action.contains_key("query"),
        "result action missing query key: {action:?}"
    );
    assert_eq!(
        sub_arr(action, "sources").map(|a| a.len()),
        Some(3),
        "result sources count want 3: {action:?}"
    );
    assert_eq!(
        obj_str(Some(result), "status"),
        "completed",
        "result status: {result:?}"
    );
    assert_eq!(
        obj_str(Some(result), "id"),
        "ws_b0e579a6b405db5ff32278c6",
        "result id/status: {result:?}"
    );
}

// Go TestGrokResultItemQueryFallback (responses_grok_compat_test.go:75-94)
#[test]
fn test_grok_result_item_query_fallback() {
    let msg: Map<String, Value> = json!({
        "id": "msg_g2", "model": "k3-256k", "stop_reason": "end_turn",
        "content": [
            {"type": "web_search_tool_result", "tool_use_id": "call_9",
                "content": [{"type": "web_search_result", "title": "T", "url": "https://example.com/x"}]},
            {"type": "text", "text": "答案"},
        ],
    })
    .as_object()
    .unwrap()
    .clone();
    let resp = anthropic_to_responses_object_opt(&msg, "k3-256k", None, None, false);
    let items = find_ws_call_items(sub_arr(&resp, "output").expect("output array"));
    assert_eq!(
        items.len(),
        1,
        "web_search_call count = {}, want 1",
        items.len()
    );
    let action = sub_obj(&items[0], "action").expect("action object");
    assert!(
        action.contains_key("query"),
        "orphan action missing query key: {action:?}"
    );
    assert_eq!(
        action.get("query"),
        Some(&Value::String(String::new())),
        "orphan action query want empty string: {action:?}"
    );
}

// Go TestGrokStreamResultItemCarriesPairedQuery (responses_grok_compat_test.go:95-117)
#[test]
fn test_grok_stream_result_item_carries_paired_query() {
    let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let cb = ti::vec_emit_cb(events.clone());
    let mut conv = ti::new_anth_to_resp_stream(Some(cb), "k3-256k", None);
    ti::feed_sse_to_conv(&mut conv, &crate::support::test_sse_all_blocks());

    let final_resp = conv.build_final_response();
    let items = find_ws_call_items(sub_arr(&final_resp, "output").expect("output array"));
    assert_eq!(
        items.len(),
        2,
        "web_search_call count = {}, want 2: {items:?}",
        items.len()
    );
    let action = sub_obj(&items[1], "action").expect("action object");
    assert_eq!(
        obj_str(Some(action), "query"),
        "测试查询",
        "stream result query: {action:?}"
    );
    assert_eq!(
        sub_arr(action, "sources").map(|a| a.len()),
        Some(1),
        "stream result sources want 1: {action:?}"
    );
    let joined = events.lock().join("");
    assert!(
        joined.contains("\"sources\":[{\"type\":\"url\",\"url\":\"https://example.com/a\"}],\"type\":\"search\",\"query\"")
            || joined.contains("\"query\":\"测试查询\",\"sources\":[{\"type\":\"url\",\"url\":\"https://example.com/a\"}]"),
        "event stream result action missing query"
    );
}

// Go TestGrokWebSearchFiltersMapping (responses_grok_compat_test.go:118-210)
#[test]
fn test_grok_web_search_filters_mapping() {
    fn tool_of(tm: &Value) -> Map<String, Value> {
        let reg = build_tool_registry(std::slice::from_ref(tm));
        assert_eq!(
            reg.tools.len(),
            1,
            "tools len = {}, want 1",
            reg.tools.len()
        );
        reg.tools[0].as_object().expect("tool object").clone()
    }
    fn base(filters: Option<Value>) -> Value {
        let mut tm = json!({"type": "web_search"});
        if let Some(f) = filters {
            tm.as_object_mut().unwrap().insert("filters".to_string(), f);
        }
        tm
    }

    let allowed = tool_of(&base(Some(json!({"allowed_domains": [
        "a.com", " b.com ", "", "bad/path", "x y", "*.Wild.com", ".dot.com",
        "https://scheme.com:8443/x?q=1", "1.2.3.4", "münchen.de", "trail.com.", "A.com"
    ]}))));
    assert_eq!(
        obj_str(Some(&allowed), "type"),
        "web_search_20250305",
        "tool type"
    );
    let want_allowed = [
        "a.com",
        "b.com",
        "wild.com",
        "dot.com",
        "scheme.com/x",
        "trail.com",
    ];
    let got = sub_arr(&allowed, "allowed_domains").expect("allowed_domains array");
    assert_eq!(
        got.len(),
        want_allowed.len(),
        "allowed_domains = {got:?}, want {want_allowed:?}"
    );
    for (i, w) in want_allowed.iter().enumerate() {
        assert_eq!(
            got[i].as_str(),
            Some(*w),
            "allowed_domains[{i}] = {:?}, want {w:?}",
            got[i]
        );
    }
    assert!(
        !allowed.contains_key("blocked_domains"),
        "blocked_domains must not appear with allowlist only: {allowed:?}"
    );

    let blocked = tool_of(&base(Some(json!({"excluded_domains": ["evil.com"]}))));
    let got_b = sub_arr(&blocked, "blocked_domains").expect("blocked_domains array");
    assert_eq!(
        got_b.len(),
        1,
        "blocked_domains = {got_b:?}, want [evil.com]"
    );
    assert_eq!(got_b[0].as_str(), Some("evil.com"));
    assert!(
        !blocked.contains_key("allowed_domains"),
        "allowed_domains must not appear with blocklist only: {blocked:?}"
    );

    let both = tool_of(&base(Some(json!({
        "allowed_domains": ["ok.com"],
        "excluded_domains": ["evil.com"],
    }))));
    assert!(
        !both.contains_key("blocked_domains"),
        "allowed wins when both present, no blocked_domains: {both:?}"
    );
    let got_both = sub_arr(&both, "allowed_domains").expect("both allowed_domains array");
    assert_eq!(got_both.len(), 1, "both.allowed_domains = {got_both:?}");
    assert_eq!(got_both[0].as_str(), Some("ok.com"));

    let all_bad = tool_of(&base(Some(json!({
        "allowed_domains": ["1.2.3.4"],
        "excluded_domains": ["evil.com"],
    }))));
    assert!(
        !all_bad.contains_key("allowed_domains"),
        "unrepairable allowlist must omit allowed_domains: {all_bad:?}"
    );
    assert!(
        !all_bad.contains_key("blocked_domains"),
        "must never flip raw allowlist into blocked_domains: {all_bad:?}"
    );

    let blocked_all_bad = tool_of(&base(Some(json!({"excluded_domains": ["münchen.de"]}))));
    assert!(
        !blocked_all_bad.contains_key("blocked_domains"),
        "all-bad blocklist must omit blocked_domains: {blocked_all_bad:?}"
    );

    let plain = tool_of(&base(None));
    assert!(
        !plain.contains_key("allowed_domains"),
        "no filters -> no allowed_domains: {plain:?}"
    );
    assert!(
        !plain.contains_key("blocked_domains"),
        "no filters -> no blocked_domains: {plain:?}"
    );

    let preview = tool_of(&json!({
        "type": "web_search_preview", "max_uses": 3,
        "filters": {"excluded_domains": ["evil.com"]}
    }));
    assert_eq!(
        to_int64(preview.get("max_uses").unwrap_or(&Value::Null)),
        3,
        "web_search_preview max_uses lost: {preview:?}"
    );
    assert!(
        sub_arr(&preview, "blocked_domains").is_some(),
        "web_search_preview filters unmapped: {preview:?}"
    );
}

// Go TestGrokUrlCitationAnnotations (responses_grok_compat_test.go:211-246)
#[test]
fn test_grok_url_citation_annotations() {
    let msg = grok_one_shot_search_msg(true);
    let resp = anthropic_to_responses_object_opt(&msg, "k3-256k", None, None, false);
    let mut msg_item: Option<Map<String, Value>> = None;
    for it in sub_arr(&resp, "output").expect("output array") {
        if let Some(o) = it.as_object() {
            if obj_str(Some(o), "type") == "message" {
                msg_item = Some(o.clone());
            }
        }
    }
    let msg_item = msg_item.expect("missing message item");
    let parts = sub_arr(&msg_item, "content").expect("message content array");
    assert_eq!(
        parts.len(),
        1,
        "message content count = {}, want 1",
        parts.len()
    );
    let part = parts[0].as_object().expect("part object");
    assert_eq!(obj_str(Some(part), "text"), "答案😀", "text changed");
    let anns = sub_arr(part, "annotations").expect("annotations array");
    assert_eq!(
        anns.len(),
        2,
        "annotations count = {}, want 2: {anns:?}",
        anns.len()
    );
    let a0 = anns[0].as_object().expect("ann0 object");
    assert_eq!(obj_str(Some(a0), "type"), "url_citation", "a0 type: {a0:?}");
    assert_eq!(
        obj_str(Some(a0), "url"),
        "https://example.com/a",
        "a0 url: {a0:?}"
    );
    assert_eq!(obj_str(Some(a0), "title"), "结果一", "a0 title: {a0:?}");
    assert_eq!(
        to_int64(a0.get("start_index").unwrap_or(&Value::Null)),
        0,
        "a0 start_index: {a0:?}"
    );
    assert_eq!(
        to_int64(a0.get("end_index").unwrap_or(&Value::Null)),
        4,
        "a0 end_index: {a0:?}"
    );
    let a1 = anns[1].as_object().expect("ann1 object");
    assert_eq!(
        obj_str(Some(a1), "url"),
        "https://example.com/b",
        "a1 url: {a1:?}"
    );
    assert_eq!(
        obj_str(Some(a1), "title"),
        "https://example.com/b",
        "a1 empty title falls back to URL: {a1:?}"
    );
}

// Go TestGrokStreamUrlCitationAnnotations (responses_grok_compat_test.go:247-289)
#[test]
fn test_grok_stream_url_citation_annotations() {
    let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let cb = ti::vec_emit_cb(events.clone());
    let mut conv = ti::new_anth_to_resp_stream(Some(cb), "k3-256k", None);
    ti::feed_sse_to_conv(&mut conv, &crate::support::test_sse_all_blocks());
    let joined = events.lock().join("");

    let (names, datas) = crate::support::resp_stream_events(&joined);
    let mut part_done: Option<Map<String, Value>> = None;
    let mut part_done_item_id: Option<String> = None;
    let mut item_done: Option<Map<String, Value>> = None;
    for d in &datas {
        match obj_str(Some(d), "type") {
            "response.content_part.done" => {
                if obj_str(Some(d), "item_id").starts_with("msg_") {
                    part_done = sub_obj(d, "part").cloned();
                    part_done_item_id = Some(obj_str(Some(d), "item_id").to_string());
                }
            }
            "response.output_item.done" => {
                if let Some(it) = sub_obj(d, "item") {
                    if obj_str(Some(it), "type") == "message" {
                        item_done = Some(it.clone());
                    }
                }
            }
            _ => {}
        }
    }
    let part_done = part_done.expect("missing text block content_part.done");
    let anns = sub_arr(&part_done, "annotations").expect("partDone annotations array");
    assert_eq!(
        anns.len(),
        1,
        "content_part.done annotations want 1: {anns:?}"
    );
    let a = anns[0].as_object().expect("ann object");
    assert_eq!(
        obj_str(Some(a), "type"),
        "url_citation",
        "content_part.done annotation type: {a:?}"
    );
    assert_eq!(
        obj_str(Some(a), "url"),
        "https://example.com/a",
        "content_part.done annotation url: {a:?}"
    );

    let item_done = item_done.expect("missing message output_item.done");
    let done_item_id = obj_str(Some(&item_done), "id");
    assert!(
        done_item_id.starts_with("msg_")
            && done_item_id.len() == 28
            && done_item_id[4..].bytes().all(|b| b.is_ascii_hexdigit()),
        "message item id must be clean msg_<hex24>: {done_item_id}"
    );
    assert_eq!(
        part_done_item_id.as_deref(),
        Some(done_item_id),
        "content_part.done item_id must equal output_item.done item.id"
    );
    let first_part = sub_arr(&item_done, "content")
        .and_then(|c| c.first())
        .and_then(|p| p.as_object())
        .expect("message content[0]");
    let item_anns = sub_arr(first_part, "annotations").expect("item annotations array");
    assert_eq!(
        item_anns.len(),
        1,
        "message item annotations want 1: {item_anns:?}"
    );
    assert_eq!(
        obj_str(Some(first_part), "text"),
        "答案在这",
        "stream text changed"
    );
    crate::support::assert_seq_numbers_named(&names, &datas);
}

// Go TestGrokCitationDedupeAcrossResultBlocks (responses_grok_compat_test.go:290-330)
#[test]
fn test_grok_citation_dedupe_across_result_blocks() {
    let msg: Map<String, Value> = json!({
        "id": "msg_g3", "model": "k3-256k", "stop_reason": "end_turn",
        "content": [
            {"type": "server_tool_use", "id": "c1", "name": "web_search", "input": {"query": "q1"}},
            {"type": "web_search_tool_result", "tool_use_id": "c1",
                "content": [{"type": "web_search_result", "title": "A", "url": "https://a.com"}]},
            {"type": "server_tool_use", "id": "c2", "name": "web_search", "input": {"query": "q2"}},
            {"type": "web_search_tool_result", "tool_use_id": "c2",
                "content": [
                    {"type": "web_search_result", "title": "A2", "url": "https://a.com"},
                    {"type": "web_search_result", "title": "B", "url": "https://b.com"},
                ]},
            {"type": "text", "text": "答案"},
        ],
    })
    .as_object()
    .unwrap()
    .clone();
    let resp = anthropic_to_responses_object_opt(&msg, "k3-256k", None, None, false);
    let mut part: Option<Map<String, Value>> = None;
    for it in sub_arr(&resp, "output").expect("output array") {
        if let Some(o) = it.as_object() {
            if obj_str(Some(o), "type") == "message" {
                part = sub_arr(o, "content")
                    .and_then(|c| c.first())
                    .and_then(|p| p.as_object())
                    .cloned();
            }
        }
    }
    let part = part.expect("missing message item");
    let anns = sub_arr(&part, "annotations").expect("annotations array");
    assert_eq!(
        anns.len(),
        2,
        "annotations count = {}, want 2 (cross-block URL dedupe): {anns:?}",
        anns.len()
    );
    let a0 = anns[0].as_object().unwrap();
    assert_eq!(
        obj_str(Some(a0), "url"),
        "https://a.com",
        "ann0 url: {a0:?}"
    );
    assert_eq!(
        obj_str(Some(a0), "title"),
        "A",
        "ann0 keeps first title: {a0:?}"
    );
    let a1 = anns[1].as_object().unwrap();
    assert_eq!(
        obj_str(Some(a1), "url"),
        "https://b.com",
        "ann1 url: {a1:?}"
    );
}

// Go TestGrokUnknownHostedToolDropped (responses_grok_compat_test.go:331-345)
#[test]
fn test_grok_unknown_hosted_tool_dropped() {
    let reg: ToolRegistry =
        build_tool_registry(&[json!({"type": "x_search"}), json!({"type": "web_search"})]);
    assert_eq!(
        reg.tools.len(),
        1,
        "tools len = {}, want 1 (x_search dropped): {:?}",
        reg.tools.len(),
        reg.tools
    );
    assert_eq!(
        obj_str(reg.tools[0].as_object(), "type"),
        "web_search_20250305",
        "kept tool type"
    );
    assert_eq!(
        reg.specs.len(),
        0,
        "specs len = {}, want 0",
        reg.specs.len()
    );
}
