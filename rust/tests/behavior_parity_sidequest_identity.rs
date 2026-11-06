#[path = "support/behavior_parity.rs"]
mod behavior_parity;

use behavior_parity::{
    json_contains_canonical_path, pinned_oracle_evidence, reported_child_path,
    verify_frozen_oracle, CommandRecord, ControlCommand, ControlRuntime, DisposableFixture,
    VerifiedOracle,
};
use git2::{Repository, Signature};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

#[derive(Clone, Copy, Debug)]
enum IdentitySource {
    Git,
    Profile,
    Workspace,
    Missing,
}

fn public(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    args: &[&str],
    cwd: &Path,
    oracle: &VerifiedOracle,
) -> CommandRecord {
    let result = fixture.run_public_at(
        runtime,
        "identity lifecycle",
        &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>(),
        cwd,
        oracle,
    );
    println!("SIDEQUEST_IDENTITY_COMMAND {}", json!(result));
    result
}

fn configure(fixture: &DisposableFixture, source: IdentitySource) -> (&'static str, &'static str) {
    let identity = match source {
        IdentitySource::Git | IdentitySource::Missing => {
            ("Marcus Markiewicz", "audit@example.invalid")
        }
        IdentitySource::Profile => ("Profile Author", "profile@example.invalid"),
        IdentitySource::Workspace => ("Workspace Author", "workspace@example.invalid"),
    };
    let profile = match source {
        IdentitySource::Git | IdentitySource::Missing => {
            json!({"version": 1, "grits": {"enabled": "false"}})
        }
        _ => json!({
            "version": 1, "grits": {"enabled": "false"},
            "user": {"name": "Profile Author", "email": "profile@example.invalid"},
        }),
    };
    fs::write(
        fixture.profile_path(),
        serde_json::to_vec(&profile).expect("identity profile JSON"),
    )
    .expect("owned identity profile");
    if matches!(source, IdentitySource::Workspace) {
        fs::write(
            fixture.cwd.join(".sd").join("config.json"),
            serde_json::to_vec(&json!({
                "version": 1,
                "user": {"name": identity.0, "email": identity.1},
            }))
            .expect("workspace identity JSON"),
        )
        .expect("owned workspace identity");
    }
    identity
}

fn advance_origin(fixture: &DisposableFixture) -> git2::Oid {
    let repository = Repository::open(&fixture.cwd).expect("owned origin repository");
    let parent = repository
        .head()
        .expect("origin HEAD")
        .peel_to_commit()
        .expect("origin commit");
    fs::write(fixture.cwd.join("origin.txt"), b"origin-change\n").expect("owned origin edit");
    let mut index = repository.index().expect("origin index");
    index
        .add_path(Path::new("origin.txt"))
        .expect("origin staged path");
    index.write().expect("write origin index");
    let tree_id = index.write_tree().expect("origin tree");
    let tree = repository.find_tree(tree_id).expect("origin tree object");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &git2::Time::new(1_700_000_002, 0),
    )
    .expect("deterministic origin signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "advance origin",
            &tree,
            &[&parent],
        )
        .expect("seed independent origin advancement")
}

fn signatures(commit: &git2::Commit<'_>) -> Value {
    json!({
        "authorName": commit.author().name().expect("author name"),
        "authorEmail": commit.author().email().expect("author email"),
        "committerName": commit.committer().name().expect("committer name"),
        "committerEmail": commit.committer().email().expect("committer email"),
    })
}

