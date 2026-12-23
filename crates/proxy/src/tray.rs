//! System tray pure logic, status icon rasterization, kick/cfg channels, and optional GUI loop
//! (`internal/proxy/tray.go`).

use p429_platform::PlatformState;
use p429_recorder::LiveStats;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum TrayColor {
    Grey = 0,
    Yellow = 1,
    Green = 2,
    Red = 3,
}

/// `trayState` (`tray.go`): reads state/active/waiting under one stats lock.
pub fn tray_info(stats: &LiveStats) -> (i32, i64, i64) {
    stats.with_inner(|s| {
        let state = if s.active > 0 {
            2
        } else if s.waiting > 0 {
            1
        } else {
            0
        };
        (state, s.active, s.waiting)
    })
}

pub fn tray_state(stats: &LiveStats) -> i32 {
    tray_info(stats).0
}

pub fn tray_text(platform: &PlatformState, zh: &str, en: &str) -> String {
    if platform.current_ui_lang() == "en" {
        en.to_string()
    } else {
        zh.to_string()
    }
}

pub fn tray_tip(platform: &PlatformState, active: i64, waiting: i64, cfg_state: &str) -> String {
    let mut lines: Vec<String> = vec!["Proxy429".to_string()];
    match cfg_state {
        "error" => lines.push(tray_text(
            platform,
            "⚠ 配置加载失败，未转发任何请求；打开控制台修复",
            "⚠ Config failed to load; nothing is forwarded. Open the console to fix it",
        )),
        "warn" => lines.push(tray_text(
            platform,
            "⚠ 配置含已删除的键，详见控制台文档",
            "⚠ Removed config keys - see console docs",
        )),
        _ => {}
    }
    if active == 0 && waiting == 0 {
        lines.push("idle".to_string());
    } else {
        if active > 0 {
            lines.push(format!("active {active}"));
        }
        if waiting > 0 {
            lines.push(format!("waiting {waiting}"));
        }
    }
    lines.join("\n")
}

pub fn status_circle_pixels(s: i32, r: u8, g: u8, b: u8) -> Vec<u8> {
    if s <= 0 {
        return Vec::new();
    }
    let cx = (s - 1) as f64 / 2.0;
    let cy = (s - 1) as f64 / 2.0;
    let rad = (s - 1) as f64 / 2.0 - 1.0;
    let mut pix = vec![0u8; (s * s * 4) as usize];
    for y in 0..s {
        for x in 0..s {
            let dx = x as f64 - cx;
            let dy = y as f64 - cy;
            let d = (dx * dx + dy * dy).sqrt();
            let a = if d <= rad - 1.0 {
                1.0
            } else if d >= rad + 1.0 {
                0.0
            } else {
                (rad + 1.0 - d) / 2.0
            };
            let i = ((y * s + x) * 4) as usize;
            pix[i] = r;
            pix[i + 1] = g;
            pix[i + 2] = b;
            pix[i + 3] = (a * 255.0) as u8;
        }
    }
    pix
}

