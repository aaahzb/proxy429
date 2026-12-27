#![allow(dead_code, non_upper_case_globals, non_snake_case)]

//! Cross-file fixtures and E2E harness helpers shared by Go `internal/proxy/*_test.go` files.

use std::sync::Arc;
use std::time::Duration;

use p429_config::{ClassifierRoute, Config, LazyApplyConfig, RouteRule, SearchRoute};
use p429_jsonutil::locate_top_fields;
use p429_recorder::FinishedFlight;
use parking_lot::Mutex;
use serde_json::{Map, Value};

use super::{
    http_client_call, post_json_to_server, recent_flights_json, reset_stats, serve_alpha_lane,
    serve_handler, spawn_sync_upstream, ProxyRig, RunningMockServer, RunningServer,
};

pub const SEARCH_SUBAGENT_REQ: &str = r#"{"model":"claude-opus-4-8","stream":true,"max_tokens":32000,"temperature":1,"thinking":{"type":"disabled"},"tools":[{"type":"web_search_20250305","name":"web_search","max_uses":8}],"messages":[{"role":"user","content":[{"type":"text","text":"Perform a web search for the query: 广州天气 今天 预报"}]}]}"#;
pub const searchSubagentReq: &str = SEARCH_SUBAGENT_REQ;

pub fn big_max_search_req() -> String {
    SEARCH_SUBAGENT_REQ.replacen(r#""max_tokens":32000"#, r#""max_tokens":64000"#, 1)
}

pub fn bigMaxSearchReq() -> String {
    big_max_search_req()
}

pub const COMPACTION_REQUEST: &str = r#"{"model":"claude-opus-4-8","stream":true,"max_tokens":32000,"messages":[{"role":"user","content":"CRITICAL: Respond with TEXT ONLY"}]}"#;
pub const compactionRequest: &str = COMPACTION_REQUEST;

pub const COMPACTION_UPSTREAM_SSE: &str = concat!(
    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_compact\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"compact-model\",\"content\":[],\"usage\":{\"input_tokens\":1000,\"cache_read_input_tokens\":169000,\"cache_creation_input_tokens\":0,\"output_tokens\":1}}}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":20000}}\n\n",
    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
);
pub const compactionUpstreamSSE: &str = COMPACTION_UPSTREAM_SSE;

pub const EFFORT_ADAPTIVE_HIGH: &str = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[{"role":"user","content":"x"}]}"#;
pub const effortAdaptiveHigh: &str = EFFORT_ADAPTIVE_HIGH;

pub const EFFORT_BUDGET_BODY: &str = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"enabled","budget_tokens":2048},"messages":[{"role":"user","content":"x"}]}"#;
pub const effortBudgetBody: &str = EFFORT_BUDGET_BODY;

pub const EFFORT_SEARCH_BODY: &str = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"x"}]}"#;
pub const effortSearchBody: &str = EFFORT_SEARCH_BODY;

pub const EFFORT_STEALTH_LOW: &str = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"low"},"messages":[{"role":"user","content":"x"}]}"#;
pub const effortStealthLow: &str = EFFORT_STEALTH_LOW;

pub const EFFORT_SEARCH_MARKER: &str = r#"{"model":"claude-opus-4-8","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"Perform a web search for the query: X"}]}"#;
pub const effortSearchMarker: &str = EFFORT_SEARCH_MARKER;

pub const SEARCH_GUARD_FABRICATED_ANSWER: &str = "FABRICATED_ANSWER_MUST_NOT_REACH_CLAUDE_CODE";
pub const searchGuardFabricatedAnswer: &str = SEARCH_GUARD_FABRICATED_ANSWER;

pub const SEARCH_GUARD_RESPONSES_FABRICATED: &str = "FABRICATED_ANSWER_MUST_NOT_REACH_THE_CLIENT";
pub const searchGuardResponsesFabricated: &str = SEARCH_GUARD_RESPONSES_FABRICATED;

pub const ALPHA_SEARCH_REQ_WITH_HISTORY: &str = r#"{
	"id":"search_1",
	"model":"gpt-5-codex",
	"input":[
		{"type":"message","role":"user","content":"earlier question"},
		{"type":"message","role":"assistant","content":"earlier answer"},
		{"type":"message","role":"user","content":"find the release notes"}
	],
	"commands":{"search_query":[{"q":"Go 1.25 release notes"}]}
}"#;
pub const alphaSearchReqWithHistory: &str = ALPHA_SEARCH_REQ_WITH_HISTORY;

