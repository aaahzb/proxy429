use crate::support::*;

fn retry_cfg(
    route_base: &str,
    max_retries: i64,
    total_budget_s: f64,
    base_delay_s: f64,
    max_delay_s: f64,
    retry_status_codes: Vec<i64>,
) -> Config {
    Config {
        upstream: "http://no-default.example.com".to_string(),
        max_retries,
        total_budget_s,
        base_delay_s,
        max_delay_s,
        retry_status_codes,
        ping_interval_s: 0.03,
        recent_sample_window: 5,
        routes: vec![RouteRule {
            pattern: "*".to_string(),
            url: route_base.to_string(),
            api: "sk-x".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    }
}

fn find_model_row(v: &Value, model: &str) -> Option<Value> {
    match v {
        Value::Object(m) => {
            if m.get("model").and_then(|x| x.as_str()) == Some(model) {
                return Some(v.clone());
            }
            for c in m.values() {
                if let Some(row) = find_model_row(c, model) {
                    return Some(row);
                }
            }
            None
        }
        Value::Array(arr) => {
            for c in arr {
                if let Some(row) = find_model_row(c, model) {
                    return Some(row);
                }
            }
            None
        }
        _ => None,
    }
}

async fn recent_row_with_model(rig: &ProxyRig, model: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let raw = recent_flights_json(&rig.app).await;
        if let Ok(tree) = serde_json::from_str::<Value>(&raw) {
            if let Some(row) = find_model_row(&tree, model) {
                return row;
            }
        }
        if Instant::now() >= deadline {
            panic!("no finished flight for model {:?} appeared", model);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn test_non_retryable_status_does_not_burn_budget() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            400,
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"The content[].thinking in the thinking mode must be passed back to the API."}}"#,
        )
    })
    .await;
    rig.app
        .config
        .store(retry_cfg(&mock.base_url, 10, 180.0, 0.5, 2.0, Vec::new()));
    let srv = serve_handler(&rig.app).await;

    let start = Instant::now();
    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(
            &srv.endpoint("/v1/messages"),
            r#"{"model":"m","messages":[]}"#,
        ),
    )
    .await
    .expect("request failed: timeout");
    let elapsed = start.elapsed();
    assert!(
        !(elapsed > Duration::from_secs(5)),
        "a deterministic 400 must pass through immediately, took {:?} of a 180s budget",
        elapsed
    );
    assert_eq!(
        resp.status, 400,
        "client status = {}, want 400",
        resp.status
    );
    let ct = resp.header("content-type");
    assert_eq!(
        ct, "application/json",
        "the upstream Content-Type must be copied, got {:?}",
        ct
    );
    let text = resp.text();
    assert!(
        text.contains("invalid_request_error"),
        "the upstream error body must reach the client, got: {}",
        text
    );
    let hits = mock.hit_count();
    assert_eq!(hits, 1, "upstream should be hit exactly once, got {}", hits);
}

#[tokio::test]
async fn test_retryable_status_still_retries() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            429,
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
        )
    })
    .await;
    rig.app
        .config
        .store(retry_cfg(&mock.base_url, 1, 10.0, 0.01, 0.02, vec![429]));
    let srv = serve_handler(&rig.app).await;

    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(
            &srv.endpoint("/v1/messages"),
            r#"{"model":"m","messages":[]}"#,
        ),
    )
    .await
    .expect("request failed: timeout");
    let text = resp.text();
    let hits = mock.hit_count();
    assert_eq!(
        hits, 2,
        "a retryable 429 should be retried once (2 attempts), got {}",
        hits
    );
    assert_eq!(
        resp.status, 429,
        "non-stream retry exhaustion must return upstream's real HTTP 429, got {} body: {}",
        resp.status, text
    );
    assert!(
        resp.header("content-type").contains("application/json"),
        "non-stream retry exhaustion must keep application/json, got {:?}",
        resp.header("content-type")
    );
    assert!(
        text.contains("rate_limit_error") && text.contains("slow down"),
        "non-stream retry exhaustion must pass through the real upstream JSON error, got: {}",
        text
    );
    assert!(
        !text.contains("event: ping")
            && !text.contains("event: error")
            && !text.contains("overloaded_error"),
        "non-stream retry must never emit SSE keepalive or SSE error frames, got: {}",
        text
    );
}

