use std::collections::BTreeMap;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use p429_jsonutil::{obj_str, parse_go_value, to_go_vec, to_int64};

use crate::responses::image_block_from_input_image;

pub const TOOL_SEARCH_PROXY_NAME: &str = "tool_search";
pub const CUSTOM_TOOL_INPUT_FIELD: &str = "input";
pub const CUSTOM_TOOL_INPUT_DESC: &str = "Raw string input for the original custom tool. Preserve formatting exactly and follow the original tool definition embedded in the description.";
pub const CUSTOM_TOOL_METADATA_HEAD: &str = "Original tool definition:";
pub const CHAT_TOOL_NAME_MAX_LEN: usize = 64;
pub const TOOL_RESULT_ERROR_MARKER: &str = "[cc-switch:tool-result-error]";
pub const TOOL_RESULT_MEDIA_MARKER: &str =
    "[cc-switch: tool result media attached as native media]";
pub const WHOLE_DATA_URL_MIN_BYTES: usize = 8 * 1024;
pub const BASE64ISH_MIN_BYTES: usize = 16 * 1024;
pub const MAX_MEDIA_TRAVERSAL_DEPTH: i32 = 32;

// Go `toolKind` iota in responses_tools.go: tkFunction=0, tkNamespace=1, tkCustom=2, tkToolSearch=3.
// WebSearch is reserved for enum completeness only and is never stored in `specs` (Go has no tkWebSearch).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum ToolKind {
    Function = 0,
    Namespace = 1,
    Custom = 2,
    ToolSearch = 3,
    WebSearch = 4,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolSpec {
    pub kind: ToolKind,
    pub name: String,
    pub namespace: String,
    pub chat_name: String,
    pub anth_tool: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolRegistry {
    pub specs: BTreeMap<String, ToolSpec>,
    pub ns_index: BTreeMap<String, String>,
    pub tools: Vec<Value>,
}

impl ToolRegistry {
    pub fn lookup(&self, chat_name: &str) -> Option<&ToolSpec> {
        self.specs.get(chat_name)
    }

    pub fn is_custom_tool(&self, chat_name: &str) -> bool {
        self.lookup(chat_name)
            .is_some_and(|s| s.kind == ToolKind::Custom)
    }

    pub fn chat_name_for_function(&self, name: &str, namespace: &str) -> String {
        chat_name_for_function(Some(self), name, namespace)
    }

    pub fn add_tool(&mut self, chat_name: &str, spec: ToolSpec, anth_tool: Map<String, Value>) {
        if chat_name.trim().is_empty() || self.specs.contains_key(chat_name) {
            return;
        }
        if !spec.namespace.is_empty() {
            self.ns_index.insert(
                format!("{}\0{}", spec.namespace, spec.name),
                chat_name.to_string(),
            );
        }
        self.specs.insert(chat_name.to_string(), spec);
        self.tools.push(Value::Object(anth_tool));
    }

    pub fn add_function_tool(&mut self, tool: &Map<String, Value>, namespace: &str) {
        let name = responses_tool_name(tool);
        if name.is_empty() {
            return;
        }
        let (chat_name, kind) = if namespace.is_empty() {
            (name.clone(), ToolKind::Function)
        } else {
            (
                flatten_namespace_tool_name(namespace, &name),
                ToolKind::Namespace,
            )
        };
        let schema_in = tool.get("parameters").and_then(|v| v.as_object());
        let mut schema = match schema_in {
            Some(m) if !m.is_empty() => m.clone(),
            _ => json!({"type": "object", "properties": {}})
                .as_object()
                .cloned()
                .unwrap_or_default(),
        };
        if obj_str(Some(&schema), "type") != "object" {
            schema.insert("type".to_string(), Value::String("object".to_string()));
        }
        let mut anth_tool = Map::new();
        anth_tool.insert("name".to_string(), Value::String(chat_name.clone()));
        anth_tool.insert("input_schema".to_string(), Value::Object(schema));
        let desc = obj_str(Some(tool), "description");
        if !desc.is_empty() {
            anth_tool.insert("description".to_string(), Value::String(desc.to_string()));
        }
        if let Some(strict) = tool.get("strict") {
            anth_tool.insert("strict".to_string(), strict.clone());
        }
        self.add_tool(
            &chat_name,
            ToolSpec {
                kind,
                name,
                namespace: namespace.to_string(),
                chat_name: chat_name.clone(),
                anth_tool: anth_tool.clone(),
            },
            anth_tool,
        );
    }

    pub fn add_custom_tool(&mut self, tool: &Map<String, Value>) {
        self.add_custom_named_tool(tool, "");
    }

    pub fn add_namespace_custom_tool(&mut self, tool: &Map<String, Value>, namespace: &str) {
        self.add_custom_named_tool(tool, namespace);
    }

    pub fn add_custom_named_tool(&mut self, tool: &Map<String, Value>, namespace: &str) {
        let name = responses_tool_name(tool);
        if name.is_empty() {
            return;
        }
        let chat_name = if namespace.is_empty() {
            name.clone()
        } else {
            flatten_namespace_tool_name(namespace, &name)
        };
        let desc = format!(
            "{CUSTOM_TOOL_METADATA_HEAD}\n```json\n{}\n```",
            canonical_json_value(&Value::Object(tool.clone()))
        );
        let mut input_prop = Map::new();
        input_prop.insert("type".to_string(), Value::String("string".to_string()));
        input_prop.insert(
            "description".to_string(),
            Value::String(CUSTOM_TOOL_INPUT_DESC.to_string()),
        );
        let mut props = Map::new();
        props.insert(
            CUSTOM_TOOL_INPUT_FIELD.to_string(),
            Value::Object(input_prop),
        );
        let mut schema = Map::new();
        schema.insert("type".to_string(), Value::String("object".to_string()));
        schema.insert("properties".to_string(), Value::Object(props));
        schema.insert(
            "required".to_string(),
            Value::Array(vec![Value::String(CUSTOM_TOOL_INPUT_FIELD.to_string())]),
        );
        let mut anth_tool = Map::new();
        anth_tool.insert("name".to_string(), Value::String(chat_name.clone()));
        anth_tool.insert("description".to_string(), Value::String(desc));
        anth_tool.insert("input_schema".to_string(), Value::Object(schema));
        self.add_tool(
            &chat_name,
            ToolSpec {
                kind: ToolKind::Custom,
                name,
                namespace: namespace.to_string(),
                chat_name: chat_name.clone(),
                anth_tool: anth_tool.clone(),
            },
            anth_tool,
        );
    }

    pub fn add_tool_search_tool(&mut self) {
        let mut props = Map::new();
        props.insert(
            "query".to_string(),
            json!({"type": "string", "description": "Search query for tools or connectors to load."}),
        );
        props.insert(
            "limit".to_string(),
            json!({"type": "integer", "description": "Maximum number of tool groups to return."}),
        );
        let mut schema = Map::new();
        schema.insert("type".to_string(), Value::String("object".to_string()));
        schema.insert("properties".to_string(), Value::Object(props));
        schema.insert(
            "required".to_string(),
            Value::Array(vec![Value::String("query".to_string())]),
        );
        let mut anth_tool = Map::new();
        anth_tool.insert(
            "name".to_string(),
            Value::String(TOOL_SEARCH_PROXY_NAME.to_string()),
        );
        anth_tool.insert(
            "description".to_string(),
            Value::String(
                "Search and load Codex tools, plugins, connectors, and MCP namespaces for the current task."
                    .to_string(),
            ),
        );
        anth_tool.insert("input_schema".to_string(), Value::Object(schema));
        self.add_tool(
            TOOL_SEARCH_PROXY_NAME,
            ToolSpec {
                kind: ToolKind::ToolSearch,
                name: TOOL_SEARCH_PROXY_NAME.to_string(),
                namespace: String::new(),
                chat_name: TOOL_SEARCH_PROXY_NAME.to_string(),
                anth_tool: anth_tool.clone(),
            },
            anth_tool,
        );
    }

    pub fn add_namespace_tool(&mut self, tool: &Map<String, Value>) {
        let namespace = obj_str(Some(tool), "name").to_string();
        if namespace.is_empty() {
            return;
        }
        let children = tool
            .get("tools")
            .and_then(|v| v.as_array())
            .or_else(|| tool.get("children").and_then(|v| v.as_array()));
        let Some(children) = children else { return };
        for c in children {
            let cm = c.as_object();
            match obj_str(cm, "type") {
                "function" => {
                    if let Some(m) = cm {
                        self.add_function_tool(m, &namespace);
                    }
                }
                "custom" => {
                    if let Some(m) = cm {
                        self.add_namespace_custom_tool(m, &namespace);
                    }
                }
                _ => {}
            }
        }
    }
}

pub fn t_reg_json(reg: &ToolRegistry) -> Value {
    let mut specs = Map::new();
    for (k, v) in &reg.specs {
        specs.insert(
            k.clone(),
            json!({
                "kind": v.kind as i32,
                "name": v.name,
                "namespace": v.namespace,
            }),
        );
    }
    let mut ns_index = Map::new();
    for (k, v) in &reg.ns_index {
        ns_index.insert(k.clone(), Value::String(v.clone()));
    }
    json!({
        "specs": Value::Object(specs),
        "ns_index": Value::Object(ns_index),
        "tools": Value::Array(reg.tools.clone()),
    })
}

pub fn build_tool_registry(tools: &[Value]) -> ToolRegistry {
    let mut reg = ToolRegistry::default();
    for t in tools {
        if let Some(name) = t.as_str() {
            reg.add_custom_tool(
                &json!({"type": "custom", "name": name})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            );
            continue;
        }
        let Some(tm) = t.as_object() else { continue };
        match obj_str(Some(tm), "type") {
            "function" => reg.add_function_tool(tm, ""),
            "custom" => reg.add_custom_tool(tm),
            "tool_search" => reg.add_tool_search_tool(),
            "namespace" => reg.add_namespace_tool(tm),
            "web_search" | "web_search_preview" => {
                let mut tool = Map::new();
                tool.insert(
                    "type".to_string(),
                    Value::String("web_search_20250305".to_string()),
                );
                tool.insert("name".to_string(), Value::String("web_search".to_string()));
                let mu = tm.get("max_uses").map(to_int64).unwrap_or(0);
                if mu > 0 {
                    tool.insert("max_uses".to_string(), Value::from(mu));
                }
                if let Some(filters) = tm.get("filters").and_then(|v| v.as_object()) {
                    let raw_allowed = filters
                        .get("allowed_domains")
                        .and_then(|v| v.as_array())
                        .filter(|a| !a.is_empty());
                    if let Some(raw) = raw_allowed {
                        let allowed = sanitize_search_domains(&Value::Array(raw.clone()));
                        if !allowed.is_empty() {
                            tool.insert("allowed_domains".to_string(), Value::Array(allowed));
                        } else {
                            log::info!("[Responses] web_search filters.allowed_domains has no usable entry, filters omitted");
                        }
                    } else if let Some(raw) = filters
                        .get("excluded_domains")
                        .and_then(|v| v.as_array())
                        .filter(|a| !a.is_empty())
                    {
                        let blocked = sanitize_search_domains(&Value::Array(raw.clone()));
                        if !blocked.is_empty() {
                            tool.insert("blocked_domains".to_string(), Value::Array(blocked));
                        } else {
                            log::info!("[Responses] web_search filters.excluded_domains has no usable entry, filters omitted");
                        }
                    }
                }
                reg.tools.push(Value::Object(tool));
            }
            other => {
                if !other.is_empty() {
                    log::info!("[Responses] hosted tool type {other:?} has no Anthropic translation, dropped");
                }
            }
        }
    }
    reg
}

pub fn sanitize_search_domains(v: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let Some(arr) = v.as_array() else { return out };
    for e in arr {
        let Some(s) = e.as_str() else { continue };
        if let Some(d) = repair_search_domain(s) {
            if seen.insert(d.clone()) {
                out.push(Value::String(d));
            }
        }
    }
    out
}

pub fn repair_search_domain(s: &str) -> Option<String> {
    let mut s = s.trim().to_lowercase();
    if s.contains([' ', '\t', '\r', '\n']) {
        return None;
    }
    if let Some(i) = s.find("://") {
        if s.find('/') == Some(i + 1) {
            s = s[i + 3..].to_string();
        }
    }
    if let Some(i) = s.find(['?', '#']) {
        s.truncate(i);
    }
    let (host, path) = match s.find('/') {
        Some(i) => (s[..i].to_string(), s[i..].to_string()),
        None => (s.clone(), String::new()),
    };
    let mut host = match host.rfind('@') {
        Some(i) => host[i + 1..].to_string(),
        None => host,
    };
    if let Some(i) = host.find(':') {
        host.truncate(i);
    }
    let host = host
        .trim_start_matches(['*', '.'])
        .trim_end_matches('.')
        .to_string();
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 || host.len() > 253 {
        return None;
    }
    let mut numeric = true;
    for l in &labels {
        let lb = l.as_bytes();
        if lb.is_empty() || lb.len() > 63 || lb[0] == b'-' || lb[lb.len() - 1] == b'-' {
            return None;
        }
        for &c in lb {
            if c.is_ascii_digit() {
                continue;
            }
            if c.is_ascii_lowercase() || c == b'-' {
                numeric = false;
                continue;
            }
            return None;
        }
    }
    if numeric {
        return None;
    }
    let path_clean = path.replace('*', "");
    let path_clean = path_clean.trim_end_matches('/');
    for b in path_clean.as_bytes() {
        if *b < 0x21 || *b > 0x7e || *b == b'\\' {
            return None;
        }
    }
    Some(format!("{host}{path_clean}"))
}

pub fn responses_tool_name(tool: &Map<String, Value>) -> String {
    let n = obj_str(tool.get("function").and_then(|v| v.as_object()), "name");
    if !n.is_empty() {
        return n.trim().to_string();
    }
    obj_str(Some(tool), "name").trim().to_string()
}

pub fn flatten_namespace_tool_name(namespace: &str, name: &str) -> String {
    let full = format!("{namespace}__{name}");
    if full.len() <= CHAT_TOOL_NAME_MAX_LEN {
        return full;
    }
    let sum = Sha256::digest(full.as_bytes());
    let suffix = format!("__{}", hex::encode(&sum[..8]));
    let prefix_len = CHAT_TOOL_NAME_MAX_LEN - suffix.len();
    let mut out = String::new();
    let mut used = 0usize;
    for r in full.chars() {
        let w = r.len_utf8();
        if used + w > prefix_len {
            break;
        }
        out.push(r);
        used += w;
    }
    format!("{out}{suffix}")
}

pub fn chat_name_for_function(reg: Option<&ToolRegistry>, name: &str, namespace: &str) -> String {
    if namespace.is_empty() {
        return name.to_string();
    }
    if let Some(r) = reg {
        if let Some(chat_name) = r.ns_index.get(&format!("{namespace}\0{name}")) {
            return chat_name.clone();
        }
    }
    flatten_namespace_tool_name(namespace, name)
}

pub fn canonical_json_value(v: &Value) -> String {
    String::from_utf8(to_go_vec(v, false)).unwrap_or_default()
}

pub fn canonical_json(m: Option<&Map<String, Value>>) -> String {
    match m {
        Some(m) => canonical_json_value(&Value::Object(m.clone())),
        None => "null".to_string(),
    }
}

pub fn sanitize_tool_use_input(
    name: &str,
    input: Option<&Map<String, Value>>,
) -> Option<Map<String, Value>> {
    let input = input?;
    if name != "Read" {
        return Some(input.clone());
    }
    let mut out = input.clone();
    if out.get("pages").and_then(|v| v.as_str()) == Some("") {
        out.remove("pages");
    }
    Some(out)
}

pub fn sanitize_tool_use_input_json(name: &str, raw: &str) -> String {
    if name != "Read" || raw.is_empty() {
        return raw.to_string();
    }
    let parsed = match parse_go_value(raw.as_bytes()) {
        Some(Value::Object(m)) => m,
        _ => return raw.to_string(),
    };
    match sanitize_tool_use_input(name, Some(&parsed)) {
        Some(m) => canonical_json_value(&Value::Object(m)),
        None => "null".to_string(),
    }
}

pub fn canonicalize_tool_arguments(raw: &str) -> String {
    match parse_go_value(raw.as_bytes()) {
        Some(v) => canonical_json_value(&v),
        None => raw.to_string(),
    }
}

pub fn custom_tool_input_from_arguments(arguments: &str) -> String {
    if arguments.trim().is_empty() {
        return String::new();
    }
    match parse_go_value(arguments.as_bytes()) {
        None => return arguments.to_string(),
        Some(Value::Object(m)) => {
            if let Some(s) = m.get(CUSTOM_TOOL_INPUT_FIELD).and_then(|v| v.as_str()) {
                return s.to_string();
            }
        }
        _ => {}
    }
    arguments.to_string()
}

pub fn parse_tool_arguments_object(arguments: &str) -> Value {
    if arguments.trim().is_empty() {
        return Value::Object(Map::new());
    }
    if let Some(Value::Object(m)) = parse_go_value(arguments.as_bytes()) {
        return Value::Object(m);
    }
    json!({ "query": arguments })
}

pub fn tool_call_item_id(reg: Option<&ToolRegistry>, call_id: &str, chat_name: &str) -> String {
    let clean = crate::util::clean_call_id(call_id, chat_name);
    let suffix = clean.strip_prefix("call_").unwrap_or(&clean);
    if reg.is_some_and(|r| r.is_custom_tool(chat_name)) {
        format!("ctc_{suffix}")
    } else {
        format!("fc_{suffix}")
    }
}

pub fn function_call_item(
    item_id: &str,
    status: &str,
    call_id: &str,
    name: &str,
    arguments: &str,
) -> Map<String, Value> {
    json!({
        "id": item_id,
        "type": "function_call",
        "status": status,
        "call_id": call_id,
        "name": name,
        "arguments": arguments,
    })
    .as_object()
    .cloned()
    .unwrap_or_default()
}

pub fn tool_call_item_from_registry(
    reg: Option<&ToolRegistry>,
    item_id: &str,
    status: &str,
    call_id: &str,
    chat_name: &str,
    arguments: &str,
) -> Map<String, Value> {
    if let Some(spec) = reg.and_then(|r| r.lookup(chat_name)) {
        match spec.kind {
            ToolKind::ToolSearch => {
                return json!({
                    "type": "tool_search_call",
                    "call_id": call_id,
                    "status": status,
                    "execution": "client",
                    "arguments": parse_tool_arguments_object(arguments),
                })
                .as_object()
                .cloned()
                .unwrap_or_default();
            }
            ToolKind::Custom => {
                let mut item = json!({
                    "id": item_id,
                    "type": "custom_tool_call",
                    "status": status,
                    "call_id": call_id,
                    "name": spec.name,
                    "input": custom_tool_input_from_arguments(arguments),
                })
                .as_object()
                .cloned()
                .unwrap_or_default();
                if !spec.namespace.is_empty() {
                    item.insert(
                        "namespace".to_string(),
                        Value::String(spec.namespace.clone()),
                    );
                }
                return item;
            }
            _ if !spec.namespace.is_empty() => {
                let mut item = function_call_item(item_id, status, call_id, &spec.name, arguments);
                item.insert(
                    "namespace".to_string(),
                    Value::String(spec.namespace.clone()),
                );
                return item;
            }
            _ => {}
        }
    }
    function_call_item(item_id, status, call_id, chat_name, arguments)
}

pub fn document_block_from_input_file(
    part: Option<&Map<String, Value>>,
) -> Option<Map<String, Value>> {
    let part = part?;
    let filename = obj_str(Some(part), "filename");
    let mut block = Map::new();
    let url = obj_str(Some(part), "file_url");
    if url.starts_with("http://") || url.starts_with("https://") {
        block.insert("type".to_string(), Value::String("document".to_string()));
        block.insert("source".to_string(), json!({"type": "url", "url": url}));
    } else {
        let file_data = obj_str(Some(part), "file_data");
        if !file_data.starts_with("data:") {
            return None;
        }
        let rest = &file_data["data:".len()..];
        let comma = rest.find(',')?;
        let meta = &rest[..comma];
        let data = &rest[comma + 1..];
        if data.is_empty() {
            return None;
        }
        let mut media_type = meta.split(';').next().unwrap_or("");
        if media_type.is_empty() {
            media_type = "application/pdf";
        }
        block.insert("type".to_string(), Value::String("document".to_string()));
        block.insert(
            "source".to_string(),
            json!({"type": "base64", "media_type": media_type, "data": data}),
        );
    }
    if !filename.is_empty() {
        block.insert("title".to_string(), Value::String(filename.to_string()));
    }
    Some(block)
}

pub fn normalized_image_url(part: &Map<String, Value>) -> Option<Map<String, Value>> {
    match part.get("image_url") {
        Some(Value::String(u)) => {
            if u.trim().is_empty() {
                None
            } else {
                Some(json!({"url": u}).as_object().cloned().unwrap_or_default())
            }
        }
        Some(Value::Object(u)) => {
            if obj_str(Some(u), "url").trim().is_empty() {
                None
            } else {
                Some(u.clone())
            }
        }
        _ => None,
    }
}

pub fn is_image_mime_type(v: &str) -> bool {
    v.len() >= 6 && v.as_bytes()[..6].eq_ignore_ascii_case(b"image/")
}

pub fn image_media_part_from_tool_part(part: &Map<String, Value>) -> Option<Map<String, Value>> {
    let wrap = |url: &str| -> Map<String, Value> {
        json!({"type": "image_url", "image_url": {"url": url}})
            .as_object()
            .cloned()
            .unwrap_or_default()
    };
    let data_url = |media_type: &str, data: &str| -> String {
        if data.len() >= 11 && data.as_bytes()[..11].eq_ignore_ascii_case(b"data:image/") {
            data.to_string()
        } else {
            format!("data:{media_type};base64,{data}")
        }
    };
    match obj_str(Some(part), "type") {
        "input_image" | "image_url" => {
            if let Some(u) = normalized_image_url(part) {
                return Some(
                    json!({"type": "image_url", "image_url": Value::Object(u)})
                        .as_object()
                        .cloned()
                        .unwrap_or_default(),
                );
            }
        }
        "image" => {
            if let Some(src) = part.get("source").and_then(|v| v.as_object()) {
                let mut mt = obj_str(Some(src), "media_type").to_string();
                if mt.is_empty() {
                    mt = obj_str(Some(src), "mime_type").to_string();
                }
                if mt.is_empty() {
                    mt = obj_str(Some(src), "mimeType").to_string();
                }
                if mt.is_empty() || is_image_mime_type(&mt) {
                    let url = obj_str(Some(src), "url");
                    if !url.trim().is_empty() {
                        return Some(wrap(url));
                    }
                    let data = obj_str(Some(src), "data");
                    if !data.is_empty() {
                        if mt.is_empty() {
                            mt = "image/png".to_string();
                        }
                        return Some(wrap(&data_url(&mt, data)));
                    }
                }
                return None;
            }
            let data = obj_str(Some(part), "data");
            if !data.is_empty() {
                let mut mt = obj_str(Some(part), "mimeType").to_string();
                if mt.is_empty() {
                    mt = obj_str(Some(part), "mime_type").to_string();
                }
                if !mt.is_empty() && is_image_mime_type(&mt) {
                    return Some(wrap(&data_url(&mt, data)));
                }
            }
        }
        "" => {
            if let Some(u) = normalized_image_url(part) {
                let url = obj_str(Some(&u), "url");
                if url.len() >= 5 && url.as_bytes()[..5].eq_ignore_ascii_case(b"data:") {
                    return Some(
                        json!({"type": "image_url", "image_url": Value::Object(u)})
                            .as_object()
                            .cloned()
                            .unwrap_or_default(),
                    );
                }
            }
        }
        _ => {}
    }
    None
}

pub fn whole_string_image_data_url(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.len() < WHOLE_DATA_URL_MIN_BYTES {
        return String::new();
    }
    let Some(comma) = trimmed.find(',') else {
        return String::new();
    };
    let header = trimmed[..comma].to_lowercase();
    if header.starts_with("data:image/") && header.ends_with(";base64") {
        return trimmed.to_string();
    }
    String::new()
}

pub fn looks_like_base64_payload(s: &str) -> bool {
    if s.len() < BASE64ISH_MIN_BYTES {
        return false;
    }
    s.bytes().all(|c| {
        c.is_ascii_lowercase()
            || c.is_ascii_uppercase()
            || c.is_ascii_digit()
            || c == b'+'
            || c == b'/'
            || c == b'='
    })
}

pub fn clamped_string(s: &str) -> String {
    let trimmed = s.trim();
    let is_data_url = trimmed.len() >= WHOLE_DATA_URL_MIN_BYTES
        && trimmed.len() >= 5
        && trimmed.as_bytes()[..5].eq_ignore_ascii_case(b"data:");
    if is_data_url || looks_like_base64_payload(trimmed) {
        format!("[cc-switch: omitted {} bytes]", s.len())
    } else {
        s.to_string()
    }
}

pub fn clamp_base64ish_strings(v: &mut Value) {
    match v {
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                if let Value::String(s) = item {
                    *s = clamped_string(s);
                } else {
                    clamp_base64ish_strings(item);
                }
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                if let Value::String(s) = item {
                    *s = clamped_string(s);
                } else {
                    clamp_base64ish_strings(item);
                }
            }
        }
        _ => {}
    }
}

