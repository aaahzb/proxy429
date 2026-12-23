//! Port of Go `lang.go`, `lang_windows.go`, `lang_darwin.go`, `lang_other.go`.

use crate::PlatformState;

pub fn detect_lang_from_locale(locale: &str) -> &'static str {
    if locale.trim().to_lowercase().starts_with("zh") {
        "zh"
    } else {
        "en"
    }
}

pub fn detect_lang_from_env(lookup: impl Fn(&str) -> Option<String>) -> &'static str {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Some(raw) = lookup(key) {
            let v = raw.trim();
            if !v.is_empty() {
                return if v.to_lowercase().starts_with("zh") {
                    "zh"
                } else {
                    "en"
                };
            }
        }
    }
    "en"
}

impl PlatformState {
    pub fn apply_ui_lang(&self, cfg_lang: &str) {
        if cfg_lang == "zh" || cfg_lang == "en" {
            *self.ui_lang.write() = cfg_lang.to_owned();
            return;
        }
        let detector = self.detector.read().clone();
        let lang = detector();
        *self.ui_lang.write() = lang;
    }

    pub fn current_ui_lang(&self) -> String {
        self.ui_lang.read().clone()
    }
}

#[cfg(target_os = "windows")]
pub fn detect_system_lang_os() -> &'static str {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        REG_EXPAND_SZ, REG_SZ,
    };

    // Reads HKCU\Control Panel\International\LocaleName (REG_SZ) for the user's UI language.
    unsafe fn read_locale_name() -> Option<String> {
        let subkey: Vec<u16> = r"Control Panel\International"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut key: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return None;
        }
        let value_name: Vec<u16> = "LocaleName"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut value_type: u32 = 0;
        let mut size: u32 = 0;
        let mut status = RegQueryValueExW(
            key,
            value_name.as_ptr(),
            std::ptr::null(),
            &mut value_type,
            std::ptr::null_mut(),
            &mut size,
        );
        if status != 0 || (value_type != REG_SZ && value_type != REG_EXPAND_SZ) || size == 0 {
            RegCloseKey(key);
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        status = RegQueryValueExW(
            key,
            value_name.as_ptr(),
            std::ptr::null(),
            &mut value_type,
            buf.as_mut_ptr(),
            &mut size,
        );
        RegCloseKey(key);
        if status != 0 {
            return None;
        }
        let units: Vec<u16> = buf[..size as usize]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        String::from_utf16(&units).ok()
    }

    match unsafe { read_locale_name() } {
        Some(locale) => detect_lang_from_locale(&locale),
        None => "en",
    }
}

#[cfg(target_os = "macos")]
pub fn detect_system_lang_os() -> &'static str {
    match crate::proxycheck::run_probe("defaults", &["read", "-g", "AppleLocale"]) {
        Ok(out) => detect_lang_from_locale(&out),
        Err(_) => "en",
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn detect_system_lang_os() -> &'static str {
    detect_lang_from_env(|key| std::env::var(key).ok())
}
