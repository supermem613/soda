use super::*;

#[test]
fn checkout_branch_rejects_invalid_and_missing_names_without_changing_repository_state() {
    let (test_repository, repository) = committed_test_repository("checkout-branch-invalid");
    commit_file(&repository, "tracked.txt", "committed");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    fs::write(test_repository.path().join("tracked.txt"), "staged")
        .required("write rejected checkout branch change");
    let mut index = repository
        .index()
        .required("read rejected checkout branch index");
    index
        .add_path(Path::new("tracked.txt"))
        .required("stage rejected checkout branch change");
    index
        .write()
        .required("write rejected checkout branch index");
    fs::write(test_repository.path().join("tracked.txt"), "working")
        .required("write rejected checkout branch working change");
    let before_head = repository
        .head()
        .required("read rejected checkout branch HEAD");
    let before_target = before_head.target();
    let before_name = before_head
        .name()
        .required("rejected checkout branch HEAD has a name")
        .to_owned();
    let before_status = discovered
        .worktree_status()
        .required("read rejected checkout branch status");
    let before_index = discovered
        .list_index_entries()
        .required("read rejected checkout branch index entries");
    let before_contents = fs::read_to_string(test_repository.path().join("tracked.txt"))
        .required("read rejected checkout branch worktree");
    drop(before_head);

    for name in ["", "bad branch", "../unsafe"] {
        let error = discovered
            .checkout_branch(name)
            .required_err("invalid checkout branch name must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "InvalidBranchName"
        ));
        assert_eq!(
            repository
                .head()
                .required("read HEAD after invalid checkout branch name")
                .target(),
            before_target
        );
        assert_eq!(
            repository
                .head()
                .required("read branch after invalid checkout branch name")
                .name()
                .required("branch after invalid checkout branch name has a name"),
            before_name
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read status after invalid checkout branch name"),
            before_status
        );
        assert_eq!(
            discovered
                .list_index_entries()
                .required("read index after invalid checkout branch name"),
            before_index
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read worktree after invalid checkout branch name"),
            before_contents
        );
    }

    let error = discovered
        .checkout_branch("missing")
        .required_err("missing checkout branch must fail");
    assert!(matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    assert_eq!(
        repository
            .head()
            .required("read HEAD after missing checkout branch")
            .target(),
        before_target
    );
    assert_eq!(
        repository
            .head()
            .required("read branch after missing checkout branch")
            .name()
            .required("branch after missing checkout branch has a name"),
        before_name
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read status after missing checkout branch"),
        before_status
    );
    assert_eq!(
        discovered
            .list_index_entries()
            .required("read index after missing checkout branch"),
        before_index
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read worktree after missing checkout branch"),
        before_contents
    );
}

#[test]
fn checkout_detached_updates_head_index_and_worktree_preserving_branch_reference() {
    let (test_repository, repository) = committed_test_repository("checkout-detached-success");
    commit_file(&repository, "tracked.txt", "base");
    let base = repository
        .head()
        .required("read checkout base HEAD")
        .target()
        .required("checkout base HEAD has a target");
    commit_file(&repository, "tracked.txt", "target");
    let target = repository
        .head()
        .required("read checkout target HEAD")
        .target()
        .required("checkout target HEAD has a target");
    let branch_name = repository
        .head()
        .required("read checkout attached HEAD")
        .name()
        .required("checkout attached HEAD has a name")
        .to_owned();
    fs::write(test_repository.path().join("tracked.txt"), "staged")
        .required("write checkout staged change");
    let mut index = repository.index().required("read checkout index");
    index
        .add_path(Path::new("tracked.txt"))
        .required("stage checkout change");
    index.write().required("write checkout index");
    fs::write(test_repository.path().join("tracked.txt"), "working")
        .required("write checkout working change");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .checkout_detached(base)
        .required("checkout detached HEAD to base");

    assert!(repository
        .head_detached()
        .required("read checkout detached HEAD state"));
    assert_eq!(
        repository
            .head()
            .required("read checkout detached HEAD")
            .target(),
        Some(base)
    );
    assert_eq!(
        repository
            .find_reference(&branch_name)
            .required("read checkout original branch")
            .target(),
        Some(target)
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read checkout worktree"),
        "base"
    );
    let base_tree = repository
        .find_commit(base)
        .required("read checkout base commit")
        .tree()
        .required("read checkout base tree");
    let refreshed_index = GitRepository::discover(test_repository.path())
        .required("rediscover checkout repository")
        .list_index_entries()
        .required("read checkout replaced index");
    assert_eq!(
        refreshed_index
            .iter()
            .find(|entry| entry.path == "tracked.txt" && entry.stage == 0)
            .required("checkout replaced index has tracked file")
            .oid,
        base_tree
            .get_path(Path::new("tracked.txt"))
            .required("read checkout base tree file")
            .id()
    );
    assert!(discovered
        .worktree_status()
        .required("read checkout status")
        .is_empty());
}

