//! Test utilities shared across crates via `[dev-dependencies]`.
//! Depends only on `p429-pipeline` internally so dev-dependencies never form Cargo cycles.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::extract::ConnectInfo;
use axum::response::Response;
use axum::Router;
use bytes::Bytes;
use http::HeaderMap;
use p429_pipeline::{ByteStream, ProxyRequest};
use parking_lot::Mutex;
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tower::ServiceExt;

#[derive(Clone, Debug)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl RecordedRequest {
    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }

    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

#[derive(Clone, Debug)]
pub enum MockReply {
    Static {
        status: u16,
        headers: Vec<(String, String)>,
        chunks: Vec<(Bytes, Duration)>,
    },
    CloseEarly {
        status: u16,
        headers: Vec<(String, String)>,
        chunks: Vec<(Bytes, Duration)>,
    },
    HangHeaders {
        until: Duration,
    },
}

impl MockReply {
    pub fn json(status: u16, body: &str) -> Self {
        Self::Static {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            chunks: vec![(Bytes::from(body.to_owned()), Duration::ZERO)],
        }
    }

    pub fn sse(body: &str) -> Self {
        Self::Static {
            status: 200,
            headers: vec![("Content-Type".into(), "text/event-stream".into())],
            chunks: vec![(Bytes::from(body.to_owned()), Duration::ZERO)],
        }
    }

    pub fn sse_chunks(chunks: Vec<Bytes>, delay_between: Duration) -> Self {
        let n = chunks.len();
        Self::Static {
            status: 200,
            headers: vec![("Content-Type".into(), "text/event-stream".into())],
            chunks: chunks
                .into_iter()
                .enumerate()
                .map(|(i, c)| {
                    let d = if i + 1 < n {
                        delay_between
                    } else {
                        Duration::ZERO
                    };
                    (c, d)
                })
                .collect(),
        }
    }
}

struct MockShared {
    reply_fn: Arc<dyn Fn(&RecordedRequest) -> MockReply + Send + Sync>,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    hits: Arc<AtomicUsize>,
}

pub struct MockUpstream {
    pub base_url: String,
    pub requests: Arc<Mutex<Vec<RecordedRequest>>>,
    pub hits: Arc<AtomicUsize>,
    pub addr: SocketAddr,
    pub handle: tokio::task::JoinHandle<()>,
}

impl MockUpstream {
    pub async fn start(
        reply_fn: impl Fn(&RecordedRequest) -> MockReply + Send + Sync + 'static,
    ) -> Self {
        let std_listener =
            std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral mock port");
        std_listener.set_nonblocking(true).expect("set_nonblocking");
        let listener = tokio::net::TcpListener::from_std(std_listener).expect("tokio listener");
        let addr = listener.local_addr().expect("local_addr");
        let base_url = format!("http://{addr}");

        let requests = Arc::new(Mutex::new(Vec::new()));
        let hits = Arc::new(AtomicUsize::new(0));
        let shared = Arc::new(MockShared {
            reply_fn: Arc::new(reply_fn),
            requests: requests.clone(),
            hits: hits.clone(),
        });

        let app = Router::new().fallback(mock_handler).with_state(shared);

        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        Self {
            base_url,
            requests,
            hits,
            addr,
            handle,
        }
    }

    pub async fn scripted(steps: Vec<MockReply>) -> Self {
        Self::start_scripted(steps, true).await
    }

