#[cfg(windows)]
use super::part4::legacy_case_submit_repository;
use super::*;

#[cfg(windows)]
#[test]
fn submit_preserves_legacy_case_paths() {
    let repository = legacy_case_submit_repository();
    let root = repository.path.as_path();
    let output = render_at(root, ["submit", "-d", "Submit canonical paths"]);
    let result = assert_success(&output, "submit");
    let commit = Oid::from_str(
        result["data"][0]["commit"]
            .as_str()
            .required("read canonical submit commit"),
    )
    .required("parse canonical submit commit");
    let git = Repository::open(root).required("open canonical submitted repository");
    assert_eq!(
        submitted_paths(&git, commit),
        vec!["Cargo.lock", "Cargo.toml", "README.md"]
    );
    let tree = git
        .find_commit(commit)
        .required("read canonical submitted commit")
        .tree()
        .required("read canonical submitted tree");
    for (path, bytes) in [
        ("Cargo.lock", b"lock\n".as_slice()),
        ("Cargo.toml", b"manifest\n".as_slice()),
        ("README.md", b"edited\n".as_slice()),
    ] {
        let blob = tree
            .get_path(Path::new(path))
            .required("find canonical submitted path")
            .to_object(&git)
            .required("read canonical submitted object")
            .peel_to_blob()
            .required("read canonical submitted blob");
        assert_eq!(blob.content(), bytes);
    }
    let status = json_output(&render_at(root, ["status"]));
    assert_eq!(status["data"]["summary"]["clean"], true, "{status}");
}

#[cfg(windows)]
#[test]
fn submit_preserves_legacy_case_index_on_refusal() {
    let repository = legacy_case_submit_repository();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open canonical staged repository");
    fs::write(root.join("README.md"), b"staged\n").required("write staged canonical bytes");
    let mut index = git.index().required("read canonical staging index");
    index
        .add_path(Path::new("README.md"))
        .required("stage canonical bytes");
    index.write().required("persist canonical staging index");
    fs::write(root.join("README.md"), b"working\n").required("write separate working bytes");
    let before = index
        .iter()
        .map(|entry| (entry.path, entry.id))
        .collect::<Vec<_>>();
    let output = render_at(root, ["submit", "-d", "Reject staged canonical path"]);
    let mut after_index = git.index().required("read index after canonical refusal");
    after_index
        .read(true)
        .required("reload index after canonical refusal");
    let after = after_index
        .iter()
        .map(|entry| (entry.path, entry.id))
        .collect::<Vec<_>>();
    assert_eq!(
        (
            output.exit_code,
            json_output(&output)["error"].clone(),
            after
        ),
        (
            COMMAND_ERROR_EXIT_CODE,
            json!("soda: //depot/readme.md - has staged changes in the git index."),
            before,
        )
    );
}

#[test]
fn submit_rejects_opened_staged_index_changes_without_mutation() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open staged submit repository");
    let mut config = git.config().required("open staged submit config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure staged submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure staged submit author email");
    fs::write(root.join("src/main.rs"), b"staged\n").required("write staged submit file");
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open staged submit workspace");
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
        .required("open staged submit file");
    let mut index = git.index().required("read staged submit index");
    index
        .add_path(Path::new("src/main.rs"))
        .required("stage opened submit file");
    index.write().required("write staged submit index");

    let pending_before =
        fs::read(context.store.pending_path()).required("read pending before staged refusal");
    let head_before = git
        .head()
        .required("read HEAD before staged refusal")
        .target()
        .required("HEAD before staged refusal has an object id");
    let output = render_at(root, ["submit", "-d", "Staged edit"]);
    assert_failed(&output, "submit");
    assert_eq!(
        json_output(&output)["error"],
        "soda: //depot/src/main.rs - has staged changes in the git index."
    );
    assert_eq!(
        json_output(&output)["hint"],
        "Inspect staged content before changing the index; sd doctor fix preserves staged changes. Soda submits changelists, not Git staging."
    );
    assert_eq!(
        fs::read(context.store.pending_path()).required("read pending after staged refusal"),
        pending_before
    );
    assert_eq!(
        git.head()
            .required("read HEAD after staged refusal")
            .target()
            .required("HEAD after staged refusal has an object id"),
        head_before
    );
}

#[test]
fn submit_allows_unrelated_staged_index_changes() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open unrelated staged submit repository");
    let mut config = git.config().required("open unrelated staged submit config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure unrelated staged submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure unrelated staged submit author email");
    fs::write(root.join("src/main.rs"), b"submitted\n")
        .required("write unrelated staged submit file");
    fs::write(root.join("src/unrelated.rs"), b"unrelated\n")
        .required("write unrelated staged path");
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open unrelated staged submit workspace");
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
        .required("open unrelated staged submit file");
    let mut index = git.index().required("read unrelated staged submit index");
    index
        .add_path(Path::new("src/unrelated.rs"))
        .required("stage unrelated path");
    index
        .write()
        .required("write unrelated staged submit index");

    let result = assert_success(
        &render_at(root, ["submit", "-d", "Submit with unrelated staged path"]),
        "submit",
    );
    let commit_id = result["data"][0]["commit"]
        .as_str()
        .required("unrelated staged submit output contains commit id");
    let commit_id =
        git2::Oid::from_str(commit_id).required("parse unrelated staged submit commit id");
    assert_eq!(submitted_paths(&git, commit_id), vec!["src/main.rs"]);
    let tree = git
        .find_commit(commit_id)
        .required("find unrelated staged submit commit")
        .tree()
        .required("read unrelated staged submit tree");
    assert!(tree.get_path(Path::new("src/main.rs")).is_ok());
    assert!(tree.get_path(Path::new("src/unrelated.rs")).is_err());
    assert!(git
        .index()
        .required("read index after unrelated staged submit")
        .get_path(Path::new("src/unrelated.rs"), 0)
        .is_some());
}

