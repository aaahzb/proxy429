//! Supplementary `t_search` contract tests for the codec, watermark, routing prediction,
//! alpha pure helpers, and HTTP error/format matrix exercised by the search scope.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use http::HeaderMap;
use p429_pipeline::NextHandler;
use p429_translate::test_internals as ti;
use p429_translate::test_internals::{AlphaSearchCommands, AlphaSearchRequest};
use p429_translate::{
    alpha_find_snippets, alpha_html_title, alpha_html_to_text, alpha_literal_url,
    alpha_search_handler, alpha_time_at, alpha_utc_offset_seconds, decode_search_envelope,
    encode_search_envelope, match_search_triple_for_request, predict_search_triple,
    strip_search_blocks_in_body, SearchTriple, TranslateState,
};
use serde_json::{json, Value};

use crate::{assert_plain_error, header_str, support, LOCAL_ONLY_403, ONLY_POST_405, PLAIN_CT};

fn xor_env(mask: &[u8], raw: &[u8]) -> String {
    format!(
        "{}{}",
        ti::SEARCH_ENVELOPE_PREFIX,
        URL_SAFE_NO_PAD.encode(ti::xor_search_mask(mask, raw))
    )
}

#[test]
fn test_contract_envelope_ts_unmarshal_and_mask_rules() {
    let (use_b, res_b) = support::test_search_block_pair();
    let use_s =
        String::from_utf8(p429_jsonutil::to_go_json_vec(&Value::Object(use_b.clone()))).unwrap();
    let res_s =
        String::from_utf8(p429_jsonutil::to_go_json_vec(&Value::Object(res_b.clone()))).unwrap();
    let tri = SearchTriple::new("https://u.example/v1", "m1", "key-1");

    let build_with_t_ts = |t_json: &str, ts_lit: Option<&str>| -> String {
        let ts_part = ts_lit.map(|l| format!(",\"ts\":{l}")).unwrap_or_default();
        let raw = format!("{{\"t\":{t_json},\"b\":[{use_s},{res_s}]{ts_part}}}");
        xor_env(tri.mask(), raw.as_bytes())
    };

    let t_full = format!(
        r#"{{"u":{},"m":"m1","k":{}}}"#,
        serde_json::to_string(&tri.url).unwrap(),
        serde_json::to_string(&tri.key_h).unwrap()
    );

    // Integer-only ts: integer literal accepted; missing/null/<=0 -> Go zero time; 1e5 and 1.5 rejected.
    let (t_ok, _, ts_ok) =
        decode_search_envelope(&build_with_t_ts(&t_full, Some("1700000000")), tri.mask())
            .expect("integer ts decodes");
    assert_eq!(ti::system_time_unix_secs(ts_ok), 1_700_000_000);
    assert!(!ti::is_go_zero_time(ts_ok));
    assert!(
        !t_ok.has_mask(),
        "decoded SearchTriple mask is empty like Go json:\"-\""
    );
    assert_eq!(
        encode_search_envelope(Some(&t_ok), Some(&use_b), Some(&res_b)),
        "",
        "decoded maskless triple must refuse to encode (Go len(t.mask)==0 branch)"
    );

    for (label, lit) in [
        ("missing ts", None),
        ("null ts", Some("null")),
        ("zero ts", Some("0")),
        ("negative ts", Some("-5")),
    ] {
        let (_, _, ts) = decode_search_envelope(&build_with_t_ts(&t_full, lit), tri.mask())
            .unwrap_or_else(|| panic!("{label} must decode ok"));
        assert!(ti::is_go_zero_time(ts), "{label} must yield Go zero time");
        let (_, _, ts_opt) =
            ti::decode_search_envelope_opt_ts(&build_with_t_ts(&t_full, lit), tri.mask())
                .unwrap_or_else(|| panic!("{label} opt_ts must decode ok"));
        assert_eq!(ts_opt, None, "{label} opt_ts inner None");
    }

    for bad_ts in ["1e5", "1.5", "100000.0", "\"1700000000\"", "true"] {
        assert!(
            decode_search_envelope(&build_with_t_ts(&t_full, Some(bad_ts)), tri.mask()).is_none(),
            "non-int64 ts literal {bad_ts} must be rejected like Go int64 unmarshal"
        );
    }

    // Missing/null u/m/k default to "" during Go struct unmarshal inside envelope decode.
    let (td, _, _) = decode_search_envelope(
        &build_with_t_ts(r#"{"m":"only-m"}"#, Some("123")),
        tri.mask(),
    )
    .expect("missing u/k default to empty strings");
    assert_eq!(td.url, "");
    assert_eq!(td.model, "only-m");
    assert_eq!(td.key_h, "");

    let (td2, _, _) = decode_search_envelope(
        &build_with_t_ts(r#"{"u":null,"m":null,"k":null}"#, None),
        tri.mask(),
    )
    .expect("null u/m/k default to empty strings");
    assert_eq!(td2.url, "");
    assert_eq!(td2.model, "");
    assert_eq!(td2.key_h, "");

    // Non-string u/m/k fail string unmarshal; t:null fails pointer non-nil check.
    assert!(
        decode_search_envelope(&build_with_t_ts(r#"{"u":123,"m":"m"}"#, None), tri.mask())
            .is_none()
    );
    assert!(decode_search_envelope(&build_with_t_ts("null", None), tri.mask()).is_none());

    // Serde JSON deserialization of SearchTriple leaves mask empty (json:"-" equivalent).
    let de_tri: SearchTriple =
        serde_json::from_value(json!({"u": "https://u/", "m": "m", "k": "h"})).unwrap();
    assert!(
        de_tri.mask().is_empty(),
        "serde-deserialized triple has empty mask"
    );
    assert_eq!(
        encode_search_envelope(Some(&de_tri), Some(&use_b), Some(&res_b)),
        ""
    );
    let mut remasked = de_tri.clone();
    remasked.set_mask_from_api("api-key");
    assert!(
        remasked.has_mask(),
        "set_mask_from_api populates mask explicitly"
    );

    // Tampered XOR ciphertext and wrong block type strings are rejected.
    let valid = encode_search_envelope(Some(&tri), Some(&use_b), Some(&res_b));
    let b64_part = valid
        .strip_prefix(ti::SEARCH_ENVELOPE_PREFIX)
        .unwrap_or(&valid);
    let mut cipher = URL_SAFE_NO_PAD.decode(b64_part.as_bytes()).unwrap();
    cipher[0] ^= 0x5a;
    let tampered_env = format!(
        "{}{}",
        ti::SEARCH_ENVELOPE_PREFIX,
        URL_SAFE_NO_PAD.encode(&cipher)
    );
    assert!(
        decode_search_envelope(&tampered_env, tri.mask()).is_none(),
        "tampered XOR payload must fail"
    );

    let mut tampered_t_block = use_b.clone();
    tampered_t_block.insert(
        "type".to_string(),
        Value::String("server_tool_usf".to_string()),
    );
    let bad_type_raw =
        p429_jsonutil::to_go_json_vec(&json!({"t": &tri, "b": [&tampered_t_block, &res_b]}));
    assert!(decode_search_envelope(&xor_env(tri.mask(), &bad_type_raw), tri.mask()).is_none());

    // Standard base64 padding is rejected by Go base64.RawURLEncoding.
    assert!(
        decode_search_envelope(&format!("{}AAAA=", ti::SEARCH_ENVELOPE_PREFIX), tri.mask())
            .is_none()
    );

    // Strip fail-soft on missing messages key or non-array messages.
    assert!(!strip_search_blocks_in_body(br#"{"model":"m"}"#).2);
    assert!(!strip_search_blocks_in_body(br#"{"messages":"not-array"}"#).2);
}

#[test]
fn test_contract_watermark_monotonic_and_state_isolation() {
    let st = TranslateState::default();
    let t0 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let t1 = UNIX_EPOCH + Duration::from_secs(1_700_000_100);
    let t2 = UNIX_EPOCH + Duration::from_secs(1_700_000_200);

    st.learn_search_cutoff("", t2);
    assert!(st.search_cutoff_for("").is_none(), "empty conv_id ignored");

    st.learn_search_cutoff("c1", t1);
    assert_eq!(st.search_cutoff_for("c1"), Some(t1));
    st.learn_search_cutoff("c1", t0);
    assert_eq!(
        st.search_cutoff_for("c1"),
        Some(t1),
        "older timestamp ignored"
    );
    st.learn_search_cutoff("c1", t1);
    assert_eq!(
        st.search_cutoff_for("c1"),
        Some(t1),
        "equal timestamp does not change"
    );
    st.learn_search_cutoff("c1", t2);
    assert_eq!(st.search_cutoff_for("c1"), Some(t2), "later timestamp wins");

    st.learn_search_cutoff("c2", ti::go_zero_system_time());
    assert!(
        st.search_cutoff_for("c2").is_none(),
        "zero time ignored per Go LearnSearchCutoff"
    );

    let st2 = TranslateState::default();
    assert!(
        st2.search_cutoff_for("c1").is_none(),
        "cutoffs are per TranslateState instance"
    );

    let map = ti::SearchCutoffMap::new();
    map.learn("k", t1);
    map.learn("k", t0);
    assert_eq!(map.cutoff_for("k"), Some(t1));
    map.learn("k", t2);
    assert_eq!(map.cutoff_for("k"), Some(t2));
    map.clear();
    assert_eq!(map.cutoff_for("k"), None);

    // Negative/unix-pre-1970 check guard: never subtract year-1 from UNIX_EPOCH on Windows; sentinel compare is safe.
    let _ = SystemTime::now();
}

#[test]
fn test_contract_predict_and_match_search_triple() {
    let cfg = support::parse_test_config(
        br#"{
          "upstream": "https://default.example/v1",
          "fast_route": {"url": "https://fast.example/v1", "model": "fast-m", "api": "fast-key"},
          "routes": [
            {"pattern": "claude-*", "url": "https://route.example/v1", "model": "kimi-k2", "api": "route-key"},
            {"pattern": "keep-*", "url": "", "model": "", "api": ""}
          ]
        }"#,
    );

    let def_tri = predict_search_triple(&cfg, "Bearer client-tok", "m-plain")
        .expect("default upstream predicts");
    assert_eq!(def_tri.url, "https://default.example/v1");
    assert_eq!(def_tri.model, "m-plain");
    assert_eq!(
        def_tri.key_h,
        SearchTriple::new("https://default.example/v1", "m-plain", "Bearer client-tok").key_h
    );
    assert!(def_tri.same_origin(&SearchTriple::new(
        "https://default.example/v1",
        "other-m",
        "Bearer client-tok"
    )));

    let fast_tri = predict_search_triple(&cfg, "Bearer client-tok", "fast_route")
        .expect("fast_route predicts");
    assert_eq!(fast_tri.url, "https://fast.example/v1");
    assert_eq!(fast_tri.model, "fast-m");
    assert_eq!(
        fast_tri.key_h,
        SearchTriple::new("https://fast.example/v1", "fast-m", "fast-key").key_h
    );

    let route_tri = predict_search_triple(&cfg, "Bearer client-tok", "claude-sonnet-4")
        .expect("wildcard route predicts");
    assert_eq!(route_tri.url, "https://route.example/v1");
    assert_eq!(route_tri.model, "kimi-k2");
    assert_eq!(
        route_tri.key_h,
        SearchTriple::new("https://route.example/v1", "kimi-k2", "route-key").key_h
    );

    let keep_tri = predict_search_triple(&cfg, "Bearer client-tok", "keep-1")
        .expect("url-less route falls back to default upstream");
    assert_eq!(keep_tri.url, "https://default.example/v1");
    assert_eq!(keep_tri.model, "keep-1");
    assert_eq!(
        keep_tri.key_h,
        SearchTriple::new("https://default.example/v1", "keep-1", "Bearer client-tok").key_h
    );

    // Empty upstream with no route hit -> None (Go returns nil; envelopes pass through unpredicted).
    let empty_cfg = p429_config::Config::default();
    assert!(predict_search_triple(&empty_cfg, "auth", "any-model").is_none());

    // Matched route with empty url AND empty default upstream -> None (responses.go:167-169).
    let route_no_url = support::parse_test_config(
        br#"{"upstream":"","routes":[{"pattern":"r-*","url":"","model":"m2"}]}"#,
    );
    assert!(predict_search_triple(&route_no_url, "auth", "r-1").is_none());

    // match_search_triple_for_request fast_model fills only an empty model.
    let m_fast = match_search_triple_for_request(&cfg, "", "Bearer client-tok", "fast_route")
        .expect("fast_model used when model empty");
    assert_eq!(m_fast.url, "https://fast.example/v1");
    let m_explicit =
        match_search_triple_for_request(&cfg, "m-explicit", "Bearer client-tok", "fast_route")
            .expect("explicit model wins");
    assert_eq!(m_explicit.url, "https://default.example/v1");
    assert_eq!(m_explicit.model, "m-explicit");
}

#[test]
fn test_contract_alpha_pure_helpers_and_model_queries() {
    assert_eq!(
        alpha_html_title("<html><head><TITLE class=\"x\">  Hello\n &amp; World </TITLE></head><body>x</body></html>"),
        "Hello & World"
    );
    assert_eq!(alpha_html_title("<html><body>no title</body></html>"), "");

    let text = alpha_html_to_text("<html><script>alert(1)</script><style>.s{color:red}</style><p>Hello &amp; <b>world</b></p></html>");
    assert_eq!(
        text, "Hello & world",
        "scripts/styles/tags stripped and entities decoded"
    );

    assert_eq!(
        alpha_find_snippets("abc", "   "),
        "No search pattern was provided."
    );
    assert_eq!(
        alpha_find_snippets("abc def", "xyz"),
        "No match for \"xyz\"."
    );
    assert_eq!(
        alpha_find_snippets("Rust", "(?i)rust"),
        "No match for \"(?i)rust\".",
        "alphaFindSnippets is literal case-insensitive search, not regex"
    );
    let s = alpha_find_snippets("Rust and RUST and rustacean", "rust");
    assert_eq!(
        s.matches("\n---\n").count(),
        2,
        "3 case-insensitive literal matches: {s}"
    );
    assert!(s.starts_with('…') && s.ends_with('…'));
    let many = vec!["needle"; 12].join(" ");
    let snips10 = alpha_find_snippets(&many, "needle");
    assert_eq!(
        snips10.matches("\n---\n").count(),
        9,
        "capped at 10 snippets (9 separators)"
    );

    assert_eq!(alpha_utc_offset_seconds("+03:00"), Some(10800));
    assert_eq!(alpha_utc_offset_seconds("-05:30"), Some(-19800));
    assert_eq!(alpha_utc_offset_seconds("+14:00"), Some(50400));
    for bad in ["+15:00", "+05:60", "05:00", "+5:00", "nonsense", ""] {
        assert_eq!(
            alpha_utc_offset_seconds(bad),
            None,
            "invalid offset {bad:?}"
        );
    }

    assert_eq!(
        alpha_time_at(0, ""),
        "Current time at UTC+00:00: 1970-01-01T00:00:00Z (Thursday)"
    );
    assert_eq!(
        alpha_time_at(0, "Z"),
        "Current time at UTC+00:00: 1970-01-01T00:00:00Z (Thursday)"
    );
    assert_eq!(
        alpha_time_at(0, "bad"),
        "Invalid UTC offset \"bad\" (expected the form +03:00)."
    );

    assert_eq!(
        alpha_literal_url("  https://example.com/a?x=1  ").unwrap(),
        "https://example.com/a?x=1"
    );
    for bad in ["turn0search0", "ftp://example.com/a", "http://", ""] {
        let err = alpha_literal_url(bad).expect_err("non-literal-http url rejected");
        assert!(
            err.to_string()
                .contains("only literal http(s) URLs are resolvable"),
            "error text explains literal-only rule: {err}"
        );
    }

    // alphaModelQueries: exact order, prefixes, hints, skips, and no-dedupe per Go search_endpoint.go:466-537.
    assert!(ti::alpha_model_queries(None).is_empty());
    let cmds: AlphaSearchCommands = serde_json::from_value(json!({
        "search_query": [
            {"q": " Go 1.25 ", "recency": 30, "domains": ["go.dev", "blog.go.dev"]},
            {"q": "   "},
            {"q": "dup"},
            {"q": "dup"}
        ],
        "literature_search_query": [{"q": " attention ", "recency": 7, "domains": ["arxiv.org"]}],
        "image_query": [{"q": " cats "}],
        "finance": [
            {"ticker": "AAPL", "type": "stock", "market": "NASDAQ"},
            {"ticker": ""}
        ],
        "weather": [
            {"location": "Paris", "start": "2026-01-01", "duration": 3},
            {"location": "Oslo", "duration": 0},
            {"location": ""}
        ],
        "sports": [
            {"league": "NBA", "team": "LAL"},
            {"league": "NBA"},
            {"league": "", "team": ""}
        ]
    }))
    .unwrap();
    let want_q = vec![
        "Go 1.25 (within the last 30 days; prefer these domains: go.dev, blog.go.dev)".to_string(),
        "dup".to_string(),
        "dup".to_string(),
        "scientific papers and primary sources: attention".to_string(),
        "images and descriptions: cats".to_string(),
        "current stock price for ticker AAPL in market NASDAQ".to_string(),
        "weather forecast for Paris starting 2026-01-01 for 3 days".to_string(),
        "weather forecast for Oslo".to_string(),
        "sports NBA LAL".to_string(),
    ];
    assert_eq!(ti::alpha_model_queries(Some(&cmds)), want_q, "Go alphaModelQueries exact list (literature drops recency/domains, sports needs >2 fields, no dedupe)");

    // alpha_search_input: string vs item-array vs invalid input (Go search_endpoint.go:644-671).
    let mk_req = |input: Value| -> AlphaSearchRequest {
        serde_json::from_value(json!({"model": "m", "input": input})).unwrap()
    };
    let s_in = ti::alpha_search_input(&mk_req(json!("recent question")), "PROMPT").unwrap();
    assert_eq!(
        s_in,
        json!([
            {"type": "message", "role": "user", "content": "recent question"},
            {"type": "message", "role": "user", "content": "PROMPT"}
        ])
    );
    let blank_in = ti::alpha_search_input(&mk_req(json!("   ")), "PROMPT").unwrap();
    assert_eq!(blank_in.as_array().map(|a| a.len()), Some(1));
    let arr_in = ti::alpha_search_input(
        &mk_req(json!([{"type":"message","role":"user","content":"a"}, "skip-non-obj"])),
        "P",
    )
    .unwrap();
    assert_eq!(
        arr_in.as_array().map(|a| a.len()),
        Some(2),
        "non-object items skipped like Go jsonutil.AsObj check"
    );
    assert!(
        ti::alpha_search_input(&mk_req(json!(42)), "P").is_err(),
        "numeric input fails string and array unmarshal"
    );
}

#[tokio::test]
async fn test_contract_alpha_direct_commands_local_fetch() {
    let html = "<!doctype html><html><head><title>Proxy Docs</title><style>.secret{color:red}</style></head><body><h1>Proxy429</h1><p>The install command is go test ./...</p><script>alert(1)</script></body></html>";
    let page = support::spawn_local_http(200, "text/html; charset=utf-8", html).await;
    let cmds: AlphaSearchCommands = serde_json::from_value(json!({
        "open": [{"ref_id": page.base_url}],
        "find": [{"ref_id": page.base_url, "pattern": "install"}],
        "time": [{"utc_offset": "+00:00"}]
    }))
    .unwrap();

    let (direct, urls) = tokio::time::timeout(
        Duration::from_secs(30),
        ti::run_alpha_direct_commands(Some(&cmds)),
    )
    .await
    .expect("run_alpha_direct_commands timed out");
    assert_eq!(
        urls,
        vec![page.base_url.clone(), page.base_url.clone()],
        "open and find each contribute ref_id URL; time contributes none"
    );
    assert!(
        direct.contains(&format!("Opened {} (Proxy Docs):", page.base_url)),
        "open header: {direct}"
    );
    assert!(
        direct.contains(&format!("Matches in {} (Proxy Docs):", page.base_url)),
        "find header: {direct}"
    );
    assert!(direct.contains("install command is go test"));
    assert!(
        direct.contains("Current time at UTC+00:00"),
        "time command rendered in direct output: {direct}"
    );
    assert!(!direct.contains("alert(1)"));
    assert!(!direct.contains(".secret"));

    let (none_direct, none_urls) = ti::run_alpha_direct_commands(None).await;
    assert_eq!(none_direct, "");
    assert!(none_urls.is_empty());
}

async fn ah_call(
    ah: &NextHandler,
    method: &str,
    remote: &str,
    body: impl Into<bytes::Bytes>,
) -> (u16, HeaderMap, String) {
    let req = support::proxy_req_with_remote(method, "/v1/alpha/search", remote, body);
    tokio::time::timeout(Duration::from_secs(60), support::call_next_string(ah, req))
        .await
        .expect("alpha handler timed out")
}

#[tokio::test]
async fn test_contract_alpha_endpoint_http_matrix() {
    // 1. Guards: non-local 403, HEAD 200, non-POST 405, oversized 413, invalid JSON 400, model required 400.
    let next_guard = support::mock_next(support::MockNextReply::json_status(500, "{}"));
    let ah = alpha_search_handler(support::test_translate_state(), next_guard);
    let local = "127.0.0.1:5555";

    let (st, h, b) = ah_call(&ah, "POST", "10.0.0.1:1234", "{}").await;
    assert_plain_error(403, st, &h, b.as_bytes(), LOCAL_ONLY_403);

    let (st, _h, b) = ah_call(&ah, "HEAD", local, "").await;
    assert_eq!(st, 200);
    assert!(b.is_empty(), "HEAD returns empty body");

    for m in ["GET", "PUT", "PATCH", "DELETE", "OPTIONS"] {
        let (st, h, b) = ah_call(&ah, m, local, "").await;
        assert_plain_error(405, st, &h, b.as_bytes(), ONLY_POST_405);
    }

    let too_big = vec![b'a'; ti::ALPHA_SEARCH_MAX_BODY + 1];
    let (st, h, b) = ah_call(&ah, "POST", local, too_big).await;
    assert_plain_error(413, st, &h, b.as_bytes(), "request body too large\n");

    let (st, h, b) = ah_call(&ah, "POST", local, "{bad").await;
    assert_eq!(st, 400);
    assert_eq!(header_str(&h, "content-type"), PLAIN_CT);
    assert_eq!(header_str(&h, "x-content-type-options"), "nosniff");
    assert!(
        b.starts_with("invalid JSON: ") && b.ends_with('\n'),
        "invalid JSON 400 text: {b:?}"
    );

    for body in [
        r#"{"model":""}"#,
        r#"{"model":"  \t\n "}"#,
        r#"{}"#,
        r#"null"#,
    ] {
        let (st, h, b) = ah_call(&ah, "POST", local, body).await;
        assert_plain_error(400, st, &h, b.as_bytes(), "model is required\n");
    }

    for body in [
        r#"{"model":"m"}"#,
        r#"{"model":"m","commands":null}"#,
        r#"{"model":"m","commands":{"search_query":[{"q":"  "}]}}"#,
    ] {
        let (st, h, b) = ah_call(&ah, "POST", local, body).await;
        assert_plain_error(
            400,
            st,
            &h,
            b.as_bytes(),
            "no supported search command in the request\n",
        );
    }

    // Screenshot-only direct command produces text and nil results -> `"results":null` exact JSON.
    let (st, h, b) = ah_call(
        &ah,
        "POST",
        local,
        r#"{"model":"m","commands":{"screenshot":[{"ref_id":"ref1","pageno":2}]}}"#,
    )
    .await;
    assert_eq!(st, 200, "screenshot command returns 200 text: {b}");
    assert_eq!(header_str(&h, "content-type"), "application/json");
    assert!(
        b.contains("\"results\":null"),
        "nil results serializes as JSON null: {b}"
    );
    assert!(b.ends_with('\n'));

    // 2. Empty model text with source URLs -> `"The search completed; sources:"` fallback.
    let sse_sources_only = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_src\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"call_s1\",\"name\":\"web_search\",\"input\":{\"query\":\"q\"}}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"web_search_tool_result\",\"tool_use_id\":\"call_s1\",\"content\":[{\"type\":\"web_search_result\",\"title\":\"T\",\"url\":\"https://example.com/src1\"}]}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let ah_sources = alpha_search_handler(
        support::test_translate_state(),
        support::mock_next(support::MockNextReply::sse(sse_sources_only)),
    );
    let (st, h, raw) = support::call_next(
        &ah_sources,
        support::proxy_req_with_remote(
            "POST",
            "/v1/alpha/search",
            local,
            r#"{"model":"m","commands":{"search_query":[{"q":"q"}]}}"#,
        ),
        64 << 20,
    )
    .await
    .unwrap();
    assert_eq!(
        st,
        200,
        "sources fallback status: {}",
        String::from_utf8_lossy(&raw)
    );
    assert_eq!(header_str(&h, "content-type"), "application/json");
    assert_eq!(support::top_level_keys(&raw), vec!["output", "results"]);
    let v: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(
        v["output"].as_str(),
        Some("The search completed; sources:\n- https://example.com/src1"),
        "sources-only fallback text: {v}"
    );
    assert_eq!(
        v["results"],
        json!([{"type": "text_result", "ref_id": "https://example.com/src1", "url": "https://example.com/src1"}])
    );

    // 3. Upstream failure -> 502 plain text with nosniff (both non-200 HTTP and Err(next)).
    let ah_500 = alpha_search_handler(
        support::test_translate_state(),
        support::mock_next(support::MockNextReply::json_status(
            500,
            "{\"error\":{\"message\":\"upstream boom\",\"type\":\"server_error\"}}",
        )),
    );
    let (st, h, b) = ah_call(
        &ah_500,
        "POST",
        local,
        r#"{"model":"m","commands":{"search_query":[{"q":"q"}]}}"#,
    )
    .await;
    assert_eq!(st, 502, "upstream HTTP 500 surfaces as 502, body={b}");
    assert_eq!(header_str(&h, "content-type"), PLAIN_CT);
    assert_eq!(header_str(&h, "x-content-type-options"), "nosniff");
    assert!(
        b.starts_with("search upstream failed: ") && b.ends_with('\n'),
        "502 body shape: {b:?}"
    );
    assert!(
        b.contains("HTTP 500"),
        "502 error includes inner HTTP status: {b}"
    );

    let ah_err = alpha_search_handler(
        support::test_translate_state(),
        support::mock_next(support::MockNextReply::error(
            "dial tcp 127.0.0.1:9: connectex: connection refused",
        )),
    );
    let (st, h, b) = ah_call(
        &ah_err,
        "POST",
        local,
        r#"{"model":"m","commands":{"search_query":[{"q":"q"}]}}"#,
    )
    .await;
    assert_eq!(st, 502, "upstream transport Err surfaces as 502, body={b}");
    assert_eq!(header_str(&h, "content-type"), PLAIN_CT);
    assert_eq!(header_str(&h, "x-content-type-options"), "nosniff");
    assert!(b.starts_with("search upstream failed: ") && b.ends_with('\n'));

    // 4. Success JSON formatting: exact Content-Type, sorted keys, HTML escaping, single trailing newline.
    let text_with_html = "Result <tag> & more";
    let sse_html = format!(
        "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_h\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}}}\n\n\
         event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n\
         event: content_block_delta\ndata: {}\n\n\
         event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
         event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":2}}}}\n\n\
         event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        serde_json::to_string(&json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text_with_html}})).unwrap()
    );
    let ah_html = alpha_search_handler(
        support::test_translate_state(),
        support::mock_next(support::MockNextReply::sse(sse_html)),
    );
    let (st, h, raw_bytes) = support::call_next(
        &ah_html,
        support::proxy_req_with_remote(
            "POST",
            "/v1/alpha/search",
            local,
            r#"{"model":"m","commands":{"search_query":[{"q":"html"}]}}"#,
        ),
        64 << 20,
    )
    .await
    .unwrap();
    assert_eq!(
        st,
        200,
        "html text search 200: {}",
        String::from_utf8_lossy(&raw_bytes)
    );
    assert_eq!(
        header_str(&h, "content-type"),
        "application/json",
        "NO charset=utf-8"
    );
    assert_eq!(
        support::top_level_keys(&raw_bytes),
        vec!["output", "results"],
        "outer keys sorted output before results"
    );
    assert!(raw_bytes.ends_with(b"\n"));
    assert!(
        !raw_bytes[..raw_bytes.len() - 1].contains(&b'\n'),
        "json.NewEncoder emits compact single-line JSON plus one newline"
    );
    let body_str = String::from_utf8(raw_bytes.clone()).unwrap();
    assert!(
        body_str.contains("\\u003ctag\\u003e") && body_str.contains("\\u0026"),
        "Go Encoder HTML escaping applied: {body_str}"
    );
    assert!(
        !body_str.contains("<tag>"),
        "raw '<' must be escaped: {body_str}"
    );
    let parsed: Value = serde_json::from_slice(&raw_bytes).unwrap();
    assert!(
        parsed["output"]
            .as_str()
            .unwrap_or("")
            .contains("<tag> & more"),
        "unmarshaled JSON recovers original text"
    );
}
