//! Effective lazyApply resolution (`internal/config/lazy_apply.go`).

use crate::types::{Config, LazyApplyConfig, RouteRule, SearchRoute};

pub fn lazy_apply_for(c: Option<&Config>, opt_out: bool) -> Option<&LazyApplyConfig> {
    if opt_out {
        return None;
    }
    c.and_then(|c| c.lazy_apply.as_ref())
}

pub fn effective_route_text_only(c: Option<&Config>, rr: Option<&RouteRule>) -> bool {
    let Some(rr) = rr else { return false };
    if rr.presence.written("text_only", rr.text_only) {
        return rr.text_only;
    }
    if let Some(la) = lazy_apply_for(c, rr.no_lazy_apply) {
        if la.presence.written("text_only", la.text_only) {
            return la.text_only;
        }
    }
    false
}

pub fn effective_route_no_search(c: Option<&Config>, rr: Option<&RouteRule>) -> bool {
    let Some(rr) = rr else { return false };
    if rr.presence.written("no_search", rr.no_search) {
        return rr.no_search;
    }
    if let Some(la) = lazy_apply_for(c, rr.no_lazy_apply) {
        if la.presence.written("no_search", la.no_search) {
            return la.no_search;
        }
    }
    false
}

pub fn effective_route_thinking(c: Option<&Config>, rr: Option<&RouteRule>) -> String {
    let Some(rr) = rr else { return String::new() };
    if rr.presence.written("thinking", !rr.thinking.is_empty()) {
        return rr.thinking.clone();
    }
    if let Some(la) = lazy_apply_for(c, rr.no_lazy_apply) {
        if la.presence.written("thinking", !la.thinking.is_empty()) {
            return la.thinking.clone();
        }
    }
    String::new()
}

pub fn effective_convert_off2low(
    c: Option<&Config>,
    local: &str,
    local_written: bool,
    opt_out: bool,
) -> String {
    if local_written {
        return local.to_string();
    }
    if let Some(la) = lazy_apply_for(c, opt_out) {
        if la
            .presence
            .written("convertOff2Low", !la.convert_off2low.is_empty())
        {
            return la.convert_off2low.clone();
        }
    }
    String::new()
}

pub fn effective_direct_search_settings(c: Option<&Config>, rr: Option<&RouteRule>) -> SearchRoute {
    let Some(rr) = rr else {
        return SearchRoute::default();
    };
    let la = lazy_apply_for(c, rr.no_lazy_apply);
    let mut synth = SearchRoute::default();
    if rr
        .presence
        .written("claudeSearchSummary", !rr.claude_search_summary.is_empty())
    {
        synth.claude_search_summary = rr.claude_search_summary.clone();
    } else if let Some(la) = la {
        if la
            .presence
            .written("claudeSearchSummary", !la.claude_search_summary.is_empty())
        {
            synth.claude_search_summary = la.claude_search_summary.clone();
        }
    }
    if rr.presence.written(
        "claudeSearchThinking",
        !rr.claude_search_thinking.is_empty(),
    ) {
        synth.claude_search_thinking = rr.claude_search_thinking.clone();
    } else if let Some(la) = la {
        if la.presence.written(
            "claudeSearchThinking",
            !la.claude_search_thinking.is_empty(),
        ) {
            synth.claude_search_thinking = la.claude_search_thinking.clone();
        }
    }
    let mut enhance = rr.enhance_search.as_ref();
    if !rr
        .presence
        .written("enhance_search", rr.enhance_search.is_some())
    {
        enhance = None;
        if let Some(la) = la {
            if la
                .presence
                .written("enhance_search", la.enhance_search.is_some())
            {
                enhance = la.enhance_search.as_ref();
            }
        }
    }
    if let Some(es) = enhance {
        synth.summary_mode = true;
        synth.summary_level = es.summary_level.clone();
        synth.summary_thinking = es.summary_thinking;
    }
    synth
}

