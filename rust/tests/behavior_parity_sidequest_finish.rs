#[path = "support/behavior_parity.rs"]
mod behavior_parity;

use behavior_parity::{
    json_contains_canonical_path, pinned_oracle_evidence, reported_child_path,
    verify_frozen_oracle, CommandRecord, ControlCommand, ControlRuntime, DisposableFixture,
    VerifiedOracle,
};
use git2::Repository;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

fn public(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    label: &'static str,
    args: &[&str],
    cwd: &Path,
    oracle: &VerifiedOracle,
) -> CommandRecord {
    let args = args
        .iter()
        .map(|value| (*value).to_owned())
        .collect::<Vec<_>>();
    let result = fixture.run_public_at(runtime, label, &args, cwd, oracle);
    println!("SIDEQUEST_FINISH_COMMAND {}", json!(result));
    result
}

fn control(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    command: ControlCommand,
    oracle: &VerifiedOracle,
) -> CommandRecord {
    let result = fixture.run(runtime, command, oracle);
    println!("SIDEQUEST_FINISH_COMMAND {}", json!(result));
    assert!(result.success, "finish setup control failed: {result:?}");
    result
}

fn normalize_commit_roles(value: &mut Value, fold: &str, tip: &str) {
    match value {
        Value::String(text) => {
            *text = text.replace(fold, "<fold>").replace(tip, "<child-tip>");
        }
        Value::Array(values) => {
            for value in values {
                normalize_commit_roles(value, fold, tip);
            }
        }
        Value::Object(values) => {
            for value in values.values_mut() {
                normalize_commit_roles(value, fold, tip);
            }
        }
        _ => {}
    }
}

struct FinishOutcome {
    protocol: Value,
    expected: Value,
}

