//! App composition, upstream HTTP client with TrafficRT byte/heat counting, config lifecycle,
//! CLI flags, server startup, and `run_from_args` (`internal/proxy/main.go`).

use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http::HeaderMap;
use p429_config::{
    classifier_thinking_mode_for, load_config, resolve_config_path, salvage_config,
    ClassifierSource, Config, ConfigState,
};
use p429_pipeline::ProxyError;
use p429_recorder::RecorderState;
use parking_lot::{Mutex, RwLock};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use tokio_util::sync::CancellationToken;

use crate::forward::unix_secs_now;
use crate::tray::TrayState;

pub const MAX_BODY: usize = 64 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum UpstreamError {
    #[error("upstream response header timeout")]
    Timeout,
    #[error("context canceled")]
    Cancelled,
    #[error("{0}")]
    Http(#[from] reqwest::Error),
}

impl UpstreamError {
    pub fn is_timeout(&self) -> bool {
        matches!(self, Self::Timeout)
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

impl From<UpstreamError> for ProxyError {
    fn from(e: UpstreamError) -> Self {
        ProxyError::Message(e.to_string())
    }
}

pub struct UpstreamResponse {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: p429_pipeline::ByteStream,
}

impl std::fmt::Debug for UpstreamResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpstreamResponse")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .finish()
    }
}

impl UpstreamResponse {
    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    pub fn into_body(self) -> p429_pipeline::ByteStream {
        self.body
    }

    pub async fn collect(self, cap: usize) -> Result<(u16, HeaderMap, Vec<u8>), ProxyError> {
        use futures::StreamExt;
        let mut stream = self.body;
        let mut out = Vec::new();
        while let Some(item) = stream.next().await {
            let chunk = item.map_err(ProxyError::Io)?;
            if chunk.len() > cap.saturating_sub(out.len()) {
                return Err(ProxyError::Message(format!(
                    "upstream response exceeded cap of {cap} bytes"
                )));
            }
            out.extend_from_slice(&chunk);
        }
        Ok((self.status, self.headers, out))
    }
}

struct CountingHttpBody {
    inner: reqwest::Body,
    on_bytes: Arc<dyn Fn(i64) + Send + Sync>,
}

impl http_body::Body for CountingHttpBody {
    type Data = Bytes;
    type Error = reqwest::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Bytes>, reqwest::Error>>> {
        match Pin::new(&mut self.inner).poll_frame(cx) {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    let n = data.len() as i64;
                    if n > 0 {
                        (self.on_bytes)(n);
                    }
                }
                Poll::Ready(Some(Ok(frame)))
            }
            other => other,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.inner.size_hint()
    }
}

pub fn wrap_counting_byte_stream(
    stream: p429_pipeline::ByteStream,
    on_down: Arc<dyn Fn(i64) + Send + Sync>,
) -> p429_pipeline::ByteStream {
    use futures::StreamExt;
    Box::pin(stream.map(move |item| match item {
        Ok(b) => {
            let n = b.len() as i64;
            if n > 0 {
                on_down(n);
            }
            Ok(b)
        }
        Err(e) => Err(e),
    }))
}

/// Transport-independent TrafficRT body counter helper: given request chunks and response chunks,
/// returns (up_total, down_total) while invoking on_up/on_down per non-empty chunk as read.
pub fn count_traffic_chunks<I, O, II, OI, F1, F2>(
    req_chunks: I,
    resp_chunks: O,
    on_up: F1,
    on_down: F2,
) -> (i64, i64)
where
    I: IntoIterator<Item = II>,
    II: AsRef<[u8]>,
    O: IntoIterator<Item = OI>,
    OI: AsRef<[u8]>,
    F1: Fn(i64),
    F2: Fn(i64),
{
    let mut up = 0i64;
    let mut down = 0i64;
    for c in req_chunks {
        let b = c.as_ref();
        if !b.is_empty() {
            let n = b.len() as i64;
            up += n;
            on_up(n);
        }
    }
    for c in resp_chunks {
        let b = c.as_ref();
        if !b.is_empty() {
            let n = b.len() as i64;
            down += n;
            on_down(n);
        }
    }
    (up, down)
}

#[derive(Clone, Debug)]
pub struct UpstreamClient {
    client: reqwest::Client,
    pub header_timeout: Duration,
}