#[test]
fn submit_deletes_tracked_files_and_clears_pending_state() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open delete submit repository");
    let mut config = git.config().required("open delete submit config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure delete submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure delete submit author email");
    let before = git
        .head()
        .required("read delete submit HEAD")
        .target()
        .required("delete submit HEAD has an object id");

    assert_success(&render_at(root, ["change", "feature"]), "change");
    assert!(root.join("src/main.rs").exists());
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open delete submit workspace");
    context
        .store
        .open_file(
            "feature",
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "delete".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "1".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open delete submit file");

    let result = assert_success(
        &render_at(
            root,
            ["submit", "-c", "feature", "-d", "Delete tracked file"],
        ),
        "submit",
    );
    let commit_id = result["data"][0]["commit"]
        .as_str()
        .required("delete submit output contains commit id");
    let commit_id = git2::Oid::from_str(commit_id).required("parse delete submit commit id");
    assert_eq!(result["data"][0]["submittedChange"], commit_id.to_string());
    assert_eq!(submitted_paths(&git, commit_id), vec!["src/main.rs"]);

    let head = git
        .head()
        .required("read delete submit updated HEAD")
        .target()
        .required("updated delete submit HEAD has an object id");
    assert_eq!(head, commit_id);
    assert_ne!(head, before);
    let commit = git
        .find_commit(commit_id)
        .required("find delete submitted commit");
    assert_eq!(
        commit.parent_id(0).required("read delete submitted parent"),
        before
    );
    assert_eq!(
        commit.message().required("read delete submitted message"),
        "Delete tracked file"
    );
    assert!(commit
        .tree()
        .required("read delete submitted tree")
        .get_path(Path::new("src/main.rs"))
        .is_err());

    let persisted = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen delete submit workspace")
        .store
        .read("verify")
        .required("read delete submit pending state");
    assert!(!persisted.changelists.contains_key("feature"));
    assert!(persisted.changelists["default"].files.is_empty());
    assert!(!root.join("src/main.rs").exists());
}

#[test]
fn quality_submit_uses_discovered_root() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open discovered-root submit repository");
    let mut config = git.config().required("open discovered-root submit config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure discovered-root submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure discovered-root submit author email");

    assert_success(&render_at(root, ["change", "feature"]), "change");
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open discovered-root submit workspace");
    context
        .store
        .open_file(
            "feature",
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "delete".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "1".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open discovered-root submit file");

    let nested_dir = root.join("src/src");
    fs::create_dir_all(&nested_dir).required("create discovered-root nested directory");
    let sentinel = nested_dir.join("main.rs");
    fs::write(&sentinel, b"unrelated sentinel").required("write discovered-root sentinel");

    let invocation_dir = root.join("src");
    let result = assert_success(
        &render_at(
            &invocation_dir,
            [
                "submit",
                "-c",
                "feature",
                "-d",
                "Delete tracked file from subdirectory",
            ],
        ),
        "submit",
    );
    let commit_id = result["data"][0]["commit"]
        .as_str()
        .required("discovered-root submit output contains commit id");
    let commit_id =
        git2::Oid::from_str(commit_id).required("parse discovered-root submit commit id");
    assert_eq!(submitted_paths(&git, commit_id), vec!["src/main.rs"]);
    assert!(!root.join("src/main.rs").exists());
    assert_eq!(
        fs::read(&sentinel).required("read discovered-root sentinel"),
        b"unrelated sentinel"
    );
}

#[test]
fn submit_rejects_invalid_pending_state_without_mutation() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open submit refusal repository");
    let mut config = git
        .config()
        .required("open submit refusal repository config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure submit refusal author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure submit refusal author email");
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open submit workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
            OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "integrate".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "1".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open unsupported submit file");
    let pending_before =
        fs::read(context.store.pending_path()).required("read pending before refusal");
    let head_before = git
        .head()
        .required("read HEAD before refusal")
        .target()
        .required("HEAD before refusal has an object id");

    let unsupported = render_at(root, ["submit", "-d", "Unsupported edit"]);
    assert_failed(&unsupported, "submit");
    assert_eq!(
        json_output(&unsupported)["error"],
        "soda: submit does not support action 'integrate' for src/main.rs"
    );
    assert_eq!(
        fs::read(context.store.pending_path()).required("read pending after refusal"),
        pending_before
    );
    assert_eq!(
        git.head()
            .required("read HEAD after refusal")
            .target()
            .required("HEAD after refusal has an object id"),
        head_before
    );

    assert_success(&render_at(root, ["change", "empty"]), "change");
    let empty = render_at(root, ["submit", "-c", "empty"]);
    assert_failed(&empty, "submit");
    assert_eq!(
        json_output(&empty)["error"],
        "soda: changelist empty has no files to submit"
    );

    let unknown = render_at(root, ["submit", "-c", "missing"]);
    assert_failed(&unknown, "submit");
    assert_eq!(
        json_output(&unknown)["error"],
        "soda: changelist 'missing' does not exist"
    );
}

