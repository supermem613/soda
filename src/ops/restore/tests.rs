use super::{
    restore_history_transaction, restore_snapshot_payload, HistoryRestoreExecutionError,
    SnapshotRestoreError, SnapshotRestoreInput, SnapshotRestoreReport,
};
use crate::sidecar::{OpenedFile, PendingChangelist, PendingState};
use crate::snapshot::{capture_snapshot, SnapshotCaptureInput};
use crate::test_support::{Required, RequiredErr};
use crate::undo::{
    begin_history_restore_with_drift, read_snapshot_manifest, snapshot_path, undo_history_path,
    write_history, write_snapshot_manifest, HistoryDirection, HistoryMoveError,
    HistoryRestoreTransactionError, SnapshotLabel, SnapshotManifest, UndoHistory, UndoOperation,
    UndoSnapshotRef, UndoStatus, UNDO_VERSION,
};
use git2::{Oid, Repository, Signature};
use indexmap::IndexMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

fn test_root(name: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from("target").join("restore-tests").join(format!(
        "{name}-{}",
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    if root.exists() {
        fs::remove_dir_all(&root).required("clean test root");
    }
    fs::create_dir_all(&root).required("create test root");
    root
}

fn pending_with_delete(path: &Path) -> PendingState {
    PendingState {
        version: 2,
        changelists: IndexMap::from([(
            "default".to_owned(),
            PendingChangelist {
                description: "restore".to_owned(),
                files: vec![OpenedFile {
                    workspace_path: path.to_string_lossy().into_owned(),
                    depot_path: "//depot/src/deleted.rs".to_owned(),
                    action: "delete".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "2026-09-09T00:00:00Z".to_owned(),
                    auto: None,
                    moved_from: None,
                }],
                created_at: "2026-09-09T00:00:00Z".to_owned(),
                updated_at: "2026-09-09T00:00:00Z".to_owned(),
                blocks: None,
            },
        )]),
        chunk_ownership: None,
        ownership: None,
        transition: None,
    }
}

fn manifest(snapshot: &Path) -> SnapshotManifest {
    let file = snapshot.to_string_lossy().into_owned();
    SnapshotManifest {
        version: crate::undo::SNAPSHOT_VERSION,
        kind: crate::undo::SNAPSHOT_KIND.to_owned(),
        created_at: "2026-09-09T00:00:00Z".to_owned(),
        repo_root: "repo".to_owned(),
        worktree: "default".to_owned(),
        head: None,
        ref_name: None,
        state_hash: "state".to_owned(),
        workspace_files: vec![UndoSnapshotRef {
            file: file.clone(),
            rel: "workspace/streams.json".to_owned(),
            state_hash: "streams".to_owned(),
        }],
        worktree_files: vec![UndoSnapshotRef {
            file: file.clone(),
            rel: "worktree/src/main.rs".to_owned(),
            state_hash: "main".to_owned(),
        }],
        deleted_worktree_files: Vec::new(),
        sidequests: vec![UndoSnapshotRef {
            file,
            rel: "sidequests.json".to_owned(),
            state_hash: "sidequests".to_owned(),
        }],
    }
}

fn transaction_snapshot(
    root: &Path,
    name: &str,
    contents: &[u8],
    state_hash: &str,
) -> (PathBuf, UndoSnapshotRef) {
    let snapshot = root.join(name);
    fs::create_dir_all(snapshot.join("worktree")).required("create transaction snapshot");
    fs::write(snapshot.join("worktree").join("state.txt"), contents)
        .required("write transaction snapshot payload");
    let reference = UndoSnapshotRef {
        file: snapshot.to_string_lossy().into_owned(),
        rel: "worktree/state.txt".to_owned(),
        state_hash: state_hash.to_owned(),
    };
    write_snapshot_manifest(
        &snapshot,
        &SnapshotManifest {
            version: crate::undo::SNAPSHOT_VERSION,
            kind: crate::undo::SNAPSHOT_KIND.to_owned(),
            created_at: "2026-09-09T00:00:00Z".to_owned(),
            repo_root: root.to_string_lossy().into_owned(),
            worktree: "default".to_owned(),
            head: None,
            ref_name: None,
            state_hash: state_hash.to_owned(),
            workspace_files: Vec::new(),
            worktree_files: vec![reference.clone()],
            deleted_worktree_files: Vec::new(),
            sidequests: Vec::new(),
        },
    )
    .required("write transaction snapshot manifest");
    (snapshot, reference)
}

#[test]
fn history_restore_drift_uses_before_image_then_consumes_stash_for_redo() {
    let root = test_root("transaction-drift");
    let workspace = root.join("workspace");
    let repo = root.join("repo");
    let history_path = root.join("history.json");
    let lock_dir = root.join("lock");
    fs::create_dir_all(&workspace).required("create drift workspace");
    fs::create_dir_all(&repo).required("create drift repo");
    let (before_snapshot, before_ref) =
        transaction_snapshot(&root, "before", b"before image", "recorded-before");
    let (current_snapshot, current_ref) =
        transaction_snapshot(&root, "current", b"current image", "current-drift");
    let operation = UndoOperation {
        event_id: "event-1".to_owned(),
        command: "edit".to_owned(),
        argv: Vec::new(),
        worktree: "default".to_owned(),
        status: UndoStatus::Ok,
        recorded_at: "2026-09-09T00:00:00Z".to_owned(),
        before: before_ref,
        after: UndoSnapshotRef {
            file: current_snapshot.to_string_lossy().into_owned(),
            rel: "worktree/state.txt".to_owned(),
            state_hash: "recorded-after".to_owned(),
        },
        worktree_extra: None,
        extra: Default::default(),
        stash: None,
    };
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: Default::default(),
            undo: vec![operation],
            redo: Vec::new(),
            stashes: None,
        },
    )
    .required("write drift history");

    let (report, moved) = restore_history_transaction(
        begin_history_restore_with_drift(
            &history_path,
            &lock_dir,
            HistoryDirection::Undo,
            "event-1",
            "current-drift",
            Some(current_ref.clone()),
        )
        .required("begin drifted undo"),
        &SnapshotRestoreInput {
            snapshot_dir: &before_snapshot,
            workspace_root: &workspace,
            repo_root: &repo,
            pending: &empty_pending(),
            sidequests_path: None,
        },
    )
    .required("restore drifted undo");

    assert_eq!(report.worktree_files, 1);
    assert_eq!(
        fs::read(repo.join("state.txt")).required("read undo payload"),
        b"before image"
    );
    assert_eq!(moved.stash, Some(current_ref.clone()));
    assert_eq!(
        crate::undo::read_history(&history_path)
            .required("read drifted undo history")
            .redo[0]
            .stash,
        Some(current_ref.clone())
    );

    let (report, moved) = restore_history_transaction(
        begin_history_restore_with_drift(
            &history_path,
            &lock_dir,
            HistoryDirection::Redo,
            "event-1",
            "recorded-before",
            None,
        )
        .required("begin stash redo"),
        &SnapshotRestoreInput {
            snapshot_dir: &current_snapshot,
            workspace_root: &workspace,
            repo_root: &repo,
            pending: &empty_pending(),
            sidequests_path: None,
        },
    )
    .required("restore stash redo");

    assert_eq!(report.worktree_files, 1);
    assert_eq!(
        fs::read(repo.join("state.txt")).required("read redo payload"),
        b"current image"
    );
    assert!(moved.stash.is_none());
    assert!(crate::undo::read_history(&history_path)
        .required("read stash redo history")
        .redo
        .is_empty());
    assert_eq!(
        crate::undo::read_history(&history_path)
            .required("read completed redo history")
            .undo[0]
            .stash,
        None
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn history_restore_drift_captures_live() {
    let fixture = GitFixture::new("transaction-drift-live");
    let root = fixture
        .root
        .parent()
        .required("fixture root parent")
        .to_path_buf();
    let workspace = root.join("workspace");
    let history_path = undo_history_path(&workspace);
    let lock_dir = root.join("lock");
    let before_snapshot = root.join("before");
    let probe_snapshot = root.join("probe");
    let current_snapshot =
        snapshot_path(&workspace, "event-live", SnapshotLabel::Current).required("current path");
    fs::create_dir_all(&workspace).required("create live workspace");
    let pending = empty_pending();
    let head = fixture.second_head.to_string();

    fs::write(fixture.root.join("tracked.txt"), b"before image").required("write before image");
    let before_manifest = capture_snapshot(
        &before_snapshot,
        &SnapshotCaptureInput {
            workspace_root: &workspace,
            repo_root: &fixture.root,
            worktree: "default",
            head: Some(&head),
            ref_name: Some("refs/heads/main"),
            created_at: "2026-09-14T20:40:02Z",
            pending: &pending,
            sidequests_json: b"",
            state_info: None,
        },
    )
    .required("capture before image");

    fs::write(fixture.root.join("tracked.txt"), b"live drift").required("write live drift");
    let current_manifest = capture_snapshot(
        &probe_snapshot,
        &SnapshotCaptureInput {
            workspace_root: &workspace,
            repo_root: &fixture.root,
            worktree: "default",
            head: Some(&head),
            ref_name: Some("refs/heads/main"),
            created_at: "2026-09-14T20:40:02Z",
            pending: &pending,
            sidequests_json: b"",
            state_info: None,
        },
    )
    .required("measure live drift");
    fs::remove_file(&probe_snapshot).required("remove live probe");

    let operation = UndoOperation {
        event_id: "event-live".to_owned(),
        command: "edit".to_owned(),
        argv: Vec::new(),
        worktree: "default".to_owned(),
        status: UndoStatus::Ok,
        recorded_at: "2026-09-14T20:40:02Z".to_owned(),
        before: UndoSnapshotRef {
            file: before_snapshot.to_string_lossy().into_owned(),
            rel: "snapshot".to_owned(),
            state_hash: before_manifest.state_hash.clone(),
        },
        after: UndoSnapshotRef {
            file: root
                .join("missing-operation-after")
                .to_string_lossy()
                .into_owned(),
            rel: "snapshot".to_owned(),
            state_hash: "recorded-after".to_owned(),
        },
        worktree_extra: None,
        extra: Default::default(),
        stash: None,
    };
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: Default::default(),
            undo: vec![operation],
            redo: Vec::new(),
            stashes: None,
        },
    )
    .required("write live drift history");

    let (report, moved) = restore_history_transaction(
        begin_history_restore_with_drift(
            &history_path,
            &lock_dir,
            HistoryDirection::Undo,
            "event-live",
            &current_manifest.state_hash,
            None,
        )
        .required("begin live drift undo"),
        &SnapshotRestoreInput {
            snapshot_dir: &before_snapshot,
            workspace_root: &workspace,
            repo_root: &fixture.root,
            pending: &pending,
            sidequests_path: None,
        },
    )
    .required("restore live drift undo");

    assert_eq!(report.worktree_files, 1);
    assert_eq!(
        fs::read(fixture.root.join("tracked.txt")).required("read restored before image"),
        b"before image"
    );
    let captured_manifest =
        read_snapshot_manifest(&current_snapshot).required("read captured current manifest");
    assert_eq!(captured_manifest.state_hash, current_manifest.state_hash);
    assert_eq!(
        crate::undo::RecoveryPayload::open(&current_snapshot)
            .required("open captured image")
            .read("worktree/tracked.txt")
            .required("read captured live file"),
        b"live drift"
    );
    assert_eq!(
        moved.stash,
        Some(UndoSnapshotRef {
            file: current_snapshot.to_string_lossy().into_owned(),
            rel: "snapshot".to_owned(),
            state_hash: current_manifest.state_hash.clone(),
        })
    );
    let redo_probe_snapshot = root.join("redo-probe");
    fs::write(fixture.root.join("tracked.txt"), b"redo drift").required("write redo drift");
    let redo_drift_manifest = capture_snapshot(
        &redo_probe_snapshot,
        &SnapshotCaptureInput {
            workspace_root: &workspace,
            repo_root: &fixture.root,
            worktree: "default",
            head: Some(&head),
            ref_name: Some("refs/heads/main"),
            created_at: "2026-09-14T20:40:02Z",
            pending: &pending,
            sidequests_json: b"",
            state_info: None,
        },
    )
    .required("measure redo drift");
    fs::remove_file(&redo_probe_snapshot).required("remove redo probe");
    let conflict = match begin_history_restore_with_drift(
        &history_path,
        &lock_dir,
        HistoryDirection::Redo,
        "event-live",
        &redo_drift_manifest.state_hash,
        None,
    ) {
        Ok(transaction) => restore_history_transaction(
            transaction,
            &SnapshotRestoreInput {
                snapshot_dir: &current_snapshot,
                workspace_root: &workspace,
                repo_root: &fixture.root,
                pending: &pending,
                sidequests_path: None,
            },
        )
        .required_err("redo drift with a stash must fail before restore"),
        Err(error) => HistoryRestoreExecutionError::History(error),
    };
    assert!(matches!(
        conflict,
        HistoryRestoreExecutionError::History(HistoryRestoreTransactionError::Move(
            HistoryMoveError::DriftSnapshotConflict { .. }
        ))
    ));
    assert_eq!(
        crate::undo::RecoveryPayload::open(&current_snapshot)
            .required("open preserved image")
            .read("worktree/tracked.txt")
            .required("read preserved live stash"),
        b"live drift"
    );
    fs::write(fixture.root.join("tracked.txt"), b"before image")
        .required("restore before image after conflict");

    let (_, moved) = restore_history_transaction(
        begin_history_restore_with_drift(
            &history_path,
            &lock_dir,
            HistoryDirection::Redo,
            "event-live",
            &before_manifest.state_hash,
            None,
        )
        .required("begin captured stash redo"),
        &SnapshotRestoreInput {
            snapshot_dir: &current_snapshot,
            workspace_root: &workspace,
            repo_root: &fixture.root,
            pending: &pending,
            sidequests_path: None,
        },
    )
    .required("restore captured stash redo");

    assert_eq!(
        fs::read(fixture.root.join("tracked.txt")).required("read restored live drift"),
        b"live drift"
    );
    assert!(moved.stash.is_none());
    assert_eq!(
        crate::undo::read_history(&history_path)
            .required("read completed live history")
            .undo[0]
            .stash,
        None
    );
    fs::remove_dir_all(root).required("cleanup live drift");

    let failure_fixture = GitFixture::new("transaction-drift-capture-failure");
    let failure_root = failure_fixture
        .root
        .parent()
        .required("failure fixture root parent")
        .to_path_buf();
    let failure_workspace = failure_root.join("workspace");
    let failure_history_path = undo_history_path(&failure_workspace);
    let failure_lock_dir = failure_root.join("lock");
    let failure_before_snapshot = failure_root.join("before");
    fs::create_dir_all(&failure_workspace).required("create failure workspace");
    let failure_pending = empty_pending();
    let failure_head = failure_fixture.second_head.to_string();
    fs::write(failure_fixture.root.join("tracked.txt"), b"before image")
        .required("write failure before image");
    let failure_before_manifest = capture_snapshot(
        &failure_before_snapshot,
        &SnapshotCaptureInput {
            workspace_root: &failure_workspace,
            repo_root: &failure_fixture.root,
            worktree: "default",
            head: Some(&failure_head),
            ref_name: Some("refs/heads/main"),
            created_at: "2026-09-14T20:40:02Z",
            pending: &failure_pending,
            sidequests_json: b"",
            state_info: None,
        },
    )
    .required("capture failure before image");
    fs::write(failure_fixture.root.join("tracked.txt"), b"live drift")
        .required("write failure live drift");
    write_history(
        &failure_history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: Default::default(),
            undo: vec![UndoOperation {
                event_id: "event-failure".to_owned(),
                command: "edit".to_owned(),
                argv: Vec::new(),
                worktree: "default".to_owned(),
                status: UndoStatus::Ok,
                recorded_at: "2026-09-14T20:40:02Z".to_owned(),
                before: UndoSnapshotRef {
                    file: failure_before_snapshot.to_string_lossy().into_owned(),
                    rel: "snapshot".to_owned(),
                    state_hash: failure_before_manifest.state_hash,
                },
                after: UndoSnapshotRef {
                    file: failure_root
                        .join("missing-operation-after")
                        .to_string_lossy()
                        .into_owned(),
                    rel: "snapshot".to_owned(),
                    state_hash: "recorded-after".to_owned(),
                },
                worktree_extra: None,
                extra: Default::default(),
                stash: None,
            }],
            redo: Vec::new(),
            stashes: None,
        },
    )
    .required("write capture failure history");
    let blocked_snapshot_root = crate::undo::snapshot_root(&failure_workspace);
    fs::write(&blocked_snapshot_root, b"not a directory").required("block current snapshot root");
    let history_before =
        fs::read(&failure_history_path).required("read history before capture failure");
    let worktree_before = fs::read(failure_fixture.root.join("tracked.txt"))
        .required("read worktree before capture failure");

    let error = restore_history_transaction(
        begin_history_restore_with_drift(
            &failure_history_path,
            &failure_lock_dir,
            HistoryDirection::Undo,
            "event-failure",
            &current_manifest.state_hash,
            None,
        )
        .required("begin capture failure undo"),
        &SnapshotRestoreInput {
            snapshot_dir: &failure_before_snapshot,
            workspace_root: &failure_workspace,
            repo_root: &failure_fixture.root,
            pending: &failure_pending,
            sidequests_path: None,
        },
    )
    .required_err("live capture failure must abort restore");

    assert!(matches!(
        error,
        HistoryRestoreExecutionError::Snapshot(SnapshotRestoreError::Snapshot(_))
    ));
    assert_eq!(
        fs::read(&failure_history_path).required("read history after capture failure"),
        history_before
    );
    assert_eq!(
        fs::read(failure_fixture.root.join("tracked.txt"))
            .required("read worktree after capture failure"),
        worktree_before
    );
    fs::remove_dir_all(failure_root).required("cleanup capture failure");
}

