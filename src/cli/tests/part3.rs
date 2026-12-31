use super::*;

#[test]
fn label_command_rejects_invalid_usage_duplicate_and_missing_tag_operations() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();

    assert_invalid(&render_at(root, ["label"]), "label");
    assert_invalid(&render_at(root, ["label", "-d"]), "label");
    assert_invalid(&render_at(root, ["label", "delete"]), "label");

    assert_success(&render_at(root, ["label", "stable"]), "label");
    let duplicate = assert_failed(&render_at(root, ["label", "stable"]), "label");
    assert!(duplicate["error"]
        .as_str()
        .required("duplicate label error")
        .contains("already exists"));

    let missing = assert_failed(&render_at(root, ["label", "delete", "missing"]), "label");
    assert!(missing["error"]
        .as_str()
        .required("missing label error")
        .contains("not found"));
}

#[test]
fn describe_command_returns_native_head_commit_summary() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let value = assert_success(&render_at(root, ["describe", "HEAD"]), "describe");
    let sha = GitRepository::discover(root)
        .required("discover describe test repository")
        .head_commit()
        .required("read describe test HEAD")
        .to_string();
    assert_eq!(value["data"][0]["cl"], sha);
    assert_eq!(value["data"][0]["commit"], sha);
    let body = value["data"][0]["body"].as_str().required("describe body");
    assert!(body.contains("workspace command test"));
    assert!(body.contains("src/main.rs"));
    assert!(!root.join(".sd").exists());
    let unknown = assert_failed(&render_at(root, ["describe", "deadbeef"]), "describe");
    assert_eq!(unknown["error"], "soda: unknown changelist deadbeef");
    assert_invalid(&render_at(root, ["describe"]), "describe");
}

#[test]
fn annotate_command_returns_native_head_line_attribution() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();

    let value = assert_success(&render_at(root, ["annotate", "src/main.rs"]), "annotate");
    let records = value["data"]
        .as_array()
        .required("annotate data is an array");

    assert_eq!(records.len(), 3);
    assert_eq!(records[0]["line"], 1);
    assert_eq!(records[0]["author"], "Soda Test");
    assert_eq!(records[0]["email"], "soda-test@example.invalid");
    assert!(records[0]["sha"].as_str().is_some());
    assert!(records[0]["date"]
        .as_str()
        .is_some_and(|date| !date.is_empty()));
    assert_eq!(records[0]["summary"], "workspace command test");
}

#[test]
fn classification_keeps_unsupported_command_input() {
    assert_eq!(
        classify(["status", "--json"]),
        Classification::UnsupportedCommand("status".to_owned())
    );
}

#[test]
fn progress_command_ignores_leading_global_perf_flags() {
    let args = |flag: &str| vec![flag.to_owned(), "sync".to_owned()];

    assert_eq!(progress_command(&args("-z")), "sync");
    assert_eq!(progress_command(&args("-Z")), "sync");
}

#[test]
fn public_dispatch_inventory_matches_schema_catalog() {
    let schema = crate::schema::top_level_command_names()
        .required("read schema command inventory")
        .into_iter()
        .collect::<BTreeSet<_>>();
    let dispatch = WORKSPACE_COMMANDS
        .iter()
        .chain(SPECIAL_PUBLIC_COMMANDS)
        .map(|command| (*command).to_owned())
        .collect::<BTreeSet<_>>();

    assert_eq!(dispatch, schema);
    assert!(is_public_dispatch_command("abort"));
    assert!(is_public_dispatch_command("continue"));
}

#[test]
fn json_escaping_protects_unsupported_command_text() {
    let output = render(["bad\"command\\line\n"]);

    assert_eq!(output.exit_code, INVALID_INPUT_EXIT_CODE);
    assert!(output
        .stdout
        .contains("\"command\":\"bad\\\"command\\\\line\\n\""));
    assert!(output
        .stdout
        .contains("\"error\":\"soda: unknown command 'bad\\\"command\\\\line\\n'\""));
}

#[test]
fn assign_accepts_multiple_files_and_description() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    fs::write(root.join("src/main.rs"), b"changed main\n").required("change main");
    fs::write(root.join("src/extra.rs"), b"new extra\n").required("add extra");

    let output = assert_success(
        &render_at(
            root,
            [
                "assign",
                "src/main.rs",
                "-c",
                "feature",
                "src/extra.rs",
                "-d",
                "Grouped changes",
                "src/main.rs",
            ],
        ),
        "assign",
    );
    assert_eq!(
        output["data"]
            .as_array()
            .required("assignment records")
            .len(),
        2
    );
    let state = crate::workspace_init::cli_workspace(root, "verify")
        .required("read assigned workspace")
        .store
        .read("verify")
        .required("read assigned pending state");
    let assigned = &state.changelists["feature"];
    assert_eq!(assigned.description, "Grouped changes");
    assert_eq!(
        assigned
            .files
            .iter()
            .map(|file| file.workspace_path.as_str())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["src/main.rs", "src/extra.rs"])
    );
    assert!(assigned.files.iter().all(|file| file.auto == Some(false)));
}

#[test]
fn assign_aliases_reports_transfer_from_legacy_owner() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    fs::write(root.join("src/main.rs"), b"changed main\n").required("change main");
    assert_success(
        &render_at(root, ["assign", "-c", "feature", "src/main.rs"]),
        "assign",
    );
    let context = crate::workspace_init::cli_workspace(root, "seed").required("open workspace");
    let mut state = context.store.read("seed").required("read pending");
    crate::workspace_ops::create_changelist(&mut state, "legacy", "", "seed")
        .required("create legacy owner");
    let mut alias = state.changelists["feature"].files[0].clone();
    alias.workspace_path = r"src\main.rs".to_owned();
    state.changelists["legacy"].files.push(alias);
    crate::sidecar::write_pending(&context.store.pending_path(), &state)
        .required("seed legacy alias");

    let output = assert_success(
        &render_at(
            root,
            ["assign", "-c", "feature", "-d", "Merged", "src/main.rs"],
        ),
        "assign",
    );
    assert_eq!(
        output["data"],
        json!([{"path": "src/main.rs", "action": "assigned", "cl": "feature", "from": "legacy"}]),
    );
}

