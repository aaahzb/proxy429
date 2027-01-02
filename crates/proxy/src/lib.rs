//! `p429-proxy`: Rust port of Go `proxy429/internal/proxy`.

pub mod forward;
pub mod handler;
pub mod main_state;
pub mod native_effort;
pub mod request;
pub mod search_guard;
pub mod tray;

pub const VERSION: &str = env!("PROXY429_VERSION");

#[doc(hidden)]
pub extern crate anyhow;

pub use forward::{
    canonical_mime_header_key, collect_responses_stream_to_json,
    collect_responses_stream_to_json_with_cancel, collect_responses_stream_to_json_with_status,
    collect_stream_to_json, collect_stream_to_json_to_sink, collect_stream_to_json_with_cancel,
    collect_stream_to_json_with_status, compute_backoff, compute_backoff_ns, compute_backoff_ra,
    compute_backoff_with, copy_headers, deterministic4xx, deterministic_4xx,
    deterministic_4xx_codes, deterministic_4xx_with, first_line, forward_collect, forward_to_sink,
    head_has_error, keepalive_headers, peek_error_head_cancellable, peek_head,
    peek_head_cancellable, peek_head_from_bytes, peek_head_from_slice, read_line_cancellable,
    should_retry, should_retry_with, sleep_with_ping, sse_error_body, sse_error_body_with_code_for,
    sse_error_body_with_type, sse_error_body_with_type_for, sse_ping_bytes, start_sse_keepalive_to,
    truncate, truncate_str, unix_nanos_now, unix_secs_now, write_sse_error_body_to,
    write_sse_error_to, write_sse_ping_to, write_sse_upstream_error_to, ForwardCollectResult,
    ForwardOpts, ForwardProcessor, StreamLineReader, COUNT_TOKENS_PATH,
};
pub use handler::{
    main_next_handler, main_pipeline, main_router, proxy_entry, ClientWatchStream, FlightFinalizer,
};
pub use main_state::{
    clear_stats, clear_stats_window, clear_stats_with_cfg, console_addr, count_traffic_chunks,
    fatal_startup_error, load_startup_config, notify_tray_cfg_changed, parse_cli_args,
    reload_config, resolve_program_ui_lang, run_from_args, start_server, switch_config,
    wrap_counting_byte_stream, AppState, AppStateOptions, CliFlags, ServerGuard, ServerHandle,
    UpstreamClient, UpstreamError, UpstreamResponse, MAX_BODY,
};
pub use request::{
    apply_classifier_edits, classifier_system_matches, classifier_tag, classifier_tag_i32,
    classifier_thinking_shape, detect_classifier, disable_thinking_in_body,
    echo_max_output_tokens_in_json_object, echo_max_output_tokens_in_sse_line, extract_conv_id,
    extract_model, extract_think_mode, final_user_message_content, first_system_item_text,
    force_adaptive_effort, force_responses_reasoning_effort, force_stream_true, get_bool_field,
    get_string_field, has_image, has_search_subagent_marker, has_web_search, inject_after_marker,
    inject_summary_into_responses_body, is_compaction_request, is_compaction_request_for_body,
    is_deepseek_harness_ua, is_fast_request, is_fast_request_req, is_legacy_title_refresh_request,
    is_standalone_search_request, is_title_refresh_request, last_user_message_text,
    lift_anthropic_max_tokens_target, locate_model, locate_response_model,
    maybe_rewrite_classifier, maybe_rewrite_classifier_with_client_effort, message_text,
    next_anthropic_max_tokens_fallback, next_responses_reasoning_fallback,
    next_responses_reasoning_fallback_mode, remove_speed_field, replace_model_value,
    replace_request_model_value, responses_api_path, responses_reasoning_effort_word,
    responses_reasoning_label, restore_reasoning_in_json_object, restore_reasoning_in_sse_line,
    restore_title_tools, restore_title_tools_rec, rewrite_nonstream_response_model,
    rewrite_response_model, rewrite_search_thinking, search_marker_query,
    strip_responses_max_output_tokens, summary_level_config, summary_level_config_at,
    top_max_output_tokens_value, top_max_tokens_value, top_reasoning_value, wire_effort,
};
pub use search_guard::{
    content_blocks_only_empty_search_results, is_empty_search_result_start_line,
    only_empty_search_message_json, only_empty_search_results, synthesize_search_guard_json,
    synthesize_search_guard_sse, SearchGuardUsage, SearchGuardWriter, SEARCH_GUARD_FIXED_TEXT,
};
pub use tray::{
    build_tray_menu_spec, compute_tray_poll_snapshot, config_menu_item_id, kick_tray, logs_label,
    make_status_icon, make_status_icon_format, open_log_viewer, open_url,
    parse_config_menu_item_id, poll_tray_decision, quit_label, refresh_list_label, rgba_to_ico,
    rgba_to_png, should_update_tray, status_circle_pixels, status_rgb_for_state, switch_cfg_label,
    tray_info, tray_state, tray_stats_observer_for, tray_text, tray_tip, TrayColor,
    TrayMenuItemSpec, TrayMenuSpec, TrayPollSnapshot, TrayState, MENU_ID_CONFIG_PREFIX,
    MENU_ID_LOGS, MENU_ID_QUIT, MENU_ID_REFRESH, MENU_ID_SWITCH_CFG,
};

