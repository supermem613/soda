use super::*;

#[test]
fn commit_block_refuses_submit_before_hooks_and_preserves_pending_work() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let added = seed_added_submit_file(root, "feature", "src/policy.txt", "policy-seed");
    assert_success(
        &render_at(root, ["config", "set", "commit.blocked", "true"]),
        "config",
    );
    write_submit_guard_hook(
        root,
        "pre-commit",
        "#!/bin/sh\nprintf 'hook must not run\\n' >&2\nexit 9\n".to_owned(),
    );
    let context = cli_workspace(root, "policy-before").required("open policy workspace");
    let pending_path = context.store.pending_path();
    let pending = fs::read(&pending_path).required("read pending before refusal");
    let git = Repository::open(root).required("open policy repository");
    let head = git.head().required("read original HEAD").target();
    let index = fs::read(git.path().join("index")).required("read original index");

    let failure = render_at(root, ["submit", "-c", "feature", "-d", "Blocked submit"]);
    assert!(json_output(&failure)["error"]
        .as_str()
        .is_some_and(|error| error.contains("commit.blocked=true")));
    assert_eq!(failure.exit_code, COMMAND_ERROR_EXIT_CODE);
    assert_eq!(git.head().required("read refused HEAD").target(), head);
    assert_eq!(
        fs::read(git.path().join("index")).required("read refused index"),
        index
    );
    assert_eq!(
        fs::read(pending_path).required("read refused pending"),
        pending
    );
    assert_eq!(
        fs::read(added).required("read preserved file"),
        b"submitted content\n"
    );
}

#[test]
fn commit_block_enabled_by_a_hook_refuses_the_writer_and_recovers(
) -> Result<(), Box<dyn std::error::Error>> {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let added = seed_added_submit_file(root, "feature", "src/late-policy.txt", "late-policy");
    let git = Repository::open(root)?;
    let mut config = git.config()?;
    config.set_str("user.name", "Marcus Markiewicz")?;
    config.set_str("user.email", "supermem613@example.invalid")?;
    assert_success(
        &render_at(root, ["config", "set", "commit.blocked", "false"]),
        "config",
    );
    let context = cli_workspace(root, "late-policy-before")?;
    let pending = fs::read(context.store.pending_path())?;
    let head = git.head()?.target();
    let index = fs::read(git.path().join("index"))?;
    write_submit_guard_hook(
        root, "pre-commit",
        "#!/bin/sh\nprintf '%s\\n' '{\"version\":1,\"commit\":{\"blocked\":\"true\"}}' > .sd/config.json\n".to_owned(),
    );
    let refusal = render_at(root, ["submit", "-c", "feature", "-d", "Late policy"]);
    assert!(
        refusal.stdout.contains("commit.blocked=true"),
        "{}",
        refusal.stdout
    );
    assert_eq!(refusal.exit_code, COMMAND_ERROR_EXIT_CODE);
    assert_eq!(git.head()?.target(), head);
    assert_eq!(fs::read(git.path().join("index"))?, index);
    assert_eq!(fs::read(context.store.pending_path())?, pending);
    assert_eq!(fs::read(added)?, b"submitted content\n");
    write_submit_guard_hook(root, "pre-commit", "#!/bin/sh\nexit 0\n".to_owned());
    assert_success(
        &render_at(root, ["config", "set", "commit.blocked", "false"]),
        "config",
    );
    let submitted = assert_success(
        &render_at(root, ["submit", "-c", "feature", "-d", "Recovered submit"]),
        "submit",
    );
    let commit = Oid::from_str(
        submitted["data"][0]["commit"]
            .as_str()
            .required("recovered commit"),
    )?;
    assert_eq!(git.head()?.target(), Some(commit));
    assert_eq!(git.find_commit(commit)?.message()?, "Recovered submit");
    Ok(())
}

