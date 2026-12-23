use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, Command};

struct MockProc {
    child: Child,
    base_url: String,
}

impl Drop for MockProc {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

async fn spawn_mock() -> MockProc {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mock429"));
    cmd.env("MOCK429_LISTEN", "127.0.0.1:0")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd.spawn().expect("spawn mock429");
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(15), reader.read_line(&mut line))
        .await
        .expect("mock startup line timeout")
        .expect("read mock startup line");
    assert!(line.contains("监听 "), "unexpected startup line: {line}");
    let addr = line
        .split("监听 ")
        .nth(1)
        .and_then(|s| s.split_whitespace().next())
        .expect("addr token")
        .to_string();
    tokio::spawn(async move {
        let mut r = reader;
        let mut buf = [0u8; 1024];
        while let Ok(n) = r.read(&mut buf).await {
            if n == 0 {
                break;
            }
        }
    });
    MockProc {
        child,
        base_url: format!("http://{addr}"),
    }
}

fn parse_sse(raw: &str) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for block in raw.replace("\r\n", "\n").split("\n\n") {
        if block.trim().is_empty() {
            continue;
        }
        let mut ev = String::new();
        let mut data = String::new();
        for line in block.lines() {
            if let Some(r) = line.strip_prefix("event: ") {
                ev = r.to_string();
            } else if let Some(r) = line.strip_prefix("data: ") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(r);
            }
        }
        let v = serde_json::from_str(&data).unwrap_or(Value::String(data));
        out.push((ev, v));
    }
    out
}

#[tokio::test]
async fn mock_default_429_and_query_override() {
    let m = spawn_mock().await;
    let client = reqwest::Client::new();
    let r = client
        .post(format!("{}/v1/messages", m.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 429);
    assert_eq!(r.headers().get("retry-after").unwrap(), "1");
    assert_eq!(r.headers().get("content-type").unwrap(), "application/json");
    assert_eq!(
        r.text().await.unwrap(),
        "{\"error\":{\"type\":\"rate_limit_error\",\"message\":\"mock 429\"}}"
    );

    let r2 = client
        .post(format!("{}/anything?mode=bodyerr", m.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), 200);
    assert_eq!(
        r2.headers().get("content-type").unwrap(),
        "text/event-stream"
    );
    assert_eq!(
        r2.text().await.unwrap(),
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"rate limited\"}}\n\n"
    );
}

#[tokio::test]
async fn mock_ok_streams_blocks_and_echoes_model() {
    let m = spawn_mock().await;
    let client = reqwest::Client::new();
    let r = client
        .post(format!("{}/ok/v1/messages", m.base_url))
        .body("{\"model\":\"my-model\",\"max_tokens\":32}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let raw = r.text().await.unwrap();
    let evs = parse_sse(&raw);
    assert_eq!(evs[0].0, "message_start");
    assert_eq!(evs[0].1["message"]["model"], "my-model");
    assert_eq!(evs[0].1["message"]["usage"]["cache_read_input_tokens"], 5);
    assert_eq!(evs[1].1["content_block"]["type"], "text");

    let deltas: Vec<&Value> = evs
        .iter()
        .filter(|(e, _)| e == "content_block_delta")
        .map(|(_, v)| v)
        .collect();
    assert_eq!(deltas.len(), 5);
    assert!(deltas.iter().all(|d| d["delta"]["text"] == "hello"));

    let md: Vec<u64> = evs
        .iter()
        .filter(|(e, _)| e == "message_delta")
        .map(|(_, v)| v["usage"]["output_tokens"].as_u64().unwrap())
        .collect();
    assert_eq!(md, vec![10, 20, 30, 40, 50]);
    assert_eq!(evs.last().unwrap().0, "message_stop");
}

#[tokio::test]
async fn mock_slow_holds_after_message_start() {
    let m = spawn_mock().await;
    let client = reqwest::Client::new();
    let t0 = Instant::now();
    let mut r = client
        .get(format!("{}/slow/", m.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let first = tokio::time::timeout(Duration::from_millis(800), r.chunk())
        .await
        .expect("message_start should arrive immediately")
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&first).contains("message_start"));
    assert!(t0.elapsed() < Duration::from_secs(1));

    let next = tokio::time::timeout(Duration::from_secs(4), r.chunk())
        .await
        .expect("next chunk should arrive after hold")
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&next).contains("content_block_start"));
    assert!(
        t0.elapsed() >= Duration::from_millis(1400),
        "slow hold must be ~1.5s, measured {:?}",
        t0.elapsed()
    );
}

#[tokio::test]
async fn mock_think_and_search_modes_match_go() {
    let m = spawn_mock().await;
    let client = reqwest::Client::new();

    let think_raw = client
        .post(format!("{}/think/v1/messages", m.base_url))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let tev = parse_sse(&think_raw);
    assert_eq!(tev[0].1["message"]["usage"]["input_tokens"], 10);
    assert!(
        tev[0].1["message"].get("model").is_none(),
        "no model key when request has no model"
    );
    assert_eq!(tev[1].1["index"], 0);
    assert_eq!(tev[1].1["content_block"]["type"], "thinking");
    assert!(tev.iter().any(|(e, v)| e == "content_block_delta"
        && v["delta"]["type"] == "signature_delta"
        && v["delta"]["signature"] == "sig123"));
    let text_deltas = tev
        .iter()
        .filter(|(e, v)| e == "content_block_delta" && v["delta"]["type"] == "text_delta")
        .count();
    assert_eq!(text_deltas, 3);
    assert!(tev
        .iter()
        .any(|(e, v)| e == "content_block_delta" && v["index"] == 1));

    let sr_raw = client
        .post(format!("{}/search/v1/messages", m.base_url))
        .body("{\"model\":\"s-model\"}")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let sev = parse_sse(&sr_raw);
    assert_eq!(sev[0].1["message"]["model"], "s-model");
    let kinds: Vec<&str> = sev
        .iter()
        .filter(|(e, _)| e == "content_block_start")
        .map(|(_, v)| v["content_block"]["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        vec![
            "thinking",
            "server_tool_use",
            "web_search_tool_result",
            "text"
        ]
    );
    assert!(sr_raw.contains("srvtoolu_smoke"));
    assert!(sr_raw.contains("Smoke Result"));
    assert!(sr_raw.contains("https://example.com/smoke"));
    assert!(sr_raw.contains("Result 1: smoke summary 😀"));
    assert!(sr_raw.contains("\"stop_reason\":\"end_turn\""));
}