#[test]
fn submit_auto_discovers_default_files() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open auto submit repository");
    let mut config = git.config().required("open auto submit repository config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure auto submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure auto submit author email");
    fs::write(root.join("src/auto-submit.txt"), b"auto submit\n")
        .required("write auto-discovered submit file");
    crate::workspace_init::cli_workspace(root, "seed").required("open auto submit workspace");

    let submitted = render_at(
        root,
        ["submit", "-d", "Submit auto-discovered default files"],
    );

    assert_success(&submitted, "submit");
    assert_eq!(
        git.head()
            .required("read auto submit HEAD")
            .peel_to_tree()
            .required("read auto submit tree")
            .get_path(Path::new("src/auto-submit.txt"))
            .required("find auto-submitted file")
            .to_object(&git)
            .required("read auto-submitted object")
            .peel_to_blob()
            .required("read auto-submitted blob")
            .content(),
        b"auto submit\n"
    );
}

#[test]
fn submit_auto_discovers_renames_as_delete_and_add() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open auto rename submit repository");
    let mut config = git
        .config()
        .required("open auto rename submit repository config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure auto rename submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure auto rename submit author email");
    fs::rename(root.join("src/main.rs"), root.join("src/renamed.rs"))
        .required("rename auto-submitted file");
    crate::workspace_init::cli_workspace(root, "seed")
        .required("open auto rename submit workspace");

    let submitted = render_at(root, ["submit", "-d", "Submit auto-discovered rename"]);

    assert_success(&submitted, "submit");
    let tree = git
        .head()
        .required("read auto rename submit HEAD")
        .peel_to_tree()
        .required("read auto rename submit tree");
    assert!(tree.get_path(Path::new("src/main.rs")).is_err());
    assert_eq!(
        tree.get_path(Path::new("src/renamed.rs"))
            .required("find auto-submitted renamed file")
            .to_object(&git)
            .required("read auto-submitted renamed object")
            .peel_to_blob()
            .required("read auto-submitted renamed blob")
            .content(),
        b"a\nb\nc\n"
    );
}