#[test]
fn assign_keeps_description_when_files_already_targeted() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    fs::write(root.join("src/main.rs"), b"changed main\n").required("change main");
    assert_success(
        &render_at(
            root,
            ["assign", "-c", "feature", "-d", "Keep this", "src/main.rs"],
        ),
        "assign",
    );
    let output = assert_success(
        &render_at(
            root,
            [
                "assign",
                "-c",
                "feature",
                "src/main.rs",
                "-d",
                "Ignore this",
            ],
        ),
        "assign",
    );
    assert_eq!(output["data"][0]["action"], "already");
    let state = crate::workspace_init::cli_workspace(root, "verify")
        .required("read assigned workspace")
        .store
        .read("verify")
        .required("read assigned pending state");
    assert_eq!(state.changelists["feature"].description, "Keep this");
}

fn commit_bulk_fixture_files(root: &Path, paths: &[&str], message: &str) {
    let repository = Repository::open(root).required("open bulk fixture repository");
    let mut index = repository.index().required("open bulk fixture index");
    for (number, path) in paths.iter().enumerate() {
        let contents =
            format!("tracked fixture {number}\nsecond line {number}\nthird line {number}\n");
        fs::write(root.join(path), contents.as_bytes()).required("write bulk fixture file");
        index
            .add_path(Path::new(path))
            .required("stage bulk fixture file");
    }
    let tree_id = index.write_tree().required("write bulk fixture tree");
    index.write().required("persist bulk fixture index");
    let tree = repository
        .find_tree(tree_id)
        .required("find bulk fixture tree");
    let parent_id = repository
        .head()
        .required("read bulk fixture HEAD")
        .target()
        .required("read bulk fixture HEAD target");
    let parent = repository
        .find_commit(parent_id)
        .required("find bulk fixture parent");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create bulk fixture signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &[&parent],
        )
        .required("create bulk fixture commit");
}

#[test]
fn assign_bulk_failure_does_not_partially_write_pending() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let paths = [
        "src/bulk_00.txt",
        "src/bulk_01.txt",
        "src/bulk_02.txt",
        "src/bulk_03.txt",
        "src/bulk_04.txt",
        "src/bulk_05.txt",
        "src/bulk_06.txt",
        "src/bulk_07.txt",
        "src/bulk_08.txt",
        "src/bulk_09.txt",
    ];
    commit_bulk_fixture_files(root, &paths, "bulk assign failure fixture");
    for (number, path) in paths.iter().enumerate() {
        let contents = format!("modified bulk fixture {number}\n");
        fs::write(root.join(path), contents.as_bytes()).required("modify bulk fixture file");
    }
    let mut args = vec!["assign", "-c", "bulk"];
    args.extend(paths);
    args.push("src/does_not_exist.txt");
    let output = render_at(root, args);
    let envelope: Value =
        serde_json::from_str(&output.stdout).required("parse failed bulk assign envelope");
    assert_eq!(envelope["ok"], false);
    let state = crate::workspace_init::cli_workspace(root, "verify")
        .required("open workspace")
        .store
        .read("verify")
        .required("read pending");
    assert!(state.changelists["default"].files.is_empty());
    assert!(!state.changelists.contains_key("bulk"));
}

#[test]
fn assign_bulk_modified_and_already_opened_skip_full_status_scan() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let paths = [
        "src/bulk_00.txt",
        "src/bulk_01.txt",
        "src/bulk_02.txt",
        "src/bulk_03.txt",
        "src/bulk_04.txt",
        "src/bulk_05.txt",
        "src/bulk_06.txt",
        "src/bulk_07.txt",
        "src/bulk_08.txt",
        "src/bulk_09.txt",
        "src/bulk_10.txt",
        "src/bulk_11.txt",
        "src/bulk_12.txt",
        "src/bulk_13.txt",
        "src/bulk_14.txt",
        "src/bulk_15.txt",
        "src/bulk_16.txt",
        "src/bulk_17.txt",
        "src/bulk_18.txt",
        "src/bulk_19.txt",
        "src/bulk_20.txt",
        "src/bulk_21.txt",
        "src/bulk_22.txt",
        "src/bulk_23.txt",
        "src/bulk_24.txt",
    ];
    commit_bulk_fixture_files(root, &paths, "bulk assign scan fixture");
    for (number, path) in paths.iter().enumerate() {
        let contents = format!("modified single-scan fixture {number}\n");
        fs::write(root.join(path), contents.as_bytes()).required("modify single-scan fixture file");
    }
    crate::workspace_store::reset_test_pending_write_count();
    crate::cli::journal_and_chunks::reset_test_assign_full_status_scan_count();
    let mut args = vec!["assign", "-c", "bulk"];
    args.extend(paths);
    assert_success(&render_at(root, args), "assign");
    assert_eq!(
        crate::cli::journal_and_chunks::test_assign_full_status_scan_count(),
        0
    );
    assert_eq!(crate::workspace_store::test_pending_write_count(), 1);
    let state = crate::workspace_init::cli_workspace(root, "verify")
        .required("open single-scan workspace")
        .store
        .read("verify")
        .required("read single-scan pending");
    let assigned = &state.changelists["bulk"];
    assert_eq!(assigned.files.len(), 25);
    assert!(assigned.files.iter().all(|file| file.auto == Some(false)));
    for path in paths {
        assert!(assigned.files.iter().any(|file| {
            normalize_workspace_path(&file.workspace_path) == normalize_workspace_path(path)
        }));
    }

    crate::workspace_store::reset_test_pending_write_count();
    crate::cli::journal_and_chunks::reset_test_assign_full_status_scan_count();
    let mut args = vec!["assign", "-c", "bulk2"];
    args.extend(paths);
    assert_success(&render_at(root, args), "assign");
    assert_eq!(
        crate::cli::journal_and_chunks::test_assign_full_status_scan_count(),
        0
    );
    assert_eq!(crate::workspace_store::test_pending_write_count(), 1);

    commit_bulk_fixture_files(
        root,
        &["src/old_lazy.txt"],
        "lazy native move source fixture",
    );
    fs::remove_file(root.join("src/old_lazy.txt")).required("remove lazy native move source");
    fs::write(
        root.join("src/new_lazy.txt"),
        b"tracked fixture 0\nsecond line 0\nthird line 0\n",
    )
    .required("write lazy native move destination");

    crate::workspace_store::reset_test_pending_write_count();
    crate::cli::journal_and_chunks::reset_test_assign_full_status_scan_count();
    assert_success(
        &render_at(root, ["assign", "-c", "bulk_move", "src/new_lazy.txt"]),
        "assign",
    );
    assert_eq!(
        crate::cli::journal_and_chunks::test_assign_full_status_scan_count(),
        1
    );
    assert_eq!(crate::workspace_store::test_pending_write_count(), 1);

    let state = crate::workspace_init::cli_workspace(root, "verify")
        .required("open lazy native move workspace")
        .store
        .read("verify")
        .required("read lazy native move pending");
    let assigned = &state.changelists["bulk_move"];
    assert_eq!(assigned.files.len(), 1);
    assert!(assigned.files.iter().any(|file| {
        file.workspace_path == "src/new_lazy.txt"
            && file.action == "move"
            && file.moved_from.as_deref() == Some("src/old_lazy.txt")
    }));
}

