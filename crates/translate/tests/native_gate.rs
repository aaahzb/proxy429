use p429_config::{parse_config, Config};
use p429_translate::{
    encode_search_envelope_at, encode_thinking_envelope, input_has_proxy_minted_envelopes,
    should_prefer_native_responses, SearchTriple,
};
use serde_json::{json, Map, Value};

fn cfg_from(raw: &str) -> Config {
    parse_config(raw.as_bytes())
        .unwrap_or_else(|e| panic!("parse_config failed: {e}\nraw: {raw}"))
        .0
}

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().expect("body object").clone()
}

fn prefers(cfg: &Config, model: &str, body: Value) -> bool {
    should_prefer_native_responses(cfg, model, &obj(body), "", false)
}

fn base_cfg(extra_top: &str, route_extra: &str) -> Config {
    cfg_from(&format!(
        r#"{{
            "upstream": "https://default-upstream.example.com",
            "preferNativeProtocol": true,
            "routes": [{{
                "pattern": "np-model*",
                "url": "https://anth.example.com",
                "api": "route-a-key",
                "responseAPI_URL": "https://native.example.com/v1"
                {route_extra}
            }}]
            {extra_top}
        }}"#,
        route_extra = if route_extra.is_empty() {
            String::new()
        } else {
            format!(",{route_extra}")
        },
        extra_top = if extra_top.is_empty() {
            String::new()
        } else {
            format!(",{extra_top}")
        }
    ))
}

#[test]
fn gate_requires_global_switch_and_first_match_route_response_api_url() {
    let plain = json!({"model": "np-model-a", "input": "hi"});

    let mut off = base_cfg("", "");
    off.prefer_native_protocol = false;
    assert!(!prefers(&off, "np-model-a", plain.clone()));

    let on = base_cfg("", "");
    assert!(prefers(&on, "np-model-a", plain.clone()));

    let no_native_url = cfg_from(
        r#"{"preferNativeProtocol": true, "routes": [{"pattern": "np-model*", "url": "https://a.example.com"}]}"#,
    );
    assert!(!prefers(&no_native_url, "np-model-a", plain.clone()));

    let local_empty = cfg_from(
        r#"{"preferNativeProtocol": true, "routes": [{"pattern": "np-model*", "url": "https://a.example.com", "responseAPI_URL": ""}]}"#,
    );
    assert!(!prefers(&local_empty, "np-model-a", plain.clone()));

    // First matching route governs model.
    let wide_first = cfg_from(
        r#"{
            "preferNativeProtocol": true,
            "routes": [
                {"pattern": "np-*", "url": "https://wide.example.com"},
                {"pattern": "np-model*", "url": "https://narrow.example.com", "responseAPI_URL": "https://native.example.com"}
            ]
        }"#,
    );
    assert!(!prefers(&wide_first, "np-model-a", plain.clone()));

    assert!(!should_prefer_native_responses(
        &on,
        "np-model-a",
        &obj(plain.clone()),
        "",
        true
    ));
    assert!(!prefers(&on, "", plain));
}

#[test]
fn gate_lazy_apply_inheritance_opt_out_and_no_lazy_apply() {
    let plain = json!({"model": "np-model-a", "input": "hi"});
    let la_cfg = cfg_from(
        r#"{
            "preferNativeProtocol": true,
            "upstream": "https://default-upstream.example.com",
            "lazyApply": {
                "url": "https://la-anth.example.com",
                "api": "la-key",
                "responseAPI_URL": "https://la-native.example.com/v1",
                "maxOutputToken": 99000
            },
            "routes": [{"pattern": "np-model*", "model": "up-model"}]
        }"#,
    );
    assert!(prefers(&la_cfg, "np-model-a", plain.clone()));

    // Explicit local "" opts out and blocks lazyApply inheritance.
    let explicit_empty = cfg_from(
        r#"{
            "preferNativeProtocol": true,
            "lazyApply": {"url": "https://la.example.com", "responseAPI_URL": "https://la-native.example.com/v1"},
            "routes": [{"pattern": "np-model*", "url": "https://a.example.com", "responseAPI_URL": ""}]
        }"#,
    );
    assert!(!prefers(&explicit_empty, "np-model-a", plain.clone()));

    // noLazyApply blocks lazyApply inheritance.
    let no_lazy = cfg_from(
        r#"{
            "preferNativeProtocol": true,
            "lazyApply": {"url": "https://la.example.com", "responseAPI_URL": "https://la-native.example.com/v1"},
            "routes": [{"pattern": "np-model*", "url": "https://a.example.com", "noLazyApply": true}]
        }"#,
    );
    assert!(!prefers(&no_lazy, "np-model-a", plain.clone()));

    // noLazyApply with explicit local non-empty responseAPI_URL still works.
    let no_lazy_local = cfg_from(
        r#"{
            "preferNativeProtocol": true,
            "lazyApply": {"url": "https://la.example.com", "responseAPI_URL": "https://la-native.example.com/v1"},
            "routes": [{"pattern": "np-model*", "url": "https://a.example.com", "noLazyApply": true, "responseAPI_URL": "https://local-native.example.com"}]
        }"#,
    );
    assert!(prefers(&no_lazy_local, "np-model-a", plain));
}

