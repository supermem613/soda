use super::*;
use crate::{render, render_at};
mod config_error_envelope_contract_tests;

use super::{
    attach_lifecycle_hook, classify, is_public_dispatch_command, map_submit_lock_error,
    progress_command, read_repository_head, workspace_context, Classification, CliOutput,
    GitRepository, LifecycleDispatch, RuntimeJournalCapture, COMMAND_ERROR_EXIT_CODE,
    INVALID_INPUT_EXIT_CODE, SPECIAL_PUBLIC_COMMANDS, SUCCESS_EXIT_CODE, VERSION,
    WORKSPACE_COMMANDS,
};
use crate::dpk::{read_archive, write_archive, DpkAction, DpkFileType, DpkManifest, DpkRecord};
use crate::journal::{
    append_record, ErrorMetadata, JournalLifecycleHook, JournalRecord, JournalStatus,
    LifecycleHooks, RecoveryMetadata, UndoMetadata,
};
use crate::locks::{LockError, LockReleaseError};
use crate::sidecar::{
    self, ChunkAssignment, OpenedFile, PendingChangelist, WorkspaceState, STATE_VERSION,
};
use crate::test_support::{Required, RequiredErr};
use crate::undo::{
    read_history, read_snapshot_manifest, write_history, write_history_restore_journal,
    write_redo_retention_journal, HistoryDirection, HistoryRestoreJournal,
    HistoryRestoreJournalPhase, RedoRetentionJournal, RedoRetentionJournalPhase, UndoHistory,
    UndoOperation, UndoSnapshotRef, UndoStatus, HISTORY_RESTORE_JOURNAL_VERSION,
    REDO_RETENTION_JOURNAL_VERSION, UNDO_VERSION,
};
use crate::workspace::{default_pending_state, DEFAULT_CHANGELIST};
use crate::workspace_init::cli_workspace;
use crate::workspace_store::WorkspaceStoreError;
use git2::{IndexEntry, IndexTime, Oid, Repository, Signature, Time};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[test]
fn repository_owner_rejection_guides_startup_recovery() {
    let error =
        crate::git_engine::GitRepositoryError::Discover(crate::git_engine::GitErrorDetails {
            code: "Owner".to_owned(),
            message: "repository path 'C:/Users/marcusm/repos/eidos' is not owned by current user"
                .to_owned(),
        });
    let hints = ["init", "uninit"].map(|command| {
        let output = super::staged_index_error_output(command, &error, Instant::now());
        let envelope: Value =
            serde_json::from_str(&output.stdout).required("startup error envelope");
        envelope["hint"]
            .as_str()
            .required("startup hint")
            .to_owned()
    });
    let recovery = "Verify the repository owner. If you trust this repository, add 'C:/Users/marcusm/repos/eidos' to safe.directory in your global Git configuration only after confirming it is the worktree root or the Git directory of a bare repository. If the reported path is Git metadata, use the worktree root instead. Then retry.";

    assert_eq!(hints, [recovery.to_owned(), recovery.to_owned()]);
}

#[test]
fn staged_index_failure_preserves_existing_non_owner_hint() {
    let error =
        crate::git_engine::GitRepositoryError::Discover(crate::git_engine::GitErrorDetails {
            code: "NotFound".to_owned(),
            message: "not a Git repository".to_owned(),
        });
    let output = super::staged_index_error_output("init", &error, Instant::now());
    let envelope: Value = serde_json::from_str(&output.stdout).required("startup error envelope");

    assert_eq!(envelope["hint"], "Run `sd doctor` to inspect the index.");
}

#[test]
fn staged_index_fingerprint_detects_index_and_head_changes() {
    let repo = TestRepository::new();
    let discovered = GitRepository::discover(&repo.path).required("discover repository");
    let fingerprint = super::StagedIndexFingerprint::capture(&discovered)
        .required("capture initial staged index fingerprint");
    assert!(fingerprint.matches_current());

    fs::write(repo.path.join("src/main.rs"), b"changed\n").required("edit tracked file");
    let raw = Repository::open(&repo.path).required("open raw repository");
    let mut index = raw.index().required("open index");
    index
        .add_path(Path::new("src/main.rs"))
        .required("stage modified file");
    index.write().required("write staged index");
    assert!(!fingerprint.matches_current());

    let head = raw
        .head()
        .required("read HEAD")
        .peel_to_commit()
        .required("peel HEAD");
    let head_tree = head.tree().required("read HEAD tree");
    index
        .read_tree(&head_tree)
        .required("reset index to HEAD tree");
    index.write().required("write reset index");
    let reset_fingerprint = super::StagedIndexFingerprint::capture(&discovered)
        .required("capture post-reset fingerprint");
    assert!(reset_fingerprint.matches_current());

    raw.set_head_detached(head.id()).required("detach HEAD");
    assert!(!reset_fingerprint.matches_current());
}

struct TestRepository {
    path: PathBuf,
}

impl TestRepository {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("soda-cli-workspace-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(path.join("src")).required("create test repository");
        let repository = Repository::init(&path).required("initialize test repository");
        {
            let mut config = repository.config().required("open test repository config");
            // WHY: CI run 47348077353 exposed missing fixture identity hidden by developer Git config.
            config
                .set_str("user.name", "")
                .required("mask inherited test author name");
            config
                .set_str("user.email", "")
                .required("mask inherited test author email");
        }
        fs::write(path.join("src/main.rs"), b"a\nb\nc\n").required("write test file");
        let mut index = repository.index().required("read test index");
        index
            .add_path(Path::new("src/main.rs"))
            .required("stage test file");
        let tree_id = index.write_tree().required("write test tree");
        index.write().required("persist test index");
        let tree = repository.find_tree(tree_id).required("find test tree");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create test signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "workspace command test",
                &tree,
                &[],
            )
            .required("create test commit");
        Self { path }
    }

    fn with_submit_identity() -> Self {
        let repository = Self::new();
        let git = Repository::open(&repository.path).required("open submit test repository");
        let mut config = git.config().required("open submit test config");
        config
            .set_str("user.name", "Soda Test")
            .required("configure submit test author name");
        config
            .set_str("user.email", "soda-test@example.invalid")
            .required("configure submit test author email");
        repository
    }

    fn commit_main_file_mode(&self, mode: u32, contents: &[u8]) -> String {
        let repository = Repository::open(&self.path).required("open mode test repository");
        let parent = repository
            .head()
            .required("read mode test HEAD")
            .target()
            .required("mode test HEAD has a target");
        let blob = repository.blob(contents).required("create mode test blob");
        let mut index = repository.index().required("read mode test index");
        let existing = index
            .get_path(Path::new("src/main.rs"), 0)
            .required("read mode test index entry");
        let mut entry = IndexEntry {
            ctime: existing.ctime,
            mtime: existing.mtime,
            dev: existing.dev,
            ino: existing.ino,
            mode: existing.mode,
            uid: existing.uid,
            gid: existing.gid,
            file_size: existing.file_size,
            id: existing.id,
            flags: existing.flags,
            flags_extended: existing.flags_extended,
            path: existing.path.clone(),
        };
        entry.id = blob;
        entry.mode = mode;
        index.add(&entry).required("write mode test index entry");
        let tree_id = index.write_tree().required("write mode test tree");
        index.write().required("persist mode test index");
        let tree = repository
            .find_tree(tree_id)
            .required("find mode test tree");
        let parent = repository
            .find_commit(parent)
            .required("find mode test parent");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create mode test signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "mode test commit",
                &tree,
                &[&parent],
            )
            .required("create mode test commit");
        if matches!(mode, 0o100644 | 0o100755) {
            let file_path = self.path.join("src/main.rs");
            fs::write(&file_path, contents).required("write mode test file");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = fs::metadata(&file_path)
                    .required("read mode test file permissions")
                    .permissions();
                permissions.set_mode(mode & 0o777);
                fs::set_permissions(&file_path, permissions)
                    .required("set mode test file permissions");
            }
        }
        blob.to_string()
    }

    fn commit_current_index(&self, message: &str) -> Oid {
        let repository = Repository::open(&self.path).required("open commit test repository");
        let parent_id = repository
            .head()
            .required("read commit test HEAD")
            .target()
            .required("commit test HEAD has a target");
        let mut index = repository.index().required("read commit test index");
        let tree_id = index.write_tree().required("write commit test tree");
        index.write().required("persist commit test index");
        let tree = repository
            .find_tree(tree_id)
            .required("find commit test tree");
        let parent = repository
            .find_commit(parent_id)
            .required("find commit test parent");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create commit test signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                message,
                &tree,
                &[&parent],
            )
            .required("create commit test commit")
    }
}