#[test]
fn restore_history_transaction_applies_payload_before_moving_history() {
    let root = test_root("transaction-payload");
    let snapshot = root.join("snapshot");
    let workspace = root.join("workspace");
    let repo = root.join("repo");
    let history_path = root.join("history.json");
    let lock_dir = root.join("lock");
    fs::create_dir_all(snapshot.join("workspace")).required("create snapshot workspace");
    fs::create_dir_all(snapshot.join("worktree").join("src")).required("create snapshot worktree");
    fs::create_dir_all(&workspace).required("create restore workspace");
    fs::create_dir_all(&repo).required("create restore repo");
    fs::write(
        snapshot.join("workspace").join("streams.json"),
        br#"{"streams":{"default":{"name":"default","createdAt":"1970-01-01T00:00:00.000Z"}}}"#,
    )
    .required("write transaction snapshot streams");
    fs::write(
        snapshot.join("worktree").join("src").join("main.rs"),
        b"restored",
    )
    .required("write transaction snapshot worktree");
    let mut snapshot_manifest = manifest(&snapshot);
    snapshot_manifest.sidequests.clear();
    write_snapshot_manifest(&snapshot, &snapshot_manifest).required("write transaction manifest");

    let snapshot_ref = UndoSnapshotRef {
        file: snapshot.to_string_lossy().into_owned(),
        rel: "snapshot".to_owned(),
        state_hash: "snapshot".to_owned(),
    };
    let operation = UndoOperation {
        event_id: "event-1".to_owned(),
        command: "edit".to_owned(),
        argv: Vec::new(),
        worktree: "default".to_owned(),
        status: UndoStatus::Ok,
        recorded_at: "2026-09-09T00:00:00Z".to_owned(),
        before: snapshot_ref.clone(),
        after: snapshot_ref,
        worktree_extra: None,
        extra: Default::default(),
        stash: None,
    };
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: Default::default(),
            undo: vec![operation.clone()],
            redo: Vec::new(),
            stashes: None,
        },
    )
    .required("write transaction history");

    let transaction = crate::undo::begin_history_restore(
        &history_path,
        &lock_dir,
        HistoryDirection::Undo,
        "event-1",
    )
    .required("begin transaction restore");
    let (report, moved) = restore_history_transaction(
        transaction,
        &SnapshotRestoreInput {
            snapshot_dir: &snapshot,
            workspace_root: &workspace,
            repo_root: &repo,
            pending: &empty_pending(),
            sidequests_path: None,
        },
    )
    .required("restore history transaction");

    assert_eq!(report.workspace_files, 1);
    assert_eq!(report.worktree_files, 1);
    assert_eq!(moved, operation);
    assert_eq!(
        fs::read(repo.join("src").join("main.rs")).required("read restored transaction file"),
        b"restored"
    );
    let history =
        crate::undo::read_history(&history_path).required("read moved transaction history");
    assert!(history.undo.is_empty());
    assert_eq!(history.redo, vec![operation]);
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn restore_applies_payload_and_preserves_non_undoable_workspace_state() {
    let root = test_root("payload");
    let snapshot = root.join("snapshot");
    let workspace = root.join("workspace");
    let repo = root.join("repo");
    let sidequests = root.join("sidequests.json");
    let deleted = repo.join("src").join("deleted.rs");
    fs::create_dir_all(snapshot.join("workspace")).required("create snapshot workspace");
    fs::create_dir_all(snapshot.join("worktree").join("src")).required("create snapshot worktree");
    fs::create_dir_all(workspace.join("journal")).required("create journal");
    fs::create_dir_all(repo.join("src")).required("create repo");
    fs::write(
        snapshot.join("workspace").join("streams.json"),
        br#"{"streams":{"default":{"name":"default","createdAt":"1970-01-01T00:00:00.000Z"}}}"#,
    )
    .required("write snapshot streams");
    fs::write(
        snapshot.join("worktree").join("src").join("main.rs"),
        b"restored main",
    )
    .required("write snapshot main");
    let snapshot_registry = serde_json::json!({
        "version": 2,
        "sidequests": {
            "restored": {
                "repoRoot": repo.to_string_lossy(),
                "path": "restored"
            }
        }
    });
    fs::write(
        snapshot.join("sidequests.json"),
        serde_json::to_vec(&snapshot_registry).required("serialize snapshot sidequests"),
    )
    .required("write snapshot sidequests");
    fs::write(workspace.join("streams.json"), br#"{"streams":{}}"#).required("write stale streams");
    fs::write(workspace.join("old.json"), b"old").required("write old workspace");
    fs::write(workspace.join("meta.json"), b"identity").required("write identity");
    fs::write(workspace.join("journal").join("segment-1"), b"journal").required("write journal");
    fs::write(repo.join("src").join("main.rs"), b"stale main").required("write stale main");
    fs::write(&deleted, b"deleted").required("write deleted file");
    write_snapshot_manifest(&snapshot, &manifest(&snapshot)).required("write manifest");
    let pending = pending_with_delete(&deleted);

    let report = restore_snapshot_payload(&SnapshotRestoreInput {
        snapshot_dir: &snapshot,
        workspace_root: &workspace,
        repo_root: &repo,
        pending: &pending,
        sidequests_path: Some(&sidequests),
    })
    .required("restore payload");

    assert_eq!(
        report,
        SnapshotRestoreReport {
            workspace_files: 1,
            worktree_files: 1,
            deleted_worktree_files: 1,
            sidequests_restored: true,
            git_state_restored: false,
            stream_refs_restored: 0,
        }
    );
    assert_eq!(
        fs::read(workspace.join("streams.json")).required("read streams"),
        br#"{"streams":{"default":{"name":"default","createdAt":"1970-01-01T00:00:00.000Z"}}}"#
    );
    assert!(!workspace.join("old.json").exists());
    assert_eq!(
        fs::read(workspace.join("meta.json")).required("read identity"),
        b"identity"
    );
    assert_eq!(
        fs::read(workspace.join("journal").join("segment-1")).required("read journal"),
        b"journal"
    );
    assert_eq!(
        fs::read(repo.join("src").join("main.rs")).required("read main"),
        b"restored main"
    );
    assert!(!deleted.exists());
    let restored_registry: serde_json::Value =
        serde_json::from_slice(&fs::read(&sidequests).required("read sidequests"))
            .required("parse restored sidequests");
    assert_eq!(
        restored_registry["sidequests"]["restored"]["repoRoot"],
        repo.to_string_lossy().as_ref()
    );
}

#[test]
fn sidequest_snapshot_restore_merges_scoped_global_registry() {
    let root = test_root("sidequest-snapshot-restore");
    let snapshot = root.join("snapshot");
    let workspace = root.join("workspace");
    let repo = root.join("repo");
    let other_repo = root.join("other-repo");
    let profile = root.join("profile");
    let sidequests = profile.join("sidequests.json");
    fs::create_dir_all(&snapshot).required("create snapshot");
    fs::create_dir_all(&workspace).required("create workspace");
    fs::create_dir_all(&repo).required("create repo");
    fs::create_dir_all(&other_repo).required("create other repo");
    fs::create_dir_all(&profile).required("create profile");
    let snapshot_registry = serde_json::json!({
        "version": 2,
        "sidequests": {
            "restored": {
                "repoRoot": repo.to_string_lossy(),
                "path": "restored"
            }
        }
    });
    let live_registry = serde_json::json!({
        "version": 2,
        "sidequests": {
            "stale": {
                "repoRoot": repo.to_string_lossy(),
                "path": "stale"
            },
            "other": {
                "repoRoot": other_repo.to_string_lossy(),
                "path": "other"
            }
        }
    });
    fs::write(
        snapshot.join("sidequests.json"),
        serde_json::to_vec(&snapshot_registry).required("serialize snapshot registry"),
    )
    .required("write snapshot registry");
    fs::write(
        &sidequests,
        serde_json::to_vec(&live_registry).required("serialize live registry"),
    )
    .required("write live registry");
    let mut snapshot_manifest = manifest(&snapshot);
    snapshot_manifest.workspace_files.clear();
    snapshot_manifest.worktree_files.clear();
    write_snapshot_manifest(&snapshot, &snapshot_manifest).required("write manifest");

    let report = restore_snapshot_payload(&SnapshotRestoreInput {
        snapshot_dir: &snapshot,
        workspace_root: &workspace,
        repo_root: &repo,
        pending: &PendingState {
            version: 2,
            changelists: IndexMap::new(),
            chunk_ownership: None,
            ownership: None,
            transition: None,
        },
        sidequests_path: Some(&sidequests),
    })
    .required("restore sidequest snapshot");
    let restored: serde_json::Value =
        serde_json::from_slice(&fs::read(&sidequests).required("read restored registry"))
            .required("parse restored registry");

    assert!(report.sidequests_restored);
    assert!(restored["sidequests"]["stale"].is_null());
    assert!(restored["sidequests"]["restored"].is_object());
    assert!(restored["sidequests"]["other"].is_object());
    assert_eq!(
        restored["sidequests"]["restored"]["repoRoot"],
        repo.to_string_lossy().as_ref()
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn snapshot_drift_restore_removes_manifest_deleted_paths_before_payload_copy() {
    let root = test_root("snapshot-drift-restore");
    let snapshot = root.join("snapshot");
    let workspace = root.join("workspace");
    let repo = root.join("repo");
    fs::create_dir_all(snapshot.join("worktree").join("src")).required("create snapshot worktree");
    fs::create_dir_all(&workspace).required("create workspace");
    fs::create_dir_all(repo.join("src")).required("create repo");
    fs::write(
        snapshot.join("worktree").join("src").join("modified.rs"),
        b"restored modified",
    )
    .required("write modified payload");
    fs::write(
        snapshot.join("worktree").join("src").join("new.rs"),
        b"restored new",
    )
    .required("write new payload");
    fs::write(repo.join("src").join("modified.rs"), b"stale modified")
        .required("write stale modified");
    fs::write(repo.join("src").join("deleted.rs"), b"stale deleted")
        .required("write stale deleted");

    let snapshot_file = snapshot.to_string_lossy().into_owned();
    let mut snapshot_manifest = manifest(&snapshot);
    snapshot_manifest.workspace_files.clear();
    snapshot_manifest.sidequests.clear();
    snapshot_manifest.worktree_files = vec![
        UndoSnapshotRef {
            file: snapshot_file.clone(),
            rel: "worktree/src/modified.rs".to_owned(),
            state_hash: "modified".to_owned(),
        },
        UndoSnapshotRef {
            file: snapshot_file,
            rel: "worktree/src/new.rs".to_owned(),
            state_hash: "new".to_owned(),
        },
    ];
    snapshot_manifest.deleted_worktree_files = vec!["src/deleted.rs".to_owned()];
    write_snapshot_manifest(&snapshot, &snapshot_manifest).required("write drift manifest");

    let report = restore_snapshot_payload(&SnapshotRestoreInput {
        snapshot_dir: &snapshot,
        workspace_root: &workspace,
        repo_root: &repo,
        pending: &empty_pending(),
        sidequests_path: None,
    })
    .required("restore drift payload");

    assert_eq!(report.deleted_worktree_files, 1);
    assert_eq!(
        fs::read(repo.join("src").join("modified.rs")).required("read restored modified"),
        b"restored modified"
    );
    assert_eq!(
        fs::read(repo.join("src").join("new.rs")).required("read restored new"),
        b"restored new"
    );
    assert!(!repo.join("src").join("deleted.rs").exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn restore_rejects_unsafe_manifest_reference() {
    let root = test_root("unsafe");
    let snapshot = root.join("snapshot");
    fs::create_dir_all(&snapshot).required("create snapshot");
    let mut valid = manifest(&snapshot);
    valid.sidequests.clear();
    write_snapshot_manifest(&snapshot, &valid).required("write valid manifest");
    let manifest_path = snapshot.join("manifest.json");
    let mut raw: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest_path).required("read valid manifest"))
            .required("parse valid manifest");
    raw["deletedWorktreeFiles"] = serde_json::json!(["../escape"]);
    fs::write(
        &manifest_path,
        serde_json::to_vec(&raw).required("serialize invalid manifest"),
    )
    .required("write invalid manifest");

    let error = restore_snapshot_payload(&SnapshotRestoreInput {
        snapshot_dir: &snapshot,
        workspace_root: &root.join("workspace"),
        repo_root: &root.join("repo"),
        pending: &PendingState {
            version: 3,
            changelists: IndexMap::new(),
            chunk_ownership: None,
            ownership: None,
            transition: None,
        },
        sidequests_path: None,
    })
    .required_err("unsafe manifest must fail");

    assert!(format!("{error:?}").contains("safe relative path"));
}

struct GitFixture {
    root: PathBuf,
    first_head: Oid,
    second_head: Oid,
}

impl GitFixture {
    fn new(name: &str) -> Self {
        let root = test_root(name).join("repo");
        fs::create_dir_all(&root).required("create git fixture root");
        let repository = Repository::init(&root).required("initialize git fixture");
        repository
            .set_head("refs/heads/main")
            .required("set fixture branch");
        let first_head = commit_file(&repository, "first");
        let second_head = commit_file(&repository, "second");
        Self {
            root,
            first_head,
            second_head,
        }
    }
}

fn commit_file(repository: &Repository, contents: &str) -> Oid {
    let worktree = repository.workdir().required("fixture has worktree");
    fs::write(worktree.join("tracked.txt"), contents).required("write fixture file");
    let mut index = repository.index().required("read fixture index");
    index
        .add_path(Path::new("tracked.txt"))
        .required("stage fixture file");
    let tree_id = index.write_tree().required("write fixture tree");
    index.write().required("write fixture index");
    let tree = repository.find_tree(tree_id).required("find fixture tree");
    let signature =
        Signature::now("Soda Test", "soda-test@example.invalid").required("create signature");
    let parent = repository.head().ok().and_then(|head| head.target());
    let parents = parent
        .as_ref()
        .map(|oid| repository.find_commit(*oid).required("find fixture parent"));
    let parent_refs = parents.iter().collect::<Vec<_>>();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "fixture",
            &tree,
            &parent_refs,
        )
        .required("create fixture commit")
}

fn git_manifest(snapshot: &Path, head: &str, ref_name: Option<&str>) -> SnapshotManifest {
    let mut manifest = manifest(snapshot);
    manifest.head = Some(head.to_owned());
    manifest.ref_name = ref_name.map(str::to_owned);
    manifest.workspace_files.clear();
    manifest.worktree_files.clear();
    manifest.sidequests.clear();
    manifest
}

fn empty_pending() -> PendingState {
    PendingState {
        version: 2,
        changelists: IndexMap::new(),
        chunk_ownership: None,
        ownership: None,
        transition: None,
    }
}

fn stream_state(name: &str, tip: &str) -> Vec<u8> {
    format!(
        r#"{{"schemaVersion":4,"streams":{{"default":{{"name":"default","createdAt":"1970-01-01T00:00:00.000Z"}},"{name}":{{"name":"{name}","createdAt":"1970-01-01T00:00:00.000Z","tip":"{tip}"}}}},"current":{{"main":"{name}"}}}}"#
    )
    .into_bytes()
}

fn stream_manifest(snapshot: &Path) -> SnapshotManifest {
    let mut manifest = manifest(snapshot);
    manifest.workspace_files = vec![UndoSnapshotRef {
        file: snapshot.to_string_lossy().into_owned(),
        rel: "workspace/streams.json".to_owned(),
        state_hash: "streams".to_owned(),
    }];
    manifest.worktree_files.clear();
    manifest.sidequests.clear();
    manifest
}

fn write_stream_ref(repository: &Repository, name: &str, target: Oid) {
    repository
        .reference(
            &format!("refs/sd/streams/{name}"),
            target,
            true,
            "create stream fixture ref",
        )
        .required("write stream fixture ref");
}

#[test]
fn restore_moves_named_branch_and_worktree_to_recorded_head() {
    let fixture = GitFixture::new("git-branch");
    let snapshot = fixture.root.join("snapshot");
    fs::create_dir_all(&snapshot).required("create git snapshot");
    write_snapshot_manifest(
        &snapshot,
        &git_manifest(
            &snapshot,
            &fixture.first_head.to_string(),
            Some("refs/heads/main"),
        ),
    )
    .required("write git manifest");

    let report = restore_snapshot_payload(&SnapshotRestoreInput {
        snapshot_dir: &snapshot,
        workspace_root: &fixture.root.join("workspace"),
        repo_root: &fixture.root,
        pending: &empty_pending(),
        sidequests_path: None,
    })
    .required("restore named branch");
    assert!(report.git_state_restored);

    let repository = Repository::open(&fixture.root).required("open restored repository");
    assert_eq!(
        repository
            .head()
            .required("read restored head")
            .name()
            .required("read restored reference name"),
        "refs/heads/main"
    );
    assert_eq!(
        repository
            .head()
            .required("read restored target")
            .target()
            .required("restored target exists"),
        fixture.first_head
    );
    assert_eq!(
        fs::read(fixture.root.join("tracked.txt")).required("read restored file"),
        b"first"
    );
}

#[test]
fn restore_detaches_head_without_moving_existing_branch_ref() {
    let fixture = GitFixture::new("git-detached");
    let snapshot = fixture.root.join("snapshot");
    fs::create_dir_all(&snapshot).required("create detached snapshot");
    write_snapshot_manifest(
        &snapshot,
        &git_manifest(&snapshot, &fixture.first_head.to_string(), None),
    )
    .required("write detached manifest");

    let report = restore_snapshot_payload(&SnapshotRestoreInput {
        snapshot_dir: &snapshot,
        workspace_root: &fixture.root.join("workspace"),
        repo_root: &fixture.root,
        pending: &empty_pending(),
        sidequests_path: None,
    })
    .required("restore detached head");
    assert!(report.git_state_restored);

    let repository = Repository::open(&fixture.root).required("open detached repository");
    assert!(repository.head_detached().required("read detached state"));
    assert_eq!(
        repository
            .head()
            .required("read detached target")
            .target()
            .required("detached target exists"),
        fixture.first_head
    );
    assert_eq!(
        repository
            .find_reference("refs/heads/main")
            .required("read existing branch")
            .target()
            .required("existing branch target exists"),
        fixture.second_head
    );
}

#[test]
fn restore_rejects_missing_git_target_before_mutation() {
    let fixture = GitFixture::new("git-invalid");
    let snapshot = fixture.root.join("snapshot");
    fs::create_dir_all(&snapshot).required("create invalid snapshot");
    let missing_head = "0123456789012345678901234567890123456789";
    write_snapshot_manifest(
        &snapshot,
        &git_manifest(&snapshot, missing_head, Some("refs/heads/main")),
    )
    .required("write invalid git manifest");

    let error = restore_snapshot_payload(&SnapshotRestoreInput {
        snapshot_dir: &snapshot,
        workspace_root: &fixture.root.join("workspace"),
        repo_root: &fixture.root,
        pending: &empty_pending(),
        sidequests_path: None,
    })
    .required_err("missing git target must fail");

    assert!(format!("{error:?}").contains("Git"));
    let repository = Repository::open(&fixture.root).required("open unchanged repository");
    assert_eq!(
        repository
            .head()
            .required("read unchanged head")
            .target()
            .required("unchanged target exists"),
        fixture.second_head
    );
    assert_eq!(
        fs::read(fixture.root.join("tracked.txt")).required("read unchanged file"),
        b"second"
    );
}

#[test]
fn restore_updates_named_stream_refs_from_restored_streams_state() {
    let fixture = GitFixture::new("stream-refs");
    let repository = Repository::open(&fixture.root).required("open stream repository");
    write_stream_ref(&repository, "old", fixture.second_head);
    write_stream_ref(&repository, "feature", fixture.second_head);
    let workspace = fixture.root.join("workspace");
    let snapshot = fixture.root.join("snapshot");
    fs::create_dir_all(&workspace).required("create stream workspace");
    fs::create_dir_all(snapshot.join("workspace")).required("create stream snapshot");
    fs::write(
        workspace.join("streams.json"),
        stream_state("old", &fixture.second_head.to_string()),
    )
    .required("write current streams");
    fs::write(
        snapshot.join("workspace").join("streams.json"),
        stream_state("feature", &fixture.first_head.to_string()),
    )
    .required("write restored streams");
    write_snapshot_manifest(&snapshot, &stream_manifest(&snapshot))
        .required("write stream manifest");

    let report = restore_snapshot_payload(&SnapshotRestoreInput {
        snapshot_dir: &snapshot,
        workspace_root: &workspace,
        repo_root: &fixture.root,
        pending: &empty_pending(),
        sidequests_path: None,
    })
    .required("restore stream refs");
    assert_eq!(report.stream_refs_restored, 2);

    let repository = Repository::open(&fixture.root).required("reopen stream repository");
    assert!(repository.find_reference("refs/sd/streams/old").is_err());
    assert_eq!(
        repository
            .find_reference("refs/sd/streams/feature")
            .required("read restored stream ref")
            .target()
            .required("restored stream target exists"),
        fixture.first_head
    );
    assert_eq!(
        fs::read(workspace.join("streams.json")).required("read restored streams"),
        stream_state("feature", &fixture.first_head.to_string())
    );
}

#[test]
fn restore_rejects_missing_stream_tip_before_mutating_refs_or_workspace() {
    let fixture = GitFixture::new("stream-invalid");
    let repository = Repository::open(&fixture.root).required("open invalid stream repository");
    write_stream_ref(&repository, "old", fixture.second_head);
    let workspace = fixture.root.join("workspace");
    let snapshot = fixture.root.join("snapshot");
    fs::create_dir_all(&workspace).required("create invalid stream workspace");
    fs::create_dir_all(snapshot.join("workspace")).required("create invalid stream snapshot");
    let current_streams = stream_state("old", &fixture.second_head.to_string());
    fs::write(workspace.join("streams.json"), &current_streams)
        .required("write current invalid streams");
    fs::write(
        snapshot.join("workspace").join("streams.json"),
        stream_state("feature", "0123456789012345678901234567890123456789"),
    )
    .required("write invalid restored streams");
    write_snapshot_manifest(&snapshot, &stream_manifest(&snapshot))
        .required("write invalid stream manifest");

    let error = restore_snapshot_payload(&SnapshotRestoreInput {
        snapshot_dir: &snapshot,
        workspace_root: &workspace,
        repo_root: &fixture.root,
        pending: &empty_pending(),
        sidequests_path: None,
    })
    .required_err("missing stream tip must fail");

    assert!(format!("{error:?}").contains("Git"));
    assert_eq!(
        fs::read(workspace.join("streams.json")).required("read unchanged streams"),
        current_streams
    );
    let repository = Repository::open(&fixture.root).required("reopen invalid stream repository");
    assert_eq!(
        repository
            .find_reference("refs/sd/streams/old")
            .required("read unchanged stream ref")
            .target()
            .required("unchanged stream target exists"),
        fixture.second_head
    );
    assert!(repository
        .find_reference("refs/sd/streams/feature")
        .is_err());
}

#[test]
fn restore_rejects_malformed_stream_state_before_mutation() {
    let fixture = GitFixture::new("stream-malformed");
    let repository = Repository::open(&fixture.root).required("open malformed stream repository");
    write_stream_ref(&repository, "old", fixture.second_head);
    let workspace = fixture.root.join("workspace");
    let snapshot = fixture.root.join("snapshot");
    fs::create_dir_all(&workspace).required("create malformed stream workspace");
    fs::create_dir_all(snapshot.join("workspace")).required("create malformed stream snapshot");
    let current_streams = stream_state("old", &fixture.second_head.to_string());
    fs::write(workspace.join("streams.json"), &current_streams)
        .required("write current malformed streams");
    fs::write(
        snapshot.join("workspace").join("streams.json"),
        b"{malformed",
    )
    .required("write malformed restored streams");
    write_snapshot_manifest(&snapshot, &stream_manifest(&snapshot))
        .required("write malformed stream manifest");

    let error = restore_snapshot_payload(&SnapshotRestoreInput {
        snapshot_dir: &snapshot,
        workspace_root: &workspace,
        repo_root: &fixture.root,
        pending: &empty_pending(),
        sidequests_path: None,
    })
    .required_err("malformed stream state must fail");

    assert!(format!("{error:?}").contains("StreamState"));
    assert_eq!(
        fs::read(workspace.join("streams.json")).required("read unchanged malformed streams"),
        current_streams
    );
    let repository = Repository::open(&fixture.root).required("reopen malformed stream repository");
    assert_eq!(
        repository
            .find_reference("refs/sd/streams/old")
            .required("read unchanged malformed stream ref")
            .target()
            .required("unchanged malformed stream target exists"),
        fixture.second_head
    );
}

#[test]
fn restore_rejects_invalid_current_stream_name_before_mutation() {
    let fixture = GitFixture::new("stream-current-name");
    let workspace = fixture.root.join("workspace");
    let snapshot = fixture.root.join("snapshot");
    fs::create_dir_all(&workspace).required("create current-name workspace");
    fs::create_dir_all(snapshot.join("workspace")).required("create current-name snapshot");
    let current_streams = stream_state("bad..name", &fixture.second_head.to_string());
    fs::write(workspace.join("streams.json"), &current_streams)
        .required("write invalid current stream state");
    let restored_streams = stream_state("feature", &fixture.first_head.to_string());
    fs::write(
        snapshot.join("workspace").join("streams.json"),
        &restored_streams,
    )
    .required("write valid restored stream state");
    write_snapshot_manifest(&snapshot, &stream_manifest(&snapshot))
        .required("write current-name manifest");

    let error = restore_snapshot_payload(&SnapshotRestoreInput {
        snapshot_dir: &snapshot,
        workspace_root: &workspace,
        repo_root: &fixture.root,
        pending: &empty_pending(),
        sidequests_path: None,
    })
    .required_err("invalid current stream name must fail");

    assert!(format!("{error:?}").contains("InvalidStreamName"));
    assert_eq!(
        fs::read(workspace.join("streams.json")).required("read unchanged current stream state"),
        current_streams
    );
    let repository = Repository::open(&fixture.root).required("reopen current-name repository");
    assert!(repository
        .find_reference("refs/sd/streams/feature")
        .is_err());
}

#[test]
fn restore_scoped_sidequests_uses_canonical_global_registry_lock() {
    let fixture = GitFixture::new("sidequest-restore-lock-scope");
    let snapshot = fixture.root.join("snapshot");
    let profile = fixture.root.join("profile");
    fs::create_dir_all(&snapshot).required("create snapshot dir");
    fs::create_dir_all(&profile).required("create profile dir");
    let payload = br#"{"version":2,"sidequests":{}}"#;
    fs::write(snapshot.join("sidequests.json"), payload).required("write snapshot sidequests");
    let reference = crate::undo::UndoSnapshotRef {
        file: "sidequests.json".to_owned(),
        rel: "sidequests.json".to_owned(),
        state_hash: "unused".to_owned(),
    };
    let fast = crate::locks::LockOptions::default()
        .with_max_retries(0)
        .with_retry_backoff(1.0, std::time::Duration::ZERO, std::time::Duration::ZERO);
    let mut held = crate::locks::acquire_resource(
        &crate::locks::LockResource::global_sidequest_registry(&profile),
        fast.clone(),
    )
    .required("hold canonical registry lock");
    let error = super::restore_scoped_sidequests_with_options(
        &snapshot,
        &reference,
        &profile.join("sidequests.json"),
        &fixture.root,
        fast,
    )
    .required_err("restore must contend on canonical global sidequest registry lock");
    assert!(matches!(
        error,
        SnapshotRestoreError::SidequestsLock(crate::locks::LockError::Contended { .. })
    ));
    held.release().required("release canonical registry lock");
}

#[test]
fn restore_validates_plan_before_mutating_head_or_deleting_files() {
    let fixture = GitFixture::new("restore-prevalidation");
    let first_head = fixture.first_head.to_string();
    let second_head = fixture.second_head.to_string();
    let snapshot = fixture.root.join("snapshot");
    let workspace = fixture.root.join("workspace");
    fs::create_dir_all(&snapshot).required("create snapshot dir");
    fs::create_dir_all(&workspace).required("create workspace dir");
    fs::write(workspace.join("keep.json"), b"keep-me").required("write workspace file");
    fs::write(fixture.root.join("extra.txt"), b"must-survive").required("write worktree file");

    let mut bad_manifest = git_manifest(&snapshot, &first_head, Some("refs/heads/main"));
    bad_manifest.deleted_worktree_files = vec!["extra.txt".to_owned()];
    bad_manifest.worktree_files = vec![UndoSnapshotRef {
        file: snapshot.to_string_lossy().into_owned(),
        rel: "worktree/missing.txt".to_owned(),
        state_hash: "missing".to_owned(),
    }];
    let error = super::restore_snapshot_payload_with_manifest(
        &SnapshotRestoreInput {
            snapshot_dir: &snapshot,
            workspace_root: &workspace,
            repo_root: &fixture.root,
            pending: &empty_pending(),
            sidequests_path: None,
        },
        &bad_manifest,
        false,
    )
    .required_err("missing payload must fail during pre-validation");
    assert!(matches!(error, SnapshotRestoreError::Io { .. }));
    let repository = Repository::open(&fixture.root).required("open fixture repo");
    let current_head = repository
        .head()
        .required("fixture head")
        .target()
        .required("head target")
        .to_string();
    assert_eq!(
        current_head, second_head,
        "HEAD must not mutate on failed plan"
    );
    assert!(
        fixture.root.join("extra.txt").is_file(),
        "manifest-deleted file must remain untouched on failed plan"
    );
    assert!(
        workspace.join("keep.json").is_file(),
        "workspace files must remain untouched on failed plan"
    );
}

#[test]
fn restore_snapshot_preserves_excluded_resolution_cache_perf_and_scratch_index() {
    let fixture = GitFixture::new("restore-preserves-excluded");
    let root = fixture
        .root
        .parent()
        .required("fixture parent")
        .to_path_buf();
    let workspace = root.join("workspace");
    let snapshot = root.join("snapshot");
    let worktree_dir = workspace.join("worktrees").join("main");
    let perf_dir = workspace.join("perf");
    fs::create_dir_all(&worktree_dir).required("create worktree dir");
    fs::create_dir_all(&perf_dir).required("create perf dir");

    let resolution_cache = workspace.join("resolution-cache.json");
    let perf_report = perf_dir.join("2026-12-11-doctor.json");
    let scratch_index = worktree_dir.join("scratch.idx");
    fs::write(&resolution_cache, b"{\"version\":2,\"entries\":{}}\n")
        .required("write resolution cache");
    fs::write(&perf_report, b"{\"ok\":true}\n").required("write perf report");
    fs::write(&scratch_index, b"DIRC").required("write scratch index");

    let pending = empty_pending();
    let head = fixture.second_head.to_string();
    let manifest = capture_snapshot(
        &snapshot,
        &SnapshotCaptureInput {
            workspace_root: &workspace,
            repo_root: &fixture.root,
            worktree: "default",
            head: Some(&head),
            ref_name: Some("refs/heads/main"),
            created_at: "2026-12-11T00:00:00Z",
            pending: &pending,
            sidequests_json: b"",
            state_info: None,
        },
    )
    .required("capture snapshot");
    assert!(
        !manifest
            .workspace_files
            .iter()
            .any(|entry| entry.rel.ends_with("resolution-cache.json")
                || entry.rel.contains("/perf/")
                || entry.rel.ends_with("scratch.idx")),
        "excluded workspace files must not enter snapshot manifest"
    );

    super::restore_snapshot_payload_with_manifest(
        &SnapshotRestoreInput {
            snapshot_dir: &snapshot,
            workspace_root: &workspace,
            repo_root: &fixture.root,
            pending: &pending,
            sidequests_path: None,
        },
        &manifest,
        false,
    )
    .required("restore snapshot");

    assert!(
        resolution_cache.is_file(),
        "restore must preserve resolution-cache.json"
    );
    assert!(perf_report.is_file(), "restore must preserve perf reports");
    assert!(
        scratch_index.is_file(),
        "restore must preserve worktree scratch.idx"
    );
}

#[test]
fn restore_refuses_an_unreadable_saved_pending_state_before_mutation() {
    let fixture = GitFixture::new("restore-unreadable-pending");
    let workspace = fixture.root.join("workspace");
    let snapshot = fixture.root.join("snapshot");
    let saved = snapshot.join("workspace").join("worktrees").join("main");
    fs::create_dir_all(&workspace).required("create workspace");
    fs::create_dir_all(&saved).required("create saved worktree state");
    fs::write(workspace.join("keep.json"), b"keep-me").required("write workspace file");
    // Valid JSON with an unsupported version: the kept-file list cannot be trusted.
    fs::write(
        saved.join("pending.json"),
        br#"{"version":999,"worktree":"main","changelists":{}}"#,
    )
    .required("write unsupported saved pending state");
    let first_head = fixture.first_head.to_string();
    let mut manifest = git_manifest(&snapshot, &first_head, Some("refs/heads/main"));
    manifest.workspace_files = vec![UndoSnapshotRef {
        file: snapshot.to_string_lossy().into_owned(),
        rel: "workspace/worktrees/main/pending.json".to_owned(),
        state_hash: "pending".to_owned(),
    }];

    super::restore_snapshot_payload_with_manifest(
        &SnapshotRestoreInput {
            snapshot_dir: &snapshot,
            workspace_root: &workspace,
            repo_root: &fixture.root,
            pending: &empty_pending(),
            sidequests_path: None,
        },
        &manifest,
        false,
    )
    .required_err("an unreadable saved pending state must stop the restore");

    let head = Repository::open(&fixture.root)
        .required("open fixture repository")
        .head()
        .required("read fixture head")
        .target();
    assert_eq!(head, Some(fixture.second_head), "HEAD must not move");
    assert_eq!(
        fs::read(workspace.join("keep.json")).required("read workspace file"),
        b"keep-me"
    );
}
