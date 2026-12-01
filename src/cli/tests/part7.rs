use super::*;

#[test]
fn revert_tracked_delete_restores_checkout_form_bytes() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open checkout-form delete repository");
    let mut config = git.config().required("open checkout-form delete config");
    config
        .set_str("core.autocrlf", "true")
        .required("configure checkout-form delete autocrlf");
    let head = git
        .head()
        .required("read checkout-form delete HEAD")
        .target()
        .required("checkout-form delete HEAD has a target");
    let have_rev = git
        .find_commit(head)
        .required("find checkout-form delete HEAD")
        .tree()
        .required("read checkout-form delete tree")
        .get_path(Path::new("src/main.rs"))
        .required("read checkout-form delete path")
        .id()
        .to_string();
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open checkout-form delete workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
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
        .required("open checkout-form delete file");
    fs::remove_file(root.join("src/main.rs")).required("remove checkout-form delete");

    assert_success(&render_at(root, ["revert", "src/main.rs"]), "revert");
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read checkout-form delete restore"),
        b"a\r\nb\r\nc\r\n"
    );
}

#[test]
fn revert_tracked_delete_restores_recorded_baseline_and_clears_pending() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open tracked delete revert repository");
    let head = git
        .head()
        .required("read tracked delete revert HEAD")
        .target()
        .required("tracked delete revert HEAD has a target");
    let have_rev = git
        .find_commit(head)
        .required("find tracked delete revert HEAD")
        .tree()
        .required("read tracked delete revert tree")
        .get_path(Path::new("src/main.rs"))
        .required("read tracked delete revert path")
        .id()
        .to_string();
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open tracked delete workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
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
        .required("open tracked delete file");
    fs::remove_file(root.join("src/main.rs")).required("remove tracked delete file");

    let result = assert_success(&render_at(root, ["revert", "src/main.rs"]), "revert");
    assert_eq!(
        result["data"],
        json!([{
            "path": "src/main.rs",
            "action": "reverted",
            "cl": DEFAULT_CHANGELIST,
            "was": "delete",
        }])
    );
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read restored tracked delete"),
        b"a\nb\nc\n"
    );
    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen tracked delete workspace")
        .store
        .read("verify")
        .required("read restored tracked delete state");
    assert!(persisted.changelists[DEFAULT_CHANGELIST].files.is_empty());
}

#[test]
fn revert_rejects_tracked_delete_for_executable_and_symlink_modes() {
    for (mode, contents, label) in [
        (0o100755, b"a\nb\nc\n".as_slice(), "Executable"),
        (0o120000, b"src/main.rs".as_slice(), "Symlink"),
    ] {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let have_rev = repository.commit_main_file_mode(mode, contents);
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open unsupported mode workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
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
            .required("open unsupported mode file");
        fs::remove_file(root.join("src/main.rs")).required("remove unsupported mode file");
        let before = fs::read(context.store.pending_path())
            .required("read unsupported mode pending before refusal");

        let output = assert_failed(&render_at(root, ["revert", "src/main.rs"]), "revert");
        assert!(output["error"]
            .as_str()
            .required("unsupported mode error")
            .contains(&format!("recorded Git file mode {label} is unsupported")));
        assert!(!root.join("src/main.rs").exists());
        assert_eq!(
            fs::read(context.store.pending_path())
                .required("read unsupported mode pending after refusal"),
            before
        );
    }
}

