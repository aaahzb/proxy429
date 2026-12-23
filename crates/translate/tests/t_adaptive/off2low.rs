//! Port of `.baseline/go-src/internal/translate/off2low_test.go`.

use p429_jsonutil::obj_str;
use p429_translate::{low_thinking_budget, maybe_upgrade_off_to_low, ThinkingStripper};

use crate::support;
use crate::{go_is_nil, parse_obj};

const STRIP_SSE_INPUT: &str = concat!(
    "event: message_start\n",
    "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":10}}}\n\n",
    "event: content_block_start\n",
    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
    "event: content_block_delta\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"hmm\"}}\n\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig\"}}\n\n",
    "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: content_block_start\n",
    "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
    "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
    "event: message_delta\n",
    "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":5}}\n\n",
    "data: {\"type\":\"message_stop\"}\n\n",
);

const DETECTION_CASES: [(&str, &str, bool); 9] = [
    (
        "无思考字段不动",
        r#"{"model":"m","max_tokens":4096,"messages":[]}"#,
        false,
    ),
    (
        "thinking enabled 不动",
        r#"{"thinking":{"type":"enabled","budget_tokens":5000},"max_tokens":8192}"#,
        false,
    ),
    (
        "adaptive 不动",
        r#"{"thinking":{"type":"adaptive"},"output_config":{"effort":"high"}}"#,
        false,
    ),
    (
        "thinking disabled 升级",
        r#"{"thinking":{"type":"disabled"},"max_tokens":8192}"#,
        true,
    ),
    (
        "effort none 升级",
        r#"{"reasoning_effort":"none","max_tokens":8192}"#,
        true,
    ),
    (
        "effort off 升级",
        r#"{"reasoning_effort":"off","max_tokens":8192}"#,
        true,
    ),
    (
        "effort disabled 升级",
        r#"{"reasoning_effort":"disabled","max_tokens":8192}"#,
        true,
    ),
    (
        "effort low 不动",
        r#"{"reasoning_effort":"low","max_tokens":8192}"#,
        false,
    ),
    (
        "thinking 在则不看 effort",
        r#"{"thinking":{"type":"enabled"},"reasoning_effort":"none","max_tokens":8192}"#,
        false,
    ),
];

const GUARD_CASES: [(&str, &str, &str); 4] = [
    (
        "budget 1500 放弃",
        r#"{"max_tokens":1500,"thinking":{"type":"disabled"}}"#,
        "deepseek-v4-flash",
    ),
    (
        "budget 64 放弃",
        r#"{"max_tokens":64,"thinking":{"type":"disabled"}}"#,
        "deepseek-v4-flash",
    ),
    (
        "adaptive 2047 放弃",
        r#"{"max_tokens":2047,"thinking":{"type":"disabled"}}"#,
        "claude-sonnet-5",
    ),
    (
        "adaptive 64 放弃",
        r#"{"max_tokens":64,"thinking":{"type":"disabled"}}"#,
        "claude-sonnet-5",
    ),
];

fn run_detection_case(name: &str, body: &str, want_up: bool) {
    let (nb, up, ab) = maybe_upgrade_off_to_low(body.as_bytes(), "deepseek-v4-flash", "");
    assert!(
        up == want_up && !ab,
        "{name}: up={up} ab={ab}, want up={want_up} ab=false"
    );
    if !up {
        assert_eq!(
            nb,
            body.as_bytes(),
            "{name}: 未升级时 body 应原样: {}",
            String::from_utf8_lossy(&nb)
        );
    }
}

fn run_guard_case(name: &str, body: &str, model: &str) {
    let (nb, up, ab) = maybe_upgrade_off_to_low(body.as_bytes(), model, "");
    assert!(
        !up && ab && nb == body.as_bytes(),
        "{name}: up={up} ab={ab} body={}; want up=false ab=true body 原样",
        String::from_utf8_lossy(&nb)
    );
}

#[test]
fn test_low_thinking_budget() {
    let (b, ok) = low_thinking_budget(0);
    assert!(
        ok && b == 2048,
        "无 max_tokens 时不压顶: got {b},{ok} want 2048,true"
    );
    let (b, ok) = low_thinking_budget(3000);
    assert!(
        ok && b == 1500,
        "应压到 max_tokens/2: got {b},{ok} want 1500,true"
    );
    let (b, ok) = low_thinking_budget(2048);
    assert!(
        ok && b == 1024,
        "2048/2=1024 恰好踩线应放行: got {b},{ok} want 1024,true"
    );
    let (_, ok) = low_thinking_budget(1500);
    assert!(!ok, "750<1024 应放弃升级");
}

