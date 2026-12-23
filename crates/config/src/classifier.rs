//! Classifier thinking policy resolution (`internal/config/classifier.go`).

use crate::lazy_apply::{effective_convert_off2low, lazy_apply_for};
use crate::types::{Config, RouteRule};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum ClassifierSource {
    #[default]
    None = 0,
    Cc = 1,
    Codex = 2,
    Grok = 3,
}

pub const CLASSIFIER_NONE: i32 = 0;
pub const CLASSIFIER_CC: i32 = 1;
pub const CLASSIFIER_CODEX: i32 = 2;
pub const CLASSIFIER_GROK: i32 = 3;

#[allow(non_upper_case_globals)]
pub const ClassifierNone: ClassifierSource = ClassifierSource::None;
#[allow(non_upper_case_globals)]
pub const ClassifierCC: ClassifierSource = ClassifierSource::Cc;
#[allow(non_upper_case_globals)]
pub const ClassifierCodex: ClassifierSource = ClassifierSource::Codex;
#[allow(non_upper_case_globals)]
pub const ClassifierGrok: ClassifierSource = ClassifierSource::Grok;

pub fn classifier_thinking_mode_for(c: Option<&Config>, kind: ClassifierSource) -> String {
    let Some(c) = c else { return String::new() };
    let Some(cr) = c.classifier_route.as_ref() else {
        return String::new();
    };
    let la = lazy_apply_for(Some(c), cr.no_lazy_apply);

    let mut shared = cr.classifier_thinking.clone();
    if !cr
        .presence
        .written("classifier_thinking", !shared.is_empty())
    {
        shared = String::new();
        if let Some(la) = la {
            if la
                .presence
                .written("classifier_thinking", !la.classifier_thinking.is_empty())
            {
                shared = la.classifier_thinking.clone();
            }
        }
    }

    let mut cc = cr.classifier_thinking_cc.clone();
    if !cr
        .presence
        .written("classifier_thinking_cc", !cc.is_empty())
    {
        cc = String::new();
        if let Some(la) = la {
            if la.presence.written(
                "classifier_thinking_cc",
                !la.classifier_thinking_cc.is_empty(),
            ) {
                cc = la.classifier_thinking_cc.clone();
            }
        }
    }

    let mut codex = cr.classifier_thinking_codex.clone();
    if !cr
        .presence
        .written("classifier_thinking_codex", !codex.is_empty())
    {
        codex = String::new();
        if let Some(la) = la {
            if la.presence.written(
                "classifier_thinking_codex",
                !la.classifier_thinking_codex.is_empty(),
            ) {
                codex = la.classifier_thinking_codex.clone();
            }
        }
    }

    let mut grok = cr.classifier_thinking_grok.clone();
    if !cr
        .presence
        .written("classifier_thinking_grok", !grok.is_empty())
    {
        grok = String::new();
        if let Some(la) = la {
            if la.presence.written(
                "classifier_thinking_grok",
                !la.classifier_thinking_grok.is_empty(),
            ) {
                grok = la.classifier_thinking_grok.clone();
            }
        }
    }

    if kind == ClassifierSource::Codex && !codex.is_empty() {
        return codex;
    }
    if kind == ClassifierSource::Cc && !cc.is_empty() {
        return cc;
    }
    if kind == ClassifierSource::Grok && !grok.is_empty() {
        return grok;
    }
    shared
}

pub fn classifier_convert_off2low(c: Option<&Config>, matched: Option<&RouteRule>) -> String {
    let Some(c) = c else { return String::new() };
    let Some(cr) = c.classifier_route.as_ref() else {
        return String::new();
    };
    if cr
        .presence
        .written("convertOff2Low", !cr.convert_off2low.is_empty())
    {
        if cr.convert_off2low == "off" {
            return String::new();
        }
        return cr.convert_off2low.clone();
    }
    if let Some(la) = lazy_apply_for(Some(c), cr.no_lazy_apply) {
        if la
            .presence
            .written("convertOff2Low", !la.convert_off2low.is_empty())
        {
            if la.convert_off2low == "off" {
                return String::new();
            }
            return la.convert_off2low.clone();
        }
    }
    let Some(matched) = matched else {
        return String::new();
    };
    effective_convert_off2low(
        Some(c),
        &matched.convert_off2low,
        matched
            .presence
            .written("convertOff2Low", !matched.convert_off2low.is_empty()),
        matched.no_lazy_apply,
    )
}
