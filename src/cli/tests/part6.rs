use super::*;

#[test]
fn history_move_resolves_repository_from_subdirectory() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    cli_workspace(root, "seed").required("initialize subdirectory history workspace");
    let subdir = root.join("src");
    fs::create_dir_all(&subdir).required("create repository subdirectory");

    let rejected = assert_failed(
        &render_at(&subdir, ["undo", "unknown-history-event"]),
        "undo",
    );
    assert!(
        rejected["error"]
            .as_str()
            .is_some_and(|error| error.contains("nothing to undo")),
        "subdirectory undo must resolve repository history: {rejected}"
    );
}

#[test]
fn workspace_context_recovers_payload_applied_history_restore_on_startup() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open startup recovery workspace");
    let history_path = context.store.undo_history_path();
    let journal_path = crate::undo::history_restore_journal_path(&history_path);
    let history_before = UndoHistory::default();
    let operation = UndoOperation {
        extra: BTreeMap::new(),
        event_id: "event-startup-recovery".to_owned(),
        command: "revert".to_owned(),
        argv: vec!["revert".to_owned(), "src/main.rs".to_owned()],
        worktree: "main".to_owned(),
        status: UndoStatus::Ok,
        recorded_at: "2026-09-20T00:00:00.000Z".to_owned(),
        before: UndoSnapshotRef {
            file: "before".to_owned(),
            rel: "before".to_owned(),
            state_hash: "before".to_owned(),
        },
        after: UndoSnapshotRef {
            file: "after".to_owned(),
            rel: "after".to_owned(),
            state_hash: "after".to_owned(),
        },
        worktree_extra: None,
        stash: None,
    };
    let history_after = UndoHistory {
        extra: BTreeMap::new(),
        version: UNDO_VERSION,
        undo: Vec::new(),
        redo: vec![operation],
        stashes: None,
    };
    write_history(&history_path, &history_before).required("write startup recovery history");
    write_history_restore_journal(
        &journal_path,
        &HistoryRestoreJournal {
            version: HISTORY_RESTORE_JOURNAL_VERSION,
            direction: HistoryDirection::Undo,
            event_id: "event-startup-recovery".to_owned(),
            history_path: history_path.to_string_lossy().into_owned(),
            snapshot_dir: root
                .join(".sd/journal/undo/snapshots/event-startup-recovery-before")
                .to_string_lossy()
                .into_owned(),
            phase: HistoryRestoreJournalPhase::PayloadApplied,
            history_before: history_before.clone(),
            history_after: history_after.clone(),
        },
    )
    .required("write startup recovery journal");

    crate::workspace_init::cli_workspace(root, "recover").required("recover startup history");

    assert_eq!(
        read_history(&history_path).required("read recovered startup history"),
        history_after
    );
    assert!(!journal_path.exists());
}

#[test]
fn prepared_history_restore_fails_closed_without_moving_history_on_startup() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open prepared recovery workspace");
    let history_path = context.store.undo_history_path();
    let journal_path = crate::undo::history_restore_journal_path(&history_path);
    let operation = UndoOperation {
        extra: BTreeMap::new(),
        event_id: "event-prepared-recovery".to_owned(),
        command: "revert".to_owned(),
        argv: vec!["revert".to_owned(), "src/main.rs".to_owned()],
        worktree: "main".to_owned(),
        status: UndoStatus::Ok,
        recorded_at: "2026-09-20T00:00:00.000Z".to_owned(),
        before: UndoSnapshotRef {
            file: "before".to_owned(),
            rel: "before".to_owned(),
            state_hash: "before".to_owned(),
        },
        after: UndoSnapshotRef {
            file: "after".to_owned(),
            rel: "after".to_owned(),
            state_hash: "after".to_owned(),
        },
        worktree_extra: None,
        stash: None,
    };
    let history_before = UndoHistory {
        extra: BTreeMap::new(),
        version: UNDO_VERSION,
        undo: vec![operation.clone()],
        redo: Vec::new(),
        stashes: None,
    };
    let history_after = UndoHistory {
        extra: BTreeMap::new(),
        version: UNDO_VERSION,
        undo: Vec::new(),
        redo: vec![operation],
        stashes: None,
    };
    write_history(&history_path, &history_after).required("write prepared recovery history");
    write_history_restore_journal(
        &journal_path,
        &HistoryRestoreJournal {
            version: HISTORY_RESTORE_JOURNAL_VERSION,
            direction: HistoryDirection::Undo,
            event_id: "event-prepared-recovery".to_owned(),
            history_path: history_path.to_string_lossy().into_owned(),
            snapshot_dir: root
                .join(".sd/journal/undo/snapshots/event-prepared-recovery-before")
                .to_string_lossy()
                .into_owned(),
            phase: HistoryRestoreJournalPhase::Prepared,
            history_before: history_before.clone(),
            history_after: history_after.clone(),
        },
    )
    .required("write prepared recovery journal");

    let error = match crate::workspace_init::cli_workspace(root, "recover") {
        Ok(_) => panic!("prepared history restore must fail closed"),
        Err(error) => error,
    };
    let message = error.to_string();
    assert!(message.contains("history restore recovery conflict"));
    assert!(message.contains("payload completion was not durably recorded"));
    assert_eq!(
        read_history(&history_path).required("read unchanged prepared recovery history"),
        history_after
    );
    assert!(journal_path.exists());
}

