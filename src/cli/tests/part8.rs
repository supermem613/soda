use super::*;

#[test]
fn legacy_linked_workspace_journal_records_shared_context() {
    use crate::workspace_paths::WorkspacePaths;
    use git2::WorktreeAddOptions;

    let repository = TestRepository::new();
    let root = repository.path.as_path();
    crate::workspace_init::initialize(root, "linked-journal-main")
        .required("initialize linked journal main workspace");
    let _discovered =
        GitRepository::discover(root).required("discover linked journal main repository");
    let git = Repository::open(root).required("open linked journal main repository");
    let head = git
        .head()
        .required("read linked journal main HEAD")
        .peel_to_commit()
        .required("read linked journal main HEAD commit");
    let branch = git
        .branch("photon-transport-panel", &head, false)
        .required("create linked journal worktree branch");
    let branch_reference = branch.into_reference();
    let linked_path = repository.path.join("photon-transport-panel");
    let mut worktree_options = WorktreeAddOptions::new();
    worktree_options.reference(Some(&branch_reference));
    let _linked_worktree = git
        .worktree(
            "photon-transport-panel",
            &linked_path,
            Some(&worktree_options),
        )
        .required("create linked journal worktree");

    crate::workspace_init::initialize(&linked_path, "linked-journal-linked")
        .required("initialize linked journal shared workspace");
    let shared_meta = WorkspacePaths::from_repo_root(root).meta_path();
    let local_metadata_dir = linked_path.join(".sd");
    fs::create_dir_all(&local_metadata_dir).required("create linked legacy metadata directory");
    fs::copy(shared_meta, local_metadata_dir.join("meta.json"))
        .required("copy shared metadata to linked legacy marker");

    let status = render_at(&linked_path, ["status"]);
    if status.exit_code != SUCCESS_EXIT_CODE {
        return Err(std::io::Error::other(format!(
            "status command setup failure: {}",
            status.stdout
        )))
        .required("linked status command succeeds");
    }

    let authoritative_journal = WorkspacePaths::from_repo_root(root).journal_dir();
    let journal = crate::journal::read_records(&authoritative_journal, isize::MAX);
    if let Some(error) = journal.io_error {
        return Err(std::io::Error::other(format!(
            "authoritative fixture journal read failed: {error}"
        )))
        .required("read authoritative linked journal");
    }
    let observed = journal.records.iter().find_map(|record| match record {
        JournalRecord::Begin {
            command,
            worktree,
            sd_version,
            ..
        } if command == "status" => Some((command.clone(), worktree.clone(), sd_version.clone())),
        _ => None,
    });

    assert_eq!(
        observed,
        Some((
            "status".to_owned(),
            Some("photon-transport-panel".to_owned()),
            Some(env!("CARGO_PKG_VERSION").to_owned()),
        )),
        "linked commands must record shared workspace and worktree context"
    );
}

#[test]
fn runtime_journal_append_failures_are_surfaced_without_replacing_command_result() {
    use crate::workspace_paths::WorkspacePaths;

    let repository = TestRepository::new();
    let root = repository.path.as_path();
    crate::workspace_init::initialize(root, "journal-write-failure")
        .required("initialize journal failure repository");
    let journal_dir = WorkspacePaths::from_repo_root(root).journal_dir();
    fs::write(&journal_dir, b"fixture-owned invalid journal directory")
        .required("create fixture-owned invalid journal directory");

    let output = render_at(root, ["status"]);
    assert_eq!(
        output.exit_code, SUCCESS_EXIT_CODE,
        "journal append failures must not replace the successful command result: stdout={} stderr={}",
        output.stdout, output.stderr
    );
    let response: Value =
        serde_json::from_str(&output.stdout).required("parse retained status command result");
    assert_eq!(response["ok"], Value::Bool(true));
    let errors = response["journalWriteErrors"]
        .as_array()
        .required("surface journal append failures in the command output");
    assert_eq!(
        errors.len(),
        2,
        "both journal record writes must be reported"
    );
    assert!(errors[0]
        .as_str()
        .required("read Begin journal write error")
        .contains("Begin"));
    assert!(errors[1]
        .as_str()
        .required("read End journal write error")
        .contains("End"));
}

