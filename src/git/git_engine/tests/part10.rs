use super::*;

#[test]
fn sparse_checkout_set_cone_deduplicates_paths_in_order() {
    let (test_repository, repository) = sparse_test_repository("sparse-order");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .sparse_checkout_init_cone()
        .required("initialize cone sparse checkout");
    discovered
        .sparse_checkout_set_cone(&["zeta", "src", "src", "alpha"])
        .required("set ordered cone sparse checkout");

    assert_eq!(
        fs::read_to_string(repository.path().join("info").join("sparse-checkout"))
            .required("read ordered sparse checkout patterns"),
        "/*\n!/*/\n/alpha/\n/src/\n/zeta/\n"
    );
}

#[test]
fn sparse_checkout_set_cone_rejects_invalid_paths_before_mutation() {
    let (test_repository, repository) = sparse_test_repository("sparse-invalid");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    discovered
        .sparse_checkout_init_cone()
        .required("initialize cone sparse checkout");
    let sparse_checkout_path = repository.path().join("info").join("sparse-checkout");
    fs::write(&sparse_checkout_path, "sentinel\n").required("write sparse checkout sentinel");
    let before_head = discovered.info().head.clone();
    let before_index = discovered
        .list_index_entries()
        .required("list index before invalid sparse checkout");
    let before_sparse_checkout =
        fs::read_to_string(&sparse_checkout_path).required("read sparse checkout sentinel");
    let invalid_paths = [
        Vec::<&str>::new(),
        vec![""],
        vec!["src/../child"],
        vec!["src//child"],
        vec!["/src"],
        vec!["src\\child"],
        vec!["."],
        vec![".."],
        vec!["bad\0path"],
    ];

    for paths in invalid_paths {
        let error = discovered
            .sparse_checkout_set_cone(&paths)
            .required_err("invalid sparse checkout path must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Index(details) if details.code == "InvalidPath"
        ));
        assert_eq!(
            fs::read_to_string(&sparse_checkout_path)
                .required("read sparse checkout after rejected path"),
            before_sparse_checkout
        );
    }
    assert_eq!(discovered.info().head, before_head);
    assert_eq!(
        discovered
            .list_index_entries()
            .required("list index after invalid sparse checkout"),
        before_index
    );
}

#[test]
fn index_listing_preserves_conflict_stages_in_path_order() {
    let (test_repository, repository) = committed_test_repository("index-listing-conflict");
    commit_file(&repository, "conflict.txt", "base");
    let mut index = repository.index().required("read conflict index");
    let ancestor_entry = index
        .get_path(Path::new("conflict.txt"), 0)
        .required("read conflict base entry");
    let ours_entry = index
        .get_path(Path::new("conflict.txt"), 0)
        .required("read conflict ours entry");
    let theirs_entry = index
        .get_path(Path::new("conflict.txt"), 0)
        .required("read conflict theirs entry");
    index
        .remove_path(Path::new("conflict.txt"))
        .required("remove conflict stage-zero entry");

    let mut ancestor = ancestor_entry;
    ancestor.id = repository
        .blob(b"ancestor")
        .required("create ancestor conflict blob");
    ancestor.flags = (ancestor.flags & !0x3000) | (1 << 12);
    let mut ours = ours_entry;
    ours.id = repository
        .blob(b"ours")
        .required("create ours conflict blob");
    ours.flags = (ours.flags & !0x3000) | (2 << 12);
    let mut theirs = theirs_entry;
    theirs.id = repository
        .blob(b"theirs")
        .required("create theirs conflict blob");
    theirs.flags = (theirs.flags & !0x3000) | (3 << 12);
    index.add(&theirs).required("add theirs conflict entry");
    index.add(&ancestor).required("add ancestor conflict entry");
    index.add(&ours).required("add ours conflict entry");
    index.write().required("write conflict index");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let entries = discovered
        .list_index_entries()
        .required("list conflict index entries");

    assert_eq!(
        entries
            .iter()
            .map(|entry| (entry.path.as_str(), entry.stage))
            .collect::<Vec<_>>(),
        vec![
            ("conflict.txt", 1),
            ("conflict.txt", 2),
            ("conflict.txt", 3),
        ]
    );
    assert_eq!(entries[0].oid, ancestor.id);
    assert_eq!(entries[1].oid, ours.id);
    assert_eq!(entries[2].oid, theirs.id);
    drop(repository);
}

#[test]
fn index_listing_returns_empty_for_an_empty_index() {
    let test_repository = TestRepository::new("index-listing-empty");
    Repository::init(test_repository.path()).required("initialize empty repository");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert!(discovered
        .list_index_entries()
        .required("list empty index")
        .is_empty());
}

#[test]
fn index_listing_rejects_non_utf8_paths() {
    let (test_repository, repository) = committed_test_repository("index-listing-path");
    commit_file(&repository, "valid.txt", "valid");
    let mut index = repository.index().required("read non-UTF-8 index");
    let mut entry = index
        .get_path(Path::new("valid.txt"), 0)
        .required("read valid index entry");
    entry.path = vec![0xff];
    index
        .remove_path(Path::new("valid.txt"))
        .required("remove valid index entry");
    index.add(&entry).required("add non-UTF-8 index entry");
    index.write().required("write non-UTF-8 index");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let error = discovered
        .list_index_entries()
        .required_err("non-UTF-8 index path must fail");

    assert!(matches!(error, GitRepositoryError::NonUtf8Path));
    drop(repository);
}

#[test]
fn worktree_bytes_reads_exact_bytes_returns_none_for_missing_and_rejects_invalid_paths() {
    let (test_repository, repository) = committed_test_repository("worktree-bytes");
    let worktree = repository
        .workdir()
        .required("test repository has a worktree")
        .to_path_buf();
    fs::create_dir_all(worktree.join("nested")).required("create nested worktree directory");
    let expected = b"stored bytes\0exact".to_vec();
    fs::write(worktree.join("nested/raw.bin"), &expected).required("write raw worktree bytes");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .read_worktree_bytes(Path::new("nested/raw.bin"))
            .required("read present worktree bytes"),
        Some(expected)
    );
    assert_eq!(
        discovered
            .read_worktree_bytes(Path::new("missing.bin"))
            .required("read missing worktree bytes"),
        None
    );

    for path in [
        PathBuf::from("../outside.bin"),
        worktree.join("absolute.bin"),
        PathBuf::from("invalid\0.bin"),
    ] {
        let error = discovered
            .read_worktree_bytes(path)
            .required_err("invalid worktree bytes path must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Index(details) if details.code == "InvalidPath"
        ));
    }
    drop(repository);
}

#[test]
fn merge_commits_does_not_delete_a_directory_whose_tree_changed() {
    let (test_repository, repository) = committed_test_repository("merge-directory-tree");
    let worktree = repository
        .workdir()
        .required("test repository has a worktree")
        .to_path_buf();
    fs::create_dir_all(worktree.join(".github")).required("create nested git directory");
    commit_file(&repository, ".github/keep.txt", "base\n");
    commit_file(&repository, "note.txt", "base\n");
    let base = repository
        .head()
        .required("read base HEAD")
        .peel_to_commit()
        .required("find base commit")
        .id();
    repository
        .branch(
            "incoming",
            &repository
                .head()
                .required("read branch HEAD")
                .peel_to_commit()
                .required("find branch commit"),
            false,
        )
        .required("create incoming branch");
    commit_file(&repository, ".github/keep.txt", "ours\n");
    let ours = repository
        .head()
        .required("read ours HEAD")
        .peel_to_commit()
        .required("find ours commit")
        .id();
    repository
        .set_head("refs/heads/incoming")
        .required("switch to incoming");
    repository
        .checkout_head(Some(CheckoutBuilder::default().force()))
        .required("checkout incoming");
    commit_file(&repository, "note.txt", "theirs\n");
    let theirs = repository
        .head()
        .required("read theirs HEAD")
        .peel_to_commit()
        .required("find theirs commit")
        .id();
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let result = discovered
        .merge_commits(base, ours, theirs)
        .required("merge commits with a changed directory tree");

    assert!(
        result.writes.iter().all(|write| write.path != ".github"),
        "a changed directory tree must not become a delete write"
    );
    assert!(result.touched_paths.iter().all(|path| path != ".github"));
    assert!(result.writes.iter().any(|write| {
        write.path == ".github/keep.txt" && write.bytes.as_deref() == Some(b"ours\n")
    }));
    assert!(result
        .writes
        .iter()
        .any(|write| write.path == "note.txt" && write.bytes.as_deref() == Some(b"theirs\n")));
    drop(repository);
}