#[test]
fn workspace_context_recovers_redo_retention_on_startup() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open redo retention recovery workspace");
    let history_path = context.store.undo_history_path();
    let journal_path = crate::undo::redo_retention_journal_path(&history_path);
    let operation = UndoOperation {
        extra: BTreeMap::new(),
        event_id: "event-redo-recovery".to_owned(),
        command: "revert".to_owned(),
        argv: vec!["revert".to_owned(), "src/main.rs".to_owned()],
        worktree: "main".to_owned(),
        status: UndoStatus::Ok,
        recorded_at: "2026-09-20T00:00:00.000Z".to_owned(),
        before: UndoSnapshotRef {
            file: "before".to_owned(),
            rel: "before".to_owned(),
            state_hash: "before".to_owned(),
        },
        after: UndoSnapshotRef {
            file: "after".to_owned(),
            rel: "after".to_owned(),
            state_hash: "after".to_owned(),
        },
        worktree_extra: None,
        stash: None,
    };
    let history_before = UndoHistory {
        extra: BTreeMap::new(),
        version: UNDO_VERSION,
        undo: Vec::new(),
        redo: vec![operation],
        stashes: None,
    };
    let history_after = UndoHistory {
        extra: BTreeMap::new(),
        version: UNDO_VERSION,
        undo: Vec::new(),
        redo: Vec::new(),
        stashes: None,
    };
    let cleanup_root = context.store.undo_snapshot_root().join("stale-redo");
    fs::create_dir_all(&cleanup_root).required("create stale redo snapshot");
    fs::write(cleanup_root.join("payload"), b"stale").required("write stale redo snapshot");
    write_history(&history_path, &history_before).required("write redo recovery history");
    write_redo_retention_journal(
        &journal_path,
        &RedoRetentionJournal {
            version: REDO_RETENTION_JOURNAL_VERSION,
            history_path: history_path.to_string_lossy().into_owned(),
            phase: RedoRetentionJournalPhase::HistoryApplied,
            history_before,
            history_after: history_after.clone(),
            cleanup_roots: vec![cleanup_root.clone()],
        },
    )
    .required("write redo retention journal");

    workspace_context(root).required("recover redo retention on startup");

    assert_eq!(
        read_history(&history_path).required("read recovered redo history"),
        history_after
    );
    assert!(!journal_path.exists());
    assert!(!cleanup_root.exists());
}