#[test]
fn envelope_cut_detects_all_proxy_envelopes_and_spares_openai_ciphertext() {
    let cfg = cfg_from(
        r#"{
            "preferNativeProtocol": true,
            "upstream": "https://default-upstream.example.com",
            "routes": [
                {"pattern": "np-model*", "url": "https://anth-a.example.com/v1", "api": "route-a-key", "model": "up-a", "responseAPI_URL": "https://native.example.com/v1"},
                {"pattern": "other-model", "url": "https://anth-b.example.com/v1", "api": "route-b-key", "model": "up-b"}
            ]
        }"#,
    );

    // 1. Current thinking envelope (bare base64url).
    let think_block =
        json!({"type": "thinking", "thinking": "private thought text", "signature": "sig-abc-123"})
            .as_object()
            .unwrap()
            .clone();
    let think_enc = encode_thinking_envelope(&think_block);
    assert!(!think_enc.contains("p429") && !think_enc.contains(':'));
    let hist_think = json!({
        "model": "np-model-a",
        "input": [
            {"role": "user", "content": "q1"},
            {"type": "reasoning", "summary": [], "encrypted_content": think_enc},
            {"role": "user", "content": "q2"}
        ]
    });
    assert!(input_has_proxy_minted_envelopes(
        &cfg,
        "np-model-a",
        "",
        "route-a-key",
        &obj(hist_think.clone())
    ));
    assert!(!prefers(&cfg, "np-model-a", hist_think));

    // 2. Legacy prefixed thinking envelope and redacted_thinking.
    for legacy in [
        format!("p429-ant-thinking-v1:{think_enc}"),
        encode_thinking_envelope(
            &json!({"type": "redacted_thinking", "data": "opaque-redacted-payload"})
                .as_object()
                .unwrap()
                .clone(),
        ),
    ] {
        let h = json!({
            "model": "np-model-a",
            "input": [{"type": "reasoning", "summary": [], "encrypted_content": legacy}]
        });
        assert!(
            !prefers(&cfg, "np-model-a", h),
            "legacy/redacted envelope must cut to translation"
        );
    }

    // 3. Search envelope minted under current route key.
    let use_blk = json!({"type": "server_tool_use", "id": "tool_1", "name": "web_search", "input": {"query": "rust"}})
        .as_object()
        .unwrap()
        .clone();
    let res_blk = json!({"type": "web_search_tool_result", "tool_use_id": "srvtoolu_1", "content": [{"type": "web_search_result", "url": "https://example.com", "title": "Example"}]})
        .as_object()
        .unwrap()
        .clone();
    let tri_a = SearchTriple::new("https://anth-a.example.com/v1", "up-a", "route-a-key");
    let senv_a = encode_search_envelope_at(&tri_a, &use_blk, &res_blk, 1700000123);
    let h_sa = json!({
        "model": "np-model-a",
        "input": [{"type": "reasoning", "summary": [], "encrypted_content": senv_a}]
    });
    assert!(input_has_proxy_minted_envelopes(
        &cfg,
        "np-model-a",
        "",
        "route-a-key",
        &obj(h_sa.clone())
    ));
    assert!(!prefers(&cfg, "np-model-a", h_sa));

    // 4. Search envelope minted under ANOTHER configured route's key (cross-key session history).
    let tri_b = SearchTriple::new("https://anth-b.example.com/v1", "up-b", "route-b-key");
    let senv_b = encode_search_envelope_at(&tri_b, &use_blk, &res_blk, 1700000456);
    let h_sb = json!({
        "model": "np-model-a",
        "input": [
            {"type": "reasoning", "summary": [], "encrypted_content": senv_b},
            {"type": "reasoning", "summary": [], "encrypted_content": format!("p429-ant-search-v2:{senv_b}")}
        ]
    });
    assert!(input_has_proxy_minted_envelopes(
        &cfg,
        "np-model-a",
        "",
        "route-a-key",
        &obj(h_sb.clone())
    ));
    assert!(!prefers(&cfg, "np-model-a", h_sb));

    // 5. Non-reasoning items are never inspected as envelopes; OpenAI ciphertext on reasoning is native.
    let openai_ct =
        "gAAAAABkF2x9OpaqueOpenAIciphertext_0123456789abcdefghijklmnopqrstuvwxyzABCDEFG";
    let pure_native = json!({
        "model": "np-model-a",
        "input": [
            {"type": "message", "role": "user", "encrypted_content": think_enc, "content": "hi"},
            {"type": "reasoning", "id": "rs_openai", "summary": [], "encrypted_content": openai_ct},
            {"type": "reasoning", "id": "rs_empty", "summary": []},
            {"type": "function_call", "name": "exec_command", "arguments": "{\"cmd\":\"ls\"}", "call_id": "call_1"},
            {"type": "function_call_output", "call_id": "call_1", "output": "file.txt"},
            {"type": "web_search_call", "id": "ws_1", "status": "completed"},
            {"role": "developer", "content": "stay native"}
        ]
    });
    assert!(!input_has_proxy_minted_envelopes(
        &cfg,
        "np-model-a",
        "",
        "route-a-key",
        &obj(pure_native.clone())
    ));
    assert!(prefers(&cfg, "np-model-a", pure_native));

    // New conversation with plain string input is pure native.
    assert!(prefers(
        &cfg,
        "np-model-a",
        json!({"model": "np-model-a", "input": "brand new chat"})
    ));
}