fn finish_case(runtime: ControlRuntime, force: bool) -> FinishOutcome {
    let oracle = verify_frozen_oracle().expect("finish oracle seal before");
    let mut fixture = DisposableFixture::new(true);
    let version = control(&fixture, runtime, ControlCommand::Version, &oracle);
    let init = control(&fixture, runtime, ControlCommand::Init, &oracle);
    let start = control(&fixture, runtime, ControlCommand::SidequestStart, &oracle);
    let sidequests_root = fixture.home.join(".sd").join("sidequests");
    let child = reported_child_path(&start, &fixture.cwd, &sidequests_root);
    let check = if force {
        "sd-audit-check-must-not-run"
    } else {
        "off"
    };
    let profile = serde_json::to_vec(&json!({
        "version": 1,
        "grits": {"enabled": "false"},
        "sidequest": {"finishCheck": check},
    }))
    .expect("owned finish profile");
    fs::write(fixture.profile_path(), &profile).expect("write owned finish policy");
    let before = fixture.snapshot_origin();
    let base = before.refs["refs/heads/main"]
        .as_ref()
        .expect("seed main")
        .clone();
    fs::write(child.join("tracked.txt"), b"child-change\n").expect("write child pending content");
    let submit = public(
        &fixture,
        runtime,
        "submit child",
        &["submit", "-d", "audit child change"],
        &child,
        &oracle,
    );
    assert!(submit.success, "public child submit failed: {submit:?}");
    let repository = Repository::open(&fixture.cwd).expect("read origin after submit");
    let tip = repository
        .find_reference("refs/sd/streams/baseline-control")
        .expect("submitted Soda stream")
        .target()
        .expect("direct stream target");
    let child_repository = Repository::open(&child).expect("read submitted child");
    assert_eq!(
        child_repository.head().expect("child HEAD").target(),
        Some(tip)
    );
    let submitted = repository.find_commit(tip).expect("submitted commit");
    let submitted_tree = submitted.tree().expect("submitted tree");
    let submitted_file = submitted_tree
        .get_path(Path::new("tracked.txt"))
        .expect("submitted file");
    assert_eq!(
        repository
            .find_blob(submitted_file.id())
            .expect("submitted bytes")
            .content(),
        b"child-change\n"
    );
    let args = if force {
        vec!["sidequest", "finish", "baseline-control", "-f"]
    } else {
        vec!["sidequest", "finish", "baseline-control"]
    };
    let finish = public(&fixture, runtime, "finish child", &args, &child, &oracle);
    let after = fixture.snapshot_origin();
    let fold_oid = repository
        .find_reference("refs/heads/main")
        .expect("finished main ref")
        .target()
        .expect("finished main commit");
    let fold = repository.find_commit(fold_oid).expect("fold commit");
    let parents = fold
        .parent_ids()
        .map(|oid| oid.to_string())
        .collect::<Vec<_>>();
    let expected_parents = vec![base.clone(), tip.to_string()];
    let tree = fold.tree().expect("fold tree");
    let file = tree.get_path(Path::new("tracked.txt")).expect("fold file");
    let tree_bytes = repository
        .find_blob(file.id())
        .expect("fold bytes")
        .content()
        .to_vec();
    let registry: Value =
        serde_json::from_slice(&fs::read(fixture.registry_path()).expect("finish registry"))
            .expect("parse finish registry");
    let entry = &registry["sidequests"]["baseline-control"];
    let mut child_entries = fs::read_dir(&child)
        .expect("retained child husk")
        .map(|entry| {
            entry
                .expect("husk entry")
                .file_name()
                .into_string()
                .expect("UTF-8 husk path")
        })
        .collect::<Vec<_>>();
    child_entries.sort();
    let head_valid = after.head.symbolic_target.as_deref() == Some("refs/heads/main");
    let content_valid = fs::read(fixture.cwd.join("tracked.txt")).expect("finished origin bytes")
        == b"child-change\n"
        && tree_bytes == b"child-change\n";
    let cleanup_valid = child_entries == vec![".git"]
        && child.join(".git").is_file()
        && entry["state"] == "orphaned"
        && entry["mergedCommit"] == fold_oid.to_string()
        && json_contains_canonical_path(&registry, &fixture.cwd)
        && json_contains_canonical_path(&registry, &child);
    let profile_valid = fs::read(fixture.profile_path()).expect("preserved profile") == profile;
    let identities = json!({
        "submittedAuthor": submitted.author().name().expect("submitted author"),
        "submittedEmail": submitted.author().email().expect("submitted email"),
        "submittedCommitter": submitted.committer().name().expect("submitted committer"),
        "foldAuthor": fold.author().name().expect("fold author"),
        "foldEmail": fold.author().email().expect("fold email"),
        "foldCommitter": fold.committer().name().expect("fold committer"),
    });
    let envelope: Value = serde_json::from_str(&finish.stdout).expect("finish JSON");
    let mut protocol = envelope.get("data").expect("finish data").clone();
    let fold_text = fold_oid.to_string();
    normalize_commit_roles(&mut protocol, &fold_text, &tip.to_string());
    let expected = json!([{
        "status": "finished",
        "name": "baseline-control",
        "commit": "<fold>",
        "parents": [base, "<child-tip>"],
        "cleanup": "orphaned",
        "reason": null,
        "finishCheck": {"bypassed": force},
        "receipt": {
            "mergeCommit": "<fold>",
            "parents": [expected_parents[0], "<child-tip>"],
            "reviewCommands": [
                "sd diff -c <fold>",
                "sd vdiff -c <fold>",
                "sd sidequest inspect <fold>",
            ],
        },
    }]);
    drop(submitted_file);
    drop(submitted_tree);
    drop(submitted);
    drop(file);
    drop(tree);
    drop(fold);
    drop(child_repository);
    drop(repository);
    let cleanup = fixture.cleanup();
    let seal_after = verify_frozen_oracle().expect("finish oracle seal after");
    println!(
        "SIDEQUEST_FINISH_EVIDENCE {}",
        json!({
            "runtime": format!("{runtime:?}"), "force": force,
            "version": version, "init": init, "start": start, "submit": submit, "finish": finish,
            "before": before, "after": after, "registry": registry, "childEntries": child_entries,
            "fold": fold_text, "parents": parents, "identities": identities,
            "headValid": head_valid, "contentValid": content_valid, "cleanupValid": cleanup_valid,
            "profileValid": profile_valid, "fixtureCleanup": cleanup,
            "seal": pinned_oracle_evidence(&seal_after), "protocol": protocol, "expected": expected,
        })
    );
    assert!(finish.success, "finish operation failed: {finish:?}");
    assert_eq!(parents, expected_parents, "finish merge graph control");
    assert!(
        head_valid && content_valid,
        "G3 successful attached-origin guard"
    );
    assert!(
        cleanup_valid && profile_valid,
        "finish cleanup/profile controls"
    );
    assert!(cleanup.is_ok(), "finish owned fixture cleanup");
    FinishOutcome { protocol, expected }
}

fn compare_finish(force: bool, diagnostic: &str) {
    let reference = finish_case(ControlRuntime::Oracle, force);
    let candidate = finish_case(ControlRuntime::Native, force);
    assert_eq!(
        reference.protocol, reference.expected,
        "reference finish contract"
    );
    assert_eq!(
        candidate.expected, reference.expected,
        "deterministic fixture base"
    );
    assert_eq!(candidate.protocol, reference.protocol, "{diagnostic}");
}

