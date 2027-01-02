//! Ports of `.baseline/go-src/internal/translate/search_envelope_test.go` (7 tests).

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use p429_jsonutil::obj_str;
use p429_translate::test_internals as ti;
use p429_translate::{
    build_tool_registry, decode_search_envelope, encode_search_envelope, encode_thinking_envelope,
    strip_search_blocks_in_body, SearchReplayCtx, SearchTriple,
};
use parking_lot::Mutex;
use serde_json::{json, Map, Value};

use crate::support;

fn map_val(v: Value) -> Map<String, Value> {
    v.as_object().expect("expected JSON object").clone()
}

fn sub_obj<'a>(m: &'a Map<String, Value>, k: &str) -> Option<&'a Map<String, Value>> {
    m.get(k).and_then(|v| v.as_object())
}

fn sub_arr<'a>(m: &'a Map<String, Value>, k: &str) -> Option<&'a Vec<Value>> {
    m.get(k).and_then(|v| v.as_array())
}

fn maps_to_value(msgs: &[Map<String, Value>]) -> Value {
    Value::Array(msgs.iter().cloned().map(Value::Object).collect())
}

fn xor_envelope(tri: &SearchTriple, payload: &[u8]) -> String {
    let x = ti::xor_search_mask(tri.mask(), payload);
    format!(
        "{}{}",
        ti::SEARCH_ENVELOPE_PREFIX,
        URL_SAFE_NO_PAD.encode(x)
    )
}