pub fn rgba_to_png(w: i32, h: i32, pix: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if w <= 0 || h <= 0 {
        return out;
    }
    {
        let mut enc = png::Encoder::new(&mut out, w as u32, h as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        if let Ok(mut writer) = enc.write_header() {
            let _ = writer.write_image_data(pix);
        }
    }
    out
}

pub fn rgba_to_ico(w: i32, h: i32, pix: &[u8]) -> Vec<u8> {
    if w <= 0 || h <= 0 {
        return Vec::new();
    }
    let xor_size = (w * h * 4) as usize;
    let and_row_size = (((w + 7) / 8 + 3) & !3) as usize;
    let and_size = and_row_size * h as usize;
    let bih_size = 40usize;
    let img_size = bih_size + xor_size + and_size;
    let mut ico = vec![0u8; 22 + img_size];
    ico[0..2].copy_from_slice(&0u16.to_le_bytes());
    ico[2..4].copy_from_slice(&1u16.to_le_bytes());
    ico[4..6].copy_from_slice(&1u16.to_le_bytes());
    ico[6] = w as u8;
    ico[7] = h as u8;
    ico[10..12].copy_from_slice(&1u16.to_le_bytes());
    ico[12..14].copy_from_slice(&32u16.to_le_bytes());
    ico[14..18].copy_from_slice(&(img_size as u32).to_le_bytes());
    ico[18..22].copy_from_slice(&22u32.to_le_bytes());

    let off = 22usize;
    ico[off..off + 4].copy_from_slice(&40u32.to_le_bytes());
    ico[off + 4..off + 8].copy_from_slice(&(w as u32).to_le_bytes());
    ico[off + 8..off + 12].copy_from_slice(&((2 * h) as u32).to_le_bytes());
    ico[off + 12..off + 14].copy_from_slice(&1u16.to_le_bytes());
    ico[off + 14..off + 16].copy_from_slice(&32u16.to_le_bytes());
    ico[off + 16..off + 20].copy_from_slice(&0u32.to_le_bytes());
    ico[off + 20..off + 24].copy_from_slice(&((xor_size + and_size) as u32).to_le_bytes());

    let mut pos = off + 40;
    for y in (0..h).rev() {
        for x in 0..w {
            let src = ((y * w + x) * 4) as usize;
            if src + 4 <= pix.len() && pos + 4 <= ico.len() {
                ico[pos] = pix[src + 2];
                ico[pos + 1] = pix[src + 1];
                ico[pos + 2] = pix[src];
                ico[pos + 3] = pix[src + 3];
            }
            pos += 4;
        }
    }
    ico
}

pub fn status_rgb_for_state(state: i32) -> (u8, u8, u8) {
    match state {
        3 => (220, 30, 20),
        2 => (10, 200, 30),
        1 => (230, 180, 30),
        _ => (150, 150, 150),
    }
}

pub fn make_status_icon_format(state: i32, ico: bool) -> Vec<u8> {
    let (r, g, b) = status_rgb_for_state(state);
    let pix = status_circle_pixels(32, r, g, b);
    if ico {
        rgba_to_ico(32, 32, &pix)
    } else {
        rgba_to_png(32, 32, &pix)
    }
}

pub fn make_status_icon(state: i32) -> Vec<u8> {
    make_status_icon_format(state, cfg!(windows))
}

pub fn open_url(target: &str) {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(target);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut c = std::process::Command::new("cmd");
        c.args(["/c", "start", "", target]);
        c.creation_flags(0x0800_0000);
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(target);
        c
    };
    let _ = cmd.spawn();
}

pub fn open_log_viewer(app: &crate::main_state::AppState) {
    let addr = crate::main_state::console_addr(app);
    if !addr.is_empty() {
        open_url(&format!("http://{addr}{}", p429_logview::VIEWER_PATH));
    }
}

pub const MENU_ID_LOGS: &str = "logs";
pub const MENU_ID_SWITCH_CFG: &str = "switch_cfg";
pub const MENU_ID_REFRESH: &str = "refresh_list";
pub const MENU_ID_QUIT: &str = "quit";
pub const MENU_ID_CONFIG_PREFIX: &str = "cfg:";

pub fn config_menu_item_id(name: &str) -> String {
    format!("{MENU_ID_CONFIG_PREFIX}{name}")
}