#[test]
fn assign_bulk_tracked_edits_and_deletes_avoid_status_file_while_fallback_handles_moves_and_casing()
{
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let edited = [
        "src/probe_edit_00.txt",
        "src/probe_edit_01.txt",
        "src/probe_edit_02.txt",
        "src/probe_edit_03.txt",
        "src/probe_edit_04.txt",
        "src/probe_edit_05.txt",
        "src/probe_edit_06.txt",
        "src/probe_edit_07.txt",
        "src/probe_edit_08.txt",
        "src/probe_edit_09.txt",
        "src/probe_edit_10.txt",
        "src/probe_edit_11.txt",
        "src/probe_edit_12.txt",
        "src/probe_edit_13.txt",
        "src/probe_edit_14.txt",
        "src/probe_edit_15.txt",
        "src/probe_edit_16.txt",
        "src/probe_edit_17.txt",
        "src/probe_edit_18.txt",
        "src/probe_edit_19.txt",
    ];
    let deleted = ["src/probe_delete_00.txt", "src/probe_delete_01.txt"];
    let clean = "src/probe_clean.txt";
    let mut tracked = Vec::new();
    tracked.extend_from_slice(&edited);
    tracked.extend_from_slice(&deleted);
    tracked.push(clean);
    commit_bulk_fixture_files(root, &tracked, "tracked probe assign fixture");

    for (number, path) in edited.iter().enumerate() {
        fs::write(
            root.join(path),
            format!("modified tracked probe fixture {number}\n").as_bytes(),
        )
        .required("modify tracked probe file");
    }
    for path in deleted {
        fs::remove_file(root.join(path)).required("delete tracked probe file");
    }

    crate::workspace_store::reset_test_pending_write_count();
    crate::cli::journal_and_chunks::reset_test_assign_full_status_scan_count();
    crate::cli::journal_and_chunks::reset_test_assign_status_file_count();
    let mut args = vec!["assign", "-c", "probe_bulk"];
    args.extend(edited);
    args.extend(deleted);
    assert_success(&render_at(root, args), "assign");
    assert_eq!(
        crate::cli::journal_and_chunks::test_assign_full_status_scan_count(),
        0
    );
    assert_eq!(
        crate::cli::journal_and_chunks::test_assign_status_file_count(),
        0
    );
    assert_eq!(crate::workspace_store::test_pending_write_count(), 1);

    let native = Repository::open(root).required("open tracked probe repository");
    let head = native
        .head()
        .required("read tracked probe HEAD")
        .peel_to_commit()
        .required("read tracked probe HEAD commit");
    let tree = head.tree().required("read tracked probe head tree");
    let state = crate::workspace_init::cli_workspace(root, "verify")
        .required("open tracked probe workspace")
        .store
        .read("verify")
        .required("read tracked probe pending");
    let assigned = &state.changelists["probe_bulk"];
    assert_eq!(assigned.files.len(), 22);
    for path in edited {
        let blob_oid = tree
            .get_path(Path::new(path))
            .required("find tracked probe edit blob")
            .id();
        let file = assigned
            .files
            .iter()
            .find(|file| file.workspace_path == *path)
            .required("find tracked probe edit pending file");
        assert_eq!(file.action, "edit");
        assert_eq!(file.have_rev, blob_oid.to_string());
        assert_eq!(file.file_type, "text");
    }
    for path in deleted {
        let blob_oid = tree
            .get_path(Path::new(path))
            .required("find tracked probe delete blob")
            .id();
        let file = assigned
            .files
            .iter()
            .find(|file| file.workspace_path == *path)
            .required("find tracked probe delete pending file");
        assert_eq!(file.action, "delete");
        assert_eq!(file.have_rev, blob_oid.to_string());
        assert_eq!(file.file_type, "text");
    }

    crate::workspace_store::reset_test_pending_write_count();
    crate::cli::journal_and_chunks::reset_test_assign_full_status_scan_count();
    crate::cli::journal_and_chunks::reset_test_assign_status_file_count();
    let clean_error = assert_failed(
        &render_at(root, ["assign", "-c", "probe_clean", clean]),
        "assign",
    );
    assert!(clean_error["error"]
        .as_str()
        .required("clean tracked probe error")
        .contains("file is not opened"));
    assert_eq!(
        crate::cli::journal_and_chunks::test_assign_status_file_count(),
        0
    );

    commit_bulk_fixture_files(
        root,
        &["src/probe_old_move.txt"],
        "native move probe source fixture",
    );
    fs::remove_file(root.join("src/probe_old_move.txt"))
        .required("remove native move probe source");
    fs::write(
        root.join("src/probe_new_move.txt"),
        b"tracked fixture 0\nsecond line 0\nthird line 0\n",
    )
    .required("write native move probe destination");

    crate::workspace_store::reset_test_pending_write_count();
    crate::cli::journal_and_chunks::reset_test_assign_full_status_scan_count();
    crate::cli::journal_and_chunks::reset_test_assign_status_file_count();
    assert_success(
        &render_at(
            root,
            ["assign", "-c", "probe_move", "src/probe_new_move.txt"],
        ),
        "assign",
    );
    assert!(crate::cli::journal_and_chunks::test_assign_status_file_count() > 0);
    let state = crate::workspace_init::cli_workspace(root, "verify")
        .required("open native move probe workspace")
        .store
        .read("verify")
        .required("read native move probe pending");
    assert!(state.changelists["probe_move"].files.iter().any(|file| {
        file.workspace_path == "src/probe_new_move.txt"
            && file.action == "move"
            && file.moved_from.as_deref() == Some("src/probe_old_move.txt")
    }));
}