#[derive(Default, Debug)]
pub struct BodyCapture {
    inner: Mutex<String>,
}

impl BodyCapture {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&self, b: &[u8]) {
        *self.inner.lock() = String::from_utf8_lossy(b).into_owned();
    }

    pub fn set_str(&self, s: &str) {
        *self.inner.lock() = s.to_string();
    }

    pub fn get(&self) -> String {
        self.inner.lock().clone()
    }
}

pub fn resetStats(app: &p429_proxy::AppState) {
    reset_stats(app);
}

pub fn parse_body(b: &[u8]) -> Map<String, Value> {
    match serde_json::from_slice::<Value>(b) {
        Ok(Value::Object(m)) => m,
        Ok(other) => panic!("parseBody: expected JSON object, got {other}"),
        Err(e) => panic!("parseBody: unmarshal error: {e}"),
    }
}

pub fn parseBody(b: &[u8]) -> Map<String, Value> {
    parse_body(b)
}

pub fn top_level_keys(b: &[u8]) -> Vec<String> {
    locate_top_fields(b)
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.name)
        .collect()
}

pub fn topLevelKeys(b: &[u8]) -> Vec<String> {
    top_level_keys(b)
}

/// Exact Go `setCfg(thinkingOff)`: replaces the active config with `&config.Config{ClassifierRoute: ...}`.
pub fn set_classifier_off(app: &p429_proxy::AppState, thinking_off: bool) {
    let cr = if thinking_off {
        Some(ClassifierRoute {
            classifier_thinking: "off".to_string(),
            ..Default::default()
        })
    } else {
        None
    };
    app.config.store(Config {
        classifier_route: cr,
        ..Config::default()
    });
}

pub fn setCfg(app: &p429_proxy::AppState, thinking_off: bool) {
    set_classifier_off(app, thinking_off);
}

pub fn test_sse_all_blocks() -> String {
    p429_testkit::test_sse_all_blocks()
}

pub fn testSSEAllBlocks() -> String {
    test_sse_all_blocks()
}

pub async fn compactionConsoleServer(app: &Arc<p429_proxy::AppState>) -> RunningServer {
    super::server::compaction_console_server(app).await
}

pub fn effort_base_config(route_url: &str) -> Config {
    Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: route_url.to_string(),
            api: "sk-route".to_string(),
            model: String::new(),
            effort: "max".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    }
}

pub fn effortBaseConfig(route_url: &str) -> Config {
    effort_base_config(route_url)
}

pub fn recent_models(recent: &str) -> Vec<String> {
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                if let Some(Value::String(s)) = m.get("model") {
                    out.push(s.clone());
                }
                for val in m.values() {
                    walk(val, out);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    walk(item, out);
                }
            }
            _ => {}
        }
    }
    let v: Value = serde_json::from_str(recent).expect("recent flights is not JSON");
    let mut out = Vec::new();
    walk(&v, &mut out);
    out
}

pub fn recentModels(recent: &str) -> Vec<String> {
    recent_models(recent)
}

pub fn has_model(models: &[String], prefix: &str) -> bool {
    models.iter().any(|m| m.starts_with(prefix))
}

pub fn hasModel(models: &[String], prefix: &str) -> bool {
    has_model(models, prefix)
}

pub fn non_empty_think_to_values(recent: &str) -> Vec<String> {
    let re = regex::Regex::new(r#""thinkTo":"([^"]*)""#).expect("thinkTo regex");
    re.captures_iter(recent)
        .filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn assert_no_think_rewrite_badge(recent: &str) {
    let bad = non_empty_think_to_values(recent);
    assert!(
        bad.is_empty(),
        "no thinking rewrite expected, got thinkTo={bad:?}: {recent}"
    );
}

pub fn assertNoThinkRewriteBadge(recent: &str) {
    assert_no_think_rewrite_badge(recent);
}

pub fn search_e2e_mock_sse() -> String {
    concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"kimi-for-coding\",\"usage\":{\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"e2e think\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"srvtoolu_e2e\",\"name\":\"web_search\",\"input\":{\"query\":\"广州天气\"}}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"web_search_tool_result\",\"tool_use_id\":\"srvtoolu_e2e\",\"content\":[{\"type\":\"web_search_tool_result_content\",\"url\":\"https://example.com/1\",\"title\":\"广州天气预报\"}]}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":3,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":3,\"delta\":{\"type\":\"text_delta\",\"text\":\"Result 1: 晴转多云\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":3}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":11}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    )
    .to_string()
}

pub async fn search_e2e_mock() -> RunningMockServer {
    spawn_sync_upstream(|_req| super::MockResp::sse(&search_e2e_mock_sse())).await
}

pub async fn searchE2EMock() -> RunningMockServer {
    search_e2e_mock().await
}

pub fn missing_passthrough_parts(out: &str) -> Vec<&'static str> {
    [
        "server_tool_use",
        "srvtoolu_e2e",
        "web_search_tool_result",
        "广州天气预报",
        "Result 1: 晴转多云",
        "message_stop",
    ]
    .into_iter()
    .filter(|sub| !out.contains(sub))
    .collect()
}