fn identity_case(
    runtime: ControlRuntime,
    source: IdentitySource,
    refresh: bool,
    invalid: bool,
) -> (bool, Value) {
    let oracle = verify_frozen_oracle().expect("identity oracle before");
    let mut fixture = DisposableFixture::new(true);
    let version = fixture.run(runtime, ControlCommand::Version, &oracle);
    assert!(version.success, "G9_SETUP_VERSION: {version:?}");
    let init = fixture.run(runtime, ControlCommand::Init, &oracle);
    assert!(init.success, "G9_SETUP_INIT: {init:?}");
    let expected_identity = configure(&fixture, source);
    let start = fixture.run(runtime, ControlCommand::SidequestStart, &oracle);
    assert!(start.success, "G9_SETUP_START: {start:?}");
    let child = reported_child_path(
        &start,
        &fixture.cwd,
        &fixture.home.join(".sd").join("sidequests"),
    );
    fs::write(child.join("child.txt"), b"child-change\n").expect("owned child edit");
    let submit = public(
        &fixture,
        runtime,
        &["submit", "-d", "identity child change"],
        &child,
        &oracle,
    );
    assert!(submit.success, "G9_SETUP_SUBMIT: {submit:?}");
    let repository = Repository::open(&fixture.cwd).expect("origin evidence");
    let submitted = repository
        .find_reference("refs/sd/streams/baseline-control")
        .expect("submitted stream")
        .target()
        .expect("submitted stream commit");
    let child_repository = Repository::open(&child).expect("child evidence");
    assert_eq!(
        child_repository
            .head()
            .expect("submitted child HEAD")
            .target(),
        Some(submitted)
    );
    let origin = if refresh {
        advance_origin(&fixture)
    } else {
        repository
            .head()
            .expect("origin HEAD")
            .target()
            .expect("origin commit")
    };
    if invalid {
        fs::write(
            fixture.profile_path(),
            serde_json::to_vec(&json!({
                "version": 1, "grits": {"enabled": "false"},
                "user": {"name": "", "email": "invalid-control@example.invalid"},
            }))
            .expect("invalid owned identity JSON"),
        )
        .expect("owned invalid identity");
    }
    if matches!(source, IdentitySource::Missing) {
        let mut config = repository.config().expect("owned identity config");
        config.remove("user.name").expect("remove owned user name");
        config
            .remove("user.email")
            .expect("remove owned user email");
        fs::write(
            fixture.profile_path(),
            serde_json::to_vec(&json!({"version": 1, "grits": {"enabled": "false"}}))
                .expect("missing identity profile JSON"),
        )
        .expect("clear imported owned profile identity");
        let workspace_path = fixture.cwd.join(".sd").join("config.json");
        if workspace_path.is_file() {
            let mut workspace: Value =
                serde_json::from_slice(&fs::read(&workspace_path).expect("owned workspace config"))
                    .expect("workspace config JSON");
            workspace
                .as_object_mut()
                .expect("workspace config object")
                .remove("user");
            fs::write(
                &workspace_path,
                serde_json::to_vec(&workspace).expect("missing workspace identity JSON"),
            )
            .expect("clear imported owned workspace identity");
        }
    }
    let before = fixture.snapshot_origin();
    assert_eq!(
        before.worktree["tracked.txt"].bytes(),
        Some(&b"second\n"[..]),
        "G9_SETUP_SEED_CONTENT"
    );
    let registry: Value = serde_json::from_slice(
        &fs::read(fixture.registry_path()).expect("owned identity registry"),
    )
    .expect("identity registry JSON");
    assert!(
        json_contains_canonical_path(&registry, &fixture.cwd)
            && json_contains_canonical_path(&registry, &child),
        "G9_SETUP_REGISTERED_PATHS"
    );
    let command = if refresh {
        vec!["sidequest", "refresh", "baseline-control"]
    } else {
        vec!["sidequest", "finish", "baseline-control", "-f"]
    };
    let result = public(&fixture, runtime, &command, &child, &oracle);
    let after = fixture.snapshot_origin();
    let child_head = child_repository
        .head()
        .expect("child HEAD after lifecycle")
        .target();
    let (valid, observed) = if invalid {
        (
            !result.success && before == after && child_head == Some(submitted),
            json!({"refused": !result.success, "originPreserved": before == after, "childHead": child_head.map(|oid| oid.to_string())}),
        )
    } else if result.success {
        let tip = if refresh {
            repository
                .find_reference("refs/sd/streams/baseline-control")
                .expect("refreshed stream")
                .target()
                .expect("refreshed tip")
        } else {
            repository
                .find_reference("refs/heads/main")
                .expect("finished origin ref")
                .target()
                .expect("fold tip")
        };
        let commit = repository
            .find_commit(tip)
            .expect("generated lifecycle commit");
        let observed = signatures(&commit);
        let expected = json!({
            "authorName": expected_identity.0, "authorEmail": expected_identity.1,
            "committerName": expected_identity.0, "committerEmail": expected_identity.1,
        });
        let parents = commit.parent_ids().collect::<Vec<_>>();
        let expected_parents = if refresh {
            vec![submitted, origin]
        } else {
            vec![origin, submitted]
        };
        assert_eq!(parents, expected_parents, "G9_SETUP_GENERATED_GRAPH");
        assert_eq!(
            after.head.symbolic_target.as_deref(),
            Some("refs/heads/main"),
            "G3 attached origin"
        );
        (
            matches!(source, IdentitySource::Missing) || observed == expected,
            observed,
        )
    } else if matches!(source, IdentitySource::Missing) {
        (
            before == after && child_head == Some(submitted),
            json!({"refused": true}),
        )
    } else {
        panic!("G9_SETUP_LIFECYCLE: {result:?}");
    };
    drop(child_repository);
    drop(repository);
    let cleanup = fixture.cleanup();
    println!(
        "SIDEQUEST_IDENTITY_EVIDENCE {}",
        json!({
            "runtime": format!("{runtime:?}"), "source": format!("{source:?}"),
            "refresh": refresh, "invalid": invalid, "observed": observed, "valid": valid,
            "before": before, "after": after, "fixtureCleanup": cleanup,
            "version": version, "oracle": pinned_oracle_evidence(&oracle),
        })
    );
    assert!(cleanup.is_ok(), "owned identity fixture cleanup");
    verify_frozen_oracle().expect("identity oracle after");
    (valid, observed)
}

