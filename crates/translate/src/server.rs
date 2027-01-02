use std::sync::Arc;

use bytes::Bytes;
use futures::StreamExt;
use http::{HeaderMap, HeaderValue, Method};
use serde_json::Value;

use p429_config::{
    allow_no_think_block4_anthropic, effective_convert_off2low, effective_fallback_thinking,
    effective_route_no_search, effective_route_thinking, match_route_rule, Config, ConfigState,
};
use p429_jsonutil::{obj_str, to_go_json_vec, to_int64};
use p429_pipeline::{
    bridge, http_plain_error, write_chat_error, write_responses_error, BufferSink, DownMsg,
    FlightTap, N2LMode, NextHandler, ProxyError, ProxyRequest, ProxyResponse, RequestMeta,
    ResponseControl, SearchReplayCtx, TranslatedKind, WriterKind,
};
use p429_platform::is_local_remote;

use crate::chat_stream::ChatTranslatingWriter;
use crate::responses::{
    match_passthrough_responses_route, match_search_triple_for_request, responses_fast_route_takes,
    responses_has_web_search, responses_reasoning_echo, responses_think_mode,
    responses_to_anthropic_triple_uncapped_cutoff, SearchCutoffMap, TranslateState,
};
use crate::responses_stream::TranslatingWriter;

pub const ROUTER_MAX_BODY: usize = 64 << 20;

pub struct ResponsesServerSlot {
    pub target_listen: String,
    pub bound_addr: Option<std::net::SocketAddr>,
    pub stop: Option<tokio::sync::oneshot::Sender<()>>,
    pub task: Option<tokio::task::JoinHandle<()>>,
}

impl Default for ResponsesServerSlot {
    fn default() -> Self {
        Self {
            target_listen: String::new(),
            bound_addr: None,
            stop: None,
            task: None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct TranslateCore {
    pub config: Arc<ConfigState>,
    pub cutoff: Arc<SearchCutoffMap>,
}

impl TranslateState {
    pub fn reconcile_responses_server(
        &self,
        listen: &str,
        next: NextHandler,
    ) -> std::io::Result<Option<std::net::SocketAddr>> {
        let mut slot = self.responses_srv.lock();
        if slot.target_listen == listen {
            return Ok(slot.bound_addr);
        }
        if let Some(stop) = slot.stop.take() {
            let _ = stop.send(());
        }
        if let Some(task) = slot.task.take() {
            task.abort();
        }
        slot.bound_addr = None;

        if listen.is_empty() {
            if !slot.target_listen.is_empty() {
                log::info!("[Responses] listener closed after config change");
            }
            slot.target_listen.clear();
            return Ok(None);
        }

        let handle = match tokio::runtime::Handle::try_current() {
            Ok(h) => h,
            Err(e) => {
                slot.target_listen.clear();
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    format!("no tokio runtime for Responses server: {e}"),
                ));
            }
        };
        let _enter = handle.enter();

        let std_listener = match std::net::TcpListener::bind(listen) {
            Ok(l) => l,
            Err(e) => {
                let mut last_err = e;
                let mut found = None;
                if last_err.kind() == std::io::ErrorKind::AddrInUse {
                    for _ in 0..60 {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        match std::net::TcpListener::bind(listen) {
                            Ok(l) => {
                                found = Some(l);
                                break;
                            }
                            Err(e2) => last_err = e2,
                        }
                    }
                }
                match found {
                    Some(l) => l,
                    None => {
                        log::warn!("[Responses] listen {listen} failed: {last_err} (Responses API disabled; main proxy unaffected)");
                        slot.target_listen.clear();
                        return Err(last_err);
                    }
                }
            }
        };
        if let Err(e) = std_listener.set_nonblocking(true) {
            log::warn!("[Responses] listen {listen} failed: {e} (Responses API disabled; main proxy unaffected)");
            slot.target_listen.clear();
            return Err(e);
        }
        let tokio_listener = match tokio::net::TcpListener::from_std(std_listener) {
            Ok(l) => l,
            Err(e) => {
                log::warn!("[Responses] listen {listen} failed: {e} (Responses API disabled; main proxy unaffected)");
                slot.target_listen.clear();
                return Err(e);
            }
        };
        let bound = tokio_listener.local_addr()?;

        let app = build_responses_router(self.core(), next);
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let task = handle.spawn(async move {
            let srv = axum::serve(
                tokio_listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                let _ = stop_rx.await;
            });
            if let Err(e) = srv.await {
                log::warn!("[Responses] server exited: {e}");
            }
        });

        slot.target_listen = listen.to_string();
        slot.bound_addr = Some(bound);
        slot.stop = Some(stop_tx);
        slot.task = Some(task);
        log::info!("[Responses] OpenAI Responses/Chat Completions API listening on http://{bound} (requests translated to Anthropic via the main pipeline)");
        Ok(Some(bound))
    }

