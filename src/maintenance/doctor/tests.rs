use super::*;
use crate::test_support::Required;
use git2::{Repository, Signature};
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

#[test]
fn repository_owner_rejection_reports_scoped_trust_recovery_action() {
    // Recorded native error: POR root-cause-soda-repository-owner-discovery.
    let error =
        crate::git_engine::GitRepositoryError::Discover(crate::git_engine::GitErrorDetails {
            code: "Owner".to_owned(),
            message: "repository path 'C:/Users/marcusm/repos/eidos' is not owned by current user"
                .to_owned(),
        });
    let check = repository_error_check("sidequest-integrity", error);
    let action = check.records[0]["action"]
        .as_str()
        .required("doctor recovery action");
    let recovery = "If you trust this repository, add 'C:/Users/marcusm/repos/eidos' to safe.directory in your global Git configuration";

    assert!(
        action.contains(recovery),
        "doctor action must explain explicit, repository-scoped trust recovery: {action}"
    );
}

static NEXT_TEST_REPO: AtomicU64 = AtomicU64::new(0);

fn test_repo(label: &str) -> PathBuf {
    let id = NEXT_TEST_REPO.fetch_add(1, Ordering::Relaxed);
    let root =
        std::env::temp_dir().join(format!("soda-doctor-{label}-{}-{id}", std::process::id()));
    if root.exists() {
        fs::remove_dir_all(&root).required("remove prior doctor test repository");
    }
    fs::create_dir_all(&root).required("create doctor test repository");
    let repository = Repository::init(&root).required("initialize doctor test repository");
    fs::write(root.join("file.txt"), b"base\n").required("write doctor test file");
    let mut index = repository.index().required("read doctor test index");
    index
        .add_path(Path::new("file.txt"))
        .required("stage doctor test file");
    let tree_id = index.write_tree().required("write doctor test tree");
    index.write().required("persist doctor test index");
    let tree = repository
        .find_tree(tree_id)
        .required("find doctor test tree");
    let signature =
        Signature::now("Soda Doctor Test", "doctor@example.invalid").required("doctor signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "doctor test root",
            &tree,
            &[],
        )
        .required("create doctor test commit");
    root
}

fn initialize_test_workspace(root: &Path) {
    workspace_init::initialize(root, timestamp()).required("initialize doctor workspace");
    interlock::install_git_interlock(root).required("install doctor test interlock");
    let exclude = root.join(".git").join("info").join("exclude");
    let mut contents = fs::read_to_string(&exclude).required("read doctor test exclude");
    if !contents.lines().any(|line| line.trim() == "/.sd/") {
        if !contents.is_empty() && !contents.ends_with('\n') {
            contents.push('\n');
        }
        contents.push_str("/.sd/\n");
        fs::write(exclude, contents).required("write doctor test exclude");
    }
}

fn initialized_worktree_ledger_test(label: &str) -> (PathBuf, PathBuf) {
    let root = test_repo(label);
    initialize_test_workspace(&root);
    let workspace = WorkspacePaths::from_repo_root(&root);
    (root, workspace.worktrees_root().to_path_buf())
}

fn ledger_record_for_path<'a>(check: &'a Check, path: &Path) -> &'a Value {
    let path = path.to_string_lossy();
    check
        .records
        .iter()
        .find(|record| record["path"].as_str() == Some(path.as_ref()))
        .required("doctor record for orphan worktree ledger")
}

fn pending_work_ledger_bytes() -> &'static [u8] {
    br#"{"version":3,"changelists":{"default":{"description":"wip","createdAt":"2026-10-06T00:00:00.000Z","updatedAt":"2026-10-06T00:00:00.000Z","files":[{"workspacePath":"tracked.txt","depotPath":"//depot/tracked.txt","action":"edit","type":"text","haveRev":"0","openedAt":"2026-10-06T00:00:00.000Z"}]}}}"#
}