    pub async fn start_scripted(steps: Vec<MockReply>, repeat_last: bool) -> Self {
        let steps = Arc::new(steps);
        let fallback = steps
            .last()
            .cloned()
            .unwrap_or_else(|| MockReply::json(200, "{}"));
        let idx = Arc::new(AtomicUsize::new(0));
        Self::start(move |_req: &RecordedRequest| {
            let i = idx.fetch_add(1, Ordering::SeqCst);
            if i < steps.len() {
                steps[i].clone()
            } else if repeat_last {
                steps.last().cloned().unwrap_or_else(|| fallback.clone())
            } else {
                fallback.clone()
            }
        })
        .await
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn bodies(&self) -> Vec<Vec<u8>> {
        self.requests
            .lock()
            .iter()
            .map(|r| r.body.clone())
            .collect()
    }

    pub fn hit_count(&self) -> usize {
        self.requests.lock().len()
    }

    pub fn clear(&self) {
        self.requests.lock().clear();
    }
}

impl Drop for MockUpstream {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn mock_handler(
    axum::extract::State(shared): axum::extract::State<Arc<MockShared>>,
    req: axum::extract::Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let bytes = match axum::body::to_bytes(body, 64 << 20).await {
        Ok(b) => b,
        Err(_) => Bytes::new(),
    };
    let rec = RecordedRequest {
        method: parts.method.to_string(),
        path: parts.uri.path().to_string(),
        query: parts.uri.query().map(|s| s.to_string()),
        headers: parts.headers,
        body: bytes.to_vec(),
    };
    shared.requests.lock().push(rec.clone());
    shared.hits.fetch_add(1, Ordering::SeqCst);
    let reply = (shared.reply_fn)(&rec);
    if let MockReply::HangHeaders { until } = reply {
        tokio::time::sleep(until).await;
        return reply_to_axum(MockReply::json(200, "{}"));
    }
    reply_to_axum(reply)
}

enum Step {
    Sleep(Duration),
    Chunk(Bytes),
    Fail,
}

fn reply_to_axum(reply: MockReply) -> Response {
    match reply {
        MockReply::HangHeaders { .. } => unreachable!("HangHeaders handled before response build"),
        MockReply::Static {
            status,
            headers,
            chunks,
        } => {
            let any_delay = chunks.iter().any(|(_, d)| *d > Duration::ZERO);
            if !any_delay {
                let mut all = Vec::new();
                for (b, _) in &chunks {
                    all.extend_from_slice(b);
                }
                return build_plain_response(status, &headers, axum::body::Body::from(all));
            }
            let total = chunks.len();
            let mut steps = Vec::new();
            for (i, (b, after)) in chunks.into_iter().enumerate() {
                steps.push(Step::Chunk(b));
                if i + 1 < total && after > Duration::ZERO {
                    steps.push(Step::Sleep(after));
                }
            }
            build_stream_response(status, &headers, steps)
        }
        MockReply::CloseEarly {
            status,
            headers,
            chunks,
        } => {
            let mut steps = Vec::new();
            for (b, after) in chunks.into_iter() {
                steps.push(Step::Chunk(b));
                if after > Duration::ZERO {
                    steps.push(Step::Sleep(after));
                }
            }
            steps.push(Step::Fail);
            build_stream_response(status, &headers, steps)
        }
    }
}

fn build_plain_response(
    status: u16,
    headers: &[(String, String)],
    body: axum::body::Body,
) -> Response {
    let mut resp = Response::new(body);
    *resp.status_mut() =
        axum::http::StatusCode::from_u16(status).unwrap_or(axum::http::StatusCode::OK);
    for (k, v) in headers {
        if let (Ok(name), Ok(val)) = (
            axum::http::HeaderName::from_bytes(k.as_bytes()),
            axum::http::HeaderValue::from_str(v),
        ) {
            resp.headers_mut().insert(name, val);
        }
    }
    resp
}

fn build_stream_response(status: u16, headers: &[(String, String)], steps: Vec<Step>) -> Response {
    let s = futures::stream::unfold(VecDeque::from(steps), |mut q| async move {
        loop {
            match q.pop_front()? {
                Step::Chunk(b) => return Some((Ok(b), q)),
                Step::Fail => {
                    return Some((
                        Err(io::Error::new(
                            io::ErrorKind::ConnectionReset,
                            "mock closed early",
                        )),
                        q,
                    ))
                }
                Step::Sleep(d) => tokio::time::sleep(d).await,
            }
        }
    });
    build_plain_response(status, headers, axum::body::Body::from_stream(s))
}

pub struct TempConfigDir {
    pub dir: tempfile::TempDir,
    pub config_path: PathBuf,
    pub active_config: PathBuf,
    pub program_settings: PathBuf,
    pub heat_file: PathBuf,
}

impl TempConfigDir {
    pub fn new(initial_json: &str) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let config_path = dir.path().join("config.json");
        std::fs::write(&config_path, initial_json.as_bytes()).expect("write config.json");
        Self {
            active_config: dir.path().join("active-config.txt"),
            program_settings: dir.path().join("program-settings.txt"),
            heat_file: dir.path().join("heatmap.dat"),
            config_path,
            dir,
        }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn write_config(&self, json: &str) {
        std::fs::write(&self.config_path, json.as_bytes()).expect("write config");
    }

