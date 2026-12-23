//! Config-file management handlers (`internal/logview/config.go`).

use std::path::{Path, PathBuf};

use p429_config::{config_key_notice_en, parse_config};
use p429_pipeline::{http_plain_error, ProxyRequest, ProxyResponse};
use p429_platform::is_local_remote;

use crate::gojson::{decode_name_body, decode_old_new_body, go_json_encode};
use crate::logview::{go_filepath_base, go_filepath_dir, json_response, LogviewState};

/// Go `validConfigName` (`config.go:147`): trimmed bare file name, no `/`, `\`, `..`, `.json` suffix appended.
pub fn valid_config_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.contains(['/', '\\']) || trimmed.contains("..") {
        return None;
    }
    if trimmed.ends_with(".json") {
        Some(trimmed.to_string())
    } else {
        Some(format!("{trimmed}.json"))
    }
}

pub fn valid_config_name_bool(name: &str) -> (String, bool) {
    match valid_config_name(name) {
        Some(n) => (n, true),
        None => (String::new(), false),
    }
}

pub fn read_config_template() -> &'static [u8] {
    p429_config::config_example_bytes()
}

fn join_dir_name(dir: &Path, name: &str) -> PathBuf {
    if dir.as_os_str().is_empty() || dir == Path::new(".") {
        PathBuf::from(name)
    } else {
        dir.join(name)
    }
}

fn config_dir_path(cur: &Path) -> PathBuf {
    match cur.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

pub async fn handle_config_get(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let cur = state.config.current_config_path();
    let read = std::fs::read(&cur);
    let exists = read.is_ok();
    let content = match read {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(_) => String::new(),
    };
    json_response(
        go_json_encode(&serde_json::json!({
            "path": cur.to_string_lossy(),
            "content": content,
            "exists": exists,
        })),
        true,
    )
}

pub async fn handle_config_post(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let cur = state.config.current_config_path();
    let body = &req.body;
    match parse_config(body) {
        Err(e) => return http_plain_error(400, &format!("invalid config; not saved: {e}")),
        Ok((_, warns)) if !warns.is_empty() => {
            let msgs: Vec<String> = warns.iter().map(|k| config_key_notice_en(k)).collect();
            return http_plain_error(
                400,
                &format!("invalid config; not saved: {}", msgs.join("; ")),
            );
        }
        Ok(_) => {}
    }
    let not_existed_before = match std::fs::metadata(&cur) {
        Ok(_) => false,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    };
    if let Err(e) = std::fs::write(&cur, body) {
        return http_plain_error(500, &format!("failed to write file: {e}"));
    }
    if let Err(e) = (state.deps().reload_config)() {
        return http_plain_error(500, &format!("saved but reload failed: {e}"));
    }
    if not_existed_before {
        (state.deps().tray_cfg_changed)();
    }
    json_response(go_json_encode(&serde_json::json!({"ok": true})), false)
}

/// `/__config` route (`logview.go:96-101`): POST -> config post, any other method -> config get.
pub async fn handle_config(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if req.method == http::Method::POST {
        handle_config_post(state, req).await
    } else {
        handle_config_get(state, req).await
    }
}

/// `reloadHandler` (`config.go:83`): no method check in Go.
pub async fn handle_reload(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if let Err(e) = (state.deps().reload_config)() {
        return http_plain_error(500, &format!("reload failed: {e}"));
    }
    json_response(go_json_encode(&serde_json::json!({"ok": true})), false)
}

pub async fn handle_configs(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    let cur = state.config.current_config_path();
    let files = state.config.list_config_files();
    // Go `ListConfigFilesIn` returns nil slice (`null` in JSON) when no .json files match.
    let files_val = if files.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::to_value(&files).unwrap_or(serde_json::Value::Null)
    };
    json_response(
        go_json_encode(&serde_json::json!({
            "current": go_filepath_base(&cur),
            "dir": go_filepath_dir(&cur),
            "files": files_val,
        })),
        true,
    )
}

fn invalid_name_post(name: &str) -> bool {
    name.is_empty() || name.contains(['/', '\\']) || name.contains("..")
}

pub async fn handle_switch(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    let name = match decode_name_body(&req.body) {
        Ok(n) => n,
        Err(e) => return http_plain_error(400, &format!("parse failed: {e}")),
    };
    if invalid_name_post(&name) {
        return http_plain_error(400, "invalid config file name");
    }
    let cur = state.config.current_config_path();
    let dir = config_dir_path(&cur);
    let full = join_dir_name(&dir, &name);
    if let Err(e) = (state.deps().switch_config)(&full.to_string_lossy()) {
        return http_plain_error(500, &format!("switch failed: {e}"));
    }
    json_response(
        go_json_encode(&serde_json::json!({"ok": true, "current": name})),
        false,
    )
}