// Go TestSearchEnvelopeCodec (search_envelope_test.go:34-150)
#[test]
fn test_search_envelope_codec() {
    let (use_b, res_b) = support::test_search_block_pair();
    let tri = SearchTriple::new("https://api.kimi.com/coding/", "k3-256k", "sk-secret");

    let enc = encode_search_envelope(Some(&tri), Some(&use_b), Some(&res_b));
    assert!(
        !enc.contains("p429") && !enc.contains("proxy429") && !enc.contains(':'),
        "envelope must be bare base64url without proxy fingerprint: {enc:?}"
    );
    let (dec_tri, blocks, ts) =
        decode_search_envelope(&enc, tri.mask()).expect("round-trip decode failed");
    assert_eq!(dec_tri.url, tri.url, "decoded triple URL");
    assert_eq!(dec_tri.model, tri.model, "decoded triple Model");
    assert_eq!(dec_tri.key_h, tri.key_h, "decoded triple KeyH");
    assert_eq!(
        blocks.len(),
        2,
        "decoded blocks len = {}, want 2",
        blocks.len()
    );
    assert_eq!(
        obj_str(Some(&blocks[0]), "id"),
        "srvtoolu_1",
        "blocks[0].id"
    );
    assert_eq!(
        obj_str(Some(&blocks[1]), "tool_use_id"),
        "srvtoolu_1",
        "blocks[1].tool_use_id"
    );
    // ts.IsZero() || time.Since(ts) > time.Minute
    assert!(!ti::is_go_zero_time(ts), "sealing ts must not be zero");
    let age = SystemTime::now().duration_since(ts).expect("ts within now");
    assert!(
        age <= Duration::from_secs(60),
        "sealing ts age = {age:?}, want within a minute"
    );

    // Legacy envelope without `ts` -> ok=true, zero time.Time.
    let no_ts_payload = p429_jsonutil::to_go_json_vec(&json!({"t": &tri, "b": [&use_b, &res_b]}));
    let no_ts = xor_envelope(&tri, &no_ts_payload);
    let (_, _, ts2) = decode_search_envelope(&no_ts, tri.mask()).expect("no-ts envelope decode ok");
    assert!(
        ti::is_go_zero_time(ts2),
        "no-ts envelope must decode to Go zero time"
    );
    let (_, _, ts2_opt) =
        ti::decode_search_envelope_opt_ts(&no_ts, tri.mask()).expect("no-ts opt decode ok");
    assert_eq!(ts2_opt, None);

    // id normalization without mutating caller blocks.
    let mis_use = map_val(json!({
        "type": "server_tool_use", "id": "tool_abc", "name": "web_search",
        "input": {"query": "测试查询"},
    }));
    let mis_res = map_val(json!({
        "type": "web_search_tool_result", "tool_use_id": "srvtoolu_xyz",
        "content": [{"type": "web_search_result", "url": "https://example.com/a", "encrypted_content": "ENC"}],
    }));
    let enc2 = encode_search_envelope(Some(&tri), Some(&mis_use), Some(&mis_res));
    let (_, blocks2, _) =
        decode_search_envelope(&enc2, tri.mask()).expect("misUse envelope decode ok");
    assert_eq!(
        obj_str(Some(&blocks2[0]), "id"),
        "srvtoolu_xyz",
        "mismatched id must normalize to result tool_use_id"
    );
    assert_eq!(
        obj_str(Some(&mis_use), "id"),
        "tool_abc",
        "encodeSearchEnvelope must not mutate caller's block"
    );

    // Payload obfuscation checks on XOR ciphertext (before de-obfuscation).
    let b64_part = enc.strip_prefix(ti::SEARCH_ENVELOPE_PREFIX).unwrap_or(&enc);
    let raw = URL_SAFE_NO_PAD
        .decode(b64_part.as_bytes())
        .expect("raw url base64 decodes");
    let raw_lossy = String::from_utf8_lossy(&raw);
    assert!(
        !raw_lossy.contains("sk-secret"),
        "envelope payload stored bare key: {raw_lossy}"
    );
    assert!(
        !raw_lossy.contains("api.kimi.com"),
        "envelope payload stored bare url: {raw_lossy}"
    );
    assert!(
        !raw_lossy.contains(&tri.key_h),
        "envelope payload stored bare key hash: {raw_lossy}"
    );
    let unmasked = ti::xor_search_mask(tri.mask(), &raw);
    assert!(
        String::from_utf8_lossy(&unmasked).contains(&tri.key_h),
        "XOR de-obfuscation must reveal key hash"
    );

    // Wrong key / nil mask -> decode fails.
    assert!(
        decode_search_envelope(&enc, &ti::search_env_mask("sk-wrong")).is_none(),
        "wrong key mask must not decode envelope"
    );
    assert!(
        decode_search_envelope(&enc, &[]).is_none(),
        "nil mask must not decode envelope"
    );

    // Shapes that do not encode.
    assert_eq!(
        encode_search_envelope(None, Some(&use_b), Some(&res_b)),
        "",
        "nil triple must not encode"
    );
    assert_eq!(
        encode_search_envelope(Some(&tri), None, Some(&res_b)),
        "",
        "nil use block must not encode"
    );
    assert_eq!(
        encode_search_envelope(Some(&tri), Some(&use_b), None),
        "",
        "nil res block must not encode"
    );
    let empty_use = map_val(json!({"type": "server_tool_use", "id": "x", "name": "web_search"}));
    assert_eq!(
        encode_search_envelope(Some(&tri), Some(&empty_use), Some(&res_b)),
        "",
        "empty query search must not encode"
    );
    let no_mask_tri = ti::search_triple_literal("https://u/", "m", "h");
    assert_eq!(
        encode_search_envelope(Some(&no_mask_tri), Some(&use_b), Some(&res_b)),
        "",
        "maskless triple literal must not encode"
    );

    // Shapes that are rejected.
    assert!(
        decode_search_envelope("p429-ant-thinking-v1:e30", tri.mask()).is_none(),
        "thinking envelope must not be claimed by search decoder"
    );
    assert!(
        decode_search_envelope(
            &format!("{}!!!badb64", ti::SEARCH_ENVELOPE_PREFIX),
            tri.mask()
        )
        .is_none(),
        "bad base64 must not decode"
    );
    let tri_json = serde_json::to_value(&tri).unwrap();
    let bad_missing_t = p429_jsonutil::to_go_json_vec(&json!({"b": [&use_b, &res_b]}));
    assert!(
        decode_search_envelope(&xor_envelope(&tri, &bad_missing_t), tri.mask()).is_none(),
        "missing triple must not decode"
    );
    let bad_one_block = p429_jsonutil::to_go_json_vec(&json!({"t": tri_json, "b": [&use_b]}));
    assert!(
        decode_search_envelope(&xor_envelope(&tri, &bad_one_block), tri.mask()).is_none(),
        "block count != 2 must not decode"
    );
    let bad_order = p429_jsonutil::to_go_json_vec(&json!({"t": tri_json, "b": [&res_b, &use_b]}));
    assert!(
        decode_search_envelope(&xor_envelope(&tri, &bad_order), tri.mask()).is_none(),
        "swapped block order/types must not decode"
    );
}