#[test]
fn commit_block_allows_pending_changelists_and_description_reword() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    crate::workspace_init::initialize(root, "pending-policy")
        .required("initialize pending policy workspace");
    assert_success(
        &render_at(root, ["config", "set", "commit.blocked", "true"]),
        "config",
    );
    assert_success(&render_at(root, ["change", "policy-list"]), "change");
    let result = assert_success(
        &render_at(
            root,
            ["reword", "-c", "policy-list", "-d", "Pending description"],
        ),
        "reword",
    );
    assert_eq!(result["data"][0]["description"], "Pending description");
    let context = cli_workspace(root, "pending-policy").required("open pending policy workspace");
    let state = context
        .store
        .read("pending-policy")
        .required("read pending policy state");
    assert_eq!(
        state.changelists["policy-list"].description,
        "Pending description"
    );
}

#[test]
fn submit_runs_pre_commit_guard_before_mutation() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open pre-commit guard test repository");
    let mut config = git.config().required("open pre-commit guard test config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure pre-commit guard author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure pre-commit guard author email");
    let before = git
        .head()
        .required("read pre-commit guard test HEAD")
        .target()
        .required("pre-commit guard test HEAD has an object id");

    let hooks_dir = root.join(".git").join("hooks");
    fs::create_dir_all(&hooks_dir).required("create pre-commit guard hooks directory");
    let hook = hooks_dir.join("pre-commit");
    fs::write(
        &hook,
        "#!/bin/sh\nprintf 'blocked by pre-commit\\n' >&2\nexit 9\n",
    )
    .required("write pre-commit guard hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&hook)
            .required("read pre-commit guard hook metadata")
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&hook, permissions).required("make pre-commit guard hook executable");
    }

    assert_success(&render_at(root, ["change", "feature"]), "change");
    let added_path = root.join("src/guarded.txt");
    fs::write(&added_path, b"guarded content\n").required("write guarded submit file");
    let context = crate::workspace_init::cli_workspace(root, "guard-seed")
        .required("open pre-commit guard workspace");
    context
        .store
        .open_file(
            "feature",
            OpenedFile {
                workspace_path: "src/guarded.txt".to_owned(),
                depot_path: "//depot/src/guarded.txt".to_owned(),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "0".to_owned(),
                opened_at: "guard-seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "guard-seed",
        )
        .required("open guarded submit file");

    let failure = render_at(
        root,
        ["submit", "-c", "feature", "-d", "Blocked guarded submit"],
    );
    assert_eq!(failure.exit_code, COMMAND_ERROR_EXIT_CODE);
    assert!(json_output(&failure)["error"]
        .as_str()
        .is_some_and(|error| error.contains("pre-commit")));
    assert_eq!(
        git.head()
            .required("read HEAD after blocked submit")
            .target(),
        Some(before)
    );
    assert!(added_path.is_file());
    let state = crate::workspace_init::cli_workspace(root, "guard-after")
        .required("reopen pre-commit guard workspace")
        .store
        .read("guard-after")
        .required("read pending state after blocked submit");
    assert!(state
        .changelists
        .get("feature")
        .is_some_and(|changelist| !changelist.files.is_empty()));
}

#[test]
fn submit_records_undo_history() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open submit undo repository");
    let mut config = git.config().required("open submit undo config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure submit undo author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure submit undo author email");

    assert_success(&render_at(root, ["change", "feature"]), "change");
    let added_path = root.join("src/added.txt");
    fs::write(&added_path, b"submitted content\n").required("write submit undo file");
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open submit undo workspace");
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
        .required("open submit undo file");

    assert_success(
        &render_at(
            root,
            ["submit", "-c", "feature", "-d", "Add submitted file"],
        ),
        "submit",
    );
    let history_path = context.store.undo_history_path();
    let history = read_history(&history_path).required("read submit undo history");
    assert_eq!(history.undo.len(), 1);
    let operation = history.undo.last().required("submit undo history entry");
    assert_eq!(operation.command, "submit");
    assert_ne!(operation.before.file, operation.after.file);
    assert_ne!(operation.before.state_hash, operation.after.state_hash);

    let event_id = operation.event_id.clone();
    assert_success(&render_at(root, ["undo", event_id.as_str()]), "undo");
    assert_eq!(
        fs::read(&added_path).required("read restored submitted file"),
        b"submitted content\n"
    );
    let restored = context
        .store
        .read("verify submit undo pending")
        .required("read restored submit pending state");
    let opened = restored
        .changelists
        .get("feature")
        .required("restored submit changelist")
        .files
        .first()
        .required("restored submit opened file");
    assert_eq!(opened.workspace_path, "src/added.txt");
    assert_eq!(opened.action, "add");
}