#[test]
fn shelf_save_and_delete_use_repo_shelves_lock_narrowly() {
    use crate::workspace_paths::WorkspacePaths;

    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_eq!(render_at(root, ["init"]).exit_code, SUCCESS_EXIT_CODE);
    fs::write(root.join("tracked.txt"), b"initial\n").required("seed tracked file");
    let context = super::workspace_context(root).required("resolve workspace context");
    context
        .store
        .open_file(
            "default",
            OpenedFile {
                workspace_path: "tracked.txt".to_owned(),
                depot_path: "//depot/tracked.txt".to_owned(),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: String::new(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open added file");

    let paths = WorkspacePaths::from_repo_root(root);
    let fast = crate::locks::LockOptions::default()
        .with_max_retries(0)
        .with_retry_backoff(1.0, std::time::Duration::ZERO, std::time::Duration::ZERO);

    // Holding RepoShelves must block shelf save.
    let mut shelves_guard = crate::locks::acquire_resource(
        &crate::locks::LockResource::repo_shelves(paths.root()),
        fast.clone(),
    )
    .required("hold repo shelves lock");
    let save_err = run_shelf_save_with_lock_options(&[], root, fast.clone())
        .required_err("shelf save must contend on repo shelves lock");
    assert!(matches!(save_err, CliCommandError::Failed(_)));
    shelves_guard
        .release()
        .required("release repo shelves lock");

    // Save succeeds once RepoShelves is free.
    let saved = run_shelf_save_with_lock_options(&[], root, fast.clone())
        .required("shelf save should succeed");
    let shelf_id = saved[0]["id"]
        .as_str()
        .required("saved shelf id")
        .to_owned();

    // Holding RepoShelves must block shelf delete.
    let mut shelves_guard = crate::locks::acquire_resource(
        &crate::locks::LockResource::repo_shelves(paths.root()),
        fast.clone(),
    )
    .required("hold repo shelves lock before delete");
    let delete_err =
        run_shelf_delete_with_lock_options(std::slice::from_ref(&shelf_id), root, fast.clone())
            .required_err("shelf delete must contend on repo shelves lock");
    assert!(matches!(delete_err, CliCommandError::Failed(_)));
    shelves_guard
        .release()
        .required("release repo shelves lock");

    // Holding an unrelated worktree lock must NOT block shelf delete.
    let context = super::workspace_context(root).required("resolve workspace context");
    let mut wt_guard = crate::locks::acquire_resource(
        &crate::locks::LockResource::worktree(paths.root(), &context.worktree),
        fast.clone(),
    )
    .required("hold worktree lock");
    let deleted = run_shelf_delete_with_lock_options(&[shelf_id], root, fast)
        .required("shelf delete must not require worktree lock");
    assert_eq!(deleted[0]["deleted"], Value::Bool(true));
    wt_guard.release().required("release worktree lock");
}

#[test]
fn forced_move_pending_failure_preserves_overwritten_bytes_and_recovery_snapshot() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    fs::write(root.join("src.txt"), "source-bytes\n").required("write src");
    fs::write(root.join("dst.txt"), "precious-destination-bytes\n").required("write dst");
    let git_repo = Repository::open(root).required("open test repo");
    let parent = git_repo
        .head()
        .required("read HEAD")
        .peel_to_commit()
        .required("peel HEAD");
    let mut index = git_repo.index().required("read index");
    index.add_path(Path::new("src.txt")).required("stage src");
    index.add_path(Path::new("dst.txt")).required("stage dst");
    let tree_id = index.write_tree().required("write tree");
    index.write().required("persist index");
    let tree = git_repo.find_tree(tree_id).required("find tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
    git_repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "seed move files",
            &tree,
            &[&parent],
        )
        .required("commit seed");
    crate::workspace_init::initialize(root, "seed").required("init soda");

    let args = vec!["-f".to_owned(), "src.txt".to_owned(), "dst.txt".to_owned()];
    let error = run_move_with_pending_applier(
        &args,
        root,
        Some("forced-move-pending-fail"),
        |_context, _plan, _parsed, _timestamp| {
            Err(crate::move_ops::MoveError::Failed(
                "injected pending failure".to_owned(),
            ))
        },
    )
    .required_err("forced move must fail when pending update fails");
    assert!(
        matches!(error, CliCommandError::Failed(_)),
        "unexpected error variant: {error:?}"
    );

    // Overwritten destination bytes and source file must both survive intact,
    // and the before-snapshot must never have been destroyed on pending failure.
    assert_eq!(
        fs::read_to_string(root.join("dst.txt")).required("read dst after rollback"),
        "precious-destination-bytes\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("src.txt")).required("read src after rollback"),
        "source-bytes\n"
    );
    let leftovers: Vec<_> = fs::read_dir(root)
        .required("list repo root")
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".sd-move-backup-")
        })
        .collect();
    assert!(
        leftovers.is_empty(),
        "rollback must not leave backup temp files behind: {leftovers:?}"
    );
}