fn count_search_blocks(msgs: &[Map<String, Value>]) -> usize {
    let mut n = 0;
    for m in msgs {
        if let Some(arr) = m.get("content").and_then(|v| v.as_array()) {
            for c in arr {
                let tp = c.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if tp == "server_tool_use" || tp == "web_search_tool_result" {
                    n += 1;
                }
            }
        }
    }
    n
}

// Go TestConvertInputSearchEnvelopeRestore (search_envelope_test.go:151-254)
#[test]
fn test_convert_input_search_envelope_restore() {
    let (use_b, res_b) = support::test_search_block_pair();
    let tri = SearchTriple::new("https://u1/", "m1", "key1");
    let enc = encode_search_envelope(Some(&tri), Some(&use_b), Some(&res_b));
    let items = vec![
        json!({"type": "message", "role": "user", "content": "搜下X"}),
        json!({"type": "reasoning", "encrypted_content": enc}),
        json!({"type": "message", "role": "user", "content": "追问"}),
    ];
    let reg = build_tool_registry(&[]); // Go buildToolRegistry(nil)

    let msgs = p429_translate::convert_input_to_messages(&items, &reg, Some(&tri), None)
        .expect("convertInputToMessages match");
    assert_eq!(
        count_search_blocks(&msgs),
        2,
        "matching triple restores 2 search blocks: {:?}",
        maps_to_value(&msgs)
    );

    let mixed = vec![
        json!({"type": "message", "role": "user", "content": "搜下X"}),
        json!({"type": "reasoning", "encrypted_content": enc}),
        json!({"type": "web_search_call", "id": "ws_resp_msg_x_1", "status": "completed",
            "action": {"type": "search", "query": "X", "sources": [{"type": "url", "url": "https://a.cn"}]}}),
        json!({"type": "message", "role": "user", "content": "追问"}),
    ];
    let msgs = p429_translate::convert_input_to_messages(&mixed, &reg, Some(&tri), None)
        .expect("convertInputToMessages mixed");
    assert_eq!(
        count_search_blocks(&msgs),
        2,
        "mixed envelope+call item restores only envelope pair"
    );
    let serialized =
        String::from_utf8(p429_jsonutil::to_go_json_vec(&maps_to_value(&msgs))).unwrap();
    assert!(
        !serialized.contains("ws_resp_msg_x_1"),
        "proxy-minted call item id must not go upstream: {serialized}"
    );

    let other = SearchTriple::new("https://u2/", "m1", "key1");
    let msgs = p429_translate::convert_input_to_messages(&items, &reg, Some(&other), None)
        .expect("convertInputToMessages other url");
    assert_eq!(
        count_search_blocks(&msgs),
        0,
        "different url same key skips restoration"
    );

    let other_key = SearchTriple::new("https://u1/", "m1", "key2");
    let msgs = p429_translate::convert_input_to_messages(&items, &reg, Some(&other_key), None)
        .expect("convertInputToMessages other key");
    assert_eq!(
        count_search_blocks(&msgs),
        0,
        "different key cannot unmask, skips restoration"
    );

    let cross_model = SearchTriple::new("https://u1/", "m2", "key1");
    let msgs = p429_translate::convert_input_to_messages(&items, &reg, Some(&cross_model), None)
        .expect("convertInputToMessages cross model");
    assert_eq!(
        count_search_blocks(&msgs),
        2,
        "cross-model same url+key restores (model leg excluded)"
    );

    let msgs = p429_translate::convert_input_to_messages(&items, &reg, None, None)
        .expect("convertInputToMessages nil triple");
    assert_eq!(
        count_search_blocks(&msgs),
        0,
        "nil reqTriple skips restoration"
    );
}

fn assistant_types(msgs: &[Map<String, Value>]) -> Vec<String> {
    let mut out = Vec::new();
    for m in msgs {
        if obj_str(Some(m), "role") != "assistant" {
            continue;
        }
        if let Some(arr) = sub_arr(m, "content") {
            for c in arr {
                out.push(obj_str(c.as_object(), "type").to_string());
            }
        }
    }
    out
}