#[test]
fn checkout_detached_rejects_invalid_and_missing_targets_without_changing_repository_state() {
    let (test_repository, repository) = committed_test_repository("checkout-detached-invalid");
    commit_file(&repository, "tracked.txt", "committed");
    fs::write(test_repository.path().join("tracked.txt"), "staged")
        .required("write rejected checkout change");
    let mut index = repository.index().required("read rejected checkout index");
    index
        .add_path(Path::new("tracked.txt"))
        .required("stage rejected checkout change");
    index.write().required("write rejected checkout index");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = repository
        .head()
        .required("read rejected checkout HEAD")
        .target();
    let before_branch = repository
        .head()
        .required("read rejected checkout branch")
        .name()
        .required("rejected checkout branch has a name")
        .to_owned();
    let before_status = discovered
        .worktree_status()
        .required("read rejected checkout status");
    let before_contents = fs::read_to_string(test_repository.path().join("tracked.txt"))
        .required("read rejected checkout worktree");
    let invalid = repository
        .blob(b"not a commit")
        .required("create invalid checkout target");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing checkout target");

    let invalid_error = discovered
        .checkout_detached(invalid)
        .required_err("non-commit checkout target must fail");
    assert!(matches!(
        invalid_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    assert_eq!(
        repository
            .head()
            .required("read HEAD after invalid checkout target")
            .target(),
        before_head
    );
    assert_eq!(
        repository
            .head()
            .required("read branch after invalid checkout target")
            .name()
            .required("branch after invalid checkout target has a name"),
        before_branch
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read status after invalid checkout target"),
        before_status
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read worktree after invalid checkout target"),
        before_contents
    );

    let missing_error = discovered
        .checkout_detached(missing)
        .required_err("missing checkout target must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    assert_eq!(
        repository
            .head()
            .required("read HEAD after missing checkout target")
            .target(),
        before_head
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read status after missing checkout target"),
        before_status
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read worktree after missing checkout target"),
        before_contents
    );
}

#[test]
fn doctor_index_writes_preserve_an_unrelated_nested_lock() {
    let (test_repository, repository) = committed_test_repository("doctor-private-index");
    commit_file(&repository, "tracked.txt", "committed");
    let nested_lock = repository.path().join("index.lock.lock");
    fs::write(&nested_lock, "unrelated lock").required("create unrelated nested lock");
    fs::write(test_repository.path().join("tracked.txt"), "staged edit")
        .required("write staged edit");
    let mut index = repository.index().required("read index");
    index
        .add_path(Path::new("tracked.txt"))
        .required("stage edit");
    index.write().required("persist edit");
    let original_index = fs::read(repository.path().join("index")).required("snapshot index");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let backup = discovered
        .unstage_index_paths(&["tracked.txt".to_owned()])
        .required("unstage through a private index");
    assert_eq!(fs::read(backup).required("read backup"), original_index);
    let persisted = Repository::open(test_repository.path()).required("reopen");
    assert_eq!(
        persisted
            .status_file(Path::new("tracked.txt"))
            .required("read status"),
        git2::Status::WT_MODIFIED
    );
    assert_eq!(
        fs::read_to_string(&nested_lock).required("read retained nested lock"),
        "unrelated lock"
    );
}

#[test]
fn phantom_index_write_preserves_an_unrelated_nested_lock() {
    let (test_repository, repository) = committed_test_repository("phantom-private-index");
    commit_file(&repository, "tracked.txt", "committed");
    let target = repository
        .head()
        .required("read HEAD")
        .target()
        .required("HEAD target");
    let nested_lock = repository.path().join("index.lock.lock");
    fs::write(&nested_lock, "unrelated lock").required("create unrelated nested lock");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .refresh_phantom_path(target, Path::new("tracked.txt"))
        .required("refresh through a private index");
    assert_eq!(
        Repository::open(test_repository.path())
            .required("reopen")
            .status_file(Path::new("tracked.txt"))
            .required("read clean status"),
        git2::Status::CURRENT
    );
    assert_eq!(
        fs::read_to_string(&nested_lock).required("read retained nested lock"),
        "unrelated lock"
    );
}

#[test]
fn doctor_index_write_retries_after_an_invalid_index() {
    let (test_repository, repository) = committed_test_repository("doctor-invalid-index");
    commit_file(&repository, "tracked.txt", "committed");
    let index_path = repository.path().join("index");
    let original = fs::read(&index_path).required("save valid index");
    fs::write(&index_path, "invalid index").required("write invalid index");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let error = discovered
        .unstage_index_paths(&["tracked.txt".to_owned()])
        .required_err("reject invalid index");
    assert!(matches!(error, GitRepositoryError::Index(details)
        if details.code == "IndexUnstage" && details.message.contains("index")));
    assert_eq!(
        fs::read_to_string(&index_path).required("read retained invalid index"),
        "invalid index"
    );
    fs::write(&index_path, &original).required("restore valid fixture index");

    let backup = discovered
        .unstage_index_paths(&["tracked.txt".to_owned()])
        .required("retry after failed index edit");
    assert_eq!(fs::read(backup).required("read retry backup"), original);
    assert_eq!(
        Repository::open(test_repository.path())
            .required("reopen")
            .status_file(Path::new("tracked.txt"))
            .required("read clean status"),
        git2::Status::CURRENT
    );
}

#[cfg(windows)]
#[test]
fn doctor_index_write_retries_after_windows_publication_failure() {
    use std::os::windows::fs::OpenOptionsExt;

    let (test_repository, repository) = committed_test_repository("doctor-publish-failure");
    commit_file(&repository, "tracked.txt", "committed");
    fs::write(test_repository.path().join("tracked.txt"), "staged edit")
        .required("write staged edit");
    let mut index = repository.index().required("read index");
    index
        .add_path(Path::new("tracked.txt"))
        .required("stage edit");
    index.write().required("persist edit");
    drop(index);
    let index_path = repository.path().join("index");
    let original = fs::read(&index_path).required("save staged index");
    // Windows FILE_SHARE_READ | FILE_SHARE_WRITE permits the snapshot but
    // withholds FILE_SHARE_DELETE, so atomic publication must fail.
    let held_index = fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2)
        .open(&index_path)
        .required("hold index against replacement");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let error = discovered
        .unstage_index_paths(&["tracked.txt".to_owned()])
        .required_err("report publication failure");
    assert!(matches!(error, GitRepositoryError::Index(details)
        if details.code == "IndexUnstage" && details.message.contains("PermissionDenied")));
    assert_eq!(
        fs::read(&index_path).required("read preserved index"),
        original
    );
    drop(held_index);

    let backup = discovered
        .unstage_index_paths(&["tracked.txt".to_owned()])
        .required("retry after publication failure");
    assert_eq!(fs::read(backup).required("read retry backup"), original);
    assert_eq!(
        Repository::open(test_repository.path())
            .required("reopen")
            .status_file(Path::new("tracked.txt"))
            .required("read unstaged status"),
        git2::Status::WT_MODIFIED
    );
}

#[test]
fn refresh_phantom_path_preserves_real_and_staged_changes_on_rejection() {
    let (test_repository, repository) = committed_test_repository("phantom-refresh-edits");
    commit_file(&repository, "tracked.txt", "committed");
    let target = repository
        .head()
        .required("read phantom HEAD")
        .target()
        .required("phantom HEAD has a target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let index_path = repository.path().join("index");
    let before_index = fs::read(&index_path).required("read initial index bytes");
    fs::write(test_repository.path().join("tracked.txt"), "real edit").required("write real edit");

    let error = discovered
        .refresh_phantom_path(target, Path::new("tracked.txt"))
        .required_err("real edit must be rejected");
    assert!(matches!(
        error,
        GitRepositoryError::Index(details)
            if details.message == "phantom path changed during stat refresh"
    ));
    assert_eq!(
        fs::read(&index_path).required("read index after rejected real edit"),
        before_index
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read retained real edit"),
        "real edit"
    );
    let repository = Repository::open(test_repository.path()).required("reopen repository");
    let mut index = repository.index().required("read staged edit index");
    index
        .add_path(Path::new("tracked.txt"))
        .required("stage real edit");
    index.write().required("persist staged edit");
    let staged_index = fs::read(&index_path).required("read staged index bytes");
    fs::write(test_repository.path().join("tracked.txt"), "later edit")
        .required("write later edit");

    let error = discovered
        .refresh_phantom_path(target, Path::new("tracked.txt"))
        .required_err("staged edit must be rejected");
    assert!(matches!(
        error,
        GitRepositoryError::Index(details)
            if details.message == "phantom path index differs from HEAD"
    ));
    assert_eq!(
        fs::read(&index_path).required("read retained staged index bytes"),
        staged_index
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read retained later edit"),
        "later edit"
    );
    assert_eq!(
        Repository::open(test_repository.path())
            .required("reopen rejected repository")
            .status_file(Path::new("tracked.txt"))
            .required("read retained edit status"),
        git2::Status::INDEX_MODIFIED | git2::Status::WT_MODIFIED
    );
}

#[test]
fn refresh_phantom_path_preserves_index_when_write_is_locked() {
    let (test_repository, repository) = committed_test_repository("phantom-refresh-lock");
    commit_file(&repository, "tracked.txt", "committed");
    let target = repository
        .head()
        .required("read locked refresh HEAD")
        .target()
        .required("locked refresh HEAD has a target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let index_path = repository.path().join("index");
    let before_index = fs::read(&index_path).required("read locked refresh index bytes");
    let lock_path = repository.path().join("index.lock");
    fs::write(&lock_path, "test owns this lock").required("create index writer lock");

    let error = discovered
        .refresh_phantom_path(target, Path::new("tracked.txt"))
        .required_err("locked index must report refresh failure");
    assert!(matches!(
        error,
        GitRepositoryError::Index(details) if details.code == "Locked"
    ));
    assert_eq!(
        fs::read(&index_path).required("read unchanged locked index"),
        before_index
    );
    assert_eq!(
        fs::read_to_string(&lock_path).required("read retained writer lock"),
        "test owns this lock"
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read retained locked refresh file"),
        "committed"
    );
}

#[test]
fn checkout_path_replaces_a_tracked_file_preserving_head_and_unrelated_paths() {
    let (test_repository, repository) = committed_test_repository("checkout-path-file");
    commit_file(&repository, "tracked.txt", "base");
    commit_file(&repository, "unrelated.txt", "base-unrelated");
    let base = repository
        .head()
        .required("read checkout path base HEAD")
        .target()
        .required("checkout path base HEAD has a target");
    commit_file(&repository, "tracked.txt", "target");
    commit_file(&repository, "unrelated.txt", "target-unrelated");
    let target = repository
        .head()
        .required("read checkout path target HEAD")
        .target()
        .required("checkout path target HEAD has a target");
    let branch_name = repository
        .head()
        .required("read checkout path branch")
        .name()
        .required("checkout path branch has a name")
        .to_owned();
    fs::write(
        test_repository.path().join("unrelated.txt"),
        "working-unrelated",
    )
    .required("write checkout path unrelated worktree change");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_unrelated_index = discovered
        .list_index_entries()
        .required("read checkout path initial index")
        .into_iter()
        .find(|entry| entry.path == "unrelated.txt")
        .required("checkout path initial index has unrelated file")
        .oid;
    let base_tree = repository
        .find_commit(base)
        .required("read checkout path base commit")
        .tree()
        .required("read checkout path base tree");
    let target_tree = repository
        .find_commit(target)
        .required("read checkout path target commit")
        .tree()
        .required("read checkout path target tree");

    discovered
        .checkout_path(base, Path::new("tracked.txt"))
        .required("checkout tracked path from base commit");

    assert_eq!(
        repository
            .head()
            .required("read checkout path HEAD")
            .name()
            .required("checkout path HEAD has a name"),
        branch_name
    );
    assert_eq!(
        repository
            .head()
            .required("read checkout path target")
            .target(),
        Some(target)
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read checkout path tracked worktree"),
        "base"
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("unrelated.txt"))
            .required("read checkout path unrelated worktree"),
        "working-unrelated"
    );
    let refreshed_index = GitRepository::discover(test_repository.path())
        .required("rediscover checkout path repository")
        .list_index_entries()
        .required("read checkout path refreshed index");
    assert_eq!(
        refreshed_index
            .iter()
            .find(|entry| entry.path == "tracked.txt")
            .required("checkout path refreshed index has tracked file")
            .oid,
        base_tree
            .get_path(Path::new("tracked.txt"))
            .required("read checkout path base tracked file")
            .id()
    );
    assert_eq!(
        refreshed_index
            .iter()
            .find(|entry| entry.path == "unrelated.txt")
            .required("checkout path refreshed index has unrelated file")
            .oid,
        target_tree
            .get_path(Path::new("unrelated.txt"))
            .required("read checkout path target unrelated file")
            .id()
    );
    assert_eq!(
        refreshed_index
            .iter()
            .find(|entry| entry.path == "unrelated.txt")
            .required("checkout path refreshed index retains unrelated file")
            .oid,
        before_unrelated_index
    );
}

#[test]
fn checkout_path_replaces_a_directory_from_the_target_tree() {
    let (test_repository, repository) = committed_test_repository("checkout-path-directory");
    fs::create_dir_all(
        repository
            .workdir()
            .required("test repository has a worktree")
            .join("nested"),
    )
    .required("create checkout path directory");
    commit_file(&repository, ".gitignore", "nested/\n");
    commit_file(&repository, "nested/one[1].txt", "base-one");
    commit_file(&repository, "nested/two.txt", "base-two");
    let base = repository
        .head()
        .required("read checkout directory base HEAD")
        .target()
        .required("checkout directory base HEAD has a target");
    commit_file(&repository, "nested/one[1].txt", "target-one");
    commit_file(&repository, "nested/two.txt", "target-two");
    let target = repository
        .head()
        .required("read checkout directory target HEAD")
        .target()
        .required("checkout directory target HEAD has a target");
    fs::write(
        test_repository.path().join("nested").join("one[1].txt"),
        "working-one",
    )
    .required("write checkout directory first worktree change");
    fs::write(
        test_repository.path().join("nested").join("two.txt"),
        "working-two",
    )
    .required("write checkout directory second worktree change");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .checkout_path(base, Path::new("nested"))
        .required("checkout directory from base commit");

    assert_eq!(
        repository
            .head()
            .required("read checkout directory HEAD")
            .target(),
        Some(target)
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("nested").join("one[1].txt"))
            .required("read checkout directory first file"),
        "base-one"
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("nested").join("two.txt"))
            .required("read checkout directory second file"),
        "base-two"
    );
    let base_tree = repository
        .find_commit(base)
        .required("read checkout directory base commit")
        .tree()
        .required("read checkout directory base tree");
    let refreshed_index = GitRepository::discover(test_repository.path())
        .required("rediscover checkout directory repository")
        .list_index_entries()
        .required("read checkout directory refreshed index");
    let published_index = git2::Index::open(&test_repository.path().join(".git").join("index"))
        .required("read published checkout directory index");
    for path in ["nested/one[1].txt", "nested/two.txt"] {
        assert_eq!(
            refreshed_index
                .iter()
                .find(|entry| entry.path == path)
                .required("checkout directory refreshed index has file")
                .oid,
            base_tree
                .get_path(Path::new(path))
                .required("read checkout directory base file")
                .id()
        );
        assert_eq!(
            u64::from(
                published_index
                    .get_path(Path::new(path), 0)
                    .required("published checkout directory index has file")
                    .file_size
            ),
            fs::metadata(test_repository.path().join(path))
                .required("read checked out file metadata")
                .len()
        );
    }
}