#[test]
fn merge_commits_preserves_clean_deletion_with_other_conflict() {
    let (test_repository, repository) = committed_test_repository("merge-clean-deletion-conflict");
    commit_file(&repository, "clean.txt", "base clean\n");
    commit_file(&repository, "conflict.txt", "base conflict\n");
    let base = repository
        .head()
        .required("read clean-deletion merge base")
        .peel_to_commit()
        .required("find clean-deletion merge base")
        .id();
    repository
        .branch(
            "incoming",
            &repository
                .head()
                .required("read clean-deletion incoming HEAD")
                .peel_to_commit()
                .required("find clean-deletion incoming commit"),
            false,
        )
        .required("create clean-deletion incoming branch");

    fs::remove_file(
        repository
            .workdir()
            .required("clean-deletion test worktree")
            .join("clean.txt"),
    )
    .required("remove clean-deletion test file");
    let mut index = repository
        .index()
        .required("open clean-deletion ours index");
    index
        .remove_path(Path::new("clean.txt"))
        .required("stage clean-deletion ours remove");
    index.write().required("write clean-deletion ours index");
    commit_file(&repository, "conflict.txt", "ours conflict\n");
    let ours = repository
        .head()
        .required("read clean-deletion ours HEAD")
        .peel_to_commit()
        .required("find clean-deletion ours commit")
        .id();

    repository
        .set_head("refs/heads/incoming")
        .required("switch clean-deletion to incoming");
    repository
        .checkout_head(Some(CheckoutBuilder::default().force()))
        .required("checkout clean-deletion incoming");
    commit_file(&repository, "conflict.txt", "theirs conflict\n");
    let theirs = repository
        .head()
        .required("read clean-deletion theirs HEAD")
        .peel_to_commit()
        .required("find clean-deletion theirs commit")
        .id();
    let discovered = GitRepository::discover(test_repository.path())
        .required("discover clean-deletion merge repository");

    let result = discovered
        .merge_commits(base, ours, theirs)
        .required("merge clean deletion with conflict");
    let partial = repository
        .find_tree(result.partial_tree)
        .required("read clean-deletion partial tree");
    assert!(partial.get_path(Path::new("clean.txt")).is_err());
    assert!(result
        .conflicts
        .iter()
        .any(|conflict| conflict.path == "conflict.txt"));
    assert!(result
        .writes
        .iter()
        .any(|write| write.path == "clean.txt" && write.bytes.is_none() && write.mode.is_none()));
    drop(partial);
    drop(repository);
}

#[test]
fn progress_count_formats_percentage_and_handles_edge_cases() {
    assert_eq!(
        format_progress_count("Receiving objects", 42, 100, Some("1.5 MB".to_owned())),
        "Receiving objects 42/100 (42%, 1.5 MB)"
    );
    assert_eq!(
        format_progress_count("Resolving deltas", 0, 100, None),
        "Resolving deltas 0/100 (0%)"
    );
    assert_eq!(
        format_progress_count("Checking out files", 999, 1000, None),
        "Checking out files 999/1000 (99%)"
    );
    assert_eq!(
        format_progress_count("Checking out files", 1000, 1000, None),
        "Checking out files 1000/1000 (100%)"
    );
    assert_eq!(
        format_progress_count("Receiving objects", 0, 0, Some("0 B".to_owned())),
        "Receiving objects 0/0 (0 B)"
    );
    assert_eq!(
        format_progress_count("Resolving deltas", 120, 100, None),
        "Resolving deltas 120/100 (100%)"
    );
    assert_eq!(
        format_progress_count(
            "Receiving objects",
            5_595_000,
            11_190_000,
            Some("153.5 MB".to_owned()),
        ),
        "Receiving objects 5595000/11190000 (50%, 153.5 MB)"
    );
}

#[cfg(windows)]
#[test]
fn windows_clone_longpaths_config_enables_by_default_and_honors_explicit_false() {
    let default_repo = TestRepository::new("windows-longpaths-default");
    let repo = Repository::init(default_repo.path()).required("init default longpaths repo");
    configure_windows_longpaths_for_new_repository(&repo)
        .required("enable core.longpaths on default clone");
    let local = repo
        .config()
        .required("open default repo config")
        .open_level(git2::ConfigLevel::Local)
        .required("open default repo local config");
    assert!(local
        .get_bool("core.longpaths")
        .required("read enabled core.longpaths"));

    let opt_out_repo = TestRepository::new("windows-longpaths-opt-out");
    let repo = Repository::init(opt_out_repo.path()).required("init opt-out longpaths repo");
    repo.config()
        .required("open opt-out repo config")
        .open_level(git2::ConfigLevel::Local)
        .required("open opt-out repo local config")
        .set_bool("core.longpaths", false)
        .required("set explicit core.longpaths=false");
    configure_windows_longpaths_for_new_repository(&repo)
        .required("honor explicit core.longpaths=false");
    let local = repo
        .config()
        .required("reopen opt-out repo config")
        .open_level(git2::ConfigLevel::Local)
        .required("reopen opt-out repo local config");
    assert!(!local
        .get_bool("core.longpaths")
        .required("read opt-out core.longpaths"));
}

#[test]
fn clone_checkout_failure_reports_worktree_checkout_error() {
    let source_dir = TestRepository::new("clone-checkout-error-source");
    let source = Repository::init(source_dir.path()).required("init checkout-error source");
    let blob_id = source
        .blob(b"invalid checkout target\n")
        .required("write checkout-error blob");
    let mut raw_tree = b"100644 .git\0".to_vec();
    raw_tree.extend_from_slice(blob_id.as_bytes());
    let tree_id = source
        .odb()
        .required("open source odb")
        .write(git2::ObjectType::Tree, &raw_tree)
        .required("write raw tree with .git entry");
    let tree = source
        .find_tree(tree_id)
        .required("find raw checkout-error tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create checkout-error signature");
    source
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "commit path rejected during checkout",
            &tree,
            &[],
        )
        .required("commit checkout-error tree");
    source
        .set_head("refs/heads/main")
        .required("point source HEAD to main");

    let destination_parent = TestRepository::new("clone-checkout-error-dest");
    let destination = destination_parent.path().join("cloned");
    let source_url = source_dir
        .path()
        .to_str()
        .required("render source path for clone");
    let error = GitRepository::clone_repository(source_url, &destination)
        .err()
        .required("clone with rejected checkout path must fail");
    assert!(
        matches!(error, GitRepositoryError::Checkout(_)),
        "expected GitRepositoryError::Checkout, got: {error:?}"
    );
    let message = error.to_string();
    assert!(
        message.starts_with("could not check out worktree: "),
        "expected checkout error prefix, got: {message}"
    );
    assert!(
        message.contains(".git"),
        "expected checkout error to retain underlying path cause, got: {message}"
    );
}

#[test]
fn clone_failure_preserves_file_appearing_in_target_dir_during_clone() {
    let destination_parent = TestRepository::new("clone-concurrent-file-dest");
    let destination = destination_parent.path().join("target");
    std::fs::create_dir_all(&destination).required("create empty clone destination");
    let concurrent_file = destination.join("user-note.txt");
    let missing_source = destination_parent.path().join("does-not-exist");
    let source_url = missing_source
        .to_str()
        .required("render missing source path");

    let result = GitRepository::clone_repository_authenticated_with_options_and_hook(
        source_url,
        &destination,
        None,
        None,
        None,
        || {
            std::fs::write(&concurrent_file, b"keep my work\n")
                .required("simulate concurrent file written to target during clone");
        },
    );

    assert!(result.is_err(), "clone from missing source must fail");
    assert_eq!(
        std::fs::read(&concurrent_file)
            .required("file appearing in target dir during failed clone must survive"),
        b"keep my work\n"
    );
}

#[test]
fn clone_publish_preserves_file_appearing_in_target_dir_during_successful_clone() {
    let source_dir = TestRepository::new("clone-concurrent-publish-source");
    let source = Repository::init(source_dir.path()).required("init publish source");
    std::fs::write(source_dir.path().join("README.md"), b"hello\n").required("write source file");
    let mut index = source.index().required("open source index");
    index
        .add_path(Path::new("README.md"))
        .required("stage source file");
    index.write().required("write source index");
    let tree_id = index.write_tree().required("write source tree");
    let tree = source.find_tree(tree_id).required("find source tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create publish source signature");
    source
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "initial",
            &tree,
            &[],
        )
        .required("commit source tree");
    source
        .set_head("refs/heads/main")
        .required("point source HEAD");

    let destination_parent = TestRepository::new("clone-concurrent-publish-dest");
    let destination = destination_parent.path().join("target");
    std::fs::create_dir_all(&destination).required("create empty clone destination");
    let concurrent_file = destination.join("user-note.txt");
    let source_url = source_dir
        .path()
        .to_str()
        .required("render publish source path");

    let error = GitRepository::clone_repository_authenticated_with_options_and_hook(
        source_url,
        &destination,
        None,
        None,
        None,
        || {
            std::fs::write(&concurrent_file, b"keep concurrent file\n")
                .required("simulate concurrent file written before publish");
        },
    )
    .err()
    .required("publish into concurrently populated target dir must fail");
    assert!(
        matches!(error, GitRepositoryError::Remote(ref details) if details.code == "NonEmptyCloneDestination"),
        "expected NonEmptyCloneDestination, got: {error:?}"
    );
    assert_eq!(
        std::fs::read(&concurrent_file)
            .required("concurrent file must remain untouched on publish refusal"),
        b"keep concurrent file\n"
    );
    let leftover_staging = std::fs::read_dir(destination_parent.path())
        .required("read destination parent")
        .filter_map(Result::ok)
        .any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".sd-clone-staging-")
        });
    assert!(!leftover_staging, "staging directory must be cleaned up");
}