#[test]
fn redo_drift_restores_tracked_edits_without_deleting_them() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    fs::write(root.join(".git/info/exclude"), b".sd/\n")
        .required("ignore soda workspace in tracked edit undo redo test");
    let git = Repository::open(root).required("open tracked edit undo redo repository");
    let mut config = git.config().required("open tracked edit undo redo config");
    config
        .set_str("core.autocrlf", "false")
        .required("configure tracked edit undo redo autocrlf");
    let head = git
        .head()
        .required("read tracked edit undo redo HEAD")
        .target()
        .required("tracked edit undo redo HEAD has a target");
    let have_rev = git
        .find_commit(head)
        .required("find tracked edit undo redo HEAD")
        .tree()
        .required("read tracked edit undo redo tree")
        .get_path(Path::new("src/main.rs"))
        .required("read tracked edit undo redo path")
        .id()
        .to_string();
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open tracked edit undo redo workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev,
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open tracked edit undo redo file");
    fs::write(root.join("src/main.rs"), b"a\nB\nc\n").required("write tracked edit undo redo");

    assert_success(&render_at(root, ["revert", "src/main.rs"]), "revert");
    let history_path = context.store.undo_history_path();
    let event_id = read_history(&history_path)
        .required("read tracked edit undo redo history")
        .undo
        .last()
        .required("tracked edit undo redo event exists")
        .event_id
        .clone();

    assert_success(&render_at(root, ["undo", event_id.as_str()]), "undo");
    let pending_after_undo = context
        .store
        .read("verify pending after undo")
        .required("read pending after tracked edit undo");
    assert_eq!(
        pending_after_undo.changelists[DEFAULT_CHANGELIST].files[0].action,
        "edit"
    );
    let history_after_undo =
        read_history(&history_path).required("read history after tracked edit undo");
    let redo_operation = history_after_undo
        .redo
        .last()
        .required("read tracked edit redo operation");
    let undo_manifest = read_snapshot_manifest(Path::new(&redo_operation.before.file))
        .required("read tracked edit undo manifest");
    assert!(undo_manifest
        .worktree_files
        .iter()
        .any(|reference| reference.rel == "worktree/src/main.rs"));
    let redo_manifest = read_snapshot_manifest(Path::new(&redo_operation.after.file))
        .required("read tracked edit redo manifest");
    assert!(redo_manifest
        .worktree_files
        .iter()
        .any(|reference| reference.rel == "worktree/src/main.rs"));
    let prepared_pending = prepare_pending_for_history_restore(
        &pending_after_undo,
        root,
        &[String::from("src/main.rs")],
        &[],
    );
    assert_eq!(
        prepared_pending.changelists[DEFAULT_CHANGELIST].files[0].action,
        "edit"
    );
    fs::write(root.join("src/other.rs"), b"drift\n").required("write tracked edit drift");

    assert_success(&render_at(root, ["redo", event_id.as_str()]), "redo");
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read tracked edit after redo"),
        b"a\nb\nc\n"
    );
}

#[test]
fn revert_submitted_edit_opens_inverse_edit_in_a_new_changelist() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open submitted edit repository");
    fs::write(root.join("src/main.rs"), b"submitted change\n")
        .required("write submitted edit file");
    let mut index = git.index().required("read submitted edit index");
    index
        .add_path(Path::new("src/main.rs"))
        .required("stage submitted edit");
    let tree_id = index.write_tree().required("write submitted edit tree");
    index.write().required("persist submitted edit index");
    let tree = git.find_tree(tree_id).required("find submitted edit tree");
    let parent_id = git
        .head()
        .required("read submitted edit parent")
        .target()
        .required("submitted edit parent has an object id");
    let parent = git
        .find_commit(parent_id)
        .required("find submitted edit parent");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create submitted edit signature");
    let commit = git
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "submitted edit",
            &tree,
            &[&parent],
        )
        .required("create submitted edit commit");

    let result = assert_success(
        &render_at(root, ["revert", commit.to_string().as_str()]),
        "revert",
    );
    assert_eq!(result["data"][0]["revertOf"], commit.to_string());
    assert_eq!(result["data"][0]["paths"][0], "src/main.rs");
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read reverted submitted edit"),
        b"a\nb\nc\n"
    );
    let context =
        crate::workspace_init::cli_workspace(root, "verify").required("reopen submitted edit");
    let state = context
        .store
        .read("verify")
        .required("read submitted edit pending state");
    let changelist = result["data"][0]["cl"]
        .as_str()
        .required("submitted edit result changelist");
    let opened = &state.changelists[changelist].files;
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].action, "edit");
    assert_eq!(
        opened[0].have_rev,
        git.blob(b"submitted change\n")
            .required("read submitted blob")
            .to_string()
    );

    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen reverted workspace")
        .store
        .read("verify")
        .required("read reverted pending state");
    assert!(persisted.changelists["default"].files.is_empty());
    assert!(!persisted.changelists.contains_key("feature"));
}