#[test]
fn submit_commits_whole_file_edits_and_clears_pending_state() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open edit submit repository");
    let mut config = git.config().required("open edit submit config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure edit submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure edit submit author email");
    let before = git
        .head()
        .required("read edit submit HEAD")
        .target()
        .required("edit submit HEAD has an object id");

    assert_success(&render_at(root, ["change", "feature"]), "change");
    fs::write(root.join("src/main.rs"), b"a\nedited\nc\n").required("write edited file");
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open edit submit workspace");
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
        .required("open edit submit file");
    let state_path = context.store.lock_path().join("state.json");
    sidecar::write_state(
        &state_path,
        &WorkspaceState {
            version: STATE_VERSION,
            last_known_head: Some(before.to_string()),
            last_reconcile_at: Some("before-submit".to_owned()),
            stale_checkout: None,
        },
    )
    .required("write edit submit workspace state");

    let result = assert_success(
        &render_at(root, ["submit", "-c", "feature", "-d", "Edit tracked file"]),
        "submit",
    );
    let commit_id = result["data"][0]["commit"]
        .as_str()
        .required("edit submit output contains commit id");
    let commit_id = git2::Oid::from_str(commit_id).required("parse edit submit commit id");
    assert_eq!(result["data"][0]["submittedChange"], commit_id.to_string());
    assert_eq!(submitted_paths(&git, commit_id), vec!["src/main.rs"]);

    let head = git
        .head()
        .required("read edit submit updated HEAD")
        .target()
        .required("updated edit submit HEAD has an object id");
    assert_eq!(head, commit_id);
    assert_ne!(head, before);
    let blob = git
        .find_commit(commit_id)
        .required("find edit submitted commit")
        .tree()
        .required("read edit submitted tree")
        .get_path(Path::new("src/main.rs"))
        .required("find edited file")
        .to_object(&git)
        .required("read edited blob")
        .peel_to_blob()
        .required("read edited blob contents");
    assert_eq!(blob.content(), b"a\nedited\nc\n");

    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen edit submit workspace")
        .store
        .read("verify")
        .required("read edit submit pending state");
    assert!(!persisted.changelists.contains_key("feature"));
    assert!(persisted.changelists["default"].files.is_empty());
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read edited worktree file"),
        b"a\nedited\nc\n"
    );
    assert_eq!(
        sidecar::read_state(
            &state_path,
            WorkspaceState {
                version: STATE_VERSION,
                last_known_head: None,
                last_reconcile_at: None,
                stale_checkout: None,
            },
        )
        .value
        .last_known_head,
        Some(commit_id.to_string())
    );
}