    pub fn responses_bound_addr(&self) -> Option<std::net::SocketAddr> {
        self.responses_srv.lock().bound_addr
    }

    pub fn shutdown_responses_server(&self) {
        let mut slot = self.responses_srv.lock();
        if let Some(stop) = slot.stop.take() {
            let _ = stop.send(());
        }
        if let Some(task) = slot.task.take() {
            task.abort();
        }
        slot.bound_addr = None;
        slot.target_listen.clear();
    }
}

impl Drop for TranslateState {
    fn drop(&mut self) {
        self.shutdown_responses_server();
    }
}

pub(crate) trait BridgeWriter: Send + 'static {
    fn client_stream_flag(&self) -> bool;
    fn set_upstream_head(&mut self, status: u16, headers: &HeaderMap);
    fn sync_ctrl(&mut self);
    fn write_chunk(&mut self, b: &[u8]);
    fn finish_conv(&mut self);
    fn sink_wrote_head(&self) -> bool;
    fn sink_head_parts(&self) -> (u16, HeaderMap);
    fn drain_pending_bytes(&mut self) -> Vec<u8>;
    fn down_tap_handle(&self) -> Option<Arc<dyn FlightTap>>;
    fn into_sink(self) -> BufferSink;
}

impl BridgeWriter for TranslatingWriter {
    fn client_stream_flag(&self) -> bool {
        self.client_stream
    }
    fn set_upstream_head(&mut self, status: u16, headers: &HeaderMap) {
        self.header = headers.clone();
        self.set_status(status);
    }
    fn sync_ctrl(&mut self) {
        self.sync_from_ctrl();
    }
    fn write_chunk(&mut self, b: &[u8]) {
        self.write(b);
    }
    fn finish_conv(&mut self) {
        self.finish();
    }
    fn sink_wrote_head(&self) -> bool {
        self.sink.wrote_head
    }
    fn sink_head_parts(&self) -> (u16, HeaderMap) {
        (self.sink.status, self.sink.headers.clone())
    }
    fn drain_pending_bytes(&mut self) -> Vec<u8> {
        self.take_pending_bytes()
    }
    fn down_tap_handle(&self) -> Option<Arc<dyn FlightTap>> {
        self.down_tap_handle()
    }
    fn into_sink(self) -> BufferSink {
        self.sink
    }
}

impl BridgeWriter for ChatTranslatingWriter {
    fn client_stream_flag(&self) -> bool {
        self.client_stream
    }
    fn set_upstream_head(&mut self, status: u16, headers: &HeaderMap) {
        self.header = headers.clone();
        self.set_status(status);
    }
    fn sync_ctrl(&mut self) {
        self.sync_from_ctrl();
    }
    fn write_chunk(&mut self, b: &[u8]) {
        self.write(b);
    }
    fn finish_conv(&mut self) {
        self.finish();
    }
    fn sink_wrote_head(&self) -> bool {
        self.sink.wrote_head
    }
    fn sink_head_parts(&self) -> (u16, HeaderMap) {
        (self.sink.status, self.sink.headers.clone())
    }
    fn drain_pending_bytes(&mut self) -> Vec<u8> {
        self.take_pending_bytes()
    }
    fn down_tap_handle(&self) -> Option<Arc<dyn FlightTap>> {
        self.down_tap_handle()
    }
    fn into_sink(self) -> BufferSink {
        self.sink
    }
}

async fn flush_sink_to_channel<W: BridgeWriter>(
    tw: &mut W,
    tx: &tokio::sync::mpsc::Sender<DownMsg>,
    head_sent: &mut bool,
) -> bool {
    if !*head_sent && tw.sink_wrote_head() {
        let (st, hdrs) = tw.sink_head_parts();
        if tx.send(DownMsg::Head(st, hdrs)).await.is_err() {
            return false;
        }
        *head_sent = true;
    }
    let bytes = tw.drain_pending_bytes();
    if !bytes.is_empty() {
        if tx.send(DownMsg::Chunk(Bytes::from(bytes))).await.is_err() {
            return false;
        }
    }
    true
}