pub fn check_passthrough(out: &str) {
    let missing = missing_passthrough_parts(out);
    assert!(
        missing.is_empty(),
        "响应未逐字透传（缺 {missing:?}）: {out}"
    );
}

pub fn checkPassthrough(out: &str) {
    check_passthrough(out);
}

/// Exact Go `strconvQuote` in `search_guard_e2e_test.go:35` (escapes ONLY `\` and `"`, not control chars).
pub fn strconv_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn strconvQuote(s: &str) -> String {
    strconv_quote(s)
}

pub fn search_guard_result_sse(content: &str) -> String {
    let mut s = String::from(
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"web_search_tool_result\",\"tool_use_id\":\"srvtoolu_test\",\"content\":",
    );
    s.push_str(content);
    s.push_str("}}\n\n");
    s
}

pub fn searchGuardResultSSE(content: &str) -> String {
    search_guard_result_sse(content)
}

pub fn search_guard_upstream_sse(result_content: &str, answer: &str) -> String {
    let mut s = String::from(concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_upstream\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"kimi-internal\",\"content\":[],\"usage\":{\"input_tokens\":100,\"cache_read_input_tokens\":20,\"cache_creation_input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"srvtoolu_test\",\"name\":\"web_search\",\"input\":{}}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    ));
    s.push_str(&search_guard_result_sse(result_content));
    s.push_str(
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
    );
    s.push_str("event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n");
    s.push_str("event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"text_delta\",\"text\":");
    s.push_str(&strconv_quote(answer));
    s.push_str("}}\n\n");
    s.push_str(
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
    );
    s.push_str("event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":321}}\n\n");
    s.push_str("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
    s
}

pub fn searchGuardUpstreamSSE(result_content: &str, answer: &str) -> String {
    search_guard_upstream_sse(result_content, answer)
}

pub fn kimi_empty_search_refusal_sse() -> String {
    concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_ND9GU8CaYNCDmUpj25Xqb4vx\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"k3.2-flash\",\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":112,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Search results for query: \"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"server_tool_use\",\"name\":\"web_search\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"web_search_tool_result\",\"content\":[]}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":3,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":3,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"I have no web search tool listed? Only channels. I cannot actually search web.\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":3}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":4,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":4,\"delta\":{\"type\":\"text_delta\",\"text\":\"I don’t have live web-search access in this session, so I can’t verify the results directly. Try https://www.google.com/search?q=test\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":4}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"input_tokens\":112,\"output_tokens\":650,\"output_tokens_details\":{\"thinking_tokens\":466}}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    )
    .to_string()
}

pub const KIMI_REFUSAL_SNIPPET: &str = "I don’t have live web-search access";

pub struct SearchGuardE2EResult {
    pub client: String,
    pub status: u16,
    pub upstream_body: String,
    pub recent: String,
    pub flight: FinishedFlight,
    pub route_called: bool,
}

