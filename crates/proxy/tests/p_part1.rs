#![allow(dead_code, unused_imports)]

mod support;

#[path = "p_part1/main_core.rs"]
mod main_core;

#[path = "p_part1/convert_allblocks.rs"]
mod convert_allblocks;

#[path = "p_part1/search_guard.rs"]
mod search_guard;

#[path = "p_part1/search_alpha.rs"]
mod search_alpha;

#[path = "p_part1/title_refresh.rs"]
mod title_refresh;

#[path = "p_part1/endpoints.rs"]
mod endpoints;

use std::time::Duration;

/// Byte-subslice helper equivalent to Go `bytes.Contains` for tests that assert on raw bytes.
pub(crate) fn bytes_contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// Go `waitFinishedCount(t, want)`: bounded poll until the finished ring holds `want` rows.
pub(crate) async fn wait_finished_count(
    rig: &support::ProxyRig,
    want: usize,
) -> Vec<support::FinishedFlight> {
    let ok = support::wait_until(Duration::from_secs(5), || async {
        rig.app.recorder.finished.snapshot().len() >= want
    })
    .await;
    let rows = rig.app.recorder.finished.snapshot();
    if !ok {
        panic!("finished rows = {}, want {}", rows.len(), want);
    }
    rows
}