#[test]
fn revert_rolls_back_workspace_mutation_when_pending_persistence_fails() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open rollback repository");
    fs::write(root.join("src/locked.txt"), b"locked\n").required("write rollback sibling");
    let mut index = git.index().required("read rollback index");
    index
        .add_path(Path::new("src/locked.txt"))
        .required("stage rollback sibling");
    let tree_id = index.write_tree().required("write rollback tree");
    index.write().required("persist rollback index");
    let tree = git.find_tree(tree_id).required("find rollback tree");
    let head = git
        .head()
        .required("read rollback HEAD")
        .target()
        .required("rollback HEAD has a target");
    let parent = git.find_commit(head).required("find rollback parent");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create rollback signature");
    git.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "rollback sibling commit",
        &tree,
        &[&parent],
    )
    .required("create rollback sibling commit");
    let head = git
        .head()
        .required("read rollback updated HEAD")
        .target()
        .required("rollback updated HEAD has a target");
    let tree = git
        .find_commit(head)
        .required("find rollback updated HEAD")
        .tree()
        .required("read rollback updated tree");
    let main_rev = tree
        .get_path(Path::new("src/main.rs"))
        .required("read rollback main path")
        .id()
        .to_string();
    let locked_rev = tree
        .get_path(Path::new("src/locked.txt"))
        .required("read rollback locked path")
        .id()
        .to_string();
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open rollback workspace");
    for (path, have_rev) in [("src/main.rs", main_rev), ("src/locked.txt", locked_rev)] {
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: path.to_owned(),
                    depot_path: format!("//depot/{path}"),
                    action: "delete".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open rollback file");
    }
    fs::remove_file(root.join("src/main.rs")).required("remove rollback first file");
    let before_pending =
        fs::read(context.store.pending_path()).required("read rollback pending before");
    let error = context
        .store
        .revert_opened_files_with_pending_writer(
            root,
            &["src/main.rs".to_owned(), "src/locked.txt".to_owned()],
            None,
            false,
            "revert",
            |path, _| {
                Err(crate::sidecar::SidecarError::Write {
                    path: path.to_path_buf(),
                    source: Box::new(io::Error::new(
                        ErrorKind::PermissionDenied,
                        "injected pending write failure",
                    )),
                })
            },
        )
        .required_err("rollback revert should fail");
    assert!(error.to_string().contains("could not write sidecar"));
    assert!(!root.join("src/main.rs").exists());
    assert_eq!(
        fs::read(root.join("src/locked.txt")).required("read rollback sibling"),
        b"locked\n"
    );
    assert_eq!(
        fs::read(context.store.pending_path()).required("read rollback pending after"),
        before_pending
    );
}

#[test]
fn revert_rejects_unsupported_files_and_mixed_all_arguments_without_mutation() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "branch".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "1".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open edited file");
    let before = fs::read(context.store.pending_path()).required("read pending before refusal");

    let unsupported = render_at(root, ["revert", "src/main.rs"]);
    assert_failed(&unsupported, "revert");
    assert_eq!(
        fs::read(context.store.pending_path()).required("read pending after refusal"),
        before
    );
    assert!(root.join("src/main.rs").exists());

    let mixed = render_at(root, ["revert", "-a", "src/main.rs"]);
    assert_invalid(&mixed, "revert");
    assert_eq!(
        fs::read(context.store.pending_path()).required("read pending after mixed refusal"),
        before
    );
}

#[test]
fn revert_rejects_invalid_tracked_delete_revision_without_mutation() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open invalid delete workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "delete".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "not-a-blob".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open invalid delete file");
    fs::remove_file(root.join("src/main.rs")).required("remove invalid delete file");
    let before = fs::read(context.store.pending_path()).required("read invalid delete pending");

    let output = assert_failed(&render_at(root, ["revert", "src/main.rs"]), "revert");
    assert!(output["error"]
        .as_str()
        .required("invalid delete revision error")
        .contains("invalid recorded revision"));
    assert!(!root.join("src/main.rs").exists());
    assert_eq!(
        fs::read(context.store.pending_path())
            .required("read invalid delete pending after refusal"),
        before
    );
}

#[test]
fn revert_rejects_invalid_tracked_edit_revision_without_mutation() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open invalid edit workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "not-a-blob".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open invalid edit file");
    fs::write(root.join("src/main.rs"), b"dirty\n").required("write invalid edit");
    let before = fs::read(context.store.pending_path()).required("read invalid edit pending");

    let output = assert_failed(&render_at(root, ["revert", "src/main.rs"]), "revert");
    assert!(output["error"]
        .as_str()
        .required("invalid edit revision error")
        .contains("invalid recorded revision"));
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read invalid edit after refusal"),
        b"dirty\n"
    );
    assert_eq!(
        fs::read(context.store.pending_path()).required("read invalid edit pending after refusal"),
        before
    );
}

#[test]
fn workspace_command_rejects_invalid_arguments_and_lists_help() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_invalid(&render_at(root, ["change"]), "change");
    assert_invalid(&render_at(root, ["assign", "src/main.rs"]), "assign");
    assert_invalid(
        &render_at(root, ["chunk", "-c", "feature", "src/main.rs"]),
        "chunk",
    );
    assert_invalid(&render_at(root, ["chunks", "a", "b"]), "chunks");
    assert_invalid(&render_at(root, ["opened", "--all"]), "opened");
    assert_invalid(&render_at(root, ["abort", "extra"]), "abort");
    assert_invalid(&render_at(root, ["continue", "extra"]), "continue");

    let help = render_at(root, ["-h"]);
    assert_eq!(help.exit_code, SUCCESS_EXIT_CODE);
    for command in [
        "abort",
        "change",
        "continue",
        "assign",
        "chunk",
        "chunks",
        "conflicts",
        "diff",
        "files",
        "history",
        "opened",
    ] {
        assert!(help.stdout.contains(command), "missing {command} help");
    }
    assert!(help.stdout.contains("assign [options] <files...>"));
    assert!(help.stdout.contains("chunk [options] <spec>"));
}