fn compare_identity(refresh: bool, diagnostic: &str) {
    let mut native_valid = true;
    for source in [
        IdentitySource::Git,
        IdentitySource::Profile,
        IdentitySource::Workspace,
    ] {
        assert!(
            identity_case(ControlRuntime::Oracle, source, refresh, false).0,
            "G9_SETUP_REFERENCE_IDENTITY"
        );
        native_valid &= identity_case(ControlRuntime::Native, source, refresh, false).0;
    }
    assert!(native_valid, "{diagnostic}");
}

#[test]
#[ignore = "explicit frozen-oracle identity proof"]
fn sidequest_fold_identity_matches_reference() {
    compare_identity(false, "SIDEQUEST_BEHAVIOR_G9_FOLD_IDENTITY");
}

#[test]
#[ignore = "explicit frozen-oracle identity proof"]
fn sidequest_refresh_identity_matches_reference() {
    compare_identity(true, "SIDEQUEST_BEHAVIOR_G9_REFRESH_IDENTITY");
}

#[test]
#[ignore = "explicit frozen-oracle identity proof"]
fn sidequest_invalid_identity_refusal_preserves_state() {
    let mut native_valid = true;
    for refresh in [false, true] {
        assert!(
            identity_case(ControlRuntime::Oracle, IdentitySource::Git, refresh, true).0,
            "G9_SETUP_REFERENCE_REFUSAL"
        );
        native_valid &= identity_case(ControlRuntime::Native, IdentitySource::Git, refresh, true).0;
    }
    assert!(native_valid, "SIDEQUEST_BEHAVIOR_G9_INVALID_IDENTITY");
}

#[test]
#[ignore = "explicit frozen-oracle identity proof"]
fn sidequest_missing_identity_behavior_matches_reference() {
    let mut native_valid = true;
    for refresh in [false, true] {
        let reference = identity_case(
            ControlRuntime::Oracle,
            IdentitySource::Missing,
            refresh,
            false,
        );
        let native = identity_case(
            ControlRuntime::Native,
            IdentitySource::Missing,
            refresh,
            false,
        );
        assert!(reference.0, "G9_SETUP_REFERENCE_MISSING_IDENTITY");
        native_valid &= native.0 && native.1 == reference.1;
    }
    assert!(native_valid, "SIDEQUEST_BEHAVIOR_G9_MISSING_IDENTITY");
}

#[derive(Clone, Copy, Debug)]
enum GitIdentityPolicy {
    BlankName,
    BlankEmail,
    ConfigOnly,
}

