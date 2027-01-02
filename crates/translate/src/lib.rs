//! `p429-translate`: faithful Rust port of Go `proxy429/internal/translate`.

mod chat;
mod chat_stream;
mod dsml;
mod native_gate;
mod native_strip;
mod off2low;
mod responses;
mod responses_stream;
mod responses_tools;
mod search_endpoint;
mod server;
mod util;

pub type Map = serde_json::Map<String, serde_json::Value>;

pub use p429_pipeline::{
    http_plain_error, write_chat_error, write_responses_error, BufferSink, ByteSink, FlightTap,
    N2LMode, NextHandler, ProxyError, ProxyRequest, ProxyResponse, RequestMeta, ResponseControl,
    SearchGuardCfg, SearchReplayCtx, SearchTriple, TranslatedKind, WriterKind,
};

pub use responses::{
    N2L_NONE, N2L_STEALTH, N2L_TRY_ON, TRANSLATED_CHAT, TRANSLATED_RESPONSES,
    TRANSLATED_RESPONSES_RAW,
};

#[derive(Debug, thiserror::Error)]
pub enum TranslateError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error(transparent)]
    Pipeline(#[from] ProxyError),
    #[error("{0}")]
    Other(String),
}

pub use responses::{SearchCutoffMap, TranslateState};

pub use chat::{chat_completions_handler, serve_chat_completions};
pub use search_endpoint::{alpha_search_handler, serve_alpha_search};
pub use server::{responses_handler, responses_router, serve_responses};

pub use responses_tools::canonicalize_tool_arguments;
pub use responses_tools::canonicalize_tool_arguments as canonicalize_args;
pub use responses_tools::custom_tool_input_from_arguments;
pub use responses_tools::custom_tool_input_from_arguments as custom_tool_input;
pub use responses_tools::sanitize_tool_use_input;
pub use responses_tools::sanitize_tool_use_input as sanitize_tool_input;
pub use responses_tools::sanitize_tool_use_input_json;
pub use responses_tools::sanitize_tool_use_input_json as sanitize_tool_input_json;
pub use responses_tools::t_reg_json as golden_reg_json;
pub use responses_tools::{
    build_tool_registry, canonical_json, canonical_json_value, t_reg_json,
    tool_call_item_from_registry, tool_call_item_id, ToolKind, ToolRegistry, ToolSpec,
};

pub use responses::{
    adaptive_thinking_is_default, anthropic_to_responses_object, anthropic_to_responses_object_opt,
    codex_effort_to_anthropic, convert_input_to_messages, convert_input_to_messages_opt,
    decode_search_envelope, decode_thinking_envelope, effective_key, effort_to_thinking_budget,
    encode_search_envelope, encode_search_envelope_at, encode_thinking_envelope,
    hold_search_query_echo_text, hold_search_query_echo_text as hold_search_echo,
    match_search_triple_for_request, new_search_triple, normalize_thinking_model_name,
    reasoning_explicitly_disabled, responses_has_web_search, responses_think_effort_raw,
    responses_think_mode, responses_to_anthropic, responses_to_anthropic_triple,
    responses_to_anthropic_triple_uncapped, responses_to_anthropic_triple_uncapped_cutoff,
    responses_tools, strip_kimi_search_preamble, strip_kimi_search_preamble as strip_kimi_preamble,
    strip_search_blocks_in_body, strip_search_query_echo,
    strip_search_query_echo as strip_search_echo, thinking_cannot_be_disabled,
    uses_adaptive_thinking, UNCAPPED_MAX_TOKENS_TARGET,
};

pub use chat::chat_to_responses;
pub use chat_stream::{AnthToChatStream, ChatTranslatingWriter};
pub use dsml::{dsml_event_json, split_dsml_text, DsmlCall, DsmlEvent, DsmlEventKind, DsmlScanner};
pub use native_gate::{
    client_reasoning_is_explicitly_off, input_has_proxy_minted_envelopes,
    responses_history_supports_thinking, should_prefer_native_responses,
};
pub use native_strip::{strip_reasoning_in_responses_json, ResponsesReasoningStripper};
pub use off2low::{
    low_thinking_budget, maybe_upgrade_off_to_low, maybe_upgrade_off_to_low_uncapped,
    ThinkingStripper,
};
pub use responses::MID_CONVERSATION_SYSTEM_NOTE;
pub use responses::{
    build_responses_usage, build_responses_usage_with_strip, encode_search_envelope_with_ts,
    predict_search_triple,
};
pub use responses::{
    demote_mid_conversation_system as demote_mid_conversation_developer_responses,
    strip_search_query_echo as strip_search_query_echo_lines,
};
pub use responses_stream::{AnthToRespStream, Mode, TranslatingWriter};
pub use search_endpoint::alpha_time_at_now;
pub use util::{
    anthropic_error_type_for_detail, error_detail_from_map, extract_upstream_error_detail,
    http_status_for_inband_error, openai_response_failed_code, sse_error_block,
    UpstreamErrorDetail,
};
pub use util::{clean_call_id, clean_chat_completion_id, clean_openai_hex_id, clean_response_id};
pub use util::{extract_upstream_error, normalize_anthropic_error_type};

