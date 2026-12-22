#![allow(dead_code, unused_imports)]

//! Stage B port of Go `internal/proxy` tests assigned to group `p_part5`:
//! `degraded_startup_test.go`, `dualside_test.go`, `responses_raw_test.go`,
//! `responses_test.go`, `search_summary_test.go`, `tray_test.go`.

mod support;

#[path = "p_part5/degraded_startup.rs"]
mod degraded_startup;

#[path = "p_part5/dualside.rs"]
mod dualside;

#[path = "p_part5/responses.rs"]
mod responses;

#[path = "p_part5/responses_raw.rs"]
mod responses_raw;

#[path = "p_part5/search_summary.rs"]
mod search_summary;

#[path = "p_part5/tray.rs"]
mod tray;