#[cfg(windows)]
#[test]
fn existing_windows_repo_without_longpaths_config_supports_long_paths_without_mutating_config() {
    let fixture = TestRepository::new("existing-windows-longpaths");
    let setup_repo =
        Repository::init(fixture.path()).required("init pre-existing long-path repository");
    let long_segments = [
        "tools",
        "industry_segment_alpha_0123456789abcdef",
        "classifier_segment_beta_0123456789abcdef",
        "pipeline_segment_gamma_0123456789abcdef",
        "feature_segment_delta_0123456789abcdef",
        "models_segment_epsilon_0123456789abcdef",
        "payload_segment_zeta_0123456789abcdef",
    ];
    let mut rel_path = PathBuf::new();
    for segment in long_segments {
        rel_path.push(segment);
    }
    rel_path.push("deep_existing_file.txt");
    let full_path = fixture.path().join(&rel_path);
    assert!(
        full_path.as_os_str().len() > 260,
        "fixture path must exceed Windows MAX_PATH (260), got {}",
        full_path.as_os_str().len()
    );
    let rel_git_path = rel_path.to_string_lossy().replace('\\', "/");

    // Commit the long-path file using a temporary local core.longpaths=true, then remove it
    // so the repository represents a pre-existing repo where core.longpaths is unset.
    {
        let mut local = setup_repo
            .config()
            .required("open setup config")
            .open_level(git2::ConfigLevel::Local)
            .required("open setup local config");
        local
            .set_bool("core.longpaths", true)
            .required("enable core.longpaths for fixture setup");
    }
    fs::create_dir_all(full_path.parent().required("long file parent"))
        .required("create long fixture directories");
    fs::write(&full_path, b"original long-path content\n").required("write long fixture file");
    let mut index = setup_repo.index().required("open setup index");
    index
        .add_path(Path::new(&rel_git_path))
        .required("stage long-path fixture");
    index.write().required("write setup index");
    let tree_id = index.write_tree().required("write setup tree");
    let tree = setup_repo.find_tree(tree_id).required("find setup tree");
    let signature =
        Signature::now("Soda Test", "soda-test@example.invalid").required("create setup signature");
    let head = setup_repo
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "seed long-path file",
            &tree,
            &[],
        )
        .required("commit long-path fixture");
    setup_repo
        .set_head("refs/heads/main")
        .required("point setup HEAD to main");
    {
        let mut local = setup_repo
            .config()
            .required("reopen setup config")
            .open_level(git2::ConfigLevel::Local)
            .required("reopen setup local config");
        local
            .remove("core.longpaths")
            .required("remove core.longpaths so fixture starts unset");
    }
    drop(tree);
    drop(index);
    drop(setup_repo);

    let config_path = fixture.path().join(".git").join("config");
    let config_before = fs::read(&config_path).required("read .git/config before open");

    // Modify the tracked >260-character worktree file so status and diff must inspect it.
    fs::write(&full_path, b"modified long-path content\n")
        .required("modify tracked long-path file");

    let discovered = GitRepository::discover(fixture.path())
        .required("discover pre-existing long-path repository");
    let status_payload = crate::status::run(&[], fixture.path())
        .required("run status on pre-existing long-path repository");
    let status_files = status_payload["files"]
        .as_array()
        .required("status files array");
    assert!(
        status_files
            .iter()
            .any(|entry| entry["path"].as_str() == Some(rel_git_path.as_str())),
        "expected status to include modified >260-char path {rel_git_path}, got: {status_payload}"
    );

    let diff_entries = discovered
        .diff_commit_to_worktree(head)
        .required("diff pre-existing long-path repository");
    assert!(
        diff_entries
            .iter()
            .any(|entry| entry.new_path.as_deref() == Some(rel_git_path.as_str())),
        "expected diff to include modified >260-char path {rel_git_path}, got: {diff_entries:?}"
    );

    let diff_payload = crate::diff::run(&[], fixture.path())
        .required("run diff command on pre-existing long-path repository");
    let diff_text = diff_payload.to_string();
    assert!(
        diff_text.contains(&rel_git_path),
        "expected diff command output to include {rel_git_path}, got: {diff_text}"
    );

    let worktree_parent = TestRepository::new("existing-windows-longpaths-wt");
    let worktree_path = worktree_parent.path().join("linked");
    discovered
        .worktree_add_detached(&worktree_path, head)
        .required("check out linked worktree with >260-char path");
    assert_eq!(
        fs::read_to_string(worktree_path.join(&rel_path))
            .required("read linked worktree >260-char file")
            .trim_end(),
        "original long-path content"
    );

    let cow_worktree_parent = TestRepository::new("existing-windows-longpaths-cow-wt");
    let cow_worktree_path = cow_worktree_parent.path().join("linked-cow");
    discovered
        .worktree_add_detached_cow(&cow_worktree_path, head, None)
        .required("check out CoW linked worktree with >260-char path");
    assert_eq!(
        fs::read_to_string(cow_worktree_path.join(&rel_path))
            .required("read CoW linked worktree >260-char file")
            .trim_end(),
        "original long-path content"
    );

    let config_after = fs::read(&config_path).required("read .git/config after operations");
    assert_eq!(
        config_after, config_before,
        "opening and inspecting a pre-existing repository must not mutate .git/config"
    );
}

#[cfg(windows)]
#[test]
fn existing_windows_repo_with_explicit_longpaths_false_honors_opt_out() {
    let fixture = TestRepository::new("existing-windows-longpaths-opt-out");
    let setup_repo = Repository::init(fixture.path()).required("init opt-out long-path repository");
    {
        let mut local = setup_repo
            .config()
            .required("open opt-out setup config")
            .open_level(git2::ConfigLevel::Local)
            .required("open opt-out setup local config");
        local
            .set_bool("core.longpaths", false)
            .required("explicitly disable core.longpaths");
    }
    drop(setup_repo);

    let opened = open_native_repository(fixture.path()).required("open opt-out repository");
    let config = opened.config().required("read opt-out config");
    assert!(
        !config
            .get_bool("core.longpaths")
            .required("read effective core.longpaths"),
        "explicit local core.longpaths = false must override in-memory default"
    );
    match config.open_level(git2::ConfigLevel::App) {
        Err(error) => assert_eq!(
            error.code(),
            git2::ErrorCode::NotFound,
            "App config level must stay absent for ssh_transport compatibility"
        ),
        Ok(_) => panic!("expected App config level to remain NotFound"),
    }
}

#[test]
fn checkout_reference_cas_rejects_late_dirty_worktree_under_lock() {
    let fixture = TestRepository::new("checkout-cas-late-dirty");
    let repo = Repository::init(fixture.path()).required("init late-dirty repo");
    let sig =
        Signature::now("Marcus Markiewicz", "marcusm@example.invalid").required("create signature");
    fs::write(fixture.path().join("tracked.txt"), b"v1\n").required("write v1");
    let mut idx = repo.index().required("open index");
    idx.add_path(Path::new("tracked.txt")).required("stage v1");
    idx.write().required("write index");
    let t1 = repo
        .find_tree(idx.write_tree().required("write tree 1"))
        .required("find tree 1");
    let c1 = repo
        .commit(Some("refs/heads/main"), &sig, &sig, "c1", &t1, &[])
        .required("commit c1");
    repo.set_head("refs/heads/main").required("set head main");

    let b2 = repo.blob(b"v2\n").required("blob v2");
    let mut tb = repo.treebuilder(Some(&t1)).required("treebuilder");
    tb.insert("tracked.txt", b2, 0o100644).required("insert v2");
    let t2 = repo
        .find_tree(tb.write().required("write tree 2"))
        .required("find tree 2");
    let parent = repo.find_commit(c1).required("find c1");
    let c2 = repo
        .commit(None, &sig, &sig, "c2", &t2, &[&parent])
        .required("commit c2");
    drop(parent);
    drop(t2);
    drop(tb);
    drop(t1);
    drop(idx);
    drop(repo);

    let sdk = GitRepository::discover(fixture.path()).required("discover sdk");
    let child_ref = "refs/sd/streams/child";
    sdk.update_reference_cas(child_ref, c2, None)
        .required("child tip");
    let race = sdk
        .checkout_sidequest_cas("refs/heads/main", c2, child_ref, c2, c2)
        .required_err("a moved origin must not be overwritten");
    assert!(race.to_string().contains("changed before checkout"));
    sdk.update_reference_cas(child_ref, c1, Some(c2))
        .required("child moved");
    let race = sdk
        .checkout_sidequest_cas("refs/heads/main", c1, child_ref, c2, c2)
        .required_err("a moved child must not land");
    assert!(race.to_string().contains("changed before finish"));
    assert_eq!(sdk.head_commit().required("unchanged head"), c1);
    assert_eq!(
        fs::read(fixture.path().join("tracked.txt")).required("original checkout"),
        b"v1\n"
    );

    // Simulate late worktree edit arriving before checkout acquires locks.
    fs::write(
        fixture.path().join("tracked.txt"),
        b"uncommitted-local-work\n",
    )
    .required("write dirty edit");

    let sdk = GitRepository::discover(fixture.path()).required("discover sdk");
    let err = sdk
        .checkout_reference_cas("refs/heads/main", c1, c2, true)
        .required_err("checkout_reference_cas must reject dirty worktree under lock");
    assert!(
        err.to_string().contains("tracked.txt"),
        "expected dirty path in error, got: {err}"
    );
    assert_eq!(sdk.head_commit().required("read head"), c1);
    assert_eq!(
        fs::read(fixture.path().join("tracked.txt")).required("read preserved worktree"),
        b"uncommitted-local-work\n"
    );
}