pub(crate) async fn bridge_next_response<W: BridgeWriter>(
    mut tw: W,
    upstream: ProxyResponse,
) -> Result<ProxyResponse, ProxyError> {
    let status = upstream.status.as_u16();
    let is_sse_ct = upstream
        .headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase()
        .contains("text/event-stream");
    let client_stream = tw.client_stream_flag();
    tw.set_upstream_head(status, &upstream.headers);
    tw.sync_ctrl();

    if status == 200 && is_sse_ct && client_stream {
        let (tx, bh) = bridge(64);
        tokio::spawn(async move {
            let mut head_sent = false;
            let mut stream = upstream.body;
            let mut disconnected = false;
            while let Some(item) = stream.next().await {
                let chunk = match item {
                    Ok(b) => b,
                    Err(_) => break,
                };
                tw.sync_ctrl();
                tw.write_chunk(&chunk);
                if !flush_sink_to_channel(&mut tw, &tx, &mut head_sent).await {
                    disconnected = true;
                    break;
                }
            }
            if !disconnected {
                tw.sync_ctrl();
                tw.finish_conv();
                let _ = flush_sink_to_channel(&mut tw, &tx, &mut head_sent).await;
                if !head_sent {
                    let (st, hdrs) = tw.sink_head_parts();
                    let _ = tx.send(DownMsg::Head(st, hdrs)).await;
                }
            }
            if let Some(t) = tw.down_tap_handle() {
                t.refresh_archived_down();
            }
        });
        return Ok(bh.into_proxy_response().await);
    }

    let mut stream = upstream.body;
    while let Some(item) = stream.next().await {
        match item {
            Ok(b) => {
                tw.write_chunk(&b);
            }
            Err(_) => break,
        }
    }
    tw.finish_conv();
    if let Some(t) = tw.down_tap_handle() {
        t.refresh_archived_down();
    }
    Ok(tw.into_sink().into_response())
}

fn fresh_anthropic_headers(req: &ProxyRequest) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        http::HeaderName::from_static("anthropic-version"),
        HeaderValue::from_static("2023-06-01"),
    );
    let auth = req.header("authorization");
    if !auth.is_empty() {
        if let Ok(v) = HeaderValue::from_str(auth) {
            headers.insert(http::header::AUTHORIZATION, v);
        }
    }
    let xak = req.header("x-api-key");
    if !xak.is_empty() {
        if let Ok(v) = HeaderValue::from_str(xak) {
            headers.insert(http::HeaderName::from_static("x-api-key"), v);
        }
    }
    headers
}

pub fn responses_handler(state: Arc<crate::TranslateState>, next: NextHandler) -> NextHandler {
    let core = state.core();
    Arc::new(move |req: ProxyRequest| {
        let core = core.clone();
        let next = next.clone();
        Box::pin(async move { serve_responses_with_core(&core, next, req).await })
    })
}

pub async fn serve_responses(
    state: Arc<crate::TranslateState>,
    next: NextHandler,
    req: ProxyRequest,
) -> Result<ProxyResponse, ProxyError> {
    serve_responses_with_core(&state.core(), next, req).await
}