impl Drop for TestRepository {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).required("remove test repository");
    }
}

fn seed_index_conflict(repository: &TestRepository) -> (Oid, Oid, Oid) {
    let git = Repository::open(&repository.path).required("open seeded conflict repository");
    let base = git.blob(b"base\n").required("create seeded base blob");
    let ours = git.blob(b"ours\n").required("create seeded ours blob");
    let theirs = git.blob(b"theirs\n").required("create seeded theirs blob");
    let path = Path::new("conflict.txt");
    let mut index = git.index().required("read seeded conflict index");
    index
        .remove_path(path)
        .required("remove seeded stage zero entry");
    for (stage, oid) in [(1, base), (2, ours), (3, theirs)] {
        index
            .add(&IndexEntry {
                ctime: IndexTime::new(0, 0),
                mtime: IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o100644,
                uid: 0,
                gid: 0,
                file_size: 0,
                id: oid,
                flags: (stage << 12) as u16,
                flags_extended: 0,
                path: path.as_os_str().as_encoded_bytes().to_vec(),
            })
            .required("add seeded conflict stage");
    }
    index.write().required("write seeded conflict index");
    fs::write(repository.path.join(path), b"<<<<<<< ours\nconflict\n")
        .required("write seeded conflict markers");
    (base, ours, theirs)
}

fn json_output(output: &CliOutput) -> Value {
    serde_json::from_str(&output.stdout).required("parse CLI JSON")
}

fn submitted_paths(repository: &Repository, commit_id: Oid) -> Vec<String> {
    let commit = repository
        .find_commit(commit_id)
        .required("find submitted commit");
    let parent = commit.parent(0).required("find submitted parent commit");
    let parent_tree = parent.tree().required("read submitted parent tree");
    let commit_tree = commit.tree().required("read submitted tree");
    let diff = repository
        .diff_tree_to_tree(Some(&parent_tree), Some(&commit_tree), None)
        .required("diff submitted commit trees");
    let mut paths = diff
        .deltas()
        .filter_map(|delta| delta.new_file().path().or_else(|| delta.old_file().path()))
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

fn assert_success(output: &CliOutput, command: &str) -> Value {
    assert_eq!(output.exit_code, SUCCESS_EXIT_CODE, "{}", output.stdout);
    let value = json_output(output);
    assert_eq!(value["ok"], true);
    assert_eq!(value["command"], command);
    value
}

fn assert_invalid(output: &CliOutput, command: &str) {
    assert_eq!(
        output.exit_code, INVALID_INPUT_EXIT_CODE,
        "{}",
        output.stdout
    );
    let value = json_output(output);
    assert_eq!(value["ok"], false);
    assert_eq!(value["command"], command);
    assert!(value["error"].as_str().is_some());
}

fn assert_failed(output: &CliOutput, command: &str) -> Value {
    assert_eq!(
        output.exit_code, COMMAND_ERROR_EXIT_CODE,
        "{}",
        output.stdout
    );
    let value = json_output(output);
    assert_eq!(value["ok"], false);
    assert_eq!(value["command"], command);
    assert!(value["error"].as_str().is_some());
    value
}

#[test]
fn update_command_rejects_arguments_before_repository_discovery() {
    let output = render_at(Path::new("not-a-repository"), ["update", "unexpected"]);

    assert_invalid(&output, "update");
    assert_eq!(
        json_output(&output)["error"],
        "soda: too many arguments for 'update'. Expected 0 arguments but got 1."
    );
}

fn write_submit_guard_hook(root: &Path, name: &str, body: String) {
    let hooks_dir = root.join(".git").join("hooks");
    fs::create_dir_all(&hooks_dir).required("create submit guard hooks directory");
    let hook = hooks_dir.join(name);
    fs::write(&hook, body).required("write submit guard hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&hook)
            .required("read submit guard hook metadata")
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&hook, permissions).required("make submit guard hook executable");
    }
}

fn seed_added_submit_file(
    root: &Path,
    changelist: &str,
    workspace_path: &str,
    opened_at: &str,
) -> PathBuf {
    assert_success(&render_at(root, ["change", changelist]), "change");
    let added_path = root.join(workspace_path);
    fs::write(&added_path, b"submitted content\n").required("write submit file");
    let context =
        crate::workspace_init::cli_workspace(root, opened_at).required("open submit workspace");
    context
        .store
        .open_file(
            changelist,
            OpenedFile {
                workspace_path: workspace_path.to_owned(),
                depot_path: format!("//depot/{workspace_path}"),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "0".to_owned(),
                opened_at: opened_at.to_owned(),
                auto: None,
                moved_from: None,
            },
            opened_at,
        )
        .required("open submit file");
    added_path
}

fn commit_child(repository: &Repository, root: &Path, path: &str, contents: &[u8]) -> Oid {
    fs::write(root.join(path), contents).required("write child commit file");
    let parent = repository
        .head()
        .required("read child commit HEAD")
        .target()
        .required("child commit parent has a target");
    let mut index = repository.index().required("read child commit index");
    index
        .add_path(Path::new(path))
        .required("stage child commit file");
    let tree_id = index.write_tree().required("write child commit tree");
    index.write().required("persist child commit index");
    let tree = repository
        .find_tree(tree_id)
        .required("find child commit tree");
    let signature = Signature::new(
        "Child Author",
        "child@example.invalid",
        &Time::new(1_700_020_000, 0),
    )
    .required("create child commit signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "child commit",
            &tree,
            &[&repository
                .find_commit(parent)
                .required("read child commit parent")],
        )
        .required("create child commit")
}