    pub fn write_named(&self, name: &str, json: &str) -> PathBuf {
        let p = self.dir.path().join(name);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).expect("create parent dirs");
        }
        std::fs::write(&p, json.as_bytes()).expect("write named file");
        p
    }
}

pub fn local_req(
    method: &str,
    path_and_query: &str,
    body: impl Into<Bytes>,
) -> axum::extract::Request {
    remote_req(method, path_and_query, "127.0.0.1:12345", body)
}

pub fn remote_req(
    method: &str,
    path_and_query: &str,
    remote: &str,
    body: impl Into<Bytes>,
) -> axum::extract::Request {
    let addr: SocketAddr = remote
        .parse()
        .unwrap_or_else(|_| "127.0.0.1:12345".parse().unwrap());
    let mut req = axum::extract::Request::builder()
        .method(method)
        .uri(path_and_query)
        .body(axum::body::Body::from(body.into()))
        .expect("build axum request");
    req.extensions_mut().insert(ConnectInfo(addr));
    req
}

pub fn local_proxy_req(method: &str, path_and_query: &str, body: impl Into<Bytes>) -> ProxyRequest {
    ProxyRequest::new(
        http::Method::from_bytes(method.as_bytes()).unwrap_or(http::Method::POST),
        path_and_query,
        body,
    )
}

pub async fn oneshot_body(
    router: axum::Router<()>,
    req: axum::extract::Request,
) -> (u16, HeaderMap, Vec<u8>) {
    let resp = router.oneshot(req).await.expect("router oneshot");
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 64 << 20)
        .await
        .expect("read body bytes");
    (status, headers, bytes.to_vec())
}

pub fn sse_event(event: &str, data: &str) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

pub fn parse_sse_events(raw: &str) -> Vec<(String, String)> {
    let norm = raw.replace("\r\n", "\n");
    let mut out = Vec::new();
    for block in norm.split("\n\n") {
        let block = block.trim_matches('\n');
        if block.trim().is_empty() {
            continue;
        }
        let mut ev = String::from("message");
        let mut datas: Vec<String> = Vec::new();
        for line in block.split('\n') {
            if line.starts_with(':') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("event:") {
                ev = rest.trim_start_matches(' ').to_string();
            } else if let Some(rest) = line.strip_prefix("data:") {
                datas.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            }
        }
        if !datas.is_empty() || ev != "message" {
            out.push((ev, datas.join("\n")));
        }
    }
    out
}

pub fn test_sse_all_blocks() -> String {
    concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_9\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"deepseek-v4-flash\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":77,\"cache_read_input_tokens\":11,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"先想一想\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig_abc\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"call_00_x\",\"name\":\"web_search\",\"input\":{\"query\":\"测试查询\"}}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"web_search_tool_result\",\"tool_use_id\":\"call_00_x\",\"content\":[{\"type\":\"web_search_result\",\"title\":\"测试结果\",\"url\":\"https://example.com/a\",\"encrypted_content\":\"ENC_BLOB_123\"}]}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":3,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"get_weather\",\"input\":{}}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":3,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"city\\\":\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":3,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"北京\\\"}\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":3}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":4,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":4,\"delta\":{\"type\":\"text_delta\",\"text\":\"答案在这\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":4}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":9}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    )
    .to_string()
}

pub fn chat_test_sse() -> String {
    concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_chat1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"deepseek-v4\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":12,\"cache_read_input_tokens\":3,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"先看看\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"get_weather\",\"input\":{}}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"city\\\":\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"北京\\\"}\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"text_delta\",\"text\":\"答案是\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"text_delta\",\"text\":\"晴天\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":9}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    )
    .to_string()
}

