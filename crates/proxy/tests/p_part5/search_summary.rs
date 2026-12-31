use crate::support::*;

// ---- Marker detection ----

/// TestHasSearchSubagentMarker locks the standalone-search marker detection: the marker only counts when it
/// opens the request's final user message (string or block-array content form). A conversation that quotes the
/// marker anywhere else (pasted source, an earlier turn, a tool result, the system prompt) never matches —
/// the production false positive this rule exists for flagged every later request of such a conversation.
#[test]
fn test_has_search_subagent_marker() {
    let cases: &[(&str, &str, bool)] = &[
        (
            "string content form",
            r#"{"messages":[{"role":"user","content":"Perform a web search for the query: 广州天气"}]}"#,
            true,
        ),
        (
            "block content form",
            r#"{"messages":[{"role":"user","content":[{"type":"text","text":"Perform a web search for the query: X"}]}]}"#,
            true,
        ),
        (
            "leading blank block then marker block",
            r#"{"messages":[{"role":"user","content":[{"type":"text","text":""},{"type":"text","text":"Perform a web search for the query: X"}]}]}"#,
            true,
        ),
        (
            "plain search talk without marker",
            r#"{"messages":[{"role":"user","content":"搜一下"}]}"#,
            false,
        ),
        (
            "web_search tool but no marker",
            r#"{"tools":[{"type":"web_search_20250305"}],"messages":[{"role":"user","content":"搜一下"}]}"#,
            false,
        ),
        (
            "marker quoted in pasted source",
            r#"{"messages":[{"role":"user","content":"package proxy\n\nconst searchSubagentMarker = \"Perform a web search for the query\""}]}"#,
            false,
        ),
        (
            "marker in an earlier turn",
            r#"{"messages":[{"role":"user","content":"Perform a web search for the query: X"},{"role":"assistant","content":"done"},{"role":"user","content":"继续"}]}"#,
            false,
        ),
        (
            "marker inside tool_result",
            r#"{"messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"Perform a web search for the query: X"}]}]}]}"#,
            false,
        ),
        (
            "marker in system only",
            r#"{"system":[{"type":"text","text":"Perform a web search for the query: X"}],"messages":[{"role":"user","content":"你好"}]}"#,
            false,
        ),
    ];
    for &(name, body, want) in cases {
        let got = p429_proxy::has_search_subagent_marker(body.as_bytes());
        assert_eq!(
            got, want,
            "{name}: hasSearchSubagentMarker = {got}, want {want}"
        );
    }
    // Marker letters sent as JSON escapes decode to the marker's opening but never appear as literal bytes.
    // Conservative: reads as no marker, so nothing is injected.
    let escaped =
        r#"{"messages":[{"role":"user","content":"\u0050erform a web search for the query: X"}]}"#;
    assert!(
        !p429_proxy::has_search_subagent_marker(escaped.as_bytes()),
        "escaped marker letters must read as no marker"
    );
}

/// TestSearchMarkerQuery locks query extraction: the text after the marker inside the same JSON string,
/// with the leading colon stripped; escapes are decoded; no marker means empty (the caller's default kicks in).
#[test]
fn test_search_marker_query() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "string form",
            r#"{"messages":[{"role":"user","content":"Perform a web search for the query: 广州天气"}]}"#,
            "广州天气",
        ),
        (
            "block form",
            r#"{"messages":[{"role":"user","content":[{"type":"text","text":"Perform a web search for the query: 广州天气 今天 预报"}]}]}"#,
            "广州天气 今天 预报",
        ),
        (
            "escaped chars decoded",
            r#"{"messages":[{"role":"user","content":"Perform a web search for the query: 北京\"晴\"转多云"}]}"#,
            "北京\"晴\"转多云",
        ),
        (
            "empty after marker",
            r#"{"messages":[{"role":"user","content":"Perform a web search for the query"}]}"#,
            "",
        ),
        (
            "no marker",
            r#"{"messages":[{"role":"user","content":"搜一下"}]}"#,
            "",
        ),
        (
            "history quote ignored, final message wins",
            r#"{"messages":[{"role":"user","content":"看看 \"Perform a web search for the query: 旧查询\" 这行源码"},{"role":"assistant","content":"ok"},{"role":"user","content":"Perform a web search for the query: 新查询"}]}"#,
            "新查询",
        ),
        (
            "only a history quote",
            r#"{"messages":[{"role":"user","content":"源码里写着 \"Perform a web search for the query: 旧查询\""}]}"#,
            "",
        ),
    ];
    for &(name, body, want) in cases {
        let got = p429_proxy::search_marker_query(body.as_bytes());
        assert_eq!(
            got, want,
            "{name}: searchMarkerQuery = {got:?}, want {want:?}"
        );
    }
}

// ---- Summary instruction injection ----