#[test]
fn revert_submitted_add_opens_inverse_delete() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open submitted add repository");
    fs::write(root.join("src/new.txt"), b"new file\n").required("write submitted add file");
    let mut index = git.index().required("read submitted add index");
    index
        .add_path(Path::new("src/new.txt"))
        .required("stage submitted add");
    index.write().required("persist submitted add index");
    let commit = repository.commit_current_index("submitted add");
    let target = git
        .find_commit(commit)
        .required("read submitted add commit");
    let parent = target.parent(0).required("read submitted add parent");
    assert_ne!(target.tree_id(), parent.tree_id());

    let result = assert_success(
        &render_at(root, ["revert", commit.to_string().as_str()]),
        "revert",
    );
    assert_eq!(result["data"][0]["revertOf"], commit.to_string());
    assert_eq!(result["data"][0]["paths"][0], "src/new.txt");
    assert!(!root.join("src/new.txt").exists());
    let context =
        crate::workspace_init::cli_workspace(root, "verify").required("reopen submitted add");
    let state = context
        .store
        .read("verify")
        .required("read submitted add pending state");
    let changelist = result["data"][0]["cl"]
        .as_str()
        .required("submitted add result changelist");
    let opened = &state.changelists[changelist].files;
    assert_eq!(opened[0].action, "delete");
    assert_eq!(
        opened[0].have_rev,
        git.blob(b"new file\n")
            .required("read submitted add blob")
            .to_string()
    );
}

#[test]
fn revert_submitted_delete_opens_inverse_add_with_parent_bytes() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open submitted delete repository");
    fs::remove_file(root.join("src/main.rs")).required("remove submitted delete file");
    let mut index = git.index().required("read submitted delete index");
    index
        .remove_path(Path::new("src/main.rs"))
        .required("stage submitted delete");
    index.write().required("persist submitted delete index");
    let commit = repository.commit_current_index("submitted delete");
    let target = git
        .find_commit(commit)
        .required("read submitted delete commit");
    let parent = target.parent(0).required("read submitted delete parent");
    assert_ne!(target.tree_id(), parent.tree_id());

    let result = assert_success(
        &render_at(root, ["revert", commit.to_string().as_str()]),
        "revert",
    );
    assert_eq!(result["data"][0]["paths"][0], "src/main.rs");
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read reverted submitted delete"),
        b"a\nb\nc\n"
    );
    let context =
        crate::workspace_init::cli_workspace(root, "verify").required("reopen submitted delete");
    let state = context
        .store
        .read("verify")
        .required("read submitted delete pending state");
    let changelist = result["data"][0]["cl"]
        .as_str()
        .required("submitted delete result changelist");
    let opened = &state.changelists[changelist].files;
    assert_eq!(opened[0].action, "add");
    assert_eq!(opened[0].have_rev, "0");
}

#[test]
fn revert_submitted_rejects_mode_changes_before_mutation() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    repository.commit_main_file_mode(0o100755, b"mode target\n");
    let git = Repository::open(root).required("open submitted mode repository");
    let target = git
        .head()
        .required("read submitted mode HEAD")
        .target()
        .required("submitted mode HEAD has a target");
    fs::write(root.join("src/main.rs"), b"mode target\n").required("write submitted mode worktree");
    let before_context =
        crate::workspace_init::cli_workspace(root, "before").required("open submitted mode");
    let read_optional = |path: &Path, label: &str| match fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => panic!("{label}: {error:?}"),
    };
    let pending_before = read_optional(
        &before_context.store.pending_path(),
        "read submitted mode pending",
    );
    let counter_before = read_optional(
        &before_context.store.counter_path(),
        "read submitted mode counter",
    );

    let result = assert_failed(
        &render_at(root, ["revert", target.to_string().as_str()]),
        "revert",
    );
    assert!(result["error"]
        .as_str()
        .required("submitted mode error")
        .contains("unsupported file mode"));
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read submitted mode worktree"),
        b"mode target\n"
    );
    let context =
        crate::workspace_init::cli_workspace(root, "verify").required("reopen submitted mode");
    assert_eq!(
        read_optional(
            &context.store.pending_path(),
            "read submitted mode pending after"
        ),
        pending_before,
    );
    assert_eq!(
        read_optional(
            &context.store.counter_path(),
            "read submitted mode counter after"
        ),
        counter_before,
    );
    let state = context
        .store
        .read("verify")
        .required("read submitted mode pending state");
    assert!(state.changelists["default"].files.is_empty());
    assert_eq!(state.changelists.len(), 1);
}