pub fn parse_config_menu_item_id(id: &str) -> Option<String> {
    id.strip_prefix(MENU_ID_CONFIG_PREFIX)
        .map(|s| s.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayMenuItemSpec {
    pub id: String,
    pub label: String,
    pub enabled: bool,
    pub checked: bool,
    pub is_separator: bool,
    pub children: Vec<TrayMenuItemSpec>,
}

impl TrayMenuItemSpec {
    pub fn leaf(id: &str, label: &str, enabled: bool, checked: bool) -> Self {
        Self {
            id: id.to_string(),
            label: label.to_string(),
            enabled,
            checked,
            is_separator: false,
            children: Vec::new(),
        }
    }

    pub fn separator() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            enabled: false,
            checked: false,
            is_separator: true,
            children: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayMenuSpec {
    pub items: Vec<TrayMenuItemSpec>,
}

pub fn logs_label(platform: &PlatformState) -> String {
    tray_text(platform, "查看日志", "Open console")
}

pub fn switch_cfg_label(platform: &PlatformState) -> String {
    tray_text(platform, "切换配置", "Switch config")
}

pub fn refresh_list_label(platform: &PlatformState) -> String {
    tray_text(platform, "刷新列表", "Refresh list")
}

pub fn quit_label(platform: &PlatformState) -> String {
    tray_text(platform, "退出代理", "Quit proxy")
}

pub fn current_config_file_name(app: &crate::main_state::AppState) -> String {
    app.config
        .current_config_path()
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn config_dir_of_current(app: &crate::main_state::AppState) -> std::path::PathBuf {
    app.config
        .current_config_path()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default()
}

pub fn build_tray_menu_spec(
    platform: &PlatformState,
    config_files: &[String],
    current_file_name: &str,
) -> TrayMenuSpec {
    let mut children = Vec::with_capacity(config_files.len() + 1);
    for name in config_files {
        children.push(TrayMenuItemSpec::leaf(
            &config_menu_item_id(name),
            name,
            true,
            name == current_file_name,
        ));
    }
    children.push(TrayMenuItemSpec::leaf(
        MENU_ID_REFRESH,
        &refresh_list_label(platform),
        true,
        false,
    ));
    TrayMenuSpec {
        items: vec![
            TrayMenuItemSpec::leaf(MENU_ID_LOGS, &logs_label(platform), true, false),
            TrayMenuItemSpec {
                id: MENU_ID_SWITCH_CFG.to_string(),
                label: switch_cfg_label(platform),
                enabled: true,
                checked: false,
                is_separator: false,
                children,
            },
            TrayMenuItemSpec::separator(),
            TrayMenuItemSpec::leaf(MENU_ID_QUIT, &quit_label(platform), true, false),
        ],
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayPollSnapshot {
    pub state: i32,
    pub active: i64,
    pub waiting: i64,
    pub cfg_key: String,
}

pub fn cfg_state_key(cfg_warn: bool, cfg_err: bool) -> &'static str {
    if cfg_err {
        "error"
    } else if cfg_warn {
        "warn"
    } else {
        ""
    }
}

pub fn compute_tray_poll_snapshot(
    stats: &LiveStats,
    cfg_warn: bool,
    cfg_err: bool,
) -> TrayPollSnapshot {
    let (mut state, active, waiting) = tray_info(stats);
    if cfg_warn || cfg_err {
        state = 3;
    }
    TrayPollSnapshot {
        state,
        active,
        waiting,
        cfg_key: cfg_state_key(cfg_warn, cfg_err).to_string(),
    }
}

pub fn poll_tray_decision(
    prev: Option<&TrayPollSnapshot>,
    next: &TrayPollSnapshot,
) -> Option<(i32, String)> {
    if prev.map_or(true, |p| {
        p.state != next.state
            || p.active != next.active
            || p.waiting != next.waiting
            || p.cfg_key != next.cfg_key
    }) {
        Some((next.state, next.cfg_key.clone()))
    } else {
        None
    }
}

pub fn should_update_tray(prev: &TrayPollSnapshot, next: &TrayPollSnapshot) -> bool {
    poll_tray_decision(Some(prev), next).is_some()
}

pub struct TrayState {
    pub kick_tx: tokio::sync::mpsc::Sender<()>,
    pub kick_rx: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<()>>,
    pub cfg_tx: tokio::sync::mpsc::Sender<()>,
    pub cfg_rx: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<()>>,
    pub disabled: bool,
}

impl std::fmt::Debug for TrayState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrayState")
            .field("disabled", &self.disabled)
            .finish()
    }
}

impl TrayState {
    pub fn new(disabled: bool) -> Self {
        let (kick_tx, kick_rx) = tokio::sync::mpsc::channel(1);
        let (cfg_tx, cfg_rx) = tokio::sync::mpsc::channel(1);
        Self {
            kick_tx,
            kick_rx: tokio::sync::Mutex::new(kick_rx),
            cfg_tx,
            cfg_rx: tokio::sync::Mutex::new(cfg_rx),
            disabled,
        }
    }

    pub fn kick(&self) {
        let _ = self.kick_tx.try_send(());
    }

    pub fn notify_cfg_changed(&self) {
        let _ = self.cfg_tx.try_send(());
    }

    pub fn stats_observer(&self) -> Arc<dyn Fn() + Send + Sync> {
        let tx = self.kick_tx.clone();
        Arc::new(move || {
            let _ = tx.try_send(());
        })
    }

    pub async fn try_recv_kick(&self) -> Option<()> {
        self.kick_rx.lock().await.try_recv().ok()
    }

    pub async fn recv_kick(&self) -> Option<()> {
        self.kick_rx.lock().await.recv().await
    }

    pub async fn try_recv_cfg(&self) -> Option<()> {
        self.cfg_rx.lock().await.try_recv().ok()
    }

    pub async fn recv_cfg(&self) -> Option<()> {
        self.cfg_rx.lock().await.recv().await
    }
}

pub fn kick_tray(tray: &TrayState) {
    tray.kick();
}

pub fn tray_stats_observer_for(tray: &TrayState) -> Arc<dyn Fn() + Send + Sync> {
    tray.stats_observer()
}

#[cfg(feature = "tray")]
pub mod gui {
    use super::*;
    use crate::main_state::{switch_config, AppState};
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

    fn icon_from_state(state: i32) -> Option<Icon> {
        let (r, g, b) = status_rgb_for_state(state);
        Icon::from_rgba(status_circle_pixels(32, r, g, b), 32, 32).ok()
    }

    fn append_leaf_to_sub(sub: &Submenu, s: &TrayMenuItemSpec) {
        if s.is_separator {
            let _ = sub.append(&PredefinedMenuItem::separator());
        } else if s.id == MENU_ID_LOGS || s.id == MENU_ID_QUIT || s.id == MENU_ID_REFRESH {
            // The menu event carries this id; without an explicit id muda assigns a numeric one and
            // `run_tray_loop` never recognizes the click.
            let item = MenuItem::with_id(s.id.as_str(), &s.label, s.enabled, None);
            let _ = sub.append(&item);
        } else {
            let item = CheckMenuItem::with_id(s.id.as_str(), &s.label, s.enabled, s.checked, None);
            let _ = sub.append(&item);
        }
    }

    fn build_native_menu(spec: &TrayMenuSpec) -> Menu {
        let menu = Menu::new();
        for s in &spec.items {
            if s.is_separator {
                let _ = menu.append(&PredefinedMenuItem::separator());
            } else if !s.children.is_empty() {
                let sub = Submenu::new(&s.label, s.enabled);
                for child in &s.children {
                    append_leaf_to_sub(&sub, child);
                }
                let _ = menu.append(&sub);
            } else if s.id != MENU_ID_LOGS && s.id != MENU_ID_QUIT && s.id != MENU_ID_REFRESH {
                let item =
                    CheckMenuItem::with_id(s.id.as_str(), &s.label, s.enabled, s.checked, None);
                let _ = menu.append(&item);
            } else {
                let item = MenuItem::with_id(s.id.as_str(), &s.label, s.enabled, None);
                let _ = menu.append(&item);
            }
        }
        menu
    }

    #[cfg(windows)]
    fn pump_win32_messages() {
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
            };
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn init_mac_app() -> Option<objc2::rc::Retained<objc2_app_kit::NSApplication>> {
        use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
        use objc2_foundation::MainThreadMarker;
        let mtm = MainThreadMarker::new()?;
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        Some(app)
    }

    #[cfg(target_os = "macos")]
    fn pump_mac_events(app: &objc2_app_kit::NSApplication) {
        objc2::rc::autoreleasepool(|_| {
            use objc2_app_kit::NSEventMask;
            use objc2_foundation::{NSDate, NSDefaultRunLoopMode};
            let until = NSDate::dateWithTimeIntervalSinceNow(0.0);
            unsafe {
                let mode = NSDefaultRunLoopMode;
                while let Some(ev) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::Any,
                    Some(&until),
                    mode,
                    true,
                ) {
                    app.sendEvent(&ev);
                }
            }
            app.updateWindows();
        });
    }

    // NSApp.run is not entered, so nothing else drains autoreleased AppKit/muda temporaries on macOS.
    #[cfg(any(windows, target_os = "macos"))]
    fn with_autorelease_pool<R>(f: impl FnOnce() -> R) -> R {
        #[cfg(target_os = "macos")]
        {
            objc2::rc::autoreleasepool(|_| f())
        }
        #[cfg(not(target_os = "macos"))]
        {
            f()
        }
    }

    /// Runs the tray icon and menu loop on the current thread until `app.cancel` or Quit.
    /// On macOS the caller must be the process main thread (`tray-icon` checks MainThreadMarker).
    #[cfg(any(windows, target_os = "macos"))]
    pub fn run_tray_loop(app: Arc<AppState>, rt: tokio::runtime::Handle) {
        #[cfg(target_os = "macos")]
        let mac_app = match init_mac_app() {
            Some(a) => a,
            None => {
                app.recorder
                    .log_line("[tray] failed to create tray icon: not on the main thread");
                app.recorder.stats.set_on_change(None);
                return;
            }
        };
        #[cfg(target_os = "macos")]
        pump_mac_events(&mac_app);

        let cur_name = current_config_file_name(&app);
        let files = app.config.list_config_files();
        let mut spec = build_tray_menu_spec(&app.platform, &files, &cur_name);
        let menu = build_native_menu(&spec);

        let snap0 = compute_tray_poll_snapshot(
            &app.recorder.stats,
            !app.config.get_config_warnings().is_empty(),
            !app.config.config_load_error().is_empty(),
        );
        let tip0 = tray_tip(&app.platform, snap0.active, snap0.waiting, &snap0.cfg_key);
        let Some(icon0) = icon_from_state(snap0.state) else {
            app.recorder.stats.set_on_change(None);
            return;
        };
        let tray: TrayIcon = match TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(&tip0)
            .with_icon(icon0)
            .build()
        {
            Ok(t) => t,
            Err(e) => {
                app.recorder
                    .log_line(&format!("[tray] failed to create tray icon: {e}"));
                app.recorder.stats.set_on_change(None);
                return;
            }
        };
        app.recorder
            .stats
            .set_on_change(Some(app.tray.stats_observer()));

        let mut prev_snap: Option<TrayPollSnapshot> = None;
        let mut last_tick = std::time::Instant::now() - std::time::Duration::from_secs(1);
        loop {
            with_autorelease_pool(|| {
                #[cfg(windows)]
                pump_win32_messages();
                #[cfg(target_os = "macos")]
                pump_mac_events(&mac_app);
            });
            if app.cancel.is_cancelled() {
                break;
            }

            with_autorelease_pool(|| {
                let mut rebuild_menu = false;
                let mut refresh_kicks = false;
                if let Ok(mut g) = app.tray.kick_rx.try_lock() {
                    while g.try_recv().is_ok() {
                        refresh_kicks = true;
                    }
                }
                if let Ok(mut g) = app.tray.cfg_rx.try_lock() {
                    while g.try_recv().is_ok() {
                        rebuild_menu = true;
                    }
                }

                while let Ok(ev) = MenuEvent::receiver().try_recv() {
                    let id = ev.id.0.as_str();
                    if id == MENU_ID_LOGS {
                        open_log_viewer(&app);
                    } else if id == MENU_ID_REFRESH {
                        rebuild_menu = true;
                    } else if id == MENU_ID_QUIT {
                        app.cancel.cancel();
                        // Go exits as soon as systray.Run returns; force the exit if a wedged task or
                        // runtime worker keeps the graceful path from finishing.
                        std::thread::spawn(|| {
                            std::thread::sleep(std::time::Duration::from_millis(1500));
                            std::process::exit(0);
                        });
                    } else if let Some(fname) = parse_config_menu_item_id(id) {
                        let full = config_dir_of_current(&app).join(&fname);
                        let _enter = rt.enter();
                        if let Err(e) = switch_config(&app, &full) {
                            app.recorder
                                .log_line(&format!("[switch] {fname} failed: {e}"));
                        }
                        rebuild_menu = true;
                    }
                }

                if rebuild_menu {
                    let files = app.config.list_config_files();
                    spec = build_tray_menu_spec(
                        &app.platform,
                        &files,
                        &current_config_file_name(&app),
                    );
                    let m = build_native_menu(&spec);
                    tray.set_menu(Some(Box::new(m)));
                }

                if refresh_kicks || last_tick.elapsed() >= std::time::Duration::from_millis(200) {
                    last_tick = std::time::Instant::now();
                    let snap = compute_tray_poll_snapshot(
                        &app.recorder.stats,
                        !app.config.get_config_warnings().is_empty(),
                        !app.config.config_load_error().is_empty(),
                    );
                    if prev_snap
                        .as_ref()
                        .map_or(true, |p| should_update_tray(p, &snap))
                    {
                        if let Some(ic) = icon_from_state(snap.state) {
                            let _ = tray.set_icon(Some(ic));
                        }
                        let tip = tray_tip(&app.platform, snap.active, snap.waiting, &snap.cfg_key);
                        let _ = tray.set_tooltip(Some(&tip));
                        prev_snap = Some(snap);
                    }
                }
            });
            #[cfg(target_os = "macos")]
            std::thread::sleep(std::time::Duration::from_millis(10));
            #[cfg(not(target_os = "macos"))]
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        app.recorder.stats.set_on_change(None);
        drop(tray);
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[cfg(target_os = "windows")]
        use tray_icon::menu::MenuItemKind;

        #[cfg(target_os = "windows")]
        fn collect_ids(kinds: Vec<MenuItemKind>, out: &mut Vec<String>) {
            for k in kinds {
                match k {
                    MenuItemKind::Submenu(s) => {
                        out.push(s.id().0.clone());
                        collect_ids(s.items(), out);
                    }
                    other => out.push(other.id().0.clone()),
                }
            }
        }

        #[test]
        fn tray_menu_spec_carries_contract_ids() {
            let platform = PlatformState::new();
            let files = vec!["a.json".to_string(), "b.json".to_string()];
            let spec = build_tray_menu_spec(&platform, &files, "a.json");
            let mut ids = Vec::new();
            fn walk(items: &[TrayMenuItemSpec], out: &mut Vec<String>) {
                for s in items {
                    if s.is_separator {
                        continue;
                    }
                    out.push(s.id.clone());
                    walk(&s.children, out);
                }
            }
            walk(&spec.items, &mut ids);
            for want in [
                MENU_ID_LOGS.to_string(),
                MENU_ID_REFRESH.to_string(),
                MENU_ID_QUIT.to_string(),
                config_menu_item_id("a.json"),
                config_menu_item_id("b.json"),
            ] {
                assert!(
                    ids.iter().any(|got| got == &want),
                    "missing menu id {want:?} in {ids:?}"
                );
            }
        }

        // muda's macOS Menu::new panics off the main thread and libtest runs tests on worker
        // threads; macOS native menu construction on the main thread is exercised by
        // test/smoke/tray-launch-macos.sh.
        #[cfg(target_os = "windows")]
        #[test]
        fn native_menu_items_carry_contract_ids() {
            let platform = PlatformState::new();
            let files = vec!["a.json".to_string(), "b.json".to_string()];
            let spec = build_tray_menu_spec(&platform, &files, "a.json");
            let menu = build_native_menu(&spec);
            let mut ids = Vec::new();
            collect_ids(menu.items(), &mut ids);
            for want in [
                MENU_ID_LOGS.to_string(),
                MENU_ID_REFRESH.to_string(),
                MENU_ID_QUIT.to_string(),
                config_menu_item_id("a.json"),
                config_menu_item_id("b.json"),
            ] {
                assert!(
                    ids.iter().any(|got| got == &want),
                    "missing menu id {want:?} in {ids:?}"
                );
            }
            assert_eq!(
                parse_config_menu_item_id(&config_menu_item_id("a.json")).as_deref(),
                Some("a.json")
            );
        }
    }
}