#[test]
fn test_upgrade_off_to_low_shapes() {
    let (nb, up, ab) = maybe_upgrade_off_to_low(
        br#"{"model":"m","max_tokens":8192,"thinking":{"type":"disabled"}}"#,
        "deepseek-v4-flash",
        "",
    );
    assert!(up && !ab, "budget 模型应升级: up={up} ab={ab}");
    let p = parse_obj(&nb);
    let th = p
        .get("thinking")
        .and_then(|v| v.as_object())
        .expect("thinking object");
    assert!(
        obj_str(Some(th), "type") == "enabled"
            && th.get("budget_tokens").and_then(|v| v.as_f64()) == Some(2048.0),
        "thinking={th:?}, want enabled/2048"
    );
    assert_eq!(
        p.get("reasoning_effort").and_then(|v| v.as_str()),
        Some("low"),
        "reasoning_effort={:?}, want low",
        p.get("reasoning_effort")
    );
    assert!(
        !p.contains_key("output_config"),
        "budget 形态不应带 output_config: {:?}",
        p.get("output_config")
    );

    let (nb, up, _) = maybe_upgrade_off_to_low(
        br#"{"max_tokens":3000,"thinking":{"type":"disabled"}}"#,
        "deepseek-v4-flash",
        "",
    );
    assert!(up, "应升级");
    let p = parse_obj(&nb);
    let th = p
        .get("thinking")
        .and_then(|v| v.as_object())
        .expect("thinking object");
    assert_eq!(
        th.get("budget_tokens").and_then(|v| v.as_f64()),
        Some(1500.0),
        "压顶应为 1500: {th:?}"
    );

    let (nb, up, _) = maybe_upgrade_off_to_low(
        br#"{"max_tokens":8192,"thinking":{"type":"disabled"},"output_config":{"effort":"high"}}"#,
        "claude-sonnet-5",
        "",
    );
    assert!(up, "adaptive 模型应升级");
    let p = parse_obj(&nb);
    assert_eq!(
        obj_str(p.get("thinking").and_then(|v| v.as_object()), "type"),
        "adaptive",
        "thinking={:?}, want adaptive",
        p.get("thinking")
    );
    let oc = p
        .get("output_config")
        .and_then(|v| v.as_object())
        .expect("output_config object");
    assert_eq!(
        oc.get("effort").and_then(|v| v.as_str()),
        Some("low"),
        "output_config={oc:?}, want effort low"
    );
}

#[test]
fn test_upgrade_off_to_low_think_style_override() {
    let body = br#"{"max_tokens":8192,"thinking":{"type":"disabled"}}"#;

    let (nb, up, ab) = maybe_upgrade_off_to_low(body, "deepseek-v4-flash", "");
    assert!(
        up && !ab,
        "budget lookup: up={up} ab={ab}, want up=true ab=false"
    );
    let p = parse_obj(&nb);
    assert_eq!(
        obj_str(p.get("thinking").and_then(|v| v.as_object()), "type"),
        "enabled",
        "lookup shape={:?}, want enabled (budget)",
        p.get("thinking")
    );

    let (nb, up, ab) = maybe_upgrade_off_to_low(body, "deepseek-v4-flash", "adaptive");
    assert!(up && !ab, "adaptive override 应升级: up={up} ab={ab}");
    let p = parse_obj(&nb);
    let th = p.get("thinking").and_then(|v| v.as_object());
    assert_eq!(
        obj_str(th, "type"),
        "adaptive",
        "override shape={th:?}, want adaptive"
    );
    let has_budget = th.map_or(false, |m| m.contains_key("budget_tokens"));
    assert!(!has_budget, "adaptive 形态不应带 budget_tokens: {th:?}");
    assert!(
        p.get("output_config")
            .and_then(|v| v.as_object())
            .is_some_and(|oc| oc.get("effort").and_then(|v| v.as_str()) == Some("low")),
        "output_config={:?}, want effort low",
        p.get("output_config")
    );
    assert_eq!(
        p.get("reasoning_effort").and_then(|v| v.as_str()),
        Some("low"),
        "reasoning_effort={:?}, want low",
        p.get("reasoning_effort")
    );

    let (nb, up, _) = maybe_upgrade_off_to_low(body, "claude-sonnet-5", "budget");
    assert!(up, "budget override 应升级");
    let p = parse_obj(&nb);
    assert_eq!(
        obj_str(p.get("thinking").and_then(|v| v.as_object()), "type"),
        "enabled",
        "override shape={:?}, want enabled (budget)",
        p.get("thinking")
    );

    let (nb, _, _) = maybe_upgrade_off_to_low(body, "claude-sonnet-5", "auto");
    let p = parse_obj(&nb);
    assert_eq!(
        obj_str(p.get("thinking").and_then(|v| v.as_object()), "type"),
        "adaptive",
        "auto shape={:?}, want adaptive (model lookup)",
        p.get("thinking")
    );
}

