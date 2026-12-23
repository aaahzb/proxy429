//! Port of `.baseline/go-src/internal/translate/none2low_test.go`.

use std::sync::Arc;

use http::header::CONTENT_TYPE;
use http::HeaderValue;
use p429_config::{allow_no_think_block4_anthropic, Config};
use p429_jsonutil::obj_str;
use p429_translate::test_internals as ti;
use p429_translate::{
    anthropic_to_responses_object_opt, responses_to_anthropic_triple, N2LMode, TranslatingWriter,
};
use parking_lot::Mutex;
use serde_json::{json, Value};

use crate::support;
use crate::{go_arr, go_i64, go_is_nil, go_obj, obj_map};

fn triple_out(
    body: &p429_translate::Map,
    think_style: &str,
    none2low: bool,
    allow_no_think: bool,
    keep_mid_dev: bool,
) -> (p429_translate::Map, N2LMode) {
    let (out, _, n2l) = responses_to_anthropic_triple(
        body,
        None,
        None,
        think_style,
        none2low,
        allow_no_think,
        keep_mid_dev,
    )
    .expect("responses_to_anthropic_triple");
    (out, n2l)
}

#[test]
fn test_none2low_upgrade_shapes() {
    let mk = |model: &str, effort: &str| {
        obj_map(json!({
            "model": model,
            "input": "hi",
            "reasoning": {"effort": effort}
        }))
    };

    let (out, n2l) = triple_out(&mk("claude-fable-5", "none"), "", true, true, false);
    assert_eq!(
        n2l,
        N2LMode::Stealth,
        "adaptive none: n2l={n2l:?}, want N2LStealth"
    );
    let th = go_obj(out.get("thinking"));
    assert!(
        obj_str(th, "type") == "adaptive"
            && obj_str(go_obj(out.get("output_config")), "effort") == "low",
        "adaptive 升级: thinking={th:?} output_config={:?}, want adaptive/low",
        out.get("output_config")
    );

    let (out, n2l) = triple_out(&mk("gpt-5-codex", "none"), "", true, true, false);
    assert_eq!(
        n2l,
        N2LMode::Stealth,
        "budget none: n2l={n2l:?}, want N2LStealth"
    );
    let th = go_obj(out.get("thinking"));
    assert!(
        obj_str(th, "type") == "enabled" && go_i64(th.and_then(|m| m.get("budget_tokens"))) == 2048,
        "budget 升级: thinking={th:?}, want enabled/2048"
    );
    assert!(
        go_is_nil(&out, "output_config"),
        "budget 路径不应有 output_config: {:?}",
        out.get("output_config")
    );

    let mut small = mk("gpt-5-codex", "none");
    small.insert("max_output_tokens".to_string(), json!(1000));
    let (out, n2l) = triple_out(&small, "", true, true, false);
    assert_eq!(
        n2l,
        N2LMode::None,
        "压顶不足下限: n2l={n2l:?}, want N2LNone（放弃升级）"
    );
    assert_eq!(
        obj_str(go_obj(out.get("thinking")), "type"),
        "disabled",
        "压顶不足下限: thinking={:?}, want disabled",
        out.get("thinking")
    );

    let (out, n2l) = triple_out(&mk("gpt-5-codex", "none"), "", false, true, false);
    assert_eq!(n2l, N2LMode::None, "开关关闭: n2l={n2l:?}, want N2LNone");
    assert_eq!(
        obj_str(go_obj(out.get("thinking")), "type"),
        "disabled",
        "开关关闭: thinking={:?}, want disabled",
        out.get("thinking")
    );

    let (out, n2l) = triple_out(&mk("gpt-5-codex", "high"), "", true, true, false);
    assert_eq!(
        n2l,
        N2LMode::None,
        "high: n2l={n2l:?}, want N2LNone（只升级关思考）"
    );
    let th = go_obj(out.get("thinking"));
    assert!(
        obj_str(th, "type") == "enabled"
            && go_i64(th.and_then(|m| m.get("budget_tokens"))) == 16000,
        "high: thinking={th:?}, want enabled/16000"
    );

    let mut with_temp = mk("gpt-5-codex", "none");
    with_temp.insert("temperature".to_string(), json!(0.5));
    let (out, n2l) = triple_out(&with_temp, "", true, true, false);
    assert!(
        n2l == N2LMode::Stealth && go_is_nil(&out, "temperature"),
        "升级流 temperature 应被丢弃: n2l={n2l:?} temperature={:?}",
        out.get("temperature")
    );
}