#[doc(hidden)]
pub mod test_internals {
    //! Internal helpers and Go-name adapters for ported integration tests and golden suites ONLY.
    //! NOT a production API: compatibility adapters here (such as `writeSSEError`, a bare-message
    //! fallback that infers `rate_limit_error` for 429/rate-limit text and otherwise falls back to
    //! `overloaded_error`) are called ONLY by tests. Production retry/error paths MUST use
    //! `sse_error_body_with_type_for` via `handler`'s `write_typed_sse_error` (preserving real
    //! upstream error types) and the downstream-invisibility rules in `CLAUDE.md` section 1 and
    //! `docs/DESIGN.md`. Never wire `test_internals` helpers back into `handler.rs` / `main_pipeline`.

    pub use crate::forward::*;
    pub use crate::handler::*;
    pub use crate::main_state::*;
    pub use crate::request::*;
    pub use crate::search_guard::*;
    pub use crate::tray::*;
    pub use crate::VERSION;

    pub use p429_pipeline::{
        BridgeHandle, ByteSink, ByteStream, DownMsg, FlightTap, N2LMode, NextHandler, ProxyError,
        ProxyRequest, ProxyResponse, RequestMeta, ResponseControl, SearchReplayCtx, SharedFut,
        TranslatedKind, WriterKind, N2L_NONE, N2L_STEALTH, N2L_TRY_ON, TRANSLATED_CHAT,
        TRANSLATED_RESPONSES, TRANSLATED_RESPONSES_RAW,
    };

    use bytes::Bytes;
    use http::HeaderMap;
    use p429_config::Config;
    use p429_recorder::{Flight, LiveStats};
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    #[allow(non_upper_case_globals)]
    pub const countTokensPath: &str = "/v1/messages/count_tokens";
    #[allow(non_upper_case_globals)]
    pub const classifierSystemPrefix: &str = "You are a security monitor";
    #[allow(non_upper_case_globals)]
    pub const codexGuardianSystemPrefix: &str = "You are judging one planned coding-agent action.";
    #[allow(non_upper_case_globals)]
    pub const codexAsyncReviewSystemPrefix: &str =
        "You are acting as a first-step asynchronous security reviewer.";
    #[allow(non_upper_case_globals)]
    pub const grokAutoModeSystemPrefix: &str =
        "You review a command that a coding agent wants to run on its user's machine.";
    #[allow(non_upper_case_globals)]
    pub const searchSubagentMarker: &str = "Perform a web search for the query";
    #[allow(non_upper_case_globals)]
    pub const titleRefreshMarker: &str =
        "<system-reminder>Generate a session title for the conversation above";
    #[allow(non_upper_case_globals)]
    pub const searchGuardFixedText: &str = SEARCH_GUARD_FIXED_TEXT;