#[test]
fn materialize_checkout_filter_failure_preserves_live_worktree_before_deletions() {
    let fixture = TestRepository::new("checkout-filter-prestage");
    let repo = Repository::init(fixture.path()).required("init filter prestage repo");
    let sig =
        Signature::now("Marcus Markiewicz", "marcusm@example.invalid").required("create signature");
    fs::write(fixture.path().join("remove-me.txt"), b"keep-until-commit\n")
        .required("write remove-me");
    fs::write(fixture.path().join("stay.txt"), b"original-stay\n").required("write stay");
    let mut idx = repo.index().required("open index");
    idx.add_path(Path::new("remove-me.txt"))
        .required("stage remove-me");
    idx.add_path(Path::new("stay.txt")).required("stage stay");
    idx.write().required("write index");
    let t1 = repo
        .find_tree(idx.write_tree().required("write t1"))
        .required("find t1");
    let c1 = repo
        .commit(Some("refs/heads/main"), &sig, &sig, "c1", &t1, &[])
        .required("commit c1");
    repo.set_head("refs/heads/main").required("set head");

    // Target commit deletes remove-me.txt and introduces a filtered file whose smudge fails.
    let mut tb = repo.treebuilder(None).required("treebuilder");
    let stay_v2 = repo.blob(b"updated-stay\n").required("blob stay v2");
    let attrs = repo
        .blob(b"z-filtered.txt filter=owned\n")
        .required("blob attrs");
    let filtered = repo.blob(b"payload\n").required("blob filtered");
    tb.insert(".gitattributes", attrs, 0o100644)
        .required("insert attrs");
    tb.insert("stay.txt", stay_v2, 0o100644)
        .required("insert stay");
    tb.insert("z-filtered.txt", filtered, 0o100644)
        .required("insert filtered");
    let t2 = repo
        .find_tree(tb.write().required("write t2"))
        .required("find t2");
    let parent = repo.find_commit(c1).required("find c1");
    let c2 = repo
        .commit(None, &sig, &sig, "c2", &t2, &[&parent])
        .required("commit c2");
    let prefix = crate::test_filter_fixture::checkout_filter_command_prefix();
    let mut cfg = repo.config().required("open config");
    cfg.set_str("filter.owned.smudge", &format!("{prefix} fail"))
        .required("set smudge fail");
    cfg.set_bool("filter.owned.required", true)
        .required("set required");
    drop(cfg);
    drop(parent);
    drop(t2);
    drop(tb);
    drop(t1);
    drop(idx);
    drop(repo);

    let sdk = GitRepository::discover(fixture.path()).required("discover sdk");
    let err = sdk
        .checkout_reference_cas("refs/heads/main", c1, c2, true)
        .required_err("checkout must fail when target smudge filter fails");
    assert!(matches!(
        err,
        GitRepositoryError::CheckoutForm(CheckoutFormError::FilterFailed { .. })
    ));
    assert_eq!(
        fs::read(fixture.path().join("remove-me.txt"))
            .required("remove-me.txt must not be deleted before filters succeed"),
        b"keep-until-commit\n"
    );
    assert_eq!(
        fs::read(fixture.path().join("stay.txt"))
            .required("stay.txt must not be overwritten before filters succeed"),
        b"original-stay\n"
    );
    assert_eq!(sdk.head_commit().required("read head"), c1);
}

#[test]
fn checkout_reference_cas_leaves_refs_unchanged_when_index_publish_fails() {
    let fixture = TestRepository::new("checkout-index-publish-fail");
    let repo = Repository::init(fixture.path()).required("init index-publish-fail repo");
    let sig =
        Signature::now("Marcus Markiewicz", "marcusm@example.invalid").required("create signature");
    fs::write(fixture.path().join("tracked.txt"), b"v1\n").required("write v1");
    let mut idx = repo.index().required("open index");
    idx.add_path(Path::new("tracked.txt")).required("stage v1");
    idx.write().required("write index");
    let t1 = repo
        .find_tree(idx.write_tree().required("write t1"))
        .required("find t1");
    let c1 = repo
        .commit(Some("refs/heads/main"), &sig, &sig, "c1", &t1, &[])
        .required("commit c1");
    repo.set_head("refs/heads/main").required("set head");

    let b2 = repo.blob(b"v2\n").required("blob v2");
    let mut tb = repo.treebuilder(Some(&t1)).required("treebuilder");
    tb.insert("tracked.txt", b2, 0o100644).required("insert v2");
    let t2 = repo
        .find_tree(tb.write().required("write t2"))
        .required("find t2");
    let parent = repo.find_commit(c1).required("find c1");
    let c2 = repo
        .commit(None, &sig, &sig, "c2", &t2, &[&parent])
        .required("commit c2");
    drop(parent);
    drop(t2);
    drop(tb);
    drop(t1);
    drop(idx);
    drop(repo);

    let sdk = GitRepository::discover(fixture.path()).required("discover sdk");
    let _guard = TestFailIndexPublishGuard::arm();
    let err = sdk
        .checkout_reference_cas("refs/heads/main", c1, c2, true)
        .required_err("checkout must fail when index publish fails");
    assert!(
        err.to_string().contains("injected index publish failure"),
        "unexpected error: {err}"
    );
    let refreshed = GitRepository::discover(fixture.path()).required("reopen repo");
    assert_eq!(
        refreshed.head_commit().required("head must remain at c1"),
        c1,
        "HEAD must not advance if index publication fails"
    );
    let main_ref = refreshed
        .resolve_reference("refs/heads/main")
        .required("resolve main");
    assert_eq!(
        main_ref.target,
        Some(c1),
        "branch ref must not advance if index publication fails"
    );
}

#[test]
fn checkout_reference_cas_rolls_back_index_and_worktree_when_ref_commit_fails() {
    let fixture = TestRepository::new("checkout-ref-commit-fail");
    let repo = Repository::init(fixture.path()).required("init ref-commit-fail repo");
    repo.config()
        .required("open config")
        .set_bool("core.autocrlf", false)
        .required("disable autocrlf");
    let sig =
        Signature::now("Marcus Markiewicz", "marcusm@example.invalid").required("create signature");
    fs::write(fixture.path().join("tracked.txt"), b"v1\n").required("write v1");
    let mut idx = repo.index().required("open index");
    idx.add_path(Path::new("tracked.txt")).required("stage v1");
    idx.write().required("write index");
    let t1 = repo
        .find_tree(idx.write_tree().required("write t1"))
        .required("find t1");
    let c1 = repo
        .commit(Some("refs/heads/main"), &sig, &sig, "c1", &t1, &[])
        .required("commit c1");
    repo.set_head("refs/heads/main").required("set head");

    let b2 = repo.blob(b"v2\n").required("blob v2");
    let mut tb = repo.treebuilder(Some(&t1)).required("treebuilder");
    tb.insert("tracked.txt", b2, 0o100644).required("insert v2");
    let t2 = repo
        .find_tree(tb.write().required("write t2"))
        .required("find t2");
    let parent = repo.find_commit(c1).required("find c1");
    let c2 = repo
        .commit(None, &sig, &sig, "c2", &t2, &[&parent])
        .required("commit c2");
    drop(parent);
    drop(t2);
    drop(tb);
    drop(t1);
    drop(idx);
    drop(repo);

    let sdk = GitRepository::discover(fixture.path()).required("discover sdk");
    let original_index =
        fs::read(fixture.path().join(".git").join("index")).required("snapshot original index");
    let _guard = TestFailRefCommitGuard::arm();
    let err = sdk
        .checkout_reference_cas("refs/heads/main", c1, c2, true)
        .required_err("checkout must fail when ref commit fails");
    assert!(
        err.to_string().contains("injected ref commit failure"),
        "unexpected error: {err}"
    );
    let refreshed = GitRepository::discover(fixture.path()).required("reopen repo");
    assert_eq!(refreshed.head_commit().required("head at c1"), c1);
    assert_eq!(
        fs::read(fixture.path().join("tracked.txt")).required("read rolled back worktree"),
        b"v1\n"
    );
    let entries = refreshed.list_index_entries().required("list index");
    let tracked = entries
        .iter()
        .find(|entry| entry.path == "tracked.txt")
        .required("tracked index entry");
    let c1_tree = refreshed.list_tree(c1).required("list c1 tree");
    let c1_blob = c1_tree
        .iter()
        .find(|entry| entry.path == "tracked.txt")
        .required("c1 blob")
        .oid;
    assert_eq!(tracked.oid, c1_blob, "index must be restored to c1");
    assert!(!original_index.is_empty());
}