pub fn test_sse_empty_search_triplet() -> String {
    concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_k1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"k3-256k\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n",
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
        "data: {\"type\":\"content_block_delta\",\"index\":3,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"想想\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":3,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig_k\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":3}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":4,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":4,\"delta\":{\"type\":\"text_delta\",\"text\":\"答案\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":4}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    )
    .to_string()
}

pub fn test_sse_streamed_query_search() -> String {
    concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_s1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"k3-256k\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"tool_abc\",\"name\":\"web_search\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"query\\\":\\\"测试查询\\\"}\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"web_search_tool_result\",\"tool_use_id\":\"srvtoolu_xyz\",\"content\":[{\"type\":\"web_search_result\",\"title\":\"测试结果\",\"url\":\"https://example.com/a\",\"encrypted_content\":\"ENC_BLOB_123\"}]}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    )
    .to_string()
}

pub fn child_env_base(overrides: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    let mut map: BTreeMap<String, (OsString, OsString)> = BTreeMap::new();
    for (k, v) in std::env::vars_os() {
        let key_norm = if cfg!(windows) {
            k.to_string_lossy().to_uppercase()
        } else {
            k.to_string_lossy().to_string()
        };
        map.insert(key_norm, (k, v));
    }
    for (k, v) in overrides {
        let key_norm = if cfg!(windows) {
            k.to_uppercase()
        } else {
            (*k).to_string()
        };
        map.insert(key_norm, (OsString::from(*k), OsString::from(*v)));
    }
    map.into_values().collect()
}

#[cfg(windows)]
fn silent_command(program: &OsStr) -> Command {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new(program);
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c
}

#[cfg(not(windows))]
fn silent_command(program: &OsStr) -> Command {
    Command::new(program)
}

fn msys_shell_candidates() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if p.is_file() && !out.iter().any(|x| x == &p) {
            out.push(p);
        }
    };

    if cfg!(windows) {
        if let Some(path_env) = std::env::var_os("PATH") {
            let dirs: Vec<PathBuf> = std::env::split_paths(&path_env)
                .into_iter()
                .filter(|dir| {
                    let lower = dir.to_string_lossy().to_lowercase();
                    !lower.contains("\\windows\\system32") && !lower.contains("\\windows\\syswow64")
                })
                .collect();
            for name in ["sh.exe", "bash.exe"] {
                for dir in &dirs {
                    push_unique(dir.join(name));
                }
            }
        }
    } else {
        // Unix: native POSIX shells, preferring bash then sh (mirrors Go grokShell).
        if let Some(path_env) = std::env::var_os("PATH") {
            let dirs: Vec<PathBuf> = std::env::split_paths(&path_env).collect();
            for name in ["bash", "sh"] {
                for dir in &dirs {
                    push_unique(dir.join(name));
                }
            }
        }
        for p in ["/bin/bash", "/usr/bin/bash", "/bin/sh", "/usr/bin/sh"] {
            push_unique(PathBuf::from(p));
        }
        return out;
    }

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(outp) = silent_command(OsStr::new("git"))
        .arg("--exec-path")
        .output()
    {
        if outp.status.success() {
            let s = String::from_utf8_lossy(&outp.stdout).trim().to_string();
            let p = PathBuf::from(&s);
            // <Git>/mingw64/libexec/git-core -> <Git>
            if let Some(p3) = p.ancestors().nth(3) {
                roots.push(p3.to_path_buf());
            }
            if let Some(p2) = p.ancestors().nth(2) {
                roots.push(p2.to_path_buf());
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(local).join("Programs").join("Git"));
    }
    roots.push(PathBuf::from(r"C:\Program Files\Git"));
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Git"));

    for root in roots {
        for rel in [
            "usr/bin/sh.exe",
            "bin/sh.exe",
            "usr/bin/bash.exe",
            "bin/bash.exe",
        ] {
            push_unique(root.join(rel));
        }
    }
    out
}