#[test]
fn forced_move_failed_rollback_preserves_before_snapshot_on_disk() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    fs::write(root.join("src.txt"), "source-bytes\n").required("write src");
    fs::write(root.join("dst.txt"), "precious-destination-bytes\n").required("write dst");
    let git_repo = Repository::open(root).required("open test repo");
    let parent = git_repo
        .head()
        .required("read HEAD")
        .peel_to_commit()
        .required("peel HEAD");
    let mut index = git_repo.index().required("read index");
    index.add_path(Path::new("src.txt")).required("stage src");
    index.add_path(Path::new("dst.txt")).required("stage dst");
    let tree_id = index.write_tree().required("write tree");
    index.write().required("persist index");
    let tree = git_repo.find_tree(tree_id).required("find tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
    git_repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "seed move files",
            &tree,
            &[&parent],
        )
        .required("commit seed");
    crate::workspace_init::initialize(root, "seed").required("init soda");

    let args = vec!["-f".to_owned(), "src.txt".to_owned(), "dst.txt".to_owned()];
    let error = run_move_with_pending_applier(
        &args,
        root,
        Some("forced-move-rollback-fail"),
        |context, _plan, _parsed, _timestamp| {
            // Obstruct the original source path with a non-empty directory so rollback
            // cannot rename dst.txt back onto src.txt.
            let blocker = context.repo_root.join("src.txt");
            fs::create_dir_all(blocker.join("nested")).required("create rollback blocker");
            fs::write(blocker.join("nested").join("lock.txt"), b"x")
                .required("populate rollback blocker");
            Err(crate::move_ops::MoveError::Failed(
                "injected pending failure".to_owned(),
            ))
        },
    )
    .required_err("forced move must fail when pending update and rollback fail");
    let message = match error {
        CliCommandError::Failed(msg) => msg,
        other => panic!("expected Failed error, got {other:?}"),
    };
    assert!(
        message.contains("recovery snapshot preserved at '"),
        "error must report preserved recovery snapshot: {message}"
    );
    let snapshot_path = message
        .split("recovery snapshot preserved at '")
        .nth(1)
        .and_then(|tail| tail.strip_suffix('\''))
        .required("extract snapshot path from error");
    assert!(
        Path::new(snapshot_path).exists(),
        "before-snapshot must remain on disk at '{snapshot_path}'"
    );
}

#[test]
fn preprocess_public_args_preserves_global_config_flag_after_subcommand_or_end_of_options() {
    let args = ["diff", "--", "-g", "profile.home=foo"]
        .map(str::to_owned)
        .to_vec();
    let (remaining, cli_config) = preprocess_public_args_inner(&args).required("preprocess args");
    assert_eq!(
        cli_config,
        crate::config::CliConfigOverrides::default(),
        "-g after command or `--` must not be parsed as a global config override"
    );
    assert_eq!(remaining, args);

    let config_get = ["config", "get", "pack.client", "-s"]
        .map(str::to_owned)
        .to_vec();
    let (remaining_get, cli_config_get) =
        preprocess_public_args_inner(&config_get).required("preprocess config get -s");
    assert_eq!(cli_config_get, crate::config::CliConfigOverrides::default());
    assert_eq!(remaining_get, config_get);
}