pub(crate) async fn serve_responses_with_core(
    core: &TranslateCore,
    next: NextHandler,
    req: ProxyRequest,
) -> Result<ProxyResponse, ProxyError> {
    if !is_local_remote(&req.remote_addr) {
        return Ok(http_plain_error(403, "forbidden (local only)"));
    }
    if req.method == Method::HEAD {
        return Ok(ProxyResponse::empty(200));
    }
    if req.method != Method::POST {
        return Ok(write_responses_error(
            405,
            "invalid_request_error",
            "only POST is supported",
        ));
    }
    let body = match crate::util::parse_go_map_bytes(&req.body) {
        Ok(opt) => opt.unwrap_or_default(),
        Err(e) => {
            return Ok(write_responses_error(
                400,
                "invalid_request_error",
                &format!("invalid JSON: {e}"),
            ));
        }
    };

    let cfg_default;
    let cfg: &Config = match core.config.current() {
        Some(c) => {
            cfg_default = c;
            cfg_default.as_ref()
        }
        None => {
            cfg_default = Arc::new(Config::default());
            cfg_default.as_ref()
        }
    };

    let client_stream = body
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let orig_model = obj_str(Some(&body), "model").to_string();
    let reasoning_echo = responses_reasoning_echo(&body);
    let mut conv_id = obj_str(Some(&body), "prompt_cache_key").to_string();
    if conv_id.is_empty() {
        conv_id = body
            .get("client_metadata")
            .and_then(|v| v.as_object())
            .map(|cm| obj_str(Some(cm), "thread_id").to_string())
            .unwrap_or_default();
    }
    let think = responses_think_mode(&body);

    if match_passthrough_responses_route(cfg, &orig_model).is_some() {
        let mut meta = req.meta.clone();
        meta.translated = TranslatedKind::ResponsesRaw;
        meta.conv_id = conv_id.clone();
        meta.think = think.clone();
        meta.ctrl = None;
        meta.req_down = None;
        meta.n2l = N2LMode::None;
        meta.search_replay = None;
        meta.alpha_search = req.meta.alpha_search;
        meta.cancel = req.meta.cancel.clone();
        let r2 = req.internal_child("/v1/responses", req.body.clone(), req.headers.clone(), meta);
        return match next(r2).await {
            Ok(resp) => Ok(resp),
            Err(e) => {
                log::warn!("[responses-raw] passthrough inner handler error: {e}");
                Ok(write_responses_error(
                    502,
                    "api_error",
                    "Internal server error",
                ))
            }
        };
    }

    let cutoff = if !conv_id.is_empty() {
        core.cutoff.cutoff_for(&conv_id)
    } else {
        None
    };
    let mut replay = SearchReplayCtx {
        conv_id: conv_id.clone(),
        proactive_cutoff: 0,
        restored: Vec::new(),
    };
    let mut think_style = String::new();
    let mut off2_low = String::new();
    if let Some(rr) = match_route_rule(cfg, &orig_model) {
        think_style = effective_route_thinking(Some(cfg), Some(rr));
        off2_low = effective_convert_off2low(
            Some(cfg),
            &rr.convert_off2low,
            rr.presence
                .written("convertOff2Low", !rr.convert_off2low.is_empty()),
            rr.no_lazy_apply,
        );
        if let Some(sf) = cfg.search_fallback.as_ref() {
            if !sf.url.is_empty()
                && effective_route_no_search(Some(cfg), Some(rr))
                && responses_has_web_search(&body)
                && !responses_fast_route_takes(cfg, &orig_model)
            {
                think_style = effective_fallback_thinking(Some(cfg), Some(sf));
            }
        }
    }
    if orig_model == "fast_route" {
        if let Some(fr) = cfg.fast_route.as_ref() {
            off2_low = effective_convert_off2low(
                Some(cfg),
                &fr.convert_off2low,
                fr.presence
                    .written("convertOff2Low", !fr.convert_off2low.is_empty()),
                fr.no_lazy_apply,
            );
        }
    }

    let req_triple =
        match_search_triple_for_request(cfg, &orig_model, req.header("authorization"), "");
    let client_max_output_tokens = body
        .get("max_output_tokens")
        .map(to_int64)
        .filter(|v| *v > 0);
    let uncap_tokens = p429_config::no_max_token_cap(Some(cfg));
    let triple_res = if uncap_tokens {
        responses_to_anthropic_triple_uncapped_cutoff(
            &body,
            req_triple.as_ref(),
            Some(&mut replay),
            &think_style,
            off2_low == "translate" || off2_low == "all",
            allow_no_think_block4_anthropic(Some(cfg)),
            cfg.keep_mid_conversation_developer,
            cutoff,
        )
    } else {
        crate::responses::responses_to_anthropic_triple_cutoff(
            &body,
            req_triple.as_ref(),
            Some(&mut replay),
            &think_style,
            off2_low == "translate" || off2_low == "all",
            allow_no_think_block4_anthropic(Some(cfg)),
            cfg.keep_mid_conversation_developer,
            cutoff,
        )
    };
    let (mut anth, reg, n2l) = match triple_res {
        Ok(v) => v,
        Err(e) => {
            return Ok(write_responses_error(
                400,
                "invalid_request_error",
                &e.to_string(),
            ))
        }
    };
    anth.insert("stream".to_string(), Value::Bool(true));
    if orig_model == "fast_route"
        && cfg
            .fast_route
            .as_ref()
            .is_some_and(|fr| !fr.url.is_empty() && !fr.model.is_empty())
    {
        anth.insert("speed".to_string(), Value::String("fast".to_string()));
    }
    let new_body = to_go_json_vec(&Value::Object(anth));

    let headers = fresh_anthropic_headers(&req);
    let ctrl = Arc::new(ResponseControl::new(WriterKind::ResponsesTranslate));
    if uncap_tokens {
        if let Some(mot) = client_max_output_tokens {
            ctrl.set_max_output_tokens_echo(mot);
        }
    }
    let mut meta = req.meta.clone();
    meta.translated = TranslatedKind::Responses;
    meta.conv_id = conv_id;
    meta.think = String::new();
    meta.n2l = n2l;
    meta.req_down = Some(req.body.clone());
    meta.search_replay = Some(replay);
    meta.alpha_search = req.meta.alpha_search;
    meta.cancel = req.meta.cancel.clone();
    meta.ctrl = Some(ctrl.clone());

    let r2 = req.internal_child("/v1/messages", Bytes::from(new_body), headers, meta);
    let mut tw = TranslatingWriter::new(client_stream, &orig_model, Some(reg));
    tw.set_reasoning_echo(reasoning_echo);
    tw.set_strip_thinking(n2l == N2LMode::Stealth);
    tw.set_conv_strip_thinking(n2l == N2LMode::Stealth);
    tw.set_ctrl(ctrl);

    match next(r2).await {
        Ok(upstream) => bridge_next_response(tw, upstream).await,
        Err(e) => {
            log::warn!("[responses] inner pipeline error: {e}");
            Ok(write_responses_error(
                502,
                "api_error",
                "Internal server error",
            ))
        }
    }
}

