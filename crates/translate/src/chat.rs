use std::sync::Arc;

use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method};
use serde_json::{json, Map, Value};

use p429_config::{
    allow_no_think_block4_anthropic, effective_convert_off2low, effective_route_thinking,
    match_route_rule, Config,
};
use p429_jsonutil::{obj_str, to_go_json_vec, to_int64};
use p429_pipeline::{
    http_plain_error, write_chat_error, N2LMode, NextHandler, ProxyError, ProxyRequest,
    ProxyResponse, ResponseControl, TranslatedKind, WriterKind,
};
use p429_platform::is_local_remote;

use crate::chat_stream::ChatTranslatingWriter;
use crate::responses::{is_meaningful_text, responses_to_anthropic_triple_uncapped};
use crate::server::{bridge_next_response, TranslateCore};

pub fn chat_completions_handler(
    state: Arc<crate::TranslateState>,
    next: NextHandler,
) -> NextHandler {
    let core = state.core();
    Arc::new(move |req: ProxyRequest| {
        let core = core.clone();
        let next = next.clone();
        Box::pin(async move { serve_chat_with_core(&core, next, req).await })
    })
}

pub async fn serve_chat_completions(
    state: Arc<crate::TranslateState>,
    next: NextHandler,
    req: ProxyRequest,
) -> Result<ProxyResponse, ProxyError> {
    serve_chat_with_core(&state.core(), next, req).await
}