pub use search_endpoint::{
    alpha_find_snippets, alpha_html_title, alpha_html_to_text, alpha_literal_url, alpha_time_at,
    alpha_utc_offset_seconds,
};

#[doc(hidden)]
pub mod test_internals {
    //! Re-exports for ported Go package-internal tests (`crates/translate/tests/*.rs`) only.
    //! Production handlers must use the typed public API and obey the downstream-invisibility red line
    //! in `CLAUDE.md` section 1 and `docs/DESIGN.md` (client model/reasoning echo, real status/error shape).

    pub use crate::{
        adaptive_thinking_is_default, alpha_find_snippets, alpha_html_title, alpha_html_to_text,
        alpha_literal_url, alpha_time_at, alpha_utc_offset_seconds, anthropic_to_responses_object,
        anthropic_to_responses_object_opt, build_tool_registry, canonical_json,
        canonical_json_value, canonicalize_args, canonicalize_tool_arguments,
        chat_completions_handler, codex_effort_to_anthropic, convert_input_to_messages,
        convert_input_to_messages_opt, custom_tool_input, custom_tool_input_from_arguments,
        decode_search_envelope, decode_thinking_envelope, effective_key, effort_to_thinking_budget,
        encode_search_envelope, encode_search_envelope_at, encode_thinking_envelope,
        hold_search_echo, hold_search_query_echo_text, http_plain_error, low_thinking_budget,
        match_search_triple_for_request, maybe_upgrade_off_to_low, new_search_triple,
        normalize_thinking_model_name, reasoning_explicitly_disabled, responses_has_web_search,
        responses_think_mode, responses_to_anthropic, responses_to_anthropic_triple,
        responses_tools, sanitize_tool_input, sanitize_tool_input_json, sanitize_tool_use_input,
        sanitize_tool_use_input_json, split_dsml_text, strip_kimi_preamble,
        strip_kimi_search_preamble, strip_search_blocks_in_body, strip_search_echo,
        strip_search_query_echo, t_reg_json, thinking_cannot_be_disabled, uses_adaptive_thinking,
        write_chat_error, write_responses_error, AnthToChatStream, ChatTranslatingWriter, DsmlCall,
        DsmlEvent, DsmlEventKind, DsmlScanner, Map, Mode, N2LMode, SearchCutoffMap,
        SearchReplayCtx, SearchTriple, ThinkingStripper, ToolKind, ToolRegistry, ToolSpec,
        TranslateError, TranslateState, TranslatingWriter,
    };