fn is_msys_shell(p: &Path) -> bool {
    let lower = p.to_string_lossy().replace('/', "\\").to_lowercase();
    if lower.contains("\\windows\\system32\\") || lower.contains("\\windows\\syswow64\\") {
        return false;
    }
    if !cfg!(windows) {
        return true;
    }
    let out = silent_command(&p.as_os_str())
        .args(["-c", "[ -d /c/Windows ]"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .output();
    matches!(out, Ok(o) if o.status.success())
}

pub fn find_msys_sh() -> Option<PathBuf> {
    static CACHE: OnceLock<Option<PathBuf>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            msys_shell_candidates()
                .into_iter()
                .find(|p| is_msys_shell(p))
        })
        .clone()
}

pub fn find_msys_bash() -> Option<PathBuf> {
    find_msys_sh()
}

pub fn msys_path(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        let bytes = s.as_bytes();
        if bytes.len() >= 2 && bytes[1] == b':' {
            let drive = (bytes[0] as char).to_ascii_lowercase();
            return format!("/{}{}", drive, &s[2..]);
        }
    }
    s
}

pub fn script_child_env(
    home: Option<&Path>,
    stub_dirs: &[&Path],
    overrides: &[(&str, &str)],
) -> Vec<(OsString, OsString)> {
    let mut msys_parts: Vec<String> = Vec::new();
    for d in stub_dirs {
        msys_parts.push(msys_path(d));
    }
    msys_parts.push("/usr/local/bin".to_string());
    msys_parts.push("/usr/bin".to_string());
    msys_parts.push("/bin".to_string());
    let path_val = msys_parts.join(":");

    let mut pairs: Vec<(&str, String)> = vec![("PATH", path_val)];
    if let Some(h) = home {
        pairs.push(("HOME", msys_path(h)));
    }
    for (k, v) in overrides {
        if let Some(existing) = pairs.iter_mut().find(|(pk, _)| pk.eq_ignore_ascii_case(k)) {
            existing.1 = (*v).to_string();
        } else {
            pairs.push((*k, (*v).to_string()));
        }
    }
    let refs: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
    child_env_base(&refs)
}

pub fn apply_env_std(cmd: &mut Command, env: &[(OsString, OsString)]) {
    cmd.env_clear();
    for (k, v) in env {
        cmd.env(k, v);
    }
}

pub fn apply_env_tokio(cmd: &mut tokio::process::Command, env: &[(OsString, OsString)]) {
    cmd.env_clear();
    for (k, v) in env {
        cmd.env(k, v);
    }
}

pub async fn run_command_timeout(
    program: &OsStr,
    args: &[OsString],
    env: &[(OsString, OsString)],
    cwd: Option<&Path>,
    stdin_bytes: &[u8],
    dur: Duration,
) -> io::Result<std::process::Output> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in env {
        cmd.env(k, v);
    }
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    let mut child = cmd.spawn()?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let input = stdin_bytes.to_vec();
    let res = tokio::time::timeout(dur, async {
        let ((), out_vec, err_vec) = tokio::try_join!(
            async {
                stdin.write_all(&input).await?;
                stdin.shutdown().await?;
                Ok::<(), std::io::Error>(())
            },
            async {
                let mut b = Vec::new();
                tokio::io::AsyncReadExt::read_to_end(&mut stdout, &mut b).await?;
                Ok(b)
            },
            async {
                let mut b = Vec::new();
                tokio::io::AsyncReadExt::read_to_end(&mut stderr, &mut b).await?;
                Ok(b)
            },
        )?;
        let status = child.wait().await?;
        Ok(std::process::Output {
            status,
            stdout: out_vec,
            stderr: err_vec,
        })
    })
    .await;
    match res {
        Ok(r) => r,
        Err(_) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("command timed out after {dur:?}"),
            ))
        }
    }
}

pub fn toml_python_argv() -> Option<Vec<OsString>> {
    static CACHE: OnceLock<Option<Vec<OsString>>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            for name in ["python3", "python"] {
                let probe = silent_command(OsStr::new(name))
                    .args(["-c", "import tomllib"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .output();
                if let Ok(o) = probe {
                    if o.status.success() {
                        return Some(vec![
                            OsString::from(name),
                            OsString::from("-I"),
                            OsString::from("-c"),
                            OsString::from(
                                "import sys, tomllib; tomllib.load(open(sys.argv[1], 'rb'))",
                            ),
                        ]);
                    }
                }
            }
            None
        })
        .clone()
}