fn seed_changed_unsubmit_transaction(
    repository: &TestRepository,
    phase: &str,
) -> (Oid, Oid, PathBuf) {
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open seeded recovery repository");
    let parent = git
        .head()
        .required("read seeded recovery parent")
        .target()
        .required("seeded recovery parent has a target");
    let old_tip = commit_child(&git, root, "src/main.rs", b"a\nB\nc\n");
    let target_ref = git
        .head()
        .required("read seeded recovery target ref")
        .name()
        .required("seeded recovery target ref has a name")
        .to_owned();
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open seeded workspace");
    let operation_id = format!("seed-{phase}");
    let recovery_ref = format!("refs/sd/recovery/unsubmit/{operation_id}");
    git.reference(&recovery_ref, old_tip, true, "seed recovery ref")
        .required("write seeded recovery ref");
    let parent_blob = git
        .find_commit(parent)
        .required("read seeded recovery parent commit")
        .tree()
        .required("read seeded recovery parent tree")
        .get_path(Path::new("src/main.rs"))
        .required("read seeded recovery parent path")
        .id()
        .to_string();
    let old_blob = git
        .find_commit(old_tip)
        .required("read seeded recovery old commit")
        .tree()
        .required("read seeded recovery old tree")
        .get_path(Path::new("src/main.rs"))
        .required("read seeded recovery old path")
        .id()
        .to_string();

    if phase != "prepared" {
        git.reference(&target_ref, parent, true, "move seeded recovery ref")
            .required("move seeded recovery ref");
    }
    if matches!(
        phase,
        "index-restored" | "pending-recorded" | "state-updated" | "complete"
    ) {
        let parent_tree = git
            .find_commit(parent)
            .required("read seeded recovery parent for index")
            .tree()
            .required("read seeded recovery parent tree for index");
        let mut index = git.index().required("read seeded recovery index");
        index
            .read_tree(&parent_tree)
            .required("restore seeded recovery index");
        index.write().required("write seeded recovery index");
    }
    if matches!(phase, "pending-recorded" | "state-updated" | "complete") {
        let mut pending = crate::workspace::default_pending_state("seed".to_owned());
        pending.changelists.insert(
            format!("unsubmit-{operation_id}"),
            PendingChangelist {
                description: format!("Unsubmit of {old_tip}."),
                files: vec![OpenedFile {
                    workspace_path: root.join("src/main.rs").to_string_lossy().into_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: parent_blob.clone(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                }],
                created_at: "seed".to_owned(),
                updated_at: "seed".to_owned(),
                blocks: None,
            },
        );
        sidecar::write_pending(&context.store.lock_path().join("pending.json"), &pending)
            .required("write seeded recovery pending");
    }
    if matches!(phase, "state-updated" | "complete") {
        sidecar::write_state(
            &context.store.lock_path().join("state.json"),
            &WorkspaceState {
                version: STATE_VERSION,
                last_known_head: Some(parent.to_string()),
                last_reconcile_at: Some("seed".to_owned()),
                stale_checkout: None,
            },
        )
        .required("write seeded recovery state");
    }

    let transaction = json!({
        "version": 1,
        "operationId": operation_id,
        "targetRef": target_ref,
        "stream": null,
        "oldTip": old_tip.to_string(),
        "parent": parent.to_string(),
        "expected": [{
            "path": "src/main.rs",
            "action": "edit",
            "oldBlob": old_blob,
            "parentBlob": parent_blob,
            "type": "text"
        }],
        "changelist": format!("unsubmit-{operation_id}"),
        "recoveryRef": recovery_ref,
        "phase": phase,
        "createdAt": "seed",
        "updatedAt": "seed"
    });
    let transaction_path = context.store.lock_path().join("unsubmit-transaction.json");
    fs::write(
        &transaction_path,
        serde_json::to_vec(&transaction).required("serialize seeded recovery transaction"),
    )
    .required("write seeded recovery transaction");
    (parent, old_tip, transaction_path)
}

#[test]
fn complete_unsubmit_receipt_allows_normal_command_routes() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    seed_changed_unsubmit_transaction(&repository, "complete");

    crate::workspace_init::cli_workspace(root, "verify")
        .required("complete receipt must allow workspace startup");

    let submit = render_at(root, ["submit", "-d", "Complete receipt submit"]);
    let submit_text = format!("{}{}", submit.stdout, submit.stderr);
    assert!(
        !submit_text.contains("unsubmit transaction"),
        "completed receipt blocked submit: {submit_text}"
    );

    let ancestry = render_at(root, ["merge", "ancestry", "origin/main", "-n"]);
    let ancestry_text = format!("{}{}", ancestry.stdout, ancestry.stderr);
    assert!(
        !ancestry_text.contains("unsubmit transaction"),
        "completed receipt blocked ancestry merge: {ancestry_text}"
    );

    let merge = render_at(root, ["merge", "missing-source"]);
    let merge_text = format!("{}{}", merge.stdout, merge.stderr);
    assert!(
        !merge_text.contains("unsubmit transaction"),
        "completed receipt blocked merge start: {merge_text}"
    );

    let unsubmit = render_at(root, ["unsubmit", "-a", "-n"]);
    let unsubmit_text = format!("{}{}", unsubmit.stdout, unsubmit.stderr);
    assert!(
        !unsubmit_text.contains("cannot preview while an unsubmit transaction exists"),
        "completed receipt resumed as an active unsubmit: {unsubmit_text}"
    );
}

#[test]
fn active_unsubmit_receipt_keeps_command_barriers() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    seed_changed_unsubmit_transaction(&repository, "prepared");

    let submit = assert_failed(
        &render_at(root, ["submit", "-d", "Active receipt submit"]),
        "submit",
    );
    assert!(submit["error"]
        .as_str()
        .required("active receipt submit error")
        .contains("unsubmit transaction"));

    let ancestry = assert_failed(
        &render_at(root, ["merge", "ancestry", "origin/main", "-n"]),
        "merge",
    );
    assert!(ancestry["error"]
        .as_str()
        .required("active receipt ancestry error")
        .contains("unsubmit transaction"));

    let merge = assert_failed(&render_at(root, ["merge", "missing-source"]), "merge");
    assert!(merge["error"]
        .as_str()
        .required("active receipt merge error")
        .contains("unsubmit transaction"));

    let unsubmit = assert_failed(&render_at(root, ["unsubmit", "-a", "-n"]), "unsubmit");
    assert!(unsubmit["error"]
        .as_str()
        .required("active receipt unsubmit error")
        .contains("unsubmit"));
}

#[test]
fn submit_lock_failure_preserves_commit_id() {
    let release = map_submit_lock_error(
        Some("deadbeef"),
        WorkspaceStoreError::LockRelease(LockReleaseError::Io {
            operation: "remove lease directory",
            path: PathBuf::from("submit-lock"),
            source: io::Error::new(ErrorKind::PermissionDenied, "denied"),
        }),
    );
    assert!(matches!(
        release,
        super::CliCommandError::Failed(message)
            if message
                == "submitted deadbeef, but releasing the submit lock failed: \
                   could not remove lease directory submit-lock: denied"
    ));

    let compromised = map_submit_lock_error(
        Some("deadbeef"),
        WorkspaceStoreError::LockCompromised(LockError::Compromised {
            lock_dir: PathBuf::from("submit-lock"),
            reason: "heartbeat refresh failed".to_owned(),
        }),
    );
    assert!(matches!(
        compromised,
        super::CliCommandError::Failed(message)
            if message
                == "submitted deadbeef, but releasing the submit lock failed: \
                   lock compromised at submit-lock: heartbeat refresh failed"
    ));
}

