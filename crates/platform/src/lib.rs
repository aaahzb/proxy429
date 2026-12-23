//! Platform abstraction ported from Go `internal/platform`.
//!
//! Pure parsers and loopback checks compile and run on every OS. OS-bound probes go
//! through `SystemProbe` (`OsSystemProbe` for live read-only probes, in-memory fakes in
//! tests), and mutable watchdog/UI-language state lives on per-instance `PlatformState`.

pub mod lang;
pub mod netguard;
pub mod proxycheck;
pub mod startup;

use parking_lot::RwLock;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

pub use lang::{detect_lang_from_env, detect_lang_from_locale, detect_system_lang_os};
pub use netguard::{is_local_axum, is_local_remote};
pub use proxycheck::{
    no_proxy_covers_loopback, proxy_override_covers_loopback, reg_query_value_data,
    scutil_proxy_enabled, OsSystemProbe, SystemProbe,
};
pub use startup::report_startup_failure;

pub struct PlatformState {
    pub(crate) ui_lang: RwLock<String>,
    pub(crate) hijack_risk: AtomicBool,
    pub(crate) hijack_detail: RwLock<String>,
    pub(crate) hijack_dismissed: AtomicBool,
    pub(crate) detector: RwLock<Arc<dyn Fn() -> String + Send + Sync>>,
}

impl Default for PlatformState {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformState {
    pub fn new() -> Self {
        Self::with_lang_detector(|| detect_system_lang_os().to_owned())
    }

    pub fn with_lang_detector(f: impl Fn() -> String + Send + Sync + 'static) -> Self {
        Self {
            ui_lang: RwLock::new("en".to_owned()),
            hijack_risk: AtomicBool::new(false),
            hijack_detail: RwLock::new(String::new()),
            hijack_dismissed: AtomicBool::new(false),
            detector: RwLock::new(Arc::new(f)),
        }
    }
}