#[test]
fn every_schema_catalog_command_and_sidequest_review_dispatch() {
    let schema: Value = serde_json::from_str(include_str!("../../schema_catalog.json"))
        .required("parse schema_catalog.json");
    let commands = schema["commands"].as_array().required("schema commands");
    for entry in commands {
        let path: Vec<String> = entry["path"]
            .as_array()
            .required("command path")
            .iter()
            .map(|part| part.as_str().required("path token").to_owned())
            .collect();
        assert!(
            super::is_public_dispatch_command(&path[0]),
            "schema command `{}` must be recognized by public dispatch",
            path.join(" ")
        );
        // Verify command_contract does not reject the advertised path as an unknown subcommand.
        if let Err(error) = crate::command_contract::validate(&path) {
            assert!(
                !error.message.contains("unknown command"),
                "command_contract rejected schema path `{}` as unknown: {}",
                path.join(" "),
                error.message
            );
        }
    }

    // Verify `sd sidequest review <name>` dispatches cleanly (advertised in schema_catalog.json).
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let root =
        std::env::temp_dir().join(format!("soda-c1-sidequest-review-{}", uuid::Uuid::new_v4()));
    let home = root.join("home");
    let repo_dir = root.join("repo");
    fs::create_dir_all(&home).required("create home");
    fs::create_dir_all(&repo_dir).required("create repo");
    let _cleanup = Cleanup(root);

    let git_repo = Repository::init(&repo_dir).required("init repo");
    fs::write(repo_dir.join("a.txt"), "hello\n").required("write file");
    let mut index = git_repo.index().required("index");
    index.add_path(Path::new("a.txt")).required("add a.txt");
    let tree_id = index.write_tree().required("write tree");
    let tree = git_repo.find_tree(tree_id).required("find tree");
    let sig = Signature::now("Soda Test", "soda-test@example.invalid").required("sig");
    git_repo
        .commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
        .required("commit");
    crate::workspace_init::initialize(&repo_dir, "seed").required("init soda");

    let start_out = super::render_at(
        &repo_dir,
        vec![
            "-g".to_owned(),
            format!("profile.home={}", home.display()),
            "sidequest".to_owned(),
            "start".to_owned(),
            "review-target".to_owned(),
            "-s".to_owned(),
            "off".to_owned(),
        ],
    );
    assert_eq!(
        start_out.exit_code, 0,
        "start sidequest failed: {}",
        start_out.stdout
    );

    let review_out = super::render_at(
        &repo_dir,
        vec![
            "-g".to_owned(),
            format!("profile.home={}", home.display()),
            "sidequest".to_owned(),
            "review".to_owned(),
            "review-target".to_owned(),
        ],
    );
    assert_eq!(
        review_out.exit_code, 0,
        "sidequest review must dispatch and succeed, got: {}",
        review_out.stdout
    );
    let parsed: Value = serde_json::from_str(&review_out.stdout).required("parse review JSON");
    assert_eq!(parsed["ok"], Value::Bool(true));
    assert_eq!(
        parsed["data"][0]["status"],
        Value::String("active".to_owned())
    );
    assert_eq!(
        parsed["data"][0]["name"],
        Value::String("review-target".to_owned())
    );
    assert_eq!(
        parsed["data"][0]["reviewCommands"],
        serde_json::json!([
            "sd diff -s review-target",
            "sd vdiff -s review-target",
            "sd tdiff -s review-target"
        ])
    );
}

#[test]
fn render_at_rejects_removed_home_long_flag() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let scoped_home = root.join("isolated-home");
    fs::create_dir_all(&scoped_home).required("create isolated home");

    let output = render_at(
        root,
        vec![
            "--home".to_owned(),
            scoped_home.to_string_lossy().into_owned(),
            "status".to_owned(),
        ],
    );
    assert_eq!(output.exit_code, INVALID_INPUT_EXIT_CODE);
    assert!(
        output.stdout.contains("public flag --home is not allowed"),
        "expected --home rejection, got: {}",
        output.stdout
    );
}