#[test]
fn test_none2low_upgrade_tool_continuation() {
    let mk = || {
        obj_map(json!({
            "model": "gpt-5-codex",
            "input": [
                {"type": "message", "role": "user", "content": "查天气"},
                {"type": "function_call", "call_id": "c1", "name": "get_weather", "arguments": "{\"city\":\"北京\"}"},
                {"type": "function_call_output", "call_id": "c1", "output": "晴"}
            ],
            "reasoning": {"effort": "none"}
        }))
    };

    let (out, n2l) = triple_out(&mk(), "", true, true, false);
    assert_eq!(
        n2l,
        N2LMode::Stealth,
        "工具续轮: n2l={n2l:?}, want N2LStealth"
    );
    let th = go_obj(out.get("thinking"));
    assert!(
        obj_str(th, "type") == "enabled" && go_i64(th.and_then(|m| m.get("budget_tokens"))) == 2048,
        "工具续轮升级: thinking={th:?}, want enabled/2048"
    );

    let (out, n2l) = triple_out(&mk(), "", false, true, false);
    assert!(
        n2l == N2LMode::None && go_is_nil(&out, "thinking"),
        "续轮对照: n2l={n2l:?} thinking={:?}, want N2LNone/无 thinking 字段",
        out.get("thinking")
    );
}

#[test]
fn test_none2low_try_on_invalid_history() {
    let mk = |model: &str, effort: &str| {
        obj_map(json!({
            "model": model,
            "input": [
                {"type": "message", "role": "user", "content": "查天气"},
                {"type": "function_call", "call_id": "c1", "name": "get_weather", "arguments": "{\"city\":\"北京\"}"},
                {"type": "function_call_output", "call_id": "c1", "output": "晴"}
            ],
            "reasoning": {"effort": effort},
            "temperature": 0.5
        }))
    };

    let (out, n2l) = triple_out(&mk("gpt-5-codex", "max"), "", true, true, false);
    assert_eq!(
        n2l,
        N2LMode::TryOn,
        "tryon budget: n2l={n2l:?}, want N2LTryOn"
    );
    let th = go_obj(out.get("thinking"));
    assert!(
        obj_str(th, "type") == "enabled"
            && go_i64(th.and_then(|m| m.get("budget_tokens"))) == 16000,
        "tryon budget: thinking={th:?}, want enabled/16000（16384 压顶 32000/2）"
    );
    assert!(
        go_is_nil(&out, "temperature"),
        "tryon 开了 thinking，temperature 应丢弃: {:?}",
        out.get("temperature")
    );

    let (out, n2l) = triple_out(&mk("fable", "max"), "adaptive", true, true, false);
    assert_eq!(
        n2l,
        N2LMode::TryOn,
        "tryon adaptive: n2l={n2l:?}, want N2LTryOn"
    );
    assert!(
        obj_str(go_obj(out.get("thinking")), "type") == "adaptive"
            && obj_str(go_obj(out.get("output_config")), "effort") == "max",
        "tryon adaptive: thinking={:?} output_config={:?}, want adaptive/max",
        out.get("thinking"),
        out.get("output_config")
    );

    let mut no_effort = mk("fable", "");
    no_effort.remove("reasoning");
    let (out, n2l) = triple_out(&no_effort, "adaptive", true, true, false);
    assert_eq!(
        n2l,
        N2LMode::TryOn,
        "tryon 保底: n2l={n2l:?}, want N2LTryOn"
    );
    assert!(
        obj_str(go_obj(out.get("thinking")), "type") == "adaptive"
            && obj_str(go_obj(out.get("output_config")), "effort") == "low",
        "tryon 保底: thinking={:?} output_config={:?}, want adaptive/low",
        out.get("thinking"),
        out.get("output_config")
    );

    let (out, n2l) = triple_out(&mk("fable", "max"), "adaptive", true, false, false);
    assert_eq!(n2l, N2LMode::None, "tryon 对照: n2l={n2l:?}, want N2LNone");
    assert_eq!(
        obj_str(go_obj(out.get("thinking")), "type"),
        "disabled",
        "tryon 对照: thinking={:?}, want disabled",
        out.get("thinking")
    );
}