    pub use crate::chat::{
        chat_content_parts, chat_text_content, chat_to_responses, chat_tool_choice_to_responses,
        chat_tool_output,
    };
    pub use crate::chat_stream::{
        build_chat_usage, feed_anthropic_message, ChatBlockKind, ChatBlockState,
        CHAT_COMPLETION_ID_PREFIX,
    };
    pub use crate::dsml::{
        build_dsml_tool_call_item, collect_dsml_events, dsml_args, dsml_attr,
        dsml_calls_from_envelope, dsml_decode_value, dsml_event_json, dsml_looks_like_marker,
        dsml_partial_marker_index, dsml_recovery_enabled, is_dsml_marker_prefix, is_dsml_pipe,
        new_dsml_scanner, DsmlToolCallItem, DSML_CALL_EVENT, DSML_SPACE, DSML_TEXT_EVENT,
    };
    pub use crate::off2low::{rewrite_block_index, LOW_BUDGET_FLOOR};
    pub use crate::responses::{
        anthropic_search_evidence, build_responses_usage, citation_annotations,
        citations_from_search_result, convert_input_to_messages_with_cutoff, count_preamble_run,
        count_search_source_urls, demote_mid_conversation_system, drop_empty_messages,
        drop_incomplete_tool_turns, drop_tool_result_blocks, encode_search_envelope_with_ts,
        ensure_leading_user_message, hash_search_key, image_block_from_input_image,
        is_meaningful_text, is_preamble_run, map_stop_reason_to_status,
        map_tool_choice_to_anthropic, merge_citations, merge_same_role_messages, message_block_ids,
        message_has_content, predict_search_triple, push_assistant_thinking_block, push_block,
        push_media_part, push_tool_result_block, responses_fast_route_takes,
        responses_reasoning_echo, responses_system_text, responses_to_anthropic_triple_cutoff,
        search_blocks_from_responses_item, search_env_mask, strip_repeated_preamble,
        thinking_model_contains, tool_result_content_from_responses_item,
        trailing_turn_supports_thinking, trim_trailing_assistant_text, utf16_len,
        web_search_call_item, xor_search_mask, WebCitation, DEFAULT_RESPONSES_MAX_TOKENS,
        KIMI_SEARCH_PREAMBLE, MID_CONVERSATION_SYSTEM_NOTE, SEARCH_ENVELOPE_PREFIX,
        THINKING_ENVELOPE_PREFIX,
    };
    pub use crate::responses_stream::{
        feed_sse_to_conv, resp_message_item, resp_reasoning_item, resp_sse_event, AnthToRespStream,
        BlockKind, BlockState, EmitCallback, MODE_BUFFERED, MODE_SSE, MODE_UNDECIDED,
    };
    pub use crate::responses_tools::tool_call_item_id;
    pub use crate::responses_tools::{
        alternate_image_tool_result_content, append_sanitized_tool_result_value,
        clamp_base64ish_strings, clamped_string, document_block_from_input_file,
        flatten_namespace_tool_name, function_call_item, image_media_part_from_tool_part,
        is_image_mime_type, looks_like_base64_payload, normalized_image_url,
        parse_tool_arguments_object, repair_search_domain, responses_tool_name,
        sanitize_search_domains, strip_media_from_tool_value, whole_string_image_data_url,
        BASE64ISH_MIN_BYTES, CHAT_TOOL_NAME_MAX_LEN, CUSTOM_TOOL_INPUT_DESC,
        CUSTOM_TOOL_INPUT_FIELD, CUSTOM_TOOL_METADATA_HEAD, MAX_MEDIA_TRAVERSAL_DEPTH,
        TOOL_RESULT_ERROR_MARKER, TOOL_RESULT_MEDIA_MARKER, TOOL_SEARCH_PROXY_NAME,
        WHOLE_DATA_URL_MIN_BYTES,
    };
    pub use crate::search_endpoint::{
        alpha_clip, alpha_fetch_page, alpha_has_result, alpha_has_result_url, alpha_model_queries,
        alpha_search_input, alpha_time_at_now, alpha_utc_offset_seconds_pair,
        parse_alpha_search_request, run_alpha_direct_commands, run_alpha_model_search,
        AlphaClickOp, AlphaFinanceOp, AlphaFindOp, AlphaOpenOp, AlphaScreenshotOp,
        AlphaSearchCommands, AlphaSearchQuery, AlphaSearchRequest, AlphaSearchResult,
        AlphaSportsOp, AlphaTimeOp, AlphaWeatherOp, ALPHA_SEARCH_CAPTURE_MAX,
        ALPHA_SEARCH_HTTP_TIMEOUT_SECS, ALPHA_SEARCH_INSTRUCTIONS, ALPHA_SEARCH_MAX_BODY,
        ALPHA_SEARCH_PAGE_MAX, ALPHA_SEARCH_TEXT_MAX,
    };

    use serde_json::Value;
    use std::sync::Arc;
    use std::time::SystemTime;

    pub fn decode_search_envelope_opt_ts(
        s: &str,
        mask: &[u8],
    ) -> Option<(SearchTriple, Vec<Map>, Option<SystemTime>)> {
        crate::responses::decode_search_envelope_inner(s, mask)
    }

    pub fn is_go_zero_time(ts: SystemTime) -> bool {
        crate::util::is_go_zero_time(ts)
    }

    pub fn go_zero_system_time() -> SystemTime {
        crate::util::go_zero_system_time()
    }

    pub fn system_time_unix_secs(ts: SystemTime) -> i64 {
        crate::util::system_time_unix_secs(ts)
    }