fn assert_types(msgs: &[Map<String, Value>], want: &[&str], label: &str) {
    let got = assistant_types(msgs);
    let want_vec: Vec<String> = want.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        got,
        want_vec,
        "{label}: assistant types = {got:?}, want {want_vec:?}; msgs={}",
        String::from_utf8_lossy(&p429_jsonutil::to_go_json_vec(&maps_to_value(msgs)))
    );
}

// Go TestConvertInputSearchResultTrailsSiblings (search_envelope_test.go:255-427)
#[test]
fn test_convert_input_search_result_trails_siblings() {
    let (use_b, res_b) = support::test_search_block_pair();
    let tri = SearchTriple::new("https://u1/", "m1", "key1");
    let enc = encode_search_envelope(Some(&tri), Some(&use_b), Some(&res_b));
    let reg = build_tool_registry(&[]); // Go buildToolRegistry(nil)

    let items = vec![
        json!({"type": "message", "role": "user", "content": "广州天气怎样"}),
        json!({"type": "reasoning", "encrypted_content": enc}),
        json!({"type": "function_call", "call_id": "call_01_x", "name": "search_tool", "arguments": "{\"query\":\"tavily search\"}"}),
        json!({"type": "function_call_output", "call_id": "call_01_x", "output": "done"}),
    ];
    let msgs = p429_translate::convert_input_to_messages(&items, &reg, Some(&tri), None)
        .expect("case 1 convert");
    assert_types(
        &msgs,
        &["server_tool_use", "tool_use", "web_search_tool_result"],
        "production #304 sibling call",
    );
    let last = msgs.last().expect("non-empty msgs");
    assert_eq!(
        obj_str(Some(last), "role"),
        "user",
        "last msg role want user: {last:?}"
    );
    let last_types = sub_arr(last, "content").expect("last content array");
    assert_eq!(last_types.len(), 1, "last msg content len want 1");
    assert_eq!(
        obj_str(last_types[0].as_object(), "type"),
        "tool_result",
        "last block want tool_result"
    );

    let items2 = items[..2].to_vec();
    let msgs = p429_translate::convert_input_to_messages(&items2, &reg, Some(&tri), None)
        .expect("case 2 convert");
    assert_types(
        &msgs,
        &["server_tool_use", "web_search_tool_result"],
        "envelope final item flushes at end",
    );

    let mut items3 = items2.clone();
    items3.push(json!({"type": "message", "role": "user", "content": "追问"}));
    let msgs = p429_translate::convert_input_to_messages(&items3, &reg, Some(&tri), None)
        .expect("case 3 convert");
    assert_types(
        &msgs,
        &["server_tool_use", "web_search_tool_result"],
        "user text closes segment",
    );
    assert_eq!(
        obj_str(Some(msgs.last().unwrap()), "role"),
        "user",
        "last hop must be user text message"
    );

    let think_enc = encode_thinking_envelope(&map_val(
        json!({"type": "thinking", "thinking": "第二步", "signature": "sig-x"}),
    ));
    let step_items = vec![
        json!({"type": "message", "role": "user", "content": "广州天气怎样"}),
        json!({"type": "reasoning", "encrypted_content": enc}),
        json!({"type": "reasoning", "encrypted_content": think_enc}),
        json!({"type": "message", "role": "assistant", "content": "多云 27 度"}),
    ];
    let msgs = p429_translate::convert_input_to_messages(&step_items, &reg, Some(&tri), None)
        .expect("step boundary convert");
    assert_types(
        &msgs,
        &[
            "thinking",
            "server_tool_use",
            "web_search_tool_result",
            "text",
        ],
        "step boundary result closes its step",
    );

    let tool_later_items = vec![
        json!({"type": "message", "role": "user", "content": "广州天气怎样"}),
        json!({"type": "reasoning", "encrypted_content": enc}),
        json!({"type": "reasoning", "encrypted_content": think_enc}),
        json!({"type": "function_call", "call_id": "call_02_y", "name": "search_tool", "arguments": "{\"query\":\"tavily search\"}"}),
        json!({"type": "function_call_output", "call_id": "call_02_y", "output": "done"}),
    ];
    let msgs = p429_translate::convert_input_to_messages(&tool_later_items, &reg, Some(&tri), None)
        .expect("later tool convert");
    assert_types(
        &msgs,
        &[
            "thinking",
            "server_tool_use",
            "tool_use",
            "web_search_tool_result",
        ],
        "later-step tool trails all results to segment end",
    );

    let twin_items = vec![
        json!({"type": "message", "role": "user", "content": "广州天气怎样"}),
        json!({"type": "reasoning", "encrypted_content": enc}),
        json!({"type": "reasoning", "encrypted_content": enc}),
        json!({"type": "message", "role": "assistant", "content": "多云 27 度"}),
    ];
    let msgs = p429_translate::convert_input_to_messages(&twin_items, &reg, Some(&tri), None)
        .expect("twin envelopes convert");
    assert_types(
        &msgs,
        &[
            "server_tool_use",
            "web_search_tool_result",
            "server_tool_use",
            "web_search_tool_result",
            "text",
        ],
        "adjacent twin envelopes keep pairs adjacent",
    );

    let text_then_tool = vec![
        json!({"type": "message", "role": "user", "content": "广州天气怎样"}),
        json!({"type": "reasoning", "encrypted_content": enc}),
        json!({"type": "message", "role": "assistant", "content": "我来搜索"}),
        json!({"type": "function_call", "call_id": "call_03_z", "name": "search_tool", "arguments": "{\"query\":\"tavily search\"}"}),
        json!({"type": "function_call_output", "call_id": "call_03_z", "output": "done"}),
    ];
    let msgs = p429_translate::convert_input_to_messages(&text_then_tool, &reg, Some(&tri), None)
        .expect("text then tool convert");
    assert_types(
        &msgs,
        &[
            "server_tool_use",
            "text",
            "tool_use",
            "web_search_tool_result",
        ],
        "result trails tool_use after same-step text",
    );

    let raw_items = vec![
        json!({"type": "message", "role": "user", "content": "广州天气怎样"}),
        json!({"type": "server_tool_use", "id": "srvtoolu_9", "name": "web_search", "input": {"query": "广州天气"}}),
        json!({"type": "web_search_tool_result", "tool_use_id": "srvtoolu_9",
            "content": [{"type": "web_search_result", "url": "https://a.cn"}]}),
        json!({"type": "function_call", "call_id": "call_04_w", "name": "search_tool", "arguments": "{\"query\":\"tavily search\"}"}),
        json!({"type": "function_call_output", "call_id": "call_04_w", "output": "done"}),
    ];
    let msgs = p429_translate::convert_input_to_messages(&raw_items, &reg, Some(&tri), None)
        .expect("raw items convert");
    assert_types(
        &msgs,
        &["server_tool_use", "tool_use", "web_search_tool_result"],
        "raw anthropic search blocks also trail tool_use",
    );
}