#[test]
fn gate_classifier_only_when_configured_to_take_over() {
    let cls_cfg_with_route = base_cfg(
        r#""classifier_route": {"url": "https://cls.example.com", "api": "k"}"#,
        "",
    );
    let cls_cfg_thinking_only = base_cfg(
        r#""classifier_route": {"classifier_thinking_cc": "low"}"#,
        "",
    );
    let cls_cfg_none = base_cfg("", "");

    let by_instructions = json!({
        "model": "np-model-a",
        "instructions": "You are a security monitor for tool calls. Decide...",
        "input": "do something"
    });
    assert!(!prefers(
        &cls_cfg_with_route,
        "np-model-a",
        by_instructions.clone()
    ));
    assert!(!prefers(
        &cls_cfg_thinking_only,
        "np-model-a",
        by_instructions.clone()
    ));
    // Classifier text without any classifier takeover rule does not block native.
    assert!(prefers(&cls_cfg_none, "np-model-a", by_instructions));

    let by_developer_part = json!({
        "model": "np-model-a",
        "input": [
            {"role": "user", "content": "hi"},
            {"type": "message", "role": "developer", "content": [
                {"type": "input_text", "text": "You are judging one planned coding-agent action. Return verdict..."}
            ]}
        ]
    });
    assert!(!prefers(
        &cls_cfg_with_route,
        "np-model-a",
        by_developer_part.clone()
    ));
    assert!(prefers(&cls_cfg_none, "np-model-a", by_developer_part));

    let grok_sys = json!({
        "model": "np-model-a",
        "input": [{"role": "system", "content": "You review a command that a coding agent wants to run on its user's machine. ..."}]
    });
    assert!(!prefers(
        &cls_cfg_with_route,
        "np-model-a",
        grok_sys.clone()
    ));
    assert!(prefers(&cls_cfg_none, "np-model-a", grok_sys));

    // User-role quoting does not match classifier system semantics.
    let user_quote = json!({
        "model": "np-model-a",
        "input": [{"role": "user", "content": "Why does 'You are a security monitor' trigger you?"}]
    });
    assert!(prefers(&cls_cfg_with_route, "np-model-a", user_quote));
}