#[test]
fn assign_bulk_batches_modified_added_move_and_duplicates() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let modified = [
        "src/item_00.txt",
        "src/item_01.txt",
        "src/item_02.txt",
        "src/item_03.txt",
        "src/item_04.txt",
        "src/item_05.txt",
        "src/item_06.txt",
        "src/item_07.txt",
        "src/item_08.txt",
        "src/item_09.txt",
    ];
    let mut tracked = Vec::from(modified);
    tracked.push("src/old_move.txt");
    commit_bulk_fixture_files(root, &tracked, "bulk assign batch fixture");
    for (number, path) in modified.iter().enumerate() {
        let contents = format!("modified item fixture {number}\n");
        fs::write(root.join(path), contents.as_bytes()).required("modify bulk item file");
    }
    fs::write(root.join("src/added_0.txt"), b"added fixture 0\n").required("create added file 0");
    fs::write(root.join("src/added_1.txt"), b"added fixture 1\n").required("create added file 1");
    fs::remove_file(root.join("src/old_move.txt")).required("remove old move file");
    fs::write(
        root.join("src/new_move.txt"),
        b"tracked fixture 10\nsecond line 10\nthird line 10\n",
    )
    .required("write native move file");
    let move_repository = Repository::open(root).required("open native move repository");
    let mut move_index = move_repository.index().required("open native move index");
    move_index
        .remove_path(Path::new("src/old_move.txt"))
        .required("remove old move from index");
    move_index
        .add_path(Path::new("src/new_move.txt"))
        .required("stage new move in index");
    move_index.write().required("write native move index");

    let mut args = vec!["assign", "-c", "bulk", "-d", "Batch desc"];
    args.extend(modified);
    args.push("src/added_0.txt");
    args.push("src/added_1.txt");
    args.push("src/new_move.txt");
    args.push("src/item_00.txt");
    let output = assert_success(&render_at(root, args), "assign");
    assert_eq!(
        output["data"]
            .as_array()
            .required("bulk assignment records")
            .len(),
        13
    );
    let state = crate::workspace_init::cli_workspace(root, "verify")
        .required("open bulk workspace")
        .store
        .read("verify")
        .required("read bulk pending");
    let assigned = &state.changelists["bulk"];
    assert_eq!(assigned.description, "Batch desc");
    let paths = assigned
        .files
        .iter()
        .map(|file| file.workspace_path.as_str())
        .collect::<BTreeSet<_>>();
    assert_eq!(assigned.files.len(), 13);
    assert_eq!(
        paths,
        BTreeSet::from([
            "src/item_00.txt",
            "src/item_01.txt",
            "src/item_02.txt",
            "src/item_03.txt",
            "src/item_04.txt",
            "src/item_05.txt",
            "src/item_06.txt",
            "src/item_07.txt",
            "src/item_08.txt",
            "src/item_09.txt",
            "src/added_0.txt",
            "src/added_1.txt",
            "src/new_move.txt",
        ])
    );
    assert!(assigned.files.iter().any(|file| {
        file.workspace_path == "src/new_move.txt"
            && file.moved_from.as_deref() == Some("src/old_move.txt")
    }));
    assert!(assigned.files.iter().all(|file| file.auto == Some(false)));
}

#[test]
fn workspace_command_persists_and_reads_native_sidecar_state() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["change", "feature"]), "change");

    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "1".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open test file");
    fs::write(root.join("src/main.rs"), b"a\nB\nc\n").required("change test file");

    assert_success(
        &render_at(root, ["assign", "-c", "feature", "src/main.rs"]),
        "assign",
    );
    assert_success(&render_at(root, ["change", "other"]), "change");
    assert_success(
        &render_at(root, ["assign", "-c", "other", "src/main.rs"]),
        "assign",
    );
    let chunk = assert_success(
        &render_at(root, ["chunk", "-c", "feature", "src/main.rs:2-2"]),
        "chunk",
    );
    assert_eq!(chunk["data"][0]["chunkCount"], 1);

    let chunks = assert_success(&render_at(root, ["chunks"]), "chunks");
    assert_eq!(chunks["data"][0]["path"], "src/main.rs");
    assert_eq!(chunks["data"][0]["cl"], "feature");

    let opened = assert_success(&render_at(root, ["opened", "-c", "feature"]), "opened");
    assert_eq!(opened["data"]["changelists"][0]["cl"], "feature");
    assert_eq!(
        opened["data"]["changelists"][0]["files"][0]["path"],
        "src/main.rs"
    );

    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen persisted workspace")
        .store
        .read("verify")
        .required("read persisted pending state");
    assert_eq!(persisted.changelists["other"].files.len(), 1);
    assert_eq!(
        persisted
            .chunk_ownership
            .as_ref()
            .required("read persisted chunk ownership")["//depot/src/main.rs"][0]
            .cl,
        "feature"
    );
}

#[test]
fn revert_scoped_chunked_edit_preserves_sibling_changelist_chunks() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["change", "feature"]), "change");
    assert_success(&render_at(root, ["change", "other"]), "change");

    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
    let head = GitRepository::discover(root)
        .required("discover chunked revert repository")
        .head_commit()
        .required("read chunked revert HEAD")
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
                have_rev: head.clone(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open chunked revert file");
    let mut state = context
        .store
        .read("read chunked revert state")
        .required("read chunked revert pending state");
    state.changelists.insert(
        "other".to_owned(),
        PendingChangelist {
            description: "Sibling work".to_owned(),
            files: vec![OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: head,
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            }],
            created_at: "seed".to_owned(),
            updated_at: "seed".to_owned(),
            blocks: None,
        },
    );
    state.chunk_ownership = Some(
        [(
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
                    cl: "other".to_owned(),
                    sig: None,
                },
            ],
        )]
        .into_iter()
        .collect(),
    );
    sidecar::write_pending(&context.store.pending_path(), &state)
        .required("write chunked revert fixture");
    fs::write(root.join("src/main.rs"), b"A\nb\nC\n").required("write chunked edit");
    let prepared = crate::workspace_init::cli_workspace(root, "prepared")
        .required("reopen prepared chunked revert workspace")
        .store
        .read("read prepared chunked revert state")
        .required("read prepared chunked revert state");
    assert_eq!(
        prepared
            .chunk_ownership
            .as_ref()
            .required("prepared chunk ownership")["//depot/src/main.rs"]
            .len(),
        2
    );

    let reverted = assert_success(
        &render_at(root, ["revert", "-c", "feature", "src/main.rs"]),
        "revert",
    );
    assert_eq!(reverted["data"][0]["path"], "src/main.rs");
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read chunked reverted file"),
        b"a\nb\nC\n"
    );

    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen chunked revert workspace")
        .store
        .read("read chunked revert result")
        .required("read chunked revert result");
    assert!(!persisted.changelists.contains_key("feature"));
    assert!(persisted.changelists["other"]
        .files
        .iter()
        .any(|file| { file.workspace_path == "src/main.rs" }));
    assert_eq!(
        persisted
            .chunk_ownership
            .as_ref()
            .required("read sibling chunk ownership")["//depot/src/main.rs"][0]
            .cl,
        "other"
    );
}