#[test]
fn materialize_checkout_reuses_single_filter_process_across_multiple_files() {
    let (test_repository, repository) = committed_test_repository("filter-process-reuse");
    let worktree = repository
        .workdir()
        .required("test repository has a worktree")
        .to_path_buf();
    let base_commit = repository
        .head()
        .required("head")
        .peel_to_commit()
        .required("base commit")
        .id();

    let mut cfg = repository.config().required("open config");
    cfg.set_bool("core.autocrlf", false)
        .required("disable autocrlf");
    let prefix = crate::test_filter_fixture::checkout_filter_command_prefix();
    let trace_path = test_repository
        .path()
        .join(".git")
        .join("filter-spawns.log");
    let trace_arg = trace_path.to_string_lossy().replace('\\', "/");
    cfg.set_str(
        "filter.owned.process",
        &format!("{prefix} process-trace \"{trace_arg}\""),
    )
    .required("configure process filter");
    cfg.set_bool("filter.owned.required", true)
        .required("require process filter");
    drop(cfg);

    commit_file(&repository, ".gitattributes", "*.flt filter=owned\n");
    let mut index = repository.index().required("open index");
    for i in 0..5usize {
        let name = format!("f{i}.flt");
        let blob_oid = repository
            .blob(format!("payload-{i}\n").as_bytes())
            .required("create filtered blob");
        let entry = git2::IndexEntry {
            ctime: git2::IndexTime::new(0, 0),
            mtime: git2::IndexTime::new(0, 0),
            dev: 0,
            ino: 0,
            mode: 0o100644,
            uid: 0,
            gid: 0,
            file_size: format!("payload-{i}\n").len() as u32,
            id: blob_oid,
            flags: 0,
            flags_extended: 0,
            path: name.into_bytes(),
        };
        index.add(&entry).required("stage filtered blob");
    }
    index.write().required("write index");
    let tree = repository
        .find_tree(index.write_tree().required("write filtered tree"))
        .required("find filtered tree");
    let parent = repository
        .head()
        .required("head")
        .peel_to_commit()
        .required("parent commit");
    let sig = Signature::now("Marcus Markiewicz", "marcusm@example.invalid").required("sig");
    let target_commit = repository
        .commit(
            Some("refs/heads/filtered"),
            &sig,
            &sig,
            "add 5 filtered files",
            &tree,
            &[&parent],
        )
        .required("commit filtered branch");
    drop(parent);
    drop(tree);
    drop(index);
    let base_obj = repository
        .find_object(base_commit, None)
        .required("base obj");
    repository
        .reset(&base_obj, git2::ResetType::Hard, None)
        .required("reset to base");
    drop(base_obj);
    let _ = fs::remove_file(&trace_path);
    drop(repository);

    let sdk = GitRepository::discover(test_repository.path()).required("discover sdk");
    sdk.checkout_branch("filtered")
        .required("checkout filtered branch");

    for i in 0..5usize {
        let content = fs::read_to_string(worktree.join(format!("f{i}.flt")))
            .required("read smudged filtered file");
        assert_eq!(content, format!("WORK:payload-{i}\n"));
    }
    let trace = fs::read_to_string(&trace_path).required("read process spawn trace");
    let spawn_count = trace.lines().filter(|line| *line == "spawn").count();
    assert_eq!(
        spawn_count, 1,
        "5-file filtered checkout must reuse one filter-process session; got {spawn_count} spawns (target={target_commit})"
    );
}

#[test]
fn checkout_reference_cas_skips_unchanged_smudged_filtered_files_and_updates_changed_files() {
    let (test_repository, repository) = committed_test_repository("cas-skip-unchanged-filtered");
    let worktree = repository
        .workdir()
        .required("test repository has a worktree")
        .to_path_buf();

    let mut cfg = repository.config().required("open config");
    cfg.set_bool("core.autocrlf", false)
        .required("disable autocrlf");
    let prefix = crate::test_filter_fixture::checkout_filter_command_prefix();
    let trace_path = test_repository
        .path()
        .join(".git")
        .join("cas-filter-spawns.log");
    let trace_arg = trace_path.to_string_lossy().replace('\\', "/");
    cfg.set_str(
        "filter.owned.process",
        &format!("{prefix} process-trace \"{trace_arg}\""),
    )
    .required("configure process filter");
    cfg.set_bool("filter.owned.required", true)
        .required("require process filter");
    drop(cfg);

    commit_file(&repository, ".gitattributes", "*.flt filter=owned\n");
    let sig = Signature::now("Marcus Markiewicz", "marcusm@example.invalid").required("sig");

    let write_commit = |repo: &Repository,
                        parent_oid: Oid,
                        flt_payload: &str,
                        txt_payload: &str,
                        message: &str|
     -> Oid {
        let mut index = repo.index().required("open index");
        for (name, content) in [("unchanged.flt", flt_payload), ("plain.txt", txt_payload)] {
            let blob_oid = repo.blob(content.as_bytes()).required("create blob");
            let entry = git2::IndexEntry {
                ctime: git2::IndexTime::new(0, 0),
                mtime: git2::IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o100644,
                uid: 0,
                gid: 0,
                file_size: content.len() as u32,
                id: blob_oid,
                flags: 0,
                flags_extended: 0,
                path: name.as_bytes().to_vec(),
            };
            index.add(&entry).required("stage entry");
        }
        index.write().required("write index");
        let tree = repo
            .find_tree(index.write_tree().required("write tree"))
            .required("find tree");
        let parent = repo.find_commit(parent_oid).required("find parent");
        repo.commit(None, &sig, &sig, message, &tree, &[&parent])
            .required("create commit")
    };

    let head0 = repository
        .head()
        .required("head")
        .peel_to_commit()
        .required("head commit")
        .id();
    let c1 = write_commit(&repository, head0, "keep\n", "v1\n", "c1");
    let c2 = write_commit(&repository, c1, "keep\n", "v2\n", "c2");
    let c3 = write_commit(&repository, c2, "updated\n", "v2\n", "c3");

    let head_ref = repository
        .head()
        .required("head")
        .name()
        .required("head name")
        .to_owned();
    repository
        .reference(&head_ref, c1, true, "point branch at c1")
        .required("move head ref to c1");
    let head0_obj = repository.find_object(head0, None).required("find head0");
    repository
        .reset(&head0_obj, git2::ResetType::Hard, None)
        .required("reset to head0");
    drop(head0_obj);
    drop(repository);

    let sdk = GitRepository::discover(test_repository.path()).required("discover sdk");
    // Materialize c1 cleanly via reset_hard so unchanged.flt has smudged WORK:keep\n on disk.
    sdk.reset_hard(c1).required("materialize c1");
    assert_eq!(
        fs::read_to_string(worktree.join("unchanged.flt")).required("read c1 flt"),
        "WORK:keep\n"
    );

    // Skew unchanged.flt index mtime so status must run the clean filter while
    // checkout materialization must skip re-smudging the unchanged file.
    {
        let native = Repository::open(test_repository.path()).required("open repo");
        let mut idx = native.index().required("open index");
        let mut entry = idx
            .get_path(Path::new("unchanged.flt"), 0)
            .required("unchanged.flt entry");
        entry.mtime = git2::IndexTime::new(entry.mtime.seconds().saturating_sub(3600), 0);
        idx.add(&entry).required("skew mtime");
        idx.write().required("write index");
    }

    // Clear trace and fast-forward c1 -> c2 where only plain.txt changed.
    let _ = fs::remove_file(&trace_path);
    sdk.checkout_reference_cas(&head_ref, c1, c2, true)
        .required("cas c1 -> c2");
    assert_eq!(
        fs::read_to_string(worktree.join("plain.txt")).required("read c2 plain"),
        "v2\n"
    );
    assert_eq!(
        fs::read_to_string(worktree.join("unchanged.flt")).required("read c2 flt"),
        "WORK:keep\n"
    );
    let trace = fs::read_to_string(&trace_path).required("read trace");
    let spawn_count = trace.lines().filter(|line| *line == "spawn").count();
    assert_eq!(
        spawn_count, 1,
        "c1 -> c2 must only spawn filter-process once (clean check), not re-smudge unchanged.flt; got {spawn_count}"
    );

    // Fast-forward c2 -> c3 where unchanged.flt actually changes must smudge it.
    sdk.checkout_reference_cas(&head_ref, c2, c3, true)
        .required("cas c2 -> c3");
    assert_eq!(
        fs::read_to_string(worktree.join("unchanged.flt")).required("read c3 flt"),
        "WORK:updated\n"
    );
}