#[derive(Clone)]
struct RouterCtx {
    core: TranslateCore,
    next: NextHandler,
}

pub fn responses_router(state: Arc<crate::TranslateState>, next: NextHandler) -> axum::Router<()> {
    build_responses_router(state.core(), next)
}

pub(crate) fn build_responses_router(core: TranslateCore, next: NextHandler) -> axum::Router<()> {
    let ctx = RouterCtx { core, next };
    axum::Router::new()
        .route("/v1/responses", axum::routing::any(axum_responses))
        .route("/responses", axum::routing::any(axum_responses))
        .route("/v1/alpha/search", axum::routing::any(axum_alpha))
        .route("/alpha/search", axum::routing::any(axum_alpha))
        .route("/v1/chat/completions", axum::routing::any(axum_chat))
        .route("/chat/completions", axum::routing::any(axum_chat))
        .fallback(axum_not_found)
        .with_state(ctx)
}

fn router_peer_addr(req: &axum::extract::Request) -> String {
    let peer = p429_pipeline::peer_addr_from_extensions(req.extensions());
    if peer.is_empty() {
        "127.0.0.1:12345".to_string()
    } else {
        peer
    }
}

async fn axum_responses(
    axum::extract::State(ctx): axum::extract::State<RouterCtx>,
    req: axum::extract::Request,
) -> axum::response::Response {
    let remote = router_peer_addr(&req);
    match ProxyRequest::from_axum(req, remote, RequestMeta::default(), ROUTER_MAX_BODY).await {
        Ok(pr) => match serve_responses_with_core(&ctx.core, ctx.next.clone(), pr).await {
            Ok(r) => r.into_axum(),
            Err(e) => {
                log::warn!("[responses] handler error: {e}");
                write_responses_error(502, "api_error", "Internal server error").into_axum()
            }
        },
        Err(_) => {
            write_responses_error(400, "invalid_request_error", "read body failed").into_axum()
        }
    }
}

async fn axum_alpha(
    axum::extract::State(ctx): axum::extract::State<RouterCtx>,
    req: axum::extract::Request,
) -> axum::response::Response {
    let remote = router_peer_addr(&req);
    match ProxyRequest::from_axum(req, remote, RequestMeta::default(), ROUTER_MAX_BODY).await {
        Ok(pr) => {
            match crate::search_endpoint::serve_alpha_with_core(&ctx.core, ctx.next.clone(), pr)
                .await
            {
                Ok(r) => r.into_axum(),
                Err(e) => http_plain_error(502, &e.to_string()).into_axum(),
            }
        }
        Err(_) => http_plain_error(400, "read body failed").into_axum(),
    }
}

async fn axum_chat(
    axum::extract::State(ctx): axum::extract::State<RouterCtx>,
    req: axum::extract::Request,
) -> axum::response::Response {
    let remote = router_peer_addr(&req);
    match ProxyRequest::from_axum(req, remote, RequestMeta::default(), ROUTER_MAX_BODY).await {
        Ok(pr) => match crate::chat::serve_chat_with_core(&ctx.core, ctx.next.clone(), pr).await {
            Ok(r) => r.into_axum(),
            Err(e) => {
                log::warn!("[chat] handler error: {e}");
                write_chat_error(502, "api_error", "Internal server error").into_axum()
            }
        },
        Err(_) => write_chat_error(400, "invalid_request_error", "read body failed").into_axum(),
    }
}

async fn axum_not_found() -> axum::response::Response {
    http_plain_error(404, "404 page not found").into_axum()
}