pub fn effective_fallback_search_settings(
    c: Option<&Config>,
    rr: Option<&RouteRule>,
    sf: Option<&SearchRoute>,
) -> SearchRoute {
    let Some(sf) = sf else {
        return SearchRoute::default();
    };
    let mut eff = sf.clone();
    if let Some(la) = lazy_apply_for(c, sf.no_lazy_apply) {
        if !sf
            .presence
            .written("convertOff2Low", !sf.convert_off2low.is_empty())
            && la
                .presence
                .written("convertOff2Low", !la.convert_off2low.is_empty())
        {
            eff.convert_off2low = la.convert_off2low.clone();
        }
        if !sf.presence.written("summary_mode", sf.summary_mode)
            && la.presence.written("summary_mode", la.summary_mode)
        {
            eff.summary_mode = la.summary_mode;
        }
        if !sf.presence.written("summary_thinking", sf.summary_thinking)
            && la.presence.written("summary_thinking", la.summary_thinking)
        {
            eff.summary_thinking = la.summary_thinking;
        }
        if !sf
            .presence
            .written("summary_level", !sf.summary_level.is_empty())
            && la
                .presence
                .written("summary_level", !la.summary_level.is_empty())
        {
            eff.summary_level = la.summary_level.clone();
        }
        if !sf.presence.written(
            "claudeSearchThinking",
            !sf.claude_search_thinking.is_empty(),
        ) && la.presence.written(
            "claudeSearchThinking",
            !la.claude_search_thinking.is_empty(),
        ) {
            eff.claude_search_thinking = la.claude_search_thinking.clone();
        }
        if !sf
            .presence
            .written("claudeSearchSummary", !sf.claude_search_summary.is_empty())
            && la
                .presence
                .written("claudeSearchSummary", !la.claude_search_summary.is_empty())
        {
            eff.claude_search_summary = la.claude_search_summary.clone();
        }
        if !sf.presence.written(
            "noBullshitOnEmptyStandaloneSearch",
            sf.no_bullshit_on_empty_standalone_search.is_some(),
        ) && la.presence.written(
            "noBullshitOnEmptyStandaloneSearch",
            la.no_bullshit_on_empty_standalone_search.is_some(),
        ) {
            eff.no_bullshit_on_empty_standalone_search = la.no_bullshit_on_empty_standalone_search;
        }
    }
    if let Some(rr) = rr {
        let la_route = lazy_apply_for(c, rr.no_lazy_apply);
        let mut route_summary = String::new();
        if rr
            .presence
            .written("claudeSearchSummary", !rr.claude_search_summary.is_empty())
        {
            route_summary = rr.claude_search_summary.clone();
        } else if let Some(la) = la_route {
            if la
                .presence
                .written("claudeSearchSummary", !la.claude_search_summary.is_empty())
            {
                route_summary = la.claude_search_summary.clone();
            }
        }
        if !route_summary.is_empty() {
            eff.claude_search_summary = route_summary;
        }
        let mut route_thinking = String::new();
        if rr.presence.written(
            "claudeSearchThinking",
            !rr.claude_search_thinking.is_empty(),
        ) {
            route_thinking = rr.claude_search_thinking.clone();
        } else if let Some(la) = la_route {
            if la.presence.written(
                "claudeSearchThinking",
                !la.claude_search_thinking.is_empty(),
            ) {
                route_thinking = la.claude_search_thinking.clone();
            }
        }
        if !route_thinking.is_empty() {
            eff.claude_search_thinking = route_thinking;
        }
    }
    eff
}

pub fn apply_lazy_apply_connections(c: &mut Config) {
    let Some(la) = c.lazy_apply.as_ref() else {
        return;
    };
    let la_url = la.url.clone();
    let la_api = la.api.clone();
    let la_model = la.model.clone();
    let la_response_api_url = la.response_api_url.clone();
    let la_max_output_token = la.max_output_token;

    let fill = |p: &crate::types::ConfigPresence,
                opt_out: bool,
                url: &mut String,
                api: &mut String,
                model: &mut String,
                response_api_url: &mut String,
                max_output_token: &mut Option<i64>| {
        if opt_out {
            return;
        }
        if !p.written("url", !url.is_empty()) {
            *url = la_url.clone();
        }
        if !p.written("api", !api.is_empty()) {
            *api = la_api.clone();
        }
        if !p.written("model", !model.is_empty()) {
            *model = la_model.clone();
        }
        if !p.written("responseAPI_URL", !response_api_url.is_empty()) {
            *response_api_url = la_response_api_url.clone();
        }
        if !p.written("maxOutputToken", max_output_token.is_some()) {
            *max_output_token = la_max_output_token;
        }
    };

    for rr in c.routes.iter_mut() {
        fill(
            &rr.presence,
            rr.no_lazy_apply,
            &mut rr.url,
            &mut rr.api,
            &mut rr.model,
            &mut rr.response_api_url,
            &mut rr.max_output_token,
        );
    }
    if let Some(cr) = c.classifier_route.as_mut() {
        fill(
            &cr.presence,
            cr.no_lazy_apply,
            &mut cr.url,
            &mut cr.api,
            &mut cr.model,
            &mut cr.response_api_url,
            &mut cr.max_output_token,
        );
    }
    if let Some(fr) = c.fast_route.as_mut() {
        fill(
            &fr.presence,
            fr.no_lazy_apply,
            &mut fr.url,
            &mut fr.api,
            &mut fr.model,
            &mut fr.response_api_url,
            &mut fr.max_output_token,
        );
    }
    if let Some(mf) = c.multimodal_fallback.as_mut() {
        fill(
            &mf.presence,
            mf.no_lazy_apply,
            &mut mf.url,
            &mut mf.api,
            &mut mf.model,
            &mut mf.response_api_url,
            &mut mf.max_output_token,
        );
    }
    if let Some(sf) = c.search_fallback.as_mut() {
        fill(
            &sf.presence,
            sf.no_lazy_apply,
            &mut sf.url,
            &mut sf.api,
            &mut sf.model,
            &mut sf.response_api_url,
            &mut sf.max_output_token,
        );
    }
}

