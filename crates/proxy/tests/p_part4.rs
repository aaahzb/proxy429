#![allow(dead_code, non_snake_case, unused_imports)]

//! Stage B `p_part4` integration tests: faithful Rust ports of the assigned Go `internal/proxy` tests
//! from `compact_effort_test.go`, `convert_stream_test.go`, `lazy_apply_e2e_test.go`, `lineage_test.go`,
//! `responses_additional_tools_test.go`, and `search_structural_test.go`.

mod support;

#[path = "p_part4/common.rs"]
mod common;
#[path = "p_part4/compact_effort.rs"]
mod compact_effort;
#[path = "p_part4/convert_stream.rs"]
mod convert_stream;
#[path = "p_part4/lazy_apply.rs"]
mod lazy_apply;
#[path = "p_part4/lineage.rs"]
mod lineage;
#[path = "p_part4/responses_tools.rs"]
mod responses_tools;
#[path = "p_part4/search_structural.rs"]
mod search_structural;
