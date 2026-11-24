#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;
#[path = "support/golden.rs"]
mod golden;
// Windows sshd.exe resolves remote commands through cmd.exe /c, which opens and steals focus.
#[cfg(not(windows))]
#[path = "support/ssh_owned_endpoint.rs"]
mod ssh_owned_endpoint;
#[path = "support/mod.rs"]
mod support;

pub fn ssh_test_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

#[path = "cases/behavior_parity_apply_forms.rs"]
mod behavior_parity_apply_forms;
#[path = "cases/behavior_parity_baseline.rs"]
mod behavior_parity_baseline;
#[path = "cases/behavior_parity_checkout_filters.rs"]
mod behavior_parity_checkout_filters;
#[path = "cases/behavior_parity_checkout_pack.rs"]
mod behavior_parity_checkout_pack;
#[path = "cases/behavior_parity_checkout_status.rs"]
mod behavior_parity_checkout_status;
#[path = "cases/behavior_parity_filter_consumers.rs"]
mod behavior_parity_filter_consumers;
#[path = "cases/behavior_parity_filter_contract.rs"]
mod behavior_parity_filter_contract;
#[path = "cases/behavior_parity_pack_synthesized.rs"]
mod behavior_parity_pack_synthesized;
#[path = "cases/behavior_parity_pending_pack.rs"]
mod behavior_parity_pending_pack;
#[path = "cases/behavior_parity_publication_metadata.rs"]
mod behavior_parity_publication_metadata;
#[path = "cases/behavior_parity_read_forms.rs"]
mod behavior_parity_read_forms;
#[path = "cases/behavior_parity_remaining_consumers.rs"]
mod behavior_parity_remaining_consumers;
#[path = "cases/behavior_parity_runtime_handoffs.rs"]
mod behavior_parity_runtime_handoffs;
#[path = "cases/behavior_parity_sdk_mutations.rs"]
mod behavior_parity_sdk_mutations;
#[path = "cases/behavior_parity_shelf_forms.rs"]
mod behavior_parity_shelf_forms;
#[path = "cases/behavior_parity_sidequest_processes.rs"]
mod behavior_parity_sidequest_processes;
#[path = "cases/behavior_parity_sidequest_protocol.rs"]
mod behavior_parity_sidequest_protocol;
#[path = "cases/behavior_parity_ssh_agent.rs"]
mod behavior_parity_ssh_agent;
#[path = "cases/behavior_parity_ssh_auth.rs"]
mod behavior_parity_ssh_auth;
#[path = "cases/behavior_parity_ssh_config.rs"]
mod behavior_parity_ssh_config;
#[path = "cases/checkout_filter_sdk_feasibility.rs"]
mod checkout_filter_sdk_feasibility;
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
#[path = "cases/inherited_hooks.rs"]
mod inherited_hooks;
#[path = "cases/legacy_recovery.rs"]
mod legacy_recovery;
#[path = "cases/lock_scope_resilience.rs"]
mod lock_scope_resilience;
#[path = "cases/merge_continue_recovery.rs"]
mod merge_continue_recovery;
#[path = "cases/native_branch_workflows.rs"]
mod native_branch_workflows;
#[path = "cases/native_describe_revisions.rs"]
mod native_describe_revisions;
#[path = "cases/native_diff_selection.rs"]
mod native_diff_selection;
#[path = "cases/native_hooks_rebind.rs"]
mod native_hooks_rebind;
#[path = "cases/native_hooks_recovery.rs"]
mod native_hooks_recovery;
#[path = "cases/native_pull_index_lock.rs"]
mod native_pull_index_lock;
#[path = "cases/native_shared_legacy_interlock.rs"]
mod native_shared_legacy_interlock;
#[path = "cases/native_sidequest_disabled.rs"]
mod native_sidequest_disabled;
#[path = "cases/native_sidequest_workflow.rs"]
mod native_sidequest_workflow;
#[path = "cases/native_staging_policy.rs"]
mod native_staging_policy;
#[path = "cases/opened_reconciliation.rs"]
mod opened_reconciliation;
#[path = "cases/ownership_superset_spike.rs"]
mod ownership_superset_spike;
#[path = "cases/phase22_fuzz_replay.rs"]
mod phase22_fuzz_replay;
#[path = "cases/relay_auto_diff.rs"]
mod relay_auto_diff;
#[path = "cases/relay_interlock_compat.rs"]
mod relay_interlock_compat;
#[path = "cases/relay_nested_origin_safety.rs"]
mod relay_nested_origin_safety;
#[path = "cases/relay_recovery_regressions.rs"]
mod relay_recovery_regressions;
#[path = "cases/relay_sidequest_diagnose.rs"]
mod relay_sidequest_diagnose;
#[path = "cases/relay_sidequest_finish.rs"]
mod relay_sidequest_finish;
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
#[path = "cases/review_mcp.rs"]
mod review_mcp;
#[path = "cases/review_mcp_cli.rs"]
mod review_mcp_cli;
#[path = "cases/review_native_live.rs"]
mod review_native_live;
#[path = "cases/review_native_session.rs"]
mod review_native_session;
#[path = "cases/review_navigation_ack_contract.rs"]
mod review_navigation_ack_contract;
#[path = "cases/review_session_number_parity.rs"]
mod review_session_number_parity;
#[path = "cases/review_task_journal.rs"]
mod review_task_journal;
#[path = "cases/review_task_journal_events.rs"]
mod review_task_journal_events;
#[path = "cases/review_task_journal_threads.rs"]
mod review_task_journal_threads;
#[path = "cases/review_tdiff_captured.rs"]
mod review_tdiff_captured;
#[path = "cases/review_tdiff_interactive.rs"]
mod review_tdiff_interactive;
#[path = "cases/review_tdiff_live.rs"]
mod review_tdiff_live;
#[path = "cases/review_vdiff_captured.rs"]
mod review_vdiff_captured;
#[path = "cases/runtime_state.rs"]
mod runtime_state;
#[path = "cases/sdk_checkout_materialization.rs"]
mod sdk_checkout_materialization;
#[path = "cases/sdk_checkout_reset.rs"]
mod sdk_checkout_reset;
#[path = "cases/sdk_stage_clean.rs"]
mod sdk_stage_clean;
#[path = "cases/sidequest_dpk_backup.rs"]
mod sidequest_dpk_backup;
#[path = "cases/ssh_mapping_sdk.rs"]
mod ssh_mapping_sdk;
#[path = "cases/submit_unborn.rs"]
mod submit_unborn;
#[path = "cases/windows_standalone_artifact.rs"]
mod windows_standalone_artifact;
#[path = "cases/workspace_truth.rs"]
mod workspace_truth;
