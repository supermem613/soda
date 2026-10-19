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
#[ignore = "explicit frozen live-oracle calibration"]
fn baseline_frozen_oracle_fixture_controls_pass() {
    let seal_before = verify_frozen_oracle().expect("frozen oracle seal before calibration");
    let mut commands = Vec::new();
    let mut cleanup = Vec::new();
    let mut postconditions = Vec::new();

    for runtime in [ControlRuntime::Native, ControlRuntime::Oracle] {
        let mut fixture = DisposableFixture::new(false);
        let record = fixture.run(runtime, ControlCommand::Version, &seal_before);
        assert!(
            record.success,
            "{} -V failed: stdout={}\nstderr={}",
            record.runtime, record.stdout, record.stderr
        );
        let expected_version = match runtime {
            ControlRuntime::Native => "0.50.8",
            ControlRuntime::Oracle => "0.50.4",
        };
        assert!(
            record.stdout.contains(expected_version),
            "{} -V did not report {expected_version}: {}",
            record.runtime,
            record.stdout
        );
        commands.push(record);
        cleanup.push(cleanup_result(&mut fixture, "version"));
    }

    for runtime in [ControlRuntime::Native, ControlRuntime::Oracle] {
        let mut fixture = DisposableFixture::new(true);
        let record = fixture.run(runtime, ControlCommand::Init, &seal_before);
        assert!(
            record.success,
            "{} init failed: stdout={}\nstderr={}",
            record.runtime, record.stdout, record.stderr
        );
        commands.push(record);
        cleanup.push(cleanup_result(&mut fixture, "init"));
    }

    for runtime in [ControlRuntime::Native, ControlRuntime::Oracle] {
        let mut fixture = DisposableFixture::new(true);
        let init = fixture.run(runtime, ControlCommand::Init, &seal_before);
        assert!(
            init.success,
            "{} init before sidequest failed: stdout={}\nstderr={}",
            init.runtime, init.stdout, init.stderr
        );
        commands.push(init);
        let before = fixture.snapshot_origin();
        assert_eq!(
            before.head.symbolic_target.as_deref(),
            Some("refs/heads/main"),
            "origin HEAD must remain attached to main before sidequest"
        );
        assert!(
            before.refs.contains_key("refs/heads/main"),
            "origin main ref must exist before sidequest"
        );
        assert_eq!(
            before.worktree["tracked.txt"].bytes(),
            Some(&b"second\n"[..]),
            "origin worktree must contain the second committed file bytes"
        );

        let record = fixture.run(runtime, ControlCommand::SidequestStart, &seal_before);
        if !record.success {
            eprintln!(
                "BASELINE_SETUP_DIAGNOSTIC {}",
                json!({
                    "command": &record,
                    "originConfig": fs::read_to_string(fixture.cwd.join(".git").join("config"))
                        .expect("read owned origin config"),
                    "profile": fs::read_to_string(fixture.profile_path())
                        .expect("read owned profile"),
                    "globalConfig": fs::read_to_string(fixture.home.join("empty.gitconfig"))
                        .expect("read owned empty Git config")
                })
            );
        }
        assert!(
            record.success,
            "{} sidequest start failed: stdout={}\nstderr={}",
            record.runtime, record.stdout, record.stderr
        );
        let sidequests_root = fixture.home.join(".sd").join("sidequests");
        let child = reported_child_path(&record, &fixture.cwd, &sidequests_root);
        assert!(
            child
                .starts_with(fs::canonicalize(&sidequests_root).expect("canonical sidequest root")),
            "reported child must be below owned sidequests root: {}",
            child.display()
        );
        assert_ne!(
            child,
            fs::canonicalize(&sidequests_root).expect("canonical sidequest root"),
            "reported child cannot be the sidequests root itself"
        );

        let profile: Value = serde_json::from_slice(
            &fs::read(fixture.profile_path()).expect("read owned disabled-grits profile"),
        )
        .expect("owned profile is JSON");
        assert_eq!(profile["version"], 1);
        assert_eq!(profile["grits"]["enabled"], "false");
        let registry: Value = serde_json::from_slice(
            &fs::read(fixture.registry_path()).expect("read owned sidequest registry"),
        )
        .expect("owned sidequest registry is JSON");
        let canonical_origin = fs::canonicalize(&fixture.cwd).expect("canonical origin");
        assert!(
            json_contains_canonical_path(&registry, &canonical_origin),
            "registry does not contain the owned origin {}: {registry}",
            canonical_origin.display()
        );
        assert!(
            json_contains_canonical_path(&registry, &child),
            "registry does not contain the reported child {}: {registry}",
            child.display()
        );

        let after = fixture.snapshot_origin();
        assert_eq!(
            before.head, after.head,
            "origin HEAD changed after sidequest"
        );
        for (name, target) in &before.refs {
            assert_eq!(
                after.refs.get(name),
                Some(target),
                "existing origin ref changed: {name}"
            );
        }
        assert_eq!(
            before.index, after.index,
            "origin index changed after sidequest"
        );
        let tracked_worktree = |snapshot: &behavior_parity::OriginSnapshot| {
            snapshot
                .worktree
                .iter()
                .filter(|(path, _)| !path.starts_with(".sd/"))
                .map(|(path, state)| (path.clone(), state.clone()))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        assert_eq!(
            tracked_worktree(&before),
            tracked_worktree(&after),
            "origin working files changed after sidequest"
        );
        assert_eq!(
            before.profile, after.profile,
            "owned profile changed during sidequest start"
        );
        assert!(
            after.registry.present,
            "owned sidequest registry must be present after start"
        );
        assert_eq!(
            after.worktree["tracked.txt"].bytes(),
            Some(&b"second\n"[..]),
            "origin tracked.txt must remain the second newline-terminated version"
        );
        postconditions.push(json!({
            "runtime": record.runtime,
            "reportedChild": child,
            "origin": canonical_origin,
            "attachedHead": after.head,
            "mainRef": after.refs.get("refs/heads/main"),
            "trackedTxt": after.worktree.get("tracked.txt"),
            "profile": after.profile,
            "registry": after.registry,
            "originUnchanged": true,
        }));
        commands.push(record);
        cleanup.push(cleanup_result(&mut fixture, "sidequest"));
    }

    let seal_after = verify_frozen_oracle().expect("frozen oracle seal after calibration");
    assert_eq!(
        seal_before.manifest_sha256, seal_after.manifest_sha256,
        "oracle seal changed during calibration"
    );
    assert_eq!(seal_before.payload_files, seal_after.payload_files);
    assert_eq!(seal_before.bundle_files, seal_after.bundle_files);
    assert!(
        cleanup.iter().all(|result| result["success"] == true),
        "all disposable fixtures must clean up successfully: {cleanup:?}"
    );
    println!(
        "BASELINE_EVIDENCE {}",
        serde_json::to_string(&json!({
            "oracleSealBefore": pinned_oracle_evidence(&seal_before),
            "oracleSealAfter": pinned_oracle_evidence(&seal_after),
            "commands": commands,
            "postconditions": postconditions,
            "cleanup": cleanup,
        }))
        .expect("serialize baseline evidence")
    );
}

#[test]
#[ignore = "explicit frozen live-oracle calibration"]
fn baseline_frozen_oracle_verifier_rejects_missing_and_drift() {
    let expectations = OracleExpectations {
        reference_commit: "mini-reference".to_owned(),
        reference_version: "mini-version".to_owned(),
        entrypoint: "dist/bundle/cli.js".to_owned(),
        payload_files: 2,
        bundle_files: 1,
    };
    let mut evidence = Vec::new();
    let mut owned = Vec::new();

    let (mut missing_owner, missing_root, missing_digest) = mini_oracle("missing", &expectations);
    fs::remove_file(missing_root.join("LICENSE")).expect("remove miniature missing payload");
    let missing = verify_oracle_at(&missing_root, &missing_digest, &expectations)
        .expect_err("missing payload must be rejected");
    assert_eq!(missing.code, "BASELINE_SETUP_ORACLE_MISSING");
    evidence.push(json!({"case":"missing","diagnostic":missing.to_string()}));
    owned.push(cleanup_owned(&mut missing_owner, "missing"));

    let (mut drift_owner, drift_root, drift_digest) = mini_oracle("drift", &expectations);
    fs::write(drift_root.join("LICENSE"), b"changed license\n").expect("change miniature payload");
    let drift = verify_oracle_at(&drift_root, &drift_digest, &expectations)
        .expect_err("changed payload must be rejected");
    assert_eq!(drift.code, "BASELINE_SETUP_ORACLE_DRIFT");
    evidence.push(json!({"case":"drift","diagnostic":drift.to_string()}));
    owned.push(cleanup_owned(&mut drift_owner, "drift"));

    let (mut extra_owner, extra_root, extra_digest) = mini_oracle("extra", &expectations);
    fs::write(
        extra_root.join("dist/bundle/extra.js"),
        b"extra bundle file\n",
    )
    .expect("add miniature unexpected bundle payload");
    let extra = verify_oracle_at(&extra_root, &extra_digest, &expectations)
        .expect_err("extra payload must be rejected");
    assert_eq!(extra.code, "BASELINE_SETUP_ORACLE_INVENTORY");
    evidence.push(json!({"case":"extra","diagnostic":extra.to_string()}));
    owned.push(cleanup_owned(&mut extra_owner, "extra"));

    let (mut manifest_owner, manifest_root, manifest_digest) =
        mini_oracle("manifest", &expectations);
    fs::write(manifest_root.join("manifest.json"), b"{\"format\":1}\n")
        .expect("change miniature manifest");
    let manifest = verify_oracle_at(&manifest_root, &manifest_digest, &expectations)
        .expect_err("changed manifest digest must be rejected");
    assert_eq!(manifest.code, "BASELINE_SETUP_ORACLE_MANIFEST");
    evidence.push(json!({"case":"manifest","diagnostic":manifest.to_string()}));
    owned.push(cleanup_owned(&mut manifest_owner, "manifest"));

    assert!(
        owned.iter().all(|result| result["success"] == true),
        "all miniature verifier fixtures must clean up successfully: {owned:?}"
    );
    println!(
        "BASELINE_EVIDENCE {}",
        serde_json::to_string(&json!({
            "diagnostics": evidence,
            "cleanup": owned,
            "positiveControls": true,
        }))
        .expect("serialize verifier evidence")
    );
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