#[test]
fn test_upgrade_off_to_low_detection() {
    for (name, body, want_up) in DETECTION_CASES {
        run_detection_case(name, body, want_up);
    }
}

#[test]
fn test_upgrade_off_to_low_detection_no_thinking_field() {
    let (_, body, want_up) = DETECTION_CASES[0];
    run_detection_case("无思考字段不动", body, want_up);
}

#[test]
fn test_upgrade_off_to_low_detection_thinking_enabled() {
    let (_, body, want_up) = DETECTION_CASES[1];
    run_detection_case("thinking enabled 不动", body, want_up);
}

#[test]
fn test_upgrade_off_to_low_detection_adaptive() {
    let (_, body, want_up) = DETECTION_CASES[2];
    run_detection_case("adaptive 不动", body, want_up);
}

#[test]
fn test_upgrade_off_to_low_detection_thinking_disabled() {
    let (_, body, want_up) = DETECTION_CASES[3];
    run_detection_case("thinking disabled 升级", body, want_up);
}

#[test]
fn test_upgrade_off_to_low_detection_effort_none() {
    let (_, body, want_up) = DETECTION_CASES[4];
    run_detection_case("effort none 升级", body, want_up);
}

#[test]
fn test_upgrade_off_to_low_detection_effort_off() {
    let (_, body, want_up) = DETECTION_CASES[5];
    run_detection_case("effort off 升级", body, want_up);
}

#[test]
fn test_upgrade_off_to_low_detection_effort_disabled() {
    let (_, body, want_up) = DETECTION_CASES[6];
    run_detection_case("effort disabled 升级", body, want_up);
}

#[test]
fn test_upgrade_off_to_low_detection_effort_low() {
    let (_, body, want_up) = DETECTION_CASES[7];
    run_detection_case("effort low 不动", body, want_up);
}

#[test]
fn test_upgrade_off_to_low_detection_thinking_overrides_effort() {
    let (_, body, want_up) = DETECTION_CASES[8];
    run_detection_case("thinking 在则不看 effort", body, want_up);
}

#[test]
fn test_upgrade_off_to_low_guard() {
    for (name, body, model) in GUARD_CASES {
        run_guard_case(name, body, model);
    }

    let (_, up, ab) = maybe_upgrade_off_to_low(
        br#"{"max_tokens":2048,"thinking":{"type":"disabled"}}"#,
        "deepseek-v4-flash",
        "",
    );
    assert!(up && !ab, "budget 2048 应升级: up={up} ab={ab}");
    let (_, up, ab) = maybe_upgrade_off_to_low(
        br#"{"max_tokens":2048,"thinking":{"type":"disabled"}}"#,
        "claude-sonnet-5",
        "",
    );
    assert!(up && !ab, "adaptive 2048 应升级: up={up} ab={ab}");
}

#[test]
fn test_upgrade_off_to_low_guard_budget_1500() {
    let (_, body, model) = GUARD_CASES[0];
    run_guard_case("budget 1500 放弃", body, model);
}

#[test]
fn test_upgrade_off_to_low_guard_budget_64() {
    let (_, body, model) = GUARD_CASES[1];
    run_guard_case("budget 64 放弃", body, model);
}

#[test]
fn test_upgrade_off_to_low_guard_adaptive_2047() {
    let (_, body, model) = GUARD_CASES[2];
    run_guard_case("adaptive 2047 放弃", body, model);
}

#[test]
fn test_upgrade_off_to_low_guard_adaptive_64() {
    let (_, body, model) = GUARD_CASES[3];
    run_guard_case("adaptive 64 放弃", body, model);
}