pub(crate) async fn serve_chat_with_core(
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
        return Ok(write_chat_error(
            405,
            "invalid_request_error",
            "only POST is supported",
        ));
    }
    let body = match crate::util::parse_go_map_bytes(&req.body) {
        Ok(opt) => opt.unwrap_or_default(),
        Err(e) => {
            return Ok(write_chat_error(
                400,
                "invalid_request_error",
                &format!("invalid JSON: {e}"),
            ));
        }
    };

    let cfg_owned;
    let cfg: &Config = match core.config.current() {
        Some(c) => {
            cfg_owned = c;
            cfg_owned.as_ref()
        }
        None => {
            cfg_owned = Arc::new(Config::default());
            cfg_owned.as_ref()
        }
    };

    let client_stream = body
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let include_usage = body
        .get("stream_options")
        .and_then(|v| v.as_object())
        .and_then(|so| so.get("include_usage"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let orig_model = obj_str(Some(&body), "model").to_string();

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

    let chat_body = chat_to_responses(&body);
    let triple_res = if p429_config::no_max_token_cap(Some(cfg)) {
        responses_to_anthropic_triple_uncapped(
            &chat_body,
            None,
            None,
            &think_style,
            off2_low == "translate" || off2_low == "all",
            allow_no_think_block4_anthropic(Some(cfg)),
            cfg.keep_mid_conversation_developer,
        )
    } else {
        crate::responses::responses_to_anthropic_triple(
            &chat_body,
            None,
            None,
            &think_style,
            off2_low == "translate" || off2_low == "all",
            allow_no_think_block4_anthropic(Some(cfg)),
            cfg.keep_mid_conversation_developer,
        )
    };
    let (mut anth, _reg, n2l) = match triple_res {
        Ok(v) => v,
        Err(e) => {
            return Ok(write_chat_error(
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

    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        http::HeaderName::from_static("anthropic-version"),
        HeaderValue::from_static("2023-06-01"),
    );
    let auth = req.header("authorization").to_string();
    if !auth.is_empty() {
        if let Ok(v) = HeaderValue::from_str(&auth) {
            headers.insert(http::header::AUTHORIZATION, v);
        }
    }
    let xak = req.header("x-api-key").to_string();
    if !xak.is_empty() {
        if let Ok(v) = HeaderValue::from_str(&xak) {
            headers.insert(http::HeaderName::from_static("x-api-key"), v);
        }
    }

    let ctrl = Arc::new(ResponseControl::new(WriterKind::ChatTranslate));
    let mut meta = req.meta.clone();
    meta.translated = TranslatedKind::Chat;
    meta.conv_id = String::new();
    meta.think = String::new();
    meta.n2l = n2l;
    meta.req_down = Some(req.body.clone());
    meta.search_replay = None;
    meta.alpha_search = req.meta.alpha_search;
    meta.ctrl = Some(ctrl.clone());
    meta.cancel = req.meta.cancel.clone();

    let r2 = req.internal_child("/v1/messages", Bytes::from(new_body), headers, meta);
    let mut tw = ChatTranslatingWriter::new(client_stream, include_usage, &orig_model);
    tw.set_strip_thinking(n2l == N2LMode::Stealth);
    tw.set_conv_strip_thinking(n2l == N2LMode::Stealth);
    tw.set_ctrl(ctrl.clone());

    match next(r2).await {
        Ok(upstream) => bridge_next_response(tw, upstream).await,
        Err(e) => {
            log::warn!("[chat] inner pipeline error: {e}");
            Ok(write_chat_error(502, "api_error", "Internal server error"))
        }
    }
}

pub fn chat_to_responses(body: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    let m = obj_str(Some(body), "model");
    if !m.is_empty() {
        out.insert("model".to_string(), Value::String(m.to_string()));
    }

    let mut input: Vec<Value> = Vec::new();
    if let Some(msgs) = body.get("messages").and_then(|v| v.as_array()) {
        for it in msgs {
            let Some(m) = it.as_object() else { continue };
            match obj_str(Some(m), "role") {
                "system" | "developer" => {
                    let text = chat_text_content(m.get("content"));
                    if is_meaningful_text(&text) {
                        input.push(json!({"role": "system", "content": text}));
                    }
                }
                "user" | "assistant" => {
                    let role = obj_str(Some(m), "role");
                    let parts = chat_content_parts(m.get("content"));
                    if !parts.is_empty() {
                        input.push(json!({"role": role, "content": Value::Array(parts)}));
                    }
                    if role == "assistant" {
                        if let Some(tcs) = m.get("tool_calls").and_then(|v| v.as_array()) {
                            for tc in tcs {
                                let Some(tcm) = tc.as_object() else { continue };
                                let fn_m = tcm.get("function").and_then(|v| v.as_object());
                                input.push(json!({
                                    "type": "function_call",
                                    "call_id": obj_str(Some(tcm), "id"),
                                    "name": obj_str(fn_m, "name"),
                                    "arguments": obj_str(fn_m, "arguments"),
                                }));
                            }
                        }
                    }
                }
                "tool" => {
                    input.push(json!({
                        "type": "function_call_output",
                        "call_id": obj_str(Some(m), "tool_call_id"),
                        "output": chat_tool_output(m.get("content")),
                    }));
                }
                _ => {}
            }
        }
    }
    if !input.is_empty() {
        out.insert("input".to_string(), Value::Array(input));
    }

    if let Some(tools) = body.get("tools").and_then(|v| v.as_array()) {
        if !tools.is_empty() {
            let mut conv: Vec<Value> = Vec::new();
            for ti in tools {
                let Some(t) = ti.as_object() else { continue };
                if obj_str(Some(t), "type") != "function" {
                    continue;
                }
                let fn_m = t.get("function").and_then(|v| v.as_object());
                let name = obj_str(fn_m, "name");
                if name.is_empty() {
                    continue;
                }
                let mut ct = Map::new();
                ct.insert("type".to_string(), Value::String("function".to_string()));
                ct.insert("name".to_string(), Value::String(name.to_string()));
                ct.insert("parameters".to_string(), json!({"type": "object"}));
                let d = obj_str(fn_m, "description");
                if !d.is_empty() {
                    ct.insert("description".to_string(), Value::String(d.to_string()));
                }
                if let Some(p) = fn_m
                    .and_then(|f| f.get("parameters"))
                    .and_then(|v| v.as_object())
                {
                    ct.insert("parameters".to_string(), Value::Object(p.clone()));
                }
                if let Some(strict) = fn_m.and_then(|f| f.get("strict")) {
                    ct.insert("strict".to_string(), strict.clone());
                }
                conv.push(Value::Object(ct));
            }
            if !conv.is_empty() {
                out.insert("tools".to_string(), Value::Array(conv));
            }
        }
    }

    if let Some(tc) = body.get("tool_choice").filter(|v| !v.is_null()) {
        out.insert("tool_choice".to_string(), chat_tool_choice_to_responses(tc));
    }
    if let Some(v) = body.get("parallel_tool_calls") {
        out.insert("parallel_tool_calls".to_string(), v.clone());
    }

    let mut max_tokens = body.get("max_completion_tokens").map(to_int64).unwrap_or(0);
    if max_tokens <= 0 {
        max_tokens = body.get("max_tokens").map(to_int64).unwrap_or(0);
    }
    if max_tokens > 0 {
        out.insert("max_output_tokens".to_string(), Value::from(max_tokens));
    }
    if let Some(v) = body.get("temperature") {
        out.insert("temperature".to_string(), v.clone());
    }
    if let Some(v) = body.get("top_p") {
        out.insert("top_p".to_string(), v.clone());
    }
    if let Some(r) = body.get("reasoning").and_then(|v| v.as_object()) {
        out.insert("reasoning".to_string(), Value::Object(r.clone()));
    }
    let e = obj_str(Some(body), "reasoning_effort");
    if !e.is_empty() {
        out.insert("reasoning".to_string(), json!({"effort": e}));
    }
    out
}

pub fn chat_text_content(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(c)) => c.clone(),
        Some(Value::Array(arr)) => {
            let mut parts: Vec<String> = Vec::new();
            for p in arr {
                let pm = p.as_object();
                match obj_str(pm, "type") {
                    "text" | "input_text" => {
                        let t = obj_str(pm, "text");
                        if is_meaningful_text(t) {
                            parts.push(t.to_string());
                        }
                    }
                    _ => {}
                }
            }
            parts.join("\n")
        }
        _ => String::new(),
    }
}

pub fn chat_content_parts(content: Option<&Value>) -> Vec<Value> {
    match content {
        Some(Value::String(c)) => {
            if !is_meaningful_text(c) {
                return Vec::new();
            }
            vec![json!({"type": "input_text", "text": c})]
        }
        Some(Value::Array(arr)) => {
            let mut parts: Vec<Value> = Vec::new();
            for p in arr {
                let Some(pm) = p.as_object() else { continue };
                match obj_str(Some(pm), "type") {
                    "text" | "input_text" => {
                        let t = obj_str(Some(pm), "text");
                        if is_meaningful_text(t) {
                            parts.push(json!({"type": "input_text", "text": t}));
                        }
                    }
                    "image_url" => {
                        let mut url = obj_str(Some(pm), "image_url").to_string();
                        if url.is_empty() {
                            url = obj_str(pm.get("image_url").and_then(|v| v.as_object()), "url")
                                .to_string();
                        }
                        if !url.is_empty() {
                            parts.push(json!({"type": "input_image", "image_url": url}));
                        }
                    }
                    _ => {}
                }
            }
            parts
        }
        _ => Vec::new(),
    }
}

pub fn chat_tool_output(content: Option<&Value>) -> Value {
    match content {
        Some(Value::String(c)) => Value::String(c.clone()),
        Some(Value::Array(arr)) => {
            let mut parts: Vec<Value> = Vec::new();
            for p in arr {
                let pm = p.as_object();
                match obj_str(pm, "type") {
                    "text" | "input_text" => {
                        let t = obj_str(pm, "text");
                        if !t.is_empty() {
                            parts.push(json!({"type": "input_text", "text": t}));
                        }
                    }
                    _ => {}
                }
            }
            if parts.is_empty() {
                Value::String(String::new())
            } else {
                Value::Array(parts)
            }
        }
        _ => Value::String(String::new()),
    }
}

pub fn chat_tool_choice_to_responses(tc: &Value) -> Value {
    match tc {
        Value::String(v) => Value::String(v.clone()),
        Value::Object(v) => {
            if let Some(fn_m) = v.get("function").and_then(|x| x.as_object()) {
                let n = obj_str(Some(fn_m), "name");
                if !n.is_empty() {
                    return json!({"type": "function", "name": n});
                }
            }
            tc.clone()
        }
        _ => tc.clone(),
    }
}
