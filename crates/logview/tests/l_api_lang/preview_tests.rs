use crate::support::*;
use p429_logview as lv;

async fn preview_call(
    state: &p429_logview::LogviewState,
    method: &str,
    remote: &str,
    body: &str,
) -> RespOut {
    call_handle(
        state,
        method,
        lv::LAZY_PREVIEW_PATH,
        &[],
        body.as_bytes(),
        remote,
    )
    .await
}

// Ports internal/logview/preview_test.go:14-61 (TestLazyApplyPreviewHandler).
#[tokio::test]
async fn test_lazy_apply_preview_handler() {
    const VALID: &str = r#"{"upstream":"http://u","lazyApply":{"text_only":true},"routes":[{"pattern":"a","url":"http://a"}]}"#;
    let rig = new_rig();
    let cfg_path = rig.config.current_config_path();
    let cfg_before = std::fs::read(&cfg_path).unwrap();
    let reload_before = rig.reload_call_count();
    let state = &rig.state;

    let rec = preview_call(state, "POST", "127.0.0.1:1", VALID).await;
    assert_eq!(
        rec.status,
        200,
        "valid preview status = {}, body {}",
        rec.status,
        rec.text()
    );
    assert_eq!(rec.header("Cache-Control").as_deref(), Some("no-store"));
    assert_eq!(
        rec.header("Content-Type").as_deref(),
        Some("application/json; charset=utf-8")
    );
    assert!(
        rec.text().contains(r#""text_only":true"#),
        "preview should contain the materialized field:\n{}",
        rec.text()
    );
    assert!(
        p429_config::materialize_lazy_apply(&rec.body).is_ok(),
        "preview output should itself be valid"
    );
    assert_eq!(
        std::fs::read(&cfg_path).unwrap(),
        cfg_before,
        "preview must not write config file"
    );
    assert_eq!(
        rig.reload_call_count(),
        reload_before,
        "preview must not trigger reload"
    );

    let rec_get = preview_call(state, "GET", "127.0.0.1:1", "").await;
    assert_eq!(
        rec_get.status, 405,
        "GET status = {}, want 405",
        rec_get.status
    );
    assert_eq!(rec_get.header("Allow").as_deref(), Some("POST"));
    assert_eq!(rec_get.text(), "POST only\n");

    let rec_remote = preview_call(state, "POST", "192.168.1.5:1", VALID).await;
    assert_eq!(
        rec_remote.status, 403,
        "remote status = {}, want 403",
        rec_remote.status
    );
    assert_eq!(rec_remote.text(), "forbidden (local only)\n");

    let rec_bad = preview_call(state, "POST", "127.0.0.1:1", r#"{"upstream":"#).await;
    assert_eq!(
        rec_bad.status, 400,
        "invalid config status = {}",
        rec_bad.status
    );
    assert!(
        rec_bad.text().contains("invalid config"),
        "invalid config body = {:?}, want invalid config",
        rec_bad.text()
    );
    assert_eq!(std::fs::read(&cfg_path).unwrap(), cfg_before);
    assert_eq!(rig.reload_call_count(), reload_before);

    // No lazyApply: the preview returns the editor text unchanged.
    let no_lazy = r#"{"upstream":"http://u"}"#;
    let rec_nolazy = preview_call(state, "POST", "127.0.0.1:1", no_lazy).await;
    assert_eq!(
        rec_nolazy.status,
        200,
        "no-lazy preview status = {}, body {}",
        rec_nolazy.status,
        rec_nolazy.text()
    );
    let top: serde_json::Value =
        serde_json::from_slice(&rec_nolazy.body).expect("no-lazy preview is JSON");
    assert!(top.is_object(), "no-lazy preview is JSON object: {top}");
    assert!(
        top.get("lazyApply").is_none(),
        "no-lazy preview must not invent a lazyApply object"
    );
    assert_eq!(rec_nolazy.text(), no_lazy);
}