#[test]
fn render_at_global_config_profile_home_isolates_without_global_leak() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let scoped_home = root.join("isolated-home");
    fs::create_dir_all(&scoped_home).required("create isolated home");
    let before = crate::config::explicit_home_dir();

    let output = render_at(
        root,
        vec![
            "-g".to_owned(),
            format!("profile.home={}", scoped_home.display()),
            "config".to_owned(),
            "path".to_owned(),
            "-p".to_owned(),
        ],
    );
    assert_eq!(output.exit_code, SUCCESS_EXIT_CODE, "{}", output.stdout);
    let parsed: Value = serde_json::from_str(&output.stdout).required("parse config path JSON");
    let expected_path = scoped_home.join(".sd").join("config.json");
    assert_eq!(
        parsed["data"][0]["path"].as_str(),
        Some(expected_path.to_string_lossy().as_ref())
    );
    assert_eq!(
        crate::config::explicit_home_dir(),
        before,
        "in-process render_at -g profile.home must not leak into process-global explicit_home_dir"
    );
}

#[test]
fn render_at_global_config_overrides_keys_and_coexists_with_subcommand_origin_flag() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let scoped_home = root.join("isolated-home");
    fs::create_dir_all(&scoped_home).required("create isolated home");

    let output = render_at(
        root,
        vec![
            "-g".to_owned(),
            format!("profile.home={}", scoped_home.display()),
            "-g".to_owned(),
            "user.name=First".to_owned(),
            "-g".to_owned(),
            "user.name=Ada Lovelace".to_owned(),
            "config".to_owned(),
            "get".to_owned(),
            "user.name".to_owned(),
            "-s".to_owned(),
        ],
    );
    assert_eq!(output.exit_code, SUCCESS_EXIT_CODE, "{}", output.stdout);
    let parsed: Value = serde_json::from_str(&output.stdout).required("parse config get JSON");
    assert_eq!(
        parsed["data"][0]["value"],
        Value::String("Ada Lovelace".to_owned())
    );
    assert_eq!(parsed["data"][0]["scope"], Value::String("cli".to_owned()));
    assert_eq!(
        parsed["data"][0]["sourceType"],
        Value::String("cli".to_owned())
    );

    let ephemeral = render_at(
        root,
        vec![
            "-g".to_owned(),
            format!("profile.home={}", scoped_home.display()),
            "-g".to_owned(),
            "pack.client=EPHEMERAL-CLIENT".to_owned(),
            "config".to_owned(),
            "get".to_owned(),
            "pack.client".to_owned(),
            "-s".to_owned(),
        ],
    );
    assert_eq!(
        ephemeral.exit_code, SUCCESS_EXIT_CODE,
        "{}",
        ephemeral.stdout
    );
    let ephemeral_parsed: Value =
        serde_json::from_str(&ephemeral.stdout).required("parse ephemeral config get JSON");
    assert_eq!(
        ephemeral_parsed["data"][0]["value"],
        Value::String("EPHEMERAL-CLIENT".to_owned())
    );
    assert_eq!(
        ephemeral_parsed["data"][0]["scope"],
        Value::String("cli".to_owned())
    );

    let after = render_at(
        root,
        vec![
            "-g".to_owned(),
            format!("profile.home={}", scoped_home.display()),
            "config".to_owned(),
            "get".to_owned(),
            "pack.client".to_owned(),
            "-s".to_owned(),
        ],
    );
    assert_eq!(after.exit_code, SUCCESS_EXIT_CODE, "{}", after.stdout);
    let after_parsed: Value =
        serde_json::from_str(&after.stdout).required("parse post-call config get JSON");
    assert_eq!(
        after_parsed["data"][0]["value"],
        Value::String("SODA-CLIENT".to_owned())
    );
    assert_eq!(
        after_parsed["data"][0]["scope"],
        Value::String("default".to_owned())
    );
}

