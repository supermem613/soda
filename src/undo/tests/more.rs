use super::*;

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
    assert_eq!(
        undo_history_path(root),
        PathBuf::from(r"C:\workspace\.sd\journal\undo\history.json")
    );
    assert_eq!(
        snapshot_root(root),
        PathBuf::from(r"C:\workspace\.sd\journal\undo\snapshots")
    );
    assert_eq!(
        snapshot_path(root, "event-1", SnapshotLabel::Before).required("before"),
        PathBuf::from(r"C:\workspace\.sd\journal\undo\snapshots\event-1-before")
    );
    assert_eq!(
        snapshot_path(root, "event-1", SnapshotLabel::After).required("after"),
        PathBuf::from(r"C:\workspace\.sd\journal\undo\snapshots\event-1-after")
    );
    assert_eq!(
        snapshot_path(root, "event-1", SnapshotLabel::Current).required("current"),
        PathBuf::from(r"C:\workspace\.sd\journal\undo\snapshots\event-1-current")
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
