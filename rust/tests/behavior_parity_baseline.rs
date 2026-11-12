#[path = "support/behavior_parity.rs"]
mod behavior_parity;

use behavior_parity::{
    json_contains_canonical_path, pinned_oracle_evidence, reported_child_path, sha256,
    verify_frozen_oracle, verify_oracle_at, ControlCommand, ControlRuntime, DisposableFixture,
    OracleExpectations, OwnedDir,
};
use serde_json::{json, Value};
use std::fs;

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

fn cleanup_result(fixture: &mut DisposableFixture, kind: &str) -> Value {
    match fixture.cleanup() {
        Ok(()) => json!({"fixture":kind,"success":true}),
        Err(error) => json!({"fixture":kind,"success":false,"error":error}),
    }
}

fn cleanup_owned(owner: &mut OwnedDir, kind: &str) -> Value {
    match owner.cleanup() {
        Ok(()) => json!({"fixture":kind,"success":true}),
        Err(error) => json!({"fixture":kind,"success":false,"error":error}),
    }
}

fn mini_oracle(
    name: &str,
    expectations: &OracleExpectations,
) -> (OwnedDir, std::path::PathBuf, String) {
    let owner = OwnedDir::new(&format!("soda-oracle-control-{name}"));
    let root = owner.path().join("oracle");
    fs::create_dir_all(root.join("dist/bundle")).expect("create miniature bundle directory");
    let license = b"mini license\n";
    let cli = b"mini cli\n";
    fs::write(root.join("LICENSE"), license).expect("write miniature license");
    fs::write(root.join("dist/bundle/cli.js"), cli).expect("write miniature entrypoint");
    let manifest = json!({
        "format": 1,
        "referenceCommit": expectations.reference_commit,
        "referenceVersion": expectations.reference_version,
        "entrypoint": expectations.entrypoint,
        "bundleFiles": expectations.bundle_files,
        "files": [
            {"path":"LICENSE","bytes":license.len(),"sha256":sha256(license)},
            {"path":"dist/bundle/cli.js","bytes":cli.len(),"sha256":sha256(cli)},
        ],
    });
    let manifest_bytes = serde_json::to_vec(&manifest).expect("serialize miniature manifest");
    let manifest_digest = sha256(&manifest_bytes);
    fs::write(root.join("manifest.json"), manifest_bytes).expect("write miniature manifest");
    (owner, root, manifest_digest)
}