#[test]
fn submit_refuses_opened_path_with_durable_carried_conflict() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open carried conflict submit repository");
    let mut config = git.config().required("open carried conflict submit config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure carried conflict submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure carried conflict submit author email");

    let conf_path = root.join("conf.txt");
    fs::write(&conf_path, b"base\n").required("write carried conflict base");
    let mut index = git.index().required("read carried conflict index");
    index
        .add_path(Path::new("conf.txt"))
        .required("stage carried conflict base");
    let tree_id = index
        .write_tree()
        .required("write carried conflict base tree");
    index
        .write()
        .required("persist carried conflict base index");
    let tree = git
        .find_tree(tree_id)
        .required("find carried conflict base tree");
    let parent = git
        .head()
        .required("read carried conflict parent")
        .peel_to_commit()
        .required("peel carried conflict parent");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create carried conflict signature");
    git.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "add carried conflict file",
        &tree,
        &[&parent],
    )
    .required("commit carried conflict base");
    let before = git
        .head()
        .required("read carried conflict submit HEAD")
        .target()
        .required("carried conflict submit HEAD has an object id");

    let marker = b"<<<<<<< carried\nmarker bytes\n=======\nbase\n>>>>>>> incoming\n";
    fs::write(&conf_path, marker).required("write carried conflict markers");
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open carried conflict submit workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
            OpenedFile {
                workspace_path: "conf.txt".to_owned(),
                depot_path: "//depot/conf.txt".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "1".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open carried conflict file");
    fs::write(
        context.store.lock_path().join("conflicts.json"),
        serde_json::to_vec(&json!({
            "version": 3,
            "conflicts": [{
                "path": "conf.txt",
                "cls": [],
                "base": null,
                "ours": null,
                "theirs": null,
                "createdAt": "seed",
            }],
        }))
        .required("serialize carried conflict store"),
    )
    .required("write carried conflict store");
    let pending_before =
        fs::read(context.store.pending_path()).required("read pending before refusal");

    let output = render_at(root, ["submit", "-d", "Submit conflict file"]);
    let error = assert_failed(&output, "submit");
    assert_eq!(
        error["error"],
        "soda: cannot submit; unresolved carried conflict in conf.txt."
    );
    assert_eq!(
        git.head()
            .required("read carried conflict refusal HEAD")
            .target()
            .required("carried conflict refusal HEAD has an object id"),
        before
    );
    assert_eq!(
        fs::read(context.store.pending_path()).required("read pending after refusal"),
        pending_before
    );
    assert_eq!(
        fs::read(&conf_path).required("read carried conflict worktree"),
        marker
    );
    let head_blob = git
        .find_commit(before)
        .required("find carried conflict HEAD")
        .tree()
        .required("read carried conflict HEAD tree")
        .get_path(Path::new("conf.txt"))
        .required("find carried conflict HEAD file")
        .to_object(&git)
        .required("read carried conflict HEAD blob")
        .peel_to_blob()
        .required("read carried conflict HEAD contents");
    assert_eq!(head_blob.content(), b"base\n");
}