#[test]
fn runtime_journal_writes_one_begin_end_pair_for_a_workspace_command() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    cli_workspace(root, "runtime-journal-seed").required("initialize runtime journal workspace");

    let output = assert_success(&render_at(root, ["status"]), "status");
    assert!(output["data"].is_object());

    let records = crate::journal::read_records(
        crate::workspace_paths::WorkspacePaths::from_repo_root(root).journal_dir(),
        isize::MAX,
    )
    .records;
    let begin_id = records
        .iter()
        .find_map(|record| match record {
            JournalRecord::Begin {
                command, event_id, ..
            } if command == "status" => Some(event_id.clone()),
            _ => None,
        })
        .required("status begin event");
    let end_id = records
        .iter()
        .find_map(|record| match record {
            JournalRecord::End { event_id, .. } if event_id == &begin_id => Some(event_id.clone()),
            _ => None,
        })
        .required("status end event");
    assert_eq!(
        records
            .iter()
            .filter(|record| matches!(
                record,
                JournalRecord::Begin { command, .. } if command == "status"
            ))
            .count(),
        1
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| matches!(
                record,
                JournalRecord::End { event_id, .. } if event_id == &begin_id
            ))
            .count(),
        1
    );
    assert_eq!(begin_id, end_id);
}

#[test]
fn quality_journal_since_accepts_runtime_timestamp() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open runtime journal timestamp workspace");
    fs::create_dir_all(context.store.journal_dir())
        .required("create runtime journal timestamp directory");

    let begin = json!({
        "type": "begin",
        "v": 1,
        "eventId": "runtime-event",
        "ts": 1700000000000_u64,
        "command": "status",
        "argv": ["status"],
        "cwd": root.to_string_lossy(),
        "worktree": null,
        "pid": 101
    });
    let end = json!({
        "type": "end",
        "v": 1,
        "eventId": "runtime-event",
        "ts": 1700000001000_u64,
        "status": "ok",
        "exitCode": 0,
        "durationMs": 1000
    });
    let segment = context.store.journal_dir().join("0000000001.ndjson");
    fs::write(
        segment,
        format!(
            "{}\n{}\n",
            serde_json::to_string(&begin).unwrap(),
            serde_json::to_string(&end).unwrap()
        ),
    )
    .required("write runtime journal timestamp records");

    let output = assert_success(
        &render_at(
            root,
            ["journal", "-s", "2023-11-14T00:00:00.000Z", "-c", "status"],
        ),
        "journal",
    );

    assert_eq!(output["data"]["count"], 1);
    assert_eq!(output["data"]["operations"][0]["eventId"], "runtime-event");
}