#[test]
fn submit_requires_default_description_repository_metadata_and_attached_head() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open submit description repository");
    let mut config = git
        .config()
        .required("open submit description repository config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure submit description author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure submit description author email");
    let added_path = root.join("src/default-added.txt");
    fs::write(&added_path, b"default submit\n").required("write default submit file");
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open submit workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
            OpenedFile {
                workspace_path: "src/default-added.txt".to_owned(),
                depot_path: "//depot/src/default-added.txt".to_owned(),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "0".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open default submit file");
    let pending_before =
        fs::read(context.store.pending_path()).required("read pending before description refusal");

    let missing_description = render_at(root, ["submit"]);
    assert_failed(&missing_description, "submit");
    assert_eq!(
        json_output(&missing_description)["error"],
        "soda: submitting the default changelist requires a real description"
    );
    assert_eq!(
        fs::read(context.store.pending_path()).required("read pending after description refusal"),
        pending_before
    );

    let repository_without_metadata = TestRepository::new();
    let missing_root = repository_without_metadata.path.as_path();
    let missing_git = Repository::open(missing_root).required("open missing identity repository");
    let mut missing_config = missing_git
        .config()
        .required("open missing identity config");
    // A local blank value masks inherited identity without changing global configuration.
    missing_config
        .set_str("user.name", "")
        .required("mask inherited submit author name");
    missing_config
        .set_str("user.email", "")
        .required("mask inherited submit author email");
    let missing_path = missing_root.join("src/missing-metadata.txt");
    fs::write(&missing_path, b"missing metadata\n").required("write missing metadata file");
    assert_success(&render_at(missing_root, ["change", "feature"]), "change");
    let missing_context = crate::workspace_init::cli_workspace(missing_root, "seed")
        .required("open missing metadata workspace");
    missing_context
        .store
        .open_file(
            "feature",
            OpenedFile {
                workspace_path: "src/missing-metadata.txt".to_owned(),
                depot_path: "//depot/src/missing-metadata.txt".to_owned(),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "0".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open missing metadata file");
    let missing_home = std::env::temp_dir().join(format!(
        "soda-missing-identity-home-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&missing_home).required("create missing identity home");
    let missing_metadata = crate::render_at_with_home(
        missing_root,
        &missing_home,
        ["submit", "-c", "feature", "-d", "Missing metadata"],
    );
    assert_failed(&missing_metadata, "submit");
    assert_eq!(
        json_output(&missing_metadata)["error"],
        "soda: repository user.name is not configured"
    );
    missing_config
        .set_str("user.name", "Submit Author")
        .required("configure name for missing email guard");
    let missing_email = crate::render_at_with_home(
        missing_root,
        &missing_home,
        ["submit", "-c", "feature", "-d", "Missing email"],
    );
    assert_failed(&missing_email, "submit");
    assert_eq!(
        json_output(&missing_email)["error"],
        "soda: repository user.email is not configured"
    );
    let _ = fs::remove_dir_all(&missing_home);

    let detached_repository = TestRepository::new();
    let detached_root = detached_repository.path.as_path();
    let detached_git = Repository::open(detached_root).required("open detached submit repository");
    let mut detached_config = detached_git
        .config()
        .required("open detached submit config");
    detached_config
        .set_str("user.name", "Submit Author")
        .required("configure detached submit author name");
    detached_config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure detached submit author email");
    let detached_path = detached_root.join("src/detached.txt");
    fs::write(&detached_path, b"detached submit\n").required("write detached submit file");
    assert_success(&render_at(detached_root, ["change", "feature"]), "change");
    let detached_context = crate::workspace_init::cli_workspace(detached_root, "seed")
        .required("open detached submit workspace");
    detached_context
        .store
        .open_file(
            "feature",
            OpenedFile {
                workspace_path: "src/detached.txt".to_owned(),
                depot_path: "//depot/src/detached.txt".to_owned(),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "0".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open detached submit file");
    let detached_head = detached_git
        .head()
        .required("read detached submit HEAD")
        .target()
        .required("detached submit HEAD has an object id");
    detached_git
        .set_head_detached(detached_head)
        .required("detach submit test HEAD");
    let detached = render_at(
        detached_root,
        ["submit", "-c", "feature", "-d", "Detached submit"],
    );
    assert_failed(&detached, "submit");
    assert_eq!(
        json_output(&detached)["error"],
        "soda: cannot submit on detached HEAD"
    );
}

#[test]
fn submit_on_active_named_stream_advances_its_head_and_preserves_other_work() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open named-stream submit repository");
    let mut config = git.config().required("open named-stream submit config");
    config
        .set_str("user.name", "Submit Author")
        .required("configure named-stream submit author name");
    config
        .set_str("user.email", "submit-author@example.invalid")
        .required("configure named-stream submit author email");

    assert_success(
        &render_at(root, ["stream", "create", "feature-x"]),
        "stream",
    );
    assert_success(&render_at(root, ["change", "submitted"]), "change");
    assert_success(&render_at(root, ["change", "pending"]), "change");

    let submitted_path = root.join("src/submitted.txt");
    fs::write(&submitted_path, b"submitted\n").required("write named-stream submit file");
    let pending_path = root.join("src/pending.txt");
    fs::write(&pending_path, b"pending\n").required("write unrelated pending file");
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open named-stream submit workspace");
    context
        .store
        .open_file(
            "submitted",
            OpenedFile {
                workspace_path: "src/submitted.txt".to_owned(),
                depot_path: "//depot/src/submitted.txt".to_owned(),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "0".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open named-stream submit file");
    context
        .store
        .open_file(
            "pending",
            OpenedFile {
                workspace_path: "src/pending.txt".to_owned(),
                depot_path: "//depot/src/pending.txt".to_owned(),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "0".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            },
            "seed",
        )
        .required("open unrelated pending file");

    let output = render_at(
        root,
        ["submit", "-c", "submitted", "-d", "Named stream submit"],
    );
    assert_eq!(output.exit_code, SUCCESS_EXIT_CODE, "{}", output.stdout);
    let result = json_output(&output);
    assert_eq!(result["ok"], true);
    let commit_id = Oid::from_str(
        result["data"][0]["commit"]
            .as_str()
            .required("read named-stream submitted commit"),
    )
    .required("parse named-stream submitted commit");

    let git = Repository::open(root).required("reopen named-stream submit repository");
    let head = git.head().required("read named-stream submit HEAD");
    assert!(!head.is_branch(), "named-stream HEAD must stay detached");
    assert_eq!(head.target(), Some(commit_id));
    let stream_ref = git
        .find_reference("refs/sd/streams/feature-x")
        .required("read named-stream reference");
    assert_eq!(stream_ref.target(), Some(commit_id));

    let paths = crate::workspace_paths::WorkspacePaths::new(context.store.workspace_root());
    let stream_state: Value =
        serde_json::from_slice(&fs::read(paths.streams_path()).required("read named-stream state"))
            .required("parse named-stream state");
    assert_eq!(
        stream_state["streams"]["feature-x"]["tip"],
        commit_id.to_string()
    );
    assert_eq!(submitted_paths(&git, commit_id), vec!["src/submitted.txt"]);
    assert_eq!(
        fs::read(&pending_path).required("read unrelated pending file"),
        b"pending\n"
    );
    let pending = context
        .store
        .read("after submit")
        .required("read pending state after named-stream submit");
    assert_eq!(
        pending.changelists["pending"].files[0].workspace_path,
        "src/pending.txt"
    );
}

#[test]
fn revert_deletes_added_file_and_leaves_workspace_clean() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    assert_success(&render_at(root, ["change", "feature"]), "change");
    let added_path = root.join("src/added.txt");
    fs::write(&added_path, b"new file\n").required("write added file");

    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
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
        .required("open added file");

    let result = assert_success(&render_at(root, ["revert", "src/added.txt"]), "revert");
    assert_eq!(
        result["data"],
        json!([{
            "path": "src/added.txt",
            "action": "reverted",
            "cl": "feature",
            "was": "add",
        }])
    );
    assert_eq!(
        fs::read(&added_path)
            .expect_err("reverted addition must be absent")
            .kind(),
        io::ErrorKind::NotFound
    );
    let status = assert_success(&render_at(root, ["status"]), "status");
    assert_eq!(status["data"]["summary"]["clean"], true);
    assert_eq!(status["data"]["summary"]["added"], 0);
    assert_eq!(status["data"]["summary"]["opened"], 0);
}

#[test]
fn undo_noop_settle_revert_does_not_record_history() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open no-op workspace");

    let result = assert_success(&render_at(root, ["revert", "-a"]), "revert");

    assert_eq!(result["data"], json!([]));
    let history =
        read_history(context.store.undo_history_path()).required("read no-op undo history");
    assert!(history.undo.is_empty());
    assert!(history.redo.is_empty());
}

#[test]
fn revert_opened_files_records_undo_history_and_clears_redo() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let added_path = root.join("src/added.txt");
    fs::write(&added_path, b"new file\n").required("write undo revert file");

    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open undo revert workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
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
        .required("open undo revert file");

    let retained_stash = context.store.undo_snapshot_root().join("redo-stash");
    fs::create_dir_all(&retained_stash).required("create retained redo stash");
    write_history(
        context.store.undo_history_path(),
        &UndoHistory {
            extra: BTreeMap::new(),
            version: UNDO_VERSION,
            undo: Vec::new(),
            redo: vec![UndoOperation {
                extra: BTreeMap::new(),
                event_id: "redo-event".to_owned(),
                command: "edit".to_owned(),
                argv: vec!["src/added.txt".to_owned()],
                worktree: context.worktree.clone(),
                status: UndoStatus::Ok,
                recorded_at: "before-revert".to_owned(),
                before: UndoSnapshotRef {
                    file: context
                        .store
                        .undo_snapshot_root()
                        .join("redo-before")
                        .to_string_lossy()
                        .into_owned(),
                    rel: "snapshot".to_owned(),
                    state_hash: "redo-before".to_owned(),
                },
                after: UndoSnapshotRef {
                    file: context
                        .store
                        .undo_snapshot_root()
                        .join("redo-after")
                        .to_string_lossy()
                        .into_owned(),
                    rel: "snapshot".to_owned(),
                    state_hash: "redo-after".to_owned(),
                },
                worktree_extra: None,
                stash: Some(UndoSnapshotRef {
                    file: retained_stash.to_string_lossy().into_owned(),
                    rel: "snapshot".to_owned(),
                    state_hash: "redo-stash".to_owned(),
                }),
            }],
            stashes: None,
        },
    )
    .required("write redo history fixture");

    let result = assert_success(&render_at(root, ["revert", "src/added.txt"]), "revert");
    assert_eq!(
        result["data"],
        json!([{
            "path": "src/added.txt",
            "action": "reverted",
            "cl": DEFAULT_CHANGELIST,
            "was": "add",
        }])
    );
    let history =
        read_history(context.store.undo_history_path()).required("read revert undo history");
    assert_eq!(history.redo, Vec::new());
    assert_eq!(history.undo.len(), 1);
    assert_eq!(history.undo[0].command, "revert");
    assert_eq!(
        history
            .stashes
            .as_ref()
            .required("read retained redo stash")[0]
            .event_id,
        "redo-event"
    );
    assert!(retained_stash.exists());
    assert_eq!(
        fs::read(&added_path)
            .expect_err("reverted undo addition must be absent")
            .kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn targeted_opened_revert_scopes_undo_payload_and_preserves_unrelated_drift() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open scoped revert repository");
    fs::write(root.join(".git/info/exclude"), b".sd/\n")
        .required("ignore soda workspace in scoped revert test");
    commit_child(&git, root, "src/other.rs", b"other base\n");
    let head = git
        .head()
        .required("read scoped revert HEAD")
        .target()
        .required("scoped revert HEAD has a target");
    let have_rev = git
        .find_commit(head)
        .required("find scoped revert HEAD")
        .tree()
        .required("read scoped revert tree")
        .get_path(Path::new("src/main.rs"))
        .required("read scoped revert main entry")
        .id()
        .to_string();
    fs::write(root.join("src/main.rs"), b"changed main\n").required("write scoped main edit");

    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open scoped revert workspace");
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
        .required("open scoped main edit");
    fs::write(root.join("src/other.rs"), b"raw other before\n")
        .required("write unrelated raw edit");

    assert_success(&render_at(root, ["revert", "src/main.rs"]), "revert");
    let history_path = context.store.undo_history_path();
    let history = read_history(&history_path).required("read scoped revert history");
    let operation = history.undo.last().required("scoped revert history entry");
    let before_manifest =
        read_snapshot_manifest(Path::new(&operation.before.file)).required("read scoped before");
    let after_manifest =
        read_snapshot_manifest(Path::new(&operation.after.file)).required("read scoped after");
    assert_eq!(
        before_manifest
            .worktree_files
            .iter()
            .map(|reference| reference.rel.clone())
            .collect::<Vec<_>>(),
        vec!["worktree/src/main.rs"]
    );
    assert_eq!(
        after_manifest
            .worktree_files
            .iter()
            .map(|reference| reference.rel.clone())
            .collect::<Vec<_>>(),
        vec!["worktree/src/main.rs"]
    );
    assert_eq!(operation.worktree_extra, Some(json!(["src/main.rs"])));

    fs::write(root.join("src/other.rs"), b"raw other after revert\n")
        .required("write unrelated drift after revert");
    let event_id = operation.event_id.clone();
    assert_success(&render_at(root, ["undo", event_id.as_str()]), "undo");
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read restored main"),
        b"changed main\n"
    );
    assert_eq!(
        fs::read(root.join("src/other.rs")).required("read preserved unrelated drift"),
        b"raw other after revert\n"
    );

    let redo_id = read_history(&history_path)
        .required("read scoped redo history")
        .redo
        .last()
        .required("scoped redo history entry")
        .event_id
        .clone();
    assert_success(&render_at(root, ["redo", redo_id.as_str()]), "redo");
    assert_eq!(
        fs::read(root.join("src/other.rs")).required("read preserved redo drift"),
        b"raw other after revert\n"
    );
}

#[test]
fn undo_redo_revert_command_round_trip() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open undo redo repository");
    let mut config = git.config().required("open undo redo config");
    config
        .set_str("core.autocrlf", "false")
        .required("configure undo redo autocrlf");
    fs::write(root.join(".git/info/exclude"), b".sd/\n")
        .required("ignore soda workspace in undo redo test");
    let added_path = root.join("src/added.txt");
    fs::write(&added_path, b"added file\n").required("write undo redo file");

    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open undo redo revert workspace");
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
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
        .required("open undo redo revert file");

    assert_success(&render_at(root, ["revert", "src/added.txt"]), "revert");
    let history_path = context.store.undo_history_path();
    let event_id = read_history(&history_path)
        .required("read undo redo event")
        .undo
        .last()
        .required("undo redo event exists")
        .event_id
        .clone();
    let pending_path = context.store.pending_path();
    let pending_after_revert = fs::read(&pending_path).required("read pending after revert");
    assert_eq!(
        fs::read(&added_path)
            .expect_err("reverted round-trip addition must be absent")
            .kind(),
        io::ErrorKind::NotFound
    );
    fs::write(&added_path, b"addition drift\n").required("write scoped undo redo drift");
    fs::write(root.join("src/main.rs"), b"drift\n").required("write undo redo drift");
    let pending_before_preview =
        fs::read(&pending_path).required("read pending before undo preview");
    let history_before_preview =
        fs::read(&history_path).required("read history before undo preview");
    let redo_before_preview = read_history(&history_path)
        .required("read redo before undo preview")
        .redo;

    let preview = assert_success(&render_at(root, ["undo", event_id.as_str(), "-n"]), "undo");
    assert_eq!(preview["data"]["eventId"], event_id);
    assert_eq!(preview["data"]["dryRun"], true);
    assert_eq!(preview["data"]["stashedWorkspaceChanges"], Value::Null);
    assert_eq!(preview["data"]["wouldStashWorkspaceChanges"], true);
    assert_eq!(
        fs::read(&pending_path).required("read pending after undo preview"),
        pending_before_preview
    );
    assert_eq!(
        fs::read(&history_path).required("read history after undo preview"),
        history_before_preview
    );
    assert_eq!(
        read_history(&history_path)
            .required("read redo after undo preview")
            .redo,
        redo_before_preview
    );
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read drift after undo preview"),
        b"drift\n"
    );
    assert_eq!(
        fs::read(&added_path).required("read scoped drift after undo preview"),
        b"addition drift\n"
    );

    let mut history_with_non_top =
        read_history(&history_path).required("read history for non-top undo");
    let mut synthetic_top = history_with_non_top
        .undo
        .last()
        .required("read undo operation for non-top undo")
        .clone();
    synthetic_top.event_id = "synthetic-top".to_owned();
    history_with_non_top.undo.push(synthetic_top);
    write_history(&history_path, &history_with_non_top).required("write non-top undo history");
    let non_top = assert_failed(&render_at(root, ["undo", event_id.as_str()]), "undo");
    assert!(non_top["error"]
        .as_str()
        .required("read non-top undo error")
        .contains("does not match"));
    history_with_non_top.undo.pop();
    write_history(&history_path, &history_with_non_top)
        .required("restore undo history after non-top refusal");

    let undo = assert_success(&render_at(root, ["undo", event_id.as_str()]), "undo");
    assert_eq!(undo["data"]["eventId"], event_id);
    assert_eq!(undo["data"]["dryRun"], false);
    assert_eq!(undo["data"]["stashedWorkspaceChanges"], "snapshot");
    assert_eq!(undo["data"]["wouldStashWorkspaceChanges"], false);
    assert_eq!(undo["data"]["redoneBy"], "sd redo");
    assert_eq!(
        fs::read(&added_path).required("read original addition after undo"),
        b"added file\n"
    );
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read main after undo"),
        b"drift\n"
    );
    assert_ne!(
        fs::read(&pending_path).required("read pending after undo"),
        pending_after_revert
    );

    let redo = assert_success(&render_at(root, ["redo", event_id.as_str()]), "redo");
    assert_eq!(redo["data"]["eventId"], event_id);
    assert_eq!(redo["data"]["dryRun"], false);
    assert_eq!(redo["data"]["restoredWorkspaceChanges"], "snapshot");
    assert_eq!(redo["data"]["wouldStashWorkspaceChanges"], false);
    assert_eq!(redo["data"]["undoneBy"], "sd undo");
    assert_eq!(
        fs::read(&added_path).required("read restored addition drift after redo"),
        b"addition drift\n"
    );
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read main after redo"),
        b"drift\n"
    );
    assert_eq!(
        fs::read(&pending_path).required("read pending after redo"),
        pending_after_revert
    );
    let final_history = read_history(&history_path).required("read final undo redo history");
    assert!(final_history.redo.is_empty());
    assert_eq!(
        final_history
            .undo
            .last()
            .required("read final undo operation")
            .event_id,
        event_id
    );
}