#[test]
fn submit_reports_all_overlapping_durable_carried_conflicts() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open multiple carried conflict repository");
    let mut index = git.index().required("read multiple carried conflict index");
    fs::write(root.join("conf.txt"), b"conf base\n").required("write first carried conflict base");
    fs::write(root.join("other.txt"), b"other base\n")
        .required("write second carried conflict base");
    index
        .add_path(Path::new("conf.txt"))
        .required("stage first carried conflict base");
    index
        .add_path(Path::new("other.txt"))
        .required("stage second carried conflict base");
    let tree_id = index
        .write_tree()
        .required("write multiple carried conflict tree");
    index
        .write()
        .required("persist multiple carried conflict index");
    let tree = git
        .find_tree(tree_id)
        .required("find multiple carried conflict tree");
    let parent = git
        .head()
        .required("read multiple carried conflict parent")
        .peel_to_commit()
        .required("peel multiple carried conflict parent");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create multiple carried conflict signature");
    git.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "add multiple carried conflict files",
        &tree,
        &[&parent],
    )
    .required("commit multiple carried conflict files");
    let before = git
        .head()
        .required("read multiple carried conflict HEAD")
        .target()
        .required("multiple carried conflict HEAD has an object id");

    fs::write(
        root.join("conf.txt"),
        b"<<<<<<< carried\nconf marker\n=======\nconf base\n>>>>>>> incoming\n",
    )
    .required("write first carried conflict markers");
    fs::write(
        root.join("other.txt"),
        b"<<<<<<< carried\nother marker\n=======\nother base\n>>>>>>> incoming\n",
    )
    .required("write second carried conflict markers");
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open multiple carried conflict workspace");
    for (workspace_path, depot_path) in [
        ("conf.txt", "//depot/conf.txt"),
        ("other.txt", "//depot/other.txt"),
    ] {
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: workspace_path.to_owned(),
                    depot_path: depot_path.to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open multiple carried conflict file");
    }
    fs::write(
        context.store.lock_path().join("conflicts.json"),
        serde_json::to_vec(&json!({
            "version": 3,
            "conflicts": [
                {
                    "path": "conf.txt",
                    "cls": [],
                    "base": null,
                    "ours": null,
                    "theirs": null,
                    "createdAt": "seed",
                },
                {
                    "path": "other.txt",
                    "cls": [],
                    "base": null,
                    "ours": null,
                    "theirs": null,
                    "createdAt": "seed",
                },
            ],
        }))
        .required("serialize multiple carried conflict store"),
    )
    .required("write multiple carried conflict store");
    let pending_before =
        fs::read(context.store.pending_path()).required("read multiple conflict pending");

    let output = render_at(root, ["submit", "-d", "Submit multiple conflict files"]);
    let error = assert_failed(&output, "submit");
    assert_eq!(
        error["error"],
        "soda: cannot submit; unresolved carried conflict in conf.txt, other.txt."
    );
    assert_eq!(
        git.head()
            .required("read multiple carried conflict refusal HEAD")
            .target()
            .required("multiple carried conflict refusal HEAD has an object id"),
        before
    );
    assert_eq!(
        fs::read(context.store.pending_path()).required("read multiple conflict pending after"),
        pending_before
    );
}

#[test]
fn submit_allows_opened_path_with_unrelated_durable_carried_conflict() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open unrelated conflict submit repository");
    let mut config = git
        .config()
        .required("open unrelated conflict submit config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure unrelated conflict submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure unrelated conflict submit author email");
    let before = git
        .head()
        .required("read unrelated conflict submit HEAD")
        .target()
        .required("unrelated conflict submit HEAD has an object id");

    fs::write(root.join("src/main.rs"), b"a\nunrelated-safe\nc\n")
        .required("write unrelated conflict edit");
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open unrelated conflict submit workspace");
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
        .required("open unrelated conflict file");
    fs::write(
        context.store.lock_path().join("conflicts.json"),
        serde_json::to_vec(&json!({
            "version": 3,
            "conflicts": [{
                "path": "other.txt",
                "cls": [],
                "base": null,
                "ours": null,
                "theirs": null,
                "createdAt": "seed",
            }],
        }))
        .required("serialize unrelated conflict store"),
    )
    .required("write unrelated conflict store");

    let output = render_at(root, ["submit", "-d", "Submit unrelated conflict file"]);
    let result = assert_success(&output, "submit");
    let commit_id = git2::Oid::from_str(
        result["data"][0]["commit"]
            .as_str()
            .required("unrelated conflict submit output contains commit id"),
    )
    .required("parse unrelated conflict submit commit id");
    assert_ne!(commit_id, before);
    assert_eq!(submitted_paths(&git, commit_id), vec!["src/main.rs"]);
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read unrelated conflict worktree"),
        b"a\nunrelated-safe\nc\n"
    );
}

