#![allow(dead_code)]

mod support;

use std::ffi::OsString;
use std::time::{Duration, SystemTime};

use p429_logview as lv;
use p429_recorder::{FinishedFlight, Flight};
use serde_json::{json, Value};
use support::*;

#[tokio::test]
async fn test_token_cap_drop_snapshots_and_api_json_surfaces() {
    let now = SystemTime::now();
    let f1 = Flight::new(7, now);
    f1.with_inner(|i| {
        i.orig_model = "cap-model".to_string();
        i.target_model = "cap-model".to_string();
    });
    f1.set_token_cap_drop("131072->64000");
    assert_eq!(f1.snapshot().token_cap_drop, "131072->64000");
    assert_eq!(f1.light_snapshot().token_cap_drop, "131072->64000");

    let f2 = Flight::new(8, now);
    f2.with_inner(|i| {
        i.orig_model = "plain-model".to_string();
    });
    assert_eq!(f2.snapshot().token_cap_drop, "");
    assert_eq!(f2.light_snapshot().token_cap_drop, "");

    let rig = new_rig();
    rig.recorder.register(f1);
    rig.recorder.register(f2);

    let data_resp = call_handle(
        &rig.state,
        "GET",
        "/__logs/data",
        &[],
        &[],
        "127.0.0.1:1234",
    )
    .await;
    assert_eq!(
        data_resp.status,
        200,
        "logData status: {}",
        data_resp.text()
    );
    let d: Value = serde_json::from_slice(&data_resp.body).unwrap();
    let flights = d["flights"].as_array().expect("flights array");
    let row7 = flights
        .iter()
        .find(|r| r["id"] == json!(7))
        .expect("active row 7");
    let row8 = flights
        .iter()
        .find(|r| r["id"] == json!(8))
        .expect("active row 8");
    assert_eq!(
        row7["tokenCapDrop"],
        json!("131072->64000"),
        "active flight tokenCapDrop: {row7}"
    );
    assert!(
        row8.get("tokenCapDrop").is_none(),
        "non-downgraded active flight omits tokenCapDrop: {row8}"
    );

    rig.recorder.finished.replace_rows_for_test(vec![
        FinishedFlight {
            id: 7,
            orig_model: "cap-model".to_string(),
            model: "cap-model".to_string(),
            token_cap_drop: "131072->64000".to_string(),
            ..FinishedFlight::default()
        },
        FinishedFlight {
            id: 8,
            orig_model: "plain-model".to_string(),
            model: "plain-model".to_string(),
            ..FinishedFlight::default()
        },
    ]);
    let rf = call_local(&rig.state, "GET", "/__recentflights", &[]).await;
    assert_eq!(rf.status, 200, "recentflights: {}", rf.text());
    let rj: Value = serde_json::from_slice(&rf.body).unwrap();
    let list = rj["list"].as_array().unwrap();
    let r7 = list
        .iter()
        .find(|r| r["id"] == json!(7))
        .expect("finished 7");
    let r8 = list
        .iter()
        .find(|r| r["id"] == json!(8))
        .expect("finished 8");
    assert_eq!(r7["tokenCapDrop"], json!("131072->64000"));
    assert_eq!(r8["tokenCapDrop"], json!(""));
}

#[tokio::test]
async fn test_model_cell_cap_drop_badge_render_zh_and_en() {
    let node = p429_testkit::node_exe().expect("node.exe must be available");
    assert_eq!(
        lv::en_html_repl().len(),
        279,
        "en_html_repl stays 279 pairs"
    );

    let zh_html = lv::LOG_VIEWER_HTML;
    let en_html = lv::render_log_viewer_en(zh_html);

    for (label, html) in [("zh", zh_html.to_string()), ("en", en_html)] {
        let model_cell = lv::extract_js_func(&html, "modelCell").expect("modelCell fn");
        let route_tag = lv::extract_js_func(&html, "routeTag").expect("routeTag fn");
        let esc_fn = lv::extract_js_func(&html, "esc").expect("esc fn");
        let esc_attr_fn = r#"function escAttr(s){ return esc(s).replace(/"/g,'&quot;'); }"#;

        let harness = format!(
            r#"{esc_fn}
{esc_attr_fn}
function modelChainHtml(f){{ return esc(f.origModel || 'm'); }}
{route_tag}
{model_cell}
const plain = modelCell({{origModel:'m', routeReason:1}});
const emptyDrop = modelCell({{origModel:'m', routeReason:1, tokenCapDrop:''}});
const drop = modelCell({{origModel:'m', routeReason:1, tokenCapDrop:'131072->64000'}});
const full = modelCell({{origModel:'m', routeReason:1, countTokens:true, stripped:2, tokenCapDrop:'131072->64000', tools:'Read*1'}});
const fullStrip = full.indexOf('[剥');
const fullStripEn = full.indexOf('[strip');
const stripIdx = fullStrip >= 0 ? fullStrip : fullStripEn;
process.stdout.write(JSON.stringify({{plain, emptyDrop, drop, full, ctIdx: full.indexOf('count_tokens'), stripIdx: stripIdx, capIdx: full.indexOf('[cap '), toolIdx: full.indexOf('margin:0 2px">|')}}));
"#
        );
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("cap_badge.js");
        std::fs::write(&path, harness.as_bytes()).unwrap();
        let env = p429_testkit::child_env_base(&[]);
        let out = p429_testkit::run_command_timeout(
            node.as_os_str(),
            &[OsString::from(path.as_os_str())],
            &env,
            Some(dir.path()),
            &[],
            Duration::from_secs(30),
        )
        .await
        .expect("run node harness");
        assert!(
            out.status.success(),
            "{label} node failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["plain"], json!("<td>m</td>"), "{label} plain unchanged");
        assert_eq!(
            v["emptyDrop"],
            json!("<td>m</td>"),
            "{label} empty drop omitted"
        );
        let drop_s = v["drop"].as_str().unwrap();
        assert!(
            drop_s.contains("color:#e5c07b")
                && drop_s.contains("[cap 131072")
                && drop_s.contains("64000]")
                && !drop_s.contains("<br"),
            "{label} drop badge text wrong: {drop_s}"
        );
        assert_eq!(
            drop_s,
            "<td>m<span style=\"color:#e5c07b\" title=\"max_tokens 131072-&gt;64000\">[cap 131072-&gt;64000]</span></td>",
            "{label} exact drop badge markup"
        );
        assert!(v["ctIdx"].as_i64().unwrap() < v["stripIdx"].as_i64().unwrap());
        assert!(v["stripIdx"].as_i64().unwrap() < v["capIdx"].as_i64().unwrap());
        assert!(
            v["capIdx"].as_i64().unwrap() < v["toolIdx"].as_i64().unwrap(),
            "cap badge must sit before the tool pipe: {v}"
        );
    }
}