#[test]
fn submit_uses_soda_config_identity_across_profile_workspace_and_cli_scopes() {
    struct TempHome(PathBuf);
    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open submitted identity repository");
    let mut git_config = git.config().required("open submit identity git config");
    git_config
        .set_str("user.name", "")
        .required("mask inherited submit author name");
    git_config
        .set_str("user.email", "")
        .required("mask inherited submit author email");
    let home = TempHome(std::env::temp_dir().join(format!(
        "soda-submit-identity-home-{}",
        uuid::Uuid::new_v4()
    )));
    fs::create_dir_all(&home.0).required("create isolated home directory");
    crate::workspace_init::cli_workspace(root, "seed").required("open submit identity workspace");

    let target_path = root.join("src/identity.txt");
    fs::write(&target_path, b"v1\n").required("write initial identity test file");

    let missing_both = crate::render_at_with_home(
        root,
        &home.0,
        ["submit", "-d", "Missing configured identity"],
    );
    assert_failed(&missing_both, "submit");
    assert_eq!(
        json_output(&missing_both)["error"],
        "soda: repository user.name is not configured"
    );

    git_config
        .set_str("user.name", "Git Author")
        .required("set git fallback author name");
    git_config
        .set_str("user.email", "git@example.invalid")
        .required("set git fallback author email");
    let git_submit = assert_success(
        &crate::render_at_with_home(root, &home.0, ["submit", "-d", "Git fallback submit"]),
        "submit",
    );
    let git_oid = Oid::from_str(
        git_submit["data"][0]["commit"]
            .as_str()
            .required("read git fallback submit commit"),
    )
    .required("parse git fallback submit commit");
    let git_commit = git
        .find_commit(git_oid)
        .required("find git fallback submit commit");
    assert_eq!(
        git_commit
            .author()
            .name()
            .required("read git fallback author name"),
        "Git Author"
    );
    assert_eq!(
        git_commit
            .author()
            .email()
            .required("read git fallback author email"),
        "git@example.invalid"
    );

    let head_ref = git.head().required("read identity test HEAD");
    let head_branch = head_ref
        .shorthand()
        .required("read identity test HEAD branch name")
        .to_owned();
    let onbranch_include = root.join(".git").join("onbranch-identity.gitconfig");
    fs::write(
        &onbranch_include,
        "[user]\n\tname = Branch Git Author\n\temail = branch-git@example.invalid\n",
    )
    .required("write onbranch identity include");
    let local_git_config_path = root.join(".git").join("config");
    let original_local_git_config =
        fs::read_to_string(&local_git_config_path).required("read local git config");
    let mut local_git_config = original_local_git_config.clone();
    local_git_config.push_str(&format!(
        "\n[includeIf \"onbranch:{head_branch}\"]\n\tpath = onbranch-identity.gitconfig\n"
    ));
    fs::write(&local_git_config_path, local_git_config)
        .required("append onbranch include to local git config");
    fs::write(&target_path, b"v1a\n").required("write onbranch git fallback test file");
    let onbranch_submit = assert_success(
        &crate::render_at_with_home(
            root,
            &home.0,
            ["submit", "-d", "Onbranch git fallback submit"],
        ),
        "submit",
    );
    let onbranch_oid = Oid::from_str(
        onbranch_submit["data"][0]["commit"]
            .as_str()
            .required("read onbranch submit commit"),
    )
    .required("parse onbranch submit commit");
    let onbranch_commit = git
        .find_commit(onbranch_oid)
        .required("find onbranch submit commit");
    assert_eq!(
        onbranch_commit
            .author()
            .name()
            .required("read onbranch author name"),
        "Branch Git Author"
    );
    assert_eq!(
        onbranch_commit
            .author()
            .email()
            .required("read onbranch author email"),
        "branch-git@example.invalid"
    );
    fs::write(&local_git_config_path, &original_local_git_config)
        .required("restore local git config after onbranch check");

    fs::write(&target_path, b"v1b\n").required("write mixed identity test file");
    assert_success(
        &crate::render_at_with_home(
            root,
            &home.0,
            ["config", "set", "user.name", "Profile Author", "-p"],
        ),
        "config",
    );
    let mixed_submit = assert_success(
        &crate::render_at_with_home(root, &home.0, ["submit", "-d", "Mixed soda and git submit"]),
        "submit",
    );
    let mixed_oid = Oid::from_str(
        mixed_submit["data"][0]["commit"]
            .as_str()
            .required("read mixed submit commit"),
    )
    .required("parse mixed submit commit");
    let mixed_commit = git
        .find_commit(mixed_oid)
        .required("find mixed submit commit");
    assert_eq!(
        mixed_commit
            .author()
            .name()
            .required("read mixed author name"),
        "Profile Author"
    );
    assert_eq!(
        mixed_commit
            .author()
            .email()
            .required("read mixed author email"),
        "git@example.invalid"
    );

    fs::write(&target_path, b"v1c\n").required("write missing email test file");
    git_config
        .set_str("user.email", "")
        .required("mask git fallback author email");
    let missing_email = crate::render_at_with_home(
        root,
        &home.0,
        ["submit", "-d", "Missing email after profile user.name"],
    );
    assert_failed(&missing_email, "submit");
    assert_eq!(
        json_output(&missing_email)["error"],
        "soda: repository user.email is not configured"
    );

    assert_success(
        &crate::render_at_with_home(
            root,
            &home.0,
            [
                "config",
                "set",
                "user.email",
                "profile@example.invalid",
                "-p",
            ],
        ),
        "config",
    );
    let profile_submit = assert_success(
        &crate::render_at_with_home(root, &home.0, ["submit", "-d", "Profile identity submit"]),
        "submit",
    );
    let profile_oid = Oid::from_str(
        profile_submit["data"][0]["commit"]
            .as_str()
            .required("read profile submit commit"),
    )
    .required("parse profile submit commit");
    let profile_commit = git
        .find_commit(profile_oid)
        .required("find profile submit commit");
    assert_eq!(
        profile_commit
            .author()
            .name()
            .required("read profile author name"),
        "Profile Author"
    );
    assert_eq!(
        profile_commit
            .author()
            .email()
            .required("read profile author email"),
        "profile@example.invalid"
    );
    assert_eq!(
        profile_commit
            .committer()
            .name()
            .required("read profile committer name"),
        "Profile Author"
    );
    assert_eq!(
        profile_commit
            .committer()
            .email()
            .required("read profile committer email"),
        "profile@example.invalid"
    );

    fs::write(&target_path, b"v2\n").required("write workspace identity test file");
    assert_success(
        &crate::render_at_with_home(
            root,
            &home.0,
            ["config", "set", "user.name", "Workspace Author"],
        ),
        "config",
    );
    assert_success(
        &crate::render_at_with_home(
            root,
            &home.0,
            ["config", "set", "user.email", "workspace@example.invalid"],
        ),
        "config",
    );
    let workspace_submit = assert_success(
        &crate::render_at_with_home(root, &home.0, ["submit", "-d", "Workspace identity submit"]),
        "submit",
    );
    let workspace_oid = Oid::from_str(
        workspace_submit["data"][0]["commit"]
            .as_str()
            .required("read workspace submit commit"),
    )
    .required("parse workspace submit commit");
    let workspace_commit = git
        .find_commit(workspace_oid)
        .required("find workspace submit commit");
    assert_eq!(
        workspace_commit
            .author()
            .name()
            .required("read workspace author name"),
        "Workspace Author"
    );
    assert_eq!(
        workspace_commit
            .author()
            .email()
            .required("read workspace author email"),
        "workspace@example.invalid"
    );
    assert_eq!(
        workspace_commit
            .committer()
            .name()
            .required("read workspace committer name"),
        "Workspace Author"
    );
    assert_eq!(
        workspace_commit
            .committer()
            .email()
            .required("read workspace committer email"),
        "workspace@example.invalid"
    );

    fs::write(&target_path, b"v3\n").required("write cli override identity test file");
    let cli_submit = assert_success(
        &crate::render_at_with_home(
            root,
            &home.0,
            [
                "-g",
                "user.name=Cli Author",
                "-g",
                "user.email=cli@example.invalid",
                "submit",
                "-d",
                "CLI override identity submit",
            ],
        ),
        "submit",
    );
    let cli_oid = Oid::from_str(
        cli_submit["data"][0]["commit"]
            .as_str()
            .required("read cli override submit commit"),
    )
    .required("parse cli override submit commit");
    let cli_commit = git
        .find_commit(cli_oid)
        .required("find cli override submit commit");
    assert_eq!(
        cli_commit.author().name().required("read cli author name"),
        "Cli Author"
    );
    assert_eq!(
        cli_commit
            .author()
            .email()
            .required("read cli author email"),
        "cli@example.invalid"
    );
    assert_eq!(
        cli_commit
            .committer()
            .name()
            .required("read cli committer name"),
        "Cli Author"
    );
    assert_eq!(
        cli_commit
            .committer()
            .email()
            .required("read cli committer email"),
        "cli@example.invalid"
    );
}