#[test]
fn revert_submitted_rejects_mixed_typechange_before_mutation() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open submitted typechange repository");
    fs::write(root.join("src/other.txt"), b"base\n").required("write typechange sibling");
    let mut index = git.index().required("read typechange setup index");
    index
        .add_path(Path::new("src/other.txt"))
        .required("stage typechange sibling");
    index.write().required("persist typechange setup index");
    repository.commit_current_index("typechange setup");

    fs::remove_file(root.join("src/main.rs")).required("remove typechange file");
    fs::create_dir(root.join("src/main.rs")).required("create typechange directory");
    fs::write(root.join("src/main.rs/child.txt"), b"child\n").required("write typechange child");
    fs::write(root.join("src/other.txt"), b"changed sibling\n")
        .required("write typechange sibling worktree");
    let mut index = git.index().required("read mixed typechange index");
    index
        .remove_path(Path::new("src/main.rs"))
        .required("remove mixed typechange main entry");
    index
        .add_path(Path::new("src/main.rs/child.txt"))
        .required("stage mixed typechange child");
    index
        .add_path(Path::new("src/other.txt"))
        .required("stage mixed typechange sibling");
    index.write().required("persist mixed typechange index");
    let target = repository.commit_current_index("mixed typechange");
    fs::remove_dir_all(root.join("src/main.rs")).required("remove target typechange directory");
    let before_context = crate::workspace_init::cli_workspace(root, "before")
        .required("open mixed typechange workspace");
    let read_optional = |path: &Path, label: &str| match fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => panic!("{label}: {error:?}"),
    };
    let pending_before = read_optional(
        &before_context.store.pending_path(),
        "read mixed typechange pending",
    );
    let counter_before = read_optional(
        &before_context.store.counter_path(),
        "read mixed typechange counter",
    );

    let result = assert_failed(
        &render_at(root, ["revert", target.to_string().as_str()]),
        "revert",
    );

    assert!(result["error"]
        .as_str()
        .required("mixed typechange error")
        .contains("unsupported file mode"));
    assert!(!root.join("src/main.rs").exists());
    assert_eq!(
        fs::read(root.join("src/other.txt")).required("read mixed typechange sibling"),
        b"changed sibling\n"
    );
    let context = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen mixed typechange workspace");
    assert_eq!(
        read_optional(
            &context.store.pending_path(),
            "read mixed typechange pending after"
        ),
        pending_before,
    );
    assert_eq!(
        read_optional(
            &context.store.counter_path(),
            "read mixed typechange counter after"
        ),
        counter_before,
    );
    let state = context
        .store
        .read("verify")
        .required("read mixed typechange pending state");
    assert!(state.changelists["default"].files.is_empty());
    assert_eq!(state.changelists.len(), 1);
}

#[test]
fn revert_submitted_rejects_invalid_target_shapes_before_mutation() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open submitted target repository");
    let initial = git
        .head()
        .required("read initial submitted target")
        .target()
        .required("initial submitted target has an object id");
    let initial_output = assert_failed(
        &render_at(root, ["revert", initial.to_string().as_str()]),
        "revert",
    );
    assert!(initial_output["error"]
        .as_str()
        .required("initial commit error")
        .contains("initial commit"));

    let empty = repository.commit_current_index("empty submitted change");
    let empty_output = assert_failed(
        &render_at(root, ["revert", empty.to_string().as_str()]),
        "revert",
    );
    assert!(empty_output["error"]
        .as_str()
        .required("empty commit error")
        .contains("no files to revert"));

    let tree = git
        .find_commit(empty)
        .required("find empty submitted commit")
        .tree_id();
    let non_commit_output = assert_failed(
        &render_at(root, ["revert", tree.to_string().as_str()]),
        "revert",
    );
    assert!(non_commit_output["error"]
        .as_str()
        .required("non-commit error")
        .contains("not a commit"));

    let unknown = "0123456789abcdef0123456789abcdef01234567";
    assert_failed(&render_at(root, ["revert", unknown]), "revert");

    assert_success(&render_at(root, ["change", "feature"]), "change");
    git.reference(
        "refs/heads/feature",
        initial,
        true,
        "create pending-name reference",
    )
    .required("create pending-name reference");
    let pending_output = assert_failed(&render_at(root, ["revert", "feature"]), "revert");
    assert!(pending_output["error"]
        .as_str()
        .required("pending change error")
        .contains("pending changelist"));
    let force_path_output = render_at(root, ["revert", "-f", "src/main.rs"]);
    assert_invalid(&force_path_output, "revert");
    assert!(json_output(&force_path_output)["error"]
        .as_str()
        .required("force path error")
        .contains("-f is only valid"));
}