#[allow(clippy::too_many_arguments)]
pub async fn run_search_guard_e2e(
    rig: &ProxyRig,
    rr: RouteRule,
    sf: Option<SearchRoute>,
    route_serves: bool,
    client_body: &str,
    status: u16,
    content_type: &str,
    response_body: &str,
    lazy: Option<LazyApplyConfig>,
) -> SearchGuardE2EResult {
    reset_stats(&rig.app);
    rig.app.recorder.finished.clear_stats_data();

    let ct_owned = content_type.to_string();
    let resp_bytes = response_body.as_bytes().to_vec();
    let upstream = spawn_sync_upstream(move |_req| {
        super::MockResp::new(status, resp_bytes.clone()).with_header("Content-Type", &ct_owned)
    })
    .await;
    let route_upstream = spawn_sync_upstream(|_req| super::MockResp::status(500)).await;

    let mut rr = rr;
    if rr.pattern.is_empty() {
        rr.pattern = "claude-opus*".to_string();
    }
    rr.url = if route_serves {
        upstream.base_url.clone()
    } else {
        route_upstream.base_url.clone()
    };
    let mut sf = sf;
    if let Some(s) = &mut sf {
        s.url = upstream.base_url.clone();
    }

    let runtime_cfg = Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![rr],
        search_fallback: sf,
        lazy_apply: lazy,
        ..Config::default()
    };
    rig.app.config.store(runtime_cfg);
    rig.app.recorder.stats.reset_sample_cap(5);

    let proxy_srv = serve_handler(&rig.app).await;
    let resp = post_json_to_server(&proxy_srv, "/v1/messages", client_body).await;

    let route_called = route_upstream.hit_count() > 0;
    let upstream_body = upstream
        .bodies()
        .into_iter()
        .next()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();

    let mut flight_opt: Option<FinishedFlight> = None;
    for _ in 0..100 {
        if let Some(row) = rig.app.recorder.finished.snapshot().into_iter().next() {
            flight_opt = Some(row);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let recent = recent_flights_json(&rig.app).await;
    let flight = flight_opt.unwrap_or_else(|| {
        panic!("flight was not archived; recent response: {recent}");
    });

    SearchGuardE2EResult {
        client: resp.text(),
        status: resp.status,
        upstream_body,
        recent,
        flight,
        route_called,
    }
}

pub async fn runSearchGuardE2E(
    rig: &ProxyRig,
    rr: RouteRule,
    sf: Option<SearchRoute>,
    route_serves: bool,
    client_body: &str,
    status: u16,
    content_type: &str,
    response_body: &str,
    lazy: Option<LazyApplyConfig>,
) -> SearchGuardE2EResult {
    run_search_guard_e2e(
        rig,
        rr,
        sf,
        route_serves,
        client_body,
        status,
        content_type,
        response_body,
        lazy,
    )
    .await
}

pub async fn run_search_e2e(
    rig: &ProxyRig,
    sf: SearchRoute,
    client_body: &str,
) -> (String, Vec<Vec<u8>>, bool) {
    reset_stats(&rig.app);
    let sf_mock = search_e2e_mock().await;
    let mut sf = sf;
    sf.url = sf_mock.base_url.clone();

    let route_mock = spawn_sync_upstream(|_req| {
        super::MockResp::new(200, b"data: [DONE]\n\n".to_vec())
            .with_header("Content-Type", "text/event-stream")
    })
    .await;

    let cfg = Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "claude-opus*".to_string(),
            url: route_mock.base_url.clone(),
            api: "sk-route-xxx".to_string(),
            model: "ark-opus".to_string(),
            no_search: true,
            ..Default::default()
        }],
        search_fallback: Some(sf),
        ..Config::default()
    };
    rig.app.config.store(cfg);
    rig.app.recorder.stats.reset_sample_cap(5);

    let proxy_srv = serve_handler(&rig.app).await;
    let out = post_json_to_server(&proxy_srv, "/v1/messages", client_body)
        .await
        .text();
    let bodies = sf_mock.bodies();
    let route_hit = route_mock.hit_count() > 0;
    (out, bodies, route_hit)
}