pub async fn handle_new_config(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    let raw_name = match decode_name_body(&req.body) {
        Ok(n) => n,
        Err(e) => return http_plain_error(400, &format!("parse failed: {e}")),
    };
    let Some(name) = valid_config_name(&raw_name) else {
        return http_plain_error(
            400,
            "invalid config file name (plain file name only, no path)",
        );
    };
    let cur = state.config.current_config_path();
    let dir = config_dir_path(&cur);
    let full = join_dir_name(&dir, &name);
    if std::fs::metadata(&full).is_ok() {
        return http_plain_error(409, &format!("file already exists: {name}"));
    }
    if let Err(e) = std::fs::write(&full, read_config_template()) {
        return http_plain_error(500, &format!("write failed: {e}"));
    }
    if let Err(e) = (state.deps().switch_config)(&full.to_string_lossy()) {
        return http_plain_error(500, &format!("created but switch failed: {e}"));
    }
    state
        .recorder
        .log_line(&format!("[config] created {}", full.display()));
    json_response(
        go_json_encode(&serde_json::json!({"ok": true, "current": name})),
        false,
    )
}

pub async fn handle_rename_config(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    let (old_raw, new_raw) = match decode_old_new_body(&req.body) {
        Ok(v) => v,
        Err(e) => return http_plain_error(400, &format!("parse failed: {e}")),
    };
    let Some(old_name) = valid_config_name(&old_raw) else {
        return http_plain_error(400, "invalid source file name");
    };
    let Some(new_name) = valid_config_name(&new_raw) else {
        return http_plain_error(400, "invalid target file name");
    };
    let cur = state.config.current_config_path();
    let dir = config_dir_path(&cur);
    let old_full = join_dir_name(&dir, &old_name);
    let new_full = join_dir_name(&dir, &new_name);
    if std::fs::metadata(&old_full).is_err() {
        return http_plain_error(400, &format!("source file does not exist: {old_name}"));
    }
    if std::fs::metadata(&new_full).is_ok() {
        return http_plain_error(409, &format!("target already exists: {new_name}"));
    }
    if let Err(e) = std::fs::rename(&old_full, &new_full) {
        return http_plain_error(500, &format!("rename failed: {e}"));
    }
    if state.config.rename_current_path(&old_full, &new_full) {
        state.config.write_active_config_state(&new_full);
    }
    state
        .recorder
        .log_line(&format!("[config] renamed {old_name} -> {new_name}"));
    (state.deps().tray_cfg_changed)();
    let current_base = go_filepath_base(&state.config.current_config_path());
    json_response(
        go_json_encode(&serde_json::json!({"ok": true, "current": current_base})),
        false,
    )
}

pub async fn handle_del_config(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    if !is_local_remote(&req.remote_addr) {
        return http_plain_error(403, "forbidden (local only)");
    }
    if req.method != http::Method::POST {
        return http_plain_error(405, "method not allowed");
    }
    let raw_name = match decode_name_body(&req.body) {
        Ok(n) => n,
        Err(e) => return http_plain_error(400, &format!("parse failed: {e}")),
    };
    let Some(name) = valid_config_name(&raw_name) else {
        return http_plain_error(400, "invalid config file name");
    };
    let cur = state.config.current_config_path();
    let dir = config_dir_path(&cur);
    let full = join_dir_name(&dir, &name);
    if full == cur {
        return http_plain_error(
            400,
            "cannot delete the active config; switch to another config first",
        );
    }
    if std::fs::metadata(&full).is_err() {
        return http_plain_error(400, &format!("file does not exist: {name}"));
    }
    if let Err(e) = std::fs::remove_file(&full) {
        return http_plain_error(500, &format!("delete failed: {e}"));
    }
    state
        .recorder
        .log_line(&format!("[config] deleted {}", full.display()));
    (state.deps().tray_cfg_changed)();
    json_response(go_json_encode(&serde_json::json!({"ok": true})), false)
}

// Go-exported / contract handler names.
pub async fn config_post(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_config_post(state, req).await
}
pub async fn config_post_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_config_post(state, req).await
}
pub async fn config_get_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_config_get(state, req).await
}
pub async fn config_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_config(state, req).await
}
pub async fn reload_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_reload(state, req).await
}
pub async fn configs_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_configs(state, req).await
}
pub async fn switch_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_switch(state, req).await
}
pub async fn new_config_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_new_config(state, req).await
}
pub async fn rename_config_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_rename_config(state, req).await
}
pub async fn del_config_handler(state: &LogviewState, req: ProxyRequest) -> ProxyResponse {
    handle_del_config(state, req).await
}