#[tokio::test]
async fn test_overloaded_529_error_body_still_retried() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            529,
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
        )
    })
    .await;
    rig.app.config.store(retry_cfg(
        &mock.base_url,
        1,
        10.0,
        0.01,
        0.02,
        vec![429, 500, 502, 503, 504],
    ));
    let srv = serve_handler(&rig.app).await;

    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(
            &srv.endpoint("/v1/messages"),
            r#"{"model":"m","messages":[]}"#,
        ),
    )
    .await
    .expect("request failed: timeout");
    let _ = resp.text();
    let hits = mock.hit_count();
    assert_eq!(
        hits, 2,
        "an overloaded 529 error body must still be retried (2 attempts), got {}",
        hits
    );
}

#[tokio::test]
async fn test_transient_429_error_body_retried_without_status_list() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let mock = spawn_sync_upstream(|_req| {
        MockResp::json(
            429,
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
        )
    })
    .await;
    rig.app
        .config
        .store(retry_cfg(&mock.base_url, 1, 10.0, 0.01, 0.02, Vec::new()));
    let srv = serve_handler(&rig.app).await;

    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(
            &srv.endpoint("/v1/messages"),
            r#"{"model":"m","messages":[]}"#,
        ),
    )
    .await
    .expect("request failed: timeout");
    let _ = resp.text();
    let hits = mock.hit_count();
    assert_eq!(
        hits, 2,
        "a 429 error body must still be retried without retry_status_codes (2 attempts), got {}",
        hits
    );
}

#[tokio::test]
async fn test_fast_fail_after_keepalive_records_upstream_status() {
    let rig = ProxyRig::new();
    reset_stats(&rig.app);
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_c = hits.clone();
    let mock = spawn_custom_upstream(move |_req| {
        let n = hits_c.fetch_add(1, Ordering::SeqCst);
        async move {
            if n == 0 {
                MockResp::json(
                    429,
                    r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
                )
            } else {
                MockResp::json(
                    400,
                    r#"{"type":"error","error":{"type":"invalid_request_error","message":"bad thinking history"}}"#,
                )
            }
        }
    })
    .await;
    rig.app
        .config
        .store(retry_cfg(&mock.base_url, 5, 10.0, 0.01, 0.02, vec![429]));
    let srv = serve_handler(&rig.app).await;

    let resp = tokio::time::timeout(
        Duration::from_secs(30),
        http_post_json(
            &srv.endpoint("/v1/messages"),
            r#"{"model":"keepalive-400","messages":[]}"#,
        ),
    )
    .await
    .expect("request failed: timeout");
    let text = resp.text();
    let hits_now = hits.load(Ordering::SeqCst);
    assert_eq!(
        hits_now, 2,
        "upstream attempts = {}, want 2 (429 retried, 400 fast-failed)",
        hits_now
    );
    assert_eq!(
        resp.status, 400,
        "non-stream fast-fail must pass through real HTTP 400, got {} body: {}",
        resp.status, text
    );
    assert!(
        text.contains("invalid_request_error") && text.contains("bad thinking history"),
        "non-stream fast-fail must carry the original upstream JSON body, got: {}",
        text
    );
    let n = text.matches("event: error").count();
    assert_eq!(
        n, 0,
        "non-stream client must never receive SSE error frames, got {}: {}",
        n, text
    );
    assert!(
        !text.contains("event: ping"),
        "non-stream retry before 400 must not emit keepalive pings: {}",
        text
    );

    let row = recent_row_with_model(&rig, "keepalive-400").await;
    let status = row.get("status").and_then(|v| v.as_f64()).unwrap_or(0.0);
    assert_eq!(
        status,
        400.0,
        "the finished flight must record the real upstream status 400, got {:?}",
        row.get("status")
    );
    let gave_up = row.get("gaveUp").and_then(|v| v.as_bool()).unwrap_or(false);
    assert!(
        !gave_up,
        "a fast-failed deterministic 4xx is not a spent retry budget; the row must not claim [retries exhausted]"
    );
}
