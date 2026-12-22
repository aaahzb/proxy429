//! lazyApply preview endpoint (`internal/logview/preview.go`).

use p429_config::materialize_lazy_apply;
use p429_pipeline::{http_plain_error, ProxyRequest, ProxyResponse};
use p429_platform::is_local_remote;

use crate::logview::{json_response, LogviewState};

pub async fn handle_lazy_apply_preview(
    _state: &LogviewState,
    req: ProxyRequest,
) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        let mut r = http_plain_error(405, "POST only");
        r.headers.insert(
            http::header::ALLOW,
            http::HeaderValue::from_static("POST"),
        );
        return r;
    }
    match materialize_lazy_apply(&req.body) {
        Ok(out) => json_response(out, true),
        Err(e) => http_plain_error(400, &format!("invalid config: {e}")),
    }
}

pub async fn lazy_apply_preview_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_lazy_apply_preview(state, req).await
}