#[test]
fn gate_fast_route_parity_with_translation_lane() {
    let fast_full = cfg_from(
        r#"{
            "preferNativeProtocol": true,
            "fast_route": {"url": "https://fast.example.com", "model": "fast-up-model"},
            "routes": [{"pattern": "fast_route", "url": "https://a.example.com", "responseAPI_URL": "https://native.example.com"}]
        }"#,
    );
    assert!(!prefers(
        &fast_full,
        "fast_route",
        json!({"model": "fast_route", "input": "hi"})
    ));

    // fast_route with exact reserved pattern is skipped by match_route_rule -> translation.
    let reserved_pat = cfg_from(
        r#"{
            "preferNativeProtocol": true,
            "fast_route": {"url": "https://fast.example.com"},
            "routes": [{"pattern": "fast_route", "url": "https://a.example.com", "responseAPI_URL": "https://native.example.com"}]
        }"#,
    );
    assert!(!prefers(
        &reserved_pat,
        "fast_route",
        json!({"model": "fast_route", "input": "hi"})
    ));

    // Non-reserved wildcard pattern matching model "fast_route":
    // fast_route without model does not trigger translation fast lane -> native allowed.
    let fast_no_model = cfg_from(
        r#"{
            "preferNativeProtocol": true,
            "fast_route": {"url": "https://fast.example.com"},
            "routes": [{"pattern": "fast*", "url": "https://a.example.com", "responseAPI_URL": "https://native.example.com"}]
        }"#,
    );
    assert!(prefers(
        &fast_no_model,
        "fast_route",
        json!({"model": "fast_route", "input": "hi"})
    ));
    let mut fast_with_model = fast_no_model.clone();
    if let Some(fr) = fast_with_model.fast_route.as_mut() {
        fr.model = "fast-up-model".to_string();
    }
    assert!(!prefers(
        &fast_with_model,
        "fast_route",
        json!({"model": "fast_route", "input": "hi"})
    ));

    // Ordinary speed: "fast" passes natively on native lane.
    let cfg = base_cfg("", "");
    assert!(prefers(
        &cfg,
        "np-model-a",
        json!({"model": "np-model-a", "input": "hi", "speed": "fast"})
    ));
}

#[test]
fn gate_search_and_multimodal_fallback_parity_with_main_pipeline() {
    let with_fallbacks = cfg_from(
        r#"{
            "preferNativeProtocol": true,
            "routes": [
                {"pattern": "both-fb*", "url": "https://a.example.com", "responseAPI_URL": "https://native.example.com", "no_search": true, "text_only": true},
                {"pattern": "empty-fb*", "url": "https://a.example.com", "responseAPI_URL": "https://native.example.com", "text_only": true}
            ],
            "search_fallback": {"url": "https://sf.example.com", "model": "sf-model"},
            "multimodal_fallback": {"url": "https://mf.example.com", "model": "mf-model"}
        }"#,
    );

    let search_tools = json!([{"type": "web_search"}]);
    let img_input = json!([
        {"role": "user", "content": [
            {"type": "input_text", "text": "describe"},
            {"type": "input_image", "image_url": "data:image/png;base64,iVBORw0KGgo="}
        ]}
    ]);

    // no_search + web_search + search_fallback url -> search fallback takes over -> translation.
    assert!(!prefers(
        &with_fallbacks,
        "both-fb-s",
        json!({
            "model": "both-fb-s", "input": "hi", "tools": search_tools
        })
    ));

    // text_only + image + multimodal_fallback url -> multimodal fallback takes over -> translation.
    assert!(!prefers(
        &with_fallbacks,
        "empty-fb-i",
        json!({
            "model": "empty-fb-i", "input": img_input, "tools": []
        })
    ));

    // Need both image & search with search_fallback empty: main_pipeline's `need_image && !need_search`
    // also declines multimodal takeover -> gate agrees and stays native.
    let search_fallback_empty = cfg_from(
        r#"{
            "preferNativeProtocol": true,
            "routes": [{"pattern": "both*", "url": "https://a.example.com", "responseAPI_URL": "https://native.example.com", "no_search": true, "text_only": true}],
            "search_fallback": {"url": "", "model": "sf-model"},
            "multimodal_fallback": {"url": "https://mf.example.com", "model": "mf-model"}
        }"#,
    );
    assert!(prefers(
        &search_fallback_empty,
        "both-1",
        json!({
            "model": "both-1", "input": img_input, "tools": search_tools
        })
    ));

    // Empty multimodal_fallback url -> no takeover -> native.
    let mf_empty = cfg_from(
        r#"{
            "preferNativeProtocol": true,
            "routes": [{"pattern": "empty-fb*", "url": "https://a.example.com", "responseAPI_URL": "https://native.example.com", "text_only": true}],
            "multimodal_fallback": {"url": "", "model": "mf-model"}
        }"#,
    );
    assert!(prefers(
        &mf_empty,
        "empty-fb-i",
        json!({
            "model": "empty-fb-i",
            "input": [{"role": "user", "content": [{"type": "input_image", "image_url": "https://img.example.com/x.png"}]}]
        })
    ));
    assert!(!prefers(
        &with_fallbacks,
        "empty-fb-i",
        json!({
            "model": "empty-fb-i",
            "input": [{"role": "user", "content": [{"type": "input_image", "image_url": "https://img.example.com/x.png"}]}]
        })
    ));
}