// Go TestAnthToRespStreamSearchEnvelope (search_envelope_test.go:428-500)
#[test]
fn test_anth_to_resp_stream_search_envelope() {
    let tri = SearchTriple::new("https://u/", "k3-256k", "key1");
    let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let cb = ti::vec_emit_cb(events.clone());
    let mut conv = ti::new_anth_to_resp_stream(Some(cb), "k3-256k", None);
    conv.triple = Some(tri.clone());
    ti::feed_sse_to_conv(&mut conv, &support::test_sse_all_blocks());

    let final_obj = conv.build_final_response();
    let output = sub_arr(&final_obj, "output").expect("output array");
    assert_eq!(
        output.len(),
        6,
        "output count = {}, want 6 (incl. search envelope item): {output:?}",
        output.len()
    );
    let mut env_item: Option<Map<String, Value>> = None;
    for it in output {
        if let Some(o) = it.as_object() {
            if obj_str(Some(o), "type") == "reasoning"
                && decode_search_envelope(obj_str(Some(o), "encrypted_content"), tri.mask())
                    .is_some()
            {
                env_item = Some(o.clone());
            }
        }
    }
    let env_item = env_item.expect("missing search envelope reasoning item");
    let env_str = obj_str(Some(&env_item), "encrypted_content");
    let (dec_tri, blocks, _ts) =
        decode_search_envelope(env_str, tri.mask()).expect("stream envelope decodes");
    assert_eq!(dec_tri.url, tri.url);
    assert_eq!(dec_tri.model, tri.model);
    assert_eq!(dec_tri.key_h, tri.key_h);
    assert!(!blocks.is_empty(), "envelope blocks non-empty");
    assert_eq!(
        obj_str(sub_obj(&blocks[0], "input"), "query"),
        "测试查询",
        "envelope server_tool_use query"
    );

    let joined = events.lock().join("");
    let env_id = obj_str(Some(&env_item), "id");
    assert!(
        env_id.starts_with("rs_")
            && env_id.len() == 27
            && env_id[3..].bytes().all(|b| b.is_ascii_hexdigit()),
        "envelope item id must be clean rs_<hex24>: {env_id}"
    );
    assert!(
        joined.contains(&format!("\"id\":\"{env_id}\"")),
        "event stream missing envelope item id {env_id}"
    );
    assert_eq!(
        joined.matches("event: response.output_item.added").count(),
        6,
        "output_item.added count must be 6 (envelope occupies its own output_index)"
    );

    // Control: no triple -> no envelope (5 items).
    let events2: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let cb2 = ti::vec_emit_cb(events2.clone());
    let mut conv2 = ti::new_anth_to_resp_stream(Some(cb2), "k3-256k", None);
    ti::feed_sse_to_conv(&mut conv2, &support::test_sse_all_blocks());
    let final2 = conv2.build_final_response();
    assert_eq!(
        sub_arr(&final2, "output").map(|a| a.len()),
        Some(5),
        "without triple output count must stay 5 (no envelope)"
    );
}

