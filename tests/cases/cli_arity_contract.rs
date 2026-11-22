use crate::support;

#[test]
fn commander_arity_errors_match_frozen_reference_before_command_execution() {
    support::cli_contract::assert_group("arity");
}
