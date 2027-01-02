#![allow(dead_code)]

//! Real-TCP test server mounts (`127.0.0.1:0` only) matching Go's three `httptest.NewServer` patterns.
//!
//! Every server uses `into_make_service_with_connect_info::<SocketAddr>()` so `req.remote_addr`
//! inside `proxy` and `logview` handlers is the real peer `"127.0.0.1:<ephemeral>"` (local-only guards pass).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use p429_pipeline::{http_plain_error, NextHandler, ProxyRequest, RequestMeta};
use p429_proxy::{main_next_handler, main_router, start_server, MAX_BODY};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

pub struct RunningServer {
    pub base_url: String,
    pub addr: SocketAddr,
    pub app: Arc<p429_proxy::AppState>,
    pub cancel: CancellationToken,
    join: tokio::task::JoinHandle<()>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl RunningServer {
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn url(&self) -> String {
        self.base_url.clone()
    }

    pub fn endpoint(&self, path_and_query: &str) -> String {
        format!("{}{}", self.base_url, path_and_query)
    }

    pub fn app(&self) -> &Arc<p429_proxy::AppState> {
        &self.app
    }

    pub fn abort(&self) {
        self.cancel.cancel();
        self.join.abort();
    }

    pub async fn graceful_shutdown(mut self) {
        self.cancel.cancel();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if tokio::time::timeout(Duration::from_secs(3), &mut self.join)
            .await
            .is_err()
        {
            self.join.abort();
        }
        self.app.translate.shutdown_responses_server();
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.join.abort();
        self.app.translate.shutdown_responses_server();
    }
}

async fn serve_bound_router(
    app: &Arc<p429_proxy::AppState>,
    router: axum::Router<()>,
) -> RunningServer {
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1:0");
    std_listener.set_nonblocking(true).expect("set_nonblocking");
    let listener = tokio::net::TcpListener::from_std(std_listener).expect("tokio listener");
    let addr = listener.local_addr().expect("local_addr");
    let base_url = format!("http://{addr}");

    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let cancel = CancellationToken::new();
    let cancel_task = cancel.clone();
    let app_cancel = app.cancel.clone();

    let join = tokio::spawn(async move {
        let graceful = async move {
            tokio::select! {
                _ = &mut shutdown_rx => {},
                _ = cancel_task.cancelled() => {},
                _ = app_cancel.cancelled() => {},
            }
        };
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(graceful)
        .await;
    });

    RunningServer {
        base_url,
        addr,
        app: app.clone(),
        cancel,
        join,
        shutdown_tx: Some(shutdown_tx),
    }
}

pub async fn serve_axum_router(
    app: &Arc<p429_proxy::AppState>,
    router: axum::Router<()>,
) -> RunningServer {
    serve_bound_router(app, router).await
}

async fn next_axum_entry(
    axum::extract::State(next): axum::extract::State<NextHandler>,
    req: axum::extract::Request,
) -> axum::response::Response {
    let mut remote = p429_pipeline::peer_addr_from_extensions(req.extensions());
    if remote.is_empty() {
        remote = "127.0.0.1:12345".to_string();
    }
    let req_path = req.uri().path().to_string();
    let json_502 = || -> p429_pipeline::ProxyResponse {
        if req_path.contains("responses") {
            p429_pipeline::write_responses_error(502, "api_error", "Internal server error")
        } else {
            let mut headers = http::HeaderMap::new();
            headers.insert(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_static("application/json"),
            );
            p429_pipeline::ProxyResponse::from_parts(
                502,
                headers,
                b"{\"type\":\"error\",\"error\":{\"type\":\"api_error\",\"message\":\"Internal server error\"}}"
                    .to_vec(),
            )
        }
    };
    match ProxyRequest::from_axum(req, remote, RequestMeta::default(), MAX_BODY).await {
        Ok(preq) => match next(preq).await {
            Ok(resp) => resp.into_axum(),
            Err(e) => {
                if req_path.contains("alpha/search") {
                    http_plain_error(502, &e.to_string()).into_axum()
                } else {
                    json_502().into_axum()
                }
            }
        },
        Err(e) => {
            if req_path.contains("alpha/search") {
                http_plain_error(502, &e.to_string()).into_axum()
            } else {
                json_502().into_axum()
            }
        }
    }
}

/// Mounts `next` on EVERY path (fallback), mirroring Go `httptest.NewServer(http.HandlerFunc(fn))`.
pub async fn serve_next_handler(
    app: &Arc<p429_proxy::AppState>,
    next: NextHandler,
) -> RunningServer {
    let router: axum::Router<NextHandler> = axum::Router::new().fallback(next_axum_entry);
    serve_bound_router(app, router.with_state(next)).await
}

/// Custom closure mounted like `http.HandlerFunc(...)`: receives `ProxyRequest` (with `remote_addr`
/// from `ConnectInfo`) and returns `Result<ProxyResponse, ProxyError>`.
pub async fn serve_custom_handler<F, Fut>(app: &Arc<p429_proxy::AppState>, f: F) -> RunningServer
where
    F: Fn(ProxyRequest) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<
            Output = Result<p429_pipeline::ProxyResponse, p429_pipeline::ProxyError>,
        > + Send
        + 'static,
{
    let next: NextHandler = Arc::new(move |req: ProxyRequest| Box::pin(f(req)));
    serve_next_handler(app, next).await
}

/// Pattern 1: Go `httptest.NewServer(http.HandlerFunc(handler))` — core `handler` on all paths,
/// `/__logs` and `/alpha/search` are forwarded to upstream like any other path.
pub async fn serve_handler(app: &Arc<p429_proxy::AppState>) -> RunningServer {
    let next = main_next_handler(app);
    serve_next_handler(app, next).await
}

pub async fn serve_handler_only(app: &Arc<p429_proxy::AppState>) -> RunningServer {
    serve_handler(app).await
}

pub async fn serve_handler_router(app: &Arc<p429_proxy::AppState>) -> RunningServer {
    serve_handler(app).await
}

/// Go `runServer` main mux: `logview` `__*` endpoints plus `/` fallback to `handler`
/// (`p429_proxy::main_router(app)`).
pub async fn serve_main_router(app: &Arc<p429_proxy::AppState>) -> RunningServer {
    let router = main_router(app.clone());
    serve_bound_router(app, router).await
}

pub async fn serve_main_mux(app: &Arc<p429_proxy::AppState>) -> RunningServer {
    serve_main_router(app).await
}

/// Go `compactionConsoleServer` / logview-only `DefaultServeMux`: only `logview.RegisterHandlers`
/// routes are mounted; other paths return axum's 404.
pub async fn serve_logview_only(app: &Arc<p429_proxy::AppState>) -> RunningServer {
    let router = p429_logview::router(app.logview.clone());
    serve_bound_router(app, router).await
}

pub async fn compaction_console_server(app: &Arc<p429_proxy::AppState>) -> RunningServer {
    serve_logview_only(app).await
}

/// Uses production `start_server(app, Some("127.0.0.1:0"))` (heat load/saver, `console_addr` binding,
/// degraded fallback logic) and returns a drop-aborting guard.
pub async fn start_full_server(app: &Arc<p429_proxy::AppState>) -> RunningServer {
    let h = start_server(app.clone(), Some("127.0.0.1:0"))
        .await
        .expect("start_server on 127.0.0.1:0");
    let base_url = format!("http://{}", h.bound_addr);
    RunningServer {
        base_url,
        addr: h.bound_addr,
        app: app.clone(),
        cancel: h.cancel,
        join: h.join,
        shutdown_tx: Some(h.shutdown),
    }
}

/// Pattern 3a: Go `httptest.NewServer(http.HandlerFunc(translate.ResponsesHandler(handler)))`.
pub async fn serve_responses_lane(app: &Arc<p429_proxy::AppState>) -> RunningServer {
    let next = p429_translate::responses_handler(app.translate.clone(), main_next_handler(app));
    serve_next_handler(app, next).await
}

/// Dedicated `responses_listen` mux (`translate.responses_router`): `/v1/responses`, `/responses`,
/// `/v1/alpha/search`, `/alpha/search`, `/v1/chat/completions`, `/chat/completions`, 404 elsewhere.
pub async fn serve_responses_router(app: &Arc<p429_proxy::AppState>) -> RunningServer {
    let router = p429_translate::responses_router(app.translate.clone(), main_next_handler(app));
    serve_bound_router(app, router).await
}

/// Go `httptest.NewServer(http.HandlerFunc(translate.ChatCompletionsHandler(handler)))`.
pub async fn serve_chat_lane(app: &Arc<p429_proxy::AppState>) -> RunningServer {
    let next =
        p429_translate::chat_completions_handler(app.translate.clone(), main_next_handler(app));
    serve_next_handler(app, next).await
}

/// Go `httptest.NewServer(http.HandlerFunc(translate.AlphaSearchHandler(handler)))`.
pub async fn serve_alpha_lane(app: &Arc<p429_proxy::AppState>) -> RunningServer {
    let next = p429_translate::alpha_search_handler(app.translate.clone(), main_next_handler(app));
    serve_next_handler(app, next).await
}

/// Convenience POST to a `RunningServer` with `Content-Type: application/json`.
pub async fn post_json_to_server(srv: &RunningServer, path: &str, body: &str) -> super::RespOut {
    super::http_client_call(
        "POST",
        &srv.endpoint(path),
        &[("Content-Type", "application/json")],
        body.as_bytes(),
    )
    .await
}