#[test]
fn revert_submitted_delete_restores_missing_parent_directories() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open nested submitted delete repository");
    let nested_path = root.join("src/nested/deeper.txt");
    fs::create_dir_all(
        nested_path
            .parent()
            .required("nested submitted delete parent"),
    )
    .required("create nested submitted delete directory");
    fs::write(&nested_path, b"nested file\n").required("write nested submitted delete file");
    let mut index = git
        .index()
        .required("read nested submitted delete add index");
    index
        .add_path(Path::new("src/nested/deeper.txt"))
        .required("stage nested submitted delete add");
    index
        .write()
        .required("persist nested submitted delete add index");
    repository.commit_current_index("submitted nested add");

    fs::remove_file(&nested_path).required("remove nested submitted delete file");
    fs::remove_dir_all(
        nested_path
            .parent()
            .required("nested submitted delete parent after remove"),
    )
    .required("remove nested submitted delete directory");
    let mut index = git.index().required("read nested submitted delete index");
    index
        .remove_path(Path::new("src/nested/deeper.txt"))
        .required("stage nested submitted delete");
    index
        .write()
        .required("persist nested submitted delete index");
    let commit = repository.commit_current_index("submitted nested delete");

    assert_success(
        &render_at(root, ["revert", commit.to_string().as_str()]),
        "revert",
    );
    assert_eq!(
        fs::read(&nested_path).required("read restored nested submitted delete"),
        b"nested file\n"
    );
}

#[test]
fn revert_submitted_force_overwrites_later_head_change() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open force submitted repository");
    fs::write(root.join("src/main.rs"), b"target\n").required("write target submitted file");
    let mut index = git.index().required("read target submitted index");
    index
        .add_path(Path::new("src/main.rs"))
        .required("stage target submitted file");
    index.write().required("persist target submitted index");
    let target = repository.commit_current_index("target submitted change");

    fs::write(root.join("src/main.rs"), b"later\n").required("write later submitted file");
    let mut index = git.index().required("read later submitted index");
    index
        .add_path(Path::new("src/main.rs"))
        .required("stage later submitted file");
    index.write().required("persist later submitted index");
    repository.commit_current_index("later submitted change");

    let refused = assert_failed(
        &render_at(root, ["revert", target.to_string().as_str()]),
        "revert",
    );
    assert!(refused["error"]
        .as_str()
        .required("later head refusal")
        .contains("modified since change"));
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read later file after refusal"),
        b"later\n"
    );

    let result = assert_success(
        &render_at(root, ["revert", "-f", target.to_string().as_str()]),
        "revert",
    );
    assert_eq!(result["data"][0]["revertOf"], target.to_string());
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read forced reverted file"),
        b"a\nb\nc\n"
    );
}

