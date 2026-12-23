#![allow(dead_code)]

//! Mock upstream servers (`httptest.NewServer(http.HandlerFunc(...))` equivalents).
//!
//! Two flavors are available:
//! - `MockUpstream` / `MockReply` re-exported from `p429_testkit` (static replies, scripted steps).
//! - `spawn_custom_upstream` / `spawn_sync_upstream` taking a full closure over `MockReq` and
//!   returning `MockResp`, with per-chunk delays, mid-stream connection failure (`close_early`),
//!   and `MockReq.cancel` modelling Go `r.Context().Done()`.

use std::collections::VecDeque;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::response::Response;
use axum::Router;
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use parking_lot::Mutex;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

pub use p429_testkit::{MockReply, MockUpstream, RecordedRequest};

pub async fn start_mock_upstream<F>(reply_fn: F) -> MockUpstream
where
    F: Fn(&RecordedRequest) -> MockReply + Send + Sync + 'static,
{
    MockUpstream::start(reply_fn).await
}

pub async fn start_scripted_upstream(steps: Vec<MockReply>) -> MockUpstream {
    MockUpstream::scripted(steps).await
}

pub async fn start_scripted_upstream_with(
    steps: Vec<MockReply>,
    repeat_last: bool,
) -> MockUpstream {
    MockUpstream::start_scripted(steps, repeat_last).await
}

#[derive(Clone, Debug)]
pub struct MockReq {
    pub method: String,
    pub path: String,
    pub raw_query: String,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    pub cancel: CancellationToken,
}

impl MockReq {
    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }

    pub fn body_str(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }

    pub fn query_param(&self, key: &str) -> Option<String> {
        self.raw_query.split('&').find_map(|pair| {
            let mut it = pair.splitn(2, '=');
            let k = it.next()?;
            if k == key {
                Some(it.next().unwrap_or("").to_string())
            } else {
                None
            }
        })
    }

    pub fn to_recorded(&self) -> RecordedRequest {
        RecordedRequest {
            method: self.method.clone(),
            path: self.path.clone(),
            query: if self.raw_query.is_empty() {
                None
            } else {
                Some(self.raw_query.clone())
            },
            headers: self.headers.clone(),
            body: self.body.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct MockResp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// `(bytes, delay_before_this_chunk)`: sleeps `delay` first, then writes and flushes `bytes`.
    /// `sse_chunks` sets `0` for the first chunk and `delay_between` for each subsequent chunk.
    pub chunks: Vec<(Vec<u8>, Duration)>,
    /// After `body`/`chunks` are written, abort the HTTP stream with a connection error (no clean EOF).
    pub close_early: bool,
}

impl Default for MockResp {
    fn default() -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            body: Vec::new(),
            chunks: Vec::new(),
            close_early: false,
        }
    }
}

impl MockResp {
    pub fn status(status: u16) -> Self {
        Self {
            status,
            ..Self::default()
        }
    }

    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            body: body.into(),
            ..Self::default()
        }
    }

    pub fn json(status: u16, body: &str) -> Self {
        Self::new(status, body.as_bytes().to_vec()).with_header("Content-Type", "application/json")
    }

    pub fn sse(body: &str) -> Self {
        Self::sse_with_status(200, body)
    }

    pub fn sse_with_status(status: u16, body: &str) -> Self {
        Self::new(status, body.as_bytes().to_vec()).with_header("Content-Type", "text/event-stream")
    }

    pub fn sse_chunks<I, B>(chunks: I, delay_between: Duration) -> Self
    where
        I: IntoIterator<Item = B>,
        B: Into<Vec<u8>>,
    {
        let items: Vec<Vec<u8>> = chunks.into_iter().map(Into::into).collect();
        let pairs = items
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let d = if i == 0 {
                    Duration::ZERO
                } else {
                    delay_between
                };
                (c, d)
            })
            .collect();
        Self {
            status: 200,
            headers: vec![("Content-Type".into(), "text/event-stream".into())],
            body: Vec::new(),
            chunks: pairs,
            close_early: false,
        }
    }

    pub fn text(status: u16, body: &str) -> Self {
        Self::new(status, body.as_bytes().to_vec())
            .with_header("Content-Type", "text/plain; charset=utf-8")
    }

    pub fn with_header(mut self, key: &str, value: &str) -> Self {
        self.headers.retain(|(k, _)| !k.eq_ignore_ascii_case(key));
        self.headers.push((key.to_string(), value.to_string()));
        self
    }

    pub fn append_header(mut self, key: &str, value: &str) -> Self {
        self.headers.push((key.to_string(), value.to_string()));
        self
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    pub fn with_close_early(mut self) -> Self {
        self.close_early = true;
        self
    }
}