    pub fn unix_secs_now() -> i64 {
        crate::util::unix_secs_now()
    }

    pub fn go_quote_str(s: &str) -> String {
        crate::util::go_quote_str(s)
    }

    pub fn parse_go_map_bytes(b: &[u8]) -> Result<Option<Map>, String> {
        crate::util::parse_go_map_bytes(b)
    }

    pub fn top_level_keys(b: &[u8]) -> Vec<String> {
        p429_jsonutil::locate_top_fields(b)
            .map(|spans| spans.into_iter().map(|s| s.name).collect())
            .unwrap_or_default()
    }

    pub fn parse_chat_chunks(body: &str) -> (Vec<Map>, bool) {
        let mut chunks = Vec::new();
        let mut done = false;
        for block in body.split("\n\n") {
            for line in block.split('\n') {
                let Some(payload) = line.strip_prefix("data: ") else {
                    continue;
                };
                if payload == "[DONE]" {
                    done = true;
                    continue;
                }
                if let Some(Value::Object(m)) = p429_jsonutil::parse_go_value(payload.as_bytes()) {
                    chunks.push(m);
                }
            }
        }
        (chunks, done)
    }

    pub fn resp_stream_events(body: &str) -> (Vec<String>, Vec<Map>) {
        let mut names = Vec::new();
        let mut datas = Vec::new();
        for block in body.split("\n\n") {
            let block = block.trim();
            if block.is_empty() || block.starts_with(':') {
                continue;
            }
            let mut name = String::new();
            let mut data_line = String::new();
            for line in block.split('\n') {
                if let Some(rest) = line.strip_prefix("event:") {
                    name = rest.trim().to_string();
                } else if let Some(rest) = line.strip_prefix("data:") {
                    data_line = rest.strip_prefix(' ').unwrap_or(rest).to_string();
                }
            }
            if data_line.is_empty() {
                continue;
            }
            if let Some(Value::Object(m)) = p429_jsonutil::parse_go_value(data_line.as_bytes()) {
                names.push(name);
                datas.push(m);
            }
        }
        (names, datas)
    }

    pub fn anth_to_resp_stream_with_fields(used: bool, sources: usize) -> AnthToRespStream {
        let mut s = AnthToRespStream::default();
        s.search_used = used;
        s.search_sources = sources;
        s
    }

    pub fn new_anth_to_resp_stream(
        emit: Option<EmitCallback>,
        model: &str,
        reg: Option<ToolRegistry>,
    ) -> AnthToRespStream {
        AnthToRespStream::new(emit, model, reg)
    }

    pub fn new_anth_to_chat_stream(
        emit: Option<EmitCallback>,
        model: &str,
        include_usage: bool,
    ) -> AnthToChatStream {
        AnthToChatStream::new(emit, model, include_usage)
    }

    pub fn make_emit_cb<F>(f: F) -> EmitCallback
    where
        F: Fn(String) + Send + Sync + 'static,
    {
        Arc::new(f)
    }

    /// Emit callback that pushes each event into a shared vector (idiomatic replacement for Go closure capturing `events []string`).
    pub fn vec_emit_cb(buf: Arc<parking_lot::Mutex<Vec<String>>>) -> EmitCallback {
        Arc::new(move |ev: String| buf.lock().push(ev))
    }

    pub fn new_translating_writer(
        client_stream: bool,
        model: &str,
        reg: Option<ToolRegistry>,
    ) -> crate::TranslatingWriter {
        crate::TranslatingWriter::new(client_stream, model, reg)
    }

    pub fn new_chat_translating_writer(
        client_stream: bool,
        include_usage: bool,
        model: &str,
    ) -> crate::ChatTranslatingWriter {
        crate::ChatTranslatingWriter::new(client_stream, include_usage, model)
    }

    pub fn new_thinking_stripper(content_type: &str) -> ThinkingStripper {
        ThinkingStripper::new(content_type)
    }

    /// Mirrors a Go struct literal `&SearchTriple{URL: url, Model: model, KeyH: key_h}` with nil `mask`.
    pub fn search_triple_literal(url: &str, model: &str, key_h: &str) -> SearchTriple {
        serde_json::from_value(serde_json::json!({"u": url, "m": model, "k": key_h}))
            .expect("valid SearchTriple literal")
    }