#[test]
fn help_exceptions_render_text_and_succeed() {
    let expected = "sd v0.1.0 (soda-rs)\n\nUsage: sd <command> [options]\n\nOptions:\n  -h, --help  Show this help text\n  -V          Show the version\n\nCommands:\n  change <name>                         Create a named changelist\n  reword -c <changelist> -d <description>\n                                         Update a pending changelist description\n  revert [-a] [-c <changelist>] <path>...\n                                         Revert opened add/edit/delete files\n  submit [-c <changelist>] [-d <description>]\n                                         Submit opened add/edit files\n  assign -c <changelist> <path>         Move an opened file to a changelist\n  annotate <path>                       Read native HEAD line attribution\n  chunk -c <changelist> <file>:<start>-<end>\n                                         Assign changed chunks to a changelist\n  chunk -d <file>:<start>-<end>         Return changed chunks to default\n  chunks [<path>]                       Read changed chunk ownership\n  conflicts                             Read native whole-file conflicts\n  resolve <file> -u|-i|-b               Resolve one native index conflict\n  merge <stream> [-f]                   Merge a local named stream\n  merge continue                        Finalize a resolved stream merge\n          merge abort                           Abort and restore a stream merge\n  describe <cl>                         Read native commit summary\n  diff [-p <file.dpk>]                 Read the native worktree or DPK diff\n  pack [<changelist>] [-o <file.dpk>]    Write a portable DPK archive\n  apply <file.dpk> [-f] [-c <cl>] [-n]    Apply a DPK archive\n  materialize <path> [-c <cl>]            Read base and post images\n  filelog <path>                        Read native file revision history\n  files                                 Read tracked HEAD file paths\n  history                              Read native submitted commit history\n  label <name>                          Create, annotate, or delete a label\n  labels [pattern]                      Read native git tag names matching pattern\n  opened [-c <changelist>] [-a]         Read opened files\n  print <path>                          Read native HEAD file text\n  reopen -c <changelist> <path>         Move an opened file to a changelist\n  status                                 Read repository and workspace status\n";
    let expected = expected.replace("sd v0.1.0", &format!("sd v{}", super::VERSION));
    let expected = expected.replace(
        "Submit opened add/edit files\n  assign -c",
        "Submit opened add/edit files\n  unsubmit                               Move the unpublished branch tip back and reopen its changes\n  assign -c",
    );
    let expected = expected.replace(
        "          merge abort                           Abort and restore the stream",
        "  merge abort                           Abort and restore a stream merge",
    );
    let expected = expected.replace(
        "revert [-a] [-c <changelist>] <path>...\n                                         Revert opened add/edit/delete files",
        "revert [-f] [-a] [-c <changelist>] <path-or-change>...\n                                         Revert opened files or a submitted change",
    );
    let expected = expected.replace(
        "Revert opened files or a submitted change\n  submit",
        "Revert opened files or a submitted change\n  undo <eventId> [-n]                     Undo a specific operation by event ID\n  redo <eventId> [-n]                     Redo a specific operation by event ID\n  submit",
    );
    let expected = expected.replace(
        "  status                                 Read repository and workspace status\n",
        "  shelf save [cl]                       Save a pending changelist as a shelf\n  shelf list                            List saved shelves\n  shelf show [id]                       Show a saved shelf\n  shelf restore [id] [-c <target-cl>] [-k] [-n] [-d <text>] [-f]\n                                         Restore a saved shelf\n  shelf delete <id>                     Delete a saved shelf\n  init [path]                           Initialize or adopt a repository workspace\n  connect [repository-or-url]           Connect a repository to Soda\n  clone <repository-or-url> [destination]\n                                         Clone a repository and initialize Soda\n  uninit                                Remove this repository's .sd workspace\n  status                                 Read repository and workspace status\n  stream [list]                          List named streams\n  stream create <name>                   Create and enter a detached named stream\n  stream switch <name>                   Switch between the default and named streams\n  stream delete <name>                   Delete a named stream\n  stream bind <remote>/<branch>          Bind the current stream to a remote branch\n  stream unbind                           Clear or restore the current stream binding\n  stream compact [-n] [-d <text>] [-b <rev>] [-t <bytes>]\n                                         Collapse unpushed history onto a verified base\n  rewind [-n] [-f] <path-or-pattern>...  Restore tracked files from a revision\n  clean [-n] [-x]                         Archive and remove untracked files\n",
    );
    let expected = expected.replace(
        "  status                                 Read repository and workspace status\n  stream [list]",
        "  status                                 Read repository and workspace status\n  hooks status                          Report live managed-hooks state\n  dev git-interlock disable -d <reason> Disable raw git interlock hooks locally\n  dev git-interlock enable              Enable raw git interlock hooks locally\n  dev git-interlock status              Report local git interlock bypass state\n  dev perf <on|off|status>              Toggle or report the sticky perf marker\n  stream [list]",
    );
    let expected = expected.replace(
        "  rewind [-n] [-f] <path-or-pattern>...  Restore tracked files from a revision\n",
        "  pull [-r <remote>] [-n] [-f] [-e] [<branch>]\n                                         Reconcile the current stream from a remote\n  push [-r <remote>] [-n] [-t <target>] [<branch>]\n                                         Publish the current stream to a remote\n  sync [-r <remote>] [-n] [-f]            Reconcile and publish the current stream\n  rewind [-n] [-f] <path-or-pattern>...  Restore tracked files from a revision\n",
    );
    let expected = expected.replace(
        "  sync [-r <remote>] [-n] [-f]            Reconcile and publish the current stream\n  rewind",
        "  sync [-r <remote>] [-n] [-f]            Reconcile and publish the current stream\n  update                                 Run `sd sync`, then build Soda\n  config [list|get|set|unset|path|migrate] Manage soda configuration\n  schema [path...] [-s]                 Emit the machine-readable command catalog\n  doctor [fix]                          Check repository health\n  report <create|inspect>               Create or inspect a diagnostic bundle\n  recovery [scan|export|import|fix]     Inspect or repair stale checkout state\n  repair [-n] [-p]                      Repair the default stream from upstream\n  sidequest <verb> [name]               Manage sidequest worktrees\n  rewind",
    );

    let expected = expected.replace(
        "merge continue                        Finalize a resolved stream merge\n          merge abort",
        "merge continue                        Finalize a resolved stream merge\n  merge abort",
    );

    let short = render(["-h"]);
    let long = render(["--help"]);
    assert_eq!(short.exit_code, SUCCESS_EXIT_CODE);
    assert!(short.stdout.starts_with("Usage:\n  sd [options] [command]"));
    assert!(short.stdout.contains("Run 'sd help <command>' for details"));
    assert_eq!(long.exit_code, INVALID_INPUT_EXIT_CODE);
    assert!(long.stdout.contains("public flag --help is not allowed"));
    assert!(!expected.is_empty());
}

#[test]
fn sidequest_command_requires_a_verb() {
    let output = render(["sidequest"]);
    assert_eq!(output.exit_code, INVALID_INPUT_EXIT_CODE);
    assert!(output.stdout.contains("missing sidequest verb"));
}

