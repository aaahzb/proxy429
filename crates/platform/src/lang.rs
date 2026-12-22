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
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(key) = hkcu.open_subkey(r"Control Panel\International") else {
        return "en";
    };
    match key.get_value::<String, _>("LocaleName") {
        Ok(locale) => detect_lang_from_locale(&locale),
        Err(_) => "en",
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