impl UpstreamClient {
    pub fn new(header_timeout: Duration) -> Result<Self, ProxyError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::limited(10))
            .pool_idle_timeout(Duration::from_secs(90))
            .build()
            .map_err(ProxyError::Http)?;
        Ok(Self {
            client,
            header_timeout,
        })
    }

    pub fn from_client(client: reqwest::Client, header_timeout: Duration) -> Self {
        Self {
            client,
            header_timeout,
        }
    }

    pub fn inner(&self) -> &reqwest::Client {
        &self.client
    }

    pub async fn execute(
        &self,
        req: reqwest::Request,
        rec: &Arc<RecorderState>,
    ) -> Result<UpstreamResponse, UpstreamError> {
        self.execute_with_cancel(req, rec, &CancellationToken::new())
            .await
    }

    pub async fn execute_with_cancel(
        &self,
        req: reqwest::Request,
        rec: &Arc<RecorderState>,
        cancel: &CancellationToken,
    ) -> Result<UpstreamResponse, UpstreamError> {
        let weak = Arc::downgrade(rec);
        let on_up: Arc<dyn Fn(i64) + Send + Sync> = Arc::new({
            let weak = weak.clone();
            move |n| {
                if let Some(r) = weak.upgrade() {
                    r.stats
                        .bytes_up
                        .fetch_add(n, std::sync::atomic::Ordering::SeqCst);
                    r.heat.add(unix_secs_now(), 0, 0, 0, n, 0);
                }
            }
        });
        let on_down: Arc<dyn Fn(i64) + Send + Sync> = Arc::new(move |n| {
            if let Some(r) = weak.upgrade() {
                r.stats
                    .bytes_down
                    .fetch_add(n, std::sync::atomic::Ordering::SeqCst);
                r.heat.add(unix_secs_now(), 0, 0, 0, 0, n);
            }
        });
        self.execute_inner(req, on_up, on_down, Some(cancel)).await
    }

    pub async fn execute_with_counters(
        &self,
        req: reqwest::Request,
        on_up: Arc<dyn Fn(i64) + Send + Sync>,
        on_down: Arc<dyn Fn(i64) + Send + Sync>,
    ) -> Result<UpstreamResponse, UpstreamError> {
        self.execute_inner(req, on_up, on_down, None).await
    }

    pub async fn execute_raw(
        &self,
        req: reqwest::Request,
    ) -> Result<UpstreamResponse, UpstreamError> {
        self.execute_inner(req, Arc::new(|_| {}), Arc::new(|_| {}), None)
            .await
    }

    async fn execute_inner(
        &self,
        mut req: reqwest::Request,
        on_up: Arc<dyn Fn(i64) + Send + Sync>,
        on_down: Arc<dyn Fn(i64) + Send + Sync>,
        cancel: Option<&CancellationToken>,
    ) -> Result<UpstreamResponse, UpstreamError> {
        if let Some(orig_body) = req.body_mut().take() {
            let counted = CountingHttpBody {
                inner: orig_body,
                on_bytes: on_up,
            };
            *req.body_mut() = Some(reqwest::Body::wrap(counted));
        }

        let header_timeout = self.header_timeout;
        let exec_fut = self.client.execute(req);
        let headers_fut = async move {
            if header_timeout > Duration::ZERO {
                match tokio::time::timeout(header_timeout, exec_fut).await {
                    Ok(r) => r.map_err(UpstreamError::Http),
                    Err(_) => Err(UpstreamError::Timeout),
                }
            } else {
                exec_fut.await.map_err(UpstreamError::Http)
            }
        };
        let resp = match cancel {
            Some(c) => {
                tokio::select! {
                    biased;
                    _ = c.cancelled() => return Err(UpstreamError::Cancelled),
                    r = headers_fut => r?,
                }
            }
            None => headers_fut.await?,
        };

        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let stream = resp.bytes_stream();
        use futures::StreamExt;
        let counted_stream = stream.map(move |item| match item {
            Ok(b) => {
                let n = b.len() as i64;
                if n > 0 {
                    on_down(n);
                }
                Ok(b)
            }
            Err(e) => Err(io::Error::new(io::ErrorKind::Other, e)),
        });
        let body: p429_pipeline::ByteStream = Box::pin(counted_stream);
        Ok(UpstreamResponse {
            status,
            headers,
            body,
        })
    }
}