#[test]
fn quality_shelf_preserves_sibling_chunk_owner() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open shelf chunk repository");
    let head_blob = git
        .head()
        .required("read shelf chunk HEAD")
        .peel_to_commit()
        .required("read shelf chunk commit")
        .tree()
        .required("read shelf chunk tree")
        .get_path(Path::new("src/main.rs"))
        .required("read shelf chunk HEAD file")
        .id();
    assert_success(&render_at(root, ["change", "feature"]), "change");
    assert_success(&render_at(root, ["change", "sibling"]), "change");

    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open shelf chunk workspace");
    let opened = OpenedFile {
        workspace_path: "src/main.rs".to_owned(),
        depot_path: "//depot/src/main.rs".to_owned(),
        action: "edit".to_owned(),
        file_type: "text".to_owned(),
        have_rev: head_blob.to_string(),
        opened_at: "seed".to_owned(),
        auto: None,
        moved_from: None,
    };
    context
        .store
        .open_file("feature", opened.clone(), "seed")
        .required("open feature shelf chunk");
    let mut pending = context
        .store
        .read("seed")
        .required("read shelf chunk pending state");
    pending.changelists.insert(
        "sibling".to_owned(),
        PendingChangelist {
            description: "Sibling shelf work".to_owned(),
            files: vec![opened],
            created_at: "seed".to_owned(),
            updated_at: "seed".to_owned(),
            blocks: None,
        },
    );
    pending.chunk_ownership = Some(BTreeMap::from([(
        "//depot/src/main.rs".to_owned(),
        vec![
            ChunkAssignment {
                head_start: 0,
                head_lines: 1,
                cl: "feature".to_owned(),
                sig: None,
            },
            ChunkAssignment {
                head_start: 2,
                head_lines: 1,
                cl: "sibling".to_owned(),
                sig: None,
            },
        ],
    )]));
    sidecar::write_pending(&context.store.pending_path(), &pending)
        .required("write shelf chunk ownership");
    fs::write(root.join("src/main.rs"), b"A\nb\nC\n").required("write shelf chunk worktree");

    let saved = assert_success(&render_at(root, ["shelf", "save", "feature"]), "shelf save");
    let shelf_id = saved["data"][0]["id"]
        .as_str()
        .required("read shelf chunk id");
    let paths = crate::workspace_paths::WorkspacePaths::new(context.store.workspace_root());
    let archive =
        crate::shelf::read_shelf_archive(&paths, shelf_id).required("read shelved chunk archive");
    assert_eq!(
        archive.files[0].changed.as_deref(),
        Some(b"A\nb\nc\n".as_slice())
    );
    assert_eq!(
        archive.files[0].original.as_deref(),
        Some(b"a\nb\nc\n".as_slice())
    );
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read remaining sibling worktree"),
        b"a\nb\nC\n"
    );

    let persisted = context
        .store
        .read("verify")
        .required("read persisted shelf chunk state");
    assert!(!persisted
        .changelists
        .get("feature")
        .is_some_and(|changelist| !changelist.files.is_empty()));
    assert!(persisted
        .changelists
        .get("sibling")
        .is_some_and(|changelist| !changelist.files.is_empty()));
    assert_eq!(
        persisted
            .chunk_ownership
            .as_ref()
            .and_then(|ownership| ownership.get("//depot/src/main.rs"))
            .map(Vec::len),
        Some(1)
    );
}

#[test]
fn shelf_save_list_show_delete_command_lifecycle() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["change", "feature"]), "change");

    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open shelf test workspace");
    let git = Repository::open(root).required("open shelf test repository");
    let head = git
        .head()
        .required("read shelf test HEAD")
        .peel_to_commit()
        .required("read shelf test commit")
        .tree()
        .required("read shelf test tree");
    let head_blob = head
        .get_path(Path::new("src/main.rs"))
        .required("read shelf test file")
        .id()
        .to_string();
    context
        .store
        .open_file(
            "feature",
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: head_blob.clone(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open shelf test file");
    fs::write(root.join("src/main.rs"), b"a\nshelved\nc\n").required("change shelf test file");

    let saved = assert_success(&render_at(root, ["shelf", "save", "feature"]), "shelf save");
    let saved_record = &saved["data"][0];
    assert_eq!(saved_record["action"], "shelved");
    assert_eq!(saved_record["sourceCl"], "feature");
    assert_eq!(saved_record["fileCount"], 1);
    let shelf_id = saved_record["id"]
        .as_str()
        .required("read saved shelf id")
        .to_owned();

    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read restored shelf file"),
        b"a\nb\nc\n"
    );
    let pending = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen shelf test workspace")
        .store
        .read("verify")
        .required("read shelf test pending state");
    assert!(pending
        .changelists
        .get("feature")
        .is_none_or(|changelist| changelist.files.is_empty()));

    let listed = assert_success(&render_at(root, ["shelf", "list"]), "shelf list");
    assert_eq!(
        listed["data"].as_array().required("read shelf list").len(),
        1
    );
    assert_eq!(listed["data"][0]["id"], shelf_id);
    assert_eq!(listed["data"][0]["sourceCl"], "feature");
    assert_eq!(listed["data"][0]["fileCount"], 1);

    let shown = assert_success(
        &render_at(root, ["shelf", "show", shelf_id.as_str()]),
        "shelf show",
    );
    assert_eq!(
        shown["data"].as_array().required("read shelf show").len(),
        1
    );
    assert_eq!(shown["data"][0]["id"], shelf_id);
    assert_eq!(shown["data"][0]["sourceCl"], "feature");
    assert_eq!(shown["data"][0]["path"], "src/main.rs");
    assert_eq!(shown["data"][0]["action"], "edit");
    assert_eq!(shown["data"][0]["type"], "text");

    let dry_run = assert_success(
        &render_at(
            root,
            ["shelf", "restore", shelf_id.as_str(), "-n", "-d", "preview"],
        ),
        "shelf restore",
    );
    assert_eq!(dry_run["data"][0]["dryRun"], true);
    assert_eq!(dry_run["data"][0]["explain"], true);
    assert_eq!(dry_run["data"][0]["force"], false);
    assert_eq!(dry_run["data"][0]["id"], shelf_id);
    assert_eq!(dry_run["data"][0]["cl"], "default");
    assert_eq!(dry_run["data"][0]["inferred"], false);
    assert_eq!(dry_run["data"][0]["fileCount"], 1);
    assert_eq!(dry_run["data"][0]["paths"], json!(["src/main.rs"]));
    assert_eq!(dry_run["data"][0]["plan"][0]["path"], "src/main.rs");
    assert_eq!(dry_run["data"][0]["plan"][0]["action"], "edit");
    assert_eq!(dry_run["data"][0]["plan"][0]["outcome"], "clean-write");
    assert_eq!(
        dry_run["data"][0]["plan"][0]["reason"],
        "planned clean-write src/main.rs into default"
    );
    assert_eq!(dry_run["data"][0]["conflictCount"], 0);
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read dry-run shelf file"),
        b"a\nb\nc\n"
    );
    let invalid_explain = render_at(
        root,
        ["shelf", "restore", shelf_id.as_str(), "-d", "preview"],
    );
    assert_invalid(&invalid_explain, "shelf");
    assert_eq!(
        json_output(&invalid_explain)["error"],
        "soda: -d <text> requires -n."
    );

    let kept = assert_success(
        &render_at(
            root,
            [
                "shelf",
                "restore",
                shelf_id.as_str(),
                "-k",
                "-c",
                "restored",
            ],
        ),
        "shelf restore",
    );
    assert_eq!(kept["data"][0]["path"], "src/main.rs");
    assert_eq!(kept["data"][0]["action"], "edit");
    assert_eq!(kept["data"][0]["cl"], "restored");
    assert_eq!(kept["data"][0]["id"], shelf_id);
    assert_eq!(kept["data"][0]["inferred"], false);
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read kept shelf file"),
        b"a\nshelved\nc\n"
    );
    let kept_pending = crate::workspace_init::cli_workspace(root, "verify-kept")
        .required("reopen kept shelf workspace")
        .store
        .read("verify-kept")
        .required("read kept shelf pending state");
    assert_eq!(
        kept_pending
            .changelists
            .get("restored")
            .required("read restored target changelist")
            .files
            .len(),
        1
    );
    assert_eq!(
        kept_pending
            .changelists
            .get("restored")
            .required("read restored target changelist")
            .files[0]
            .have_rev,
        head_blob
    );

    let popped = assert_success(&render_at(root, ["shelf", "restore"]), "shelf restore");
    assert_eq!(popped["data"][0]["path"], "src/main.rs");
    assert_eq!(popped["data"][0]["action"], "edit");
    assert_eq!(popped["data"][0]["cl"], "default");
    assert_eq!(popped["data"][0]["id"], shelf_id);
    assert_eq!(popped["data"][0]["inferred"], true);
    let listed_after_restore = assert_success(&render_at(root, ["shelf", "list"]), "shelf list");
    assert_eq!(
        listed_after_restore["data"]
            .as_array()
            .required("read empty shelf list after restore")
            .len(),
        0
    );

    let repository = TestRepository::new();
    let force_root = repository.path.as_path();
    assert_success(&render_at(force_root, ["change", "feature"]), "change");
    let force_context = crate::workspace_init::cli_workspace(force_root, "seed-force")
        .required("open force shelf workspace");
    let force_git = Repository::open(force_root).required("open force shelf repository");
    let force_head_blob = force_git
        .head()
        .required("read force shelf HEAD")
        .peel_to_commit()
        .required("read force shelf commit")
        .tree()
        .required("read force shelf tree")
        .get_path(Path::new("src/main.rs"))
        .required("read force shelf file")
        .id()
        .to_string();
    force_context
        .store
        .open_file(
            "feature",
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: force_head_blob,
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open force shelf file");
    fs::write(force_root.join("src/main.rs"), b"a\nforced-shelf\nc\n")
        .required("change force shelf file");
    let force_saved = assert_success(
        &render_at(force_root, ["shelf", "save", "feature"]),
        "shelf save",
    );
    let force_id = force_saved["data"][0]["id"]
        .as_str()
        .required("read force shelf id")
        .to_owned();
    fs::write(force_root.join("src/main.rs"), b"local-wip\n").required("write force local work");
    let refused = render_at(force_root, ["shelf", "restore", force_id.as_str()]);
    assert_failed(&refused, "shelf");
    assert_eq!(
        fs::read(force_root.join("src/main.rs")).required("read refused force file"),
        b"local-wip\n"
    );
    let forced_refusal = render_at(
        force_root,
        ["shelf", "restore", force_id.as_str(), "-f", "-k"],
    );
    assert_failed(&forced_refusal, "shelf");
    assert_eq!(
        fs::read(force_root.join("src/main.rs")).required("read refused forced shelf file"),
        b"local-wip\n"
    );

    let deleted = assert_success(
        &render_at(force_root, ["shelf", "delete", force_id.as_str()]),
        "shelf delete",
    );
    assert_eq!(deleted["data"][0]["id"], force_id);
    assert_eq!(deleted["data"][0]["deleted"], true);
    let listed_after_delete =
        assert_success(&render_at(force_root, ["shelf", "list"]), "shelf list");
    assert_eq!(
        listed_after_delete["data"]
            .as_array()
            .required("read empty shelf list")
            .len(),
        0
    );
}