/// TestInjectAfterMarkerStringForm locks the byte-level surgery on string-form content: the instruction lands
/// inside the very string holding the marker, everything else preserved byte for byte.
#[test]
fn test_inject_after_marker_string_form() {
    let input = r#"{"model":"m","messages":[{"role":"user","content":"Perform a web search for the query: 广州天气"}]}"#;
    let instr = "Line1\nLine2 \"quoted\"";
    let (out, ok) = p429_proxy::inject_after_marker(input.as_bytes(), instr);
    assert!(ok, "injectAfterMarker 应成功");
    let m: Value =
        serde_json::from_slice(&out).unwrap_or_else(|e| panic!("注入后不是合法 JSON: {e}"));
    let content = m["messages"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|x| x.get("content"))
        .and_then(|c| c.as_str())
        .unwrap_or("");
    let want = format!("Perform a web search for the query: 广州天气\n\n{instr}");
    assert_eq!(content, want, "content = {content:?}, want {want:?}");
    // Byte preservation: everything before the insertion point and after the string stays untouched.
    let prefix = r#"{"model":"m","messages":[{"role":"user","content":"Perform a web search for the query: 广州天气"#;
    assert!(
        out.starts_with(prefix.as_bytes()),
        "注入点前的字节被改动: {}",
        String::from_utf8_lossy(&out)
    );
    assert!(
        out.ends_with(r#""}]}"#.as_bytes()),
        "字符串收尾后的字节被改动: {}",
        String::from_utf8_lossy(&out)
    );
}

/// TestInjectAfterMarkerBlockForm locks injection into the text block holding the marker; sibling blocks and
/// other fields (system/tools) stay byte-identical.
#[test]
fn test_inject_after_marker_block_form() {
    let input = r#"{"system":[{"type":"text","text":"sys"}],"messages":[{"role":"user","content":[{"type":"text","text":"Perform a web search for the query: X"},{"type":"text","text":"second block"}]}],"tools":[{"type":"web_search_20250305"}]}"#;
    let (out, ok) = p429_proxy::inject_after_marker(input.as_bytes(), "do the summary");
    assert!(ok, "injectAfterMarker 应成功");
    let s = String::from_utf8_lossy(&out).into_owned();
    assert!(
        s.contains(r#""text":"Perform a web search for the query: X\n\ndo the summary""#),
        "指令未注入标记所在 text 块: {s}"
    );
    assert!(
        s.contains(r#"{"type":"text","text":"second block"}"#),
        "同消息的第二个块被改动: {s}"
    );
    assert!(
        s.contains(r#""system":[{"type":"text","text":"sys"}]"#)
            && s.contains(r#""tools":[{"type":"web_search_20250305"}]"#),
        "system/tools 字段被改动: {s}"
    );
}

/// TestInjectAfterMarkerNoMarker locks the no-marker passthrough: ok=false and the body is returned untouched.
#[test]
fn test_inject_after_marker_no_marker() {
    let input = r#"{"messages":[{"role":"user","content":"搜一下"}]}"#;
    let (out, ok) = p429_proxy::inject_after_marker(input.as_bytes(), "x");
    assert!(!ok, "无标记应 ok=false");
    assert_eq!(
        out,
        input.as_bytes().to_vec(),
        "无标记时 body 不应变化: {}",
        String::from_utf8_lossy(&out)
    );
}

/// TestInjectAfterMarkerSkipsHistoryQuote locks the anchoring: with a quoted marker in an earlier turn and a
/// genuine marker opening the final user message, the instruction lands in the final user message and the
/// history quote stays byte-identical.
#[test]
fn test_inject_after_marker_skips_history_quote() {
    let input = r#"{"messages":[{"role":"user","content":"看这行：\"Perform a web search for the query: 旧查询\""},{"role":"assistant","content":"ok"},{"role":"user","content":"Perform a web search for the query: 新查询"}]}"#;
    let (out, ok) = p429_proxy::inject_after_marker(input.as_bytes(), "INSTR");
    assert!(ok, "injectAfterMarker 应成功");
    let s = String::from_utf8_lossy(&out).into_owned();
    assert!(
        s.contains(r#""Perform a web search for the query: 新查询\n\nINSTR""#),
        "指令应注入最后一条 user 消息: {s}"
    );
    assert!(
        s.contains(r#"看这行：\"Perform a web search for the query: 旧查询\""#),
        "历史里的引用被改动: {s}"
    );
    let _m: Value =
        serde_json::from_slice(&out).unwrap_or_else(|e| panic!("注入后不是合法 JSON: {e}"));
}

// ---- Thinking rewrite ----

/// TestRewriteSearchThinking locks the claudeSearchThinking mapping, convertOff2Low-style: whatever shape the
/// request carried, off stays disabled (sampling knobs kept) and low/mid/high/max always rewrite to the adaptive
/// shape (adaptive + output_config.effort; mid=medium; sampling knobs die when thinking turns on). Neither the
/// request thinking shape nor any model name is consulted, and the adaptive shape has no budget, so a tiny
/// max_tokens never blocks the rewrite.
#[test]
fn test_rewrite_search_thinking() {
    let base: &'static str = r#"{"model":"M","max_tokens":64000,"temperature":1,"top_p":0.9,"thinking":{"type":"disabled"},"output_config":{"effort":"low"},"messages":[]}"#;
    struct Case {
        name: &'static str,
        body: &'static str,
        level: &'static str,
        want_ok: bool,
        want_applied: &'static str,
        want_contains: &'static [&'static str],
        want_absent: &'static [&'static str],
    }
    let cases: &[Case] = &[
        Case {
            name: "off keeps disabled, drops output_config, keeps sampling",
            body: base,
            level: "off",
            want_ok: true,
            want_applied: "off",
            want_contains: &[
                r#""thinking":{"type":"disabled"}"#,
                r#""temperature":1"#,
                r#""top_p":0.9"#,
            ],
            want_absent: &[r#""output_config""#, r#""budget_tokens""#],
        },
        Case {
            name: "low rewrites to adaptive low",
            body: base,
            level: "low",
            want_ok: true,
            want_applied: "low",
            want_contains: &[r#""thinking":{"type":"adaptive"}"#, r#""effort":"low""#],
            want_absent: &[r#""temperature""#, r#""top_p""#, r#""budget_tokens""#],
        },
        Case {
            name: "mid maps to medium",
            body: base,
            level: "mid",
            want_ok: true,
            want_applied: "medium",
            want_contains: &[r#""effort":"medium""#],
            want_absent: &[],
        },
        Case {
            name: "high rewrites to adaptive high",
            body: base,
            level: "high",
            want_ok: true,
            want_applied: "high",
            want_contains: &[r#""effort":"high""#],
            want_absent: &[],
        },
        Case {
            name: "max rewrites to adaptive max",
            body: base,
            level: "max",
            want_ok: true,
            want_applied: "max",
            want_contains: &[r#""thinking":{"type":"adaptive"}"#, r#""effort":"max""#],
            want_absent: &[r#""budget_tokens""#, r#""temperature""#],
        },
        Case {
            name: "an enabled+budget request still gets the adaptive shape",
            body: r#"{"model":"M","max_tokens":64000,"thinking":{"type":"enabled","budget_tokens":4096},"messages":[]}"#,
            level: "max",
            want_ok: true,
            want_applied: "max",
            want_contains: &[r#""thinking":{"type":"adaptive"}"#, r#""effort":"max""#],
            want_absent: &[r#""budget_tokens""#],
        },
        Case {
            name: "an adaptive request only changes level",
            body: r#"{"model":"M","max_tokens":64000,"thinking":{"type":"adaptive"},"output_config":{"effort":"low"},"messages":[]}"#,
            level: "high",
            want_ok: true,
            want_applied: "high",
            want_contains: &[r#""thinking":{"type":"adaptive"}"#, r#""effort":"high""#],
            want_absent: &[r#""budget_tokens""#],
        },
        Case {
            name: "tiny max_tokens no longer blocks the rewrite",
            body: r#"{"model":"M","max_tokens":64,"thinking":{"type":"disabled"},"messages":[]}"#,
            level: "low",
            want_ok: true,
            want_applied: "low",
            want_contains: &[r#""thinking":{"type":"adaptive"}"#, r#""effort":"low""#],
            want_absent: &[],
        },
        Case {
            name: "empty level is a no-op",
            body: base,
            level: "",
            want_ok: false,
            want_applied: "",
            want_contains: &[],
            want_absent: &[],
        },
        Case {
            name: "unknown level is a no-op",
            body: base,
            level: "banana",
            want_ok: false,
            want_applied: "",
            want_contains: &[],
            want_absent: &[],
        },
    ];
    for tc in cases {
        let (out, applied, ok) = p429_proxy::rewrite_search_thinking(tc.body.as_bytes(), tc.level);
        assert_eq!(
            ok,
            tc.want_ok,
            "{}: ok = {ok}, want {} (out={})",
            tc.name,
            tc.want_ok,
            String::from_utf8_lossy(&out)
        );
        assert_eq!(
            applied, tc.want_applied,
            "{}: applied = {applied:?}, want {:?}",
            tc.name, tc.want_applied
        );
        if !ok {
            assert_eq!(
                out,
                tc.body.as_bytes().to_vec(),
                "{}: 放弃改写时 body 不应变化: {}",
                tc.name,
                String::from_utf8_lossy(&out)
            );
            continue;
        }
        let s = String::from_utf8_lossy(&out).into_owned();
        for &sub in tc.want_contains {
            assert!(s.contains(sub), "{}: 缺 {sub:?}: {s}", tc.name);
        }
        for &sub in tc.want_absent {
            assert!(!s.contains(sub), "{}: 不应含 {sub:?}: {s}", tc.name);
        }
        serde_json::from_slice::<Value>(&out)
            .unwrap_or_else(|e| panic!("{}: 改写后不是合法 JSON: {e}", tc.name));
    }
}

// ---- Effective-behavior resolution (new fields beat legacy) ----

/// TestResolveSearchBehavior locks the precedence table: claudeSearchSummary/claudeSearchThinking win;
/// noForce hard-disables injection even with summary_mode:true; legacy summary_mode/summary_thinking map
/// to injection-at-level / thinking-low when the new fields are absent.
#[test]
fn test_resolve_search_behavior() {
    struct Case {
        name: &'static str,
        sf: Option<SearchRoute>,
        want_inject: &'static str,
        want_think: &'static str,
    }
    let cases = vec![
        Case {
            name: "nil route",
            sf: None,
            want_inject: "",
            want_think: "",
        },
        Case {
            name: "bare route",
            sf: Some(SearchRoute::default()),
            want_inject: "",
            want_think: "",
        },
        Case {
            name: "legacy summary mode defaults to low",
            sf: Some(SearchRoute {
                summary_mode: true,
                ..Default::default()
            }),
            want_inject: "low",
            want_think: "",
        },
        Case {
            name: "legacy summary mode with level",
            sf: Some(SearchRoute {
                summary_mode: true,
                summary_level: "max".to_string(),
                ..Default::default()
            }),
            want_inject: "max",
            want_think: "",
        },
        Case {
            name: "legacy summary thinking",
            sf: Some(SearchRoute {
                summary_mode: true,
                summary_thinking: true,
                ..Default::default()
            }),
            want_inject: "low",
            want_think: "low",
        },
        Case {
            name: "legacy summary thinking without summary mode",
            sf: Some(SearchRoute {
                summary_thinking: true,
                ..Default::default()
            }),
            want_inject: "",
            want_think: "low",
        },
        Case {
            name: "forceLow",
            sf: Some(SearchRoute {
                claude_search_summary: "forceLow".to_string(),
                ..Default::default()
            }),
            want_inject: "low",
            want_think: "",
        },
        Case {
            name: "forceMid",
            sf: Some(SearchRoute {
                claude_search_summary: "forceMid".to_string(),
                ..Default::default()
            }),
            want_inject: "mid",
            want_think: "",
        },
        Case {
            name: "forceHigh",
            sf: Some(SearchRoute {
                claude_search_summary: "forceHigh".to_string(),
                ..Default::default()
            }),
            want_inject: "high",
            want_think: "",
        },
        Case {
            name: "new field beats legacy level",
            sf: Some(SearchRoute {
                claude_search_summary: "forceMid".to_string(),
                summary_mode: true,
                summary_level: "high".to_string(),
                ..Default::default()
            }),
            want_inject: "mid",
            want_think: "",
        },
        Case {
            name: "noForce suppresses summary_mode",
            sf: Some(SearchRoute {
                claude_search_summary: "noForce".to_string(),
                summary_mode: true,
                summary_level: "max".to_string(),
                ..Default::default()
            }),
            want_inject: "",
            want_think: "",
        },
        Case {
            name: "claudeSearchThinking off",
            sf: Some(SearchRoute {
                claude_search_thinking: "off".to_string(),
                ..Default::default()
            }),
            want_inject: "",
            want_think: "off",
        },
        Case {
            name: "claudeSearchThinking beats legacy summary_thinking",
            sf: Some(SearchRoute {
                claude_search_thinking: "high".to_string(),
                summary_thinking: true,
                ..Default::default()
            }),
            want_inject: "",
            want_think: "high",
        },
        Case {
            name: "both new fields",
            sf: Some(SearchRoute {
                claude_search_summary: "forceHigh".to_string(),
                claude_search_thinking: "max".to_string(),
                ..Default::default()
            }),
            want_inject: "high",
            want_think: "max",
        },
    ];
    for tc in &cases {
        let (inject, think) = p429_config::resolve_search_behavior(tc.sf.as_ref());
        assert!(
            inject == tc.want_inject && think == tc.want_think,
            "{}: resolveSearchBehavior = ({inject:?},{think:?}), want ({:?},{:?})",
            tc.name,
            tc.want_inject,
            tc.want_think
        );
    }
}

// ---- Summary prompt wording (single-request phrasing) ----

/// TestSummaryLevelConfig locks the reworded single-request instruction: phrased as an order to the searching
/// model ("After performing the web search"), one per detail level; query and Beijing-time lines carried.
#[test]
fn test_summary_level_config() {
    let cases: &[(&str, &str)] = &[
        ("low", "short plaintext summary"),
        ("", "short plaintext summary"), // Empty defaults to low
        ("mid", "medium-detail"),
        ("high", "detailed comprehensive"),
        ("HIGH", "detailed comprehensive"), // Case-insensitive
        ("max", "verbatim"),                // max: full restatement of steps/methods/code/formulas
        ("full", "verbatim"),               // full equals max
        ("unknown", "short plaintext"),     // Unknown falls back to low
    ];
    for &(level, want_key) in cases {
        let instr = p429_proxy::summary_level_config(level, "测试查询");
        assert!(
            instr.contains(want_key),
            "level={level:?} 指令缺关键词 {want_key:?}: {instr}"
        );
        assert!(
            instr.contains("After performing the web search"),
            "level={level:?} 指令应为单请求语序: {instr}"
        );
        assert!(
            instr.contains("across all search results"),
            "level={level:?} 指令应指 search results 而非第二个请求里的结果块: {instr}"
        );
        assert!(
            !instr.contains("web_search_tool_result above"),
            "level={level:?} 指令残留两步模式措辞: {instr}"
        );
        assert!(
            instr.contains("测试查询") && instr.contains("UTC+8"),
            "level={level:?} 指令缺 query 或北京时间行: {instr}"
        );
    }
    // The four level instructions should all differ
    let low = p429_proxy::summary_level_config("low", "q");
    let mid = p429_proxy::summary_level_config("mid", "q");
    let high = p429_proxy::summary_level_config("high", "q");
    let mx = p429_proxy::summary_level_config("max", "q");
    assert!(
        !(low == mid || mid == high || low == high),
        "三档指令不应相同"
    );
    assert!(mx != high, "max 指令应与 high 不同（须含完整复述要求）");
}

// ---- End-to-end: search_fallback handles a standalone search in ONE upstream request ----

/// TestSearchFallbackSummarySingleRequest locks the core refactor: legacy summary_mode injects the instruction
/// into the search request itself — ONE upstream POST, response passed through, no synthesized stream.
#[tokio::test]
async fn test_search_fallback_summary_single_request() {
    let rig = ProxyRig::new();
    let (out, bodies, route_called) = run_search_e2e(
        &rig,
        SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            summary_mode: true,
            summary_level: "mid".to_string(),
            ..Default::default()
        },
        SEARCH_SUBAGENT_REQ,
    )
    .await;
    assert!(!route_called, "不应命中原 no_search 路由上游");
    assert_eq!(
        bodies.len(),
        1,
        "单请求改造：上游应只收到 1 个 POST，实收 {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    for sub in [
        "After performing the web search",
        "medium-detail",
        "广州天气 今天 预报",
        r#""model":"kimi-for-coding""#,
    ] {
        assert!(up.contains(sub), "注入后的上游请求缺 {sub:?}: {up}");
    }
    // No thinking rewrite without configuration: the client's disabled thinking and sampling knobs survive.
    assert!(
        up.contains(r#""thinking":{"type":"disabled"}"#) && up.contains(r#""temperature":1"#),
        "未配置思考改写时原 thinking/temperature 应保留: {up}"
    );
    check_passthrough(&out);
}

/// TestSearchFallbackClaudeSearchFields locks the new fields: forceHigh injects the high-level instruction and
/// claudeSearchThinking:"low" rewrites thinking to adaptive+effort low (sampling knobs dropped); since the
/// client asked thinking off, the mock thinking block is stripped from the response it sees.
#[tokio::test]
async fn test_search_fallback_claude_search_fields() {
    let rig = ProxyRig::new();
    let (out, bodies, _route_called) = run_search_e2e(
        &rig,
        SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            claude_search_summary: "forceHigh".to_string(),
            claude_search_thinking: "low".to_string(),
            ..Default::default()
        },
        SEARCH_SUBAGENT_REQ,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "上游应只收到 1 个 POST，实收 {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    for sub in [
        "detailed comprehensive",
        r#""thinking":{"type":"adaptive"}"#,
        r#""effort":"low""#,
    ] {
        assert!(up.contains(sub), "上游请求缺 {sub:?}: {up}");
    }
    for sub in [r#""temperature""#, r#""budget_tokens""#] {
        assert!(!up.contains(sub), "开思考后不应残留 {sub:?}: {up}");
    }
    assert!(
        !out.contains("thinking_delta"),
        "客户端本来关思考：回程思考块应被剥离: {out}"
    );
    check_passthrough(&out);
}

/// TestSearchFallbackNoForce locks noForce beating summary_mode: the body goes upstream byte-identical
/// except the model rewrite.
#[tokio::test]
async fn test_search_fallback_no_force() {
    let rig = ProxyRig::new();
    let (_out, bodies, _route_called) = run_search_e2e(
        &rig,
        SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            summary_mode: true,
            summary_level: "max".to_string(),
            claude_search_summary: "noForce".to_string(),
            ..Default::default()
        },
        SEARCH_SUBAGENT_REQ,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "上游应只收到 1 个 POST，实收 {}",
        bodies.len()
    );
    let want = SEARCH_SUBAGENT_REQ
        .replacen(
            r#""model":"claude-opus-4-8""#,
            r#""model":"kimi-for-coding""#,
            1,
        )
        .replacen(r#""max_tokens":32000"#, r#""max_tokens":131072"#, 1);
    assert_eq!(
        bodies[0].as_slice(),
        want.as_bytes(),
        "noForce 时请求体除替换 model 与全局上游 max_tokens 抬升外其余逐字节不动:\n got: {}\nwant: {want}",
        String::from_utf8_lossy(&bodies[0])
    );
}

/// TestSearchFallbackNoMarkerNoInjection locks the marker gate: a web_search-carrying request without the
/// standalone-search marker still reroutes to search_fallback (capability), but no instruction is injected.
#[tokio::test]
async fn test_search_fallback_no_marker_no_injection() {
    let rig = ProxyRig::new();
    let body = r#"{"model":"claude-opus-4-8","stream":true,"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"搜一下"}]}"#;
    let (_out, bodies, route_called) = run_search_e2e(
        &rig,
        SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            summary_mode: true,
            summary_level: "mid".to_string(),
            ..Default::default()
        },
        body,
    )
    .await;
    assert!(
        !route_called,
        "带搜索工具的请求仍应分流到 search_fallback，而不是原路由"
    );
    assert_eq!(
        bodies.len(),
        1,
        "上游应只收到 1 个 POST，实收 {}",
        bodies.len()
    );
    assert!(
        !String::from_utf8_lossy(&bodies[0]).contains("After performing the web search"),
        "无标记请求不应注入摘要指令: {}",
        String::from_utf8_lossy(&bodies[0])
    );
}

/// TestSearchFallbackHistoryQuoteNoMarker locks the production false positive fixed in v2026.11.24.5: a
/// conversation that quotes the marker (a pasted source file) keeps its web_search tool and still reroutes to
/// search_fallback, but the quote must not count as a standalone search — no instruction is injected, the
/// upstream body keeps every byte except the model rewrite, and the status row carries no search badge.
#[tokio::test]
async fn test_search_fallback_history_quote_no_marker() {
    let rig = ProxyRig::new();
    let body = r#"{"model":"claude-opus-4-8","stream":true,"max_tokens":32000,"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"package proxy\n\nconst searchSubagentMarker = \"Perform a web search for the query\""},{"role":"assistant","content":"ok"},{"role":"user","content":"继续改这个检测"}]}"#;
    let (_out, bodies, route_called, recent) = run_search_e2e_full(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route-xxx".to_string(),
            model: "ark-opus".to_string(),
            no_search: true,
            ..Default::default()
        },
        Some(SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            summary_mode: true,
            summary_level: "mid".to_string(),
            ..Default::default()
        }),
        false,
        body,
        None,
    )
    .await;
    assert!(
        !route_called,
        "带搜索工具的请求仍应分流到 search_fallback，而不是原路由"
    );
    assert_eq!(
        bodies.len(),
        1,
        "上游应只收到 1 个 POST，实收 {}",
        bodies.len()
    );
    let want = body
        .replacen(
            r#""model":"claude-opus-4-8""#,
            r#""model":"kimi-for-coding""#,
            1,
        )
        .replacen(r#""max_tokens":32000"#, r#""max_tokens":131072"#, 1);
    assert_eq!(
        bodies[0].as_slice(),
        want.as_bytes(),
        "历史引用不应触发注入，除替换 model 与全局上游 max_tokens 抬升外请求体逐字节不动:\n got: {}\nwant: {want}",
        String::from_utf8_lossy(&bodies[0])
    );
    for sub in [r#""searchMarker":false"#, "\"searchPrompt\":\"\""] {
        assert!(
            recent.contains(sub),
            "recentflights 不应带搜索徽标（缺 {sub:?}）: {recent}"
        );
    }
}

/// TestSearchFallbackLegacySummaryThinking locks legacy summary_thinking:true mapping to a low-thinking rewrite.
#[tokio::test]
async fn test_search_fallback_legacy_summary_thinking() {
    let rig = ProxyRig::new();
    let (_out, bodies, _route_called) = run_search_e2e(
        &rig,
        SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            summary_thinking: true,
            ..Default::default()
        },
        SEARCH_SUBAGENT_REQ,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "上游应只收到 1 个 POST，实收 {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    assert!(
        up.contains(r#""thinking":{"type":"adaptive"}"#) && up.contains(r#""effort":"low""#),
        "legacy summary_thinking 应改写为 adaptive low: {up}"
    );
    assert!(
        !(up.contains(r#""temperature""#) || up.contains(r#""budget_tokens""#)),
        "开思考后不应残留 temperature/budget_tokens: {up}"
    );
}

// ---- Per-route claudeSearch* fields (routes[] entries) ----

/// TestRouteSearchFieldsOverrideSearchFallback locks per-field route-wins on the search_fallback path: the
/// no_search route's forceHigh/max beat search_fallback's own forceLow/low, while sf still serves the request.
#[tokio::test]
async fn test_route_search_fields_override_search_fallback() {
    let rig = ProxyRig::new();
    let body = big_max_search_req();
    let (out, bodies, route_called, recent) = run_search_e2e_full(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route-xxx".to_string(),
            model: "ark-opus".to_string(),
            no_search: true,
            claude_search_summary: "forceHigh".to_string(),
            claude_search_thinking: "max".to_string(),
            ..Default::default()
        },
        Some(SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            claude_search_summary: "forceLow".to_string(),
            claude_search_thinking: "low".to_string(),
            ..Default::default()
        }),
        false,
        &body,
        None,
    )
    .await;
    assert!(!route_called, "不应命中原 no_search 路由上游");
    assert_eq!(
        bodies.len(),
        1,
        "上游应只收到 1 个 POST，实收 {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    for sub in [
        "detailed comprehensive",
        r#""thinking":{"type":"adaptive"}"#,
        r#""effort":"max""#,
        r#""model":"kimi-for-coding""#,
    ] {
        assert!(
            up.contains(sub),
            "路由字段应逐字段压过 search_fallback（缺 {sub:?}）: {up}"
        );
    }
    assert!(
        !up.contains("short plaintext summary"),
        "sf 自己的 forceLow 不应生效: {up}"
    );
    check_passthrough(&out);
    // Status-page badges: marker hit + injection + thinking rewrite all surfaced on the recent flight.
    for sub in [
        r#""searchMarker":true"#,
        r#""searchLevel":"high""#,
        r#""thinkFrom":"off""#,
        r#""thinkTo":"max""#,
    ] {
        assert!(
            recent.contains(sub),
            "recentflights 应带搜索徽标字段（缺 {sub:?}）: {recent}"
        );
    }
}

/// TestRouteSearchFieldsPartialOverride locks per-field independence: the route's noForce kills the injection
/// while search_fallback's own claudeSearchThinking still applies (the route left thinking unset).
#[tokio::test]
async fn test_route_search_fields_partial_override() {
    let rig = ProxyRig::new();
    let (_out, bodies, _route_called, recent) = run_search_e2e_full(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route-xxx".to_string(),
            model: "ark-opus".to_string(),
            no_search: true,
            claude_search_summary: "noForce".to_string(),
            ..Default::default()
        },
        Some(SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            claude_search_summary: "forceMid".to_string(),
            claude_search_thinking: "low".to_string(),
            ..Default::default()
        }),
        false,
        SEARCH_SUBAGENT_REQ,
        None,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "上游应只收到 1 个 POST，实收 {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    assert!(
        !up.contains("After performing the web search"),
        "路由的 noForce 应压过 sf 的 forceMid（不注入）: {up}"
    );
    assert!(
        up.contains(r#""thinking":{"type":"adaptive"}"#) && up.contains(r#""effort":"low""#),
        "路由未设 thinking 时应回落 sf 的 claudeSearchThinking:low: {up}"
    );
    // Badges: noForce kills the injection (level stays empty), the thinking rewrite still shows from->to.
    for sub in [
        r#""searchMarker":true"#,
        "\"searchLevel\":\"\"",
        r#""thinkFrom":"off""#,
        r#""thinkTo":"low""#,
    ] {
        assert!(
            recent.contains(sub),
            "recentflights 徽标字段（缺 {sub:?}）: {recent}"
        );
    }
}

/// TestRouteSearchFieldsOnSearchCapableRoute locks the new standalone use: a search-capable route with no
/// enhance_search still gets injection + thinking rewrite from its own claudeSearch* fields, served by the
/// route's own upstream in one request.
#[tokio::test]
async fn test_route_search_fields_on_search_capable_route() {
    let rig = ProxyRig::new();
    let (out, bodies, _route_called, recent) = run_search_e2e_full(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "kimi-for-coding".to_string(),
            claude_search_summary: "forceMid".to_string(),
            claude_search_thinking: "low".to_string(),
            ..Default::default()
        },
        None,
        true,
        SEARCH_SUBAGENT_REQ,
        None,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "路由上游应只收到 1 个 POST，实收 {}",
        bodies.len()
    );
    let up = String::from_utf8_lossy(&bodies[0]).into_owned();
    for sub in [
        "After performing the web search",
        "medium-detail",
        r#""thinking":{"type":"adaptive"}"#,
        r#""effort":"low""#,
        r#""model":"kimi-for-coding""#,
    ] {
        assert!(
            up.contains(sub),
            "路由自身服务时其 claudeSearch* 字段应生效（缺 {sub:?}）: {up}"
        );
    }
    check_passthrough(&out);
    for sub in [
        r#""searchMarker":true"#,
        r#""searchLevel":"mid""#,
        r#""thinkFrom":"off""#,
        r#""thinkTo":"low""#,
    ] {
        assert!(
            recent.contains(sub),
            "recentflights 徽标字段（缺 {sub:?}）: {recent}"
        );
    }
}

/// TestSearchRewriteStripsThinkingForOffClient locks the convertOff2Low-style response side: the client never
/// asked for thinking (explicitly disabled here, plus the no-thinking-field variant), the rewrite turned thinking
/// on upstream (adaptive low), so the returning thinking block is stripped and the surviving blocks renumber
/// gapless — the client sees a thinking-off answer while the upstream request shows what really went out.
#[tokio::test]
async fn test_search_rewrite_strips_thinking_for_off_client() {
    let no_thinking_req = SEARCH_SUBAGENT_REQ.replacen(r#""thinking":{"type":"disabled"},"#, "", 1);
    let cases: [(&str, &str); 2] = [
        ("explicit disabled", SEARCH_SUBAGENT_REQ),
        ("no thinking field", no_thinking_req.as_str()),
    ];
    for &(name, body) in &cases {
        let rig = ProxyRig::new();
        let (out, bodies, _route_called) = run_search_e2e(
            &rig,
            SearchRoute {
                api: "sk-sf".to_string(),
                model: "kimi-for-coding".to_string(),
                claude_search_thinking: "low".to_string(),
                ..Default::default()
            },
            body,
        )
        .await;
        assert_eq!(
            bodies.len(),
            1,
            "{name}: 上游应只收到 1 个 POST，实收 {}",
            bodies.len()
        );
        assert!(
            String::from_utf8_lossy(&bodies[0]).contains(r#""effort":"low""#),
            "{name}: 上游应收到 adaptive low: {}",
            String::from_utf8_lossy(&bodies[0])
        );
        assert!(
            !(out.contains("thinking_delta") || out.contains(r#""type":"thinking""#)),
            "{name}: 没主动要思考的客户端不应看到思考块: {out}"
        );
        // The surviving first block must be renumbered to index 0 (a gapless stream; re-marshaled key order).
        assert!(
            out.contains(r#""index":0,"type":"content_block_start""#),
            "{name}: 剥离后块序号应无缝重排: {out}"
        );
        check_passthrough(&out);
    }
}

/// TestSearchRewriteKeepsThinkingForThinkingClient locks the other half of the differential: a client whose
/// request already had thinking on (adaptive high) still gets the rewrite to low upstream but keeps seeing the
/// thinking blocks — only the level changed, never the response shape the client asked for.
#[tokio::test]
async fn test_search_rewrite_keeps_thinking_for_thinking_client() {
    let rig = ProxyRig::new();
    let adaptive_req = SEARCH_SUBAGENT_REQ.replacen(
        r#""thinking":{"type":"disabled"}"#,
        r#""thinking":{"type":"adaptive"},"output_config":{"effort":"high"}"#,
        1,
    );
    let (out, bodies, _route_called, recent) = run_search_e2e_full(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route-xxx".to_string(),
            model: "ark-opus".to_string(),
            no_search: true,
            ..Default::default()
        },
        Some(SearchRoute {
            api: "sk-sf".to_string(),
            model: "kimi-for-coding".to_string(),
            claude_search_summary: "forceLow".to_string(),
            claude_search_thinking: "low".to_string(),
            ..Default::default()
        }),
        false,
        &adaptive_req,
        None,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "上游应只收到 1 个 POST，实收 {}",
        bodies.len()
    );
    assert!(
        String::from_utf8_lossy(&bodies[0]).contains(r#""effort":"low""#),
        "上游应收到改写后的 adaptive low: {}",
        String::from_utf8_lossy(&bodies[0])
    );
    assert!(
        out.contains("thinking_delta"),
        "开思考客户端应照常看到思考块（不剥离）: {out}"
    );
    for sub in [r#""thinkFrom":"high""#, r#""thinkTo":"low""#] {
        assert!(
            recent.contains(sub),
            "recentflights 徽标字段（缺 {sub:?}）: {recent}"
        );
    }
}

/// TestRouteSearchFieldsBeatEnhanceLegacy locks new-beats-legacy on the route itself: noForce suppresses the
/// enhance_search legacy injection; the body reaches the route upstream unchanged except the model rewrite.
#[tokio::test]
async fn test_route_search_fields_beat_enhance_legacy() {
    let rig = ProxyRig::new();
    let (_out, bodies, _route_called, _recent) = run_search_e2e_full(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            model: "kimi-for-coding".to_string(),
            enhance_search: Some(EnhanceSearchConfig {
                summary_level: "high".to_string(),
                ..Default::default()
            }),
            claude_search_summary: "noForce".to_string(),
            ..Default::default()
        },
        None,
        true,
        SEARCH_SUBAGENT_REQ,
        None,
    )
    .await;
    assert_eq!(
        bodies.len(),
        1,
        "路由上游应只收到 1 个 POST，实收 {}",
        bodies.len()
    );
    let want = SEARCH_SUBAGENT_REQ
        .replacen(
            r#""model":"claude-opus-4-8""#,
            r#""model":"kimi-for-coding""#,
            1,
        )
        .replacen(r#""max_tokens":32000"#, r#""max_tokens":131072"#, 1);
    assert_eq!(
        bodies[0].as_slice(),
        want.as_bytes(),
        "noForce 时请求体除替换 model 与全局上游 max_tokens 抬升外其余逐字节不动:\n got: {}\nwant: {want}",
        String::from_utf8_lossy(&bodies[0])
    );
}

/// TestValidateRouteClaudeSearchEnums locks config validation for the route-level fields: bad enums are
/// rejected naming the field, good ones pass.
#[test]
fn test_validate_route_claude_search_enums() {
    let mut bad_think = Config {
        routes: vec![RouteRule {
            pattern: "x".to_string(),
            url: "http://u".to_string(),
            claude_search_thinking: "banana".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let err = p429_config::validate_config_enums(&mut bad_think).err();
    assert!(
        err.as_ref()
            .map_or(false, |e| e.to_string().contains("claudeSearchThinking")),
        "非法 claudeSearchThinking 应报错并点名字段: {:?}",
        err
    );
    let mut bad_summary = Config {
        routes: vec![RouteRule {
            pattern: "x".to_string(),
            url: "http://u".to_string(),
            claude_search_summary: "forceMax".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let err = p429_config::validate_config_enums(&mut bad_summary).err();
    assert!(
        err.as_ref()
            .map_or(false, |e| e.to_string().contains("claudeSearchSummary")),
        "非法 claudeSearchSummary 应报错并点名字段: {:?}",
        err
    );
    let mut ok = Config {
        routes: vec![RouteRule {
            pattern: "x".to_string(),
            url: "http://u".to_string(),
            claude_search_thinking: "mid".to_string(),
            claude_search_summary: "forceHigh".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let err = p429_config::validate_config_enums(&mut ok).err();
    assert!(err.is_none(), "合法枚举不应报错: {:?}", err);
}

#[tokio::test]
async fn test_claude_search_thinking_uncaps_downstream_max_tokens_e2e() {
    let rig = ProxyRig::new();
    let tiny_search =
        SEARCH_SUBAGENT_REQ.replacen(r#""max_tokens":32000"#, r#""max_tokens":64"#, 1);
    let large_search =
        SEARCH_SUBAGENT_REQ.replacen(r#""max_tokens":32000"#, r#""max_tokens":64000"#, 1);

    let (_out, bodies, _rc, _recent) = run_search_e2e_full(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            claude_search_thinking: "max".to_string(),
            ..Default::default()
        },
        None,
        true,
        &tiny_search,
        None,
    )
    .await;
    assert_eq!(bodies.len(), 1);
    let v: Value = serde_json::from_slice(&bodies[0]).unwrap();
    assert_eq!(
        v["max_tokens"],
        json!(131072),
        "claudeSearchThinking must lift tiny max_tokens: {v}"
    );
    assert_eq!(v["output_config"]["effort"], json!("max"));

    let (_out_l, bodies_l, _, _) = run_search_e2e_full(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            claude_search_thinking: "max".to_string(),
            ..Default::default()
        },
        None,
        true,
        &large_search,
        None,
    )
    .await;
    assert_eq!(bodies_l.len(), 1);
    let vl: Value = serde_json::from_slice(&bodies_l[0]).unwrap();
    assert_eq!(
        vl["max_tokens"],
        json!(131072),
        "64000 is raised to the 131072 uncap target"
    );

    let (_out_lazy, bodies_lazy, _, _) = run_search_e2e_full(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            ..Default::default()
        },
        None,
        true,
        &tiny_search,
        Some(LazyApplyConfig {
            claude_search_thinking: "max".to_string(),
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(bodies_lazy.len(), 1);
    let vlazy: Value = serde_json::from_slice(&bodies_lazy[0]).unwrap();
    assert_eq!(
        vlazy["max_tokens"],
        json!(131072),
        "lazyApply claudeSearchThinking must also uncap"
    );

    let (_out_bad, bodies_bad, _, _) = run_search_e2e_full(
        &rig,
        RouteRule {
            pattern: "claude-opus*".to_string(),
            api: "sk-route".to_string(),
            claude_search_thinking: "banana".to_string(),
            ..Default::default()
        },
        None,
        true,
        &tiny_search,
        None,
    )
    .await;
    assert_eq!(bodies_bad.len(), 1);
    let vbad: Value = serde_json::from_slice(&bodies_bad[0]).unwrap();
    assert_eq!(
        vbad["max_tokens"],
        json!(131072),
        "hard-cap removal is unconditional and independent of thinking rewrites (thinking stays disabled when rewrite is abandoned): {vbad}"
    );
}