#[test]
fn render_at_global_config_rejects_policy_locks_and_malformed_overrides() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();

    for lock_pair in [
        "push.blocked=false",
        "push.blocked=true",
        "commit.blocked=false",
        "commit.blocked=true",
    ] {
        let output = render_at(root, ["-g", lock_pair, "status"]);
        assert_eq!(
            output.exit_code, INVALID_INPUT_EXIT_CODE,
            "policy lock {lock_pair} must be rejected: {}",
            output.stdout
        );
        assert!(
            output.stdout.contains("policy lock"),
            "expected policy lock error for {lock_pair}, got: {}",
            output.stdout
        );
    }

    let profile_only_pair = "update.sourceRoot=/tmp/soda";
    let output = render_at(root, ["-g", profile_only_pair, "status"]);
    assert_eq!(
        output.exit_code, INVALID_INPUT_EXIT_CODE,
        "profile-only key {profile_only_pair} must be rejected: {}",
        output.stdout
    );
    assert!(
        output.stdout.contains("profile-only"),
        "expected profile-only error for {profile_only_pair}, got: {}",
        output.stdout
    );

    for bad_args in [
        vec!["-g"],
        vec!["-g", "user.name", "status"],
        vec!["-g", "=Alice", "status"],
        vec!["-g", "unknown.key=1", "status"],
        vec!["-g", "sidequest.enabled=maybe", "status"],
        vec!["-g", "profile.home=", "status"],
    ] {
        let output = render_at(root, bad_args.clone());
        assert_eq!(
            output.exit_code, INVALID_INPUT_EXIT_CODE,
            "malformed -g args {bad_args:?} must be rejected: {}",
            output.stdout
        );
    }
}

#[test]
fn submit_returns_committed_subject_for_multiline_and_named_changelists() {
    let repository = TestRepository::with_submit_identity();
    let root = repository.path.as_path();
    crate::workspace_init::initialize(root, "submit-subject-test")
        .required("initialize submit subject workspace");

    fs::write(root.join("note.txt"), "v1\n").required("write note.txt");
    let submit_out = render_at(
        root,
        [
            "submit",
            "-d",
            "Add submit subject\n\n## Problem\n- Missing title",
        ],
    );
    assert_eq!(
        submit_out.exit_code, SUCCESS_EXIT_CODE,
        "{}",
        submit_out.stdout
    );
    let submit_json: Value =
        serde_json::from_str(&submit_out.stdout).required("parse multiline submit output");
    assert_eq!(submit_json["data"][0]["subject"], "Add submit subject");

    let history_out = render_at(root, ["history", "-m", "1"]);
    assert_eq!(
        history_out.exit_code, SUCCESS_EXIT_CODE,
        "{}",
        history_out.stdout
    );
    let history_json: Value =
        serde_json::from_str(&history_out.stdout).required("parse history output");
    assert_eq!(
        submit_json["data"][0]["subject"],
        history_json["data"]["submitted"][0]["description"]
    );

    let change_out = render_at(root, ["change", "named-cl"]);
    assert_eq!(
        change_out.exit_code, SUCCESS_EXIT_CODE,
        "{}",
        change_out.stdout
    );
    fs::write(root.join("note.txt"), "v2\n").required("update note.txt");
    let assign_out = render_at(root, ["assign", "-c", "named-cl", "note.txt"]);
    assert_eq!(
        assign_out.exit_code, SUCCESS_EXIT_CODE,
        "{}",
        assign_out.stdout
    );
    let reword_out = render_at(
        root,
        [
            "reword",
            "-c",
            "named-cl",
            "-d",
            "Named CL title\n\nBody text",
        ],
    );
    assert_eq!(
        reword_out.exit_code, SUCCESS_EXIT_CODE,
        "{}",
        reword_out.stdout
    );

    let named_submit_out = render_at(root, ["submit", "-c", "named-cl"]);
    assert_eq!(
        named_submit_out.exit_code, SUCCESS_EXIT_CODE,
        "{}",
        named_submit_out.stdout
    );
    let named_submit_json: Value =
        serde_json::from_str(&named_submit_out.stdout).required("parse named submit output");
    assert_eq!(named_submit_json["data"][0]["subject"], "Named CL title");
}