#[test]
fn change_delete_removes_named_changelist_and_chunk_ownership() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["change", "feature"]), "change");

    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
    let mut state = context
        .store
        .read("read before delete")
        .required("read pending state");
    state.chunk_ownership = Some(
        [(
            "//depot/src/main.rs".to_owned(),
            vec![ChunkAssignment {
                head_start: 1,
                head_lines: 1,
                cl: "feature".to_owned(),
                sig: None,
            }],
        )]
        .into_iter()
        .collect(),
    );
    sidecar::write_pending(&context.store.pending_path(), &state)
        .required("write chunk ownership fixture");

    let deleted = assert_success(&render_at(root, ["change", "delete", "feature"]), "change");
    assert_eq!(
        deleted["data"],
        json!([{
            "cl": "feature",
            "action": "deleted",
        }])
    );

    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen deleted workspace")
        .store
        .read("verify")
        .required("read deleted pending state");
    assert!(!persisted.changelists.contains_key("feature"));
    assert_eq!(persisted.chunk_ownership, None);
}

#[test]
fn change_delete_refuses_default_and_unknown_changelists() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let default_result = render_at(root, ["change", "delete", DEFAULT_CHANGELIST]);
    assert_failed(&default_result, "change");
    assert_eq!(
        json_output(&default_result)["error"],
        "soda: Default change can't be deleted."
    );

    let unknown_result = render_at(root, ["change", "delete", "missing"]);
    assert_failed(&unknown_result, "change");
    assert_eq!(
        json_output(&unknown_result)["error"],
        "soda: changelist 'missing' does not exist"
    );
}

#[test]
fn change_delete_refuses_opened_files_without_mutating_pending_state() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["change", "feature"]), "change");
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
    context
        .store
        .open_file(
            "feature",
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "1".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open file in feature changelist");
    let before =
        fs::read(context.store.pending_path()).required("read pending state before refusal");

    let result = render_at(root, ["change", "delete", "feature"]);
    assert_failed(&result, "change");
    assert_eq!(
        json_output(&result)["error"],
        "soda: Change feature has 1 opened file(s) associated with it and can't be deleted."
    );
    assert_eq!(
        fs::read(context.store.pending_path()).required("read pending state after refusal"),
        before
    );
}

#[test]
fn reword_updates_pending_changelist_description() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["change", "feature"]), "change");
    let before = crate::workspace_init::cli_workspace(root, "before")
        .required("open workspace before reword")
        .store
        .read("before")
        .required("read pending state before reword")
        .changelists["feature"]
        .updated_at
        .clone();

    let result = assert_success(
        &render_at(
            root,
            ["reword", "-c", "feature", "-d", "Updated description"],
        ),
        "reword",
    );
    assert_eq!(
        result["data"],
        json!([{
            "cl": "feature",
            "description": "Updated description",
        }])
    );

    let persisted = crate::workspace_init::cli_workspace(root, "after")
        .required("reopen workspace after reword")
        .store
        .read("after")
        .required("read pending state after reword");
    assert_eq!(
        persisted.changelists["feature"].description,
        "Updated description"
    );
    assert_ne!(persisted.changelists["feature"].updated_at, before);
}

#[test]
fn reword_rejects_invalid_shape_and_unknown_pending_changelist() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let invalid = render_at(root, ["reword", "-c", "feature"]);
    assert_invalid(&invalid, "reword");

    let unknown = render_at(
        root,
        ["reword", "-c", "missing", "-d", "Updated description"],
    );
    assert_failed(&unknown, "reword");
    assert_eq!(
        json_output(&unknown)["error"],
        "soda: Change missing unknown."
    );
}