#[test]
fn test_none2low_tool_choice_conflict() {
    let body = obj_map(json!({
        "model": "gpt-5-codex",
        "input": "hi",
        "tools": [{
            "type": "custom",
            "name": "apply_patch",
            "description": "Apply a patch",
            "format": {"type": "grammar", "syntax": "lark", "definition": "start: ..."}
        }],
        "tool_choice": "required",
        "reasoning": {"effort": "none"},
        "temperature": 0.5
    }));
    let (out, n2l) = triple_out(&body, "", true, true, false);
    assert_eq!(
        n2l,
        N2LMode::None,
        "tool_choice 冲突: n2l={n2l:?}, want N2LNone（思考已关无需剥离）"
    );
    assert_eq!(
        obj_str(go_obj(out.get("thinking")), "type"),
        "disabled",
        "tool_choice 冲突: thinking={:?}, want disabled",
        out.get("thinking")
    );
    assert!(
        go_is_nil(&out, "output_config"),
        "tool_choice 冲突: output_config 应删除: {:?}",
        out.get("output_config")
    );
    assert_eq!(
        obj_str(go_obj(out.get("tool_choice")), "type"),
        "any",
        "tool_choice 冲突: tool_choice={:?}, want any（required 映射）",
        out.get("tool_choice")
    );
    assert_eq!(
        out.get("temperature").and_then(Value::as_f64),
        Some(0.5),
        "tool_choice 冲突: temperature={:?}, want 0.5（恢复透传）",
        out.get("temperature")
    );
}

#[test]
fn test_anth_to_resp_stream_strip_thinking() {
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut conv =
        ti::new_anth_to_resp_stream(Some(ti::vec_emit_cb(events.clone())), "gpt-5-codex", None);
    conv.strip_thinking = true;
    ti::feed_sse_to_conv(&mut conv, &support::test_sse_all_blocks());

    assert!(conv.completed, "流未完成");
    let joined = events.lock().join("");
    assert!(
        !joined.contains("\"type\":\"reasoning\""),
        "剥离后不应有 reasoning 项事件"
    );
    assert!(
        !joined.contains("reasoning_summary"),
        "剥离后不应有 reasoning_summary 事件"
    );
    assert!(
        joined.contains("response.output_text.delta"),
        "正文 delta 不应受剥离影响"
    );
    let final_resp = conv.build_final_response();
    let output = go_arr(final_resp.get("output"));
    assert_eq!(
        output.len(),
        4,
        "output 数={}, want 4（思考块剥离，其余 4 块不动）",
        output.len()
    );
    for it in output {
        assert_ne!(
            obj_str(go_obj(Some(it)), "type"),
            "reasoning",
            "items 里不应有 reasoning 项: {it}"
        );
    }
    assert!(
        !joined.contains("\"output_index\":4"),
        "output_index 应连续（0..3），不应出现 4"
    );
    assert_eq!(
        go_i64(final_resp.get("usage").and_then(|u| u.get("output_tokens"))),
        9,
        "usage 应如实透传: {:?}",
        final_resp.get("usage")
    );
}

#[test]
fn test_translating_writer_strip_thinking_non_stream() {
    let mut tw = TranslatingWriter::new(false, "gpt-5-codex", None);
    tw.set_strip_thinking(true);
    tw.set_conv_strip_thinking(true);
    tw.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    tw.set_status(200);
    tw.write(support::test_sse_all_blocks().as_bytes());
    tw.finish();

    let m: serde_json::Map<String, Value> =
        serde_json::from_slice(&tw.sink().body).unwrap_or_else(|e| {
            panic!(
                "响应不是 JSON: {e}; body={}",
                String::from_utf8_lossy(&tw.sink().body)
            )
        });
    let output = go_arr(m.get("output"));
    assert_eq!(
        output.len(),
        4,
        "output 数={}, want 4（思考块剥离）",
        output.len()
    );
    for it in output {
        assert_ne!(
            obj_str(go_obj(Some(it)), "type"),
            "reasoning",
            "非流式输出不应有 reasoning 项: {it}"
        );
    }
}

#[test]
fn test_anthropic_to_responses_object_strip_thinking() {
    let msg = obj_map(json!({
        "id": "msg_t", "model": "m", "stop_reason": "end_turn",
        "content": [
            {"type": "thinking", "thinking": "想", "signature": "sig"},
            {"type": "redacted_thinking", "data": "ENC"},
            {"type": "text", "text": "正文"}
        ],
        "usage": {"input_tokens": 3, "output_tokens": 5}
    }));

    let out = anthropic_to_responses_object_opt(&msg, "m", None, None, true);
    let output = go_arr(out.get("output"));
    assert!(
        output.len() == 1 && obj_str(go_obj(output.first()), "type") == "message",
        "剥离后 output={output:?}, want 仅 message 一项"
    );
    assert_eq!(
        go_i64(out.get("usage").and_then(|u| u.get("output_tokens"))),
        5,
        "usage 应原样保留: {:?}",
        out.get("usage")
    );

    let out = anthropic_to_responses_object_opt(&msg, "m", None, None, false);
    let output = go_arr(out.get("output"));
    assert!(
        output.len() == 3
            && obj_str(go_obj(output.get(0)), "type") == "reasoning"
            && obj_str(go_obj(output.get(1)), "type") == "reasoning",
        "不剥离 output={output:?}, want reasoning×2 + message"
    );
}

