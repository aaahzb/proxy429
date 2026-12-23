//! Port of `internal/proxy/convert_allblocks_test.go`.

use crate::support::*;

/// TestCollectStreamToJSONAllBlocks (`convert_allblocks_test.go:56-122`): verifies all block types rebuild as-is:
/// thinking (delta accumulation), server_tool_use, web_search_tool_result (encrypted_content verbatim),
/// tool_use (input_json_delta assembled into an object), text, plus usage merging and model write-back.
#[tokio::test]
async fn test_collect_stream_to_json_all_blocks() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);

    let sse = test_sse_all_blocks();
    let mut reader = StreamLineReader::from_bytes(sse.clone().into_bytes());
    let head = reader.peek_head(8192).await;

    let f = rig.app.recorder.new_flight();
    f.set_models("claude-sonnet-5", "deepseek-v4-flash");

    let (ok, _last, body) =
        collect_stream_to_json(&mut reader, &head, &f, &rig.app.recorder.stats).await;
    assert!(ok, "ok=false, want true");

    let m: Value = serde_json::from_slice(&body).unwrap_or_else(|e| panic!("unmarshal: {e}"));
    assert_eq!(m["id"], "msg_9", "骨架字段错误: id={}", m["id"]);
    assert_eq!(m["role"], "assistant", "骨架字段错误: role={}", m["role"]);
    assert_eq!(
        m["model"], "claude-sonnet-5",
        "model={} want 回写 claude-sonnet-5",
        m["model"]
    );
    assert_eq!(
        m["stop_reason"], "end_turn",
        "stop_reason={} want end_turn",
        m["stop_reason"]
    );

    // Usage merge: start's input/cache_read + delta's output.
    let usage = &m["usage"];
    assert_eq!(usage["input_tokens"], json!(77), "usage 合并错误: {usage}");
    assert_eq!(
        usage["cache_read_input_tokens"],
        json!(11),
        "usage 合并错误: {usage}"
    );
    assert_eq!(usage["output_tokens"], json!(9), "usage 合并错误: {usage}");

    let content = m["content"]
        .as_array()
        .unwrap_or_else(|| panic!("content 不是数组: {}", m["content"]));
    assert_eq!(content.len(), 5, "content 块数={}, want 5", content.len());

    let b0 = &content[0];
    assert_eq!(b0["type"], "thinking", "thinking 块重建错误: {b0}");
    assert_eq!(b0["thinking"], "先想一想", "thinking 块重建错误: {b0}");
    assert_eq!(b0["signature"], "sig_abc", "thinking 块重建错误: {b0}");

    let b1 = &content[1];
    assert_eq!(
        b1["type"], "server_tool_use",
        "server_tool_use 块重建错误: {b1}"
    );
    assert_eq!(b1["id"], "call_00_x", "server_tool_use 块重建错误: {b1}");
    assert_eq!(b1["name"], "web_search", "server_tool_use 块重建错误: {b1}");

    // web_search_tool_result: encrypted_content must be preserved verbatim (replay decryption depends on it).
    let b2 = &content[2];
    let items = b2["content"]
        .as_array()
        .unwrap_or_else(|| panic!("web_search_tool_result content 不是数组: {b2}"));
    assert_eq!(items.len(), 1, "搜索结果条数={}, want 1", items.len());
    let r0 = &items[0];
    assert_eq!(
        r0["encrypted_content"], "ENC_BLOB_123",
        "web_search_result 重建错误: {r0}"
    );
    assert_eq!(
        r0["url"], "https://example.com/a",
        "web_search_result 重建错误: {r0}"
    );
    assert_eq!(r0["title"], "测试结果", "web_search_result 重建错误: {r0}");

    // tool_use: the string assembled from input_json_delta must be parsed into an object.
    let b3 = &content[3];
    assert_eq!(
        b3["input"]["city"], "北京",
        "tool_use input 重建错误: {}",
        b3["input"]
    );

    let b4 = &content[4];
    assert_eq!(b4["type"], "text", "text 块重建错误: {b4}");
    assert_eq!(b4["text"], "答案在这", "text 块重建错误: {b4}");
}