fn reference_refresh_transaction_valid(
    before: &behavior_parity::OriginSnapshot,
    after: &behavior_parity::OriginSnapshot,
    repository: &Repository,
    submitted: git2::Oid,
    origin: git2::Oid,
) -> bool {
    let read = |snapshot: &behavior_parity::OriginSnapshot, path: &str| {
        serde_json::from_slice::<Value>(
            snapshot
                .worktree
                .get(path)
                .expect("transaction document")
                .bytes()
                .expect("transaction bytes"),
        )
        .expect("transaction JSON")
    };
    let mut previous = read(before, ".sd/worktrees/baseline-control/state.json");
    let mut state = read(after, ".sd/worktrees/baseline-control/state.json");
    let previous_time = previous
        .as_object_mut()
        .expect("previous state")
        .remove("lastReconcileAt")
        .expect("previous reconcile time");
    let state_time = state
        .as_object_mut()
        .expect("state")
        .remove("lastReconcileAt")
        .expect("reconcile time");
    let state_valid = previous == state
        && state["lastKnownHEAD"] == submitted.to_string()
        && state_time
            .as_str()
            .zip(previous_time.as_str())
            .is_some_and(|(now, old)| now >= old);
    let conflicts = read(after, ".sd/worktrees/baseline-control/conflicts.json");
    let mut transaction = read(
        after,
        ".sd/worktrees/baseline-control/merge-transaction.json",
    );
    let fields = transaction.as_object_mut().expect("merge transaction");
    let id = fields.remove("id").expect("transaction id");
    let created_at = fields.remove("createdAt").expect("transaction time");
    let partial_tree = fields.remove("partialTree").expect("partial tree");
    let tree = repository
        .find_tree(
            git2::Oid::from_str(partial_tree.as_str().expect("tree id")).expect("partial tree oid"),
        )
        .expect("partial tree object");
    let content_valid = [
        ("tracked.txt", &b"second\n"[..]),
        ("child.txt", &b"identity-policy-child\n"[..]),
        ("origin.txt", &b"origin-change\n"[..]),
    ]
    .into_iter()
    .all(|(path, expected)| {
        tree.get_path(Path::new(path)).is_ok_and(|entry| {
            repository
                .find_blob(entry.id())
                .is_ok_and(|blob| blob.content() == expected)
        })
    });
    state_valid
        && content_valid
        && conflicts == json!({"version": 3, "conflicts": []})
        && uuid::Uuid::parse_str(id.as_str().expect("transaction id string")).is_ok()
        && created_at
            .as_str()
            .is_some_and(|time| time.contains('T') && time.ends_with('Z'))
        && transaction
            == json!({
                "version": 2,
                "base": repository.merge_base(submitted, origin).expect("merge base").to_string(),
                "currentCommit": submitted.to_string(), "incomingCommit": origin.to_string(),
                "origin": "sidequest-refresh", "targetRef": "refs/sd/streams/baseline-control",
                "sidequest": {"name": "baseline-control", "stream": "baseline-control"},
                "conflictPaths": [],
            })
}