pub struct AppState {
    pub config: Arc<ConfigState>,
    pub recorder: Arc<RecorderState>,
    pub platform: Arc<p429_platform::PlatformState>,
    pub translate: Arc<p429_translate::TranslateState>,
    pub logview: Arc<p429_logview::LogviewState>,
    pub upstream_client: UpstreamClient,
    pub console_addr: RwLock<String>,
    pub version: String,
    pub no_tray: bool,
    pub tray: TrayState,
    pub log_rng: Mutex<StdRng>,
    pub cancel: CancellationToken,
}

#[derive(Default)]
pub struct AppStateOptions {
    pub rng_seed: Option<u64>,
    pub platform: Option<Arc<p429_platform::PlatformState>>,
    pub config: Option<Arc<ConfigState>>,
    pub recorder: Option<Arc<RecorderState>>,
    pub upstream_client: Option<UpstreamClient>,
    pub version: Option<String>,
    pub degraded_reason: Option<String>,
}

impl std::fmt::Debug for AppStateOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppStateOptions")
            .field("rng_seed", &self.rng_seed)
            .field("version", &self.version)
            .field("degraded_reason", &self.degraded_reason)
            .finish()
    }
}

impl AppState {
    pub fn new(
        startup_cfg: Config,
        cfg_path: PathBuf,
        no_tray: bool,
        header_timeout_override: Option<Duration>,
    ) -> Arc<Self> {
        Self::new_with_options(
            startup_cfg,
            cfg_path,
            no_tray,
            header_timeout_override,
            AppStateOptions::default(),
        )
    }

    pub fn new_with_options(
        startup_cfg: Config,
        cfg_path: PathBuf,
        no_tray: bool,
        header_timeout_override: Option<Duration>,
        options: AppStateOptions,
    ) -> Arc<Self> {
        let config = options
            .config
            .unwrap_or_else(|| Arc::new(ConfigState::new()));
        config.set_current_path(&cfg_path);
        config.store(startup_cfg.clone());

        let header_timeout = match header_timeout_override {
            Some(d) => d,
            None => {
                if startup_cfg.upstream_header_timeout_s > 0.0 {
                    Duration::from_secs_f64(startup_cfg.upstream_header_timeout_s)
                } else {
                    Duration::ZERO
                }
            }
        };
        let upstream_client = options.upstream_client.unwrap_or_else(|| {
            UpstreamClient::new(header_timeout).unwrap_or_else(|_| {
                UpstreamClient::from_client(reqwest::Client::new(), header_timeout)
            })
        });

        let recorder = options
            .recorder
            .unwrap_or_else(|| Arc::new(RecorderState::new()));
        recorder.heat.set_from_config_path(&cfg_path);
        if !startup_cfg.log_file.is_empty() {
            recorder.set_log_file(Path::new(&startup_cfg.log_file));
        }
        let window = if startup_cfg.recent_sample_window > 0 {
            startup_cfg.recent_sample_window as usize
        } else {
            0
        };
        recorder.stats.reset_sample_cap(window);

        let platform = options
            .platform
            .unwrap_or_else(|| Arc::new(p429_platform::PlatformState::new()));
        let translate = Arc::new(p429_translate::TranslateState::new(
            config.clone(),
            platform.clone(),
        ));
        let logview = Arc::new(p429_logview::LogviewState::new(
            config.clone(),
            recorder.clone(),
            platform.clone(),
        ));
        let tray = TrayState::new(no_tray);
        recorder.stats.set_on_change(Some(tray.stats_observer()));

        let rng = match options.rng_seed {
            Some(seed) => StdRng::seed_from_u64(seed),
            None => StdRng::from_entropy(),
        };

        let version = options
            .version
            .unwrap_or_else(|| crate::VERSION.to_string());
        let app = Arc::new(Self {
            config,
            recorder,
            platform,
            translate,
            logview,
            upstream_client,
            console_addr: RwLock::new(String::new()),
            version,
            no_tray,
            tray,
            log_rng: Mutex::new(rng),
            cancel: CancellationToken::new(),
        });

        if let Some(reason) = options.degraded_reason.as_deref() {
            app.config.set_config_load_error(reason);
        }
        app.wire_console_deps();
        app
    }