#[allow(clippy::too_many_arguments)]
pub async fn run_search_e2e_full(
    rig: &ProxyRig,
    rr: RouteRule,
    sf: Option<SearchRoute>,
    route_serves_search: bool,
    client_body: &str,
    lazy: Option<LazyApplyConfig>,
) -> (String, Vec<Vec<u8>>, bool, String) {
    reset_stats(&rig.app);
    let sf_mock = search_e2e_mock().await;
    let mut sf = sf;
    if let Some(s) = &mut sf {
        s.url = sf_mock.base_url.clone();
    }

    let route_mock = spawn_sync_upstream(|_req| {
        super::MockResp::new(200, b"data: [DONE]\n\n".to_vec())
            .with_header("Content-Type", "text/event-stream")
    })
    .await;
    let mut rr = rr;
    rr.url = if route_serves_search {
        sf_mock.base_url.clone()
    } else {
        route_mock.base_url.clone()
    };

    let runtime_cfg = Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries: 0,
        total_budget_s: 10.0,
        recent_sample_window: 5,
        routes: vec![rr],
        search_fallback: sf,
        lazy_apply: lazy,
        ..Config::default()
    };
    rig.app.config.store(runtime_cfg);
    rig.app.recorder.stats.reset_sample_cap(5);

    let proxy_srv = serve_handler(&rig.app).await;
    let out = post_json_to_server(&proxy_srv, "/v1/messages", client_body)
        .await
        .text();
    let recent =
        super::poll_recent_flights_until(&rig.app, |s| s.contains(r#""searchPrompt""#), 100).await;
    (out, sf_mock.bodies(), route_mock.hit_count() > 0, recent)
}

pub async fn runSearchE2EFull(
    rig: &ProxyRig,
    rr: RouteRule,
    sf: Option<SearchRoute>,
    route_serves_search: bool,
    client_body: &str,
    lazy: Option<LazyApplyConfig>,
) -> (String, Vec<Vec<u8>>, bool, String) {
    run_search_e2e_full(rig, rr, sf, route_serves_search, client_body, lazy).await
}

pub async fn run_effort_e2e<F>(
    rig: &ProxyRig,
    build: F,
    body: &str,
) -> (Vec<Vec<u8>>, Vec<Vec<u8>>, bool, String)
where
    F: Fn(&str, &str) -> Config,
{
    reset_stats(&rig.app);
    let route_mock =
        spawn_sync_upstream(|_req| super::MockResp::sse(&p429_testkit::test_sse_all_blocks()))
            .await;
    let fb_mock =
        spawn_sync_upstream(|_req| super::MockResp::sse(&p429_testkit::test_sse_all_blocks()))
            .await;

    rig.app
        .config
        .store(build(&route_mock.base_url, &fb_mock.base_url));

    let proxy_srv = serve_handler(&rig.app).await;
    let _ = post_json_to_server(&proxy_srv, "/v1/messages", body).await;

    let recent = super::poll_recent_flights_until(
        &rig.app,
        |s| s.contains(r#""model":"claude-opus-4-8"#),
        100,
    )
    .await;
    (
        route_mock.bodies(),
        fb_mock.bodies(),
        route_mock.hit_count() > 0,
        recent,
    )
}

pub async fn runEffortE2E<F>(
    rig: &ProxyRig,
    build: F,
    body: &str,
) -> (Vec<Vec<u8>>, Vec<Vec<u8>>, bool, String)
where
    F: Fn(&str, &str) -> Config,
{
    run_effort_e2e(rig, build, body).await
}

pub async fn run_alpha_search_lane(
    rig: &ProxyRig,
    cfg: &Config,
    client_body: &str,
) -> (String, String, String) {
    reset_stats(&rig.app);
    rig.app.recorder.finished.clear_stats_data();

    let upstream =
        spawn_sync_upstream(|_req| super::MockResp::sse(&p429_testkit::test_sse_all_blocks()))
            .await;

    let mut c = cfg.clone();
    c.upstream = upstream.base_url.clone();
    for r in &mut c.routes {
        r.url = upstream.base_url.clone();
    }
    if let Some(sf) = &mut c.search_fallback {
        if sf.url.is_empty() {
            sf.url = upstream.base_url.clone();
        }
    }
    rig.app.config.store(c);

    let proxy = serve_alpha_lane(&rig.app).await;
    let resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/alpha/search"),
        &[("Content-Type", "application/json")],
        client_body.as_bytes(),
    )
    .await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if !rig.app.recorder.finished.snapshot().is_empty() {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("the inner search turn was never archived");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let recent = recent_flights_json(&rig.app).await;
    let up_body = upstream
        .bodies()
        .into_iter()
        .last()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    (up_body, resp.text(), recent)
}

pub async fn runAlphaSearchLane(
    rig: &ProxyRig,
    cfg: &Config,
    client_body: &str,
) -> (String, String, String) {
    run_alpha_search_lane(rig, cfg, client_body).await
}

pub async fn run_alpha_guard_lane(
    rig: &ProxyRig,
    cfg: &Config,
    client_body: &str,
    upstream_body: &str,
    want_flight: bool,
) -> (String, String) {
    reset_stats(&rig.app);
    rig.app.recorder.finished.clear_stats_data();

    let body_owned = upstream_body.to_string();
    let upstream = spawn_sync_upstream(move |_req| super::MockResp::sse(&body_owned)).await;

    let mut c = cfg.clone();
    c.upstream = upstream.base_url.clone();
    for r in &mut c.routes {
        r.url = upstream.base_url.clone();
    }
    rig.app.config.store(c);

    let proxy = serve_alpha_lane(&rig.app).await;
    let resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/alpha/search"),
        &[("Content-Type", "application/json")],
        client_body.as_bytes(),
    )
    .await;
    if !want_flight {
        return (resp.text(), String::new());
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if !rig.app.recorder.finished.snapshot().is_empty() {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("the inner search turn was never archived");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let recent = recent_flights_json(&rig.app).await;
    (resp.text(), recent)
}

pub async fn runAlphaGuardLane(
    rig: &ProxyRig,
    cfg: &Config,
    client_body: &str,
    upstream_body: &str,
    want_flight: bool,
) -> (String, String) {
    run_alpha_guard_lane(rig, cfg, client_body, upstream_body, want_flight).await
}

pub const GROK_SEARCH_REQ: &str = r#"{"input":"广州天气 今天 2026年12月3日 实时天气预报","max_output_tokens":8192,"model":"grok-search","store":false,"temperature":0.10000000149011612,"tools":[{"type":"web_search","filters":{}}],"top_p":0.949999988079071}"#;
pub const grokSearchReq: &str = GROK_SEARCH_REQ;

pub fn search_guard_responses_route() -> Config {
    Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "grok*".to_string(),
            model: "deepseek-flash".to_string(),
            no_bullshit_on_empty_standalone_search: Some(true),
            ..Default::default()
        }],
        ..Default::default()
    }
}