fn git_identity_policy_case(
    runtime: ControlRuntime,
    policy: GitIdentityPolicy,
    refresh: bool,
) -> (bool, Value) {
    let oracle = verify_frozen_oracle().expect("policy oracle before");
    let mut fixture = DisposableFixture::new(true);
    let version = fixture.run(runtime, ControlCommand::Version, &oracle);
    assert!(version.success, "G9_POLICY_SETUP_VERSION: {version:?}");
    let init = fixture.run(runtime, ControlCommand::Init, &oracle);
    assert!(init.success, "G9_POLICY_SETUP_INIT: {init:?}");
    configure(&fixture, IdentitySource::Git);
    let start = fixture.run(runtime, ControlCommand::SidequestStart, &oracle);
    assert!(start.success, "G9_POLICY_SETUP_START: {start:?}");
    let child = reported_child_path(
        &start,
        &fixture.cwd,
        &fixture.home.join(".sd").join("sidequests"),
    );
    fs::write(child.join("child.txt"), b"identity-policy-child\n").expect("owned policy edit");
    let submit = public(
        &fixture,
        runtime,
        &["submit", "-d", "identity policy child"],
        &child,
        &oracle,
    );
    assert!(submit.success, "G9_POLICY_SETUP_SUBMIT: {submit:?}");
    let repository = Repository::open(&fixture.cwd).expect("policy origin");
    let stream_tip = || {
        repository
            .find_reference("refs/sd/streams/baseline-control")
            .expect("policy stream")
            .target()
            .expect("policy stream tip")
    };
    let submitted = stream_tip();
    let child_repository = Repository::open(&child).expect("policy child");
    assert_eq!(
        child_repository.head().expect("policy child HEAD").target(),
        Some(submitted),
        "G9_POLICY_SETUP_CHILD_GRAPH"
    );
    let origin = if refresh {
        advance_origin(&fixture)
    } else {
        repository
            .head()
            .expect("policy origin HEAD")
            .target()
            .expect("origin tip")
    };
    fs::write(
        fixture.profile_path(),
        serde_json::to_vec(&json!({"version": 1, "grits": {"enabled": "false"}}))
            .expect("policy profile JSON"),
    )
    .expect("clear owned profile identity");
    let workspace_path = fixture.cwd.join(".sd").join("config.json");
    if workspace_path.is_file() {
        let mut workspace: Value =
            serde_json::from_slice(&fs::read(&workspace_path).expect("policy workspace"))
                .expect("policy workspace JSON");
        workspace
            .as_object_mut()
            .expect("workspace object")
            .remove("user");
        fs::write(
            &workspace_path,
            serde_json::to_vec(&workspace).expect("workspace JSON"),
        )
        .expect("clear owned workspace identity");
    }
    let mut config = repository.config().expect("policy Git configuration");
    match policy {
        GitIdentityPolicy::BlankName => config.set_str("user.name", "").expect("blank Git name"),
        GitIdentityPolicy::BlankEmail => config.set_str("user.email", "").expect("blank Git email"),
        GitIdentityPolicy::ConfigOnly => {
            config.remove("user.name").expect("remove owned name");
            config.remove("user.email").expect("remove owned email");
            config
                .set_bool("user.useConfigOnly", true)
                .expect("Git config-only policy");
        }
    }
    drop(config);
    let before = fixture.snapshot_origin();
    let journal_path = fixture
        .cwd
        .join(".sd")
        .join("journal")
        .join("0000000001.ndjson");
    let reference_journal = if matches!(runtime, ControlRuntime::Oracle) {
        Some(fs::read(&journal_path).expect("reference diagnostic journal before"))
    } else {
        None
    };
    let command = if refresh {
        vec!["sidequest", "refresh", "baseline-control"]
    } else {
        vec!["sidequest", "finish", "baseline-control", "-f"]
    };
    let result = public(&fixture, runtime, &command, &child, &oracle);
    let after = fixture.snapshot_origin();
    let child_head = child_repository
        .head()
        .expect("policy child result HEAD")
        .target();
    let (valid, observed) = if result.success {
        let tip = if refresh {
            stream_tip()
        } else {
            repository
                .find_reference("refs/heads/main")
                .expect("fold ref")
                .target()
                .expect("fold tip")
        };
        let commit = repository
            .find_commit(tip)
            .expect("policy lifecycle commit");
        let expected_parents = if refresh {
            vec![submitted, origin]
        } else {
            vec![origin, submitted]
        };
        let graph_valid = commit.parent_ids().collect::<Vec<_>>() == expected_parents;
        (
            graph_valid && after.head.symbolic_target.as_deref() == Some("refs/heads/main"),
            json!({"success": true, "identity": signatures(&commit)}),
        )
    } else {
        let mut protected_before = before.clone();
        let mut protected_after = after.clone();
        protected_before
            .worktree
            .remove(".sd/journal/0000000001.ndjson");
        protected_after
            .worktree
            .remove(".sd/journal/0000000001.ndjson");
        let journal_valid = reference_journal.as_ref().is_none_or(|previous| {
            let bytes = fs::read(&journal_path).expect("reference diagnostic journal after");
            bytes.starts_with(previous)
                && std::str::from_utf8(&bytes)
                    .expect("reference journal UTF-8")
                    .lines()
                    .all(|line| serde_json::from_str::<Value>(line).is_ok())
        });
        let transaction_valid = if matches!(runtime, ControlRuntime::Oracle) && refresh {
            let valid = reference_refresh_transaction_valid(
                &before,
                &after,
                &repository,
                submitted,
                origin,
            );
            if valid {
                for path in [
                    ".sd/worktrees/baseline-control/state.json",
                    ".sd/worktrees/baseline-control/conflicts.json",
                    ".sd/worktrees/baseline-control/merge-transaction.json",
                ] {
                    protected_before.worktree.remove(path);
                    protected_after.worktree.remove(path);
                }
            }
            valid
        } else {
            true
        };
        let preserved = protected_before == protected_after
            && child_head == Some(submitted)
            && stream_tip() == submitted
            && journal_valid
            && transaction_valid;
        (
            preserved,
            json!({"success": false, "statePreserved": preserved, "journalValid": journal_valid}),
        )
    };
    drop(child_repository);
    drop(repository);
    let cleanup = fixture.cleanup();
    println!(
        "GIT_IDENTITY_POLICY_EVIDENCE {}",
        json!({
            "runtime": format!("{runtime:?}"), "policy": format!("{policy:?}"),
            "refresh": refresh, "valid": valid, "observed": observed,
            "before": before, "after": after, "fixtureCleanup": cleanup,
            "version": version, "oracle": pinned_oracle_evidence(&oracle),
            "submitted": submitted.to_string(), "origin": origin.to_string(),
            "transactionState": ([
                ".sd/worktrees/baseline-control/state.json",
                ".sd/worktrees/baseline-control/conflicts.json",
                ".sd/worktrees/baseline-control/merge-transaction.json",
            ].map(|path| json!({
                "path": path,
                "before": before.worktree.get(path).and_then(|file| file.bytes())
                    .map(|bytes| serde_json::from_slice::<Value>(bytes).expect("before transaction JSON")),
                "after": after.worktree.get(path).and_then(|file| file.bytes())
                    .map(|bytes| serde_json::from_slice::<Value>(bytes).expect("after transaction JSON")),
            }))),
        })
    );
    assert!(cleanup.is_ok(), "owned policy fixture cleanup");
    verify_frozen_oracle().expect("policy oracle after");
    (valid, observed)
}

