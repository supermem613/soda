use super::*;
use crate::test_support::{Required, RequiredErr};
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

fn test_root(name: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = PathBuf::from("target")
        .join("undo-tests")
        .join(format!("{name}-{counter}"));
    fs::create_dir_all(&root).required("test root");
    root
}

fn snapshot_ref() -> UndoSnapshotRef {
    UndoSnapshotRef {
        file: "/repo/file.txt".to_owned(),
        rel: "file.txt".to_owned(),
        state_hash: "hash".to_owned(),
    }
}

fn snapshot_ref_at(file: &str, rel: &str, state_hash: &str) -> UndoSnapshotRef {
    UndoSnapshotRef {
        file: file.to_owned(),
        rel: rel.to_owned(),
        state_hash: state_hash.to_owned(),
    }
}

fn operation() -> UndoOperation {
    UndoOperation {
        event_id: "event-1".to_owned(),
        command: "edit".to_owned(),
        argv: vec!["file.txt".to_owned()],
        worktree: "default".to_owned(),
        status: UndoStatus::Ok,
        recorded_at: "2026-01-02T03:04:05Z".to_owned(),
        before: snapshot_ref(),
        after: snapshot_ref(),
        worktree_extra: Some(serde_json::json!({"mode": "normal"})),
        extra: BTreeMap::new(),
        stash: None,
    }
}

fn operation_with_event(event_id: &str, before: &Path, after: &Path) -> UndoOperation {
    let mut operation = operation();
    operation.event_id = event_id.to_owned();
    operation.before = snapshot_ref_at(
        &before.to_string_lossy(),
        &format!("{event_id}-before"),
        "before",
    );
    operation.after = snapshot_ref_at(
        &after.to_string_lossy(),
        &format!("{event_id}-after"),
        "after",
    );
    operation
}

fn manifest() -> SnapshotManifest {
    SnapshotManifest {
        version: SNAPSHOT_VERSION,
        kind: SNAPSHOT_KIND.to_owned(),
        created_at: "2026-01-02T03:04:05Z".to_owned(),
        repo_root: "/repo".to_owned(),
        worktree: "default".to_owned(),
        head: Some("head".to_owned()),
        ref_name: Some("refs/heads/main".to_owned()),
        state_hash: "state".to_owned(),
        workspace_files: Vec::new(),
        worktree_files: Vec::new(),
        deleted_worktree_files: Vec::new(),
        sidequests: Vec::new(),
    }
}

#[test]
fn history_round_trip_uses_camel_case_and_preserves_optional_fields() {
    let history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: vec![operation()],
        redo: Vec::new(),
        stashes: None,
    };
    let json = serde_json::to_string(&history).required("serialize history");
    assert!(json.contains("\"eventId\""));
    assert!(json.contains("\"recordedAt\""));
    assert!(json.contains("\"worktreeExtra\""));
    assert_eq!(
        serde_json::from_str::<UndoHistory>(&json).required("parse history"),
        history
    );
}

#[test]
fn undo_retention_reads_positive_workspace_config_values() {
    let root = test_root("undo-retention-config");
    fs::write(
        root.join("config.json"),
        br#"{"journal":{"undo":{"maxEntries":"2","maxBytes":"10","minEntries":"1"}}}"#,
    )
    .required("write retention config");

    assert_eq!(
        read_undo_retention(&root).required("read retention config"),
        UndoRetention {
            max_entries: 2,
            max_bytes: 10,
            min_entries: 1,
        }
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn undo_retention_evicts_oldest_by_count_and_bytes_but_preserves_minimum() {
    let root = test_root("undo-retention");
    let snapshot_root = root.join("snapshots");
    let mut operations = Vec::new();
    for (event_id, size) in [("event-1", 1), ("event-2", 4), ("event-3", 4)] {
        let before = snapshot_root.join(format!("{event_id}-before"));
        let after = snapshot_root.join(format!("{event_id}-after"));
        fs::create_dir_all(&before).required("create before snapshot");
        fs::create_dir_all(&after).required("create after snapshot");
        fs::write(before.join("payload"), vec![b'x'; size]).required("write before payload");
        fs::write(after.join("payload"), vec![b'y'; size]).required("write after payload");
        operations.push(operation_with_event(event_id, &before, &after));
    }
    let mut history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: operations,
        redo: Vec::new(),
        stashes: None,
    };

    let evicted = evict_undo_history(
        &mut history,
        UndoRetention {
            max_entries: 2,
            max_bytes: 10,
            min_entries: 2,
        },
    )
    .required("evict undo history");

    assert_eq!(
        evicted
            .iter()
            .map(|operation| operation.event_id.as_str())
            .collect::<Vec<_>>(),
        vec!["event-1"]
    );
    assert_eq!(
        history
            .undo
            .iter()
            .map(|operation| operation.event_id.as_str())
            .collect::<Vec<_>>(),
        vec!["event-2", "event-3"]
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn redo_retention_preserves_stash_metadata_clears_redo_and_leaves_undo_unchanged() {
    let mut undo_operation = operation();
    undo_operation.event_id = "undo-event".to_owned();
    let mut redo_operation = operation();
    redo_operation.event_id = "redo-event".to_owned();
    redo_operation.stash = Some(snapshot_ref_at(
        "/repo/snapshots/redo-stash",
        "snapshots/redo-stash",
        "drift-hash",
    ));
    let expected_undo = vec![undo_operation.clone()];
    let mut history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: expected_undo.clone(),
        redo: vec![redo_operation.clone()],
        stashes: None,
    };

    let cleanup = discard_redo_retaining_stashes(&mut history, "2026-02-03T04:05:06Z", 1)
        .required("retain redo stash");

    assert!(cleanup.is_empty());
    assert_eq!(history.undo, expected_undo);
    assert!(history.redo.is_empty());
    assert_eq!(
        history.stashes,
        Some(vec![UndoStashEntry {
            event_id: redo_operation.event_id,
            command: redo_operation.command,
            recorded_at: redo_operation.recorded_at,
            discarded_at: "2026-02-03T04:05:06Z".to_owned(),
            stash: redo_operation.stash.required("stash"),
        }])
    );
}

#[test]
fn redo_retention_evicts_oldest_stashes_in_stable_order() {
    let old = UndoStashEntry {
        event_id: "old-event".to_owned(),
        command: "old".to_owned(),
        recorded_at: "2026-01-01T00:00:00Z".to_owned(),
        discarded_at: "2026-01-02T00:00:00Z".to_owned(),
        stash: snapshot_ref_at("/repo/snapshots/old", "snapshots/old", "old"),
    };
    let middle = UndoStashEntry {
        event_id: "middle-event".to_owned(),
        command: "middle".to_owned(),
        recorded_at: "2026-01-03T00:00:00Z".to_owned(),
        discarded_at: "2026-01-04T00:00:00Z".to_owned(),
        stash: snapshot_ref_at("/repo/snapshots/middle", "snapshots/middle", "middle"),
    };
    let mut redo_operation = operation();
    redo_operation.event_id = "new-event".to_owned();
    redo_operation.stash = Some(snapshot_ref_at(
        "/repo/snapshots/new",
        "snapshots/new",
        "new",
    ));
    let mut history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: Vec::new(),
        redo: vec![redo_operation],
        stashes: Some(vec![old, middle.clone()]),
    };

    let cleanup = discard_redo_retaining_stashes(&mut history, "2026-01-05T00:00:00Z", 2)
        .required("evict oldest stash");

    assert_eq!(cleanup, vec![PathBuf::from("/repo/snapshots/old")]);
    assert_eq!(
        history
            .stashes
            .as_ref()
            .required("retained stashes")
            .iter()
            .map(|entry| entry.event_id.as_str())
            .collect::<Vec<_>>(),
        vec!["middle-event", "new-event"]
    );
}

#[test]
fn redo_retention_reports_deduplicated_unstashed_and_evicted_roots() {
    let mut first = operation();
    first.event_id = "first".to_owned();
    first.before = snapshot_ref_at("/repo/snapshots/before", "snapshots/before", "before");
    first.after = snapshot_ref_at("/repo/snapshots/shared", "snapshots/shared", "shared");
    let mut second = operation();
    second.event_id = "second".to_owned();
    second.before = snapshot_ref_at("/repo/snapshots/shared", "snapshots/shared", "shared");
    second.after = snapshot_ref_at("/repo/snapshots/after", "snapshots/after", "after");
    let mut stashed = operation();
    stashed.event_id = "stashed".to_owned();
    stashed.stash = Some(snapshot_ref_at(
        "/repo/snapshots/stash",
        "snapshots/stash",
        "stash",
    ));
    let mut history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: Vec::new(),
        redo: vec![first, second, stashed],
        stashes: None,
    };

    let cleanup = discard_redo_retaining_stashes(&mut history, "2026-01-05T00:00:00Z", 0)
        .required("report cleanup roots");

    assert_eq!(
        cleanup,
        vec![
            PathBuf::from("/repo/snapshots/before"),
            PathBuf::from("/repo/snapshots/shared"),
            PathBuf::from("/repo/snapshots/after"),
            PathBuf::from("/repo/snapshots/stash"),
        ]
    );
    assert!(history.redo.is_empty());
    assert!(history.stashes.is_none());
}