#[test]
fn test_allow_no_think_block4_anthropic() {
    let mk = |model: &str, effort: &str| {
        obj_map(json!({
            "model": model,
            "input": [
                {"type": "message", "role": "user", "content": "查天气"},
                {"type": "function_call", "call_id": "c1", "name": "get_weather", "arguments": "{\"city\":\"北京\"}"},
                {"type": "function_call_output", "call_id": "c1", "output": "晴"}
            ],
            "reasoning": {"effort": effort}
        }))
    };

    let (out, n2l) = triple_out(&mk("gpt-5-codex", "max"), "", false, true, false);
    assert_eq!(
        n2l,
        N2LMode::TryOn,
        "default budget: n2l={n2l:?}, want N2LTryOn"
    );
    let th = go_obj(out.get("thinking"));
    assert!(
        obj_str(th, "type") == "enabled"
            && go_i64(th.and_then(|m| m.get("budget_tokens"))) == 16000,
        "default budget: thinking={th:?}, want enabled/16000"
    );

    let (out, n2l) = triple_out(&mk("fable", "max"), "adaptive", false, true, false);
    assert_eq!(
        n2l,
        N2LMode::TryOn,
        "default adaptive: n2l={n2l:?}, want N2LTryOn"
    );
    assert!(
        obj_str(go_obj(out.get("thinking")), "type") == "adaptive"
            && obj_str(go_obj(out.get("output_config")), "effort") == "max",
        "default adaptive: thinking={:?} output_config={:?}, want adaptive/max",
        out.get("thinking"),
        out.get("output_config")
    );

    let (out, n2l) = triple_out(&mk("fable", "max"), "adaptive", true, false, false);
    assert!(
        n2l == N2LMode::None && obj_str(go_obj(out.get("thinking")), "type") == "disabled",
        "false adaptive: n2l={n2l:?} thinking={:?}, want N2LNone/disabled",
        out.get("thinking")
    );
    let (out, n2l) = triple_out(&mk("gpt-5-codex", "max"), "", true, false, false);
    assert!(
        n2l == N2LMode::None && go_is_nil(&out, "thinking"),
        "false budget: n2l={n2l:?} thinking={:?}, want N2LNone/无 thinking 字段",
        out.get("thinking")
    );

    let (out, n2l) = triple_out(&mk("gpt-5-codex", "none"), "", true, false, false);
    assert_eq!(
        n2l,
        N2LMode::Stealth,
        "false 显式关: n2l={n2l:?}, want N2LStealth"
    );
    let th = go_obj(out.get("thinking"));
    assert!(
        obj_str(th, "type") == "enabled" && go_i64(th.and_then(|m| m.get("budget_tokens"))) == 2048,
        "false 显式关: thinking={th:?}, want enabled/2048"
    );

    let mut no_effort = mk("gpt-5-codex", "");
    no_effort.remove("reasoning");
    let (out, n2l) = triple_out(&no_effort, "", false, true, false);
    assert!(
        n2l == N2LMode::None && go_is_nil(&out, "thinking"),
        "无思考意图: n2l={n2l:?} thinking={:?}, want N2LNone/无 thinking 字段（不空跑一次）",
        out.get("thinking")
    );
}

#[test]
fn test_allow_no_think_block4_anthropic_config_default() {
    assert!(
        allow_no_think_block4_anthropic(None)
            && allow_no_think_block4_anthropic(Some(&Config::default())),
        "未设置应默认 true"
    );
    let mut c_false = Config::default();
    c_false.allow_no_think_block4_anthropic = Some(false);
    assert!(
        !allow_no_think_block4_anthropic(Some(&c_false)),
        "显式 false 应生效"
    );
    let mut c_true = Config::default();
    c_true.allow_no_think_block4_anthropic = Some(true);
    assert!(
        allow_no_think_block4_anthropic(Some(&c_true)),
        "显式 true 应生效"
    );
}