pub fn strip_media_from_tool_value(
    v: &Value,
    media_parts: &mut Vec<Value>,
    depth: i32,
) -> (Value, usize) {
    if depth > MAX_MEDIA_TRAVERSAL_DEPTH {
        return (v.clone(), 0);
    }
    match v {
        Value::String(s) => {
            let url = whole_string_image_data_url(s);
            if !url.is_empty() {
                media_parts.push(json!({"type": "image_url", "image_url": {"url": url}}));
                return (Value::String(TOOL_RESULT_MEDIA_MARKER.to_string()), 1);
            }
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return (v.clone(), 0);
            }
            let Some(parsed) = parse_go_value(trimmed.as_bytes()) else {
                return (v.clone(), 0);
            };
            let (mut cleaned, n) = strip_media_from_tool_value(&parsed, media_parts, depth + 1);
            if n == 0 {
                return (v.clone(), 0);
            }
            clamp_base64ish_strings(&mut cleaned);
            (Value::String(canonical_json_value(&cleaned)), n)
        }
        Value::Array(arr) => {
            let mut out = arr.clone();
            let mut total = 0usize;
            for item in out.iter_mut() {
                let (cleaned, n) = strip_media_from_tool_value(item, media_parts, depth + 1);
                if n > 0 {
                    *item = cleaned;
                    total += n;
                }
            }
            (Value::Array(out), total)
        }
        Value::Object(map) => {
            if let Some(part) = image_media_part_from_tool_part(map) {
                media_parts.push(Value::Object(part));
                return (
                    json!({"type": "input_text", "text": TOOL_RESULT_MEDIA_MARKER}),
                    1,
                );
            }
            if let Some(content) = map.get("content") {
                let (cleaned, n) = strip_media_from_tool_value(content, media_parts, depth + 1);
                if n > 0 {
                    let mut m2 = map.clone();
                    m2.insert("content".to_string(), cleaned);
                    return (Value::Object(m2), n);
                }
            }
            (v.clone(), 0)
        }
        _ => (v.clone(), 0),
    }
}

