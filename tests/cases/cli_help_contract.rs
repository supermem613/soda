use crate::support;

#[test]
fn every_reference_command_help_screen_matches_frozen_reference() {
    support::cli_contract::assert_group("help");
}