#[test]
fn revert_submitted_rejects_opened_staged_and_untracked_barriers() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open barrier submitted repository");
    fs::write(root.join("src/main.rs"), b"target\n").required("write barrier target file");
    let mut index = git.index().required("read barrier target index");
    index
        .add_path(Path::new("src/main.rs"))
        .required("stage barrier target file");
    index.write().required("persist barrier target index");
    let target = repository.commit_current_index("barrier target change");

    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open barrier submitted workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: target.to_string(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open barrier submitted file");
    let opened = assert_failed(
        &render_at(root, ["revert", target.to_string().as_str()]),
        "revert",
    );
    assert!(opened["error"]
        .as_str()
        .required("opened barrier error")
        .contains("already opened"));

    let reopened = crate::workspace_init::cli_workspace(root, "reopen")
        .required("reopen barrier submitted workspace");
    sidecar::write_pending(
        &reopened.store.pending_path(),
        &default_pending_state("clear"),
    )
    .required("clear opened barrier");
    fs::write(root.join("src/main.rs"), b"staged\n").required("write staged barrier file");
    let mut index = git.index().required("read staged barrier index");
    index
        .add_path(Path::new("src/main.rs"))
        .required("stage staged barrier file");
    index.write().required("persist staged barrier index");
    let staged = assert_failed(
        &render_at(root, ["revert", target.to_string().as_str()]),
        "revert",
    );
    assert!(staged["error"]
        .as_str()
        .required("staged barrier error")
        .contains("staged changes"));

    let delete_repository = TestRepository::new();
    let delete_root = delete_repository.path.as_path();
    let delete_git = Repository::open(delete_root).required("open untracked collision repository");
    fs::remove_file(delete_root.join("src/main.rs")).required("remove untracked collision target");
    let mut delete_index = delete_git
        .index()
        .required("read untracked collision index");
    delete_index
        .remove_path(Path::new("src/main.rs"))
        .required("stage untracked collision target");
    delete_index
        .write()
        .required("persist untracked collision index");
    let delete_target = delete_repository.commit_current_index("untracked collision target");
    fs::write(delete_root.join("src/main.rs"), b"untracked\n")
        .required("write untracked collision file");
    let collision = assert_failed(
        &render_at(delete_root, ["revert", delete_target.to_string().as_str()]),
        "revert",
    );
    assert!(collision["error"]
        .as_str()
        .required("untracked collision error")
        .contains("untracked"));
}