pub fn searchGuardResponsesRoute() -> Config {
    search_guard_responses_route()
}

pub fn search_guard_alpha_route() -> Config {
    Config {
        max_retries: 0,
        total_budget_s: 10.0,
        routes: vec![RouteRule {
            pattern: "gpt-5*".to_string(),
            model: "deepseek-flash".to_string(),
            no_bullshit_on_empty_standalone_search: Some(true),
            ..Default::default()
        }],
        ..Default::default()
    }
}

pub fn searchGuardAlphaRoute() -> Config {
    search_guard_alpha_route()
}

pub async fn run_responses_lane(
    rig: &ProxyRig,
    cfg: &Config,
    client_body: &str,
) -> (String, String, String) {
    reset_stats(&rig.app);
    rig.app.recorder.finished.clear_stats_data();

    let upstream =
        spawn_sync_upstream(|_req| super::MockResp::sse(&p429_testkit::test_sse_all_blocks()))
            .await;

    let mut c = cfg.clone();
    c.upstream = upstream.base_url.clone();
    for r in &mut c.routes {
        r.url = upstream.base_url.clone();
    }
    rig.app.config.store(c);

    let proxy = super::serve_responses_lane(&rig.app).await;
    let resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/responses"),
        &[("Content-Type", "application/json")],
        client_body.as_bytes(),
    )
    .await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if !rig.app.recorder.finished.snapshot().is_empty() {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("the stream was never archived");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let recent = recent_flights_json(&rig.app).await;
    let up_body = upstream
        .bodies()
        .into_iter()
        .last()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    (up_body, resp.text(), recent)
}

pub async fn runResponsesLane(
    rig: &ProxyRig,
    cfg: &Config,
    client_body: &str,
) -> (String, String, String) {
    run_responses_lane(rig, cfg, client_body).await
}

pub async fn run_responses_guard_lane(
    rig: &ProxyRig,
    cfg: &Config,
    client_body: &str,
    upstream_body: &str,
) -> (String, String) {
    reset_stats(&rig.app);
    rig.app.recorder.finished.clear_stats_data();

    let up_body = upstream_body.to_string();
    let upstream = spawn_sync_upstream(move |_req| super::MockResp::sse(&up_body)).await;

    let mut c = cfg.clone();
    c.upstream = upstream.base_url.clone();
    for r in &mut c.routes {
        r.url = upstream.base_url.clone();
    }
    rig.app.config.store(c);

    let proxy = super::serve_responses_lane(&rig.app).await;
    let resp = http_client_call(
        "POST",
        &proxy.endpoint("/v1/responses"),
        &[("Content-Type", "application/json")],
        client_body.as_bytes(),
    )
    .await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if !rig.app.recorder.finished.snapshot().is_empty() {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("the stream was never archived");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let recent = recent_flights_json(&rig.app).await;
    (resp.text(), recent)
}

pub async fn runResponsesGuardLane(
    rig: &ProxyRig,
    cfg: &Config,
    client_body: &str,
    upstream_body: &str,
) -> (String, String) {
    run_responses_guard_lane(rig, cfg, client_body, upstream_body).await
}