#[test]
fn redo_retention_zero_bound_discards_stashes_without_mutating_undo() {
    let mut undo_operation = operation();
    undo_operation.event_id = "undo-event".to_owned();
    let mut redo_operation = operation();
    redo_operation.event_id = "redo-event".to_owned();
    redo_operation.stash = Some(snapshot_ref_at(
        "/repo/snapshots/zero",
        "snapshots/zero",
        "zero",
    ));
    let expected_undo = vec![undo_operation.clone()];
    let mut history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: expected_undo.clone(),
        redo: vec![redo_operation],
        stashes: None,
    };

    let cleanup = discard_redo_retaining_stashes(&mut history, "2026-01-06T00:00:00Z", 0)
        .required("discard zero retained stashes");

    assert_eq!(cleanup, vec![PathBuf::from("/repo/snapshots/zero")]);
    assert_eq!(history.undo, expected_undo);
    assert!(history.redo.is_empty());
    assert!(history.stashes.is_none());
}

#[test]
fn redo_retention_persists_cleared_redo_retained_stashes_and_cleanup_roots() {
    let root = test_root("redo-retention-persists");
    let history_path = root.join("history.json");
    let before = root.join("snapshots/before");
    let shared = root.join("snapshots/shared");
    let after = root.join("snapshots/after");
    let stash = root.join("snapshots/stash");
    for path in [&before, &shared, &after, &stash] {
        fs::create_dir_all(path).required("create snapshot payload");
    }

    let mut undo_operation = operation();
    undo_operation.event_id = "undo-event".to_owned();
    let mut first = operation();
    first.event_id = "first".to_owned();
    first.before = snapshot_ref_at(&before.to_string_lossy(), "snapshots/before", "before");
    first.after = snapshot_ref_at(&shared.to_string_lossy(), "snapshots/shared", "shared");
    let mut second = operation();
    second.event_id = "second".to_owned();
    second.before = snapshot_ref_at(&shared.to_string_lossy(), "snapshots/shared", "shared");
    second.after = snapshot_ref_at(&after.to_string_lossy(), "snapshots/after", "after");
    let mut stashed = operation();
    stashed.event_id = "stashed".to_owned();
    stashed.stash = Some(snapshot_ref_at(
        &stash.to_string_lossy(),
        "snapshots/stash",
        "stash",
    ));
    let expected_undo = vec![undo_operation.clone()];
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: expected_undo.clone(),
            redo: vec![first, second, stashed.clone()],
            stashes: None,
        },
    )
    .required("write initial history");

    let cleanup = discard_redo_retaining_stashes_at_path(&history_path, "2026-02-03T04:05:06Z", 1)
        .required("persist redo retention");

    assert_eq!(cleanup, vec![before.clone(), shared.clone(), after.clone()]);
    let persisted = read_history(&history_path).required("read retained history");
    assert_eq!(persisted.undo, expected_undo);
    assert!(persisted.redo.is_empty());
    assert_eq!(
        persisted
            .stashes
            .as_ref()
            .required("retained stash")
            .iter()
            .map(|entry| entry.event_id.as_str())
            .collect::<Vec<_>>(),
        vec!["stashed"]
    );
    assert_eq!(
        persisted.stashes.required("retained stash metadata"),
        vec![UndoStashEntry {
            event_id: stashed.event_id,
            command: stashed.command,
            recorded_at: stashed.recorded_at,
            discarded_at: "2026-02-03T04:05:06Z".to_owned(),
            stash: stashed.stash.required("stash"),
        }]
    );
    for path in [&before, &shared, &after, &stash] {
        assert!(path.exists(), "cleanup roots must not be deleted");
    }
    assert!(!redo_retention_journal_path(&history_path).exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn redo_retention_recovers_prepared_journal_after_history_write_failure() {
    let root = test_root("redo-retention-recovery-prepared");
    let history_path = root.join("history.json");
    let before = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: Vec::new(),
        redo: vec![operation()],
        stashes: None,
    };
    let mut after = before.clone();
    let cleanup_roots = discard_redo_retaining_stashes(&mut after, "2026-02-05T00:00:00Z", 0)
        .required("prepare retained history");
    write_history(&history_path, &before).required("write before history");
    write_redo_retention_journal(
        redo_retention_journal_path(&history_path),
        &RedoRetentionJournal {
            version: REDO_RETENTION_JOURNAL_VERSION,
            history_path: history_path.to_string_lossy().into_owned(),
            phase: RedoRetentionJournalPhase::Prepared,
            history_before: before,
            history_after: after.clone(),
            cleanup_roots: cleanup_roots.clone(),
        },
    )
    .required("write prepared journal");

    let recovered =
        recover_redo_retaining_stashes(&history_path).required("recover prepared journal");

    assert_eq!(recovered, cleanup_roots);
    assert_eq!(
        read_history(&history_path).required("read recovered history"),
        after
    );
    assert!(!redo_retention_journal_path(&history_path).exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn redo_retention_recovery_accepts_already_applied_history_and_cleans_journal() {
    let root = test_root("redo-retention-recovery-applied");
    let history_path = root.join("history.json");
    let before = UndoHistory::default();
    let mut after = before.clone();
    let cleanup_roots = discard_redo_retaining_stashes(&mut after, "2026-02-06T00:00:00Z", 0)
        .required("prepare applied history");
    write_history(&history_path, &after).required("write applied history");
    write_redo_retention_journal(
        redo_retention_journal_path(&history_path),
        &RedoRetentionJournal {
            version: REDO_RETENTION_JOURNAL_VERSION,
            history_path: history_path.to_string_lossy().into_owned(),
            phase: RedoRetentionJournalPhase::HistoryApplied,
            history_before: before,
            history_after: after,
            cleanup_roots: cleanup_roots.clone(),
        },
    )
    .required("write applied journal");

    assert_eq!(
        recover_redo_retaining_stashes(&history_path).required("recover applied journal"),
        cleanup_roots
    );
    assert!(!redo_retention_journal_path(&history_path).exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn redo_retention_recovery_rejects_unrelated_history_without_journal_cleanup() {
    let root = test_root("redo-retention-recovery-conflict");
    let history_path = root.join("history.json");
    let before = UndoHistory::default();
    let mut after = before.clone();
    let cleanup_roots = discard_redo_retaining_stashes(&mut after, "2026-02-07T00:00:00Z", 0)
        .required("prepare conflicting history");
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![operation()],
            redo: Vec::new(),
            stashes: None,
        },
    )
    .required("write unrelated history");
    write_redo_retention_journal(
        redo_retention_journal_path(&history_path),
        &RedoRetentionJournal {
            version: REDO_RETENTION_JOURNAL_VERSION,
            history_path: history_path.to_string_lossy().into_owned(),
            phase: RedoRetentionJournalPhase::Prepared,
            history_before: before,
            history_after: after,
            cleanup_roots,
        },
    )
    .required("write conflicting journal");

    let error = recover_redo_retaining_stashes(&history_path)
        .expect_err("unrelated history must be rejected");

    assert!(matches!(
        error,
        UndoError::RedoRetentionRecoveryConflict { .. }
    ));
    assert!(redo_retention_journal_path(&history_path).exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn redo_retention_cleanup_failure_is_reported_after_history_transition() {
    let root = test_root("redo-retention-cleanup-failure");
    let history_path = root.join("history.json");
    let snapshot_root = root.join("snapshots");
    let cleanup_file = snapshot_root.join("not-a-directory");
    fs::create_dir_all(&snapshot_root).required("create snapshot root");
    fs::write(&cleanup_file, b"payload").required("create cleanup failure");
    let mut redo = operation();
    redo.before = snapshot_ref_at(
        &cleanup_file.to_string_lossy(),
        "snapshots/not-a-directory",
        "before",
    );
    redo.after = snapshot_ref_at(
        &cleanup_file.to_string_lossy(),
        "snapshots/not-a-directory",
        "after",
    );
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![redo],
            stashes: None,
        },
    )
    .required("write cleanup failure history");

    let error = discard_redo_retaining_stashes_and_cleanup_at_path(
        &history_path,
        &snapshot_root,
        "2026-02-08T00:00:00Z",
        0,
    )
    .expect_err("cleanup failure must be returned");

    assert!(matches!(error, UndoError::SnapshotCleanupIo { .. }));
    assert!(read_history(&history_path)
        .required("read transitioned history")
        .redo
        .is_empty());
    assert!(!redo_retention_journal_path(&history_path).exists());
    assert!(cleanup_file.exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn redo_retention_lock_normal_path_releases_after_cleanup() {
    let root = test_root("redo-retention-lock-normal");
    let history_path = root.join("history.json");
    let lock_dir = root.join("lock");
    let snapshot_root = root.join("snapshots");
    let before = snapshot_root.join("before");
    let after = snapshot_root.join("after");
    fs::create_dir_all(&before).required("create before snapshot");
    fs::create_dir_all(&after).required("create after snapshot");

    let mut redo = operation();
    redo.before = snapshot_ref_at(&before.to_string_lossy(), "before", "before");
    redo.after = snapshot_ref_at(&after.to_string_lossy(), "after", "after");
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![redo],
            stashes: None,
        },
    )
    .required("write normal-path history");

    discard_redo_retaining_stashes_and_cleanup_with_lock_options(
        &history_path,
        &lock_dir,
        &snapshot_root,
        "2026-02-09T00:00:00Z",
        0,
        LockOptions::default().with_max_retries(0),
    )
    .required("run locked redo retention");

    assert!(read_history(&history_path)
        .required("read locked history")
        .redo
        .is_empty());
    assert!(!before.exists());
    assert!(!after.exists());
    assert!(!redo_retention_journal_path(&history_path).exists());
    assert!(!crate::locks::is_lock_held(
        &lock_dir,
        LockOptions::default().stale_after
    ));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn redo_retention_lock_contention_does_not_mutate_history() {
    let root = test_root("redo-retention-lock-contention");
    let history_path = root.join("history.json");
    let lock_dir = root.join("lock");
    let snapshot_root = root.join("snapshots");
    let history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: Vec::new(),
        redo: vec![operation()],
        stashes: None,
    };
    write_history(&history_path, &history).required("write contended history");
    let original_bytes = fs::read(&history_path).required("read original history");
    let mut held =
        LockGuard::acquire_with_options(&lock_dir, LockOptions::default().with_max_retries(0))
            .required("hold lock");

    let error = discard_redo_retaining_stashes_and_cleanup_with_lock_options(
        &history_path,
        &lock_dir,
        &snapshot_root,
        "2026-02-10T00:00:00Z",
        0,
        LockOptions::default().with_max_retries(0),
    )
    .expect_err("contention must prevent the transaction");

    assert!(matches!(
        error,
        RedoRetentionTransactionError::Acquire(LockError::Contended { .. })
    ));
    assert_eq!(
        fs::read(&history_path).required("read unchanged history"),
        original_bytes
    );
    assert!(!redo_retention_journal_path(&history_path).exists());
    held.release().required("release held lock");
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn redo_retention_lock_cleanup_failure_releases_after_durable_transition() {
    let root = test_root("redo-retention-lock-cleanup-failure");
    let history_path = root.join("history.json");
    let lock_dir = root.join("lock");
    let snapshot_root = root.join("snapshots");
    let cleanup_file = snapshot_root.join("not-a-directory");
    fs::create_dir_all(&snapshot_root).required("create snapshot root");
    fs::write(&cleanup_file, b"payload").required("create cleanup failure");
    let mut redo = operation();
    redo.before = snapshot_ref_at(&cleanup_file.to_string_lossy(), "not-a-directory", "before");
    redo.after = snapshot_ref_at(&cleanup_file.to_string_lossy(), "not-a-directory", "after");
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![redo],
            stashes: None,
        },
    )
    .required("write cleanup failure history");

    let error = discard_redo_retaining_stashes_and_cleanup_with_lock_options(
        &history_path,
        &lock_dir,
        &snapshot_root,
        "2026-02-11T00:00:00Z",
        0,
        LockOptions::default().with_max_retries(0),
    )
    .required_err("cleanup failure must be returned");

    assert!(matches!(
        error,
        RedoRetentionTransactionError::Operation(error)
            if matches!(error.as_ref(), UndoError::SnapshotCleanupIo { .. })
    ));
    assert!(read_history(&history_path)
        .required("read durably transitioned history")
        .redo
        .is_empty());
    // Failed cleanup roots remain durably queued in the journal for idempotent retry
    // while the writer lock is released after the durable history transition.
    let pending_journal = read_redo_retention_journal(redo_retention_journal_path(&history_path))
        .required("read queued cleanup journal");
    assert_eq!(
        pending_journal.phase,
        RedoRetentionJournalPhase::HistoryApplied
    );
    assert_eq!(pending_journal.cleanup_roots, vec![cleanup_file.clone()]);
    assert!(cleanup_file.exists());
    assert!(!crate::locks::is_lock_held(
        &lock_dir,
        LockOptions::default().stale_after
    ));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn mutation_history_path_clears_redo_retains_stashes_and_cleans_after_history_commit() {
    let root = test_root("mutation-history-path");
    let history_path = root.join("history.json");
    let lock_dir = root.join("lock");
    let snapshot_root = root.join("snapshots");
    let redo_before = snapshot_root.join("redo-before");
    let redo_after = snapshot_root.join("redo-after");
    let old_stash = snapshot_root.join("old-stash");
    let retained_stash = snapshot_root.join("retained-stash");
    let new_before = snapshot_root.join("new-before");
    let new_after = snapshot_root.join("new-after");
    for directory in [
        &redo_before,
        &redo_after,
        &old_stash,
        &retained_stash,
        &new_before,
        &new_after,
    ] {
        fs::create_dir_all(directory).required("create mutation snapshot");
    }

    let existing_stash = UndoStashEntry {
        event_id: "old-stash-event".to_owned(),
        command: "edit".to_owned(),
        recorded_at: "2026-09-11T00:00:00Z".to_owned(),
        discarded_at: "2026-09-11T00:01:00Z".to_owned(),
        stash: snapshot_ref_at(
            &old_stash.to_string_lossy(),
            "snapshots/old-stash",
            "old-stash",
        ),
    };
    let mut redo_without_stash = operation();
    redo_without_stash.event_id = "redo-without-stash".to_owned();
    redo_without_stash.before = snapshot_ref_at(
        &redo_before.to_string_lossy(),
        "snapshots/redo-before",
        "redo-before",
    );
    redo_without_stash.after = snapshot_ref_at(
        &redo_after.to_string_lossy(),
        "snapshots/redo-after",
        "redo-after",
    );
    let mut redo_with_stash = operation();
    redo_with_stash.event_id = "redo-with-stash".to_owned();
    redo_with_stash.stash = Some(snapshot_ref_at(
        &retained_stash.to_string_lossy(),
        "snapshots/retained-stash",
        "retained-stash",
    ));
    let new_operation = UndoOperation {
        event_id: "new-mutation".to_owned(),
        command: "submit".to_owned(),
        argv: vec!["file.txt".to_owned()],
        worktree: "default".to_owned(),
        status: UndoStatus::Ok,
        recorded_at: "2026-09-11T00:02:00Z".to_owned(),
        before: snapshot_ref_at(
            &new_before.to_string_lossy(),
            "snapshots/new-before",
            "new-before",
        ),
        after: snapshot_ref_at(
            &new_after.to_string_lossy(),
            "snapshots/new-after",
            "new-after",
        ),
        worktree_extra: None,
        extra: BTreeMap::new(),
        stash: None,
    };
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![redo_without_stash, redo_with_stash],
            stashes: Some(vec![existing_stash]),
        },
    )
    .required("write mutation history");

    record_successful_mutation_with_lock(
        &history_path,
        &lock_dir,
        &snapshot_root,
        new_operation.clone(),
        "2026-09-11T00:03:00Z",
        1,
    )
    .required("record successful mutation");

    let history = read_history(&history_path).required("read mutation history");
    assert_eq!(history.redo, Vec::new());
    assert_eq!(
        history
            .undo
            .iter()
            .map(|entry| entry.event_id.as_str())
            .collect::<Vec<_>>(),
        vec!["new-mutation"]
    );
    assert_eq!(
        history
            .stashes
            .required("retained mutation stash")
            .iter()
            .map(|entry| entry.event_id.as_str())
            .collect::<Vec<_>>(),
        vec!["redo-with-stash"]
    );
    assert_eq!(history.undo[0], new_operation);
    assert!(!redo_before.exists());
    assert!(!redo_after.exists());
    assert!(!old_stash.exists());
    assert!(retained_stash.exists());
    assert!(new_before.exists());
    assert!(new_after.exists());
    assert!(!redo_retention_journal_path(&history_path).exists());
    assert!(!crate::locks::is_lock_held(
        &lock_dir,
        LockOptions::default().stale_after
    ));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn mutation_history_path_recovers_interrupted_retention_before_recording_new_operation() {
    let root = test_root("mutation-history-recovery");
    let history_path = root.join("history.json");
    let lock_dir = root.join("lock");
    let snapshot_root = root.join("snapshots");
    let interrupted_before = snapshot_root.join("interrupted-before");
    let interrupted_after = snapshot_root.join("interrupted-after");
    let new_before = snapshot_root.join("new-before");
    let new_after = snapshot_root.join("new-after");
    for directory in [
        &interrupted_before,
        &interrupted_after,
        &new_before,
        &new_after,
    ] {
        fs::create_dir_all(directory).required("create recovery snapshot");
    }

    let mut redo = operation();
    redo.event_id = "interrupted-redo".to_owned();
    redo.before = snapshot_ref_at(
        &interrupted_before.to_string_lossy(),
        "snapshots/interrupted-before",
        "interrupted-before",
    );
    redo.after = snapshot_ref_at(
        &interrupted_after.to_string_lossy(),
        "snapshots/interrupted-after",
        "interrupted-after",
    );
    let history_before = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: Vec::new(),
        redo: vec![redo],
        stashes: None,
    };
    let mut history_after = history_before.clone();
    let cleanup_roots =
        discard_redo_retaining_stashes(&mut history_after, "2026-09-11T00:10:00Z", 0)
            .required("prepare interrupted retention");
    write_history(&history_path, &history_before).required("write pre-recovery history");
    write_redo_retention_journal(
        redo_retention_journal_path(&history_path),
        &RedoRetentionJournal {
            version: REDO_RETENTION_JOURNAL_VERSION,
            history_path: history_path.to_string_lossy().into_owned(),
            phase: RedoRetentionJournalPhase::Prepared,
            history_before,
            history_after,
            cleanup_roots,
        },
    )
    .required("write interrupted retention journal");

    let new_operation = UndoOperation {
        event_id: "recovered-new-mutation".to_owned(),
        command: "submit".to_owned(),
        argv: Vec::new(),
        worktree: "default".to_owned(),
        status: UndoStatus::Ok,
        recorded_at: "2026-09-11T00:11:00Z".to_owned(),
        before: snapshot_ref_at(
            &new_before.to_string_lossy(),
            "snapshots/new-before",
            "new-before",
        ),
        after: snapshot_ref_at(
            &new_after.to_string_lossy(),
            "snapshots/new-after",
            "new-after",
        ),
        worktree_extra: None,
        extra: BTreeMap::new(),
        stash: None,
    };

    record_successful_mutation_with_lock(
        &history_path,
        &lock_dir,
        &snapshot_root,
        new_operation.clone(),
        "2026-09-11T00:12:00Z",
        0,
    )
    .required("recover and record mutation");

    let history = read_history(&history_path).required("read recovered mutation history");
    assert_eq!(history.undo, vec![new_operation]);
    assert!(history.redo.is_empty());
    assert!(!interrupted_before.exists());
    assert!(!interrupted_after.exists());
    assert!(new_before.exists());
    assert!(new_after.exists());
    assert!(!redo_retention_journal_path(&history_path).exists());
    assert!(!crate::locks::is_lock_held(
        &lock_dir,
        LockOptions::default().stale_after
    ));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn undo_noop_settle_failure_does_not_record_successful_history() {
    let root = test_root("undo-noop-settle-failure");
    let history_path = root.join("history.json");
    let lock_dir = root.join("lock");
    let snapshot_root = root.join("snapshots");
    let cleanup_file = snapshot_root.join("settle-failure");
    let new_before = snapshot_root.join("new-before");
    let new_after = snapshot_root.join("new-after");
    fs::create_dir_all(&new_before).required("create new before snapshot");
    fs::create_dir_all(&new_after).required("create new after snapshot");
    fs::create_dir_all(&snapshot_root).required("create snapshot root");
    fs::write(&cleanup_file, b"not a directory").required("create cleanup failure");

    let mut redo = operation();
    redo.event_id = "settle-redo".to_owned();
    redo.before = snapshot_ref_at(
        &cleanup_file.to_string_lossy(),
        "settle-failure",
        "settle-before",
    );
    redo.after = snapshot_ref_at(
        &cleanup_file.to_string_lossy(),
        "settle-failure",
        "settle-after",
    );
    let initial_history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: Vec::new(),
        redo: vec![redo],
        stashes: None,
    };
    write_history(&history_path, &initial_history).required("write settle history");

    let new_operation = operation_with_event("settle-new", &new_before, &new_after);
    let error = record_successful_mutation_with_lock(
        &history_path,
        &lock_dir,
        &snapshot_root,
        new_operation.clone(),
        "2026-09-12T00:00:00Z",
        0,
    )
    .expect_err("settle cleanup failure must be returned");

    assert!(matches!(
        error,
        MutationHistoryTransactionError::Operation(error)
            if matches!(error.as_ref(), UndoError::SnapshotCleanupIo { .. })
    ));
    let committed = read_history(&history_path).required("read committed settle history");
    assert_eq!(committed.undo, vec![new_operation]);
    assert!(committed.redo.is_empty());
    assert!(new_before.exists());
    assert!(new_after.exists());
    assert!(cleanup_file.exists());
    let journal = read_redo_retention_journal(redo_retention_journal_path(&history_path))
        .required("failed cleanup root must stay queued in retention journal");
    assert_eq!(journal.phase, RedoRetentionJournalPhase::HistoryApplied);
    assert_eq!(journal.cleanup_roots, vec![cleanup_file]);
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn undo_mid_cleanup_failure_keeps_committed_history_and_queues_remaining_root() {
    let root = test_root("undo-mid-cleanup-failure");
    let history_path = root.join("history.json");
    let lock_dir = root.join("lock");
    let snapshot_root = root.join("snapshots");
    let first_dir = snapshot_root.join("redo-before");
    let second_dir = snapshot_root.join("redo-after");
    let new_before = snapshot_root.join("new-before");
    let new_after = snapshot_root.join("new-after");
    fs::create_dir_all(&first_dir).required("create first redo snapshot");
    fs::create_dir_all(&second_dir).required("create second redo snapshot");
    fs::create_dir_all(&new_before).required("create new before snapshot");
    fs::create_dir_all(&new_after).required("create new after snapshot");
    let locked_file_path = second_dir.join("locked.bin");
    fs::write(&locked_file_path, b"keep open").required("create file in second snapshot");
    // Keep an open handle on Windows (or remove dir perms on Unix) so removing
    // second_dir fails AFTER first_dir is already deleted.
    #[cfg(windows)]
    let _locked_handle = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked_file_path)
            .required("open exclusive handle to force mid-cleanup failure")
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&second_dir, fs::Permissions::from_mode(0o555))
            .required("make second_dir read-only");
    }

    let mut redo = operation();
    redo.event_id = "redo-mid-fail".to_owned();
    redo.before = snapshot_ref_at(&first_dir.to_string_lossy(), "redo-before", "rb");
    redo.after = snapshot_ref_at(&second_dir.to_string_lossy(), "redo-after", "ra");
    let initial_history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: Vec::new(),
        redo: vec![redo],
        stashes: None,
    };
    write_history(&history_path, &initial_history).required("write initial history");

    let new_operation = operation_with_event("new-op", &new_before, &new_after);
    let error = record_successful_mutation_with_lock(
        &history_path,
        &lock_dir,
        &snapshot_root,
        new_operation.clone(),
        "2026-09-12T00:00:00Z",
        0,
    )
    .required_err("mid-cleanup failure must surface cleanup error");
    assert!(matches!(
        error,
        MutationHistoryTransactionError::Operation(inner)
            if matches!(inner.as_ref(), UndoError::SnapshotCleanupIo { .. })
    ));

    // First dir was already deleted; history MUST NOT roll back to reference it,
    // new snapshots MUST survive, and second_dir MUST remain queued in the journal.
    assert!(!first_dir.exists());
    let committed = read_history(&history_path).required("read committed history");
    assert_eq!(committed.undo, vec![new_operation]);
    assert!(committed.redo.is_empty());
    assert!(new_before.exists());
    assert!(new_after.exists());
    let journal = read_redo_retention_journal(redo_retention_journal_path(&history_path))
        .required("pending cleanup queue journal must persist");
    assert_eq!(journal.phase, RedoRetentionJournalPhase::HistoryApplied);
    assert_eq!(journal.cleanup_roots, vec![second_dir.clone()]);

    #[cfg(windows)]
    drop(_locked_handle);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&second_dir, fs::Permissions::from_mode(0o755))
            .required("restore second_dir permissions");
    }

    // Recovery drains the remaining queued cleanup root idempotently.
    recover_redo_retaining_stashes_with_lock(&history_path, &lock_dir, &snapshot_root)
        .required("recover queued cleanup root");
    assert!(!second_dir.exists());
    assert!(!redo_retention_journal_path(&history_path).exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn snapshot_manifest_persists_total_bytes_and_retention_reads_it_in_o1() {
    let root = test_root("manifest-persisted-total-bytes");
    let snapshot = root.join("snap-1");
    fs::create_dir_all(snapshot.join("worktree")).required("create worktree dir");
    fs::write(snapshot.join("worktree").join("a.txt"), vec![b'x'; 256]).required("write payload");
    let mut snapshot_manifest = manifest();
    snapshot_manifest.workspace_files.clear();
    snapshot_manifest.sidequests.clear();
    snapshot_manifest.worktree_files = vec![UndoSnapshotRef {
        file: snapshot.to_string_lossy().into_owned(),
        rel: "worktree/a.txt".to_owned(),
        state_hash: "h".to_owned(),
    }];
    write_snapshot_manifest(&snapshot, &snapshot_manifest).required("write manifest");

    let persisted = super::manifest::read_persisted_snapshot_bytes(&snapshot)
        .required("totalBytes persisted in manifest");
    assert!(persisted > 256);

    // Even if an unreferenced stray file is dropped into the directory, O(1) measurement reads
    // the persisted manifest total instead of walking the snapshot directory tree.
    fs::write(
        snapshot.join("worktree").join("stray.bin"),
        vec![b'y'; 4096],
    )
    .required("write stray file");
    let measured = super::retention::measure_snapshot_tree(&snapshot, u64::MAX)
        .required("measure snapshot tree from manifest");
    assert_eq!(measured.bytes, persisted);

    // Legacy manifests without totalBytes fall back to directory walk.
    let legacy = root.join("snap-legacy");
    fs::create_dir_all(legacy.join("worktree")).required("create legacy dir");
    fs::write(legacy.join("worktree").join("b.txt"), vec![b'z'; 300]).required("write legacy file");
    fs::write(legacy.join("manifest.json"), br#"{"version":1}"#).required("write legacy manifest");
    let legacy_measured = super::retention::measure_snapshot_tree(&legacy, u64::MAX)
        .required("fallback walk for legacy snapshot");
    assert!(legacy_measured.bytes >= 300);

    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn inspect_and_enforce_undo_retention_evicts_oldest_entries_and_deletes_snapshots() {
    let root = test_root("undo-retention-enforce");
    let workspace = root.join(".sd");
    let undo_dir = workspace.join("journal").join("undo");
    let snapshots = undo_dir.join("snapshots");
    fs::create_dir_all(&snapshots).required("create snapshots dir");

    let mut ops = Vec::new();
    for idx in 1..=4usize {
        let before_dir = snapshots.join(format!("ev-{idx}-before"));
        let after_dir = snapshots.join(format!("ev-{idx}-after"));
        fs::create_dir_all(&before_dir).required("create before dir");
        fs::create_dir_all(&after_dir).required("create after dir");
        fs::write(before_dir.join("data.bin"), vec![b'a'; 1024]).required("write before");
        fs::write(after_dir.join("data.bin"), vec![b'b'; 1024]).required("write after");

        let mut op = operation();
        op.event_id = format!("ev-{idx}");
        op.before = snapshot_ref_at(
            &before_dir.to_string_lossy(),
            &format!("snapshots/ev-{idx}-before"),
            "before-hash",
        );
        op.after = snapshot_ref_at(
            &after_dir.to_string_lossy(),
            &format!("snapshots/ev-{idx}-after"),
            "after-hash",
        );
        ops.push(op);
    }

    let history_path = undo_dir.join("history.json");
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: ops,
            redo: Vec::new(),
            stashes: None,
        },
    )
    .required("write undo history");

    let retention = UndoRetention {
        max_entries: 2,
        max_bytes: 1024 * 1024,
        min_entries: 1,
    };
    let scan = inspect_undo_retention(&workspace, retention).required("inspect undo retention");
    assert_eq!(scan.total_entries, 4);
    assert_eq!(scan.evictable_entries, 2);

    let pruned =
        enforce_undo_retention(&workspace, &undo_dir, retention).required("enforce undo retention");
    assert_eq!(pruned.evicted_entries, 2);
    assert!(pruned.reclaimed_bytes >= 4096);

    let after = read_history(&history_path).required("read pruned undo history");
    assert_eq!(
        after
            .undo
            .iter()
            .map(|op| op.event_id.as_str())
            .collect::<Vec<_>>(),
        vec!["ev-3", "ev-4"]
    );
    assert!(!snapshots.join("ev-1-before").exists());
    assert!(!snapshots.join("ev-2-after").exists());
    assert!(snapshots.join("ev-3-before").is_dir());
    assert!(snapshots.join("ev-4-after").is_dir());

    let rescan = inspect_undo_retention(&workspace, retention).required("rescan undo retention");
    assert_eq!(rescan.evictable_entries, 0);

    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn cleanup_snapshot_roots_deletes_validated_children() {
    let root = test_root("cleanup-snapshot-roots");
    let snapshot_root = root.join("snapshots");
    let first = snapshot_root.join("first");
    let second = snapshot_root.join("second/nested");
    fs::create_dir_all(&first).required("create first snapshot root");
    fs::create_dir_all(&second).required("create second snapshot root");
    fs::write(first.join("payload"), b"first").required("write first payload");
    fs::write(second.join("payload"), b"second").required("write second payload");

    cleanup_snapshot_roots(&snapshot_root, &[first.clone(), second.clone()])
        .required("cleanup snapshot roots");

    assert!(!first.exists());
    assert!(!second.exists());
    assert!(snapshot_root.exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn mutation_history_reclaims_relocated_snapshot_paths_after_retention_eviction() {
    let root = test_root("mutation-history-relocated-snapshots");
    let history_path = root.join("history.json");
    let lock_dir = root.join("lock");
    let previous_snapshot_root = root.join("previous").join("snapshots");
    let snapshot_root = root.join("current").join("snapshots");
    let stale_before = snapshot_root.join("stale-before");
    let stale_after = snapshot_root.join("stale-after");
    let new_before = snapshot_root.join("new-before");
    let new_after = snapshot_root.join("new-after");
    for directory in [&stale_before, &stale_after, &new_before, &new_after] {
        fs::create_dir_all(directory).required("create snapshot");
    }

    let mut stale_operation = operation_with_event("stale", &stale_before, &stale_after);
    stale_operation.before.file = previous_snapshot_root
        .join("stale-before")
        .to_string_lossy()
        .into_owned();
    stale_operation.after.file = previous_snapshot_root
        .join("stale-after")
        .to_string_lossy()
        .into_owned();
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![stale_operation],
            redo: Vec::new(),
            stashes: None,
        },
    )
    .required("write relocated history");

    record_successful_mutation_with_retention(
        &history_path,
        &lock_dir,
        &snapshot_root,
        operation_with_event("new", &new_before, &new_after),
        "2026-11-23T12:00:00Z",
        UndoRetention {
            max_entries: 1,
            max_bytes: DEFAULT_UNDO_MAX_BYTES,
            min_entries: 1,
        },
    )
    .required("record mutation after workspace move");

    let history = read_history(&history_path).required("read relocated history");
    assert_eq!(history.undo.len(), 1);
    assert_eq!(history.undo[0].event_id, "new");
    assert!(!stale_before.exists());
    assert!(!stale_after.exists());
    assert!(new_before.exists());
    assert!(new_after.exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn cleanup_snapshot_roots_is_idempotent_for_missing_roots() {
    let root = test_root("cleanup-snapshot-roots-missing");
    let snapshot_root = root.join("snapshots");
    let missing = snapshot_root.join("missing");
    fs::create_dir_all(&snapshot_root).required("create snapshot root");

    cleanup_snapshot_roots(&snapshot_root, std::slice::from_ref(&missing))
        .required("missing snapshot root cleanup");
    cleanup_snapshot_roots(&snapshot_root, std::slice::from_ref(&missing))
        .required("repeated missing snapshot root cleanup");

    assert!(snapshot_root.exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn cleanup_snapshot_roots_validates_all_roots_before_deleting() {
    let root = test_root("cleanup-snapshot-roots-preflight");
    let snapshot_root = root.join("snapshots");
    let valid = snapshot_root.join("valid");
    let invalid = snapshot_root.join("invalid");
    fs::create_dir_all(&valid).required("create valid cleanup root");
    fs::write(valid.join("payload"), b"payload").required("write valid payload");
    fs::write(&invalid, b"not a directory").required("write invalid cleanup root");

    let error = cleanup_snapshot_roots(&snapshot_root, &[valid.clone(), invalid.clone()])
        .expect_err("invalid cleanup root must fail before deletion");

    assert!(matches!(
        error,
        UndoError::SnapshotCleanupIo { path, operation, .. }
            if path == invalid && operation == "remove"
    ));
    assert!(valid.exists());
    assert!(invalid.exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn cleanup_snapshot_roots_rejects_outside_or_traversal_without_partial_cleanup() {
    let root = test_root("cleanup-snapshot-roots-rejects");
    let snapshot_root = root.join("snapshots");
    let valid = snapshot_root.join("valid");
    let outside = root.join("outside");
    fs::create_dir_all(&valid).required("create valid snapshot root");
    fs::create_dir_all(&outside).required("create outside root");

    let traversal = snapshot_root.join("../outside");
    let error = cleanup_snapshot_roots(&snapshot_root, &[valid.clone(), traversal])
        .expect_err("traversal cleanup root must be rejected");

    assert!(matches!(
        error,
        UndoError::Validation {
            field: "cleanupRoot",
            ..
        }
    ));
    assert!(valid.exists());
    assert!(outside.exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn redo_retention_persists_duplicate_rejection_without_file_mutation() {
    let root = test_root("redo-retention-persists-duplicate");
    let history_path = root.join("history.json");
    let existing = UndoStashEntry {
        event_id: "same-event".to_owned(),
        command: "existing".to_owned(),
        recorded_at: "2026-01-01T00:00:00Z".to_owned(),
        discarded_at: "2026-01-02T00:00:00Z".to_owned(),
        stash: snapshot_ref_at(
            &root.join("snapshots/same").to_string_lossy(),
            "snapshots/same",
            "same",
        ),
    };
    let mut redo_operation = operation();
    redo_operation.event_id = "same-event".to_owned();
    redo_operation.stash = Some(snapshot_ref_at(
        &root.join("snapshots/other").to_string_lossy(),
        "snapshots/other",
        "other",
    ));
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: Vec::new(),
            redo: vec![redo_operation],
            stashes: Some(vec![existing]),
        },
    )
    .required("write duplicate history");
    let original_bytes = fs::read(&history_path).required("read original history");

    let error = discard_redo_retaining_stashes_at_path(&history_path, "2026-02-04T04:05:06Z", 1)
        .expect_err("duplicate stash identity must fail closed");

    assert!(matches!(
        error,
        UndoError::DuplicateStashIdentity { identity }
            if identity == "eventId:same-event"
    ));
    assert_eq!(
        fs::read(&history_path).required("read unchanged history"),
        original_bytes
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn redo_retention_rejects_duplicate_stash_identity_without_mutating_history() {
    let existing = UndoStashEntry {
        event_id: "same-event".to_owned(),
        command: "existing".to_owned(),
        recorded_at: "2026-01-01T00:00:00Z".to_owned(),
        discarded_at: "2026-01-02T00:00:00Z".to_owned(),
        stash: snapshot_ref_at("/repo/snapshots/same", "snapshots/same", "same"),
    };
    let mut redo_operation = operation();
    redo_operation.event_id = "same-event".to_owned();
    redo_operation.stash = Some(snapshot_ref_at(
        "/repo/snapshots/other",
        "snapshots/other",
        "other",
    ));
    let mut history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: Vec::new(),
        redo: vec![redo_operation],
        stashes: Some(vec![existing]),
    };
    let original = history.clone();

    let error = discard_redo_retaining_stashes(&mut history, "2026-01-07T00:00:00Z", 1)
        .expect_err("duplicate stash identity must fail closed");

    assert!(matches!(
        error,
        UndoError::DuplicateStashIdentity { identity }
            if identity == "eventId:same-event"
    ));
    assert_eq!(history, original);
}

#[test]
fn missing_history_returns_empty_version_one_history() {
    let root = test_root("missing-history");
    let history = read_history(undo_history_path(&root)).required("missing history");
    assert_eq!(history, UndoHistory::default());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn history_rejects_malformed_and_unsupported_json() {
    let root = test_root("history-errors");
    let path = undo_history_path(&root);
    fs::create_dir_all(path.parent().required("history parent")).required("parent");
    fs::write(&path, b"{not-json").required("malformed");
    assert!(matches!(
        read_history(&path),
        Err(UndoError::Sidecar(SidecarError::Parse { .. }))
    ));
    fs::write(&path, br#"{"version":2,"undo":[],"redo":[]}"#).required("unsupported");
    assert!(matches!(
        read_history(&path),
        Err(UndoError::Sidecar(SidecarError::UnsupportedVersion { .. }))
    ));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn history_write_is_atomic_and_ends_with_one_newline() {
    let root = test_root("history-write");
    let path = undo_history_path(&root);
    write_history(
        &path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![operation()],
            redo: Vec::new(),
            stashes: None,
        },
    )
    .required("write history");
    let bytes = fs::read(&path).required("read history");
    assert!(bytes.ends_with(b"\n"));
    assert!(!bytes[..bytes.len() - 1].ends_with(b"\n"));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn history_move_requires_the_stack_top_and_moves_one_operation() {
    let mut history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: vec![
            UndoOperation {
                event_id: "event-1".to_owned(),
                ..operation()
            },
            UndoOperation {
                event_id: "event-2".to_owned(),
                ..operation()
            },
        ],
        redo: Vec::new(),
        stashes: None,
    };

    let moved = move_history_entry(&mut history, HistoryDirection::Undo, "event-2")
        .required("move undo entry");

    assert_eq!(moved.event_id, "event-2");
    assert_eq!(
        history
            .undo
            .iter()
            .map(|entry| entry.event_id.as_str())
            .collect::<Vec<_>>(),
        vec!["event-1"]
    );
    assert_eq!(
        history
            .redo
            .iter()
            .map(|entry| entry.event_id.as_str())
            .collect::<Vec<_>>(),
        vec!["event-2"]
    );

    let restored = move_history_entry(&mut history, HistoryDirection::Redo, "event-2")
        .required("move redo entry");
    assert_eq!(restored.event_id, "event-2");
    assert_eq!(history.undo.len(), 2);
    assert!(history.redo.is_empty());
}

#[test]
fn history_move_rejects_missing_or_non_top_event_without_mutating() {
    let mut history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: vec![operation()],
        redo: Vec::new(),
        stashes: None,
    };

    assert_eq!(
        move_history_entry(&mut history, HistoryDirection::Undo, ""),
        Err(HistoryMoveError::MissingEventId {
            direction: HistoryDirection::Undo
        })
    );
    assert_eq!(
        move_history_entry(&mut history, HistoryDirection::Undo, "event-2"),
        Err(HistoryMoveError::EventMismatch {
            direction: HistoryDirection::Undo,
            requested: "event-2".to_owned(),
            expected: "event-1".to_owned()
        })
    );
    assert_eq!(history.undo.len(), 1);
    assert!(history.redo.is_empty());
}

#[test]
fn history_move_drift_requires_current_snapshot_without_mutating() {
    let mut moved_operation = operation();
    moved_operation.after.state_hash = "recorded-after".to_owned();
    let mut history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: vec![moved_operation],
        redo: Vec::new(),
        stashes: None,
    };
    let original = history.clone();

    let error = move_history_entry_with_drift(
        &mut history,
        HistoryDirection::Undo,
        "event-1",
        "current-drift",
        None,
    )
    .expect_err("drift without a snapshot must fail");

    assert_eq!(
        error,
        HistoryMoveError::MissingDriftSnapshot {
            direction: HistoryDirection::Undo,
            expected: "recorded-after".to_owned(),
            actual: "current-drift".to_owned(),
        }
    );
    assert_eq!(history, original);
}

#[test]
fn history_move_drift_attaches_snapshot_and_selects_undo_target() {
    let mut moved_operation = operation();
    moved_operation.before.state_hash = "recorded-before".to_owned();
    moved_operation.after.state_hash = "recorded-after".to_owned();
    let current_snapshot = UndoSnapshotRef {
        state_hash: "current-drift".to_owned(),
        ..snapshot_ref()
    };
    let mut history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: vec![moved_operation.clone()],
        redo: Vec::new(),
        stashes: None,
    };

    let transition = move_history_entry_with_drift(
        &mut history,
        HistoryDirection::Undo,
        "event-1",
        "current-drift",
        Some(current_snapshot.clone()),
    )
    .required("move drifted undo entry");

    assert_eq!(transition.restore_snapshot, moved_operation.before);
    assert_eq!(transition.operation.stash, Some(current_snapshot.clone()));
    assert_eq!(history.redo, vec![transition.operation]);
    assert!(history.undo.is_empty());
}

#[test]
fn history_move_drift_redo_consumes_stash_and_selects_it() {
    let mut moved_operation = operation();
    moved_operation.before.state_hash = "recorded-before".to_owned();
    moved_operation.after.state_hash = "recorded-after".to_owned();
    let current_snapshot = UndoSnapshotRef {
        state_hash: "current-drift".to_owned(),
        ..snapshot_ref()
    };
    moved_operation.stash = Some(current_snapshot.clone());
    let mut history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: Vec::new(),
        redo: vec![moved_operation],
        stashes: None,
    };

    let transition = move_history_entry_with_drift(
        &mut history,
        HistoryDirection::Redo,
        "event-1",
        "recorded-before",
        None,
    )
    .required("move redo entry");

    assert_eq!(transition.restore_snapshot, current_snapshot);
    assert!(transition.operation.stash.is_none());
    assert_eq!(history.undo, vec![transition.operation]);
    assert!(history.redo.is_empty());
}

#[test]
fn snapshot_restore_plan_selects_and_validates_the_target_manifest() {
    let root = test_root("restore-plan");
    let snapshot = snapshot_path(&root, "event-1", SnapshotLabel::Before).required("snapshot path");
    let expected_manifest = manifest();
    write_snapshot_manifest(&snapshot, &expected_manifest).required("write manifest");

    let mut operation = operation();
    operation.before.file = snapshot.to_string_lossy().into_owned();
    let history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: vec![operation.clone()],
        redo: Vec::new(),
        stashes: None,
    };

    let plan = prepare_history_restore(&history, HistoryDirection::Undo, "event-1")
        .required("prepare restore");

    assert_eq!(plan.operation, operation);
    assert_eq!(plan.snapshot_dir, snapshot);
    assert_eq!(plan.manifest, expected_manifest);
    assert_eq!(history.undo.len(), 1);
    assert!(history.redo.is_empty());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn snapshot_restore_plan_rejects_missing_manifest_without_mutating_history() {
    let root = test_root("restore-plan-missing");
    let mut operation = operation();
    operation.before.file = root.join("missing-snapshot").to_string_lossy().into_owned();
    let history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: vec![operation],
        redo: Vec::new(),
        stashes: None,
    };
    let original = history.clone();

    let error = prepare_history_restore(&history, HistoryDirection::Undo, "event-1")
        .expect_err("missing manifest must fail");

    assert!(matches!(
        error,
        HistoryRestorePlanError::Manifest(UndoError::MissingSnapshotManifest { .. })
    ));
    assert_eq!(history, original);
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn history_restore_transaction_holds_lock_until_durable_completion() {
    let root = test_root("restore-transaction");
    let lock_dir = root.join("lock");
    let history_path = root.join("history.json");
    let snapshot = snapshot_path(&root, "event-1", SnapshotLabel::Before).required("snapshot path");
    let expected_manifest = manifest();
    write_snapshot_manifest(&snapshot, &expected_manifest).required("write manifest");

    let mut operation = operation();
    operation.before.file = snapshot.to_string_lossy().into_owned();
    let history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: vec![operation.clone()],
        redo: Vec::new(),
        stashes: None,
    };
    write_history(&history_path, &history).required("write history");

    let transaction =
        begin_history_restore(&history_path, &lock_dir, HistoryDirection::Undo, "event-1")
            .required("begin restore transaction");
    assert_eq!(transaction.plan().operation, operation);
    assert_eq!(
        read_history(&history_path).required("read preflight history"),
        history
    );

    let contention = crate::locks::LockGuard::acquire_with_options(
        &lock_dir,
        crate::locks::LockOptions::default().with_max_retries(0),
    )
    .required_err("transaction must hold the lock");
    assert!(matches!(
        contention,
        crate::locks::LockError::Contended { .. }
    ));

    transaction
        .complete_after_restore()
        .required("complete restore transaction");
    let completed = read_history(&history_path).required("read completed history");
    assert!(completed.undo.is_empty());
    assert_eq!(completed.redo, vec![operation]);
    assert!(!crate::locks::is_lock_held(
        &lock_dir,
        crate::locks::LockOptions::default().stale_after
    ));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn history_restore_recovers_after_payload_success_history_write_failure() {
    let root = test_root("restore-transaction-recovery");
    let lock_dir = root.join("lock");
    let history_path = root.join("history.json");
    let snapshot = snapshot_path(&root, "event-1", SnapshotLabel::Before).required("snapshot path");
    write_snapshot_manifest(&snapshot, &manifest()).required("write manifest");

    let mut operation = operation();
    operation.before.file = snapshot.to_string_lossy().into_owned();
    let history = UndoHistory {
        version: UNDO_VERSION,
        extra: BTreeMap::new(),
        undo: vec![operation.clone()],
        redo: Vec::new(),
        stashes: None,
    };
    write_history(&history_path, &history).required("write history");

    let transaction =
        begin_history_restore(&history_path, &lock_dir, HistoryDirection::Undo, "event-1")
            .required("begin restore transaction");
    fs::remove_file(&history_path).required("remove history file");
    fs::create_dir(&history_path).required("block history replacement");

    let error = transaction
        .complete_after_restore()
        .required_err("history write failure must be returned");
    assert!(matches!(
        error,
        HistoryRestoreTransactionError::Write(UndoError::Sidecar(SidecarError::Rename { .. }))
    ));
    assert!(history_restore_journal_path(&history_path).exists());

    assert!(matches!(
        read_history(&history_path).required_err("history directory must not parse"),
        UndoError::Sidecar(SidecarError::Read { .. })
    ));

    fs::remove_dir_all(&history_path).required("remove blocking directory");
    write_history(&history_path, &history).required("restore history after simulated failure");
    let outcome = recover_history_restore(&history_path, &lock_dir).required("recover restore");
    assert_eq!(outcome, HistoryRestoreRecoveryOutcome::Completed);
    let completed = read_history(&history_path).required("read recovered history");
    assert!(completed.undo.is_empty());
    assert_eq!(completed.redo, vec![operation]);
    assert!(!history_restore_journal_path(&history_path).exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn snapshot_manifest_round_trip_and_rejects_version_and_kind() {
    let root = test_root("manifest");
    let snapshot = snapshot_path(&root, "event-1", SnapshotLabel::Before).required("path");
    write_snapshot_manifest(&snapshot, &manifest()).required("write manifest");
    assert_eq!(
        read_snapshot_manifest(&snapshot).required("read manifest"),
        manifest()
    );
    let path = snapshot_manifest_path(&snapshot);
    let mut invalid_version: Value =
        serde_json::from_str(&fs::read_to_string(&path).required("read canonical manifest"))
            .required("parse canonical manifest");
    invalid_version["version"] = Value::from(2);
    fs::write(
        &path,
        serde_json::to_string(&invalid_version).required("serialize invalid version"),
    )
    .required("write invalid version");
    assert!(matches!(
        read_snapshot_manifest(&snapshot),
        Err(UndoError::Sidecar(SidecarError::UnsupportedVersion { .. }))
    ));
    let mut invalid_kind = invalid_version;
    invalid_kind["version"] = Value::from(1);
    invalid_kind["kind"] = Value::from("other");
    fs::write(
        &path,
        serde_json::to_string(&invalid_kind).required("serialize invalid kind"),
    )
    .required("write invalid kind");
    assert!(matches!(
        read_snapshot_manifest(&snapshot),
        Err(UndoError::Validation { field: "kind", .. })
    ));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn snapshot_drift_old_manifest_defaults_deleted_paths_and_omits_empty_list() {
    let root = test_root("snapshot-drift-manifest");
    let snapshot = snapshot_path(&root, "event-1", SnapshotLabel::Before).required("path");
    let path = snapshot_manifest_path(&snapshot);
    write_snapshot_manifest(&snapshot, &manifest()).required("write canonical manifest");
    let mut json: Value =
        serde_json::from_str(&fs::read_to_string(&path).required("read canonical manifest"))
            .required("parse canonical manifest");
    json.as_object_mut()
        .required("manifest object")
        .remove("deletedWorktreeFiles");
    fs::write(
        &path,
        serde_json::to_vec(&json).required("encode manifest without deletedWorktreeFiles"),
    )
    .required("write manifest without deletedWorktreeFiles");

    let parsed = read_snapshot_manifest(&snapshot).required("read canonical manifest");
    assert!(parsed.deleted_worktree_files.is_empty());
    let serialized = serde_json::to_string(&parsed).required("serialize parsed manifest");
    assert!(!serialized.contains("deletedWorktreeFiles"));

    // Legacy array-format manifests are rejected on normal reads until doctor migrates them.
    let legacy_json = serde_json::to_vec(&manifest()).required("encode array manifest");
    fs::write(&path, &legacy_json).required("write legacy array manifest");
    let error = read_snapshot_manifest(&snapshot)
        .required_err("normal read must reject legacy array manifest");
    assert!(error.to_string().contains("sd doctor fix"));

    let ws_paths = crate::workspace_paths::WorkspacePaths::new(&root);
    assert_eq!(
        inspect_legacy_undo_snapshot_manifests(&ws_paths)
            .required("detect legacy snapshot manifest"),
        vec![path.clone()]
    );
    assert_eq!(
        migrate_legacy_undo_snapshot_manifests_for_doctor(&ws_paths)
            .required("doctor migrates legacy snapshot manifest"),
        vec![path]
    );
    assert_eq!(
        read_snapshot_manifest(&snapshot).required("read migrated manifest"),
        manifest()
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn snapshot_paths_match_source_layout_and_labels() {
    let root = Path::new(r"C:\workspace\.sd");
    let undo = root.join("journal").join("undo");
    let snapshots = undo.join("snapshots");
    assert_eq!(undo_history_path(root), undo.join("history.json"));
    assert_eq!(snapshot_root(root), snapshots);
    assert_eq!(
        snapshot_path(root, "event-1", SnapshotLabel::Before).required("before"),
        snapshots.join("event-1-before")
    );
    assert_eq!(
        snapshot_path(root, "event-1", SnapshotLabel::After).required("after"),
        snapshots.join("event-1-after")
    );
    assert_eq!(
        snapshot_path(root, "event-1", SnapshotLabel::Current).required("current"),
        snapshots.join("event-1-current")
    );
}

#[test]
fn event_ids_reject_unsafe_path_forms_before_joining() {
    for event_id in ["", ".", "..", "a/b", r"a\b", "C:relative", "a\0b"] {
        assert!(snapshot_path(Path::new("root"), event_id, SnapshotLabel::Before).is_err());
    }
}

#[test]
fn archive_paths_accept_valid_relative_names() {
    for path in ["workspace/state.json", "worktree/src/main.rs", r"a\b.txt"] {
        validate_archive_path(path).required("valid archive path");
    }
}

#[test]
fn archive_paths_reject_empty_nul_absolute_and_parent_components() {
    assert!(validate_archive_path("").is_err());
    assert!(validate_archive_path("a\0b").is_err());
    let absolute = if cfg!(windows) {
        r"C:\archive\file"
    } else {
        "/archive/file"
    };
    assert!(validate_archive_path(absolute).is_err());
    assert!(validate_archive_path("../file").is_err());
    assert!(validate_archive_path("a/../file").is_err());
    if cfg!(windows) {
        assert!(validate_archive_path(r"a\..\file").is_err());
    }
}

#[test]
fn snapshot_hash_empty_vector_matches_sha256() {
    assert_eq!(
        hash_snapshot_entries(&[], None),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[test]
fn snapshot_hash_is_independent_of_entry_order() {
    let first = vec![
        SnapshotHashEntry::new("b", b"two".to_vec()),
        SnapshotHashEntry::new("a", b"one".to_vec()),
    ];
    let second = vec![
        SnapshotHashEntry::new("a", b"one".to_vec()),
        SnapshotHashEntry::new("b", b"two".to_vec()),
    ];
    assert_eq!(
        hash_snapshot_entries(&first, None),
        hash_snapshot_entries(&second, None)
    );
}

#[test]
fn snapshot_hash_uses_nul_delimited_name_and_data_framing() {
    let entries = [SnapshotHashEntry::new("name", b"data".to_vec())];
    let mut expected = Sha256::new();
    expected.update(b"name");
    expected.update([0]);
    expected.update(b"data");
    expected.update([0]);
    assert_eq!(
        hash_snapshot_entries(&entries, None),
        hex_digest(expected.finalize())
    );
}

#[test]
fn snapshot_hash_state_info_changes_the_result() {
    let entries = [SnapshotHashEntry::new("name", b"data".to_vec())];
    assert_ne!(
        hash_snapshot_entries(&entries, None),
        hash_snapshot_entries(&entries, Some("state"))
    );
}

#[test]
fn workspace_json_hash_canonicalizes_keys_and_timestamps_recursively() {
    let first = [SnapshotHashEntry::new(
        "workspace/state.json",
        br#"{"updatedAt":"later","b":2,"nested":{"createdAt":1,"z":true},"createdAt":"now","a":1}"#
            .to_vec(),
    )];
    let second = [SnapshotHashEntry::new(
        "workspace/state.json",
        br#"{"a":1,"nested":{"z":true},"b":2}"#.to_vec(),
    )];
    assert_eq!(
        hash_snapshot_entries(&first, None),
        hash_snapshot_entries(&second, None)
    );
}

#[test]
fn invalid_workspace_json_falls_back_to_raw_bytes() {
    let entries = [SnapshotHashEntry::new(
        "workspace/invalid.json",
        b"{not-json".to_vec(),
    )];
    let actual = hash_snapshot_entries(&entries, None);
    let mut expected = Sha256::new();
    expected.update(b"workspace/invalid.json");
    expected.update([0]);
    expected.update(b"{not-json");
    expected.update([0]);
    assert_eq!(actual, hex_digest(expected.finalize()));
}

#[test]
fn non_workspace_json_remains_raw() {
    let entries = [SnapshotHashEntry::new(
        "worktree/state.json",
        br#"{"b":2,"a":1,"createdAt":"now"}"#.to_vec(),
    )];
    let actual = hash_snapshot_entries(&entries, None);
    let mut expected = Sha256::new();
    expected.update(b"worktree/state.json");
    expected.update([0]);
    expected.update(br#"{"b":2,"a":1,"createdAt":"now"}"#);
    expected.update([0]);
    assert_eq!(actual, hex_digest(expected.finalize()));
}

#[test]
fn undo_hygiene_scan_distinguishes_reachable_orphan_and_in_grace_residue() {
    let root = test_root("undo-hygiene-scan");
    let now_ms = 2_000_000_000_000;
    let grace_ms = 300_000;
    let history_path = undo_history_path(&root);
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![UndoOperation {
                before: snapshot_ref_at(
                    &snapshot_root(&root)
                        .join("reachable-before")
                        .to_string_lossy(),
                    "undo/snapshots/reachable-before",
                    "reachable-before",
                ),
                after: snapshot_ref_at(
                    &snapshot_root(&root)
                        .join("reachable-after")
                        .to_string_lossy(),
                    "undo/snapshots/reachable-after",
                    "reachable-after",
                ),
                ..operation()
            }],
            redo: Vec::new(),
            stashes: None,
        },
    )
    .required("write hygiene history");
    write_hygiene_snapshot(&root, "reachable-before", "1");
    write_hygiene_snapshot(&root, "reachable-after", "1");
    write_hygiene_snapshot(&root, "orphan-old", "1");
    write_hygiene_snapshot(&root, "orphan-recent", &(now_ms - 1_000).to_string());

    let undo_dir = history_path.parent().required("undo directory");
    fs::write(
        undo_dir.join("history.json.tmp.1.1"),
        b"stale temporary history",
    )
    .required("write stale history temp");
    fs::write(
        undo_dir.join(format!("history.json.tmp.{}.2", now_ms - 1_000)),
        b"recent temporary history",
    )
    .required("write recent history temp");

    let scan = scan_undo_hygiene(&root, now_ms, grace_ms).required("scan undo hygiene residue");

    assert_eq!(scan.grace_ms, grace_ms);
    assert_eq!(scan.orphan_snapshot_dirs, 1);
    assert_eq!(scan.pending_orphan_snapshot_dirs, 1);
    assert_eq!(scan.stale_temp_files, 1);
    assert_eq!(scan.pending_temp_files, 1);
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn undo_hygiene_reachability_uses_snapshot_file_identity() {
    let root = test_root("undo-hygiene-file-identity");
    let now_ms = 2_000_000_000_000;
    let history_path = undo_history_path(&root);
    let before = snapshot_root(&root).join("actual-before");
    let after = snapshot_root(&root).join("actual-after");
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![UndoOperation {
                before: snapshot_ref_at(
                    &before.to_string_lossy(),
                    "undo/snapshots/legacy-before",
                    "actual-before",
                ),
                after: snapshot_ref_at(
                    &after.to_string_lossy(),
                    "undo/snapshots/legacy-after",
                    "actual-after",
                ),
                ..operation()
            }],
            redo: Vec::new(),
            stashes: None,
        },
    )
    .required("write file-identity hygiene history");
    write_hygiene_snapshot(&root, "actual-before", "1");
    write_hygiene_snapshot(&root, "actual-after", "1");

    let scan =
        scan_undo_hygiene(&root, now_ms, 300_000).required("scan file-identity undo hygiene");
    assert_eq!(scan.orphan_snapshot_dirs, 0);
    assert_eq!(scan.pending_orphan_snapshot_dirs, 0);
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn undo_hygiene_reclaim_removes_only_grace_expired_unreachable_residue() {
    let root = test_root("undo-hygiene-reclaim");
    let lock_dir = root.join("lock");
    let now_ms = 2_000_000_000_000;
    let grace_ms = 300_000;
    let history_path = undo_history_path(&root);
    write_history(
        &history_path,
        &UndoHistory {
            version: UNDO_VERSION,
            extra: BTreeMap::new(),
            undo: vec![UndoOperation {
                before: snapshot_ref_at(
                    &snapshot_root(&root)
                        .join("reachable-before")
                        .to_string_lossy(),
                    "undo/snapshots/reachable-before",
                    "reachable-before",
                ),
                after: snapshot_ref_at(
                    &snapshot_root(&root)
                        .join("reachable-after")
                        .to_string_lossy(),
                    "undo/snapshots/reachable-after",
                    "reachable-after",
                ),
                ..operation()
            }],
            redo: Vec::new(),
            stashes: None,
        },
    )
    .required("write hygiene history");
    write_hygiene_snapshot(&root, "reachable-before", "1");
    write_hygiene_snapshot(&root, "reachable-after", "1");
    write_hygiene_snapshot(&root, "orphan-old", "1");
    write_hygiene_snapshot(&root, "orphan-recent", &(now_ms - 1_000).to_string());

    let undo_dir = history_path.parent().required("undo directory");
    let stale_temp = undo_dir.join("history.json.tmp.1.1");
    let recent_temp = undo_dir.join(format!("history.json.tmp.{}.2", now_ms - 1_000));
    fs::write(&stale_temp, b"stale temporary history").required("write stale history temp");
    fs::write(&recent_temp, b"recent temporary history").required("write recent history temp");

    let expected_bytes = fs::metadata(snapshot_root(&root).join("orphan-old").join("payload.txt"))
        .required("stat orphan payload")
        .len()
        + fs::metadata(snapshot_manifest_path(
            snapshot_root(&root).join("orphan-old"),
        ))
        .required("stat orphan manifest")
        .len()
        + fs::metadata(&stale_temp)
            .required("stat stale history temp")
            .len();
    let reclaim =
        reclaim_undo_hygiene(&root, &lock_dir, now_ms, grace_ms).required("reclaim undo hygiene");

    assert_eq!(reclaim.scan.orphan_snapshot_dirs, 1);
    assert_eq!(reclaim.scan.stale_temp_files, 1);
    assert_eq!(reclaim.removed_objects, 2);
    assert_eq!(reclaim.reclaimed_bytes, expected_bytes);
    assert!(reclaim.errors.is_empty());
    assert!(!snapshot_root(&root).join("orphan-old").exists());
    assert!(!stale_temp.exists());
    assert!(snapshot_root(&root).join("reachable-before").exists());
    assert!(snapshot_root(&root).join("reachable-after").exists());
    assert!(snapshot_root(&root).join("orphan-recent").exists());
    assert!(recent_temp.exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn undo_hygiene_reclaim_refuses_a_contended_writer_lock() {
    let root = test_root("undo-hygiene-lock");
    let lock_dir = root.join("lock");
    let now_ms = 2_000_000_000_000;
    let history_path = undo_history_path(&root);
    write_history(&history_path, &UndoHistory::default()).required("write hygiene history");
    write_hygiene_snapshot(&root, "orphan-old", "1");
    let _lock = crate::locks::LockGuard::acquire(&lock_dir).required("hold hygiene lock");

    let error = reclaim_undo_hygiene_with_lock_options(
        &root,
        &lock_dir,
        now_ms,
        300_000,
        LockOptions::default().with_max_retries(0),
    )
    .required_err("contended hygiene reclaim must fail");

    assert!(matches!(
        error,
        UndoHygieneTransactionError::Acquire(crate::locks::LockError::Contended { .. })
    ));
    assert!(snapshot_root(&root).join("orphan-old").exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn undo_hygiene_parses_numeric_and_rfc3339_snapshot_timestamps() {
    assert_eq!(parse_timestamp_ms("2_000"), None);
    assert_eq!(parse_timestamp_ms("2000"), Some(2_000));
    assert_eq!(parse_timestamp_ms("1970-01-01T00:00:01.250Z"), Some(1_250));
}

fn write_hygiene_snapshot(root: &Path, name: &str, created_at: &str) {
    let snapshot = snapshot_root(root).join(name);
    fs::create_dir_all(&snapshot).required("create hygiene snapshot");
    fs::write(snapshot.join("payload.txt"), name.as_bytes()).required("write hygiene payload");
    write_snapshot_manifest(
        &snapshot,
        &SnapshotManifest {
            created_at: created_at.to_owned(),
            ..manifest()
        },
    )
    .required("write hygiene manifest");
}