#[test]
fn checkout_path_rejects_invalid_and_missing_inputs_without_changing_repository_state() {
    let (test_repository, repository) = committed_test_repository("checkout-path-invalid");
    commit_file(&repository, "tracked.txt", "committed");
    let target = repository
        .head()
        .required("read rejected checkout path HEAD")
        .target()
        .required("rejected checkout path HEAD has a target");
    fs::write(test_repository.path().join("tracked.txt"), "working")
        .required("write rejected checkout path change");
    let mut index = repository
        .index()
        .required("read rejected checkout path index");
    index
        .add_path(Path::new("tracked.txt"))
        .required("stage rejected checkout path change");
    index.write().required("write rejected checkout path index");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = repository
        .head()
        .required("read rejected checkout path HEAD")
        .target();
    let before_branch = repository
        .head()
        .required("read rejected checkout path branch")
        .name()
        .required("rejected checkout path branch has a name")
        .to_owned();
    let before_status = discovered
        .worktree_status()
        .required("read rejected checkout path status");
    let before_index = discovered
        .list_index_entries()
        .required("read rejected checkout path index entries");
    let before_contents = fs::read_to_string(test_repository.path().join("tracked.txt"))
        .required("read rejected checkout path worktree");
    let assert_unchanged = || {
        assert_eq!(
            repository
                .head()
                .required("read HEAD after rejected checkout path")
                .target(),
            before_head
        );
        assert_eq!(
            repository
                .head()
                .required("read branch after rejected checkout path")
                .name()
                .required("rejected checkout path branch has a name"),
            before_branch
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read status after rejected checkout path"),
            before_status
        );
        assert_eq!(
            discovered
                .list_index_entries()
                .required("read index after rejected checkout path"),
            before_index
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read worktree after rejected checkout path"),
            before_contents
        );
    };

    for path in [
        Path::new(""),
        Path::new("../outside"),
        Path::new("/absolute"),
    ] {
        let error = discovered
            .checkout_path(target, path)
            .required_err("invalid checkout path must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Index(details) if details.code == "InvalidPath"
        ));
        assert_unchanged();
    }

    let missing_path = discovered
        .checkout_path(target, Path::new("missing.txt"))
        .required_err("missing checkout path must fail");
    assert!(matches!(
            missing_path,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    assert_unchanged();

    let invalid_target = repository
        .blob(b"not a commit")
        .required("create invalid checkout path target");
    let invalid_target_error = discovered
        .checkout_path(invalid_target, Path::new("tracked.txt"))
        .required_err("non-commit checkout path target must fail");
    assert!(matches!(
            invalid_target_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    assert_unchanged();

    let missing_target = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing checkout path target");
    let missing_target_error = discovered
        .checkout_path(missing_target, Path::new("tracked.txt"))
        .required_err("missing checkout path target must fail");
    assert!(matches!(
            missing_target_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    assert_unchanged();
}

#[test]
fn head_state_reports_symbolic_branch_identity() {
    let (test_repository, repository) = committed_test_repository("head-state-branch");
    let expected_name = {
        let reference = repository.head().required("read branch HEAD");
        reference_name(&reference).required("committed branch HEAD has a name")
    };
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(discovered.info().head_name, Some(expected_name));
    assert!(!discovered.info().detached);
    drop(repository);
}

#[test]
fn head_state_reports_detached_head_without_symbolic_identity() {
    let (test_repository, repository) = committed_test_repository("head-state-detached");
    let head_oid = repository
        .head()
        .required("read detached HEAD source")
        .target()
        .required("read detached HEAD source target");
    repository
        .set_head_detached(head_oid)
        .required("detach test repository HEAD");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(discovered.info().head_name, None);
    assert!(discovered.info().detached);
    drop(repository);
}

#[test]
fn head_state_reports_symbolic_identity_for_an_unborn_head() {
    let test_repository = TestRepository::new("head-state-unborn");
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    let expected_name = repository
        .find_reference("HEAD")
        .required("read unborn HEAD")
        .symbolic_target()
        .required("unborn HEAD has a symbolic target")
        .required("unborn HEAD symbolic target is present")
        .to_owned();
    drop(repository);
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(discovered.info().head, None);
    assert_eq!(discovered.info().head_name, Some(expected_name));
    assert!(!discovered.info().detached);
}

#[test]
fn rejects_sha256_from_local_config_before_mutating_repository_state() {
    let (test_repository, repository) = committed_test_repository("discover-sha256-config");
    commit_file(&repository, "tracked.txt", "tracked");
    let config_path = repository.commondir().join("config");
    drop(repository);

    let mut config = git2::Config::open(&config_path).required("open local repository config");
    config
        .set_str("extensions.objectFormat", "sha256")
        .required("write local SHA-256 object format config");
    drop(config);

    let before = {
        let repository =
            Repository::open(test_repository.path()).required("open configured repository");
        repository_snapshot(&repository)
    };
    assert_eq!(before.object_format_config, Some("sha256".to_owned()));

    let error = match GitRepository::discover(test_repository.path()) {
        Ok(_) => panic!("SHA-256 discovery must be rejected"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        GitRepositoryError::UnsupportedObjectFormat {
            format: ObjectFormat::Sha256
        }
    ));

    let after = {
        let repository =
            Repository::open(test_repository.path()).required("reopen configured repository");
        repository_snapshot(&repository)
    };
    assert_eq!(after, before);
    assert_eq!(after.object_format_config, Some("sha256".to_owned()));
}

#[test]
fn head_state_preserves_the_existing_head_oid() {
    let (test_repository, repository) = committed_test_repository("head-state-oid");
    let expected_oid = repository
        .head()
        .required("read existing HEAD")
        .target()
        .required("existing HEAD has an object ID");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(discovered.info().head, Some(expected_oid.to_string()));
    drop(repository);
}

#[test]
fn rejects_sha256_through_the_discovery_validation_guard() {
    let error = GitRepository::validate_object_format(ObjectFormat::Sha256)
        .required_err("SHA-256 must be rejected");

    assert!(matches!(
        error,
        GitRepositoryError::UnsupportedObjectFormat {
            format: ObjectFormat::Sha256
        }
    ));
}

#[test]
fn worktree_prune_removes_an_invalid_linked_worktree() {
    let (test_repository, repository) = committed_test_repository("worktree-prune-invalid");
    let linked_path = test_repository.path().with_file_name(format!(
        "{}-invalid",
        test_repository
            .path()
            .file_name()
            .required("test repository has a directory name")
            .to_string_lossy()
    ));
    let worktree = repository
        .worktree("invalid", &linked_path, None)
        .required("create invalid worktree");
    drop(worktree);
    fs::remove_dir_all(&linked_path).required("remove invalid worktree directory");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .worktree_prune()
        .required("prune invalid worktree");

    assert!(repository
        .worktrees()
        .required("list worktrees after prune")
        .is_empty());
}

#[test]
fn worktree_prune_preserves_a_valid_linked_worktree() {
    let (test_repository, repository) = committed_test_repository("worktree-prune-valid");
    let linked_path = test_repository.path().with_file_name(format!(
        "{}-valid",
        test_repository
            .path()
            .file_name()
            .required("test repository has a directory name")
            .to_string_lossy()
    ));
    let worktree = repository
        .worktree("valid", &linked_path, None)
        .required("create valid worktree");
    drop(worktree);
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered.worktree_prune().required("prune valid worktree");

    assert!(linked_path.is_dir());
    assert!(repository.find_worktree("valid").is_ok());
    fs::remove_dir_all(&linked_path).required("remove valid worktree directory");
}

#[test]
fn worktree_prune_is_a_no_op_without_linked_worktrees() {
    let (test_repository, repository) = committed_test_repository("worktree-prune-empty");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .worktree_prune()
        .required("prune empty worktree set");

    assert!(repository
        .worktrees()
        .required("list empty worktree set")
        .is_empty());
}

#[test]
fn worktree_remove_force_removes_a_valid_linked_worktree() {
    let (test_repository, repository) = committed_test_repository("worktree-remove-force");
    let linked_path = test_repository.path().with_file_name(format!(
        "{}-linked",
        test_repository
            .path()
            .file_name()
            .required("test repository has a directory name")
            .to_string_lossy()
    ));
    let worktree = repository
        .worktree("remove-force", &linked_path, None)
        .required("create linked worktree");
    drop(worktree);
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .worktree_remove_force(&linked_path)
        .required("force-remove linked worktree");

    assert!(!linked_path.exists());
    assert!(repository
        .worktrees()
        .required("list worktrees after force removal")
        .is_empty());
}

#[test]
fn worktree_remove_force_removes_a_populated_linked_worktree() {
    let (test_repository, repository) =
        committed_test_repository("worktree-remove-force-populated");
    let linked_path = test_repository.path().with_file_name(format!(
        "{}-linked",
        test_repository
            .path()
            .file_name()
            .required("test repository has a directory name")
            .to_string_lossy()
    ));
    let worktree = repository
        .worktree("remove-force-populated", &linked_path, None)
        .required("create linked worktree");
    drop(worktree);
    fs::write(linked_path.join("untracked.txt"), "untracked").required("populate linked worktree");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .worktree_remove_force(&linked_path)
        .required("force-remove populated linked worktree");

    assert!(!linked_path.exists());
    assert!(repository
        .worktrees()
        .required("list worktrees after populated force removal")
        .is_empty());
}

#[test]
fn worktree_remove_force_propagates_non_missing_input_resolution_error() {
    let (test_repository, _repository) =
        committed_test_repository("worktree-remove-force-invalid-input");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let invalid_path = Path::new("invalid\0worktree");

    let error = discovered
        .worktree_remove_force(invalid_path)
        .required_err("reject invalid worktree path");

    assert!(matches!(
        error,
        GitRepositoryError::Reference(details)
            if !details.code.eq_ignore_ascii_case("notfound")
                && details.code.starts_with("Io(")
    ));
}

#[test]
fn unknown_missing_path_preserves_missing_registered_worktree() {
    let (test_repository, repository) =
        committed_test_repository("worktree-remove-force-missing-unknown");
    let linked_path = test_repository.path().with_file_name(format!(
        "{}-missing",
        test_repository
            .path()
            .file_name()
            .required("test repository has a directory name")
            .to_string_lossy()
    ));
    let worktree = repository
        .worktree("remove-force-missing", &linked_path, None)
        .required("create missing registered worktree");
    drop(worktree);
    fs::remove_dir_all(&linked_path).required("remove registered worktree directory");

    let unknown_path = linked_path.with_file_name(format!(
        "{}-unknown",
        linked_path
            .file_name()
            .required("missing worktree has a directory name")
            .to_string_lossy()
    ));
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let error = discovered
        .worktree_remove_force(&unknown_path)
        .required_err("reject unknown missing worktree path");

    assert!(matches!(
        error,
        GitRepositoryError::Reference(details)
            if details.code == "NotFound"
                && details.message.contains("worktree not found")
    ));
    assert!(repository.find_worktree("remove-force-missing").is_ok());
}

#[test]
fn worktree_remove_force_rejects_an_unknown_path_without_mutation() {
    let (test_repository, repository) = committed_test_repository("worktree-remove-force-unknown");
    let linked_path = test_repository.path().with_file_name(format!(
        "{}-linked",
        test_repository
            .path()
            .file_name()
            .required("test repository has a directory name")
            .to_string_lossy()
    ));
    let worktree = repository
        .worktree("remove-force-unknown", &linked_path, None)
        .required("create linked worktree");
    drop(worktree);
    let unknown_path = linked_path.with_file_name(format!(
        "{}-missing",
        linked_path
            .file_name()
            .required("linked worktree has a directory name")
            .to_string_lossy()
    ));
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let error = discovered
        .worktree_remove_force(&unknown_path)
        .required_err("reject unknown worktree path");

    assert!(matches!(
        error,
        GitRepositoryError::Reference(details)
            if details.code == "NotFound"
                && details.message.contains("worktree not found")
    ));
    assert!(linked_path.is_dir());
    assert!(repository.find_worktree("remove-force-unknown").is_ok());
    fs::remove_dir_all(&linked_path).required("remove linked worktree directory");
}