#[test]
fn reference_transaction_phases_run_in_order_and_clear_pending_state() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open submit test repository");
    let mut config = git.config().required("open submit test config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure submit author email");
    let hooks_dir = root.join(".git").join("hooks");
    fs::create_dir_all(&hooks_dir).required("create submit guard hooks directory");
    let trace_path = root.join("hook-trace.txt");
    let trace = trace_path.to_string_lossy().replace('\\', "/");
    for (name, body) in [
        (
            "pre-commit",
            format!("#!/bin/sh\nprintf 'pre-commit\\n' >> \"{trace}\"\n"),
        ),
        (
            "reference-transaction",
            format!("#!/bin/sh\nprintf 'reference-transaction:%s\\n' \"$1\" >> \"{trace}\"\n"),
        ),
    ] {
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
    let before = git
        .head()
        .required("read submit test HEAD")
        .target()
        .required("submit test HEAD has an object id");

    assert_success(&render_at(root, ["change", "feature"]), "change");
    let added_path = root.join("src/added.txt");
    fs::write(&added_path, b"submitted content\n").required("write submit file");
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open submit workspace");
    context
        .store
        .open_file(
            "feature",
            OpenedFile {
                workspace_path: "src/added.txt".to_owned(),
                depot_path: "//depot/src/added.txt".to_owned(),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "0".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open submit file");

    let submit_home =
        std::env::temp_dir().join(format!("soda-submit-tx-home-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&submit_home).required("create submit transaction home");
    let result = assert_success(
        &crate::render_at_with_home(
            root,
            &submit_home,
            ["submit", "-c", "feature", "-d", "Add submitted file"],
        ),
        "submit",
    );
    let _ = fs::remove_dir_all(&submit_home);
    let commit_id = result["data"][0]["commit"]
        .as_str()
        .required("submit output contains commit id");
    let commit_id = git2::Oid::from_str(commit_id).required("parse submitted commit id");
    assert_eq!(result["data"][0]["submittedChange"], commit_id.to_string());
    assert_eq!(submitted_paths(&git, commit_id), vec!["src/added.txt"]);
    assert_eq!(
        fs::read_to_string(&trace_path).required("read submit guard trace"),
        "pre-commit\nreference-transaction:prepared\nreference-transaction:committed\n"
    );
    let journal_records =
        crate::journal::read_records(context.store.journal_dir(), isize::MAX).records;
    let submit_event_id = journal_records
        .iter()
        .find_map(|record| match record {
            JournalRecord::Begin {
                command, event_id, ..
            } if command == "submit" => Some(event_id.clone()),
            _ => None,
        })
        .required("submit begin event");
    let submit_end = journal_records
        .iter()
        .find_map(|record| match record {
            JournalRecord::End {
                event_id,
                lifecycle_hooks,
                ..
            } if event_id == &submit_event_id => Some(lifecycle_hooks),
            _ => None,
        })
        .and_then(|hooks| hooks.as_ref())
        .required("submit hook journal");
    assert_eq!(
        submit_end
            .iter()
            .map(|hook| hook.hook.as_str())
            .collect::<Vec<_>>(),
        vec![
            "pre-commit",
            "reference-transaction",
            "reference-transaction"
        ]
    );
    assert_eq!(
        submit_end
            .iter()
            .map(|hook| hook.phase.as_deref())
            .collect::<Vec<_>>(),
        vec![Some("guard"), Some("guard"), Some("guard")]
    );
    assert_eq!(
        submit_end
            .iter()
            .map(|hook| hook.completion.as_deref())
            .collect::<Vec<_>>(),
        vec![Some("success"), Some("success"), Some("success")]
    );

    let head = git
        .head()
        .required("read submit test updated HEAD")
        .target()
        .required("updated submit test HEAD has an object id");
    assert_eq!(head, commit_id);
    assert_ne!(head, before);

    let commit = git.find_commit(commit_id).required("find submitted commit");
    assert_eq!(
        commit.parent_id(0).required("read submitted parent"),
        before
    );
    assert_eq!(
        commit.message().required("read submitted message"),
        "Add submitted file"
    );
    assert_eq!(
        commit
            .author()
            .name()
            .required("read submitted author name"),
        "Submit Author"
    );
    assert_eq!(
        commit
            .author()
            .email()
            .required("read submitted author email"),
        "submit-author@example.invalid"
    );
    assert_eq!(
        commit
            .committer()
            .name()
            .required("read submitted committer name"),
        "Submit Author"
    );
    assert_eq!(
        commit
            .committer()
            .email()
            .required("read submitted committer email"),
        "submit-author@example.invalid"
    );
    let blob = commit
        .tree()
        .required("read submitted tree")
        .get_path(Path::new("src/added.txt"))
        .required("find submitted file")
        .to_object(&git)
        .required("read submitted blob")
        .peel_to_blob()
        .required("read submitted blob contents");
    assert_eq!(blob.content(), b"submitted content\n");

    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen submitted workspace")
        .store
        .read("verify")
        .required("read submitted pending state");
    assert!(persisted.changelists["default"].files.is_empty());
    assert!(!persisted.changelists.contains_key("feature"));
    assert!(added_path.exists());
}

#[test]
fn reference_transaction_prepared_failure_runs_aborted_without_moving_head() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open prepared failure repository");
    let mut config = git.config().required("open prepared failure test config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure prepared failure author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure prepared failure author email");
    let before = git
        .head()
        .required("read prepared failure HEAD")
        .target()
        .required("prepared failure HEAD has an object id");
    let trace_path = root.join("hook-trace.txt");
    let trace = trace_path.to_string_lossy().replace('\\', "/");
    write_submit_guard_hook(
        root,
        "reference-transaction",
        format!(
            "#!/bin/sh\nprintf 'reference-transaction:%s\\n' \"$1\" >> \"{trace}\"\nif [ \"$1\" = \"prepared\" ]; then printf 'prepared guard output\\n' >&2; exit 9; fi\n"
        ),
    );
    let added_path = seed_added_submit_file(root, "feature", "src/prepared.txt", "prepared");

    let failure = assert_failed(
        &render_at(root, ["submit", "-c", "feature", "-d", "Prepared failure"]),
        "submit",
    );
    let error = failure["error"].as_str().required("prepared failure error");
    assert!(error.contains("prepared"));
    assert!(error.contains("prepared guard output"));
    assert_eq!(
        fs::read_to_string(&trace_path).required("read prepared failure trace"),
        "reference-transaction:prepared\nreference-transaction:aborted\n"
    );
    assert_eq!(
        Repository::open(root)
            .required("reopen prepared failure repository")
            .head()
            .required("read prepared failure result HEAD")
            .target(),
        Some(before)
    );
    assert!(added_path.is_file());
    let state = crate::workspace_init::cli_workspace(root, "prepared-verify")
        .required("open prepared failure workspace")
        .store
        .read("prepared-verify")
        .required("read prepared failure pending state");
    assert!(state
        .changelists
        .get("feature")
        .is_some_and(|changelist| !changelist.files.is_empty()));
}

#[test]
fn reference_transaction_cas_failure_runs_aborted_without_submitting() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open CAS failure repository");
    let mut config = git.config().required("open CAS failure test config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure CAS failure author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure CAS failure author email");
    let before = git
        .head()
        .required("read CAS failure HEAD")
        .target()
        .required("CAS failure HEAD has an object id");
    let parent = git
        .find_commit(before)
        .required("read CAS failure parent commit");
    let signature = Signature::now("CAS Author", "cas@example.invalid")
        .required("create CAS failure signature");
    let alternate = git
        .commit(
            Some("refs/heads/cas-alternate"),
            &signature,
            &signature,
            "CAS race",
            &parent.tree().required("read CAS failure parent tree"),
            &[&parent],
        )
        .required("create CAS failure alternate commit");
    let head_ref = git
        .head()
        .required("read CAS failure branch")
        .name()
        .required("CAS failure branch has a name")
        .to_owned();
    let trace_path = root.join("hook-trace.txt");
    let trace = trace_path.to_string_lossy().replace('\\', "/");
    write_submit_guard_hook(
        root,
        "reference-transaction",
        format!(
            "#!/bin/sh\nprintf 'reference-transaction:%s\\n' \"$1\" >> \"{trace}\"\nif [ \"$1\" = \"prepared\" ]; then git -c core.hooksPath=__no_hooks__ update-ref \"{head_ref}\" \"{alternate}\"; fi\n"
        ),
    );
    let added_path = seed_added_submit_file(root, "feature", "src/cas.txt", "cas");

    let failure = assert_failed(
        &render_at(root, ["submit", "-c", "feature", "-d", "CAS failure"]),
        "submit",
    );
    assert!(!failure["error"]
        .as_str()
        .required("CAS failure error")
        .trim()
        .is_empty());
    assert_eq!(
        fs::read_to_string(&trace_path).required("read CAS failure trace"),
        "reference-transaction:prepared\nreference-transaction:aborted\n"
    );
    assert_eq!(
        Repository::open(root)
            .required("reopen CAS failure repository")
            .head()
            .required("read CAS failure result HEAD")
            .target(),
        Some(alternate)
    );
    assert!(added_path.is_file());
    let state = crate::workspace_init::cli_workspace(root, "cas-verify")
        .required("open CAS failure workspace")
        .store
        .read("cas-verify")
        .required("read CAS failure pending state");
    assert!(state
        .changelists
        .get("feature")
        .is_some_and(|changelist| !changelist.files.is_empty()));
}

#[test]
fn reference_transaction_committed_failure_reports_post_mutation_and_cleans_pending_state() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open committed failure repository");
    let mut config = git.config().required("open committed failure test config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure committed failure author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure committed failure author email");
    let before = git
        .head()
        .required("read committed failure HEAD")
        .target()
        .required("committed failure HEAD has an object id");
    let trace_path = root.join("hook-trace.txt");
    let trace = trace_path.to_string_lossy().replace('\\', "/");
    write_submit_guard_hook(
        root,
        "reference-transaction",
        format!(
            "#!/bin/sh\nprintf 'reference-transaction:%s\\n' \"$1\" >> \"{trace}\"\nif [ \"$1\" = \"committed\" ]; then printf 'committed guard output\\n' >&2; exit 13; fi\n"
        ),
    );
    let added_path = seed_added_submit_file(root, "feature", "src/committed.txt", "committed");

    let failure = assert_failed(
        &render_at(root, ["submit", "-c", "feature", "-d", "Committed failure"]),
        "submit",
    );
    let error = failure["error"]
        .as_str()
        .required("committed failure error");
    assert!(error.contains("submitted"));
    assert!(error.contains("committed"));
    assert!(error.contains("committed guard output"));
    assert_eq!(
        fs::read_to_string(&trace_path).required("read committed failure trace"),
        "reference-transaction:prepared\nreference-transaction:committed\n"
    );
    let after = Repository::open(root)
        .required("reopen committed failure repository")
        .head()
        .required("read committed failure result HEAD")
        .target()
        .required("committed failure result HEAD has an object id");
    assert_ne!(after, before);
    assert!(added_path.exists());
    let context = crate::workspace_init::cli_workspace(root, "committed-verify")
        .required("open committed failure workspace");
    let state = context
        .store
        .read("committed-verify")
        .required("read committed failure pending state");
    assert!(state.changelists["default"].files.is_empty());
    assert!(!state.changelists.contains_key("feature"));
    let history = read_history(context.store.undo_history_path())
        .required("read committed failure undo history");
    assert_eq!(history.undo.len(), 1);
    assert_eq!(history.undo[0].command, "submit");
}

/// Rebase is the default pull, so it must run the hook that the merge ran.
#[test]
fn a_rebase_pull_runs_post_merge_but_an_unbound_stream_does_not() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    write_submit_guard_hook(root, "post-merge", "#!/bin/sh\nexit 0\n".to_owned());
    let before = read_repository_head(root).required("read base head");
    let after = repository.commit_current_index("moved").to_string();
    let dispatch = LifecycleDispatch {
        dispatch_args: Vec::new(),
        no_hooks: false,
        preview: false,
        before_head: Some(before),
    };
    for (data, expected) in [
        (json!([{"status": "rebased", "mode": "rebase"}]), true),
        (json!([{"status": "rebased"}]), false),
    ] {
        let (_, hook) = attach_lifecycle_hook(
            "pull",
            &data,
            Some(&dispatch),
            Some(&after),
            root,
            None,
            &mut Vec::new(),
        )
        .required("dispatch the pull hook");
        assert_eq!(hook.is_some_and(|hook| hook.ran), expected, "{data}");
    }
}