pub fn append_sanitized_tool_result_value(
    v: &Value,
    content: &mut Vec<Value>,
    is_error: &mut bool,
) {
    match v {
        Value::String(t) => {
            if t == TOOL_RESULT_ERROR_MARKER {
                *is_error = true;
            } else if !t.is_empty() {
                content.push(json!({"type": "text", "text": t}));
            }
        }
        Value::Array(arr) => {
            for p in arr {
                let pm = p.as_object();
                match obj_str(pm, "type") {
                    "input_text" | "output_text" | "text" => {
                        let txt = obj_str(pm, "text");
                        if txt == TOOL_RESULT_ERROR_MARKER {
                            *is_error = true;
                        } else if !txt.is_empty() {
                            content.push(json!({"type": "text", "text": txt}));
                        }
                    }
                    _ => {
                        content.push(json!({"type": "text", "text": canonical_json_value(p)}));
                    }
                }
            }
        }
        Value::Object(t) => match obj_str(Some(t), "type") {
            "input_text" | "output_text" | "text" => {
                let txt = obj_str(Some(t), "text");
                if txt == TOOL_RESULT_ERROR_MARKER {
                    *is_error = true;
                } else if !txt.is_empty() {
                    content.push(json!({"type": "text", "text": txt}));
                }
            }
            _ => {
                content.push(json!({
                    "type": "text",
                    "text": canonical_json_value(&Value::Object(t.clone())),
                }));
            }
        },
        other => {
            content.push(json!({
                "type": "text",
                "text": canonical_json_value(other),
            }));
        }
    }
}

pub fn alternate_image_tool_result_content(v: &Value) -> (Vec<Value>, bool, bool) {
    let mut media_parts: Vec<Value> = Vec::new();
    let (mut cleaned, n) = strip_media_from_tool_value(v, &mut media_parts, 0);
    if n == 0 {
        return (Vec::new(), false, false);
    }
    if let Value::String(s) = &cleaned {
        cleaned = Value::String(clamped_string(s));
    } else {
        clamp_base64ish_strings(&mut cleaned);
    }
    let mut content: Vec<Value> = Vec::new();
    let mut is_error = false;
    append_sanitized_tool_result_value(&cleaned, &mut content, &mut is_error);
    for p in &media_parts {
        if let Some(b) = image_block_from_input_image(p.as_object()) {
            content.push(Value::Object(b));
        }
    }
    (content, is_error, true)
}