pub fn effective_response_api_url(
    c: Option<&Config>,
    local: &str,
    local_written: bool,
    opt_out: bool,
) -> String {
    if local_written || !local.is_empty() {
        return local.to_string();
    }
    if let Some(la) = lazy_apply_for(c, opt_out) {
        if !la.response_api_url.is_empty() {
            return la.response_api_url.clone();
        }
    }
    String::new()
}

pub fn effective_max_output_token(
    c: Option<&Config>,
    local: Option<i64>,
    _local_written: bool,
    opt_out: bool,
) -> i64 {
    if let Some(v) = local.filter(|v| *v > 0) {
        return v;
    }
    if let Some(la) = lazy_apply_for(c, opt_out) {
        if let Some(v) = la.max_output_token.filter(|v| *v > 0) {
            return v;
        }
    }
    crate::types::DEFAULT_MAX_OUTPUT_TOKEN
}

pub trait ModelObjectFields {
    fn model_presence(&self) -> &crate::types::ConfigPresence;
    fn model_no_lazy_apply(&self) -> bool;
    fn model_response_api_url_str(&self) -> &str;
    fn model_max_output_token_opt(&self) -> Option<i64>;
}

macro_rules! impl_model_object_fields {
    ($($ty:ty),* $(,)?) => {
        $(
            impl ModelObjectFields for $ty {
                fn model_presence(&self) -> &crate::types::ConfigPresence {
                    &self.presence
                }
                fn model_no_lazy_apply(&self) -> bool {
                    self.no_lazy_apply
                }
                fn model_response_api_url_str(&self) -> &str {
                    &self.response_api_url
                }
                fn model_max_output_token_opt(&self) -> Option<i64> {
                    self.max_output_token
                }
            }
        )*
    };
}

impl_model_object_fields!(
    crate::types::RouteRule,
    crate::types::ClassifierRoute,
    crate::types::FastRoute,
    crate::types::MultimodalRoute,
    crate::types::SearchRoute,
);

pub fn model_response_api_url<T: ModelObjectFields + ?Sized>(c: Option<&Config>, m: &T) -> String {
    effective_response_api_url(
        c,
        m.model_response_api_url_str(),
        m.model_presence().written(
            "responseAPI_URL",
            !m.model_response_api_url_str().is_empty(),
        ),
        m.model_no_lazy_apply(),
    )
}

pub fn model_max_output_token<T: ModelObjectFields + ?Sized>(c: Option<&Config>, m: &T) -> i64 {
    effective_max_output_token(
        c,
        m.model_max_output_token_opt(),
        m.model_presence()
            .written("maxOutputToken", m.model_max_output_token_opt().is_some()),
        m.model_no_lazy_apply(),
    )
}

pub fn effective_fallback_thinking(c: Option<&Config>, sf: Option<&SearchRoute>) -> String {
    let Some(sf) = sf else { return String::new() };
    if sf.presence.written("thinking", !sf.thinking.is_empty()) {
        return sf.thinking.clone();
    }
    if let Some(la) = lazy_apply_for(c, sf.no_lazy_apply) {
        if la.presence.written("thinking", !la.thinking.is_empty()) {
            return la.thinking.clone();
        }
    }
    String::new()
}
