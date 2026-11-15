#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{pinned_oracle_evidence, verify_frozen_oracle};

#[test]
fn baseline_frozen_oracle_is_available_and_sealed() {
    let oracle = verify_frozen_oracle().expect("required CI frozen-oracle provenance");
    println!(
        "FROZEN_ORACLE_PROVENANCE={}",
        pinned_oracle_evidence(&oracle)
    );
}

#[test]
fn reference_module_path_follows_verified_entrypoint() {
    let oracle = verify_frozen_oracle().expect("verified reference oracle");
    let module = oracle
        .entrypoint
        .parent()
        .expect("verified entrypoint has a parent");
    assert_eq!(module, oracle.root.join("dist/bundle"));
}
