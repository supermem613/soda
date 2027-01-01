// Rebuilds this crate when another checkout reuses its target directory. See .cargo/config.toml.
const _: Option<&str> = option_env!("SODA_WORKSPACE_ROOT");

#[path = "support/disposable_fixture.rs"]
pub mod disposable_fixture;
#[path = "support/golden.rs"]
mod golden;
#[path = "support/mod.rs"]
mod support;

#[path = "cases/cli_arity_contract.rs"]
mod cli_arity_contract;
#[path = "cases/cli_global_contract.rs"]
mod cli_global_contract;
#[path = "cases/cli_help_contract.rs"]
mod cli_help_contract;
#[path = "cases/cli_inventory_contract.rs"]
mod cli_inventory_contract;
#[path = "cases/cli_public_parity.rs"]
mod cli_public_parity;
#[path = "cases/cli_schema_contract.rs"]
mod cli_schema_contract;
#[path = "cases/config_compatibility.rs"]
mod config_compatibility;
#[path = "cases/diff_compact_projection.rs"]
mod diff_compact_projection;
#[path = "cases/doctor_fault_matrix.rs"]
mod doctor_fault_matrix;
#[path = "cases/doctor_worktree_repairs.rs"]
mod doctor_worktree_repairs;
#[path = "cases/dpk_large_workflow.rs"]
mod dpk_large_workflow;
#[path = "cases/dpk_legacy_diff.rs"]
mod dpk_legacy_diff;
#[path = "cases/dpk_wide_records.rs"]
mod dpk_wide_records;
#[path = "cases/golden_corpus.rs"]
mod golden_corpus;
#[path = "cases/golden_e2e_and_fuzz.rs"]
mod golden_e2e_and_fuzz;
#[path = "cases/golden_oracle_harness.rs"]
mod golden_oracle_harness;
#[path = "cases/golden_specs_p1_p4.rs"]
mod golden_specs_p1_p4;
#[path = "cases/golden_specs_p5_p8.rs"]
mod golden_specs_p5_p8;
#[path = "cases/inherited_hooks.rs"]
mod inherited_hooks;
#[path = "cases/legacy_recovery.rs"]
mod legacy_recovery;
#[path = "cases/lock_scope_resilience.rs"]
mod lock_scope_resilience;
#[path = "cases/merge_continue_recovery.rs"]
mod merge_continue_recovery;
#[path = "cases/move_cmd.rs"]
mod move_cmd;
#[path = "cases/native_apply_shelf_pack_forms.rs"]
mod native_apply_shelf_pack_forms;
#[path = "cases/native_branch_workflows.rs"]
mod native_branch_workflows;
#[path = "cases/native_describe_revisions.rs"]
mod native_describe_revisions;
#[path = "cases/native_diff_selection.rs"]
mod native_diff_selection;
#[path = "cases/native_filter_public_consumers.rs"]
mod native_filter_public_consumers;
#[path = "cases/native_hooks_rebind.rs"]
mod native_hooks_rebind;
#[path = "cases/native_hooks_recovery.rs"]
mod native_hooks_recovery;
#[path = "cases/native_pending_pack_conflicts.rs"]
mod native_pending_pack_conflicts;
#[path = "cases/native_publication_metadata.rs"]
mod native_publication_metadata;
#[path = "cases/native_pull_index_lock.rs"]
mod native_pull_index_lock;
#[path = "cases/native_shared_legacy_interlock.rs"]
mod native_shared_legacy_interlock;
#[path = "cases/native_sidequest_disabled.rs"]
mod native_sidequest_disabled;
#[path = "cases/native_sidequest_processes.rs"]
mod native_sidequest_processes;
#[path = "cases/native_sidequest_sparse_protocol.rs"]
mod native_sidequest_sparse_protocol;
#[path = "cases/native_sidequest_workflow.rs"]
mod native_sidequest_workflow;
#[path = "cases/native_stage_clean.rs"]
mod native_stage_clean;
#[path = "cases/native_staging_policy.rs"]
mod native_staging_policy;
#[path = "cases/opened_reconciliation.rs"]
mod opened_reconciliation;
#[path = "cases/ownership_superset_spike.rs"]
mod ownership_superset_spike;
#[path = "cases/path_selectors.rs"]
mod path_selectors;
#[path = "cases/phase22_fuzz_replay.rs"]
mod phase22_fuzz_replay;
#[path = "cases/relay_auto_diff.rs"]
mod relay_auto_diff;
#[path = "cases/relay_chunk_assign_shelf_casing.rs"]
mod relay_chunk_assign_shelf_casing;
#[path = "cases/relay_interlock_compat.rs"]
mod relay_interlock_compat;
#[path = "cases/relay_nested_origin_safety.rs"]
mod relay_nested_origin_safety;
#[path = "cases/relay_push_lease_and_binding.rs"]
mod relay_push_lease_and_binding;
#[path = "cases/relay_recovery_regressions.rs"]
mod relay_recovery_regressions;
#[path = "cases/relay_sidequest_diagnose.rs"]
mod relay_sidequest_diagnose;
#[path = "cases/relay_sidequest_finish.rs"]
mod relay_sidequest_finish;
#[path = "cases/relay_status_casing_and_move.rs"]
mod relay_status_casing_and_move;
#[path = "cases/remove_cmd.rs"]
mod remove_cmd;
#[path = "cases/review_app.rs"]
mod review_app;
#[path = "cases/review_captured_input.rs"]
mod review_captured_input;
#[path = "cases/review_captured_offline.rs"]
mod review_captured_offline;
#[path = "cases/review_display.rs"]
mod review_display;
#[path = "cases/review_file_navigation.rs"]
mod review_file_navigation;
#[path = "cases/review_live_watch.rs"]
mod review_live_watch;
#[path = "cases/review_live_watch_multi_root.rs"]
mod review_live_watch_multi_root;
#[path = "cases/review_native_live.rs"]
mod review_native_live;
#[path = "cases/review_native_session.rs"]
mod review_native_session;
#[path = "cases/review_tdiff_captured.rs"]
mod review_tdiff_captured;
#[path = "cases/review_tdiff_interactive.rs"]
mod review_tdiff_interactive;
#[path = "cases/review_tdiff_live.rs"]
mod review_tdiff_live;
#[path = "cases/review_vdiff_captured.rs"]
mod review_vdiff_captured;
#[path = "cases/rotunda_primitives.rs"]
mod rotunda_primitives;
#[path = "cases/runtime_state.rs"]
mod runtime_state;
#[path = "cases/sdk_checkout_materialization.rs"]
mod sdk_checkout_materialization;
#[path = "cases/sidequest_dpk_backup.rs"]
mod sidequest_dpk_backup;
#[path = "cases/sidequest_hooks_baseline.rs"]
mod sidequest_hooks_baseline;
#[path = "cases/sidequest_reservation_reclaim.rs"]
mod sidequest_reservation_reclaim;
#[path = "cases/ssh_mapping_sdk.rs"]
mod ssh_mapping_sdk;
#[path = "cases/stale_worktree_interlock.rs"]
mod stale_worktree_interlock;
#[path = "cases/submit_unborn.rs"]
mod submit_unborn;
#[path = "cases/windows_standalone_artifact.rs"]
mod windows_standalone_artifact;
#[path = "cases/workspace_truth.rs"]
mod workspace_truth;