#[test]
fn native_checkout_updates_metadata_without_publishing_a_locked_index() {
    let (test_repository, repository) = committed_test_repository("checkout-memory-metadata");
    commit_file(&repository, "literal[1].txt", "base");
    repository
        .config()
        .required("open config")
        .set_bool("core.filemode", false)
        .required("disable filemode");
    drop(repository);
    let repository = Repository::open(test_repository.path()).required("reopen repository");
    let mut metadata = repository.index().required("open metadata index");
    let mut entry = metadata
        .get_path(Path::new("literal[1].txt"), 0)
        .required("read base entry");
    let base_id = entry.id;
    let bytes = b"longer target contents\n";
    entry.id = repository.blob(bytes).required("write target blob");
    entry.mode = 0o100755;
    entry.file_size = 0;
    metadata.add(&entry).required("set target-backed metadata");
    let mut target = git2::Index::new().required("create target index");
    target.add(&entry).required("add target entry");
    let lock_path = repository.path().join("index.lock");
    fs::write(&lock_path, b"held by transaction").required("hold index lock");
    let mut options = git2::build::CheckoutBuilder::new();
    options
        .force()
        .disable_filters(true)
        .update_index(true)
        .write_index(false)
        .refresh(false)
        .disable_pathspec_match(true)
        .path("literal[1].txt");

    repository
        .checkout_index(Some(&mut target), Some(&mut options))
        .required("checkout must collect metadata without publishing the locked index");

    let updated = metadata
        .get_path(Path::new("literal[1].txt"), 0)
        .required("read updated metadata");
    assert_eq!(
        (updated.id, updated.mode, u64::from(updated.file_size)),
        (entry.id, entry.mode, bytes.len() as u64)
    );
    let published =
        git2::Index::open(&repository.path().join("index")).required("read published index");
    assert_eq!(
        published
            .get_path(Path::new("literal[1].txt"), 0)
            .required("read published entry")
            .id,
        base_id
    );
    assert_eq!(
        fs::read(test_repository.path().join("literal[1].txt")).required("read worktree file"),
        bytes
    );
    assert_eq!(
        fs::read(&lock_path).required("read held index lock"),
        b"held by transaction"
    );
}

#[test]
fn ahead_behind_reports_counts_for_equal_linear_diverged_and_unrelated_histories() {
    let test_repository = TestRepository::new("ahead-behind");
    let repo = Repository::init(test_repository.path()).required("init repo");
    let sig = Signature::now("Marcus Markiewicz", "marcusm@example.invalid").required("sig");

    let empty_tree = {
        let builder = repo.treebuilder(None).required("treebuilder");
        let tree_oid = builder.write().required("write empty tree");
        repo.find_tree(tree_oid).required("find empty tree")
    };
    let base = repo
        .commit(
            Some("refs/heads/main"),
            &sig,
            &sig,
            "base",
            &empty_tree,
            &[],
        )
        .required("base commit");
    let base_commit = repo.find_commit(base).required("find base");
    let child_a = repo
        .commit(
            Some("refs/heads/branch-a"),
            &sig,
            &sig,
            "child a",
            &empty_tree,
            &[&base_commit],
        )
        .required("child a");
    let child_b = repo
        .commit(
            Some("refs/heads/branch-b"),
            &sig,
            &sig,
            "child b",
            &empty_tree,
            &[&base_commit],
        )
        .required("child b");
    let orphan = repo
        .commit(
            Some("refs/heads/orphan"),
            &sig,
            &sig,
            "orphan root",
            &empty_tree,
            &[],
        )
        .required("orphan root");
    drop(base_commit);
    drop(empty_tree);
    drop(repo);

    let sdk = GitRepository::discover(test_repository.path()).required("discover sdk");
    assert_eq!(sdk.ahead_behind(base, base).required("equal"), (0, 0));
    assert_eq!(sdk.ahead_behind(child_a, base).required("ahead"), (1, 0));
    assert_eq!(sdk.ahead_behind(base, child_a).required("behind"), (0, 1));
    assert_eq!(
        sdk.ahead_behind(child_a, child_b).required("diverged"),
        (1, 1)
    );
    let (orphan_ahead, orphan_behind) = sdk
        .ahead_behind(child_a, orphan)
        .required("unrelated histories");
    assert!(orphan_ahead > 0 && orphan_behind > 0);
}

#[test]
fn origin_footprint_is_clean_checks_exact_descendant_and_staged_collisions() {
    let test_repository = TestRepository::new("origin-footprint-clean");
    let repo = Repository::init(test_repository.path()).required("init repo");
    let sig =
        Signature::now("Marcus Markiewicz", "marcusm@example.invalid").required("create signature");
    fs::create_dir_all(test_repository.path().join("dir")).required("create dir");
    fs::write(test_repository.path().join("dir/tracked.txt"), b"base\n").required("write tracked");
    fs::write(test_repository.path().join("other.txt"), b"base\n").required("write other");
    let mut index = repo.index().required("open index");
    index
        .add_path(Path::new("dir/tracked.txt"))
        .required("stage tracked");
    index
        .add_path(Path::new("other.txt"))
        .required("stage other");
    index.write().required("write index");
    let tree = repo
        .find_tree(index.write_tree().required("write initial tree"))
        .required("find initial tree");
    repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
        .required("create initial commit");

    fs::write(test_repository.path().join("other.txt"), "dirty-other\n")
        .required("modify unrelated file");
    let sdk = GitRepository::discover(test_repository.path()).required("discover sdk");
    assert!(sdk
        .origin_footprint_is_clean(&["dir/tracked.txt".to_owned(), "new.txt".to_owned()])
        .required("unrelated dirty file should not block footprint"));

    fs::write(
        test_repository.path().join("dir/tracked.txt"),
        "dirty-target\n",
    )
    .required("modify footprint file");
    assert!(!sdk
        .origin_footprint_is_clean(&["dir/tracked.txt".to_owned()])
        .required("modified footprint file should report dirty"));
    fs::write(test_repository.path().join("dir/tracked.txt"), "base\n")
        .required("restore footprint file");

    fs::write(test_repository.path().join("new.txt"), "untracked\n")
        .required("create untracked file at footprint path");
    assert!(!sdk
        .origin_footprint_is_clean(&["new.txt".to_owned()])
        .required("untracked footprint file should report dirty"));
    fs::remove_file(test_repository.path().join("new.txt")).required("remove untracked file");

    fs::create_dir_all(test_repository.path().join("sub")).required("create sub dir");
    fs::write(test_repository.path().join("sub/child.txt"), "child\n")
        .required("create untracked child");
    assert!(!sdk
        .origin_footprint_is_clean(&["sub".to_owned()])
        .required("directory child under footprint path should report dirty"));

    fs::write(test_repository.path().join("dir/staged.txt"), "staged\n")
        .required("create staged file");
    let mut index = repo.index().required("open index for staging");
    index
        .add_path(Path::new("dir/staged.txt"))
        .required("stage dir/staged.txt");
    index.write().required("write index after staging");
    assert!(!sdk
        .origin_footprint_is_clean(&["dir/staged.txt".to_owned()])
        .required("staged file at footprint path should report dirty"));
}