#[test]
fn submit_refuses_present_carry_journal_before_mutation() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open carry journal submit repository");
    let mut config = git.config().required("open carry journal submit config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure carry journal submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure carry journal submit author email");
    let before = git
        .head()
        .required("read carry journal submit HEAD")
        .target()
        .required("carry journal submit HEAD has an object id");

    fs::write(root.join("src/main.rs"), b"a\ncarry-journal\nc\n")
        .required("write carry journal edit");
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open carry journal submit workspace");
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
        .required("open carry journal file");
    fs::write(
        context.store.lock_path().join("carry-journal.json"),
        serde_json::to_vec(&json!({
            "version": 1,
            "files": [],
        }))
        .required("serialize carry journal"),
    )
    .required("write carry journal");
    let pending_before =
        fs::read(context.store.pending_path()).required("read carry journal pending before");

    let output = render_at(root, ["submit", "-d", "Submit carry journal file"]);
    let error = assert_failed(&output, "submit");
    assert_eq!(
        error["error"],
        "soda: a previous pull was interrupted with carried work not yet recorded."
    );
    assert_eq!(
        git.head()
            .required("read carry journal refusal HEAD")
            .target()
            .required("carry journal refusal HEAD has an object id"),
        before
    );
    assert_eq!(
        fs::read(context.store.pending_path()).required("read carry journal pending after"),
        pending_before
    );
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read carry journal worktree"),
        b"a\ncarry-journal\nc\n"
    );
}

#[test]
fn submit_refuses_carry_journal_before_empty_changelist_selection() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open empty carry journal submit workspace");
    fs::write(
        context.store.lock_path().join("carry-journal.json"),
        b"{\"version\":1,\"files\":[]}",
    )
    .required("write empty carry journal");

    let output = render_at(root, ["submit", "-d", "Carry journal precedence"]);
    let error = assert_failed(&output, "submit");
    assert_eq!(
        error["error"],
        "soda: a previous pull was interrupted with carried work not yet recorded."
    );
}

#[test]
#[cfg(unix)]
fn quality_submit_retains_mode_only_change() {
    use std::os::unix::fs::PermissionsExt;

    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open mode-only submit repository");
    let mut config = git.config().required("open mode-only submit git config");
    config
        .set_bool("core.filemode", true)
        .required("enable mode-only submit filemode");
    config
        .set_str("user.name", "Mode Submit Author")
        .required("configure mode-only submit author name");
    config
        .set_str("user.email", "mode-submit@example.invalid")
        .required("configure mode-only submit author email");

    assert_success(&render_at(root, ["change", "feature"]), "change");
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open mode-only submit workspace");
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
        .required("open mode-only submit file");

    let mode_path = root.join("src/main.rs");
    let mut permissions = fs::metadata(&mode_path)
        .required("read mode-only submit permissions")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&mode_path, permissions).required("make mode-only submit file executable");

    let result = assert_success(
        &render_at(
            root,
            ["submit", "-c", "feature", "-d", "Submit executable mode"],
        ),
        "submit",
    );
    let commit_id = result["data"][0]["commit"]
        .as_str()
        .required("read mode-only submit commit");
    let commit_id = git2::Oid::from_str(commit_id).required("parse mode-only submit commit id");
    let commit = git
        .find_commit(commit_id)
        .required("find mode-only submit commit");
    let tree = commit.tree().required("read mode-only submit tree");
    let entry = tree
        .get_path(Path::new("src/main.rs"))
        .required("read mode-only submit tree entry");
    assert_eq!(entry.filemode(), 0o100755);
    assert_eq!(
        fs::read(&mode_path).required("read mode-only submitted worktree"),
        b"a\nb\nc\n"
    );
}