enum Step {
    Sleep(Duration),
    Chunk(Bytes),
    Fail,
}

struct StreamCancelOnDrop<S> {
    inner: S,
    cancel: CancellationToken,
    done: bool,
}

impl<S: futures::Stream + Unpin> futures::Stream for StreamCancelOnDrop<S> {
    type Item = S::Item;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let r = std::pin::Pin::new(&mut self.inner).poll_next(cx);
        if let std::task::Poll::Ready(None) = r {
            self.done = true;
        }
        r
    }
}

impl<S> Drop for StreamCancelOnDrop<S> {
    fn drop(&mut self) {
        if !self.done {
            self.cancel.cancel();
        }
    }
}

pub fn mock_resp_to_axum(resp: MockResp) -> Response {
    mock_resp_to_axum_with_cancel(resp, None)
}

fn mock_resp_to_axum_with_cancel(resp: MockResp, cancel: Option<CancellationToken>) -> Response {
    let mut headers = HeaderMap::new();
    for (k, v) in &resp.headers {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            headers.append(name, val);
        }
    }

    let has_stream = !resp.chunks.is_empty() || resp.close_early;
    if !has_stream {
        let mut r = Response::new(axum::body::Body::from(resp.body));
        *r.status_mut() = StatusCode::from_u16(resp.status).unwrap_or(StatusCode::OK);
        *r.headers_mut() = headers;
        if let Some(tok) = cancel {
            tok.cancel();
        }
        return r;
    }

    let mut steps = Vec::new();
    if !resp.chunks.is_empty() {
        for (b, before) in resp.chunks {
            if before > Duration::ZERO {
                steps.push(Step::Sleep(before));
            }
            if !b.is_empty() {
                steps.push(Step::Chunk(Bytes::from(b)));
            }
        }
    } else if !resp.body.is_empty() {
        steps.push(Step::Chunk(Bytes::from(resp.body)));
    }
    if resp.close_early {
        steps.push(Step::Sleep(Duration::from_millis(25)));
        steps.push(Step::Fail);
    }

    let stream: std::pin::Pin<
        Box<dyn futures::Stream<Item = Result<Bytes, std::io::Error>> + Send>,
    > = Box::pin(futures::stream::unfold(
        VecDeque::from(steps),
        |mut q| async move {
            loop {
                match q.pop_front()? {
                    Step::Chunk(b) => return Some((Ok(b), q)),
                    Step::Fail => {
                        return Some((
                            Err(std::io::Error::new(
                                std::io::ErrorKind::ConnectionReset,
                                "mock closed early",
                            )),
                            q,
                        ));
                    }
                    Step::Sleep(d) => tokio::time::sleep(d).await,
                }
            }
        },
    ));

    let body = match cancel {
        Some(tok) => axum::body::Body::from_stream(StreamCancelOnDrop {
            inner: stream,
            cancel: tok,
            done: false,
        }),
        None => axum::body::Body::from_stream(stream),
    };
    let mut r = Response::new(body);
    *r.status_mut() = StatusCode::from_u16(resp.status).unwrap_or(StatusCode::OK);
    *r.headers_mut() = headers;
    r
}

type BoxedMockFuture = std::pin::Pin<Box<dyn Future<Output = MockResp> + Send + 'static>>;

struct CustomMockShared {
    handler: Arc<dyn Fn(MockReq) -> BoxedMockFuture + Send + Sync>,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    hits: Arc<AtomicUsize>,
    cancel: CancellationToken,
}

struct CancelOnDrop {
    token: CancellationToken,
    armed: bool,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.token.cancel();
        }
    }
}