// Go TestAnthToRespStreamSearchStreamedQuery (search_envelope_test.go:501-553)
#[test]
fn test_anth_to_resp_stream_search_streamed_query() {
    let tri = SearchTriple::new("https://u/", "k3-256k", "key1");
    let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let cb = ti::vec_emit_cb(events.clone());
    let mut conv = ti::new_anth_to_resp_stream(Some(cb), "k3-256k", None);
    conv.triple = Some(tri.clone());
    ti::feed_sse_to_conv(&mut conv, &support::test_sse_streamed_query_search());

    let final_obj = conv.build_final_response();
    let output = sub_arr(&final_obj, "output").expect("output array");
    assert_eq!(
        output.len(),
        3,
        "output count = {}, want 3: {output:?}",
        output.len()
    );
    let mut call_item: Option<Map<String, Value>> = None;
    let mut env_item: Option<Map<String, Value>> = None;
    for it in output {
        if let Some(o) = it.as_object() {
            match obj_str(Some(o), "type") {
                "web_search_call" => {
                    if obj_str(sub_obj(o, "action"), "query") != "" {
                        call_item = Some(o.clone());
                    }
                }
                "reasoning" => {
                    if decode_search_envelope(obj_str(Some(o), "encrypted_content"), tri.mask())
                        .is_some()
                    {
                        env_item = Some(o.clone());
                    }
                }
                _ => {}
            }
        }
    }
    let call_item = call_item.expect("missing query-carrying web_search_call call item");
    assert_eq!(
        obj_str(sub_obj(&call_item, "action"), "query"),
        "测试查询",
        "call item query"
    );

    let env_item = env_item.expect("missing search envelope item");
    let (_t, blocks, _ts) =
        decode_search_envelope(obj_str(Some(&env_item), "encrypted_content"), tri.mask())
            .expect("streamed query envelope decodes");
    assert_eq!(
        obj_str(sub_obj(&blocks[0], "input"), "query"),
        "测试查询",
        "envelope server_tool_use has query"
    );
    assert_eq!(
        obj_str(Some(&blocks[0]), "id"),
        "srvtoolu_xyz",
        "envelope stu.id normalized to result id"
    );

    let joined = events.lock().join("");
    assert!(
        !joined.contains("function_call_arguments"),
        "search blocks must not emit function_call_arguments events"
    );
}