    pub fn wire_console_deps(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let weak_reload = weak.clone();
        let reload: p429_logview::ReloadFn = Arc::new(move || {
            let app = weak_reload
                .upgrade()
                .ok_or_else(|| "proxy state gone".to_string())?;
            reload_config(&app)
        });
        let weak_sw = weak.clone();
        let switch: p429_logview::SwitchFn = Arc::new(move |p: &str| {
            let app = weak_sw
                .upgrade()
                .ok_or_else(|| "proxy state gone".to_string())?;
            switch_config(&app, Path::new(p))
        });
        let weak_clr = weak.clone();
        let clear_stats_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(app) = weak_clr.upgrade() {
                clear_stats(&app);
            }
        });
        let weak_tray = weak.clone();
        let tray_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(app) = weak_tray.upgrade() {
                notify_tray_cfg_changed(&app);
            }
        });
        self.logview.configure(p429_logview::Deps {
            version: self.version.clone(),
            reload_config: reload,
            switch_config: switch,
            clear_stats: clear_stats_cb,
            tray_cfg_changed: tray_cb,
        });
    }

    pub fn set_rng_seed(&self, seed: u64) {
        *self.log_rng.lock() = StdRng::seed_from_u64(seed);
    }

    pub fn rand01(&self) -> f64 {
        self.log_rng.lock().gen::<f64>()
    }
}

pub fn reload_config(app: &Arc<AppState>) -> Result<(), String> {
    let path = app.config.current_config_path();
    let (c, warns) = match load_config(&path) {
        Ok(v) => v,
        Err(e) => {
            let msg = e.to_string();
            app.config.set_config_load_error(&msg);
            app.recorder.log_line(&format!("[reload] failed: {msg}"));
            return Err(msg);
        }
    };
    app.config.set_config_load_error("");
    app.config.store(c.clone());
    app.config.set_config_warnings(warns.clone());
    if let Err(e) = app
        .translate
        .reconcile_responses_server(&c.responses_listen, crate::handler::main_next_handler(app))
    {
        app.recorder
            .log_line(&format!("[Responses] reconcile on reload failed: {e}"));
    }
    app.recorder.log_line(&format!(
        "[reload] config reloaded: http://{} -> {} (max retries {}, removed-key warnings={})",
        c.listen,
        c.upstream,
        c.max_retries,
        warns.len()
    ));
    Ok(())
}

pub fn switch_config(app: &Arc<AppState>, new_path: impl AsRef<Path>) -> Result<(), String> {
    let new_path = new_path.as_ref();
    let (c, warns) = match load_config(new_path) {
        Ok(v) => v,
        Err(e) => {
            app.recorder.log_line(&format!(
                "[switch] failed to load {}: {}",
                new_path.display(),
                e
            ));
            return Err(e.to_string());
        }
    };
    app.config.set_current_path(new_path);
    app.config.write_active_config_state(new_path);
    app.config.store(c.clone());
    app.config.set_config_load_error("");
    app.config.set_config_warnings(warns);
    if let Err(e) = app
        .translate
        .reconcile_responses_server(&c.responses_listen, crate::handler::main_next_handler(app))
    {
        app.recorder
            .log_line(&format!("[Responses] reconcile on switch failed: {e}"));
    }
    notify_tray_cfg_changed(app);
    app.recorder.log_line(&format!(
        "[switch] switched to {}: http://{} -> {} (max retries {})",
        new_path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        c.listen,
        c.upstream,
        c.max_retries
    ));
    Ok(())
}

pub fn notify_tray_cfg_changed(app: &AppState) {
    app.tray.notify_cfg_changed();
}

pub fn clear_stats(app: &AppState) {
    let window = app
        .config
        .current()
        .map(|c| c.recent_sample_window)
        .unwrap_or(0);
    app.recorder.clear_stats(window);
}

pub fn clear_stats_with_cfg(app: &AppState, cfg: &Config) {
    app.recorder.clear_stats(cfg.recent_sample_window);
}

pub fn clear_stats_window(app: &AppState, recent_sample_window: i64) {
    app.recorder.clear_stats(recent_sample_window);
}