fn compare_git_identity_policy(policy: GitIdentityPolicy) {
    let mut matches = true;
    for refresh in [false, true] {
        let reference = git_identity_policy_case(ControlRuntime::Oracle, policy, refresh);
        let native = git_identity_policy_case(ControlRuntime::Native, policy, refresh);
        assert!(reference.0, "G9_POLICY_SETUP_REFERENCE_STATE: {policy:?}");
        matches &= native.0 && native.1 == reference.1;
    }
    assert!(matches, "SIDEQUEST_BEHAVIOR_G9_GIT_POLICY: {policy:?}");
}

#[test]
#[ignore = "explicit frozen-oracle identity policy proof"]
fn git_identity_policy_blank_name_matches_reference() {
    compare_git_identity_policy(GitIdentityPolicy::BlankName);
}

#[test]
#[ignore = "explicit frozen-oracle identity policy proof"]
fn git_identity_policy_blank_email_matches_reference() {
    compare_git_identity_policy(GitIdentityPolicy::BlankEmail);
}

#[test]
#[ignore = "explicit frozen-oracle identity policy proof"]
fn git_identity_policy_config_only_matches_reference() {
    compare_git_identity_policy(GitIdentityPolicy::ConfigOnly);
}

fn advance_conflicting_origin(fixture: &DisposableFixture) -> git2::Oid {
    advance_origin(fixture);
    let repository = Repository::open(&fixture.cwd).expect("owned conflicting origin");
    let parent = repository
        .head()
        .expect("conflicting origin HEAD")
        .peel_to_commit()
        .expect("conflicting origin parent");
    fs::write(fixture.cwd.join("tracked.txt"), b"origin-conflict\n")
        .expect("owned conflicting origin edit");
    let mut index = repository.index().expect("conflicting origin index");
    index
        .add_path(Path::new("tracked.txt"))
        .expect("stage conflicting origin");
    index.write().expect("write conflicting origin index");
    let tree_id = index.write_tree().expect("conflicting origin tree");
    let tree = repository
        .find_tree(tree_id)
        .expect("conflicting tree object");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &git2::Time::new(1_700_000_003, 0),
    )
    .expect("deterministic conflicting origin signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "conflicting origin change",
            &tree,
            &[&parent],
        )
        .expect("seed conflicting origin")
}

