use crate::support;

#[test]
fn schema_catalog_matches_frozen_reference() {
    support::cli_contract::assert_group("schema");
}