#[test]
fn submit_commits_only_owned_edit_chunks_and_preserves_unassigned_work() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open partial submit repository");
    let mut config = git.config().required("open partial submit config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure partial submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure partial submit author email");
    let before = git
        .head()
        .required("read partial submit HEAD")
        .target()
        .required("partial submit HEAD has an object id");

    assert_success(&render_at(root, ["change", "feature"]), "change");
    fs::write(root.join("src/main.rs"), b"A\nb\nC\n").required("write partially edited file");
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open partial submit workspace");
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
        .required("open partial submit file");
    let mut pending = context
        .store
        .read("seed")
        .required("read partial submit pending state");
    pending.changelists.insert(
        "sibling".to_owned(),
        PendingChangelist {
            description: "Sibling work".to_owned(),
            files: vec![OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "1".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            }],
            created_at: "seed".to_owned(),
            updated_at: "seed".to_owned(),
            blocks: None,
        },
    );
    pending.chunk_ownership = Some(BTreeMap::from([(
        "//depot/src/main.rs".to_owned(),
        vec![ChunkAssignment {
            head_start: 0,
            head_lines: 1,
            cl: "feature".to_owned(),
            sig: None,
        }],
    )]));
    sidecar::write_pending(&context.store.pending_path(), &pending)
        .required("write partial submit ownership");
    let result = assert_success(
        &render_at(root, ["submit", "-c", "feature", "-d", "Submit one chunk"]),
        "submit",
    );
    let commit_id = result["data"][0]["commit"]
        .as_str()
        .required("partial submit output contains commit id");
    let commit_id = git2::Oid::from_str(commit_id).required("parse partial submit commit id");
    assert_eq!(result["data"][0]["submittedChange"], commit_id.to_string());
    assert_eq!(submitted_paths(&git, commit_id), vec!["src/main.rs"]);
    assert_ne!(
        git.head()
            .required("read partial submit updated HEAD")
            .target()
            .required("partial submit updated HEAD has an object id"),
        before
    );

    let blob = git
        .find_commit(commit_id)
        .required("find partial submitted commit")
        .tree()
        .required("read partial submitted tree")
        .get_path(Path::new("src/main.rs"))
        .required("find partially submitted file")
        .to_object(&git)
        .required("read partially submitted blob")
        .peel_to_blob()
        .required("read partially submitted blob contents");
    assert_eq!(blob.content(), b"A\nb\nc\n");

    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen partial submit workspace")
        .store
        .read("verify")
        .required("read partial submit pending state");
    assert!(!persisted.changelists.contains_key("feature"));
    assert!(persisted.changelists.contains_key("sibling"));
    assert!(persisted.changelists[DEFAULT_CHANGELIST].files.is_empty());
    assert!(persisted.chunk_ownership.is_none());
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read preserved partial worktree"),
        b"A\nb\nC\n"
    );
}

#[test]
fn submit_default_auto_discovers_unassigned_chunks_in_named_files() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open default chunk submit repository");
    let mut config = git.config().required("open default chunk submit config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure default chunk submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure default chunk submit author email");
    assert_success(&render_at(root, ["change", "feature"]), "change");
    fs::write(root.join("src/main.rs"), b"A\nb\nC\n").required("write default and named chunks");
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open default chunk submit workspace");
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
        .required("open default chunk submit file");
    let mut pending = context
        .store
        .read("seed")
        .required("read default chunk submit pending");
    pending.chunk_ownership = Some(BTreeMap::from([(
        "//depot/src/main.rs".to_owned(),
        vec![ChunkAssignment {
            head_start: 0,
            head_lines: 1,
            cl: "feature".to_owned(),
            sig: None,
        }],
    )]));
    sidecar::write_pending(&context.store.pending_path(), &pending)
        .required("write default chunk ownership");

    let result = assert_success(
        &render_at(root, ["submit", "-d", "Submit unassigned default chunk"]),
        "submit",
    );
    let commit_id = git2::Oid::from_str(
        result["data"][0]["commit"]
            .as_str()
            .required("default chunk submit output contains commit id"),
    )
    .required("parse default chunk submit commit id");
    let blob = git
        .find_commit(commit_id)
        .required("find default chunk submitted commit")
        .tree()
        .required("read default chunk submitted tree")
        .get_path(Path::new("src/main.rs"))
        .required("find default chunk submitted file")
        .to_object(&git)
        .required("read default chunk submitted blob")
        .peel_to_blob()
        .required("read default chunk submitted blob contents");
    assert_eq!(blob.content(), b"a\nb\nC\n");
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read named chunk worktree"),
        b"A\nb\nC\n"
    );

    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen default chunk submit workspace")
        .store
        .read("verify")
        .required("read default chunk submit state");
    assert!(persisted.changelists[DEFAULT_CHANGELIST].files.is_empty());
    assert_eq!(persisted.changelists["feature"].files.len(), 1);
    assert_eq!(
        persisted
            .chunk_ownership
            .as_ref()
            .required("retain named chunk ownership")["//depot/src/main.rs"][0]
            .cl,
        "feature"
    );
}

