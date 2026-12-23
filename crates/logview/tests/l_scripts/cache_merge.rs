use crate::support;
use crate::support::script_harness as sh;

#[tokio::test]
async fn grok_cache_merge_ps1_fresh_install_addresses_only() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "fresh-install-addresses-only").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_v1_migration_cleanup() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "v1-migration-cleanup").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_multiline_backup_value_not_restored() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "multiline-backup-value-not-restored").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_v1_migration_rerun_keeps_user_content() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "v1-migration-rerun-keeps-user-content").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_rewrite_existing_endpoints_and_features() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "rewrite-existing-endpoints-and-features").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_append_then_idempotent() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "append-then-idempotent").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_rewrite_existing_retained() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "rewrite-existing-retained").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_insert_key_into_existing_table() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "insert-key-into-existing-table").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_insert_key_at_eof() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "insert-key-at-eof").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_option_off_leaves_table_alone() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "option-off-leaves-table-alone").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_conflict_top_level_dotted_key() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "conflict-top-level-dotted-key").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_conflict_inline_pruning_in_compaction() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "conflict-inline-pruning-in-compaction").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_rewrite_quoted_retained() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "rewrite-quoted-retained").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_multiline_content_not_rewritten() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "multiline-content-not-rewritten").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_models_multiline_content_not_rewritten() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "models-multiline-content-not-rewritten").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_enumeration_failure_skips_model_windows() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "enumeration-failure-skips-model-windows").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_baked_window_values() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "baked-window-values").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_conflict_inline_no_space() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "conflict-inline-no-space").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_conflict_quoted_pruning_in_compaction() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "conflict-quoted-pruning-in-compaction").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_conflict_top_level_quoted_inline() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "conflict-top-level-quoted-inline").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_sibling_dotted_key_still_appends() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "sibling-dotted-key-still-appends").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_existing_spaced_header() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "existing-spaced-header").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_cache_off_removes_table() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "cache-off-removes-table").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_cache_off_on_off_round_trip() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "cache-off-on-off-round-trip").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_cache_off_keeps_sibling_keys() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "cache-off-keeps-sibling-keys").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_cache_off_leaves_user_value() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "cache-off-leaves-user-value").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_cache_off_keeps_commented_table() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "cache-off-keeps-commented-table").await;
}

#[tokio::test]
async fn grok_cache_merge_ps1_cache_unspecified_leaves_table() {
    let rig = support::new_rig();
    sh::run_grok_named_case(&rig.state, "ps1", "cache-unspecified-leaves-table").await;
}