// Go TestStripSearchBlocksInBody (search_envelope_test.go:554-619)
#[test]
fn test_strip_search_blocks_in_body() {
    let body = r#"{"model":"m","messages":[{"role":"user","content":[{"type":"text","text":"搜下X"}]},{"role":"assistant","content":[{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search","input":{"query":"X"}},{"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[{"type":"web_search_result","url":"https://a.cn"}]}]},{"role":"user","content":[{"type":"text","text":"追问"}]}]}"#.as_bytes();
    let (nb, n, ok) = strip_search_blocks_in_body(body);
    assert!(ok, "ok = false, want true");
    assert_eq!(n, 2, "stripped block count = {n}, want 2 (stu + result)");
    let m: Value = serde_json::from_slice(&nb).expect("stripped bytes are valid JSON");
    let msgs = m
        .get("messages")
        .and_then(|v| v.as_array())
        .expect("messages array");
    assert_eq!(
        msgs.len(),
        1,
        "message count = {}, want 1 (merged): {msgs:?}",
        msgs.len()
    );
    assert_eq!(
        msgs[0].get("role").and_then(|v| v.as_str()),
        Some("user"),
        "merged role user: {m}"
    );
    assert_eq!(
        msgs[0]
            .get("content")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(2),
        "merged content 2 blocks: {m}"
    );
    let nb_str = String::from_utf8_lossy(&nb);
    assert!(
        !nb_str.contains("server_tool_use") && !nb_str.contains("web_search_tool_result"),
        "stripped body still has search blocks: {nb_str}"
    );

    let body2 = r#"{"messages":[{"role":"user","content":"搜下X"},{"role":"assistant","content":[{"type":"text","text":"搜到这些"},{"type":"server_tool_use","id":"srvtoolu_2","name":"web_search","input":{"query":"Y"}}]},{"role":"user","content":"追问"}]}"#.as_bytes();
    let (nb2, n2, ok) = strip_search_blocks_in_body(body2);
    assert!(ok, "body2 ok = false, want true");
    assert_eq!(n2, 1, "body2 stripped count = {n2}, want 1");
    let m2: Value = serde_json::from_slice(&nb2).expect("body2 valid JSON");
    let msgs2 = m2
        .get("messages")
        .and_then(|v| v.as_array())
        .expect("body2 messages array");
    assert_eq!(
        msgs2.len(),
        3,
        "body2 message count = {}, want 3 (assistant keeps text)",
        msgs2.len()
    );
    assert_eq!(
        msgs2[1]
            .get("content")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(1),
        "body2 assistant block count want 1 (only text left)"
    );

    let (nb_none, n_none, ok) =
        strip_search_blocks_in_body(br#"{"messages":[{"role":"user","content":"hi"}]}"#);
    assert!(!ok, "no search blocks -> ok=false");
    assert!(
        nb_none.is_empty() && n_none == 0,
        "ok=false returns empty nb and n=0"
    );
    let (nb_bad, n_bad, ok) = strip_search_blocks_in_body(b"{bad");
    assert!(!ok, "invalid JSON -> ok=false");
    assert!(
        nb_bad.is_empty() && n_bad == 0,
        "invalid JSON ok=false returns empty nb and n=0"
    );
}

// Go TestConvertInputSearchEnvelopeWaterLevel (search_envelope_test.go:648-712)
#[test]
fn test_convert_input_search_envelope_water_level() {
    // Per-test SearchCutoffMap replaces Go's global searchCutoff reset (parallel-safe).
    let cutoffs = ti::SearchCutoffMap::new();
    let (use_b, res_b) = support::test_search_block_pair();
    let tri = SearchTriple::new("https://u1/", "m1", "key1");
    let reg = build_tool_registry(&[]); // Go buildToolRegistry(nil)

    let items_with = |enc: &str| -> Vec<Value> {
        vec![
            json!({"type": "message", "role": "user", "content": "搜下X"}),
            json!({"type": "reasoning", "encrypted_content": enc}),
            json!({"type": "message", "role": "user", "content": "追问"}),
        ]
    };

    let now_s = ti::unix_secs_now();

    // Old envelope (2h) with no watermark restores; 1 restored moment.
    let mut replay = SearchReplayCtx {
        conv_id: "c-age".to_string(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let env_2h = ti::encode_search_envelope_with_ts(
        Some(&tri),
        Some(&use_b),
        Some(&res_b),
        now_s - 2 * 3600,
    );
    let msgs = ti::convert_input_to_messages_with_cutoff_map(
        &items_with(&env_2h),
        Some(&reg),
        Some(&tri),
        Some(&mut replay),
        Some(&cutoffs),
    )
    .expect("convert old no-watermark");
    assert_eq!(
        count_search_blocks(&msgs),
        2,
        "no-watermark old envelope restores 2 blocks"
    );
    assert_eq!(
        replay.restored.len(),
        1,
        "no-watermark old envelope records 1 restore moment"
    );

    // ts-less envelope with no watermark also restores; 0 restore moments.
    let mut replay = SearchReplayCtx {
        conv_id: "c-age".to_string(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let env_nots = ti::encode_search_envelope_with_ts(Some(&tri), Some(&use_b), Some(&res_b), 0);
    let msgs = ti::convert_input_to_messages_with_cutoff_map(
        &items_with(&env_nots),
        Some(&reg),
        Some(&tri),
        Some(&mut replay),
        Some(&cutoffs),
    )
    .expect("convert no-ts no-watermark");
    assert_eq!(
        count_search_blocks(&msgs),
        2,
        "ts-less no-watermark restores 2 blocks"
    );
    assert_eq!(
        replay.restored.len(),
        0,
        "ts-less envelope records 0 restore moments"
    );

    // Set watermark 10 min ago (second precision).
    let cut_s = ti::unix_secs_now() - 10 * 60;
    let cut = UNIX_EPOCH + Duration::from_secs(cut_s as u64);
    cutoffs.learn("c-water", cut);

    // 20 min ago -> stripped.
    let mut replay = SearchReplayCtx {
        conv_id: "c-water".to_string(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let env_20m =
        ti::encode_search_envelope_with_ts(Some(&tri), Some(&use_b), Some(&res_b), cut_s - 10 * 60);
    let msgs = ti::convert_input_to_messages_with_cutoff_map(
        &items_with(&env_20m),
        Some(&reg),
        Some(&tri),
        Some(&mut replay),
        Some(&cutoffs),
    )
    .expect("convert 20m");
    assert_eq!(
        count_search_blocks(&msgs),
        0,
        "older than watermark -> 0 blocks"
    );
    assert_eq!(
        replay.proactive_cutoff, 2,
        "older than watermark -> proactive_cutoff = 2"
    );

    // Exactly equal to watermark -> stripped.
    let mut replay = SearchReplayCtx {
        conv_id: "c-water".to_string(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let env_eq = ti::encode_search_envelope_with_ts(Some(&tri), Some(&use_b), Some(&res_b), cut_s);
    let msgs = ti::convert_input_to_messages_with_cutoff_map(
        &items_with(&env_eq),
        Some(&reg),
        Some(&tri),
        Some(&mut replay),
        Some(&cutoffs),
    )
    .expect("convert equal");
    assert_eq!(
        count_search_blocks(&msgs),
        0,
        "equal to watermark -> 0 blocks"
    );
    assert_eq!(
        replay.proactive_cutoff, 2,
        "equal to watermark -> proactive_cutoff = 2"
    );

    // ts-less with watermark -> treated as oldest, stripped.
    let mut replay = SearchReplayCtx {
        conv_id: "c-water".to_string(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let msgs = ti::convert_input_to_messages_with_cutoff_map(
        &items_with(&env_nots),
        Some(&reg),
        Some(&tri),
        Some(&mut replay),
        Some(&cutoffs),
    )
    .expect("convert ts-less with watermark");
    assert_eq!(
        count_search_blocks(&msgs),
        0,
        "ts-less with watermark -> 0 blocks"
    );
    assert_eq!(
        replay.proactive_cutoff, 2,
        "ts-less with watermark -> proactive_cutoff = 2"
    );

    // 5 min ago -> newer than 10-min watermark -> restores.
    let mut replay = SearchReplayCtx {
        conv_id: "c-water".to_string(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let env_5m = ti::encode_search_envelope_with_ts(
        Some(&tri),
        Some(&use_b),
        Some(&res_b),
        ti::unix_secs_now() - 5 * 60,
    );
    let msgs = ti::convert_input_to_messages_with_cutoff_map(
        &items_with(&env_5m),
        Some(&reg),
        Some(&tri),
        Some(&mut replay),
        Some(&cutoffs),
    )
    .expect("convert 5m");
    assert_eq!(
        count_search_blocks(&msgs),
        2,
        "newer than watermark -> 2 blocks"
    );
    assert_eq!(
        replay.restored.len(),
        1,
        "newer than watermark -> 1 restore moment"
    );
}