fn continuation_identity_case(runtime: ControlRuntime, source: IdentitySource) -> bool {
    let oracle = verify_frozen_oracle().expect("continuation oracle before");
    let mut fixture = DisposableFixture::new(true);
    let version = fixture.run(runtime, ControlCommand::Version, &oracle);
    assert!(
        version.success,
        "G9_CONTINUATION_SETUP_VERSION: {version:?}"
    );
    let init = fixture.run(runtime, ControlCommand::Init, &oracle);
    assert!(init.success, "G9_CONTINUATION_SETUP_INIT: {init:?}");
    let expected_identity = configure(&fixture, source);
    let start = fixture.run(runtime, ControlCommand::SidequestStart, &oracle);
    assert!(start.success, "G9_CONTINUATION_SETUP_START: {start:?}");
    let child = reported_child_path(
        &start,
        &fixture.cwd,
        &fixture.home.join(".sd").join("sidequests"),
    );
    fs::write(child.join("tracked.txt"), b"child-conflict\n").expect("owned child conflict");
    fs::write(child.join("child.txt"), b"continuation-child\n").expect("owned child content");
    let submit = public(
        &fixture,
        runtime,
        &["submit", "-d", "conflicting identity child"],
        &child,
        &oracle,
    );
    assert!(submit.success, "G9_CONTINUATION_SETUP_SUBMIT: {submit:?}");
    let repository = Repository::open(&fixture.cwd).expect("continuation origin");
    let stream_ref = "refs/sd/streams/baseline-control";
    let submitted = repository
        .find_reference(stream_ref)
        .expect("continuation submitted stream")
        .target()
        .expect("continuation submitted commit");
    let origin = advance_conflicting_origin(&fixture);
    let before = fixture.snapshot_origin();
    let registry_before: Value = serde_json::from_slice(
        before
            .registry
            .bytes()
            .expect("continuation registry bytes"),
    )
    .expect("continuation registry before");
    let refresh = public(
        &fixture,
        runtime,
        &["sidequest", "refresh", "baseline-control"],
        &child,
        &oracle,
    );
    assert!(
        refresh.success,
        "G9_CONTINUATION_SETUP_REFRESH: {refresh:?}"
    );
    let refresh_json: Value =
        serde_json::from_str(&refresh.stdout).expect("continuation refresh JSON");
    let refresh_records = match &refresh_json["data"] {
        Value::Array(records) => records.as_slice(),
        record @ Value::Object(_) => std::slice::from_ref(record),
        other => panic!("G9_CONTINUATION_SETUP_REFRESH_DATA: {other}"),
    };
    assert!(
        refresh_records
            .iter()
            .any(|record| record["status"] == "conflicted"
                && record["conflicts"]
                    .as_array()
                    .is_some_and(|conflicts| conflicts
                        .iter()
                        .any(|conflict| conflict == "tracked.txt"
                            || conflict["path"] == "tracked.txt"))),
        "G9_CONTINUATION_SETUP_CONFLICT: {refresh_json}"
    );
    fs::write(child.join("tracked.txt"), b"resolved-conflict\n").expect("owned resolution");
    let resolve = public(
        &fixture,
        runtime,
        &["resolve", "tracked.txt"],
        &child,
        &oracle,
    );
    assert!(
        resolve.success,
        "G9_CONTINUATION_SETUP_RESOLVE: {resolve:?}"
    );
    let result = public(&fixture, runtime, &["continue"], &child, &oracle);
    assert!(result.success, "G9_CONTINUATION_SETUP_CONTINUE: {result:?}");
    let tip = repository
        .find_reference(stream_ref)
        .expect("continued stream")
        .target()
        .expect("continued stream commit");
    let commit = repository
        .find_commit(tip)
        .expect("continued commit object");
    let observed = signatures(&commit);
    let expected = json!({
        "authorName": expected_identity.0, "authorEmail": expected_identity.1,
        "committerName": expected_identity.0, "committerEmail": expected_identity.1,
    });
    assert_eq!(
        commit.parent_ids().collect::<Vec<_>>(),
        vec![submitted, origin],
        "G9_CONTINUATION_GRAPH"
    );
    for (path, bytes) in [
        ("tracked.txt", &b"resolved-conflict\n"[..]),
        ("child.txt", &b"continuation-child\n"[..]),
        ("origin.txt", &b"origin-change\n"[..]),
    ] {
        let entry = commit
            .tree()
            .expect("continued tree")
            .get_path(Path::new(path))
            .expect("continued tree path");
        assert_eq!(
            repository
                .find_blob(entry.id())
                .expect("continued blob")
                .content(),
            bytes,
            "G9_CONTINUATION_CONTENT: {path}"
        );
        assert_eq!(
            fs::read(child.join(path)).expect("continued child bytes"),
            bytes
        );
    }
    let child_repository = Repository::open(&child).expect("continued child repository");
    assert!(child_repository.head_detached().expect("child attachment"));
    assert_eq!(
        child_repository
            .head()
            .expect("continued child HEAD")
            .target(),
        Some(tip)
    );
    let after = fixture.snapshot_origin();
    assert_eq!(after.head, before.head, "G9_CONTINUATION_ORIGIN_HEAD");
    assert_eq!(
        after.head.symbolic_target.as_deref(),
        Some("refs/heads/main")
    );
    assert_eq!(after.index, before.index, "G9_CONTINUATION_ORIGIN_INDEX");
    assert_eq!(after.profile, before.profile, "G9_CONTINUATION_PROFILE");
    let mut expected_refs = before.refs.clone();
    expected_refs.insert(stream_ref.to_owned(), Some(tip.to_string()));
    assert_eq!(after.refs, expected_refs, "G9_CONTINUATION_OTHER_REFS");
    for path in ["tracked.txt", "origin.txt"] {
        assert_eq!(
            after.worktree[path], before.worktree[path],
            "G9_CONTINUATION_ORIGIN_BYTES"
        );
    }
    let mut expected_registry = registry_before;
    expected_registry["sidequests"]["baseline-control"]["baseSha"] = json!(origin.to_string());
    let registry_after: Value =
        serde_json::from_slice(after.registry.bytes().expect("continued registry bytes"))
            .expect("continuation registry after");
    assert_eq!(
        registry_after, expected_registry,
        "G9_CONTINUATION_REGISTRY"
    );
    let valid = observed == expected;
    drop(commit);
    drop(child_repository);
    drop(repository);
    let cleanup = fixture.cleanup();
    println!(
        "SIDEQUEST_CONTINUATION_IDENTITY_EVIDENCE {}",
        json!({
            "runtime": format!("{runtime:?}"), "source": format!("{source:?}"),
            "observed": observed, "expected": expected, "valid": valid,
            "before": before, "after": after, "version": version,
            "fixtureCleanup": cleanup, "oracle": pinned_oracle_evidence(&oracle),
        })
    );
    assert!(cleanup.is_ok(), "owned continuation fixture cleanup");
    verify_frozen_oracle().expect("continuation oracle after");
    valid
}

#[test]
#[ignore = "explicit frozen-oracle continuation identity proof"]
fn sidequest_conflicted_refresh_continuation_identity_matches_reference() {
    let mut native_valid = true;
    for source in [
        IdentitySource::Git,
        IdentitySource::Profile,
        IdentitySource::Workspace,
    ] {
        assert!(
            continuation_identity_case(ControlRuntime::Oracle, source),
            "G9_CONTINUATION_REFERENCE_IDENTITY"
        );
        native_valid &= continuation_identity_case(ControlRuntime::Native, source);
    }
    assert!(native_valid, "SIDEQUEST_BEHAVIOR_G9_CONTINUATION_IDENTITY");
}