#[test]
fn submit_prunes_consumed_sibling_opens_but_preserves_partial_work() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open sibling cleanup repository");
    let mut config = git.config().required("open sibling cleanup config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure sibling cleanup author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure sibling cleanup author email");
    assert_success(&render_at(root, ["change", "feature"]), "change");
    fs::write(root.join("src/main.rs"), b"submitted\n").required("write sibling cleanup file");
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open sibling cleanup workspace");
    let opened = OpenedFile {
        workspace_path: "src/main.rs".to_owned(),
        depot_path: "//depot/src/main.rs".to_owned(),
        action: "edit".to_owned(),
        file_type: "text".to_owned(),
        have_rev: "1".to_owned(),
        opened_at: "seed".to_owned(),
        auto: None,
        moved_from: None,
    };
    context
        .store
        .open_file("feature", opened.clone(), "seed")
        .required("open sibling cleanup source file");
    let mut pending = context
        .store
        .read("seed")
        .required("read sibling cleanup pending");
    pending.changelists.insert(
        "sibling".to_owned(),
        PendingChangelist {
            description: "Sibling work".to_owned(),
            files: vec![opened],
            created_at: "seed".to_owned(),
            updated_at: "seed".to_owned(),
            blocks: None,
        },
    );
    sidecar::write_pending(&context.store.pending_path(), &pending)
        .required("write sibling cleanup pending");

    let result = assert_success(
        &render_at(
            root,
            ["submit", "-c", "feature", "-d", "Submit sibling cleanup"],
        ),
        "submit",
    );
    let commit_id = result["data"][0]["commit"]
        .as_str()
        .required("sibling cleanup output contains commit id");
    let commit_id = git2::Oid::from_str(commit_id).required("parse sibling cleanup commit id");
    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen sibling cleanup workspace")
        .store
        .read("verify")
        .required("read sibling cleanup result");
    assert!(!persisted.changelists.contains_key("feature"));
    assert!(!persisted.changelists.contains_key("sibling"));
    assert_eq!(
        git.head()
            .required("read sibling cleanup HEAD")
            .target()
            .required("sibling cleanup HEAD has an object id"),
        commit_id
    );
}

#[cfg(windows)]
pub(super) fn legacy_case_submit_repository() -> TestRepository {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open legacy case repository");
    let mut config = git.config().required("open legacy case config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure legacy case author");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure legacy case email");
    fs::write(root.join("README.md"), b"original\n").required("write canonical tracked path");
    let mut index = git.index().required("read legacy case index");
    index
        .add_path(Path::new("README.md"))
        .required("stage canonical tracked path");
    index.write().required("persist canonical tracked path");
    repository.commit_current_index("Track canonical path");
    fs::write(root.join("README.md"), b"edited\n").required("edit canonical tracked path");
    fs::write(root.join("Cargo.toml"), b"manifest\n").required("write canonical added path");
    fs::write(root.join("Cargo.lock"), b"lock\n").required("write canonical added lock");
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open legacy case workspace");
    let revision = git
        .head()
        .required("read legacy case HEAD")
        .peel_to_tree()
        .required("read legacy case tree")
        .get_path(Path::new("README.md"))
        .required("read canonical tracked revision")
        .id()
        .to_string();
    for (path, action, have_rev) in [
        ("readme.md", "edit", revision.as_str()),
        ("cargo.toml", "add", "0"),
        ("cargo.lock", "add", "0"),
    ] {
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: path.to_owned(),
                    depot_path: format!("//depot/{path}"),
                    action: action.to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: have_rev.to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open legacy folded path");
    }
    repository
}