#[test]
fn journal_command_lists_details_and_undo_redo_filters() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open journal command workspace");
    let journal_dir = context.store.journal_dir();
    let worktree = context.worktree.clone();

    let ok_event = "journal-event-ok";
    let error_event = "journal-event-error";
    let append = |record| {
        let outcome = append_record(&journal_dir, &record, Default::default());
        assert!(outcome.persisted, "journal record was not persisted");
    };
    append(JournalRecord::Begin {
        v: 1,
        event_id: ok_event.to_owned(),
        ts: "2026-01-02T03:04:05.000Z".to_owned(),
        command: "revert".to_owned(),
        argv: vec!["revert".to_owned(), "src/main.rs".to_owned()],
        cwd: root.to_string_lossy().into_owned(),
        worktree: Some(worktree.clone()),
        pid: 101,
        sd_version: Some("0.1.0".to_owned()),
        recovery: Some(RecoveryMetadata {
            attempted: Some(false),
            reason: None,
            extra: BTreeMap::new(),
        }),
        undo: Some(UndoMetadata {
            snapshot_id: Some("snapshot-ok".to_owned()),
            available: None,
            eligible: Some(true),
            reason: None,
            extra: BTreeMap::new(),
        }),
    });
    append(JournalRecord::End {
        v: 1,
        event_id: ok_event.to_owned(),
        ts: "2026-01-02T03:04:06.000Z".to_owned(),
        status: JournalStatus::Ok,
        exit_code: Some(0),
        duration_ms: 1000,
        error_message: None,
        error: None,
        output_preview: Some(r#"{"detail":{"path":"src/main.rs","action":"reverted"}}"#.to_owned()),
        recovery: None,
        lifecycle_hooks: Some(LifecycleHooks::from([JournalLifecycleHook {
            hook: "post-merge".to_owned(),
            ran: true,
            exit_code: 0,
            duration_ms: 3,
            skipped: None,
            protocol_version: Some(1),
            executor: Some("approvedHost".to_owned()),
            executor_version: Some("1".to_owned()),
            hook_digest: Some("sha256:test".to_owned()),
            invocation_id: Some("invocation-journal".to_owned()),
            phase: Some("lifecycle".to_owned()),
            completion: Some("success".to_owned()),
            output_preview: Some("ok".to_owned()),
            warning: None,
            error: None,
            extra: BTreeMap::new(),
        }])),
        undo: None,
    });
    append(JournalRecord::Begin {
        v: 1,
        event_id: error_event.to_owned(),
        ts: "2026-01-02T04:04:05.000Z".to_owned(),
        command: "submit".to_owned(),
        argv: vec!["submit".to_owned()],
        cwd: root.to_string_lossy().into_owned(),
        worktree: Some(worktree),
        pid: 102,
        sd_version: None,
        recovery: None,
        undo: Some(UndoMetadata {
            snapshot_id: None,
            available: None,
            eligible: Some(false),
            reason: Some("submit failed".to_owned()),
            extra: BTreeMap::new(),
        }),
    });
    append(JournalRecord::End {
        v: 1,
        event_id: error_event.to_owned(),
        ts: "2026-01-02T04:04:06.000Z".to_owned(),
        status: JournalStatus::Error,
        exit_code: Some(1),
        duration_ms: 1000,
        error_message: Some("submit failed".to_owned()),
        error: Some(ErrorMetadata {
            name: Some("SubmitError".to_owned()),
            message: Some("submit failed".to_owned()),
            stack: None,
            code: Some("SUBMIT_FAILED".to_owned()),
            extra: BTreeMap::new(),
        }),
        output_preview: None,
        recovery: None,
        lifecycle_hooks: None,
        undo: None,
    });

    let history = UndoHistory {
        extra: BTreeMap::new(),
        version: UNDO_VERSION,
        undo: vec![UndoOperation {
            extra: BTreeMap::new(),
            event_id: ok_event.to_owned(),
            command: "revert".to_owned(),
            argv: vec!["revert".to_owned(), "src/main.rs".to_owned()],
            worktree: "main".to_owned(),
            status: UndoStatus::Ok,
            recorded_at: "2026-01-02T03:04:06.000Z".to_owned(),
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
        }],
        redo: vec![UndoOperation {
            extra: BTreeMap::new(),
            event_id: error_event.to_owned(),
            command: "submit".to_owned(),
            argv: vec!["submit".to_owned()],
            worktree: "main".to_owned(),
            status: UndoStatus::Error,
            recorded_at: "2026-01-02T04:04:06.000Z".to_owned(),
            before: UndoSnapshotRef {
                file: "before-redo".to_owned(),
                rel: "before-redo".to_owned(),
                state_hash: "before-redo".to_owned(),
            },
            after: UndoSnapshotRef {
                file: "after-redo".to_owned(),
                rel: "after-redo".to_owned(),
                state_hash: "after-redo".to_owned(),
            },
            worktree_extra: None,
            stash: None,
        }],
        stashes: None,
    };
    write_history(context.store.undo_history_path(), &history)
        .required("write journal command history");

    let list = assert_success(&render_at(root, ["journal", "-m", "2"]), "journal");
    assert_eq!(list["data"]["count"], 2);
    assert_eq!(
        list["data"]["operations"]
            .as_array()
            .required("journal list operations")
            .len(),
        2
    );
    assert_eq!(list["data"]["operations"][0]["eventId"], error_event);
    assert_eq!(list["data"]["operations"][0]["status"], "error");
    assert_eq!(list["data"]["operations"][0]["redoable"], true);
    assert_eq!(list["data"]["operations"][0]["undoReason"], "submit failed");
    assert_eq!(list["data"]["operations"][1]["eventId"], ok_event);
    assert_eq!(
        list["data"]["operations"][1]["output"]["detail"]["action"],
        "reverted"
    );
    assert_eq!(list["data"]["operations"][1]["undoable"], true);
    assert_eq!(
        list["data"]["operations"][1]["lifecycleHooks"][0]["hook"],
        "post-merge"
    );
    assert_eq!(
        list["data"]["operations"][1]["lifecycleHooks"][0]["completion"],
        "success"
    );

    let detail = assert_success(&render_at(root, ["journal", ok_event]), "journal");
    assert_eq!(detail["data"]["eventId"], ok_event);
    assert_eq!(
        detail["data"]["operation"]["startedAt"],
        "2026-01-02T03:04:05.000Z"
    );
    assert_eq!(
        detail["data"]["operation"]["endedAt"],
        "2026-01-02T03:04:06.000Z"
    );
    assert_eq!(detail["data"]["operation"]["exitCode"], 0);
    assert_eq!(detail["data"]["operation"]["durationMs"], 1000);

    let missing = assert_success(
        &render_at(root, ["journal", "journal-event-missing"]),
        "journal",
    );
    assert_eq!(missing["data"]["eventId"], "journal-event-missing");
    assert!(missing["data"]["operation"].is_null());

    let detail_ignores_filters = assert_success(
        &render_at(
            root,
            [
                "journal",
                ok_event,
                "-m",
                "0",
                "-s",
                "2026-12-31T00:00:00.000Z",
                "-c",
                "submit",
                "-t",
                "error",
            ],
        ),
        "journal",
    );
    assert_eq!(detail_ignores_filters["data"]["eventId"], ok_event);
    assert_eq!(
        detail_ignores_filters["data"]["operation"]["eventId"],
        ok_event
    );

    let undoable = assert_success(&render_at(root, ["journal", "undoable"]), "journal");
    assert_eq!(undoable["data"]["count"], 1);
    assert_eq!(
        undoable["data"]["operations"]
            .as_array()
            .required("journal undoable operations")
            .len(),
        1
    );
    assert_eq!(undoable["data"]["operations"][0]["eventId"], ok_event);

    let redoable = assert_success(&render_at(root, ["journal", "redoable"]), "journal");
    assert_eq!(redoable["data"]["count"], 1);
    assert_eq!(
        redoable["data"]["operations"]
            .as_array()
            .required("journal redoable operations")
            .len(),
        1
    );
    assert_eq!(redoable["data"]["operations"][0]["eventId"], error_event);

    let filtered = assert_success(
        &render_at(
            root,
            [
                "journal",
                "-s",
                "2026-01-02T03:30:00.000Z",
                "-c",
                "submit",
                "-t",
                "error",
            ],
        ),
        "journal",
    );
    assert_eq!(filtered["data"]["count"], 1);
    assert_eq!(
        filtered["data"]["operations"]
            .as_array()
            .required("journal filter operations")
            .len(),
        1
    );
    assert_eq!(filtered["data"]["operations"][0]["eventId"], error_event);

    let timezone_filtered = assert_success(
        &render_at(root, ["journal", "-s", "2026-01-02T00:00:00.000-05:00"]),
        "journal",
    );
    assert_eq!(timezone_filtered["data"]["count"], 0);

    let zero_limit = assert_success(&render_at(root, ["journal", "-m", "0"]), "journal");
    assert_eq!(zero_limit["data"]["count"], 0);
    assert_eq!(
        zero_limit["data"]["operations"]
            .as_array()
            .required("journal zero-limit operations")
            .len(),
        0
    );
}

