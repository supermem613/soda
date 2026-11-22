use crate::support;

#[test]
fn public_command_inventory_matches_frozen_reference() {
    support::cli_contract::assert_group("inventory");
}