fn directory_entry_names(path: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(path)
        .required("read ledger directory")
        .map(|entry| {
            entry
                .required("read ledger directory entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn audit_current_pending_schema_is_healthy() {
    let root = test_repo("current-schema");
    initialize_test_workspace(&root);
    let path = WorkspacePaths::from_repo_root(&root).pending_path("main");
    sidecar::write_pending(&path, &crate::workspace::default_pending_state(timestamp()))
        .required("write native pending state");
    let check = persistent_state_schema_check(&root, false);
    assert!(check.ok, "{:?}", check.records);
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_fix_migrates_supported_pending_schema() {
    let root = test_repo("legacy-schema");
    initialize_test_workspace(&root);
    let path = WorkspacePaths::from_repo_root(&root).pending_path("main");
    let mut pending = serde_json::to_value(crate::workspace::default_pending_state(timestamp()))
        .required("pending JSON");
    pending["version"] = Value::from(2);
    write_json(&path, &pending).required("write legacy pending");
    persistent_state_schema_check(&root, true);
    assert_eq!(
        read_json(&path)
            .required("read pending")
            .required("pending")["version"],
        sidecar::PENDING_VERSION
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_profile_resolution_uses_the_native_profile() {
    let root = test_repo("native-profile");
    initialize_test_workspace(&root);
    assert_eq!(
        profile_store_path(&root).required("resolve native profile"),
        crate::config::platform_home_dir()
            .required("native home")
            .join(".sd")
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_profile_structure_reports_an_invalid_root() {
    let root = test_repo("profile-layout");
    initialize_test_workspace(&root);
    let profile = root.join("profile-file");
    fs::write(&profile, b"preserve profile data").required("profile file");
    write_json(
        &root.join(".sd").join("config.json"),
        &serde_json::json!({"version":1,"profileDir":profile}),
    )
    .required("configure profile");
    let check = profile_sd_structure_check(&root, true);
    assert!(
        check
            .records
            .iter()
            .any(|record| record["name"] == "profile-sd-structure" && record["ok"] == false),
        "{:?}",
        check.records
    );
    assert_eq!(
        fs::read(profile).required("profile data"),
        b"preserve profile data"
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_fix_removes_unknown_workspace_entries() {
    let root = test_repo("unknown-data");
    initialize_test_workspace(&root);
    let paths = [
        root.join(".sd").join("unknown.backup"),
        root.join(".sd").join("unknown-directory"),
    ];
    fs::write(&paths[0], b"unexpected file").required("unknown file");
    fs::create_dir_all(paths[1].join("nested")).required("unknown directory");
    fs::write(paths[1].join("nested").join("data"), b"unexpected data")
        .required("unknown nested file");
    let check = repo_sd_structure_check(&root, true);
    assert_eq!(
        (
            paths.iter().all(|path| check.records.iter().any(|record| {
                record["recordType"] == "fix"
                    && record["ok"] == true
                    && record["path"] == serde_json::json!(path)
            })),
            repo_sd_structure_check(&root, false).ok,
        ),
        (true, true),
        "{:?}",
        check.records
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_layout_accepts_supported_recovery_and_viewer_directories() {
    let root = test_repo("supported-workspace-directories");
    initialize_test_workspace(&root);
    for name in ["recovery", "vdiff"] {
        let directory = root.join(".sd").join(name);
        fs::create_dir_all(&directory).required("supported directory");
        fs::write(directory.join("state.txt"), name).required("retained native state");
    }
    let check = repo_sd_structure_check(&root, true);
    assert_eq!(
        (
            check.ok,
            fs::read(root.join(".sd").join("recovery").join("state.txt"))
                .required("retained recovery state"),
            fs::read(root.join(".sd").join("vdiff").join("state.txt"))
                .required("retained viewer state"),
        ),
        (true, b"recovery".to_vec(), b"vdiff".to_vec()),
        "{:?}",
        check.records
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_fix_preserves_unverified_temp_files() {
    let root = test_repo("temp-owner");
    initialize_test_workspace(&root);
    let path = root.join(".sd").join("config.json.tmp.1.1");
    fs::write(&path, b"an active writer may own this").required("temp data");
    registered_temp_residue_check(&root, true);
    assert_eq!(
        fs::read(path).required("retained writer data"),
        b"an active writer may own this"
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_ignore_rules_use_git_globs_and_negations() {
    let root = test_repo("ignore-rules");
    fs::create_dir(root.join("build")).required("build");
    fs::write(root.join(".gitignore"), "*.log\nbuild/*\n!build/keep.txt\n")
        .required("ignore rules");
    fs::write(root.join("debug.log"), b"log").required("ignored log");
    fs::write(root.join("build").join("keep.txt"), b"keep").required("unignored file");
    assert_eq!(
        (
            is_ignored_path(&root, "debug.log").required("ignored glob"),
            is_ignored_path(&root, "build/keep.txt").required("negated glob")
        ),
        (true, false)
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_duplicate_repair_preserves_shared_changelist_ownership() {
    let root = test_repo("shared-ownership");
    initialize_test_workspace(&root);
    let path = WorkspacePaths::from_repo_root(&root).pending_path("main");
    let mut pending: PendingState =
        serde_json::from_slice(pending_work_ledger_bytes()).required("pending fixture");
    let second = pending.changelists["default"].clone();
    pending.changelists["default"]
        .files
        .push(second.files[0].clone());
    pending.changelists.insert("second".to_owned(), second);
    sidecar::write_pending(&path, &pending).required("write shared owners");
    stale_opened_check(&root, true);
    let (stored, _) =
        sidecar::read_pending(&path, crate::workspace::default_pending_state(timestamp()))
            .required("read repaired owners");
    assert_eq!(
        (
            stored.changelists["default"].files.len(),
            stored.changelists["second"].files.len()
        ),
        (1, 1)
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_stream_fix_restores_the_safe_default_entry() {
    let root = test_repo("stream-default");
    initialize_test_workspace(&root);
    let path = WorkspacePaths::from_repo_root(&root).streams_path();
    let mut state = serde_json::json!({
        "schemaVersion":4,
        "streams":{"default":{"name":"default","createdAt":"fixture"}},
        "current":{"main":"default"}
    });
    state["streams"]
        .as_object_mut()
        .required("streams map")
        .remove("default");
    write_json(&path, &state).required("remove default entry");
    stream_diagnostics(&root, true);
    assert_eq!(
        read_json(&path)
            .required("read repaired streams")
            .required("streams")["streams"]["default"]["name"],
        "default"
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_stream_fix_reports_unrepaired_current_state() {
    let root = test_repo("stream-current");
    initialize_test_workspace(&root);
    let path = WorkspacePaths::from_repo_root(&root).streams_path();
    let mut state = serde_json::json!({
        "schemaVersion":4,
        "streams":{"default":{"name":"default","createdAt":"fixture"}},
        "current":{"main":"default"}
    });
    state["current"] = Value::String("preserve unknown state".to_owned());
    write_json(&path, &state).required("invalid current map");
    let checks = stream_diagnostics(&root, true);
    assert!(
        checks
            .iter()
            .flat_map(|check| &check.records)
            .any(|record| record["name"] == "streams-current-pointer" && record["ok"] == false),
        "{checks:?}"
    );
    fs::remove_dir_all(root).required("cleanup");
}

fn orphan_fixture(label: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = test_repo(label);
    initialize_test_workspace(&root);
    let profile = root.join(".sd").join("profile");
    let orphan = profile.join("sidequests").join("orphan");
    fs::create_dir_all(&orphan).required("empty orphan directory");
    write_json(
        &root.join(".sd").join("config.json"),
        &serde_json::json!({"version":1,"profileDir":profile}),
    )
    .required("configure isolated profile");
    let repository = GitRepository::discover(&root).required("repository");
    let head = repository.info().head.as_deref().required("HEAD");
    write_json(
        &profile.join("sidequests.json"),
        &serde_json::json!({
            "version":2,
            "sidequests":{"orphan":{
                "name":"orphan","path":orphan,"wtName":"orphan","originWtName":"main",
                "repoRoot":root,"repoIdentity":fs::read_to_string(root.join(".sd").join("repo-id"))
                    .required("identity").trim(),
                "stream":"orphan","originStream":"default","originRef":"refs/heads/main",
                "baseSha":head,"state":"orphaned","createdAt":"fixture","mergedCommit":head
            }}
        }),
    )
    .required("orphan registry");
    (root, profile, orphan)
}

#[test]
fn audit_fix_reclaims_a_merged_orphan_with_a_receipt() {
    let (root, profile, orphan) = orphan_fixture("orphan-root");
    let check = sidequest_root_check(&root, true);
    assert!(
        check
            .records
            .iter()
            .any(|record| record["recordType"] == "fix"
                && record["ok"] == true
                && record["path"].as_str() == orphan.to_str()),
        "{:?}",
        check.records
    );
    assert_eq!(
        read_json(&profile.join("sidequests.json"))
            .required("registry")
            .required("registry")["sidequests"],
        serde_json::json!({})
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_fix_reclaims_a_merged_orphan_with_an_empty_native_conflict_store() {
    let (root, profile, orphan) = orphan_fixture("orphan-empty-conflicts");
    let ledger = root.join(".sd").join("worktrees").join("orphan");
    fs::create_dir_all(&ledger).required("orphan ledger");
    fs::write(
        ledger.join("conflicts.json"),
        br#"{"version":3,"conflicts":[]}"#,
    )
    .required("empty native conflict store");
    let check = sidequest_root_check(&root, true);
    assert_eq!(
        (
            check
                .records
                .iter()
                .any(|record| record["recordType"] == "fix"
                    && record["ok"] == true
                    && record["path"].as_str() == orphan.to_str()),
            read_json(&profile.join("sidequests.json"))
                .required("registry")
                .required("registry")["sidequests"]
                .clone(),
        ),
        (true, serde_json::json!({})),
        "{:?}",
        check.records
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_orphan_repair_reports_and_preserves_conflict_data() {
    for (label, contents) in [
        (
            "pending",
            r#"{"version":3,"conflicts":[{"path":"file.txt","cls":["default"],"base":"1111111111111111111111111111111111111111","ours":"2222222222222222222222222222222222222222","theirs":"3333333333333333333333333333333333333333","createdAt":"2026-11-10T00:00:00Z"}]}"#,
        ),
        (
            "extra",
            r#"{"version":3,"conflicts":[],"recovery":{"reason":"preserve"}}"#,
        ),
        ("future", r#"{"version":4,"conflicts":[]}"#),
        ("corrupt", r#"{"version":3,"conflicts":["#),
    ] {
        let (root, profile, orphan) = orphan_fixture(label);
        let ledger = root.join(".sd").join("worktrees").join("orphan");
        fs::create_dir_all(&ledger).required("orphan ledger");
        let path = ledger.join("conflicts.json");
        fs::write(&path, contents).required("conflict data");
        if label == "pending" {
            crate::conflicts::read_conflict_store(&path).required("valid native conflict fixture");
        }
        let check = sidequest_root_check(&root, true);
        assert_eq!(
            (
                check.records.iter().any(|record| record["ok"] == false
                    && record["fixStatus"] == "retained"
                    && record["path"].as_str() == orphan.to_str()),
                read_json(&profile.join("sidequests.json"))
                    .required("registry")
                    .required("registry")["sidequests"]["orphan"]["state"]
                    .clone(),
                fs::read_to_string(path).required("retained conflict data"),
            ),
            (true, serde_json::json!("orphaned"), contents.to_owned()),
            "{label}: {:?}",
            check.records
        );
        fs::remove_dir_all(root).required("cleanup");
    }
}

#[test]
fn audit_identity_repair_preserves_foreign_repository_entries() {
    let (root, profile, _) = orphan_fixture("foreign-identity");
    let path = profile.join("sidequests.json");
    let mut registry = read_json(&path).required("registry").required("registry");
    let local = &mut registry["sidequests"]["orphan"];
    local["state"] = Value::String("active".to_owned());
    local
        .as_object_mut()
        .required("entry")
        .remove("repoIdentity");
    let mut foreign = local.clone();
    foreign["name"] = Value::String("foreign".to_owned());
    foreign["repoRoot"] = Value::String(root.join("other-repo").to_string_lossy().into_owned());
    registry["sidequests"]["foreign"] = foreign.clone();
    write_json(&path, &registry).required("registries");
    sidequest_identity_check(&root, true);
    let stored = read_json(&path)
        .required("stored registry")
        .required("registry");
    assert_eq!(
        (
            stored["sidequests"]["orphan"]["repoIdentity"].clone(),
            stored["sidequests"]["foreign"].clone()
        ),
        (
            Value::String(
                fs::read_to_string(root.join(".sd").join("repo-id"))
                    .required("identity")
                    .trim()
                    .to_owned()
            ),
            foreign
        )
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_integrity_checks_the_native_worktree_path() {
    let (root, profile, orphan) = orphan_fixture("native-integrity");
    let path = profile.join("sidequests.json");
    let mut registry = read_json(&path).required("registry").required("registry");
    registry["sidequests"]["orphan"]["state"] = Value::String("active".to_owned());
    write_json(&path, &registry).required("active entry");
    let check = sidequest_integrity_check(&root, false);
    assert!(
        check
            .records
            .iter()
            .any(|record| record["ok"] == false && record["path"].as_str() == orphan.to_str()),
        "{:?}",
        check.records
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_orphan_repair_reports_and_preserves_user_data() {
    let (root, _, orphan) = orphan_fixture("orphan-user-data");
    let path = orphan.join("valuable.txt");
    fs::write(&path, b"unsubmitted user data").required("user file");
    let check = sidequest_root_check(&root, true);
    assert_eq!(
        (
            check
                .records
                .iter()
                .any(|record| record["ok"] == false && record["path"].as_str() == orphan.to_str()),
            fs::read(&path).required("retained user data")
        ),
        (true, b"unsubmitted user data".to_vec())
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_fix_reclaims_authenticated_hook_residue() {
    let (root, profile, orphan) = orphan_fixture("orphan-hooks");
    fs::remove_dir(&orphan).required("prepare linked worktree");
    let repository = GitRepository::discover(&root).required("repository");
    let head =
        Oid::from_str(repository.info().head.as_deref().required("HEAD")).required("HEAD oid");
    repository
        .worktree_add_detached(&orphan, head)
        .required("fixture linked worktree");
    interlock::install_git_interlock(&orphan).required("fixture hooks");
    interlock::install_git_interlock(&root).required("select main hooks");
    fs::remove_file(orphan.join("file.txt")).required("hollow merged checkout");
    let check = sidequest_root_check(&root, true);
    assert_eq!(
        (check.ok, directory_entry_names(&profile.join("sidequests"))),
        (true, Vec::<String>::new()),
        "{:?}",
        check.records
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_orphan_repair_preserves_a_selected_hook_dispatcher() {
    let (root, _, orphan) = orphan_fixture("orphan-selected-hooks");
    let repository = git2::Repository::open(&root).required("repository");
    repository
        .config()
        .required("config")
        .set_str(
            "core.hooksPath",
            &orphan.join(".sd").join("git-hooks").to_string_lossy(),
        )
        .required("selected hooks");
    let check = sidequest_root_check(&root, true);
    assert!(
        check.records.iter().any(|record| record["ok"] == false
            && record["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains("selected Git hook"))),
        "{:?}",
        check.records
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_orphan_repair_preserves_unmerged_stream_work() {
    let (root, _, _) = orphan_fixture("orphan-unmerged-stream");
    let repository = git2::Repository::open(&root).required("repository");
    let parent = repository
        .head()
        .required("HEAD")
        .peel_to_commit()
        .required("commit");
    let tree = parent.tree().required("tree");
    let signature = Signature::now("Doctor Test", "doctor@example.invalid").required("signature");
    let tip = repository
        .commit(
            None,
            &signature,
            &signature,
            "new unmerged work",
            &tree,
            &[&parent],
        )
        .required("unmerged commit");
    repository
        .reference("refs/sd/streams/orphan", tip, false, "fixture")
        .required("stream ref");
    let check = sidequest_root_check(&root, true);
    assert!(
        check.records.iter().any(|record| record["ok"] == false
            && record["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains("unmerged"))),
        "{:?}",
        check.records
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_ledger_repair_reports_and_preserves_unknown_data() {
    let (root, worktrees) = initialized_worktree_ledger_test("unknown-ledger-data");
    let ledger = worktrees.join("orphan-unknown");
    fs::create_dir_all(&ledger).required("ledger");
    let path = ledger.join("valuable.backup");
    fs::write(&path, b"recoverable data").required("user backup");
    let check = worktree_ledger_check(&root, true);
    assert_eq!(
        (
            check
                .records
                .iter()
                .any(|record| record["ok"] == false && record["path"].as_str() == ledger.to_str()),
            fs::read(&path).required("retained backup")
        ),
        (true, b"recoverable data".to_vec())
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn audit_undo_reclamation_returns_a_fix_receipt() {
    let root = test_repo("undo-receipt");
    initialize_test_workspace(&root);
    let undo = WorkspacePaths::from_repo_root(&root).journal_undo_dir();
    fs::create_dir_all(&undo).required("undo directory");
    fs::write(undo.join("history.json.tmp.1.1"), b"stale atomic history")
        .required("stale registered undo temp");
    let check = undo_hygiene_check(&root, true);
    assert_eq!(
        check
            .records
            .iter()
            .find(|record| record["name"] == "undo-hygiene")
            .map(|record| (
                record["recordType"].clone(),
                record["ok"].clone(),
                record["removedObjects"].clone(),
                record["reclaimedBytes"].clone()
            )),
        Some((
            Value::String("fix".to_owned()),
            Value::Bool(true),
            Value::from(1),
            Value::from(b"stale atomic history".len())
        ))
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn doctor_node_check_is_not_applicable_to_the_standalone_binary() {
    let check = node_check();
    assert_eq!(check.name, "node");
    assert!(check.ok);
    assert_eq!(check.detail, "not applicable; standalone Rust binary");
}

#[test]
fn doctor_clean_initialized_repo_returns_ok() {
    let root = test_repo("clean");
    initialize_test_workspace(&root);
    let result = run(&[], &root).required("run doctor");
    assert!(!result.failed);
    assert_eq!(result.data, Value::Array(Vec::new()));
    fs::remove_dir_all(root).required("remove doctor test repository");
}

#[test]
fn doctor_unknown_args_are_invalid() {
    let error = run(&["repair".to_owned()], Path::new(".")).expect_err("unknown doctor arg");
    assert!(matches!(error, DoctorError::Invalid(message) if message.contains("usage")));
}

#[test]
fn doctor_fresh_baseline_options_require_both_paths() {
    for args in [
        vec!["fix".to_owned(), "-p".to_owned(), "baseline".to_owned()],
        vec!["fix".to_owned(), "-o".to_owned(), "backup".to_owned()],
    ] {
        let error = run(&args, Path::new(".")).expect_err("incomplete recovery options");
        assert!(matches!(error, DoctorError::Invalid(message) if message.contains("usage")));
    }
}

#[test]
fn doctor_failing_check_returns_ok_result_with_failed_record() {
    let root = test_repo("failure");
    fs::create_dir_all(root.join(".sd")).required("create doctor failure workspace");
    fs::write(root.join(".sd").join("meta.json"), b"{not-json\n")
        .required("write malformed doctor metadata");
    let result = run(&[], &root).required("doctor reports check failures as data");
    assert!(result.failed);
    assert!(result
        .data
        .as_array()
        .expect("doctor data array")
        .iter()
        .any(|record| record["ok"] == Value::Bool(false)));
    fs::remove_dir_all(root).required("remove doctor failure repository");
}

#[test]
fn audit_reports_orphan_ledgers_without_rewriting_them() {
    let (root, worktrees) = initialized_worktree_ledger_test("ledger-audit");
    let empty = worktrees.join("orphan-empty");
    let pending = worktrees.join("orphan-pending");
    let no_pending = worktrees.join("orphan-no-pending");
    fs::create_dir_all(&empty).required("create empty orphan ledger");
    fs::write(
        empty.join("pending.json"),
        br#"{"version":3,"changelists":{}}"#,
    )
    .required("write empty orphan pending state");
    fs::create_dir_all(&pending).required("create pending orphan ledger");
    fs::write(pending.join("pending.json"), pending_work_ledger_bytes())
        .required("write pending orphan ledger");
    fs::create_dir_all(&no_pending).required("create orphan ledger without pending state");
    fs::write(no_pending.join("state.json"), b"{}").required("write orphan state");

    let empty_bytes = fs::read(empty.join("pending.json")).required("read empty pending state");
    let pending_bytes =
        fs::read(pending.join("pending.json")).required("read pending orphan state");
    let no_pending_state =
        fs::read(no_pending.join("state.json")).required("read orphan state file");
    let main_pending_path = worktrees.join("main").join("pending.json");
    fs::write(&main_pending_path, pending_work_ledger_bytes())
        .required("seed current worktree pending state");
    let main_pending = fs::read(&main_pending_path).required("read current worktree pending state");

    let check = worktree_ledger_check(&root, false);

    assert_eq!(check.name, "worktree-ledger");
    assert!(!check.ok);
    assert_eq!(check.records.len(), 3);
    for path in [&empty, &pending, &no_pending] {
        let record = ledger_record_for_path(&check, path);
        assert_eq!(record["name"], "worktree-ledger");
        assert_eq!(record["issueKind"], "orphaned-worktree-ledger");
        assert_eq!(record["recordType"], "issue");
    }
    assert_eq!(
        fs::read(empty.join("pending.json")).required("read empty pending state after audit"),
        empty_bytes
    );
    assert_eq!(
        fs::read(pending.join("pending.json")).required("read pending orphan state after audit"),
        pending_bytes
    );
    assert_eq!(
        fs::read(no_pending.join("state.json")).required("read orphan state after audit"),
        no_pending_state
    );
    assert_eq!(directory_entry_names(&no_pending), ["state.json"]);
    assert_eq!(
        fs::read(&main_pending_path).required("read current worktree pending state after audit"),
        main_pending
    );
    fs::remove_dir_all(root).required("remove doctor test repository");
}

#[test]
fn fix_reclaims_empty_ledgers_and_preserves_pending_work() {
    let (root, worktrees) = initialized_worktree_ledger_test("ledger-fix");
    let empty = worktrees.join("orphan-empty");
    let pending = worktrees.join("orphan-pending");
    let no_pending = worktrees.join("orphan-no-pending");
    fs::create_dir_all(&empty).required("create empty orphan ledger");
    fs::write(
        empty.join("pending.json"),
        br#"{"version":3,"changelists":{}}"#,
    )
    .required("write empty orphan pending state");
    fs::create_dir_all(&pending).required("create pending orphan ledger");
    fs::write(pending.join("pending.json"), pending_work_ledger_bytes())
        .required("write pending orphan ledger");
    fs::create_dir_all(&no_pending).required("create orphan ledger without pending state");
    fs::write(no_pending.join("state.json"), b"{}").required("write orphan state");

    let pending_bytes =
        fs::read(pending.join("pending.json")).required("read pending orphan state");
    let main_pending_path = worktrees.join("main").join("pending.json");
    fs::write(&main_pending_path, pending_work_ledger_bytes())
        .required("seed current worktree pending state");
    let main_pending = fs::read(&main_pending_path).required("read current worktree pending state");

    let check = worktree_ledger_check(&root, true);

    assert_eq!(check.name, "worktree-ledger");
    assert!(!check.ok);
    for path in [&empty, &no_pending] {
        let record = ledger_record_for_path(&check, path);
        assert_eq!(record["recordType"], "fix");
        assert_eq!(record["action"], "removed");
        assert_eq!(record["fixStatus"], "removed");
    }
    let pending_record = ledger_record_for_path(&check, &pending);
    assert_eq!(pending_record["name"], "worktree-ledger");
    assert_eq!(pending_record["issueKind"], "orphaned-worktree-ledger");
    assert_eq!(pending_record["recordType"], "fix");
    assert_eq!(pending_record["fixStatus"], "retained");
    assert_eq!(pending_record["ok"], false);
    assert_eq!(
        fs::read(pending.join("pending.json")).required("read pending orphan state after fix"),
        pending_bytes
    );
    assert_eq!(
        fs::read(&main_pending_path).required("read current worktree pending state after fix"),
        main_pending
    );

    assert_eq!(
        directory_entry_names(&worktrees),
        ["main", "orphan-pending"]
    );
    fs::remove_dir_all(root).required("remove doctor test repository");
}

#[test]
fn fix_keeps_corrupt_pending_evidence() {
    let (root, worktrees) = initialized_worktree_ledger_test("ledger-corrupt");
    let corrupt = worktrees.join("orphan-corrupt");
    let corrupt_pending = corrupt.join("pending.json");
    fs::create_dir_all(&corrupt).required("create corrupt orphan ledger");
    fs::write(&corrupt_pending, b"{broken\n").required("write corrupt pending evidence");
    let corrupt_bytes = fs::read(&corrupt_pending).required("read corrupt pending evidence");

    let check = worktree_ledger_check(&root, true);

    assert_eq!(check.name, "worktree-ledger");
    assert!(!check.ok);
    let record = ledger_record_for_path(&check, &corrupt);
    assert_eq!(record["name"], "worktree-ledger");
    assert_eq!(record["issueKind"], "orphaned-worktree-ledger");
    assert_eq!(record["recordType"], "fix");
    assert_eq!(record["fixStatus"], "retained");
    assert_eq!(record["ok"], false);
    assert_eq!(
        fs::read(&corrupt_pending).required("read corrupt pending evidence after fix"),
        corrupt_bytes
    );
    assert_eq!(
        directory_entry_names(&worktrees),
        ["main", "orphan-corrupt"]
    );
    fs::remove_dir_all(root).required("remove doctor test repository");
}

#[test]
fn fix_preserves_short_corrupt_pending_evidence() {
    let (root, worktrees) = initialized_worktree_ledger_test("ledger-short-corrupt");
    let orphan = worktrees.join("orphan");
    fs::create_dir_all(&orphan).required("create short corrupt ledger");
    let path = orphan.join("pending.json");
    fs::write(&path, b"{").required("write short corrupt pending state");

    let check = worktree_ledger_check(&root, true);

    let record = ledger_record_for_path(&check, &orphan);
    assert_eq!(record["recordType"], "fix");
    assert_eq!(record["fixStatus"], "retained");
    assert_eq!(record["ok"], false);
    assert_eq!(
        fs::read(&path).required("read retained short corrupt state"),
        b"{"
    );
    assert_eq!(directory_entry_names(&worktrees), ["main", "orphan"]);
    fs::remove_dir_all(root).required("remove short corrupt ledger fixture");
}

#[test]
fn fix_preserves_live_linked_worktree_ledger() {
    let (root, worktrees) = initialized_worktree_ledger_test("ledger-live-linked");
    let repository = GitRepository::discover(&root).required("open ledger test repository");
    let head = repository.head_commit().required("read ledger test HEAD");
    repository
        .worktree_add_detached(root.join("linked-worktree"), head)
        .required("create live linked worktree");
    let ledger = worktrees.join("linked-worktree");
    fs::create_dir_all(&ledger).required("create live linked ledger");
    let state = ledger.join("state.json");
    fs::write(&state, b"{}\n").required("write live linked ledger evidence");

    let check = worktree_ledger_check(&root, true);

    assert!(check.ok, "{}", check.detail);
    assert_eq!(
        fs::read(&state).required("read live linked ledger after fix"),
        b"{}\n"
    );
    assert_eq!(
        directory_entry_names(&worktrees),
        ["linked-worktree", "main"]
    );
    fs::remove_dir_all(root).required("remove live linked ledger fixture");
}

#[test]
fn fix_preserves_stream_referenced_worktree_ledger() {
    let (root, worktrees) = initialized_worktree_ledger_test("ledger-live-stream");
    crate::stream::run(&["create".to_owned(), "ledger-fixture".to_owned()], &root)
        .required("initialize native stream catalog");
    let streams_path = WorkspacePaths::from_repo_root(&root).streams_path();
    let mut streams = read_json(&streams_path)
        .required("read streams for ledger fixture")
        .required("initialized stream state");
    streams["current"]["stream-owned"] = Value::String("default".to_owned());
    write_json(&streams_path, &streams).required("write stream ownership");
    let ledger = worktrees.join("stream-owned");
    fs::create_dir_all(&ledger).required("create stream-owned ledger");
    let state = ledger.join("state.json");
    fs::write(&state, b"{}\n").required("write stream-owned evidence");

    let check = worktree_ledger_check(&root, true);

    assert!(check.ok, "{}", check.detail);
    assert_eq!(
        fs::read(&state).required("read stream-owned ledger after fix"),
        b"{}\n"
    );
    assert_eq!(directory_entry_names(&worktrees), ["main", "stream-owned"]);
    fs::remove_dir_all(root).required("remove stream-owned ledger fixture");
}

#[test]
fn prunable_registration_reports_and_reclaims_orphan_ledger() {
    let (root, worktrees) = initialized_worktree_ledger_test("ledger-prunable");
    let repository = GitRepository::discover(&root).required("open prunable ledger repository");
    let head = repository
        .head_commit()
        .required("read prunable ledger HEAD");
    let checkout = root.join("linked-worktree");
    repository
        .worktree_add_detached(&checkout, head)
        .required("create worktree registration");
    let ledger = worktrees.join("linked-worktree");
    fs::create_dir_all(&ledger).required("create registered worktree ledger");
    fs::remove_dir_all(&checkout).required("remove linked checkout only");

    let audit = worktree_ledger_check(&root, false);
    let issue = ledger_record_for_path(&audit, &ledger);
    assert_eq!(issue["recordType"], "issue");
    assert_eq!(issue["ok"], false);
    assert_eq!(
        directory_entry_names(&worktrees),
        ["linked-worktree", "main"]
    );

    let fix = worktree_ledger_check(&root, true);
    let removed = ledger_record_for_path(&fix, &ledger);
    assert_eq!(removed["recordType"], "fix");
    assert_eq!(removed["fixStatus"], "removed");
    assert_eq!(removed["ok"], true);
    assert_eq!(directory_entry_names(&worktrees), ["main"]);
    fs::remove_dir_all(root).required("remove prunable ledger fixture");
}

#[test]
fn fix_preserves_unreadable_pending_evidence() {
    let (root, worktrees) = initialized_worktree_ledger_test("ledger-unreadable");
    let ledger = worktrees.join("unreadable");
    let pending = ledger.join("pending.json");
    fs::create_dir_all(&pending).required("create unreadable pending path");
    fs::write(pending.join("evidence.txt"), b"keep\n").required("write unreadable evidence");

    let check = worktree_ledger_check(&root, true);

    let retained = ledger_record_for_path(&check, &ledger);
    assert_eq!(retained["recordType"], "fix");
    assert_eq!(retained["fixStatus"], "retained");
    assert_eq!(retained["ok"], false);
    assert_eq!(
        fs::read(pending.join("evidence.txt")).required("read preserved unreadable evidence"),
        b"keep\n"
    );
    fs::remove_dir_all(root).required("remove unreadable ledger fixture");
}

#[test]
fn workspace_fs_parity_fix_preserves_non_utf8_exclude_bytes_and_surfaces_io_error() {
    let (root, _) = initialized_worktree_ledger_test("exclude-non-utf8");
    let exclude = root.join(".git").join("info").join("exclude");
    let original = b"# local \xff\xfe exclude\n*.tmp";
    fs::write(&exclude, original).required("write non-utf8 exclude");

    let check = workspace_fs_parity_check(&root, true);
    assert!(check.ok, "{}", check.detail);
    let after = fs::read(&exclude).required("read exclude after fix");
    assert_eq!(
        after, b"# local \xff\xfe exclude\n*.tmp\n/.sd/\n",
        "doctor fix must preserve non-UTF-8 bytes verbatim when appending /.sd/"
    );

    // Non-NotFound I/O error (e.g., exclude path is a directory) must fail loudly.
    fs::remove_file(&exclude).required("remove exclude file");
    fs::create_dir(&exclude).required("replace exclude with directory to trigger I/O error");
    let err_check = workspace_fs_parity_check(&root, true);
    assert!(
        !err_check.ok,
        "non-NotFound I/O error on .git/info/exclude must be surfaced instead of ignored"
    );
    assert!(exclude.is_dir());

    fs::remove_dir_all(root).required("remove exclude-non-utf8 fixture");
}

#[test]
fn doctor_migrates_legacy_conflicts_and_resolution_cache() {
    let (root, _) = initialized_worktree_ledger_test("legacy-conflicts-cache");
    let paths = WorkspacePaths::from_repo_root(&root);
    let conflict_path = paths.conflicts_path("main");
    fs::write(
        &conflict_path,
        serde_json::to_vec(&serde_json::json!({
            "version": 3,
            "conflicts": [{
                "path": "tracked.txt",
                "currentRef": "refs/heads/main",
                "otherRef": "refs/heads/topic",
                "base": "YmFzZQo=",
                "ours": "b3Vycwo=",
                "theirs": "dGhlaXJzCg==",
                "baseMode": 33188,
                "oursMode": 33188,
                "theirsMode": 33188
            }]
        }))
        .required("serialize legacy conflict fixture"),
    )
    .required("write legacy conflict fixture");
    let cache_path = paths.resolution_cache_path();
    fs::write(
        &cache_path,
        serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "entries": {
                "barehash": {
                    "resolution": "b3Vycwo=",
                    "mode": "100644",
                    "provenance": "test",
                    "recordedAt": "2026-01-01T00:00:00.000Z"
                }
            }
        }))
        .required("serialize legacy cache fixture"),
    )
    .required("write legacy cache fixture");

    let report = persistent_state_schema_check(&root, false);
    assert!(!report.ok);
    assert!(report
        .records
        .iter()
        .any(|item| item["issueKind"] == "conflict-store"));
    assert!(report
        .records
        .iter()
        .any(|item| item["issueKind"] == "resolution-cache"));

    let fixed = persistent_state_schema_check(&root, true);
    assert!(fixed.ok, "{}", fixed.detail);

    let (store, existed) = crate::conflicts::read_conflict_store(&conflict_path)
        .required("canonical conflict read after doctor fix");
    assert!(existed);
    assert_eq!(store.conflicts.len(), 1);
    assert_eq!(store.conflicts[0].path, "tracked.txt");

    let cache = crate::resolution_cache::read_workspace_resolution_cache(&paths)
        .required("canonical resolution cache read after doctor fix");
    assert_eq!(
        cache.version,
        crate::resolution_cache::RESOLUTION_CACHE_VERSION
    );
    assert!(cache.entries.contains_key("file:barehash"));
    assert!(!cache.entries.contains_key("barehash"));

    fs::remove_dir_all(root).required("remove legacy-conflicts-cache fixture");
}

#[test]
fn doctor_migrates_legacy_config_shelf_undo_and_interlock() {
    let (root, _) = initialized_worktree_ledger_test("legacy-config-shelf-undo-interlock");
    let paths = WorkspacePaths::from_repo_root(&root);
    let profile_dir = root.join(".sd").join("custom-profile");
    fs::create_dir_all(&profile_dir).required("create custom profile dir");

    // 1. Versionless workspace config routing
    let config_path = paths.root().join("config.json");
    fs::write(
        &config_path,
        serde_json::to_vec(&serde_json::json!({
            "profileDir": profile_dir.to_string_lossy()
        }))
        .required("serialize legacy workspace config"),
    )
    .required("write legacy workspace config");

    // 2. Shelf manifest v0
    fs::create_dir_all(paths.shelves_root()).required("create shelves dir");
    fs::write(
        paths.shelf_manifest_path(),
        serde_json::to_vec(&serde_json::json!({
            "formatVersion": 0,
            "shelves": {}
        }))
        .required("serialize v0 shelf manifest"),
    )
    .required("write v0 shelf manifest");

    // 3. Legacy array-format undo snapshot manifest
    let snapshot_dir = paths.journal_undo_snapshots_root().join("snap-legacy-doc");
    fs::create_dir_all(&snapshot_dir).required("create undo snapshot dir");
    fs::write(
        snapshot_dir.join("manifest.json"),
        serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "kind": "soda-undo-snapshot",
            "createdAt": "2026-01-02T03:04:05Z",
            "repoRoot": root.to_string_lossy(),
            "worktree": "default",
            "head": null,
            "refName": "refs/heads/main",
            "stateHash": "state",
            "workspaceFiles": [],
            "worktreeFiles": [],
            "sidequests": []
        }))
        .required("serialize legacy undo snapshot manifest"),
    )
    .required("write legacy undo snapshot manifest");

    // 4. Legacy .disabled interlock marker
    let hooks_dir = paths.git_interlock_hooks_dir();
    let legacy_disabled = hooks_dir.join(".disabled");
    fs::write(&legacy_disabled, "legacy pause\n").required("write legacy .disabled marker");

    let schema_report = persistent_state_schema_check(&root, false);
    assert!(!schema_report.ok);
    assert!(schema_report
        .records
        .iter()
        .any(|item| item["issueKind"] == "workspace-config"));
    assert!(schema_report
        .records
        .iter()
        .any(|item| item["issueKind"] == "shelf-manifest"));
    assert!(schema_report
        .records
        .iter()
        .any(|item| item["issueKind"] == "undo-snapshot-manifest"));

    let interlock_report = git_interlock_check(&root, false, None, None);
    assert!(!interlock_report.ok);
    assert!(interlock_report
        .hint
        .as_deref()
        .is_some_and(|hint| hint.contains("sd doctor fix")));

    let schema_fixed = persistent_state_schema_check(&root, true);
    assert!(schema_fixed.ok, "{}", schema_fixed.detail);
    let interlock_fixed = git_interlock_check(&root, true, None, None);
    assert!(interlock_fixed.ok, "{}", interlock_fixed.detail);

    let config_json: serde_json::Value =
        serde_json::from_slice(&fs::read(&config_path).required("read migrated workspace config"))
            .required("parse migrated workspace config");
    assert_eq!(config_json["version"], crate::config::CONFIG_VERSION);

    let shelf =
        crate::shelf_manifest::read_manifest(&paths).required("read migrated v1 shelf manifest");
    assert_eq!(
        shelf.format_version,
        crate::shelf_manifest::CURRENT_FORMAT_VERSION
    );

    let undo_manifest: serde_json::Value = serde_json::from_slice(
        &fs::read(snapshot_dir.join("manifest.json")).required("read migrated undo manifest"),
    )
    .required("parse migrated undo manifest");
    assert_eq!(undo_manifest["workspaceFiles"], 0);
    assert_eq!(undo_manifest["worktreeFiles"], 0);
    assert_eq!(undo_manifest["sidequests"], 0);
    let parsed_undo = crate::undo::read_snapshot_manifest(&snapshot_dir)
        .required("normal read succeeds after doctor migrates undo snapshot manifest");
    assert_eq!(parsed_undo.version, 1);

    assert!(!legacy_disabled.exists());
    assert!(hooks_dir.join(".developer-disabled").is_file());
    let dev = crate::interlock::inspect_developer_git_interlock(&root)
        .required("developer interlock inspect succeeds after doctor fix");
    assert!(dev.disabled);
    assert_eq!(dev.reason.as_deref(), Some("legacy pause"));

    fs::remove_dir_all(root).required("remove legacy-config-shelf-undo-interlock fixture");
}

#[test]
fn doctor_reuses_single_repo_context_in_readonly_run_and_invalidates_after_fix() {
    let root = test_repo("doctor-shared-context");
    let _ = run(&[], &root).required("read-only doctor run");
    let readonly_opens = super::LAST_DOCTOR_REPO_OPENS.with(|opens| *opens.borrow());
    assert_eq!(
        readonly_opens, 1,
        "read-only doctor run must discover the Git repository once across all checks"
    );

    let paths = WorkspacePaths::from_repo_root(&root);
    let legacy_disabled = paths.git_interlock_hooks_dir().join(".disabled");
    fs::create_dir_all(paths.git_interlock_hooks_dir()).required("create hooks dir");
    fs::write(&legacy_disabled, "trigger fix\n").required("write legacy .disabled marker");

    let _ = run(&["fix".to_owned()], &root).required("fix doctor run");
    let fix_opens = super::LAST_DOCTOR_REPO_OPENS.with(|opens| *opens.borrow());
    assert!(
        fix_opens >= 2,
        "doctor fix run must invalidate cached repo context after a repair (opens={fix_opens})"
    );
    fs::remove_dir_all(root).required("remove doctor-shared-context fixture");
}

#[test]
fn doctor_reports_and_fixes_journal_unexpected_entries_stale_vdiff_logs_and_oversized_resolution_cache(
) {
    let root = test_repo("doctor-disk-hygiene");
    initialize_test_workspace(&root);
    let paths = WorkspacePaths::from_repo_root(&root);
    let journal_dir = paths.journal_dir();
    fs::create_dir_all(&journal_dir).required("create journal dir");
    let valid_segment = journal_dir.join("0000000001.ndjson");
    let stray_dpk = journal_dir.join("pending-migration-legacy.dpk");
    fs::write(&valid_segment, b"").required("write valid journal segment");
    fs::write(&stray_dpk, b"legacy-dpk").required("write stray journal dpk");

    let vdiff_dir = paths.root().join("vdiff");
    fs::create_dir_all(&vdiff_dir).required("create vdiff dir");
    let stale_log = vdiff_dir.join("worker-stale-test.log");
    fs::write(&stale_log, b"old worker log").required("write stale vdiff log");

    let mut oversized_cache = crate::resolution_cache::ResolutionCache::empty();
    let payload = "AAAA".repeat(100_000);
    for idx in 0..10usize {
        oversized_cache.entries.insert(
            format!("file:entry-{idx:02}"),
            crate::resolution_cache::ResolutionCacheValue::Whole(
                crate::resolution_cache::ResolutionCacheEntry {
                    resolution: Some(payload.clone()),
                    mode: Some("100644".to_owned()),
                    provenance: "doctor-test".to_owned(),
                    recorded_at: format!("2026-12-{:02}T00:00:00.000Z", idx + 1),
                },
            ),
        );
    }
    crate::sidecar::write_json_atomic(&paths.resolution_cache_path(), &oversized_cache)
        .required("write oversized resolution cache");

    let report = run(&[], &root).required("readonly doctor report");
    let rows = report.data.as_array().required("doctor rows array");
    assert!(
        rows.iter().any(|row| row["name"] == "journal-structure"
            && row["issueKind"] == "unexpected-entry"
            && row["ok"] == false),
        "expected journal-structure issue in {rows:?}"
    );
    assert!(
        rows.iter()
            .any(|row| row["name"] == "resolution-cache-retention" && row["ok"] == false),
        "expected resolution-cache-retention issue in {rows:?}"
    );
    let stale_vdiff_check =
        super::workspace_and_index::vdiff_logs_check_with_grace(&root, false, 0);
    assert!(
        !stale_vdiff_check.ok,
        "expected vdiff-logs check to flag stale worker log"
    );

    let fixed = run(&["fix".to_owned()], &root).required("doctor fix run");
    assert!(!fixed.failed, "doctor fix must succeed: {:?}", fixed.data);
    assert!(
        !stray_dpk.exists(),
        "stray journal dpk must be removed by doctor fix"
    );
    assert!(
        valid_segment.is_file(),
        "valid journal ndjson segment must be preserved"
    );
    let fixed_vdiff = super::workspace_and_index::vdiff_logs_check_with_grace(&root, true, 0);
    assert!(fixed_vdiff.ok, "vdiff-logs fix must succeed");
    assert!(
        !stale_log.exists(),
        "stale vdiff worker log must be removed"
    );

    let after_cache = crate::resolution_cache::read_workspace_resolution_cache(&paths)
        .required("read pruned resolution cache");
    assert!(
        after_cache.entries.len() < 10,
        "oversized resolution cache must be pruned by doctor fix"
    );
    assert!(after_cache.entries.contains_key("file:entry-09"));
    assert!(!after_cache.entries.contains_key("file:entry-00"));

    fs::remove_dir_all(root).required("remove doctor-disk-hygiene fixture");
}