#[test]
fn public_flag_error_includes_command_usage_from_schema_catalog() {
    let history_err = render(["history", "--limit", "1"]);
    assert_eq!(history_err.exit_code, INVALID_INPUT_EXIT_CODE);
    let history_json: Value =
        serde_json::from_str(&history_err.stdout).required("parse history flag error");
    assert_eq!(
        history_json["hint"],
        "Matrix v5: no --name and no multi-character -word public flags. Usage: sd history [-m <count>] [-u] [-t] [-x] [-r <rev|none>] [-l] [-b <branch>] [-B] [-T <file|->] [-0] [paths]."
    );
    assert_eq!(history_json["schema"], "sd schema history");

    let global_err = render(["--help"]);
    assert_eq!(global_err.exit_code, INVALID_INPUT_EXIT_CODE);
    let global_json: Value =
        serde_json::from_str(&global_err.stdout).required("parse top-level flag error");
    assert_eq!(
        global_json["hint"],
        "Matrix v5: no --name and no multi-character -word public flags. Usage: sd [-g <key>=<value>] [-h] [-V] [-z] <command>."
    );
    assert_eq!(global_json["schema"], "sd schema sd");

    let subcmd_err = render(["stream", "compact", "--dry-run"]);
    assert_eq!(subcmd_err.exit_code, INVALID_INPUT_EXIT_CODE);
    let subcmd_json: Value =
        serde_json::from_str(&subcmd_err.stdout).required("parse subcommand flag error");
    assert_eq!(
        subcmd_json["hint"],
        "Matrix v5: no --name and no multi-character -word public flags. Usage: sd stream compact [-n] [-d <text>] [-r <rev>] [-t <bytes>] [-f]."
    );
    assert_eq!(subcmd_json["schema"], "sd schema stream compact");

    let unknown_err = render(["nonexistent", "--limit", "1"]);
    assert_eq!(unknown_err.exit_code, INVALID_INPUT_EXIT_CODE);
    let unknown_json: Value =
        serde_json::from_str(&unknown_err.stdout).required("parse unknown command flag error");
    assert_eq!(
        unknown_json["hint"],
        "Matrix v5: no --name and no multi-character -word public flags."
    );
    assert_eq!(unknown_json["schema"], "sd schema nonexistent");
}

fn run_config_error(repo_root: &Path, args: &[&str]) -> CliOutput {
    let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    run_config_command(&args, repo_root, Instant::now())
}

fn parse_config_error(output: CliOutput) -> Value {
    assert_eq!(
        output.exit_code, INVALID_INPUT_EXIT_CODE,
        "config command output: {}",
        output.stdout
    );

    let mut value: Value =
        serde_json::from_str(&output.stdout).required("config command output must be JSON");
    assert!(
        value["timingMs"].is_number(),
        "timingMs must be numeric: {value}"
    );
    value
        .as_object_mut()
        .required("config command output must be an object")
        .remove("timingMs");
    value
}

#[test]
fn config_get_usage_envelope_matches_typescript() {
    let repository = TestRepository::new();
    let repository_root = repository.path.clone();
    let output = run_config_error(repository_root.as_path(), &["get"]);
    drop(repository);
    let actual = parse_config_error(output);

    assert_eq!(
        actual,
        json!({
            "ok": false,
            "command": "config",
            "schemaVersion": 2,
            "error": "Usage: config get <key> [-p|-e] [-s]",
        }),
        "config get usage envelope must match TypeScript"
    );
}

#[test]
fn repo_defaults_profile_list_usage_envelope_matches_typescript() {
    let repository = TestRepository::new();
    let repository_root = repository.path.clone();
    let output = run_config_error(repository_root.as_path(), &["repo-defaults", "-p"]);
    drop(repository);
    let actual = parse_config_error(output);

    assert_eq!(
        actual,
        json!({
            "ok": false,
            "command": "config",
            "schemaVersion": 2,
            "error": "Usage: config repo-defaults list -p",
        }),
        "repo-defaults list usage envelope must match TypeScript"
    );
}

#[test]
fn repo_defaults_scope_envelope_matches_typescript() {
    let repository = TestRepository::new();
    let repository_root = repository.path.clone();
    let output = run_config_error(repository_root.as_path(), &["repo-defaults", "list"]);
    drop(repository);
    let actual = parse_config_error(output);

    assert_eq!(
        actual,
        json!({
            "ok": false,
            "command": "config",
            "schemaVersion": 2,
            "error": "soda: repo defaults are stored in profile config.",
            "hint": "Use -p with `sd config repo-defaults`.",
        }),
        "repo-defaults profile-scope envelope must match TypeScript"
    );
}