pub fn resolve_program_ui_lang(app: &AppState) {
    let l = app.config.read_program_setting("ui-lang");
    if l == "zh" || l == "en" {
        app.platform.apply_ui_lang(&l);
        return;
    }
    let path = app.config.current_config_path();
    if let Ok(data) = std::fs::read(&path) {
        let probe: Option<String> = match p429_jsonutil::parse_go_value(&data) {
            Some(serde_json::Value::Object(map)) => match map.get("ui_lang") {
                None | Some(serde_json::Value::Null) => Some(String::new()),
                Some(serde_json::Value::String(s)) => Some(s.clone()),
                _ => None,
            },
            Some(serde_json::Value::Null) => Some(String::new()),
            _ => None,
        };
        if let Some(ui_lang) = probe {
            if ui_lang == "zh" || ui_lang == "en" {
                if let Err(e) = app.config.write_program_setting("ui-lang", &ui_lang) {
                    app.recorder.log_line(&format!(
                        "[lang] failed to write {}: {e}",
                        p429_config::PROGRAM_SETTINGS_FILE
                    ));
                }
                if let Some(out) = p429_jsonutil::set_top_level_json_value(&data, "ui_lang", None) {
                    if let Err(e) = std::fs::write(&path, &out) {
                        let base = path
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        app.recorder.log_line(&format!(
                            "[lang] failed to remove migrated ui_lang from {base}: {e}"
                        ));
                    }
                }
                app.platform.apply_ui_lang(&ui_lang);
                return;
            }
        }
    }
    app.platform.apply_ui_lang("");
}

pub fn load_startup_config(path: impl AsRef<Path>) -> (Config, Vec<String>, String) {
    let path = path.as_ref();
    match load_config(path) {
        Ok((c, warns)) => (c, warns, String::new()),
        Err(e) => {
            let data = std::fs::read(path).unwrap_or_default();
            let c = salvage_config(&data);
            let base = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            (c, Vec::new(), format!("{base}: {e}"))
        }
    }
}

pub fn console_addr(app: &AppState) -> String {
    let bound = app.console_addr.read().clone();
    if !bound.is_empty() {
        return bound;
    }
    app.config
        .current()
        .map(|c| c.listen.clone())
        .unwrap_or_default()
}

pub fn fatal_startup_error(
    recorder: Option<&RecorderState>,
    message: &str,
    no_tray: bool,
) -> ProxyError {
    if let Some(r) = recorder {
        r.log_line(message);
    }
    if !no_tray {
        p429_platform::report_startup_failure(message);
    }
    ProxyError::Message(message.to_string())
}

pub struct ServerHandle {
    pub bound_addr: std::net::SocketAddr,
    pub shutdown: tokio::sync::oneshot::Sender<()>,
    pub join: tokio::task::JoinHandle<()>,
    pub cancel: CancellationToken,
}

impl ServerHandle {
    pub fn base_url(&self) -> String {
        format!("http://{}", self.bound_addr)
    }

    pub fn abort(&self) {
        self.cancel.cancel();
        self.join.abort();
    }

    pub async fn shutdown(mut self) {
        let _ = self.shutdown.send(());
        self.cancel.cancel();
        if let Ok(Ok(())) = tokio::time::timeout(Duration::from_secs(3), &mut self.join).await {
        } else {
            self.join.abort();
        }
    }
}

pub struct ServerGuard {
    pub handle: ServerHandle,
}

impl Drop for ServerGuard {
    fn drop(&mut self) {
        self.handle.cancel.cancel();
        self.handle.join.abort();
    }
}