#[test]
fn revert_all_can_scope_added_files_to_one_changelist() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["change", "feature"]), "change");
    assert_success(&render_at(root, ["change", "other"]), "change");
    let feature_path = root.join("src/feature.txt");
    let other_path = root.join("src/other.txt");
    fs::write(&feature_path, b"feature\n").required("write feature file");
    fs::write(&other_path, b"other\n").required("write other file");

    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
    for (changelist, path) in [("feature", "src/feature.txt"), ("other", "src/other.txt")] {
        context
            .store
            .open_file(
                changelist,
                OpenedFile {
                    workspace_path: path.to_owned(),
                    depot_path: format!("//depot/{path}"),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open added file");
    }

    let result = assert_success(
        &render_at(root, ["revert", "-a", "-c", "feature"]),
        "revert",
    );
    assert_eq!(result["data"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        fs::read(&feature_path)
            .expect_err("reverted scoped addition must be absent")
            .kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        fs::read(&other_path).required("read unrelated addition"),
        b"other\n"
    );

    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen scoped revert workspace")
        .store
        .read("verify")
        .required("read scoped revert state");
    assert!(!persisted.changelists.contains_key("feature"));
    assert_eq!(persisted.changelists["other"].files.len(), 1);
}

#[test]
fn revert_all_can_scope_tracked_edits_to_one_changelist() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open scoped edit revert repository");
    let head = git
        .head()
        .required("read scoped edit revert HEAD")
        .target()
        .required("scoped edit revert HEAD has a target");
    let have_rev = git
        .find_commit(head)
        .required("find scoped edit revert HEAD")
        .tree()
        .required("read scoped edit revert tree")
        .get_path(Path::new("src/main.rs"))
        .required("read scoped edit revert path")
        .id()
        .to_string();
    assert_success(&render_at(root, ["change", "feature"]), "change");
    assert_success(&render_at(root, ["change", "other"]), "change");

    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open scoped edit workspace");
    context
        .store
        .open_file(
            "feature",
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev,
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open scoped edit file");
    let added_path = root.join("src/other.txt");
    fs::write(&added_path, b"other\n").required("write scoped added file");
    context
        .store
        .open_file(
            "other",
            OpenedFile {
                workspace_path: "src/other.txt".to_owned(),
                depot_path: "//depot/src/other.txt".to_owned(),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "0".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open scoped added file");
    fs::write(root.join("src/main.rs"), b"scoped\n").required("write scoped edit");

    let result = assert_success(
        &render_at(root, ["revert", "-a", "-c", "feature"]),
        "revert",
    );
    assert_eq!(result["data"][0]["was"], "edit");
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read scoped restored edit"),
        b"a\nb\nc\n"
    );
    assert!(added_path.exists());

    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen scoped edit workspace")
        .store
        .read("verify")
        .required("read scoped edit state");
    assert!(!persisted.changelists.contains_key("feature"));
    assert_eq!(persisted.changelists["other"].files.len(), 1);
}

#[test]
fn revert_all_can_scope_tracked_deletes_to_one_changelist() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open scoped delete revert repository");
    let head = git
        .head()
        .required("read scoped delete revert HEAD")
        .target()
        .required("scoped delete revert HEAD has a target");
    let have_rev = git
        .find_commit(head)
        .required("find scoped delete revert HEAD")
        .tree()
        .required("read scoped delete revert tree")
        .get_path(Path::new("src/main.rs"))
        .required("read scoped delete revert path")
        .id()
        .to_string();
    assert_success(&render_at(root, ["change", "feature"]), "change");
    assert_success(&render_at(root, ["change", "other"]), "change");

    let other_path = root.join("src/other.txt");
    fs::write(&other_path, b"other\n").required("write scoped delete sibling");
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open scoped delete workspace");
    context
        .store
        .open_file(
            "feature",
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "delete".to_owned(),
                file_type: "text".to_owned(),
                have_rev,
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open scoped delete file");
    context
        .store
        .open_file(
            "other",
            OpenedFile {
                workspace_path: "src/other.txt".to_owned(),
                depot_path: "//depot/src/other.txt".to_owned(),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "0".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open scoped delete sibling");
    fs::remove_file(root.join("src/main.rs")).required("remove scoped delete file");

    let result = assert_success(
        &render_at(root, ["revert", "-a", "-c", "feature"]),
        "revert",
    );
    assert_eq!(result["data"][0]["was"], "delete");
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read scoped restored delete"),
        b"a\nb\nc\n"
    );
    assert!(other_path.exists());

    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen scoped delete workspace")
        .store
        .read("verify")
        .required("read scoped delete state");
    assert!(!persisted.changelists.contains_key("feature"));
    assert_eq!(persisted.changelists["other"].files.len(), 1);
}

#[test]
fn revert_tracked_edit_restores_recorded_baseline_and_clears_pending() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open tracked edit revert repository");
    let head = git
        .head()
        .required("read tracked edit revert HEAD")
        .target()
        .required("tracked edit revert HEAD has a target");
    let have_rev = git
        .find_commit(head)
        .required("find tracked edit revert HEAD")
        .tree()
        .required("read tracked edit revert tree")
        .get_path(Path::new("src/main.rs"))
        .required("read tracked edit revert path")
        .id()
        .to_string();
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open tracked edit workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev,
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open tracked edit file");
    fs::write(root.join("src/main.rs"), b"a\nB\nc\n").required("write tracked edit");

    let result = assert_success(&render_at(root, ["revert", "src/main.rs"]), "revert");
    assert_eq!(
        result["data"],
        json!([{
            "path": "src/main.rs",
            "action": "reverted",
            "cl": DEFAULT_CHANGELIST,
            "was": "edit",
        }])
    );
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read restored tracked edit"),
        b"a\nb\nc\n"
    );
    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen tracked edit workspace")
        .store
        .read("verify")
        .required("read restored tracked edit state");
    assert!(persisted.changelists[DEFAULT_CHANGELIST].files.is_empty());
}

#[test]
fn revert_tracked_edit_restores_checkout_form_bytes() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open checkout-form revert repository");
    let mut config = git.config().required("open checkout-form revert config");
    config
        .set_str("core.autocrlf", "true")
        .required("configure checkout-form revert autocrlf");
    let head = git
        .head()
        .required("read checkout-form revert HEAD")
        .target()
        .required("checkout-form revert HEAD has a target");
    let have_rev = git
        .find_commit(head)
        .required("find checkout-form revert HEAD")
        .tree()
        .required("read checkout-form revert tree")
        .get_path(Path::new("src/main.rs"))
        .required("read checkout-form revert path")
        .id()
        .to_string();
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open checkout-form revert workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev,
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open checkout-form revert file");
    fs::write(root.join("src/main.rs"), b"a\r\nB\r\nc\r\n").required("write checkout-form edit");

    assert_success(&render_at(root, ["revert", "src/main.rs"]), "revert");
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read checkout-form restore"),
        b"a\r\nb\r\nc\r\n"
    );
}