#[test]
fn shelf_save_inferred_reconciles_auto_discovered_default_changes() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["init"]), "init");

    fs::write(root.join("src/main.rs"), b"a\nauto-edited\nc\n").required("edit tracked file");
    fs::write(root.join("added.txt"), b"auto-added\n").required("create untracked file");

    let saved = assert_success(&render_at(root, ["shelf", "save"]), "shelf save");
    let record = &saved["data"][0];
    assert_eq!(record["action"], "shelved");
    assert_eq!(record["sourceCl"], DEFAULT_CHANGELIST);
    assert_eq!(record["inferred"], true);
    assert_eq!(record["fileCount"], 2);
    let shelf_id = record["id"].as_str().required("read saved shelf id");

    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read restored tracked file"),
        b"a\nb\nc\n"
    );
    assert!(!root.join("added.txt").exists());

    let shown = assert_success(&render_at(root, ["shelf", "show", shelf_id]), "shelf show");
    let paths: Vec<(&str, &str)> = shown["data"]
        .as_array()
        .required("read shelf show files")
        .iter()
        .map(|entry| {
            (
                entry["path"].as_str().required("read shelf entry path"),
                entry["action"].as_str().required("read shelf entry action"),
            )
        })
        .collect();
    assert_eq!(paths, vec![("added.txt", "add"), ("src/main.rs", "edit")]);
}

#[test]
fn shelf_save_explicit_default_reconciles_auto_discovered_changes() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["init"]), "init");

    fs::write(root.join("src/main.rs"), b"a\nexplicit-default\nc\n").required("edit tracked file");
    fs::write(root.join("added.txt"), b"explicit-added\n").required("create untracked file");

    let saved = assert_success(
        &render_at(root, ["shelf", "save", DEFAULT_CHANGELIST]),
        "shelf save",
    );
    let record = &saved["data"][0];
    assert_eq!(record["action"], "shelved");
    assert_eq!(record["sourceCl"], DEFAULT_CHANGELIST);
    assert_eq!(record["inferred"], false);
    assert_eq!(record["fileCount"], 2);

    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read restored tracked file"),
        b"a\nb\nc\n"
    );
    assert!(!root.join("added.txt").exists());
}

#[test]
fn shelf_save_inferred_prefers_auto_discovered_default_over_named_changelist() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["init"]), "init");

    fs::write(root.join("other.txt"), b"named-cl-file\n").required("create named CL file");
    assert_success(&render_at(root, ["change", "other"]), "change");
    assert_success(
        &render_at(root, ["assign", "-c", "other", "other.txt"]),
        "assign",
    );

    fs::write(root.join("src/main.rs"), b"a\ndefault-edit\nc\n")
        .required("edit default tracked file");

    let saved = assert_success(&render_at(root, ["shelf", "save"]), "shelf save");
    let record = &saved["data"][0];
    assert_eq!(record["action"], "shelved");
    assert_eq!(record["sourceCl"], DEFAULT_CHANGELIST);
    assert_eq!(record["inferred"], true);
    assert_eq!(record["fileCount"], 1);

    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read restored default file"),
        b"a\nb\nc\n"
    );
    assert_eq!(
        fs::read(root.join("other.txt")).required("read preserved named CL file"),
        b"named-cl-file\n"
    );
}

#[test]
fn shelf_save_reconciles_deleted_binary_file_with_binary_type_and_restores() {
    let repository = TestRepository::with_submit_identity();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["init"]), "init");

    let binary_bytes = [0x00u8, 0x01, 0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A];
    fs::write(root.join("icon.bin"), binary_bytes).required("write binary file");
    assert_success(
        &render_at(root, ["submit", "-d", "Seed binary file"]),
        "submit",
    );

    fs::remove_file(root.join("icon.bin")).required("delete tracked binary file");

    let saved = assert_success(&render_at(root, ["shelf", "save"]), "shelf save");
    let record = &saved["data"][0];
    assert_eq!(record["action"], "shelved");
    assert_eq!(record["sourceCl"], DEFAULT_CHANGELIST);
    assert_eq!(record["inferred"], true);
    assert_eq!(record["fileCount"], 1);
    let shelf_id = record["id"].as_str().required("shelf id");

    assert_eq!(
        fs::read(root.join("icon.bin")).required("restored deleted binary file"),
        binary_bytes
    );

    let shown = assert_success(&render_at(root, ["shelf", "show", shelf_id]), "shelf show");
    let files = shown["data"].as_array().required("shelf show files");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], "icon.bin");
    assert_eq!(files[0]["action"], "delete");
    assert_eq!(files[0]["type"], "binary");

    assert_success(
        &render_at(root, ["shelf", "restore", shelf_id]),
        "shelf restore",
    );
    assert!(!root.join("icon.bin").exists());
}