#[test]
fn lifecycle_boundaries_dispatch_expected_hooks_once_and_honor_no_hooks() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let trace_path = root.join("lifecycle-trace.txt");
    let trace = trace_path.to_string_lossy().replace('\\', "/");
    write_submit_guard_hook(
        root,
        "post-merge",
        format!("#!/bin/sh\nprintf 'post-merge:%s:%s\\n' \"$#\" \"$1\" >> \"{trace}\"\n"),
    );
    write_submit_guard_hook(
        root,
        "post-checkout",
        format!(
            "#!/bin/sh\nprintf 'post-checkout:%s:%s:%s:%s\\n' \"$#\" \"$1\" \"$2\" \"$3\" >> \"{trace}\"\n"
        ),
    );

    let before = read_repository_head(root).required("read lifecycle boundary base head");
    let after = repository
        .commit_current_index("lifecycle boundary move")
        .to_string();
    let dispatch = LifecycleDispatch {
        dispatch_args: Vec::new(),
        no_hooks: false,
        preview: false,
        before_head: Some(before.clone()),
    };
    let open_repo = GitRepository::discover(root).required("open lifecycle repository");
    let mut hook_journal = Vec::new();

    let (pull_data, pull_hook) = attach_lifecycle_hook(
        "pull",
        &json!([{"status": "fast-forward"}]),
        Some(&dispatch),
        Some(&after),
        root,
        None,
        &mut hook_journal,
    )
    .required("dispatch pull lifecycle hook");
    assert_eq!(
        pull_hook
            .as_ref()
            .required("pull lifecycle hook result")
            .hook,
        "post-merge"
    );
    assert_eq!(pull_data["hooks"][0]["hook"], "post-merge");

    let (sync_data, sync_hook) = attach_lifecycle_hook(
        "sync",
        &json!([{"pullStatus": "rebased"}]),
        Some(&dispatch),
        Some(&after),
        root,
        Some(&open_repo),
        &mut hook_journal,
    )
    .required("dispatch sync lifecycle hook");
    assert_eq!(
        sync_hook
            .as_ref()
            .required("sync lifecycle hook result")
            .hook,
        "post-merge"
    );
    assert_eq!(sync_data["hooks"][0]["hook"], "post-merge");

    let (stream_data, stream_hook) = attach_lifecycle_hook(
        "stream",
        &json!({"status": "switched"}),
        Some(&dispatch),
        Some(&after),
        root,
        None,
        &mut hook_journal,
    )
    .required("dispatch stream lifecycle hook");
    assert_eq!(
        stream_hook
            .as_ref()
            .required("stream lifecycle hook result")
            .hook,
        "post-checkout"
    );
    assert_eq!(stream_data["hooks"][0]["hook"], "post-checkout");
    assert_eq!(
        fs::read_to_string(&trace_path).required("read lifecycle hook trace"),
        format!("post-merge:1:0\npost-merge:1:0\npost-checkout:3:{before}:{after}:1\n")
    );
    assert_eq!(hook_journal.len(), 3);

    let no_hooks = LifecycleDispatch {
        no_hooks: true,
        ..dispatch
    };
    let (skipped_data, skipped_hook) = attach_lifecycle_hook(
        "stream",
        &json!({"status": "switched"}),
        Some(&no_hooks),
        Some(&after),
        root,
        Some(&open_repo),
        &mut hook_journal,
    )
    .required("dispatch skipped lifecycle hook");
    assert_eq!(skipped_data["hooks"][0]["skipped"], "flag");
    assert_eq!(
        skipped_hook
            .as_ref()
            .required("skipped lifecycle hook result")
            .skipped
            .as_deref(),
        Some("flag")
    );
    assert_eq!(hook_journal.len(), 4);
    assert_eq!(
        fs::read_to_string(&trace_path).required("read skipped lifecycle trace"),
        format!("post-merge:1:0\npost-merge:1:0\npost-checkout:3:{before}:{after}:1\n")
    );
}