#[test]
fn staged_index_paths_fast_path_matches_clean_and_detects_mutations() {
    let fixture = TestRepository::new("staged-fast-path");
    let repo = Repository::init(fixture.path()).required("init repo");
    let sdk = GitRepository::discover(fixture.path()).required("discover empty unborn repo");
    assert!(sdk
        .staged_index_paths()
        .required("unborn empty index has no staged paths")
        .is_empty());

    fs::create_dir_all(fixture.path().join("nested/sub")).required("create nested dirs");
    fs::write(fixture.path().join("root.txt"), "one\n").required("write root.txt");
    fs::write(fixture.path().join("nested/sub/leaf.txt"), "two\n").required("write leaf.txt");

    let mut index = repo.index().required("open index");
    index
        .add_path(Path::new("root.txt"))
        .required("stage root.txt on unborn");
    index.write().required("write unborn staged index");
    assert_eq!(
        sdk.staged_index_paths().required("unborn staged file"),
        vec!["root.txt".to_owned()]
    );

    index
        .add_path(Path::new("nested/sub/leaf.txt"))
        .required("stage leaf.txt");
    index.write().required("write index");
    let tree_id = index.write_tree().required("write initial tree");
    let tree = repo.find_tree(tree_id).required("find initial tree");
    let sig = Signature::now("Marcus Markiewicz", "marcusm@example.invalid").required("sig");
    repo.commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
        .required("initial commit");

    let sdk = GitRepository::discover(fixture.path()).required("rediscover repo");
    assert!(sdk
        .staged_index_paths()
        .required("clean index matching HEAD tree")
        .is_empty());

    fs::write(fixture.path().join("nested/sub/leaf.txt"), "changed\n").required("modify leaf");
    index
        .add_path(Path::new("nested/sub/leaf.txt"))
        .required("stage modified leaf");
    index.write().required("write modified index");
    assert_eq!(
        sdk.staged_index_paths().required("staged modification"),
        vec!["nested/sub/leaf.txt".to_owned()]
    );

    fs::write(fixture.path().join("nested/sub/leaf.txt"), "two\n").required("restore leaf");
    index
        .add_path(Path::new("nested/sub/leaf.txt"))
        .required("restage original leaf");
    index.write().required("write restored index");
    assert!(sdk
        .staged_index_paths()
        .required("restored index matches HEAD again")
        .is_empty());

    let mut mode_entry = index
        .get_path(Path::new("root.txt"), 0)
        .required("get root.txt entry");
    mode_entry.mode = 0o100755;
    index.add(&mode_entry).required("stage mode change");
    index.write().required("write mode change index");
    assert_eq!(
        sdk.staged_index_paths().required("staged mode change"),
        vec!["root.txt".to_owned()]
    );

    mode_entry.mode = 0o100644;
    index.add(&mode_entry).required("restore mode");
    let ita_entry = git2::IndexEntry {
        ctime: git2::IndexTime::new(0, 0),
        mtime: git2::IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode: 0o100644,
        uid: 0,
        gid: 0,
        file_size: 0,
        id: repo.blob(b"").required("empty blob"),
        flags: 0,
        flags_extended: git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits(),
        path: b"intent.txt".to_vec(),
    };
    index.add(&ita_entry).required("add intent-to-add entry");
    index.write().required("write intent-to-add index");
    assert_eq!(
        sdk.staged_index_paths().required("intent-to-add detected"),
        vec!["intent.txt".to_owned()]
    );

    index
        .remove_path(Path::new("intent.txt"))
        .required("remove intent.txt");
    index
        .remove_path(Path::new("root.txt"))
        .required("stage deletion of root.txt");
    index.write().required("write deletion index");
    assert_eq!(
        sdk.staged_index_paths().required("staged deletion"),
        vec!["root.txt".to_owned()]
    );
}