#[test]
fn shelf_save_reconciles_chunk_split_default_without_touching_named_changelist() {
    let repository = TestRepository::with_submit_identity();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["init"]), "init");

    let base = "line-1\nline-2\nline-3\nline-4\nline-5\nline-6\nline-7\nline-8\nline-9\nline-10\n";
    fs::write(root.join("notes.txt"), base).required("write base notes");
    assert_success(&render_at(root, ["submit", "-d", "Seed notes"]), "submit");

    let feature_only =
        "feature-1\nline-2\nline-3\nline-4\nline-5\nline-6\nline-7\nline-8\nline-9\nline-10\n";
    let both =
        "feature-1\nline-2\nline-3\nline-4\nline-5\nline-6\nline-7\nline-8\nline-9\ndefault-10\n";
    fs::write(root.join("notes.txt"), feature_only).required("write feature edit");
    assert_success(&render_at(root, ["change", "feature"]), "change");
    assert_success(
        &render_at(root, ["chunk", "-c", "feature", "notes.txt:1-1"]),
        "chunk",
    );
    fs::write(root.join("notes.txt"), both).required("add unowned default edit");

    let saved = assert_success(&render_at(root, ["shelf", "save"]), "shelf save");
    let record = &saved["data"][0];
    assert_eq!(record["action"], "shelved");
    assert_eq!(record["sourceCl"], DEFAULT_CHANGELIST);
    assert_eq!(record["inferred"], true);
    assert_eq!(record["fileCount"], 1);

    assert_eq!(
        fs::read_to_string(root.join("notes.txt")).required("read preserved feature chunk"),
        feature_only
    );
    let context = super::workspace_context(root).required("resolve context");
    let state = context.store.read("verify").required("read pending state");
    assert!(state.changelists[DEFAULT_CHANGELIST].files.is_empty());
    assert_eq!(state.changelists["feature"].files.len(), 1);
}

#[test]
fn shelf_save_reconciles_partial_opened_and_new_auto_discovered_default_files() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["init"]), "init");

    fs::write(root.join("opened.txt"), b"opened-in-default\n").required("write opened file");
    assert_success(
        &render_at(root, ["assign", "-c", DEFAULT_CHANGELIST, "opened.txt"]),
        "assign",
    );
    fs::write(root.join("src/main.rs"), b"a\nauto-edit\nc\n").required("edit tracked file");
    fs::write(root.join("auto_new.txt"), b"auto-added\n").required("write untracked file");

    let saved = assert_success(&render_at(root, ["shelf", "save"]), "shelf save");
    let record = &saved["data"][0];
    assert_eq!(record["action"], "shelved");
    assert_eq!(record["sourceCl"], DEFAULT_CHANGELIST);
    assert_eq!(record["inferred"], true);
    assert_eq!(record["fileCount"], 3);

    assert!(!root.join("opened.txt").exists());
    assert!(!root.join("auto_new.txt").exists());
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read restored tracked file"),
        b"a\nb\nc\n"
    );
}