pub async fn read_chunk_timeout(
    s: &mut ByteStream,
    dur: Duration,
) -> Result<Option<Bytes>, tokio::time::error::Elapsed> {
    use futures::StreamExt;
    tokio::time::timeout(dur, s.next())
        .await
        .map(|opt| opt.transpose().ok().flatten())
}

pub fn powershell_exe() -> Option<PathBuf> {
    static CACHE: OnceLock<Option<PathBuf>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            if !cfg!(windows) {
                return None;
            }
            if let Ok(o) = silent_command(OsStr::new("where"))
                .arg("powershell.exe")
                .output()
            {
                if o.status.success() {
                    let first = String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let p = PathBuf::from(first);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
            let p = PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
            if p.is_file() {
                Some(p)
            } else {
                None
            }
        })
        .clone()
}

pub fn node_exe() -> Option<PathBuf> {
    static CACHE: OnceLock<Option<PathBuf>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            if let Some(path_env) = std::env::var_os("PATH") {
                for dir in std::env::split_paths(&path_env) {
                    let cand = dir.join(if cfg!(windows) { "node.exe" } else { "node" });
                    if cand.is_file() {
                        return Some(cand);
                    }
                }
            }
            let p = PathBuf::from(r"C:\Program Files\nodejs\node.exe");
            if p.is_file() {
                Some(p)
            } else {
                None
            }
        })
        .clone()
}

pub fn extract_js_func(source: &str, name: &str) -> Option<String> {
    // Extract `function <name>(...) { ... }` using brace matching (strings/comments aware enough for JS in page.html).
    let pat = format!("function {name}(");
    let start = source.find(&pat)?;
    let open_rel = source[start..].find('{')?;
    let mut i = start + open_rel;
    let bytes = source.as_bytes();
    let mut depth = 0usize;
    let mut in_str: Option<u8> = None;
    let mut in_tmpl = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_line_comment {
            if b == b'\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }
        if in_block_comment {
            if b == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                in_block_comment = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if let Some(q) = in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if in_tmpl {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'`' {
                in_tmpl = false;
            }
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            in_line_comment = true;
            i += 2;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            in_block_comment = true;
            i += 2;
            continue;
        }
        match b {
            b'\'' | b'"' => in_str = Some(b),
            b'`' => in_tmpl = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(source[start..=i].to_string());
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

use base64::Engine as _;

pub fn golden_file_path(suite: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("golden")
        .join(format!("{suite}.jsonl"))
}

pub fn read_golden_jsonl(suite: &str) -> Vec<Value> {
    let path = golden_file_path(suite);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read golden {}: {e}", path.display()));
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .enumerate()
        .map(|(i, line)| {
            serde_json::from_str::<Value>(line)
                .unwrap_or_else(|e| panic!("parse golden {suite} line {}: {e}", i + 1))
        })
        .collect()
}

pub fn b64_decode(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(s.as_bytes())
        .expect("valid standard base64")
}

pub fn b64_encode(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

pub async fn call_next_bytes(
    next: &p429_pipeline::NextHandler,
    req: ProxyRequest,
    cap: usize,
) -> Result<(u16, http::HeaderMap, Vec<u8>), p429_pipeline::ProxyError> {
    let resp = next(req).await?;
    let (st, h, b) = resp.collect(cap).await?;
    Ok((st.as_u16(), h, b))
}

pub async fn proxy_call_bytes(
    next: &p429_pipeline::NextHandler,
    method: &str,
    path_and_query: &str,
    headers: &[(&str, &str)],
    body: impl Into<Bytes>,
    cap: usize,
) -> (u16, http::HeaderMap, Vec<u8>) {
    let mut req = ProxyRequest::new(
        http::Method::from_bytes(method.as_bytes()).expect("valid method"),
        path_and_query,
        body.into(),
    );
    for (k, v) in headers {
        if let (Ok(name), Ok(val)) = (
            http::header::HeaderName::from_bytes(k.as_bytes()),
            http::header::HeaderValue::from_str(v),
        ) {
            req.headers.insert(name, val);
        }
    }
    call_next_bytes(next, req, cap)
        .await
        .expect("proxy next handler succeeds")
}