pub async fn start_server(
    app: Arc<AppState>,
    listen_override: Option<&str>,
) -> io::Result<ServerHandle> {
    let listen = match listen_override {
        Some(s) => s.to_string(),
        None => app
            .config
            .current()
            .map(|c| c.listen.clone())
            .unwrap_or_default(),
    };

    let bind_std = |addr: &str| -> io::Result<std::net::TcpListener> {
        let l = std::net::TcpListener::bind(addr)?;
        l.set_nonblocking(true)?;
        Ok(l)
    };

    let mut used_fallback = false;
    let listener_std = match bind_std(&listen) {
        Ok(l) => l,
        Err(first_err) => {
            if app.config.config_load_error().is_empty() {
                return Err(first_err);
            }
            let mut bound = None;
            let mut last_err = first_err;
            for fallback in ["127.0.0.1:8080", "127.0.0.1:0"] {
                match bind_std(fallback) {
                    Ok(l) => {
                        bound = Some(l);
                        used_fallback = true;
                        break;
                    }
                    Err(e) => last_err = e,
                }
            }
            let Some(l) = bound else {
                return Err(last_err);
            };
            app.recorder.log_line(&format!(
                "[config] console moved from {listen} because it was unusable"
            ));
            l
        }
    };
    let listener = tokio::net::TcpListener::from_std(listener_std)?;
    let bound_addr = listener.local_addr()?;
    *app.console_addr.write() = bound_addr.to_string();
    if used_fallback {
        app.recorder
            .log_line(&format!("console fallback bound at {bound_addr}"));
    }

    let _ = app.recorder.heat.load(unix_secs_now());
    let srv_cancel = CancellationToken::new();
    let heat_cancel = srv_cancel.child_token();
    let heat_saver = app
        .recorder
        .heat
        .spawn_saver_loop_shared(heat_cancel.clone());

    let router = crate::handler::main_router(app.clone());
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let cancel_for_task = srv_cancel.clone();
    let app_cancel = app.cancel.clone();
    let app_for_err = app.clone();

    let join = tokio::spawn(async move {
        let graceful = async move {
            tokio::select! {
                _ = shutdown_rx => {},
                _ = cancel_for_task.cancelled() => {},
                _ = app_cancel.cancelled() => {},
            }
        };
        let res = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(graceful)
        .await;
        if let Err(e) = res {
            app_for_err.recorder.log_line(&format!(
                "[server] HTTP server on {bound_addr} stopped: {e}"
            ));
        }
        heat_cancel.cancel();
        heat_saver.abort();
    });

    app.recorder.log_line(&format!(
        "console: http://{}{}",
        bound_addr,
        p429_logview::VIEWER_PATH
    ));

    Ok(ServerHandle {
        bound_addr,
        shutdown: shutdown_tx,
        join,
        cancel: srv_cancel,
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CliFlags {
    pub config: String,
    pub no_tray: bool,
    pub version: bool,
    pub help: bool,
}

fn parse_go_bool(s: &str) -> Option<bool> {
    match s {
        "1" | "t" | "T" | "true" | "TRUE" | "True" => Some(true),
        "0" | "f" | "F" | "false" | "FALSE" | "False" => Some(false),
        _ => None,
    }
}

pub fn parse_cli_args(args: &[String]) -> Result<CliFlags, String> {
    let mut flags = CliFlags::default();
    let mut i = 0usize;
    while i < args.len() {
        let s = args[i].as_str();
        let b = s.as_bytes();
        if b.len() < 2 || b[0] != b'-' {
            break;
        }
        let num_minuses = if b[1] == b'-' {
            if b.len() == 2 {
                break;
            }
            2usize
        } else {
            1usize
        };
        let name_part = &s[num_minuses..];
        if name_part.is_empty() || name_part.starts_with('-') || name_part.starts_with('=') {
            return Err(format!("bad flag syntax: {s}"));
        }
        let (name, val_opt) = match name_part.find('=') {
            Some(eq) => (&name_part[..eq], Some(&name_part[eq + 1..])),
            None => (name_part, None),
        };
        match name {
            "config" => {
                if let Some(v) = val_opt {
                    flags.config = v.to_string();
                    i += 1;
                } else if i + 1 < args.len() {
                    flags.config = args[i + 1].clone();
                    i += 2;
                } else {
                    return Err(format!("flag needs an argument: -{name}"));
                }
            }
            "no-tray" | "version" | "help" | "h" => {
                let val = match val_opt {
                    Some(v) => match parse_go_bool(v) {
                        Some(b) => b,
                        None => {
                            return Err(format!(
                                "invalid boolean value \"{v}\" for -{name}: parse error"
                            ))
                        }
                    },
                    None => true,
                };
                match name {
                    "no-tray" => flags.no_tray = val,
                    "version" => flags.version = val,
                    _ => flags.help = val,
                }
                i += 1;
            }
            _ => return Err(format!("flag provided but not defined: -{name}")),
        }
    }
    Ok(flags)
}

pub async fn run_from_args(args: Vec<String>) -> Result<(), ProxyError> {
    let flags = parse_cli_args(&args).map_err(ProxyError::Message)?;
    if flags.help {
        println!(
            "Usage: proxy429 [-config path] [-no-tray] [-version]\n\
             -config: config file path (empty = look up ./config.json then user config dir)\n\
             -no-tray: run without the system tray (headless); stop with Ctrl+C\n\
             -version: print version and exit"
        );
        return Ok(());
    }
    if flags.version {
        println!("proxy429 {}", crate::VERSION);
        return Ok(());
    }

    let config_path = resolve_config_path(&flags.config);
    let (c, warns, degraded) = load_startup_config(&config_path);
    let app = AppState::new(c.clone(), config_path.clone(), flags.no_tray, None);
    app.config.set_config_load_error(&degraded);
    app.config.set_config_warnings(warns.clone());

    // Go redirects the standard logger into the log ring + stderr (+ log_file); wire the `log`
    // crate macros ([done]/[interrupted]/[rewrite]/[Responses]/[proxycheck]) the same way.
    let _ = log::set_boxed_logger(Box::new(p429_recorder::Logger::with_weak(
        Arc::downgrade(&app.recorder),
        log::LevelFilter::Info,
        true,
    )));
    log::set_max_level(log::LevelFilter::Info);

    if !c.log_file.is_empty() {
        app.recorder
            .log_line(&format!("[log] also writing to file {}", c.log_file));
    }
    for k in &warns {
        app.recorder.log_line(&format!(
            "[config] WARNING: {}",
            p429_config::config_key_notice_en(k)
        ));
    }
    if !degraded.is_empty() {
        app.recorder.log_line(&format!("[config] DEGRADED: {degraded} — the file was not applied; nothing is forwarded. The console stays reachable so the file can be fixed on the Config tab, then saved and reloaded."));
    }
    app.recorder.log_line(&format!(
        "proxy started {} -> forwarding to {} (max retries {}, classifier thinking: cc={} codex={} grok={})",
        app.version,
        c.upstream,
        c.max_retries,
        classifier_thinking_mode_for(Some(&c), ClassifierSource::Cc),
        classifier_thinking_mode_for(Some(&c), ClassifierSource::Codex),
        classifier_thinking_mode_for(Some(&c), ClassifierSource::Grok),
    ));

    resolve_program_ui_lang(&app);

    let handle = match start_server(app.clone(), Some(&c.listen)).await {
        Ok(h) => h,
        Err(e) => {
            let msg = format!("failed to listen on {}: {e}", c.listen);
            return Err(fatal_startup_error(
                Some(&app.recorder),
                &msg,
                flags.no_tray,
            ));
        }
    };

    if let Err(e) = app
        .translate
        .reconcile_responses_server(&c.responses_listen, crate::handler::main_next_handler(&app))
    {
        app.recorder
            .log_line(&format!("[Responses] reconcile at startup failed: {e}"));
    }

    {
        let platform = app.platform.clone();
        let weak = Arc::downgrade(&app);
        let cancel = app.cancel.clone();
        tokio::spawn(async move {
            platform
                .watch_proxy_hijack(
                    move || {
                        weak.upgrade()
                            .and_then(|a| {
                                a.config.current().map(|cfg| cfg.responses_listen.clone())
                            })
                            .unwrap_or_default()
                    },
                    Arc::new(p429_platform::OsSystemProbe),
                    cancel,
                )
                .await;
        });
    }

    let run_tray = !flags.no_tray && cfg!(all(feature = "tray", any(windows, target_os = "macos")));
    if !run_tray {
        app.recorder
            .log_line("no-tray mode: system tray disabled; Ctrl+C to stop");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = app.cancel.cancelled() => {},
        }
    } else {
        #[cfg(all(feature = "tray", any(windows, target_os = "macos")))]
        {
            let app_sig = app.clone();
            tokio::spawn(async move {
                let _ = tokio::signal::ctrl_c().await;
                app_sig.cancel.cancel();
            });
            let app_tray = app.clone();
            let rt = tokio::runtime::Handle::current();
            #[cfg(target_os = "windows")]
            {
                let _ = tokio::task::spawn_blocking(move || {
                    crate::tray::gui::run_tray_loop(app_tray, rt);
                })
                .await;
            }
            #[cfg(target_os = "macos")]
            {
                // `Runtime::block_on` polls the root future on the calling (main) thread, and
                // `tray-icon` on macOS checks MainThreadMarker and needs AppKit on that thread.
                crate::tray::gui::run_tray_loop(app_tray, rt);
            }
        }
        #[cfg(not(all(feature = "tray", any(windows, target_os = "macos"))))]
        {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {},
                _ = app.cancel.cancelled() => {},
            }
        }
    }

    app.cancel.cancel();
    let _ = handle.shutdown.send(());
    app.translate.shutdown_responses_server();
    let mut join = handle.join;
    if tokio::time::timeout(Duration::from_secs(3), &mut join)
        .await
        .is_err()
    {
        join.abort();
    }
    Ok(())
}