#[test]
fn lifecycle_hook_failure_is_journaled_and_next_invocation_recovers() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["init"]), "init");
    write_submit_guard_hook(
        root,
        "post-checkout",
        "#!/bin/sh\nprintf 'lifecycle failed\\n'\nexit 7\n".to_owned(),
    );

    let first_before = read_repository_head(root).required("read first recovery head");
    let first_after = repository
        .commit_current_index("first lifecycle recovery move")
        .to_string();
    let first_dispatch = LifecycleDispatch {
        dispatch_args: Vec::new(),
        no_hooks: false,
        preview: false,
        before_head: Some(first_before.clone()),
    };
    let first_args = vec!["stream".to_owned()];
    let first_capture =
        RuntimeJournalCapture::start(root, &first_args, Instant::now(), &mut Vec::new())
            .required("start first lifecycle journal");
    let mut first_journal = Vec::new();
    let (_, failed_hook) = attach_lifecycle_hook(
        "stream",
        &json!({"status": "switched"}),
        Some(&first_dispatch),
        Some(&first_after),
        root,
        None,
        &mut first_journal,
    )
    .required("attach failed lifecycle hook");
    let failed_hook = failed_hook.required("failed lifecycle hook result");
    assert_eq!(
        failed_hook.outcome,
        crate::hook_protocol::HookOutcome::Failed
    );
    assert_eq!(failed_hook.exit_code, 7);
    assert_eq!(first_journal[0].completion.as_deref(), Some("failed"));
    first_capture.finish(
        &CliOutput {
            stdout: "{}".to_owned(),
            stderr: String::new(),
            exit_code: SUCCESS_EXIT_CODE,
        },
        &first_journal,
    );

    write_submit_guard_hook(
        root,
        "post-checkout",
        "#!/bin/sh\nprintf 'lifecycle recovered\\n'\nexit 0\n".to_owned(),
    );
    let second_after = repository
        .commit_current_index("second lifecycle recovery move")
        .to_string();
    let second_dispatch = LifecycleDispatch {
        before_head: Some(first_after),
        ..first_dispatch
    };
    let second_args = vec!["stream".to_owned()];
    let second_capture =
        RuntimeJournalCapture::start(root, &second_args, Instant::now(), &mut Vec::new())
            .required("start second lifecycle journal");
    let mut second_journal = Vec::new();
    let (_, recovered_hook) = attach_lifecycle_hook(
        "stream",
        &json!({"status": "switched"}),
        Some(&second_dispatch),
        Some(&second_after),
        root,
        None,
        &mut second_journal,
    )
    .required("attach recovered lifecycle hook");
    let recovered_hook = recovered_hook.required("recovered lifecycle hook result");
    assert_eq!(
        recovered_hook.outcome,
        crate::hook_protocol::HookOutcome::Success
    );
    assert_eq!(second_journal[0].completion.as_deref(), Some("success"));
    second_capture.finish(
        &CliOutput {
            stdout: "{}".to_owned(),
            stderr: String::new(),
            exit_code: SUCCESS_EXIT_CODE,
        },
        &second_journal,
    );

    let context = crate::workspace_init::cli_workspace(root, "read recovery journal")
        .required("reopen recovery journal workspace");
    let records = crate::journal::read_records(context.store.journal_dir(), isize::MAX).records;
    let ends = records
        .iter()
        .filter_map(|record| match record {
            JournalRecord::End {
                status,
                lifecycle_hooks,
                ..
            } => Some((status, lifecycle_hooks)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(ends.len(), 2);
    assert!(matches!(ends[0].0, JournalStatus::Ok));
    assert!(matches!(ends[1].0, JournalStatus::Ok));
    assert_eq!(
        ends[0]
            .1
            .as_ref()
            .required("recovered lifecycle journal hooks")[0]
            .completion
            .as_deref(),
        Some("success")
    );
    assert_eq!(
        ends[1]
            .1
            .as_ref()
            .required("failed lifecycle journal hooks")[0]
            .completion
            .as_deref(),
        Some("failed")
    );
}

#[test]
fn assign_selector_uses_one_full_status_scan_zero_status_file_calls_and_one_pending_write() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    fs::create_dir_all(root.join("src/batch/sub")).required("create selector batch dirs");
    let mut paths = Vec::new();
    for i in 0..10 {
        paths.push(format!("src/batch/direct_{i}.txt"));
        paths.push(format!("src/batch/sub/nested_{i}.txt"));
    }
    let path_refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    commit_bulk_fixture_files(root, &path_refs, "selector batch fixture");
    for (i, path) in paths.iter().enumerate() {
        fs::write(
            root.join(path),
            format!("selector batch modified {i}\n").as_bytes(),
        )
        .required("modify selector batch file");
    }

    crate::workspace_store::reset_test_pending_write_count();
    crate::cli::journal_and_chunks::reset_test_assign_full_status_scan_count();
    crate::cli::journal_and_chunks::reset_test_assign_status_file_count();
    let star = assert_success(
        &render_at(root, ["assign", "-c", "batch_star", "./src/batch/*"]),
        "assign",
    );
    assert_eq!(star["data"].as_array().required("star array").len(), 10);
    assert_eq!(
        crate::cli::journal_and_chunks::test_assign_full_status_scan_count(),
        0
    );
    assert_eq!(
        crate::cli::journal_and_chunks::test_assign_status_file_count(),
        0
    );
    assert_eq!(crate::workspace_store::test_pending_write_count(), 1);

    crate::workspace_store::reset_test_pending_write_count();
    crate::cli::journal_and_chunks::reset_test_assign_full_status_scan_count();
    crate::cli::journal_and_chunks::reset_test_assign_status_file_count();
    let tree = assert_success(
        &render_at(root, ["assign", "-c", "batch_tree", "./src/batch/..."]),
        "assign",
    );
    assert_eq!(tree["data"].as_array().required("tree array").len(), 20);
    assert_eq!(
        crate::cli::journal_and_chunks::test_assign_full_status_scan_count(),
        0
    );
    assert_eq!(
        crate::cli::journal_and_chunks::test_assign_status_file_count(),
        0
    );
    assert_eq!(crate::workspace_store::test_pending_write_count(), 1);
}