#[test]
fn test_upgrade_off_to_low_never_raises_max_tokens() {
    let (nb, up, ab) = maybe_upgrade_off_to_low(
        br#"{"model":"m","max_tokens":8192,"thinking":{"type":"disabled"}}"#,
        "deepseek-v4-flash",
        "",
    );
    assert!(up && !ab, "应升级: up={up} ab={ab}");
    let p = parse_obj(&nb);
    assert_eq!(
        p.get("max_tokens").and_then(|v| v.as_f64()),
        Some(8192.0),
        "max_tokens={:?}, want 8192 不动",
        p.get("max_tokens")
    );
    let th = p
        .get("thinking")
        .and_then(|v| v.as_object())
        .expect("thinking object");
    assert!(
        obj_str(Some(th), "type") == "enabled"
            && th.get("budget_tokens").and_then(|v| v.as_f64()) == Some(2048.0),
        "thinking={th:?}, want enabled/2048"
    );

    let (nb, up, ab) = maybe_upgrade_off_to_low(
        br#"{"max_tokens":8192,"thinking":{"type":"disabled"}}"#,
        "claude-sonnet-5",
        "",
    );
    assert!(up && !ab, "adaptive 应升级: up={up} ab={ab}");
    let p = parse_obj(&nb);
    assert_eq!(
        p.get("max_tokens").and_then(|v| v.as_f64()),
        Some(8192.0),
        "adaptive max_tokens={:?}, want 8192 不动",
        p.get("max_tokens")
    );
    assert_eq!(
        obj_str(p.get("thinking").and_then(|v| v.as_object()), "type"),
        "adaptive",
        "adaptive thinking={:?}",
        p.get("thinking")
    );
    assert_eq!(
        obj_str(p.get("output_config").and_then(|v| v.as_object()), "effort"),
        "low",
        "output_config={:?}, want effort low",
        p.get("output_config")
    );

    let (nb, up, _) = maybe_upgrade_off_to_low(
        br#"{"thinking":{"type":"disabled"}}"#,
        "deepseek-v4-flash",
        "",
    );
    assert!(up, "无 max_tokens 应升级");
    let p = parse_obj(&nb);
    assert!(
        go_is_nil(&p, "max_tokens"),
        "不应补出 max_tokens 字段: {:?}",
        p.get("max_tokens")
    );
}

#[test]
fn test_upgrade_off_to_low_key_order() {
    let body = r#"{"model":"m","max_tokens":8192,"thinking":{"type":"disabled"},"temperature":0.7,"top_p":0.9,"reasoning":{"effort":"none"}}"#;
    let (nb, up, _) = maybe_upgrade_off_to_low(body.as_bytes(), "deepseek-v4-flash", "");
    assert!(up, "应升级");
    let got = support::top_level_keys(&nb).join(",");
    assert_eq!(
        got, "model,max_tokens,thinking,reasoning_effort",
        "key 序 {got:?}, want {:?}（temperature/top_p/reasoning 删除，reasoning_effort 追加在尾）",
        "model,max_tokens,thinking,reasoning_effort"
    );
    let p = parse_obj(&nb);
    for gone in ["temperature", "top_p", "reasoning"] {
        assert!(!p.contains_key(gone), "{gone} 应删除");
    }
}

#[test]
fn test_upgrade_off_to_low_effort_only_off() {
    let body = r#"{"model":"gpt-5-codex","max_tokens":8192,"reasoning_effort":"none"}"#;
    let (nb, up, _) = maybe_upgrade_off_to_low(body.as_bytes(), "deepseek-v4-flash", "");
    assert!(up, "应升级");
    let got = support::top_level_keys(&nb).join(",");
    assert_eq!(
        got, "model,max_tokens,reasoning_effort,thinking",
        "key 序 {got:?}, want {:?}",
        "model,max_tokens,reasoning_effort,thinking"
    );
    let p = parse_obj(&nb);
    assert_eq!(
        p.get("reasoning_effort").and_then(|v| v.as_str()),
        Some("low"),
        "effort 应改为 low: {:?}",
        p.get("reasoning_effort")
    );
    assert_eq!(
        obj_str(p.get("thinking").and_then(|v| v.as_object()), "type"),
        "enabled",
        "thinking={:?}, want enabled",
        p.get("thinking")
    );
}

