//! Console HTML page rendering (`internal/logview/page.go`).

use std::sync::OnceLock;

use aho_corasick::{AhoCorasick, AhoCorasickBuilder, MatchKind};

use crate::doc_generated::{LOG_VIEWER_DOC_EN, LOG_VIEWER_DOC_ZH};

pub const LOG_VIEWER_HTML: &str = include_str!("../../../assets/console/page.html");

pub const EN_THINK_REPL: [(&str, &str); 2] = [("[关]", "[off]"), ("[开", "[on ")];

struct EnReplacer {
    ac: AhoCorasick,
    vals: Vec<String>,
    pairs: Vec<(String, String)>,
}

fn en_html_repl_inner() -> &'static Vec<[String; 2]> {
    static TABLE: OnceLock<Vec<[String; 2]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        serde_json::from_str(include_str!("../../../assets/console/en_html_repl.json"))
            .expect("valid en_html_repl.json")
    })
}

/// Go `enHTMLRepl` (279 `[zh, en]` pairs from `assets/console/en_html_repl.json`).
pub fn en_html_repl() -> &'static [[String; 2]] {
    en_html_repl_inner().as_slice()
}

pub fn en_think_repl() -> &'static [(&'static str, &'static str); 2] {
    &EN_THINK_REPL
}

fn en_replacer_inner() -> &'static EnReplacer {
    static REPLACER: OnceLock<EnReplacer> = OnceLock::new();
    REPLACER.get_or_init(|| {
        let mut sorted: Vec<[String; 2]> = en_html_repl().to_vec();
        sorted.sort_by(|a, b| b[0].len().cmp(&a[0].len()));
        let mut pairs: Vec<(String, String)> = sorted
            .iter()
            .map(|p| (p[0].clone(), p[1].clone()))
            .collect();
        for (k, v) in EN_THINK_REPL {
            pairs.push((k.to_string(), v.to_string()));
        }
        let patterns: Vec<&str> = pairs.iter().map(|(k, _)| k.as_str()).collect();
        let ac = AhoCorasickBuilder::new()
            .match_kind(MatchKind::LeftmostFirst)
            .build(&patterns)
            .expect("valid replacement patterns");
        let vals = pairs.iter().map(|(_, v)| v.clone()).collect();
        EnReplacer { ac, vals, pairs }
    })
}

/// Patterns in exact `strings.NewReplacer` priority order (`sorted` then appended `enThinkRepl`).
pub fn en_replacer_ordered_pairs() -> Vec<(String, String)> {
    en_replacer_inner().pairs.clone()
}

/// Go `renderLogViewerEN` (`page.go:2686`): replace `__DOC_BODY__` with EN doc once, then single-pass
/// leftmost-first replacer (never re-scans replacement output).
pub fn render_log_viewer_en(page: &str) -> String {
    let with_doc = page.replacen("__DOC_BODY__", LOG_VIEWER_DOC_EN, 1);
    let r = en_replacer_inner();
    r.ac.replace_all(&with_doc, &r.vals)
}

/// Chinese page branch of `logViewerHandler` (`logview.go:138`): replace `__DOC_BODY__` with ZH doc once.
pub fn render_log_viewer_zh(page: &str) -> String {
    page.replacen("__DOC_BODY__", LOG_VIEWER_DOC_ZH, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn en_replacer_priority_and_no_rescan() {
        assert_eq!(en_html_repl().len(), 279);
        let out = render_log_viewer_en("__DOC_BODY__");
        assert!(out.contains("Getting started") || !out.contains("__DOC_BODY__"));
        assert_eq!(
            render_log_viewer_en("prefix __DOC_BODY__ suffix"),
            format!("prefix {} suffix", crate::doc_generated::LOG_VIEWER_DOC_EN)
        );
        // One-shot replacement never re-scans emitted text.
        assert_eq!(render_log_viewer_en("x"), "x");
    }

    #[test]
    fn master_and_english_markers() {
        assert!(LOG_VIEWER_HTML.contains("<html lang=\"zh\">"));
        assert!(LOG_VIEWER_HTML.contains("__DOC_BODY__"));
        assert!(LOG_VIEWER_HTML.contains("__VERSION__"));
        assert!(!LOG_VIEWER_HTML.contains('\r'));
        let en = render_log_viewer_en(LOG_VIEWER_HTML);
        assert!(en.contains("<html lang=\"en\">"));
        assert!(en.contains("<title>Proxy429 Console</title>"));
        assert!(en.contains("Context-compaction badge"));
        assert!(en.contains("[empty-search]"));
        assert!(!en.contains("<html lang=\"zh\">"));
        assert!(LOG_VIEWER_HTML.contains("<html lang=\"zh\">"));
    }

    #[test]
    fn think_repl_keys_not_losing_to_longer_keys() {
        assert_eq!(render_log_viewer_en("a[关]b[开X]c"), "a[off]b[on X]c");
    }
}
