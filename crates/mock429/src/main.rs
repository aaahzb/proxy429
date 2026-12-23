use std::io::Write as _;
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use axum::Router;
use bytes::Bytes;
use serde::de::{IgnoredAny, MapAccess, Visitor};

fn query_get(raw: Option<&str>, key: &str) -> String {
    let Some(q) = raw else { return String::new() };
    for pair in q.split('&') {
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        if url_decode(k) == key {
            return url_decode(v);
        }
    }
    String::new()
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(b) = u8::from_str_radix(hex, 16) {
                out.push(b);
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn top_keys(body: &[u8]) -> Vec<String> {
    struct KeysVisitor;
    impl<'de> Visitor<'de> for KeysVisitor {
        type Value = Vec<String>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("top-level object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut keys = Vec::new();
            while let Some(k) = map.next_key::<String>()? {
                keys.push(k);
                map.next_value::<IgnoredAny>()?;
            }
            Ok(keys)
        }
    }
    use serde::Deserializer as _;
    let mut de = serde_json::Deserializer::from_slice(body);
    de.deserialize_map(KeysVisitor).unwrap_or_default()
}

fn go_val(v: Option<&serde_json::Value>) -> String {
    match v {
        None | Some(serde_json::Value::Null) => "<nil>".to_string(),
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn sse_response(
    stream: impl futures::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
) -> Response {
    let mut h = HeaderMap::new();
    h.insert(
        "content-type",
        HeaderValue::from_static("text/event-stream"),
    );
    let mut resp = Response::new(Body::from_stream(stream));
    *resp.status_mut() = StatusCode::OK;
    *resp.headers_mut() = h;
    resp
}

fn ev(name: &str, data: &str) -> Bytes {
    Bytes::from(format!("event: {name}\ndata: {data}\n\n"))
}

fn msg_start(model: &str, cache_usage: bool) -> String {
    let usage = if cache_usage {
        r#""usage":{"input_tokens":10,"cache_read_input_tokens":5,"cache_creation_input_tokens":3,"output_tokens":1}"#
    } else {
        r#""usage":{"input_tokens":10,"output_tokens":1}"#
    };
    if model.is_empty() {
        format!(r#"{{"type":"message_start","message":{{{usage}}}}}"#)
    } else {
        let m = serde_json::to_string(model).unwrap_or_default();
        format!(r#"{{"type":"message_start","message":{{"model":{m},{usage}}}}}"#)
    }
}

async fn handler(req: axum::extract::Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let raw_q = req.uri().query().map(|s| s.to_string());
    let body = match axum::body::to_bytes(req.into_body(), 64 << 20).await {
        Ok(b) => b,
        Err(_) => Bytes::new(),
    };

    let mut mode = query_get(raw_q.as_deref(), "mode");
    if mode.is_empty() {
        mode = if path.starts_with("/ok/") {
            "ok".into()
        } else if path.starts_with("/think/") {
            "think".into()
        } else if path.starts_with("/bodyerr/") {
            "bodyerr".into()
        } else if path.starts_with("/search/") {
            "search".into()
        } else if path.starts_with("/slow/") {
            "slow".into()
        } else {
            "429".into()
        };
    }

    let parsed: serde_json::Value =
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
    if parsed.is_object() {
        let m = parsed.get("thinking");
        let e = parsed.get("reasoning_effort");
        let mt = parsed.get("max_tokens");
        eprintln!(
            "[MOCK] 收到 {} {} mode={} thinking={} reasoning_effort={} max_tokens={} key顺序={:?}",
            method,
            path,
            mode,
            go_val(m),
            go_val(e),
            go_val(mt),
            top_keys(&body)
        );
    } else {
        eprintln!(
            "[MOCK] 收到 {} {} mode={} (body={}字节)",
            method,
            path,
            mode,
            body.len()
        );
    }

    let req_model = parsed
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    match mode.as_str() {
        "bodyerr" => {
            let body = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"rate limited\"}}\n\n";
            sse_response(futures::stream::once(async move {
                Ok(Bytes::from_static(body.as_bytes()))
            }))
        }
        "ok" | "slow" => {
            let is_slow = mode == "slow";
            let start_ev = ev("message_start", &msg_start(&req_model, true));
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
            tokio::spawn(async move {
                let _ = tx.send(Ok(start_ev)).await;
                if is_slow {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                }
                let _ = tx
                    .send(Ok(ev(
                        "content_block_start",
                        "{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}",
                    )))
                    .await;
                for i in 1..=5 {
                    if tx
                        .send(Ok(ev(
                            "content_block_delta",
                            "{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}",
                        )))
                        .await
                        .is_err()
                    {
                        return;
                    }
                    if tx
                        .send(Ok(ev(
                            "message_delta",
                            &format!(
                                "{{\"type\":\"message_delta\",\"usage\":{{\"output_tokens\":{}}}}}",
                                i * 10
                            ),
                        )))
                        .await
                        .is_err()
                    {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                let _ = tx
                    .send(Ok(ev(
                        "content_block_stop",
                        "{\"type\":\"content_block_stop\",\"index\":0}",
                    )))
                    .await;
                let _ = tx
                    .send(Ok(ev("message_stop", "{\"type\":\"message_stop\"}")))
                    .await;
            });
            sse_response(tokio_stream::wrappers::ReceiverStream::new(rx))
        }
        "search" => {
            let ms = ev("message_start", &msg_start(&req_model, false));
            let parts: Vec<Bytes> = vec![
                ms,
                ev("content_block_start", "{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}"),
                ev("content_block_delta", "{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"smoke think\"}}"),
                ev("content_block_delta", "{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig\"}}"),
                ev("content_block_stop", "{\"type\":\"content_block_stop\",\"index\":0}"),
                ev("content_block_start", "{\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"srvtoolu_smoke\",\"name\":\"web_search\",\"input\":{\"query\":\"smoke\"}}}"),
                ev("content_block_stop", "{\"type\":\"content_block_stop\",\"index\":1}"),
                ev("content_block_start", "{\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"web_search_tool_result\",\"tool_use_id\":\"srvtoolu_smoke\",\"content\":[{\"type\":\"web_search_result\",\"title\":\"Smoke Result\",\"url\":\"https://example.com/smoke\"}]}}"),
                ev("content_block_stop", "{\"type\":\"content_block_stop\",\"index\":2}"),
                ev("content_block_start", "{\"type\":\"content_block_start\",\"index\":3,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}"),
                ev("content_block_delta", "{\"type\":\"content_block_delta\",\"index\":3,\"delta\":{\"type\":\"text_delta\",\"text\":\"Result 1: smoke summary 😀\"}}"),
                ev("content_block_stop", "{\"type\":\"content_block_stop\",\"index\":3}"),
                ev("message_delta", "{\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":10}}"),
                ev("message_stop", "{\"type\":\"message_stop\"}"),
            ];
            sse_response(futures::stream::iter(parts.into_iter().map(Ok)))
        }
        "think" => {
            let start_ev = ev("message_start", &msg_start(&req_model, false));
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
            tokio::spawn(async move {
                let first: [Result<Bytes, std::io::Error>; 5] = [
                    Ok(start_ev),
                    Ok(ev("content_block_start", "{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}")),
                    Ok(ev("content_block_delta", "{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"let me think\"}}")),
                    Ok(ev("content_block_delta", "{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig123\"}}")),
                    Ok(ev("content_block_stop", "{\"type\":\"content_block_stop\",\"index\":0}")),
                ];
                for item in first {
                    if tx.send(item).await.is_err() {
                        return;
                    }
                }
                let _ = tx
                    .send(Ok(ev("content_block_start", "{\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}")))
                    .await;
                for i in 1..=3 {
                    if tx
                        .send(Ok(ev(
                            "content_block_delta",
                            "{\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}",
                        )))
                        .await
                        .is_err()
                    {
                        return;
                    }
                    if tx
                        .send(Ok(ev(
                            "message_delta",
                            &format!(
                                "{{\"type\":\"message_delta\",\"usage\":{{\"output_tokens\":{}}}}}",
                                i * 10
                            ),
                        )))
                        .await
                        .is_err()
                    {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                let _ = tx
                    .send(Ok(ev(
                        "content_block_stop",
                        "{\"type\":\"content_block_stop\",\"index\":1}",
                    )))
                    .await;
                let _ = tx
                    .send(Ok(ev("message_stop", "{\"type\":\"message_stop\"}")))
                    .await;
            });
            sse_response(tokio_stream::wrappers::ReceiverStream::new(rx))
        }
        _ => {
            let mut h = HeaderMap::new();
            h.insert("retry-after", HeaderValue::from_static("1"));
            h.insert("content-type", HeaderValue::from_static("application/json"));
            let mut r = Response::new(Body::from(
                "{\"error\":{\"type\":\"rate_limit_error\",\"message\":\"mock 429\"}}",
            ));
            *r.status_mut() = StatusCode::TOO_MANY_REQUESTS;
            *r.headers_mut() = h;
            r
        }
    }
}

#[tokio::main]
async fn main() {
    let listen = std::env::var("MOCK429_LISTEN").unwrap_or_else(|_| "127.0.0.1:9099".to_string());
    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .unwrap_or_else(|e| panic!("bind {listen} failed: {e}"));
    let local = listener.local_addr().expect("local_addr");
    println!(
        "mock 服务器启动: 监听 {local} (?mode=429|bodyerr|ok|slow|think|search，或路径前缀 /ok/ /slow/ /think/ /bodyerr/ /search/)"
    );
    let _ = std::io::stdout().flush();
    let app = Router::new().fallback(handler);
    axum::serve(listener, app).await.expect("serve mock429");
}