#[test]
fn dpk_pack_materialize_apply_command_round_trip() {
    let source_repository = TestRepository::new();
    let source_root = source_repository.path.as_path();
    let destination_repository = TestRepository::new();
    let destination_root = destination_repository.path.as_path();
    let source_git = Repository::open(source_root).required("open DPK source repository");
    let have_rev = source_git
        .head()
        .required("read DPK source HEAD")
        .target()
        .required("DPK source HEAD has a target")
        .to_string();
    let changed_text = b"feature text\n";
    let binary_bytes = [0_u8, 255, 1];

    assert_success(&render_at(source_root, ["change", "feature"]), "change");
    assert_success(&render_at(destination_root, ["change", "target"]), "change");

    let source_context =
        crate::workspace_init::cli_workspace(source_root, "seed").required("open DPK source");
    source_context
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
        .required("open DPK source text file");
    fs::write(source_root.join("src/main.rs"), changed_text).required("write DPK source text");

    let binary_path = source_root.join("assets/blob.bin");
    fs::create_dir_all(
        binary_path
            .parent()
            .required("DPK source binary parent directory"),
    )
    .required("create DPK source binary directory");
    fs::write(&binary_path, binary_bytes).required("write DPK source binary");
    source_context
        .store
        .open_file(
            "feature",
            OpenedFile {
                workspace_path: "assets/blob.bin".to_owned(),
                depot_path: "//depot/assets/blob.bin".to_owned(),
                action: "add".to_owned(),
                file_type: "binary".to_owned(),
                have_rev: "0".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open DPK source binary file");

    let text_materialized = assert_success(
        &render_at(source_root, ["materialize", "src/main.rs", "-c", "feature"]),
        "materialize",
    );
    assert_eq!(text_materialized["data"][0]["schemaVersion"], 2);
    assert_eq!(text_materialized["data"][0]["type"], "text");
    assert_eq!(text_materialized["data"][0]["binary"], false);
    assert_eq!(text_materialized["data"][0]["base"], "a\nb\nc\n");
    assert_eq!(text_materialized["data"][0]["post"], "feature text\n");
    assert_eq!(text_materialized["data"][0]["baseSize"], 6);
    assert_eq!(text_materialized["data"][0]["postSize"], changed_text.len());
    assert!(text_materialized["data"][0]["baseSha"].as_str().is_some());
    assert!(text_materialized["data"][0]["postSha"].as_str().is_some());

    let binary_materialized = assert_success(
        &render_at(
            source_root,
            ["materialize", "assets/blob.bin", "-c", "feature"],
        ),
        "materialize",
    );
    assert_eq!(binary_materialized["data"][0]["schemaVersion"], 2);
    assert_eq!(binary_materialized["data"][0]["type"], "binary");
    assert_eq!(binary_materialized["data"][0]["binary"], true);
    assert_eq!(binary_materialized["data"][0]["base"], Value::Null);
    assert_eq!(binary_materialized["data"][0]["post"], Value::Null);
    assert_eq!(binary_materialized["data"][0]["postSize"], 3);
    assert!(binary_materialized["data"][0]["postSha"].as_str().is_some());

    let artifact_path = source_root.join("artifact.dpk");
    let artifact_arg = artifact_path.to_string_lossy().into_owned();
    assert_success(
        &render_at(
            source_root,
            ["pack", "feature", "-o", artifact_arg.as_str()],
        ),
        "pack",
    );
    let packed = read_archive(&artifact_path).required("read packed DPK archive");
    assert!(packed.manifest.datime > 0);
    assert!(packed.manifest.provenance.contains_key("sourceRepoRoot"));
    assert!(packed.manifest.provenance.contains_key("sourceWorktree"));
    assert!(packed.manifest.provenance.contains_key("sourceHead"));
    assert!(packed.manifest.provenance.contains_key("sourceRef"));
    assert!(!packed.manifest.provenance.contains_key("SourceRepoRoot"));
    let destination_artifact = destination_root.join("artifact.dpk");
    fs::copy(&artifact_path, &destination_artifact).required("copy DPK artifact");

    let destination_text_path = destination_root.join("src/main.rs");
    let destination_binary_path = destination_root.join("assets/blob.bin");
    let destination_text_before =
        fs::read(&destination_text_path).required("read destination text before dry-run");
    let destination_binary_before = fs::read(&destination_binary_path).ok();
    let dry_run = assert_success(
        &render_at(
            destination_root,
            ["apply", "artifact.dpk", "-n", "-c", "target"],
        ),
        "apply",
    );
    assert_eq!(dry_run["data"][0]["dryRun"], true);
    assert_eq!(dry_run["data"][0]["fileCount"], 2);
    assert_eq!(
        dry_run["data"][0]["paths"],
        json!(["assets/blob.bin", "src/main.rs"])
    );
    assert_eq!(
        fs::read(&destination_text_path).required("read destination text after dry-run"),
        destination_text_before
    );
    assert_eq!(
        fs::read(&destination_binary_path).ok(),
        destination_binary_before
    );

    let applied = assert_success(
        &render_at(destination_root, ["apply", "artifact.dpk", "-c", "target"]),
        "apply",
    );
    assert_eq!(applied["data"][0]["fileCount"], 2);
    assert_eq!(
        applied["data"][0]["paths"],
        json!(["assets/blob.bin", "src/main.rs"])
    );
    assert_eq!(
        fs::read(&destination_text_path).required("read applied destination text"),
        changed_text
    );
    assert_eq!(
        fs::read(&destination_binary_path).required("read applied destination binary"),
        binary_bytes
    );

    let opened = assert_success(
        &render_at(destination_root, ["opened", "-c", "target"]),
        "opened",
    );
    assert_eq!(
        opened["data"]["changelists"][0]["files"],
        json!([
            {
                "path": "assets/blob.bin",
                "cl": "target",
                "rev": "1",
                "action": "add",
                "type": "binary",
            },
            {
                "path": "src/main.rs",
                "cl": "target",
                "rev": "head",
                "action": "edit",
                "type": "text",
            },
        ])
    );
}

#[test]
fn dpk_pack_from_diff_bundle_round_trip() {
    let source_repository = TestRepository::new();
    let source_root = source_repository.path.as_path();
    let destination_repository = TestRepository::new();
    let destination_root = destination_repository.path.as_path();
    let changed = b"from diff bundle\n";

    fs::write(source_root.join("src/main.rs"), changed).required("write source diff change");
    let diff = assert_success(&render_at(source_root, ["diff"]), "diff");
    let bundle_path = source_root.join("bundle.json");
    fs::write(
        &bundle_path,
        serde_json::to_vec(&diff["data"]).required("serialize diff bundle"),
    )
    .required("write diff bundle");

    let artifact_path = source_root.join("from-diff.dpk");
    let artifact_arg = artifact_path.to_string_lossy().into_owned();
    assert_success(
        &render_at(
            source_root,
            ["pack", "-p", "bundle.json", "-o", artifact_arg.as_str()],
        ),
        "pack",
    );
    let packed = read_archive(&artifact_path).required("read from-diff DPK archive");
    assert_eq!(packed.manifest.version, 6);
    assert_eq!(packed.manifest.records.len(), 1);
    assert!(packed.manifest.provenance.contains_key("sourceRepoRoot"));
    assert!(packed.manifest.provenance.contains_key("sourceWorktree"));
    assert!(packed.manifest.provenance.contains_key("sourceHead"));
    assert!(packed.manifest.provenance.contains_key("sourceRef"));
    let record = &packed.manifest.records[0];
    assert_eq!(record.action, DpkAction::Edit);
    assert_eq!(record.file_type, DpkFileType::Text);
    assert_eq!(record.ocd, "oc_");
    assert_eq!(record.depot_path, "//depot/src/main.rs");
    assert_eq!(record.base_rev, 1);
    assert_eq!(record.mapped_path, "//depot/src/main.rs");
    assert_eq!(record.orig, Some(b"a\nb\nc\n".to_vec()));
    assert_eq!(record.changed, Some(changed.to_vec()));

    assert_success(&render_at(destination_root, ["change", "target"]), "change");
    fs::copy(&artifact_path, destination_root.join("from-diff.dpk"))
        .required("copy from-diff DPK archive");
    assert_success(
        &render_at(destination_root, ["apply", "from-diff.dpk", "-c", "target"]),
        "apply",
    );
    assert_eq!(
        fs::read(destination_root.join("src/main.rs")).required("read applied from-diff file"),
        changed
    );
}

#[test]
fn dpk_pack_accepts_executable_tracked_edit_without_mode_metadata() {
    let source_repository = TestRepository::new();
    source_repository.commit_main_file_mode(0o100755, b"a\nb\nc\n");
    let source_root = source_repository.path.as_path();
    let destination_repository = TestRepository::new();
    destination_repository.commit_main_file_mode(0o100755, b"a\nb\nc\n");
    let destination_root = destination_repository.path.as_path();

    let tree_mode = |root: &Path| -> i32 {
        let repository = Repository::open(root).required("open executable mode repository");
        let head = repository
            .head()
            .required("read executable mode HEAD")
            .target()
            .required("executable mode HEAD has a target");
        let mode = repository
            .find_commit(head)
            .required("find executable mode HEAD")
            .tree()
            .required("read executable mode tree")
            .get_path(Path::new("src/main.rs"))
            .required("read executable mode tree entry")
            .filemode();
        mode
    };
    let destination_mode_before = tree_mode(destination_root);
    assert_eq!(tree_mode(source_root), 0o100755);
    assert_eq!(destination_mode_before, 0o100755);

    let source_git = Repository::open(source_root).required("open executable DPK source");
    let have_rev = source_git
        .head()
        .required("read executable DPK source HEAD")
        .target()
        .required("executable DPK source HEAD has a target")
        .to_string();
    assert_success(&render_at(source_root, ["change", "feature"]), "change");
    assert_success(&render_at(destination_root, ["change", "target"]), "change");

    let source_context =
        crate::workspace_init::cli_workspace(source_root, "seed").required("open DPK source");
    source_context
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
        .required("open executable DPK source file");
    fs::write(source_root.join("src/main.rs"), b"executable feature\n")
        .required("write executable DPK source");

    let artifact_path = source_root.join("executable.dpk");
    let artifact_arg = artifact_path.to_string_lossy().into_owned();
    assert_success(
        &render_at(
            source_root,
            ["pack", "feature", "-o", artifact_arg.as_str()],
        ),
        "pack",
    );
    let packed = read_archive(&artifact_path).required("read executable DPK archive");
    assert_eq!(packed.manifest.records.len(), 1);
    assert_eq!(packed.manifest.records[0].action, DpkAction::Edit);
    assert_eq!(packed.manifest.records[0].file_type, DpkFileType::Text);
    assert_eq!(packed.manifest.records[0].ocd, "oc_");

    fs::copy(&artifact_path, destination_root.join("executable.dpk"))
        .required("copy executable DPK archive");
    assert_success(
        &render_at(
            destination_root,
            ["apply", "executable.dpk", "-c", "target"],
        ),
        "apply",
    );
    assert_eq!(
        fs::read(destination_root.join("src/main.rs")).required("read executable DPK destination"),
        b"executable feature\n"
    );
    assert_eq!(tree_mode(destination_root), destination_mode_before);
}

#[test]
fn dpk_apply_delete_and_rollback() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open DPK safety repository");
    let base = git
        .head()
        .required("read DPK safety HEAD")
        .target()
        .required("DPK safety HEAD has a target");
    let base_bytes = git
        .find_commit(base)
        .required("find DPK safety HEAD")
        .tree()
        .required("read DPK safety tree")
        .get_path(Path::new("src/main.rs"))
        .required("read DPK safety path")
        .id();
    let base_bytes = git
        .find_blob(base_bytes)
        .required("read DPK safety base blob")
        .content()
        .to_vec();
    let delete_manifest = || {
        DpkManifest::new(
            "soda-native",
            "soda",
            "native",
            0,
            vec!["delete safety".to_owned()],
            vec![DpkRecord::new(
                0,
                DpkAction::Delete,
                DpkFileType::Text,
                "//depot/src/main.rs",
                1,
                "//depot/src/main.rs",
                Some(base_bytes.clone()),
                None,
                None,
            )],
        )
    };

    assert_success(&render_at(root, ["change", "target"]), "change");
    write_archive(&root.join("delete.dpk"), &delete_manifest())
        .required("write DPK delete archive");
    assert_success(
        &render_at(root, ["apply", "delete.dpk", "-c", "target"]),
        "apply",
    );
    assert!(!root.join("src/main.rs").exists());
    let opened = assert_success(&render_at(root, ["opened", "-c", "target"]), "opened");
    assert_eq!(
        opened["data"]["changelists"][0]["files"],
        json!([{
            "path": "src/main.rs",
            "cl": "target",
            "rev": "head",
            "action": "delete",
            "type": "text",
        }])
    );

    let drift_repository = TestRepository::new();
    let drift_root = drift_repository.path.as_path();
    assert_success(&render_at(drift_root, ["change", "target"]), "change");
    write_archive(&drift_root.join("delete.dpk"), &delete_manifest())
        .required("write DPK drift archive");
    fs::write(drift_root.join("src/main.rs"), b"drifted bytes\n").required("write DPK drift");
    let drifted = assert_failed(
        &render_at(drift_root, ["apply", "delete.dpk", "-c", "target"]),
        "apply",
    );
    assert!(drifted["error"]
        .as_str()
        .required("read DPK drift refusal")
        .contains("already opened"));
    assert_eq!(
        fs::read(drift_root.join("src/main.rs")).required("read DPK drift bytes"),
        b"drifted bytes\n"
    );

    let rollback_repository = TestRepository::new();
    let rollback_root = rollback_repository.path.as_path();
    assert_success(&render_at(rollback_root, ["change", "target"]), "change");
    let rollback_manifest = DpkManifest::new(
        "soda-native",
        "soda",
        "native",
        0,
        vec!["rollback safety".to_owned()],
        vec![
            DpkRecord::new(
                0,
                DpkAction::Add,
                DpkFileType::Text,
                "//depot/assets",
                0,
                "//depot/assets",
                None,
                Some(b"asset file\n".to_vec()),
                None,
            ),
            DpkRecord::new(
                1,
                DpkAction::Add,
                DpkFileType::Text,
                "//depot/assets/child.txt",
                0,
                "//depot/assets/child.txt",
                None,
                Some(b"child file\n".to_vec()),
                None,
            ),
        ],
    );
    write_archive(&rollback_root.join("rollback.dpk"), &rollback_manifest)
        .required("write DPK rollback archive");
    let rollback = assert_failed(
        &render_at(rollback_root, ["apply", "rollback.dpk", "-c", "target"]),
        "apply",
    );
    assert!(rollback["error"]
        .as_str()
        .required("read DPK rollback error")
        .contains("assets"));
    assert!(!rollback_root.join("assets").exists());
    assert!(!rollback_root.join("assets/child.txt").exists());
    let rollback_pending = cli_workspace(rollback_root, "verify")
        .required("open DPK rollback workspace")
        .store
        .read("verify")
        .required("read DPK rollback pending");
    assert!(rollback_pending.changelists["target"].files.is_empty());
}