async fn custom_mock_entry(
    State(shared): State<Arc<CustomMockShared>>,
    req: axum::extract::Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let bytes = axum::body::to_bytes(body, 64 << 20)
        .await
        .unwrap_or_default();
    let req_cancel = shared.cancel.child_token();
    let mreq = MockReq {
        method: parts.method.to_string(),
        path: parts.uri.path().to_string(),
        raw_query: parts.uri.query().unwrap_or("").to_string(),
        headers: parts.headers.clone(),
        body: bytes.to_vec(),
        cancel: req_cancel.clone(),
    };
    shared.requests.lock().push(mreq.to_recorded());
    shared.hits.fetch_add(1, Ordering::SeqCst);

    let fut = (shared.handler)(mreq);
    let task = tokio::spawn(fut);
    let mut guard = CancelOnDrop {
        token: req_cancel.clone(),
        armed: true,
    };

    let joined = task.await;
    guard.armed = false;

    match joined {
        Ok(resp) => mock_resp_to_axum_with_cancel(resp, Some(req_cancel)),
        Err(_) => mock_resp_to_axum_with_cancel(
            MockResp::text(500, "mock handler task failed"),
            Some(req_cancel),
        ),
    }
}

pub struct RunningMockServer {
    pub base_url: String,
    pub addr: SocketAddr,
    pub requests: Arc<Mutex<Vec<RecordedRequest>>>,
    pub hits: Arc<AtomicUsize>,
    pub cancel: CancellationToken,
    join: tokio::task::JoinHandle<()>,
}

impl RunningMockServer {
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn url(&self) -> String {
        self.base_url.clone()
    }

    pub fn hit_count(&self) -> usize {
        self.requests.lock().len()
    }

    pub fn bodies(&self) -> Vec<Vec<u8>> {
        self.requests
            .lock()
            .iter()
            .map(|r| r.body.clone())
            .collect()
    }

    pub fn bodies_str(&self) -> Vec<String> {
        self.bodies()
            .into_iter()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .collect()
    }

    pub fn requests_snapshot(&self) -> Vec<RecordedRequest> {
        self.requests.lock().clone()
    }

    pub fn last_body(&self) -> Option<Vec<u8>> {
        self.requests.lock().last().map(|r| r.body.clone())
    }

    pub fn clear(&self) {
        self.requests.lock().clear();
        self.hits.store(0, Ordering::SeqCst);
    }

    pub async fn wait_for_hits(&self, n: usize, max_wait: Duration) -> bool {
        wait_until(max_wait, || self.hit_count() >= n).await
    }

    pub fn abort(&self) {
        self.cancel.cancel();
        self.join.abort();
    }
}

impl Drop for RunningMockServer {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.join.abort();
    }
}

pub async fn wait_until<F>(max_wait: Duration, mut pred: F) -> bool
where
    F: FnMut() -> bool,
{
    let start = tokio::time::Instant::now();
    loop {
        if pred() {
            return true;
        }
        if start.elapsed() >= max_wait {
            return pred();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub async fn spawn_custom_upstream<F, Fut>(handler: F) -> RunningMockServer
where
    F: Fn(MockReq) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = MockResp> + Send + 'static,
{
    let handler: Arc<dyn Fn(MockReq) -> BoxedMockFuture + Send + Sync> =
        Arc::new(move |req| Box::pin(handler(req)));

    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind mock 127.0.0.1:0");
    std_listener
        .set_nonblocking(true)
        .expect("mock set_nonblocking");
    let listener = tokio::net::TcpListener::from_std(std_listener).expect("tokio mock listener");
    let addr = listener.local_addr().expect("mock local_addr");
    let base_url = format!("http://{addr}");

    let requests: Arc<Mutex<Vec<RecordedRequest>>> = Arc::new(Mutex::new(Vec::new()));
    let hits = Arc::new(AtomicUsize::new(0));
    let cancel = CancellationToken::new();
    let shared = Arc::new(CustomMockShared {
        handler,
        requests: requests.clone(),
        hits: hits.clone(),
        cancel: cancel.clone(),
    });

    let router = Router::new().fallback(custom_mock_entry).with_state(shared);
    let join = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    RunningMockServer {
        base_url,
        addr,
        requests,
        hits,
        cancel,
        join,
    }
}

pub async fn spawn_sync_upstream<F>(handler: F) -> RunningMockServer
where
    F: Fn(MockReq) -> MockResp + Send + Sync + 'static,
{
    spawn_custom_upstream(move |req| {
        let out = handler(req);
        async move { out }
    })
    .await
}
