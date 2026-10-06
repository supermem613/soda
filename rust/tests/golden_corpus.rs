#[path = "support/golden.rs"]
mod golden;

#[test]
fn opened_empty_matches_preserved_golden_stdout() {
    golden::assert_opened_empty();
}

#[test]
fn opened_reports_classified_workspace_types() {
    golden::assert_opened_classified_workspace_types();
}

#[test]
fn remote_preview_scenarios_match_preserved_outputs() {
    golden::assert_remote_preview_scenarios();
}

#[test]
fn matching_golden_catalog_matches_preserved_outputs() {
    golden::assert_matching_catalog();
}

#[test]
fn golden_catalog_and_extra_dirs_remain_classified() {
    golden::assert_catalog_inventory();
}