#[test]
fn gate_standalone_search_guard_and_shape_parity() {
    let guard_true = base_cfg("", r#""noBullshitOnEmptyStandaloneSearch": true"#);
    let guard_false = base_cfg("", r#""noBullshitOnEmptyStandaloneSearch": false"#);

    let standalone = json!({
        "model": "np-model-a",
        "input": "what happened in rust today",
        "tools": [{"type": "web_search"}]
    });
    assert!(!prefers(&guard_true, "np-model-a", standalone.clone()));
    assert!(prefers(&guard_false, "np-model-a", standalone));

    // Standalone via search_fallback's noBullshitOnEmptyStandaloneSearch inheritance.
    let guard_via_sf = base_cfg(
        r#""search_fallback": {"url": "https://sf.example.com", "noBullshitOnEmptyStandaloneSearch": true}"#,
        "",
    );
    assert!(!prefers(
        &guard_via_sf,
        "np-model-a",
        json!({
            "model": "np-model-a", "input": "latest news", "tools": [{"type": "web_search_preview"}]
        })
    ));

    // Marker query with mixed tools still marker_search in main_pipeline -> guard true forces translation.
    let marker_mixed_tools = json!({
        "model": "np-model-a",
        "input": [{"role": "user", "content": [{"type": "input_text", "text": "  Perform a web search for the query: rust news"}]}],
        "tools": [{"type": "web_search"}, {"type": "function", "name": "f", "parameters": {"type": "object"}}]
    });
    assert!(!prefers(
        &guard_true,
        "np-model-a",
        marker_mixed_tools.clone()
    ));
    assert!(prefers(&guard_false, "np-model-a", marker_mixed_tools));

    // Multi-turn history with web_search tool is NOT standalone search -> guard true does not force translation.
    let multi_turn = json!({
        "model": "np-model-a",
        "input": [
            {"role": "user", "content": "first question"},
            {"role": "assistant", "content": "first answer"},
            {"role": "user", "content": "follow up question"}
        ],
        "tools": [{"type": "web_search"}]
    });
    assert!(prefers(&guard_true, "np-model-a", multi_turn));

    // previous_response_id present -> is_standalone_search_request returns false in main_pipeline too.
    let prev_id = json!({
        "model": "np-model-a",
        "input": "follow up",
        "previous_response_id": "resp_prev123",
        "tools": [{"type": "web_search"}]
    });
    assert!(prefers(&guard_true, "np-model-a", prev_id));

    // Non-start-of-message substring is NOT a search subagent marker (exact trim().starts_with parity).
    let mid_marker = json!({
        "model": "np-model-a",
        "input": [{"role": "user", "content": "Please note: Perform a web search for the query instructions inside"}],
        "tools": [{"type": "web_search"}, {"type": "function", "name": "f"}]
    });
    assert!(prefers(&guard_true, "np-model-a", mid_marker));
}