    pub fn count_tokens_path() -> &'static str {
        COUNT_TOKENS_PATH
    }

    #[allow(non_snake_case)]
    pub fn getStringField(body: &[u8], key: &str) -> String {
        get_string_field(body, key)
    }

    #[allow(non_snake_case)]
    pub fn getBoolField(body: &[u8], key: &str) -> (bool, bool) {
        match get_bool_field(body, key) {
            Some(v) => (v, true),
            None => (false, false),
        }
    }

    #[allow(non_snake_case)]
    pub fn disableThinkingInBody(body: &[u8]) -> (Vec<u8>, bool) {
        match disable_thinking_in_body(body) {
            Some(b) => (b, true),
            None => (Vec::new(), false),
        }
    }

    #[allow(non_snake_case)]
    pub fn maybeRewriteClassifier(
        cfg: Option<&Config>,
        stats: &LiveStats,
        body: &[u8],
    ) -> (Vec<u8>, bool) {
        maybe_rewrite_classifier(cfg, stats, body)
    }

    #[allow(non_snake_case)]
    pub fn computeBackoffNs(
        cfg: &Config,
        headers: Option<&HeaderMap>,
        attempt: i64,
        rand01: f64,
    ) -> i64 {
        compute_backoff_ns(cfg, headers, attempt, rand01)
    }

    #[allow(non_snake_case)]
    pub fn computeBackoff(cfg: &Config, headers: Option<&HeaderMap>, attempt: i64) -> Duration {
        compute_backoff(cfg, headers, attempt)
    }

    #[allow(non_snake_case)]
    pub async fn peekHead(reader: &mut StreamLineReader, max_bytes: usize) -> Vec<u8> {
        peek_head(reader, max_bytes).await
    }

    #[allow(non_snake_case)]
    pub async fn sleepWithPing(
        wait: Duration,
        interval: Duration,
        ping_out: Option<tokio::sync::mpsc::Sender<Bytes>>,
        ping_bytes: Bytes,
        client_cancel: &CancellationToken,
    ) -> bool {
        sleep_with_ping(wait, interval, ping_out, ping_bytes, client_cancel).await
    }

    #[allow(non_snake_case)]
    pub fn peekHeadBytes(input: &[u8], max_bytes: usize) -> (Vec<u8>, Vec<u8>) {
        peek_head_from_bytes(input, max_bytes)
    }

    #[allow(non_snake_case)]
    pub fn writeSSEPing(out: &mut Vec<u8>, f: Option<&Flight>) {
        let raw = f.map_or(false, |f| f.responses_raw());
        out.extend_from_slice(sse_ping_bytes(raw));
    }

    pub fn write_sse_ping_into_sink(sink: &mut dyn p429_pipeline::ByteSink, f: Option<&Flight>) {
        write_sse_ping_to(sink, f);
    }

    #[allow(non_snake_case)]
    pub fn writeSSEError(out: &mut Vec<u8>, msg: &str, f: Option<&Flight>) {
        let raw = f.map_or(false, |f| f.responses_raw());
        let data = sse_error_body(msg, raw);
        out.extend_from_slice(&data);
        if let Some(f) = f {
            f.append_content(&data);
            f.set_gave_up(true);
        }
    }

    #[allow(non_snake_case)]
    pub fn writeSSEUpstreamError(out: &mut Vec<u8>, msg: &str, f: Option<&Flight>, status: u16) {
        let raw = f.map_or(false, |f| f.responses_raw());
        let data = sse_error_body(msg, raw);
        out.extend_from_slice(&data);
        if let Some(f) = f {
            f.append_content(&data);
            f.set_status(status);
        }
    }

    #[allow(non_snake_case)]
    pub async fn collectStreamToJSON(
        reader: &mut StreamLineReader,
        head: &[u8],
        f: &Flight,
        stats: &LiveStats,
    ) -> (bool, i64, Vec<u8>) {
        collect_stream_to_json(reader, head, f, stats).await
    }

    #[allow(non_snake_case)]
    pub async fn collectStreamToJSONToSink(
        reader: &mut StreamLineReader,
        head: &[u8],
        status: u16,
        f: &Flight,
        stats: &LiveStats,
        sink: &mut dyn p429_pipeline::ByteSink,
    ) -> (bool, i64) {
        collect_stream_to_json_to_sink(reader, head, status, f, stats, sink).await
    }

    #[allow(non_snake_case)]
    #[allow(clippy::too_many_arguments)]
    pub async fn forwardToSink(
        reader: &mut StreamLineReader,
        head: &[u8],
        status: u16,
        upstream_headers: &HeaderMap,
        f: &Flight,
        stats: &LiveStats,
        opts: ForwardOpts,
        sink: &mut dyn p429_pipeline::ByteSink,
    ) -> i64 {
        forward_to_sink(reader, head, status, upstream_headers, f, stats, opts, sink).await
    }

    #[allow(non_snake_case)]
    pub fn trayState(stats: &LiveStats) -> i32 {
        tray_state(stats)
    }

    #[allow(non_snake_case)]
    pub fn trayInfo(stats: &LiveStats) -> (i32, i64, i64) {
        tray_info(stats)
    }

    #[allow(non_snake_case)]
    pub fn trayTip(
        platform: &p429_platform::PlatformState,
        active: i64,
        waiting: i64,
        cfg_state: &str,
    ) -> String {
        tray_tip(platform, active, waiting, cfg_state)
    }

    #[allow(non_snake_case)]
    pub fn trayText(platform: &p429_platform::PlatformState, zh: &str, en: &str) -> String {
        tray_text(platform, zh, en)
    }

    #[allow(non_snake_case)]
    pub fn makeStatusIcon(state: i32) -> Vec<u8> {
        make_status_icon(state)
    }

    #[allow(non_snake_case)]
    pub fn statusCirclePixels(s: i32, r: u8, g: u8, b: u8) -> Vec<u8> {
        status_circle_pixels(s, r, g, b)
    }

    #[allow(non_snake_case)]
    pub fn responsesAPIPath(base: &str) -> &'static str {
        responses_api_path(base)
    }

    #[allow(non_snake_case)]
    pub fn rewriteResponseModel(line: &[u8], orig_model: &str) -> (Vec<u8>, String, bool) {
        rewrite_response_model(line, orig_model)
    }

    #[allow(non_snake_case)]
    pub fn detectClassifier(body: &[u8]) -> p429_config::ClassifierSource {
        detect_classifier(body)
    }

    #[allow(non_snake_case)]
    pub fn extractConvID(body: &[u8]) -> String {
        extract_conv_id(body)
    }

    #[allow(non_snake_case)]
    pub fn extractModel(body: &[u8]) -> String {
        extract_model(body)
    }

    #[allow(non_snake_case)]
    pub fn extractThinkMode(body: &[u8]) -> String {
        extract_think_mode(body)
    }

    #[allow(non_snake_case)]
    pub fn forceAdaptiveEffort(body: &[u8], effort: &str) -> (Vec<u8>, String, bool) {
        force_adaptive_effort(body, effort)
    }

    #[allow(non_snake_case)]
    pub fn forceStreamTrue(body: &[u8]) -> Vec<u8> {
        force_stream_true(body)
    }

    #[allow(non_snake_case)]
    pub fn hasImage(body: &[u8]) -> bool {
        has_image(body)
    }

    #[allow(non_snake_case)]
    pub fn hasSearchSubagentMarker(body: &[u8]) -> bool {
        has_search_subagent_marker(body)
    }

    #[allow(non_snake_case)]
    pub fn hasWebSearch(body: &[u8]) -> bool {
        has_web_search(body)
    }

    #[allow(non_snake_case)]
    pub fn injectAfterMarker(body: &[u8], instruction: &str) -> (Vec<u8>, bool) {
        inject_after_marker(body, instruction)
    }

    #[allow(non_snake_case)]
    pub fn isCompactionRequest(body: &[u8]) -> bool {
        is_compaction_request(body)
    }

    #[allow(non_snake_case)]
    pub fn isDeepSeekHarnessUA(ua: &str) -> bool {
        is_deepseek_harness_ua(ua)
    }

    #[allow(non_snake_case)]
    pub fn isLegacyTitleRefreshRequest(body: &[u8]) -> bool {
        is_legacy_title_refresh_request(body)
    }

    #[allow(non_snake_case)]
    pub fn isStandaloneSearchRequest(body: &[u8]) -> bool {
        is_standalone_search_request(body)
    }

    #[allow(non_snake_case)]
    pub fn isTitleRefreshRequest(body: &[u8]) -> bool {
        is_title_refresh_request(body)
    }

    #[allow(non_snake_case)]
    pub fn lastUserMessageText(body: &[u8]) -> String {
        last_user_message_text(body)
    }

    #[allow(non_snake_case)]
    pub fn onlyEmptySearchResults(raw: &[u8]) -> bool {
        only_empty_search_results(raw)
    }

    #[allow(non_snake_case)]
    pub fn removeSpeedField(body: &[u8]) -> Vec<u8> {
        remove_speed_field(body)
    }

    #[allow(non_snake_case)]
    pub fn replaceModelValue(body: &[u8], new_model: &str) -> Vec<u8> {
        replace_model_value(body, new_model)
    }

    #[allow(non_snake_case)]
    pub fn rewriteSearchThinking(body: &[u8], level: &str) -> (Vec<u8>, String, bool) {
        rewrite_search_thinking(body, level)
    }

    #[allow(non_snake_case)]
    pub fn searchMarkerQuery(body: &[u8]) -> String {
        search_marker_query(body)
    }

    #[allow(non_snake_case)]
    pub fn summaryLevelConfig(level: &str, query: &str) -> String {
        summary_level_config(level, query)
    }

    #[allow(non_snake_case)]
    pub fn synthesizeSearchGuardSSE(id: u64, model: &str, usage: SearchGuardUsage) -> Vec<u8> {
        synthesize_search_guard_sse(id, model, usage)
    }

    #[allow(non_snake_case)]
    pub fn restoreTitleTools(
        flights: &p429_recorder::FlightRegistry,
        finished: &p429_recorder::FinishedStore,
        body: &[u8],
        parent_id: u64,
        refresh_translated: &str,
    ) -> (Vec<u8>, usize, bool, String) {
        restore_title_tools(flights, finished, body, parent_id, refresh_translated)
    }

    #[allow(non_snake_case)]
    pub fn clearStats(app: &crate::AppState, cfg: &Config) {
        clear_stats_with_cfg(app, cfg)
    }

    #[allow(non_snake_case)]
    pub fn configureConsole(app: &std::sync::Arc<crate::AppState>) {
        app.wire_console_deps()
    }

    #[allow(non_snake_case)]
    pub fn reloadConfig(app: &std::sync::Arc<crate::AppState>) -> Result<(), String> {
        reload_config(app)
    }

    #[allow(non_snake_case)]
    pub fn switchConfig(
        app: &std::sync::Arc<crate::AppState>,
        new_path: &str,
    ) -> Result<(), String> {
        switch_config(app, new_path)
    }

    #[allow(non_snake_case)]
    pub fn resolveProgramUILang(app: &crate::AppState) {
        resolve_program_ui_lang(app)
    }

    #[allow(non_snake_case)]
    pub fn loadStartupConfig(path: impl AsRef<std::path::Path>) -> (Config, Vec<String>, String) {
        load_startup_config(path)
    }

    pub fn responses_think_mode_bytes(body: &[u8]) -> String {
        match p429_jsonutil::parse_go_value(body) {
            Some(serde_json::Value::Object(m)) => p429_translate::responses_think_mode(&m),
            _ => String::new(),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    fn svec(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn cli_flags_matrix() {
        let f = parse_cli_args(&svec(&["-config", "a.json", "-no-tray", "--version"])).unwrap();
        assert_eq!(f.config, "a.json");
        assert!(f.no_tray && f.version && !f.help);

        let f = parse_cli_args(&svec(&["--config=x.json", "--no-tray=false", "-h"])).unwrap();
        assert_eq!(f.config, "x.json");
        assert!(!f.no_tray && f.help);

        let f = parse_cli_args(&svec(&[
            "-no-tray=TRUE",
            "-version=0",
            "--",
            "-config",
            "after",
        ]))
        .unwrap();
        assert!(f.no_tray && !f.version && f.config.is_empty());

        let f = parse_cli_args(&svec(&["positional", "-config", "ignored.json"])).unwrap();
        assert!(f.config.is_empty());

        assert!(parse_cli_args(&svec(&["-unknown"])).is_err());
        assert!(parse_cli_args(&svec(&["-config"])).is_err());
        assert!(parse_cli_args(&svec(&["-no-tray=maybe"])).is_err());
        assert!(parse_cli_args(&svec(&["---bad"])).is_err());
    }

    #[test]
    fn backoff_ra_and_jitter() {
        let mut c = p429_config::Config {
            base_delay_s: 1.0,
            max_delay_s: 30.0,
            respect_retry_after: true,
            ..Default::default()
        };
        assert_eq!(compute_backoff_ra(&c, Some("15"), 0, 0.9), 15_000_000_000);
        assert_eq!(compute_backoff_ra(&c, Some("-1"), 0, 0.5), -1_000_000_000);
        assert_eq!(compute_backoff_ra(&c, Some(" 5 "), 1, 0.0), 2_000_000_000);
        assert_eq!(compute_backoff_ra(&c, Some("abc"), 10, 0.0), 30_000_000_000);
        assert_eq!(compute_backoff_ra(&c, None, 2, 1.0), 5_200_000_000);
        c.respect_retry_after = false;
        assert_eq!(compute_backoff_ra(&c, Some("15"), 0, 0.0), 1_000_000_000);
        assert_eq!(
            crate::forward::duration_from_signed_ns(-1),
            std::time::Duration::ZERO
        );
    }

    #[test]
    fn peek_and_truncate_bytes() {
        let (head, rest) = peek_head_from_bytes(b"data: a\n\ndata: b\n\n", 8192);
        assert_eq!(head, b"data: a\n\n");
        assert_eq!(rest, b"data: b\n\n");
        let s = "中文测试abc";
        let t = truncate(s, 5);
        assert!(t.ends_with("..."));
        assert_eq!(t, "中\u{FFFD}\u{FFFD}...");
    }

    #[test]
    fn tray_pure_and_icons() {
        let stats = p429_recorder::LiveStats::default();
        assert_eq!(tray_state(&stats), 0);
        stats.add_waiting(2);
        assert_eq!(tray_state(&stats), 1);
        stats.add_active(1);
        assert_eq!(tray_info(&stats), (2, 1, 2));
        let snap = compute_tray_poll_snapshot(&stats, true, false);
        assert_eq!(snap.state, 3);
        assert_eq!(snap.cfg_key, "warn");
        assert!(should_update_tray(
            &compute_tray_poll_snapshot(&stats, false, false),
            &snap
        ));
        assert!(!should_update_tray(&snap, &snap));

        let plat = p429_platform::PlatformState::with_lang_detector(|| "en".to_string());
        plat.apply_ui_lang("zh");
        assert_eq!(tray_tip(&plat, 0, 0, "degraded"), "Proxy429\nidle");
        assert_eq!(
            tray_tip(&plat, 1, 0, "error"),
            "Proxy429\n⚠ 配置加载失败，未转发任何请求；打开控制台修复\nactive 1"
        );
        plat.apply_ui_lang("en");
        assert_eq!(tray_text(&plat, "配置", "Config"), "Config");

        let ico = rgba_to_ico(32, 32, &status_circle_pixels(32, 10, 200, 30));
        assert_eq!(ico.len(), 4286);
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 1, 0]);
        let px = status_circle_pixels(1, 10, 20, 30);
        assert_eq!(px, vec![10, 20, 30, 0]);
        let px32 = status_circle_pixels(32, 10, 20, 30);
        let ci = ((15 * 32 + 15) * 4) as usize;
        assert_eq!(&px32[ci..ci + 4], &[10, 20, 30, 255]);
        assert!(make_status_icon_format(2, false).starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[test]
    fn search_guard_and_headers_pure() {
        let sse = synthesize_search_guard_sse(
            7,
            "m",
            SearchGuardUsage {
                input: 1,
                cache_read: 0,
                cache_creation: 0,
                output: 2,
            },
        );
        assert!(!only_empty_search_results(&sse));
        assert!(String::from_utf8_lossy(&sse).contains(SEARCH_GUARD_FIXED_TEXT));

        let mut src = http::HeaderMap::new();
        src.insert("x-multi", http::HeaderValue::from_static("one"));
        src.append("x-multi", http::HeaderValue::from_static("two"));
        src.insert("connection", http::HeaderValue::from_static("keep-alive"));
        src.insert("content-length", http::HeaderValue::from_static("5"));
        let mut dst = http::HeaderMap::new();
        copy_headers(&mut dst, &src);
        assert_eq!(dst.get_all("x-multi").iter().count(), 2);
        assert!(dst.get("connection").is_none());
        assert!(dst.get("content-length").is_none());

        let sb = p429_config::ClassifierSource::Codex;
        assert_eq!(classifier_tag(sb), "(codex)");
        assert_eq!(classifier_tag_i32(1), "");
    }
}
