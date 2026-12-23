//! Bounded in-memory log ring and log bridge adapters (`internal/recorder/logring.go`).

use parking_lot::Mutex;
use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Weak};

use crate::RecorderState;

pub const MAX_LOG_BUF: usize = 500;

#[derive(Debug, Default)]
pub struct LogRingInner {
    pub lines: VecDeque<String>,
}

#[derive(Debug)]
pub struct LogRing {
    pub(crate) inner: Mutex<LogRingInner>,
    pub max: usize,
}

impl Default for LogRing {
    fn default() -> Self {
        Self::new(MAX_LOG_BUF)
    }
}

impl LogRing {
    pub fn new(cap: usize) -> Self {
        Self {
            inner: Mutex::new(LogRingInner {
                lines: VecDeque::with_capacity(cap.min(MAX_LOG_BUF)),
            }),
            max: cap,
        }
    }

    /// Stores `line` verbatim as one ring entry (`logring.go:20` `append(string(p))`).
    pub fn append(&self, line: &str) {
        if self.max == 0 {
            return;
        }
        let mut g = self.inner.lock();
        if g.lines.len() >= self.max {
            g.lines.pop_front();
        }
        g.lines.push_back(line.to_string());
    }

    pub fn write_bytes(&self, p: &[u8]) -> usize {
        self.append(&String::from_utf8_lossy(p));
        p.len()
    }

    pub fn clear(&self) {
        self.inner.lock().lines.clear();
    }

    pub fn len(&self) -> usize {
        self.inner.lock().lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.lock().lines.is_empty()
    }

    /// Exact `Window` math from `logring.go:41-69` over the chronological order:
    /// - `total == 0 || n == 0` -> empty;
    /// - `offset >= total` -> clamped to `total - 1` (returns the oldest line when `n >= 1`);
    /// - `end = total - offset`, `start = max(0, end - n)`, returns chronological `start..end`.
    pub fn window(&self, offset: usize, n: usize) -> Vec<String> {
        let g = self.inner.lock();
        let total = g.lines.len();
        if total == 0 || n == 0 {
            return Vec::new();
        }
        let offset = if offset >= total { total - 1 } else { offset };
        let end = total - offset;
        let start = end.saturating_sub(n);
        if end <= start {
            return Vec::new();
        }
        g.lines
            .iter()
            .skip(start)
            .take(end - start)
            .cloned()
            .collect()
    }

    pub fn snapshot_all(&self) -> Vec<String> {
        self.inner.lock().lines.iter().cloned().collect()
    }
}

/// Equivalent of Go `LogBuf` global handle semantics when held as `Arc<LogBuf>`.
pub type LogBuf = LogRing;

/// Go `LogBufAppender` (`logring.go:73`): `std::io::Write` that stores each write verbatim
/// into `recorder.logs` with no extra timestamp or newline added.
#[derive(Clone)]
pub struct LogBufAppender(pub Arc<RecorderState>);

impl std::io::Write for LogBufAppender {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.logs.append(&String::from_utf8_lossy(buf));
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl LogBufAppender {
    pub fn write_bytes(&self, buf: &[u8]) -> usize {
        self.0.logs.append(&String::from_utf8_lossy(buf));
        buf.len()
    }
}

/// Optional `log` crate bridge for `proxy`: formats records as Go std-log lines
/// (`YYYY/MM/DD HH:MM:SS <msg>\n`) and routes them into `RecorderState` (ring + file,
/// and stderr when `mirror_stderr` is true). Uses `Weak<RecorderState>` so a global
/// logger never keeps a test's recorder alive. Avoids installing into the process-global
/// logger automatically; callers choose `log::set_boxed_logger` or their own logger setup.
pub struct Logger {
    pub recorder: Weak<RecorderState>,
    pub level: log::LevelFilter,
    pub mirror_stderr: bool,
}

impl Logger {
    pub fn new(recorder: &Arc<RecorderState>, level: log::LevelFilter) -> Self {
        Self {
            recorder: Arc::downgrade(recorder),
            level,
            mirror_stderr: false,
        }
    }

    pub fn with_weak(
        recorder: Weak<RecorderState>,
        level: log::LevelFilter,
        mirror_stderr: bool,
    ) -> Self {
        Self {
            recorder,
            level,
            mirror_stderr,
        }
    }

    pub fn log_str(&self, msg: &str) {
        if let Some(rec) = self.recorder.upgrade() {
            rec.log_line_with_stderr(msg, self.mirror_stderr);
        }
    }
}

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= self.level
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        self.log_str(&format!("{}", record.args()));
    }

    fn flush(&self) {}
}