#[test]
fn test_stripper_sse_drop_and_renumber() {
    let mut s = ThinkingStripper::new("text/event-stream; charset=utf-8");
    let mut all = s.feed(STRIP_SSE_INPUT.as_bytes());
    all.extend_from_slice(&s.flush());
    let out = String::from_utf8_lossy(&all);
    for gone in [
        "thinking_delta",
        "signature_delta",
        "\"thinking\":\"hmm\"",
        "\"content_block\":{\"type\":\"thinking\"",
    ] {
        assert!(!out.contains(gone), "应剥离 {gone:?}: {out}");
    }
    assert!(
        out.contains("\"content_block\":{\"text\":\"\",\"type\":\"text\"},\"index\":0,\"type\":\"content_block_start\""),
        "text 块应重编号为 index 0: {out}"
    );
    for keep in [
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":10}}}",
        "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":5}}",
        "data: {\"type\":\"message_stop\"}",
    ] {
        assert!(out.contains(keep), "应原样保留 {keep:?}: {out}");
    }
    assert_eq!(s.stripped, 1, "stripped={}, want 1", s.stripped);
}

#[test]
fn test_stripper_sse_chunk_split() {
    let mut one = ThinkingStripper::new("text/event-stream");
    let mut want = one.feed(STRIP_SSE_INPUT.as_bytes());
    want.extend_from_slice(&one.flush());

    let mut two = ThinkingStripper::new("text/event-stream");
    let bytes = STRIP_SSE_INPUT.as_bytes();
    let cut = 117;
    let mut got = two.feed(&bytes[..cut]);
    got.extend_from_slice(&two.feed(&bytes[cut..]));
    got.extend_from_slice(&two.flush());
    assert_eq!(
        got, want,
        "分块喂入结果应与一次性一致:\n{got:?}\n---\n{want:?}"
    );
}

#[test]
fn test_stripper_sse_byte_exact_no_thinking() {
    let input = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\"}\n\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    let mut s = ThinkingStripper::new("text/event-stream");
    let mut out = s.feed(input.as_bytes());
    out.extend_from_slice(&s.flush());
    assert_eq!(
        out,
        input.as_bytes(),
        "无思考块应字节不动:\n{:?}\n---\n{:?}",
        String::from_utf8_lossy(&out),
        input
    );
    assert_eq!(s.stripped, 0, "stripped={}, want 0", s.stripped);
}

#[test]
fn test_stripper_sse_redacted() {
    let input = concat!(
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"redacted_thinking\",\"data\":\"xyz\"}}\n\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Read\"}}\n\n",
    );
    let mut s = ThinkingStripper::new("text/event-stream");
    let out = String::from_utf8_lossy(&s.feed(input.as_bytes())).into_owned();
    assert!(
        !out.contains("redacted_thinking") && !out.contains("xyz"),
        "redacted 块应剥离: {out}"
    );
    assert!(
        out.contains("\"index\":0,\"type\":\"content_block_start\"")
            && out.contains("\"tool_use\""),
        "tool_use 块应重编号为 index 0: {out}"
    );
}

#[test]
fn test_stripper_json() {
    let mut s = ThinkingStripper::new("application/json");
    let body = r#"{"id":"m1","content":[{"type":"thinking","thinking":"hmm","signature":"s"},{"type":"text","text":"hi"}],"usage":{"output_tokens":5}}"#;
    let feed_out = s.feed(body.as_bytes());
    assert!(
        feed_out.is_empty(),
        "JSON 模式应整段缓冲, got {:?}",
        String::from_utf8_lossy(&feed_out)
    );
    let out = s.flush();
    let p = parse_obj(&out);
    let content = p
        .get("content")
        .and_then(|v| v.as_array())
        .expect("content array");
    assert!(
        content.len() == 1
            && content[0]
                .as_object()
                .expect("content[0] object")
                .get("type")
                .and_then(|v| v.as_str())
                == Some("text"),
        "content 应只剩 text 块: {content:?}"
    );
    assert_eq!(
        p.get("usage")
            .and_then(|v| v.get("output_tokens"))
            .and_then(|v| v.as_f64()),
        Some(5.0),
        "usage 应保留: {:?}",
        p.get("usage")
    );
    assert_eq!(s.stripped, 1, "stripped={}, want 1", s.stripped);
}

#[test]
fn test_stripper_json_passthrough() {
    let mut s = ThinkingStripper::new("application/json");
    s.feed(b"not json");
    assert_eq!(s.flush(), b"not json", "坏 JSON 应原样返回");
    let mut s2 = ThinkingStripper::new("application/json");
    let body = r#"{"content":[{"type":"text","text":"hi"}]}"#;
    s2.feed(body.as_bytes());
    assert_eq!(s2.flush(), body.as_bytes(), "无思考块应原样返回: {}", body);
}
