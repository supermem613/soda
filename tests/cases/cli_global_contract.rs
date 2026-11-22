use crate::support;

#[test]
fn global_help_and_usage_match_frozen_reference() {
    support::cli_contract::assert_group("global");
}