    /// Like `convert_input_to_messages`, additionally applying a per-test `SearchCutoffMap` watermark
    /// looked up by `replay.conv_id` (replaces Go's package-global `SearchCutoffFor` without global state).
    pub fn convert_input_to_messages_with_cutoff_map(
        items: &[Value],
        reg: Option<&ToolRegistry>,
        req_triple: Option<&SearchTriple>,
        replay: Option<&mut SearchReplayCtx>,
        cutoffs: Option<&SearchCutoffMap>,
    ) -> Result<Vec<Map>, crate::TranslateError> {
        let cutoff = match (&replay, cutoffs) {
            (Some(r), Some(m)) if !r.conv_id.is_empty() => m.cutoff_for(&r.conv_id),
            _ => None,
        };
        crate::responses::convert_input_to_messages_with_cutoff(
            items, reg, req_triple, replay, cutoff,
        )
    }

    pub const TK_FUNCTION: ToolKind = ToolKind::Function;
    pub const TK_NAMESPACE: ToolKind = ToolKind::Namespace;
    pub const TK_CUSTOM: ToolKind = ToolKind::Custom;
    pub const TK_TOOL_SEARCH: ToolKind = ToolKind::ToolSearch;
    pub const CBK_TEXT: i32 = 0;
    pub const CBK_THINKING: i32 = 1;
    pub const CBK_TOOL_USE: i32 = 2;
    pub const CBK_DROPPED: i32 = 3;
    pub const DSML_TEXT_EVENT_I32: i32 = 0;
    pub const DSML_CALL_EVENT_I32: i32 = 1;

    #[allow(non_upper_case_globals)]
    pub const N2LNone: N2LMode = N2LMode::None;
    #[allow(non_upper_case_globals)]
    pub const N2LStealth: N2LMode = N2LMode::Stealth;
    #[allow(non_upper_case_globals)]
    pub const N2LTryOn: N2LMode = N2LMode::TryOn;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_kind_discriminants_match_go_iota() {
        assert_eq!(ToolKind::Function as i32, 0);
        assert_eq!(ToolKind::Namespace as i32, 1);
        assert_eq!(ToolKind::Custom as i32, 2);
        assert_eq!(ToolKind::ToolSearch as i32, 3);
    }

    #[test]
    fn translate_error_display_has_no_prefix() {
        let e =
            TranslateError::InvalidRequest("cannot convert request: empty messages".to_string());
        assert_eq!(e.to_string(), "cannot convert request: empty messages");
        let e2 = TranslateError::Other("bad".to_string());
        assert_eq!(e2.to_string(), "bad");
    }

    #[test]
    fn compact_json_error_string_is_go_syntax_message() {
        let err = p429_jsonutil::compact_json(b"{bad").unwrap_err();
        assert!(!err.to_string().contains(" at line "), "got: {err}");
        let err2 = p429_jsonutil::compact_json(b"").unwrap_err();
        assert_eq!(err2.to_string(), "unexpected end of JSON input");
    }

    #[test]
    fn search_envelope_payload_has_go_struct_field_order() {
        let t = SearchTriple::new("https://api.kimi.com/coding/v1", "kimi-k2", "sk-key-alpha");
        let use_b = json!({"type": "server_tool_use", "id": "tool_123", "name": "web_search", "input": {"query": "rust"}})
            .as_object().unwrap().clone();
        let res_b = json!({"type": "web_search_tool_result", "tool_use_id": "srvtoolu_999", "content": [{"type": "web_search_result", "url": "https://a.example", "title": "A"}]})
            .as_object().unwrap().clone();
        let env = encode_search_envelope_at(&t, &use_b, &res_b, 1700000000);
        assert!(!env.contains("p429") && !env.contains("proxy429") && !env.contains(':'));
        let dec = decode_search_envelope(&env, t.mask()).expect("decode");
        assert_eq!(dec.0.key_h, t.key_h);
        assert_eq!(dec.1[0]["id"], "srvtoolu_999");
    }

    #[test]
    fn dsml_recovers_basic_envelope() {
        let s = "hi <｜DSML｜tool_calls><｜DSML｜invoke name=\"f\"><｜DSML｜parameter name=\"a\" string=\"false\">123</｜DSML｜parameter></｜DSML｜invoke></｜DSML｜tool_calls> bye";
        let evs = split_dsml_text(s);
        let (text, calls) = test_internals::collect_dsml_events(&evs);
        assert_eq!(text, "hi  bye");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].args["a"].as_f64(), Some(123.0));
    }
}