#[test]
#[ignore = "explicit frozen-oracle protocol proof"]
fn sidequest_finish_ungated_json_matches_reference() {
    compare_finish(false, "SIDEQUEST_BEHAVIOR_G15_FINISH_UNGATED");
}

#[test]
#[ignore = "explicit frozen-oracle protocol proof"]
fn sidequest_finish_bypass_json_matches_reference() {
    compare_finish(true, "SIDEQUEST_BEHAVIOR_G15_FINISH_BYPASS");
}

#[test]
#[ignore = "explicit frozen-oracle attached-origin proof"]
fn sidequest_finish_preserves_attached_origin() {
    for runtime in [ControlRuntime::Oracle, ControlRuntime::Native] {
        for force in [false, true] {
            finish_case(runtime, force);
        }
    }
}

#[test]
#[ignore = "explicit frozen-oracle invocation cwd proof"]
fn sidequest_start_subdirectory_root_matches_reference() {
    let oracle = verify_frozen_oracle().expect("cwd oracle seal before");
    let mut outcomes = Vec::new();
    for runtime in [ControlRuntime::Oracle, ControlRuntime::Native] {
        let mut fixture = DisposableFixture::new(true);
        control(&fixture, runtime, ControlCommand::Version, &oracle);
        control(&fixture, runtime, ControlCommand::Init, &oracle);
        let nested = fixture.cwd.join("nested");
        fs::create_dir(&nested).expect("owned nested invocation");
        let root = fixture
            .cwd
            .parent()
            .expect("owned fixture root")
            .join("owned-root");
        let relative = Path::new("..").join("owned-root");
        let owned_root = fs::canonicalize(fixture.cwd.parent().expect("owned fixture root"))
            .expect("canonical owned fixture root");
        for possible_parent in [
            fs::canonicalize(nested.join("..")).expect("invocation-relative parent"),
            fs::canonicalize(fixture.cwd.join("..")).expect("repository-relative parent"),
        ] {
            assert!(
                possible_parent.starts_with(&owned_root),
                "root interpretation must be owned"
            );
        }
        let before = fixture.snapshot_origin();
        let start = public(
            &fixture,
            runtime,
            "start nested",
            &[
                "sidequest",
                "start",
                "baseline-control",
                "-s",
                "off",
                "-r",
                relative.to_str().expect("relative root"),
            ],
            &nested,
            &oracle,
        );
        let valid = if start.success {
            let envelope: Value = serde_json::from_str(&start.stdout).expect("cwd start envelope");
            let path = envelope["data"][0]["path"]
                .as_str()
                .expect("cwd reported child");
            let child = fs::canonicalize(path).expect("actual reported child");
            assert!(
                child.starts_with(&owned_root),
                "reported child must be owned"
            );
            let expected = fs::canonicalize(root.parent().expect("owned root parent"))
                .expect("canonical owned root parent")
                .join("owned-root")
                .join("baseline-control");
            let registry: Value =
                serde_json::from_slice(&fs::read(fixture.registry_path()).expect("cwd registry"))
                    .expect("parse cwd registry");
            let stored = &registry["sidequests"]["baseline-control"];
            child == expected
                && fs::canonicalize(stored["repoRoot"].as_str().expect("registered origin"))
                    .expect("origin canonical")
                    == fs::canonicalize(&fixture.cwd).expect("fixture origin canonical")
        } else {
            false
        };
        let after = fixture.snapshot_origin();
        let origin_valid = before.head == after.head
            && before.refs["refs/heads/main"] == after.refs["refs/heads/main"]
            && before.index == after.index
            && after.worktree["tracked.txt"].bytes() == Some(&b"second\n"[..]);
        let cleanup = fixture.cleanup();
        println!(
            "SIDEQUEST_FINISH_EVIDENCE {}",
            json!({
                "runtime": format!("{runtime:?}"), "case": "invocation-cwd", "start": start,
                "before": before, "after": after, "pathValid": valid, "originValid": origin_valid,
                "fixtureCleanup": cleanup,
            })
        );
        assert!(cleanup.is_ok(), "cwd owned fixture cleanup");
        outcomes.push(valid && origin_valid);
    }
    verify_frozen_oracle().expect("cwd oracle seal after");
    assert!(outcomes[0], "reference cwd/root positive control");
    assert!(outcomes[1], "SIDEQUEST_BEHAVIOR_G14_INVOCATION_CWD");
}