#[test]
fn diff_trees_exact_covers_subtrees_ordering_typechange_and_limit() {
    let fixture = TestRepository::new("diff-trees-exact");
    let repo = Repository::init(fixture.path()).required("init diff-trees-exact repo");
    let sig = Signature::now("Test", "test@example.com").required("sig");

    let blob_a = repo.blob(b"alpha\n").required("blob a");
    let blob_b = repo.blob(b"beta\n").required("blob b");
    let blob_c = repo.blob(b"gamma\n").required("blob c");
    let link_blob = repo.blob(b"target.txt").required("symlink blob");

    let write_tree = |entries: &[(&str, Oid, git2::FileMode)]| -> Oid {
        let mut builder = git2::build::TreeUpdateBuilder::new();
        for (path, oid, mode) in entries {
            builder.upsert(*path, *oid, *mode);
        }
        let empty_tree_id = repo
            .treebuilder(None)
            .required("empty builder")
            .write()
            .required("write empty tree");
        let empty_tree = repo.find_tree(empty_tree_id).required("find empty tree");
        builder
            .create_updated(&repo, &empty_tree)
            .required("build tree")
    };

    let base_tree_id = write_tree(&[
        ("unchanged/keep.txt", blob_a, git2::FileMode::Blob),
        ("foo", blob_a, git2::FileMode::Blob),
        ("foo-bar", blob_a, git2::FileMode::Blob),
        ("nested/edit.txt", blob_a, git2::FileMode::Blob),
        ("nested/remove.txt", blob_a, git2::FileMode::Blob),
        ("kind.txt", blob_a, git2::FileMode::Blob),
        ("case/Same.txt", blob_a, git2::FileMode::Blob),
    ]);
    let next_tree_id = write_tree(&[
        ("unchanged/keep.txt", blob_a, git2::FileMode::Blob),
        ("foo/child.txt", blob_b, git2::FileMode::Blob),
        ("foo-bar", blob_a, git2::FileMode::Blob),
        ("nested/edit.txt", blob_b, git2::FileMode::BlobExecutable),
        ("nested/added.txt", blob_c, git2::FileMode::Blob),
        ("kind.txt", link_blob, git2::FileMode::Link),
        ("case/same.txt", blob_a, git2::FileMode::Blob),
    ]);

    let base_tree = repo.find_tree(base_tree_id).required("find base tree");
    let next_tree = repo.find_tree(next_tree_id).required("find next tree");
    let base_commit = repo
        .commit(Some("HEAD"), &sig, &sig, "base", &base_tree, &[])
        .required("base commit");
    let next_commit = repo
        .commit(
            Some("HEAD"),
            &sig,
            &sig,
            "next",
            &next_tree,
            &[&repo.find_commit(base_commit).required("find base commit")],
        )
        .required("next commit");

    let identical =
        super::super::trees_and_blobs::diff_trees_exact(&repo, &base_tree, &base_tree, true, None)
            .required("identical tree diff")
            .required("identical tree within limit");
    assert!(identical.is_empty());

    let limited = super::super::trees_and_blobs::diff_trees_exact(
        &repo,
        &base_tree,
        &next_tree,
        true,
        Some(2),
    )
    .required("limited tree diff");
    assert!(limited.is_none());

    let with_typechange =
        super::super::trees_and_blobs::diff_trees_exact(&repo, &base_tree, &next_tree, true, None)
            .required("typechange tree diff")
            .required("within limit");
    let summary: Vec<(String, git2::Delta)> = with_typechange
        .iter()
        .map(|delta| {
            (
                String::from_utf8(delta.path_bytes.clone()).required("utf8 path"),
                delta.status,
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            ("case/Same.txt".to_owned(), git2::Delta::Deleted),
            ("case/same.txt".to_owned(), git2::Delta::Added),
            ("foo".to_owned(), git2::Delta::Deleted),
            ("foo/child.txt".to_owned(), git2::Delta::Added),
            ("kind.txt".to_owned(), git2::Delta::Typechange),
            ("nested/added.txt".to_owned(), git2::Delta::Added),
            ("nested/edit.txt".to_owned(), git2::Delta::Modified),
            ("nested/remove.txt".to_owned(), git2::Delta::Deleted),
        ]
    );

    let sdk = GitRepository::discover(fixture.path()).required("discover diff-trees-exact repo");
    let commit_diff = sdk
        .diff_commits(base_commit, next_commit)
        .required("diff_commits");
    assert!(commit_diff
        .iter()
        .any(|entry| entry.old_path.as_deref() == Some("kind.txt")
            && entry.status == git2::Delta::Deleted));
    assert!(commit_diff
        .iter()
        .any(|entry| entry.new_path.as_deref() == Some("kind.txt")
            && entry.status == git2::Delta::Added));
    assert!(!commit_diff.iter().any(|entry| {
        entry.old_path.as_deref() == Some("unchanged/keep.txt")
            || entry.new_path.as_deref() == Some("unchanged/keep.txt")
    }));
}

#[test]
fn select_default_clone_refspec_avoids_head_dwim_collisions() {
    use super::super::remotes::{select_default_clone_refspec, DefaultCloneFetchPlan};

    let main_oid =
        Oid::from_str("c898d438828c20bac580ed58356e04364e64341b").required("parse main oid");
    let colliding_oid =
        Oid::from_str("64cd59834832909a24664cf6c13db60f202f6611").required("parse colliding oid");
    let tag_object_oid =
        Oid::from_str("1111111111111111111111111111111111111111").required("parse tag oid");

    assert_eq!(
        select_default_clone_refspec(None, &[]),
        DefaultCloneFetchPlan::Empty
    );
    assert_eq!(
        select_default_clone_refspec(
            Some("refs/heads/main"),
            &[
                ("HEAD", main_oid),
                ("refs/heads/HEAD", colliding_oid),
                ("refs/heads/main", main_oid),
            ],
        ),
        DefaultCloneFetchPlan::Refspec("+refs/heads/main:refs/remotes/origin/main".to_owned())
    );
    assert_eq!(
        select_default_clone_refspec(None, &[("HEAD", main_oid)]),
        DefaultCloneFetchPlan::Refspec("HEAD".to_owned())
    );
    assert_eq!(
        select_default_clone_refspec(
            None,
            &[
                ("HEAD", main_oid),
                ("refs/heads/HEAD", colliding_oid),
                ("refs/tags/release", tag_object_oid),
                ("refs/tags/release^{}", main_oid),
            ],
        ),
        DefaultCloneFetchPlan::Refspec("refs/tags/release".to_owned())
    );
    assert_eq!(
        select_default_clone_refspec(
            None,
            &[("HEAD", main_oid), ("refs/tags/HEAD", colliding_oid)],
        ),
        DefaultCloneFetchPlan::DetachedHeadAnonymous
    );
}

#[test]
fn diff_commit_to_worktree_filters_stale_index_phantom_dirty_and_keeps_real_edits() {
    let fixture = TestRepository::new("diff-phantom-dirty-filter");
    let setup = git2::Repository::init(fixture.path()).required("init phantom diff fixture");
    setup
        .config()
        .required("open fixture config")
        .set_bool("core.autocrlf", false)
        .required("disable autocrlf");
    fs::write(fixture.path().join("phantom.txt"), b"head-a\n").required("write phantom");
    fs::write(fixture.path().join("same-size.txt"), b"head-b\n").required("write same-size");
    fs::write(fixture.path().join("diff-size.txt"), b"head-c\n").required("write diff-size");
    fs::write(fixture.path().join("crlf.txt"), b"line1\nline2\n").required("write crlf");
    let mut index = setup.index().required("open index");
    for name in ["phantom.txt", "same-size.txt", "diff-size.txt", "crlf.txt"] {
        index
            .add_path(Path::new(name))
            .required("stage fixture file");
    }
    index.write().required("write index");
    let tree_id = index.write_tree().required("write tree");
    let tree = setup.find_tree(tree_id).required("find tree");
    let sig = git2::Signature::now("Test", "test@example.com").required("create sig");
    let head = setup
        .commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
        .required("commit initial");
    drop(tree);

    let mut stale = index
        .get_path(Path::new("phantom.txt"), 0)
        .required("get phantom index entry");
    stale.mtime = git2::IndexTime::new(1, 0);
    stale.file_size = 999;
    index.add(&stale).required("write stale phantom entry");
    index.write().required("persist stale index");
    drop(index);

    fs::write(fixture.path().join("same-size.txt"), b"HEAD-b\n").required("edit same-size");
    fs::write(fixture.path().join("diff-size.txt"), b"head-c changed\n").required("edit diff-size");

    let discovered = GitRepository::discover(fixture.path()).required("discover fixture");
    let entries = discovered
        .diff_commit_to_worktree(head)
        .required("diff commit to worktree");
    let paths: Vec<&str> = entries
        .iter()
        .filter_map(|entry| entry.new_path.as_deref().or(entry.old_path.as_deref()))
        .collect();
    assert_eq!(
        paths,
        vec!["diff-size.txt", "same-size.txt"],
        "stale-index byte-equal path must be filtered while real edits remain"
    );

    let diff_payload = crate::diff::run(&[], fixture.path()).required("run sd diff");
    let diff_paths: Vec<&str> = diff_payload
        .as_array()
        .required("diff array")
        .iter()
        .filter(|record| record["kind"] == "file")
        .filter_map(|record| record["path"].as_str())
        .collect();
    assert_eq!(
        diff_paths,
        vec!["diff-size.txt", "same-size.txt"],
        "sd diff must exclude phantom-dirty path"
    );

    setup
        .config()
        .required("open fixture config for autocrlf")
        .set_bool("core.autocrlf", true)
        .required("enable autocrlf");
    fs::write(fixture.path().join("crlf.txt"), b"line1\r\nline2\r\n")
        .required("write crlf bytes matching HEAD after autocrlf clean");
    let mut index = setup.index().required("reopen index for crlf stale stat");
    let mut crlf_entry = index
        .get_path(Path::new("crlf.txt"), 0)
        .required("get crlf index entry");
    crlf_entry.mtime = git2::IndexTime::new(1, 0);
    crlf_entry.file_size = 1;
    index.add(&crlf_entry).required("write stale crlf entry");
    index.write().required("persist crlf stale index");
    drop(index);
    drop(setup);

    let discovered = GitRepository::discover(fixture.path()).required("rediscover fixture");
    let entries_with_crlf = discovered
        .diff_commit_to_worktree(head)
        .required("diff commit to worktree with autocrlf");
    let paths_with_crlf: Vec<&str> = entries_with_crlf
        .iter()
        .filter_map(|entry| entry.new_path.as_deref().or(entry.old_path.as_deref()))
        .collect();
    assert_eq!(
        paths_with_crlf,
        vec!["diff-size.txt", "same-size.txt"],
        "autocrlf byte-equal-after-clean path must also be filtered"
    );
}

#[test]
fn checkout_reference_cas_records_and_cleans_soda_owner_sidecars_for_locked_refs() {
    let fixture = TestRepository::new("checkout-cas-ref-owner-sidecars");
    let repo = Repository::init(fixture.path()).required("init owner-sidecar repo");
    let sig =
        Signature::now("Marcus Markiewicz", "marcusm@example.invalid").required("create signature");
    fs::write(fixture.path().join("tracked.txt"), b"v1\n").required("write v1");
    let mut idx = repo.index().required("open index");
    idx.add_path(Path::new("tracked.txt")).required("stage v1");
    idx.write().required("write index");
    let t1 = repo
        .find_tree(idx.write_tree().required("write tree 1"))
        .required("find tree 1");
    let c1 = repo
        .commit(Some("refs/heads/main"), &sig, &sig, "c1", &t1, &[])
        .required("commit c1");
    repo.set_head("refs/heads/main").required("set head main");

    let b2 = repo.blob(b"v2\n").required("blob v2");
    let mut tb = repo.treebuilder(Some(&t1)).required("treebuilder");
    tb.insert("tracked.txt", b2, 0o100644).required("insert v2");
    let t2 = repo
        .find_tree(tb.write().required("write tree 2"))
        .required("find tree 2");
    let parent = repo.find_commit(c1).required("find c1");
    let c2 = repo
        .commit(None, &sig, &sig, "c2", &t2, &[&parent])
        .required("commit c2");
    drop(parent);
    drop(t2);
    drop(tb);
    drop(t1);
    drop(idx);
    let git_dir = repo.path().to_path_buf();
    drop(repo);

    let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let observed_hook = std::sync::Arc::clone(&observed);
    let hook_git_dir = git_dir.clone();
    let _hook = TestBeforeIndexLockHookGuard::new(move || {
        let mut guard = observed_hook
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for rel in ["HEAD.lock", "refs/heads/main.lock"] {
            let state = match crate::git::reference_locks::reference_lock_snapshot(
                &hook_git_dir,
                Path::new(rel),
            ) {
                Ok(snapshot) => match snapshot.ownership {
                    crate::locks::GitLockOwnership::SodaLive(owner) => {
                        format!("SodaLive(pid={})", owner.pid)
                    }
                    crate::locks::GitLockOwnership::SodaDead(owner) => {
                        format!("SodaDead(pid={})", owner.pid)
                    }
                    crate::locks::GitLockOwnership::HostMismatch(_) => "HostMismatch".to_owned(),
                    crate::locks::GitLockOwnership::Foreign => "Foreign".to_owned(),
                },
                Err(error) => format!("Err({error})"),
            };
            guard.push((rel.to_owned(), state));
        }
    });

    let sdk = GitRepository::discover(fixture.path()).required("discover sdk");
    sdk.checkout_reference_cas("refs/heads/main", c1, c2, true)
        .required("checkout_reference_cas must succeed");

    let expected_live = format!("SodaLive(pid={})", std::process::id());
    let states = observed
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    assert_eq!(
        states,
        vec![
            ("HEAD.lock".to_owned(), expected_live.clone()),
            ("refs/heads/main.lock".to_owned(), expected_live),
        ],
        "checkout_reference_cas must record live .soda-owner sidecars while holding HEAD.lock and refs/heads/main.lock"
    );
    assert_eq!(sdk.head_commit().required("read head"), c2);
    assert!(
        !crate::locks::git_lock_owner_path(&git_dir.join("HEAD.lock")).exists(),
        "HEAD.lock.soda-owner must be removed after checkout completes"
    );
    assert!(
        !crate::locks::git_lock_owner_path(&git_dir.join("refs/heads/main.lock")).exists(),
        "refs/heads/main.lock.soda-owner must be removed after checkout completes"
    );

    let mismatch = sdk.checkout_reference_cas("refs/heads/main", c1, c1, true);
    assert!(
        mismatch.is_err(),
        "stale expected OID must fail checkout_reference_cas"
    );
    assert!(
        !crate::locks::git_lock_owner_path(&git_dir.join("HEAD.lock")).exists(),
        "HEAD.lock.soda-owner must be removed when transaction drops on error"
    );
    assert!(
        !crate::locks::git_lock_owner_path(&git_dir.join("refs/heads/main.lock")).exists(),
        "refs/heads/main.lock.soda-owner must be removed when transaction drops on error"
    );
}