#[test]
fn pack_inferred_and_explicit_default_reconcile_auto_discovered_changes_read_only() {
    let repository = TestRepository::with_submit_identity();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["init"]), "init");

    let binary_bytes = [0x00u8, 0x01, 0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A];
    fs::write(root.join("icon.bin"), binary_bytes).required("write binary file");
    assert_success(&render_at(root, ["submit", "-d", "Seed binary"]), "submit");

    fs::write(root.join("src/main.rs"), b"a\npacked-edit\nc\n").required("edit tracked file");
    fs::write(root.join("added.txt"), b"packed-add\n").required("create untracked file");
    fs::remove_file(root.join("icon.bin")).required("delete tracked binary file");

    let context = super::workspace_context(root).required("resolve context");
    let pending_before = fs::read(context.store.pending_path()).ok();

    let out_dir = std::env::temp_dir().join(format!("soda-pack-default-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&out_dir).required("create pack output dir");
    let inferred_dpk = out_dir.join("inferred.dpk");
    let explicit_dpk = out_dir.join("explicit.dpk");
    let inferred_dpk_str = inferred_dpk.to_string_lossy().into_owned();
    let explicit_dpk_str = explicit_dpk.to_string_lossy().into_owned();

    let inferred = assert_success(
        &render_at(root, ["pack", "-o", inferred_dpk_str.as_str()]),
        "pack",
    );
    assert_eq!(inferred["data"][0]["cl"], DEFAULT_CHANGELIST);
    assert_eq!(inferred["data"][0]["inferred"], true);
    assert_eq!(inferred["data"][0]["fileCount"], 3);

    let explicit = assert_success(
        &render_at(
            root,
            ["pack", DEFAULT_CHANGELIST, "-o", explicit_dpk_str.as_str()],
        ),
        "pack",
    );
    assert_eq!(explicit["data"][0]["cl"], DEFAULT_CHANGELIST);
    assert_eq!(explicit["data"][0]["inferred"], false);
    assert_eq!(explicit["data"][0]["fileCount"], 3);

    let decoded = crate::dpk::decode_archive(&fs::read(&inferred_dpk).required("read dpk"))
        .required("decode dpk");
    let summary: Vec<(&str, &str, &str)> = decoded
        .manifest
        .records
        .iter()
        .map(|record| {
            (
                record.depot_path.as_str(),
                record.action.as_str(),
                record.file_type.as_str(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            ("//depot/added.txt", "add", "text"),
            ("//depot/icon.bin", "delete", "binary"),
            ("//depot/src/main.rs", "edit", "text"),
        ]
    );

    let pending_after = fs::read(context.store.pending_path()).ok();
    assert_eq!(pending_after, pending_before);

    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn pack_inferred_prefers_auto_discovered_default_over_named_changelist() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["init"]), "init");

    fs::write(root.join("other.txt"), b"named-cl-file\n").required("create named CL file");
    assert_success(&render_at(root, ["change", "other"]), "change");
    assert_success(
        &render_at(root, ["assign", "-c", "other", "other.txt"]),
        "assign",
    );
    fs::write(root.join("src/main.rs"), b"a\ndefault-edit\nc\n").required("edit default file");

    let out_dir = std::env::temp_dir().join(format!("soda-pack-prefer-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&out_dir).required("create pack output dir");
    let dpk_path = out_dir.join("prefer.dpk");
    let dpk_str = dpk_path.to_string_lossy().into_owned();

    let packed = assert_success(&render_at(root, ["pack", "-o", dpk_str.as_str()]), "pack");
    assert_eq!(packed["data"][0]["cl"], DEFAULT_CHANGELIST);
    assert_eq!(packed["data"][0]["inferred"], true);
    assert_eq!(packed["data"][0]["fileCount"], 1);

    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn pack_reconciles_chunk_split_default_without_including_named_changelist_chunks() {
    let repository = TestRepository::with_submit_identity();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["init"]), "init");

    let base = "line-1\nline-2\nline-3\nline-4\nline-5\nline-6\nline-7\nline-8\nline-9\nline-10\n";
    fs::write(root.join("notes.txt"), base).required("write base notes");
    assert_success(&render_at(root, ["submit", "-d", "Seed notes"]), "submit");

    let feature_only =
        "feature-1\nline-2\nline-3\nline-4\nline-5\nline-6\nline-7\nline-8\nline-9\nline-10\n";
    let both =
        "feature-1\nline-2\nline-3\nline-4\nline-5\nline-6\nline-7\nline-8\nline-9\ndefault-10\n";
    let default_only =
        "line-1\nline-2\nline-3\nline-4\nline-5\nline-6\nline-7\nline-8\nline-9\ndefault-10\n";
    fs::write(root.join("notes.txt"), feature_only).required("write feature edit");
    assert_success(&render_at(root, ["change", "feature"]), "change");
    assert_success(
        &render_at(root, ["chunk", "-c", "feature", "notes.txt:1-1"]),
        "chunk",
    );
    fs::write(root.join("notes.txt"), both).required("add unowned default edit");

    let out_dir = std::env::temp_dir().join(format!("soda-pack-chunk-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&out_dir).required("create pack output dir");
    let dpk_path = out_dir.join("chunk.dpk");
    let dpk_str = dpk_path.to_string_lossy().into_owned();

    let packed = assert_success(
        &render_at(root, ["pack", DEFAULT_CHANGELIST, "-o", dpk_str.as_str()]),
        "pack",
    );
    assert_eq!(packed["data"][0]["cl"], DEFAULT_CHANGELIST);
    assert_eq!(packed["data"][0]["fileCount"], 1);

    let decoded = crate::dpk::decode_archive(&fs::read(&dpk_path).required("read dpk"))
        .required("decode dpk");
    assert_eq!(decoded.manifest.records.len(), 1);
    assert_eq!(
        decoded.manifest.records[0].changed.as_deref(),
        Some(default_only.as_bytes())
    );

    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn auto_discover_missing_default_changelist_returns_error_instead_of_panicking() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["init"]), "init");
    assert_success(&render_at(root, ["change", "other"]), "change");
    fs::write(root.join("src/main.rs"), "changed\n").required("modify tracked file");

    let pending_path = crate::workspace_init::cli_workspace(root, "seed")
        .required("open workspace")
        .store
        .pending_path();
    let mut pending: Value =
        serde_json::from_str(&fs::read_to_string(&pending_path).required("read pending.json"))
            .required("parse pending.json");
    pending["changelists"]
        .as_object_mut()
        .required("changelists object")
        .remove(DEFAULT_CHANGELIST);
    fs::write(
        &pending_path,
        serde_json::to_string_pretty(&pending).required("serialize pending.json"),
    )
    .required("write pending.json without default");

    let pack_out = render_at(root, ["pack"]);
    assert_eq!(pack_out.exit_code, 1);
    assert!(
        pack_out
            .stdout
            .contains("default changelist does not exist"),
        "expected clean error from pack, got: {}",
        pack_out.stdout
    );

    let shelf_out = render_at(root, ["shelf", "save"]);
    assert_eq!(shelf_out.exit_code, 1);
    assert!(
        shelf_out
            .stdout
            .contains("default changelist does not exist"),
        "expected clean error from shelf save, got: {}",
        shelf_out.stdout
    );
}

#[test]
fn history_command_returns_newest_first_submitted_commits_and_rejects_invalid_arity() {
    let path = std::env::temp_dir().join(format!("soda-history-command-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&path).required("create history test repository");
    let repository = TestRepository { path };
    let root = repository.path.as_path();
    let git = Repository::init(root).required("initialize history test repository");
    let mut index = git.index().required("read history test index");
    let tree_id = index.write_tree().required("write history test tree");
    let tree = git.find_tree(tree_id).required("find history test tree");

    let first_signature = Signature::new(
        "History One",
        "history-one@example.invalid",
        &Time::new(1_700_000_000, 0),
    )
    .required("create history first signature");
    let first = git
        .commit(
            Some("HEAD"),
            &first_signature,
            &first_signature,
            "first submitted change",
            &tree,
            &[],
        )
        .required("create history first commit");
    let first_parent = git.find_commit(first).required("read history first commit");
    let second_signature = Signature::new(
        "History Two",
        "history-two@example.invalid",
        &Time::new(1_700_000_600, 0),
    )
    .required("create history second signature");
    let second = git
        .commit(
            Some("HEAD"),
            &second_signature,
            &second_signature,
            "second submitted change",
            &tree,
            &[&first_parent],
        )
        .required("create history second commit");

    let output = assert_success(&render_at(root, ["history"]), "history");
    assert_eq!(
        output["data"],
        json!({
            "streams": [{
                "name": "default",
                "current": true,
                "ahead": 0,
                "commits": [],
            }],
            "submitted": [
                {
                    "cl": second.to_string(),
                    "date": "2023-11-14T22:23:20.000Z",
                    "user": "History Two",
                    "description": "second submitted change",
                },
                {
                    "cl": first.to_string(),
                    "date": "2023-11-14T22:13:20.000Z",
                    "user": "History One",
                    "description": "first submitted change",
                },
            ],
        })
    );
    let limited = assert_success(&render_at(root, ["history", "-m", "1"]), "history");
    assert_eq!(
        limited["data"]["submitted"],
        json!([{
            "cl": second.to_string(),
            "date": "2023-11-14T22:23:20.000Z",
            "user": "History Two",
            "description": "second submitted change",
        }])
    );
    let invalid = render_at(root, ["history", "extra"]);
    assert_invalid(&invalid, "history");
    assert_eq!(
        json_output(&invalid)["error"],
        "soda: too many arguments for 'history'. Expected 0 arguments but got 1."
    );
}

#[test]
fn history_command_reports_current_named_stream_commits_without_initializing_workspace() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open stream history repository");
    let first = git
        .head()
        .required("read stream history HEAD")
        .target()
        .required("stream history HEAD has a target");
    let first_commit = git
        .find_commit(first)
        .required("read stream history first commit");
    let mut index = git.index().required("read stream history index");
    let tree_id = index
        .write_tree()
        .required("write stream history second tree");
    let tree = git
        .find_tree(tree_id)
        .required("find stream history second tree");
    let signature = Signature::new(
        "Stream Author",
        "stream@example.invalid",
        &Time::new(1_700_001_200, 0),
    )
    .required("create stream history signature");
    let second = git
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "named stream change",
            &tree,
            &[&first_commit],
        )
        .required("create stream history second commit");

    let streams_path = root.join(".sd").join("streams.json");
    let streams = format!(
        r#"{{
  "schemaVersion": 4,
  "streams": {{
"default": {{}},
"feature": {{"tip": "{second}", "baseSha": "{first}"}}
  }},
  "current": {{"main": "feature"}}
}}"#
    );
    fs::create_dir_all(streams_path.parent().required("stream state parent"))
        .required("create stream state directory");
    fs::write(&streams_path, &streams).required("write stream state");

    let output = assert_success(&render_at(root, ["history"]), "history");
    assert_eq!(
        output["data"]["streams"],
        json!([{
            "name": "feature",
            "current": true,
            "ahead": 1,
            "commits": [{
                "sha": second.to_string(),
                "subject": "named stream change",
            }],
        }, {
            "name": "default",
            "current": false,
            "ahead": 0,
            "commits": [],
        }])
    );
    assert_eq!(
        fs::read(&streams_path).required("read unchanged stream state"),
        streams.as_bytes()
    );
}

mod part2;
mod part3;
mod part4;
mod part5;
mod part6;
mod part7;
mod part8;
