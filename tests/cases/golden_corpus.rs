use crate::golden;

macro_rules! matching_golden_tests {
    ($($fn_name:ident => $scenario:literal),+ $(,)?) => {
        const REGISTERED_MATCHING_SCENARIOS: &[&str] = &[$($scenario),+];

        $(
            #[test]
            fn $fn_name() {
                golden::assert_matching_scenario($scenario);
            }
        )+
    };
}

matching_golden_tests! {
    matching_golden_opened_empty => "opened-empty",
    matching_golden_opened_one_edit => "opened-one-edit",
    matching_golden_status_clean => "status-clean",
    matching_golden_status_one_edit => "status-one-edit",
    matching_golden_status_uninitialized => "status-uninitialized",
    matching_golden_print_head => "print-head",
    matching_golden_files_glob => "files-glob",
    matching_golden_help_pack => "help-pack",
    matching_golden_help_apply => "help-apply",
    matching_golden_help_history => "help-history",
    matching_golden_help_journal => "help-journal",
    matching_golden_help_undo => "help-undo",
    matching_golden_help_redo => "help-redo",
    matching_golden_help_assign => "help-assign",
    matching_golden_help_label => "help-label",
    matching_golden_help_labels => "help-labels",
    matching_golden_help_opened => "help-opened",
    matching_golden_help_change => "help-change",
    matching_golden_help_submit => "help-submit",
    matching_golden_label_create => "label-create",
    matching_golden_labels_list => "labels-list",
    matching_golden_stream_list => "stream-list",
    matching_golden_filelog_two_commits => "filelog-two-commits",
    matching_golden_describe_head => "describe-head",
    matching_golden_materialize_default => "materialize-default",
    matching_golden_chunks_split => "chunks-split",
    matching_golden_config_list => "config-list",
    matching_golden_config_get => "config-get",
    matching_golden_change_create => "change-create",
    matching_golden_assign_to_cl => "assign-to-cl",
    matching_golden_revert_one => "revert-one",
    matching_golden_chunk_assign => "chunk-assign",
    matching_golden_diff_one => "diff-one",
    matching_golden_shelf_save_cl => "shelf-save-cl",
    matching_golden_shelf_restore_cl => "shelf-restore-cl",
    matching_golden_submit_default => "submit-default",
    matching_golden_revert_submitted => "revert-submitted",
    matching_golden_pack_cl => "pack-cl",
    matching_golden_apply_dpk => "apply-dpk",
    matching_golden_rewind_preview => "rewind-preview",
    matching_golden_conflicts_list => "conflicts-list",
    matching_golden_conflicts_chunks => "conflicts-chunks",
    matching_golden_merge_conflict => "merge-conflict",
    matching_golden_resolve_conflict => "resolve-conflict",
    matching_golden_schema_summary => "schema-summary",
    matching_golden_schema_doctor => "schema-doctor",
    matching_golden_push_preview => "push-preview",
    matching_golden_pull_preview => "pull-preview",
    matching_golden_sync_preview => "sync-preview",
}

#[test]
fn opened_reports_classified_workspace_types() {
    golden::assert_opened_classified_workspace_types();
}

#[test]
fn opened_projects_deletion_of_a_previously_owned_edit() {
    golden::assert_opened_deleted_owned_edit();
}

#[test]
fn opened_reports_rename_destination() {
    golden::assert_opened_rename_destination();
}

#[test]
fn golden_catalog_and_extra_dirs_remain_classified() {
    assert_eq!(
        REGISTERED_MATCHING_SCENARIOS,
        golden::MATCHING_CATALOG,
        "every MATCHING_CATALOG scenario must have a dedicated golden test"
    );
    golden::assert_catalog_inventory();
}
