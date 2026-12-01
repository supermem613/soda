use super::*;

#[test]
fn is_ancestor_rejects_missing_and_non_commit_inputs() {
    let (test_repository, repository) = committed_test_repository("is-ancestor-invalid-input");
    let commit = repository
        .head()
        .required("read is-ancestor valid commit")
        .target()
        .required("read is-ancestor valid commit target");
    let blob = repository
        .blob(b"not a commit")
        .required("create is-ancestor non-commit input");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create is-ancestor missing input");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let missing_error = discovered
        .is_ancestor(missing, commit)
        .required_err("missing is-ancestor input must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let non_commit_error = discovered
        .is_ancestor(blob, commit)
        .required_err("non-commit is-ancestor input must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn rev_list_count_returns_commit_distance_without_changing_head_or_references() {
    let (test_repository, repository) = committed_test_repository("rev-list-count-relationships");
    let root = repository
        .head()
        .required("read rev-list-count root")
        .target()
        .required("read rev-list-count root target");
    let root_commit = repository
        .find_commit(root)
        .required("find rev-list-count root commit");
    let tree = root_commit.tree().required("read rev-list-count root tree");
    let signature =
        Signature::now("Soda Test", "soda-test@example.invalid").required("create test signature");
    let linear = repository
        .commit(
            None,
            &signature,
            &signature,
            "rev-list-count linear",
            &tree,
            &[&root_commit],
        )
        .required("create rev-list-count linear commit");
    let linear_commit = repository
        .find_commit(linear)
        .required("find rev-list-count linear commit");
    let linear_tip = repository
        .commit(
            None,
            &signature,
            &signature,
            "rev-list-count linear tip",
            &tree,
            &[&linear_commit],
        )
        .required("create rev-list-count linear tip");
    let divergent = repository
        .commit(
            None,
            &signature,
            &signature,
            "rev-list-count divergent",
            &tree,
            &[&root_commit],
        )
        .required("create rev-list-count divergent commit");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = discovered.info().head.clone();
    let before_head_name = discovered.info().head_name.clone();
    let before_references = discovered
        .list_references("refs/")
        .required("read rev-list-count references before");

    assert_eq!(
        discovered
            .rev_list_count(root, root)
            .required("count equal rev-list-count commits"),
        0
    );
    assert_eq!(
        discovered
            .rev_list_count(root, linear_tip)
            .required("count linear rev-list-count commits"),
        2
    );
    assert_eq!(
        discovered
            .rev_list_count(linear, divergent)
            .required("count divergent rev-list-count commits"),
        1
    );
    assert_eq!(discovered.info().head, before_head);
    assert_eq!(discovered.info().head_name, before_head_name);
    assert_eq!(
        discovered
            .list_references("refs/")
            .required("read rev-list-count references after"),
        before_references
    );
    drop(tree);
    drop(linear_commit);
    drop(root_commit);
    drop(repository);
}

#[test]
fn rev_list_count_rejects_missing_and_non_commit_inputs() {
    let (test_repository, repository) = committed_test_repository("rev-list-count-invalid-input");
    let commit = repository
        .head()
        .required("read rev-list-count valid commit")
        .target()
        .required("read rev-list-count valid commit target");
    let blob = repository
        .blob(b"not a commit")
        .required("create rev-list-count non-commit input");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create rev-list-count missing input");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let missing_error = discovered
        .rev_list_count(missing, commit)
        .required_err("missing rev-list-count input must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let non_commit_error = discovered
        .rev_list_count(blob, commit)
        .required_err("non-commit rev-list-count input must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn local_config_returns_a_value_from_the_repository_common_directory() {
    let test_repository = TestRepository::new("local-config-present");
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    repository
        .config()
        .required("read repository config")
        .set_str("soda.local.test", "local-value")
        .required("set local config value");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .local_config_value("soda.local.test")
            .required("read local config value"),
        Some("local-value".to_owned())
    );
}

#[test]
fn local_config_returns_none_for_a_missing_key() {
    let test_repository = TestRepository::new("local-config-missing");
    Repository::init(test_repository.path()).required("initialize repository");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .local_config_value("soda.local.missing")
            .required("read missing local config value"),
        None
    );
}

#[test]
fn origin_url_returns_the_configured_repository_origin() {
    let test_repository = TestRepository::new("origin-url-present");
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    repository
        .config()
        .required("read repository config")
        .set_str("remote.origin.url", "https://example.invalid/soda.git")
        .required("set repository origin URL");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .origin_url()
            .required("read repository origin URL"),
        Some("https://example.invalid/soda.git".to_owned())
    );
}

#[test]
fn origin_url_returns_none_when_the_repository_origin_is_missing() {
    let test_repository = TestRepository::new("origin-url-missing");
    Repository::init(test_repository.path()).required("initialize repository");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .origin_url()
            .required("read missing repository origin URL"),
        None
    );
}

#[test]
fn origin_url_does_not_modify_repository_configuration() {
    let test_repository = TestRepository::new("origin-url-read-only");
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    repository
        .config()
        .required("read repository config")
        .set_str("remote.origin.url", "https://example.invalid/soda.git")
        .required("set repository origin URL");
    let config_path = repository.commondir().join("config");
    let before = fs::read(&config_path).required("read repository configuration before lookup");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .origin_url()
        .required("read repository origin URL");

    assert_eq!(
        fs::read(&config_path).required("read repository configuration after lookup"),
        before
    );
}

#[test]
fn local_config_entry_returns_value_and_common_directory_origin() {
    let test_repository = TestRepository::new("local-config-entry-present");
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    repository
        .config()
        .required("read repository config")
        .set_str("soda.local.entry", "entry-value")
        .required("set local config entry");
    let source_path = repository.commondir().join("config");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .local_config_entry("soda.local.entry")
            .required("read local config entry"),
        Some(GitConfigEntry {
            key: "soda.local.entry".to_owned(),
            value: Some("entry-value".to_owned()),
            source_path,
        })
    );
}

#[test]
fn local_config_entry_preserves_an_explicit_empty_value() {
    let test_repository = TestRepository::new("local-config-entry-empty");
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    repository
        .config()
        .required("read repository config")
        .set_str("soda.local.entry.empty", "")
        .required("set empty local config entry");
    let source_path = repository.commondir().join("config");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .local_config_entry("soda.local.entry.empty")
            .required("read empty local config entry"),
        Some(GitConfigEntry {
            key: "soda.local.entry.empty".to_owned(),
            value: Some(String::new()),
            source_path,
        })
    );
}

#[test]
fn local_config_entry_returns_none_for_a_valueless_key() {
    let test_repository = TestRepository::new("local-config-entry-valueless");
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    let config_path = repository.commondir().join("config");
    let mut config = fs::read_to_string(&config_path).required("read repository config");
    config.push_str("\n[soda]\n\tvalueless\n");
    fs::write(&config_path, config).required("write valueless local config entry");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .local_config_entry("soda.valueless")
            .required("read valueless local config entry")
            .map(|entry| entry.value),
        Some(None)
    );
}

#[test]
fn local_config_entry_returns_none_for_a_missing_key() {
    let test_repository = TestRepository::new("local-config-entry-missing");
    Repository::init(test_repository.path()).required("initialize repository");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .local_config_entry("soda.local.entry.missing")
            .required("read missing local config entry"),
        None
    );
}

#[test]
fn local_config_reports_an_invalid_repository_config() {
    let test_repository = TestRepository::new("local-config-invalid");
    Repository::init(test_repository.path()).required("initialize repository");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    fs::write(
        test_repository.path().join(".git").join("config"),
        "[core\n",
    )
    .required("write invalid repository config");

    let error = discovered
        .local_config_value("soda.local.test")
        .required_err("invalid repository config must fail");

    assert!(matches!(
        error,
        GitRepositoryError::Config(details) if !details.message.is_empty()
    ));
}

#[test]
fn local_config_entries_returns_sorted_last_wins_values_and_value_states() {
    let test_repository = TestRepository::new("local-config-entries-values");
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    let source_path = repository.commondir().join("config");
    fs::write(
        &source_path,
        "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n\tlogallrefupdates = true\n[soda]\n\tZeta = zeta-value\n\talpha = alpha-value\n\tDuplicate = first-value\n\tduplicate = second-value\n\tempty =\n\tvalueless\n",
    )
    .required("write local config entries");
    drop(repository);
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let entries = discovered
        .local_config_entries()
        .required("read local config entries");

    assert_eq!(
        entries
            .iter()
            .map(|entry| (entry.key.as_str(), entry.value.as_deref()))
            .collect::<Vec<_>>(),
        vec![
            ("core.bare", Some("false")),
            ("core.filemode", Some("true")),
            ("core.logallrefupdates", Some("true")),
            ("core.repositoryformatversion", Some("0")),
            ("soda.alpha", Some("alpha-value")),
            ("soda.duplicate", Some("second-value")),
            ("soda.empty", Some("")),
            ("soda.valueless", None),
            ("soda.zeta", Some("zeta-value")),
        ]
    );
    assert!(entries.iter().all(|entry| entry.source_path == source_path));
}

#[test]
fn local_config_entries_returns_a_config_error_for_a_missing_file() {
    let test_repository = TestRepository::new("local-config-entries-missing");
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    let source_path = repository.commondir().join("config");
    drop(repository);
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    fs::remove_file(source_path).required("remove local config");

    let error = discovered
        .local_config_entries()
        .required_err("missing local config must fail");

    assert!(matches!(
        error,
        GitRepositoryError::Config(details) if !details.message.is_empty()
    ));
}

#[test]
fn local_config_entries_returns_a_config_error_for_an_invalid_file() {
    let test_repository = TestRepository::new("local-config-entries-invalid");
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    let source_path = repository.commondir().join("config");
    drop(repository);
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    fs::write(source_path, "[core\n").required("write invalid local config");

    let error = discovered
        .local_config_entries()
        .required_err("invalid local config must fail");

    assert!(matches!(
        error,
        GitRepositoryError::Config(details) if !details.message.is_empty()
    ));
}

#[test]
fn commit_log_orders_commits_and_honors_start_and_limit() {
    let (test_repository, repository) = committed_test_repository("commit-log-order");
    let first = repository
        .head()
        .required("read first test HEAD")
        .target()
        .required("read first test HEAD target");
    commit_file(&repository, "tracked.txt", "second");
    let second = repository
        .head()
        .required("read second test HEAD")
        .target()
        .required("read second test HEAD target");
    commit_file(&repository, "tracked.txt", "third");
    let third = repository
        .head()
        .required("read third test HEAD")
        .target()
        .required("read third test HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let commits = discovered
        .list_commits(None, 10)
        .required("list commits from HEAD");
    assert_eq!(
        commits.iter().map(|commit| commit.oid).collect::<Vec<_>>(),
        vec![third, second, first]
    );
    assert_eq!(commits[0].parent_oids, vec![second]);
    assert_eq!(commits[0].message, "test");
    assert_eq!(commits[0].summary, "test");
    assert_eq!(commits[0].author.name, "Soda Test");
    assert_eq!(commits[0].author.email, "soda-test@example.invalid");
    assert_eq!(commits[0].committer.name, "Soda Test");
    assert_eq!(commits[0].committer.email, "soda-test@example.invalid");

    let from_second = discovered
        .list_commits(Some(second), 10)
        .required("list commits from explicit start");
    assert_eq!(
        from_second
            .iter()
            .map(|commit| commit.oid)
            .collect::<Vec<_>>(),
        vec![second, first]
    );
    let limited = discovered
        .list_commits(None, 2)
        .required("list commits with a limit");
    assert_eq!(
        limited.iter().map(|commit| commit.oid).collect::<Vec<_>>(),
        vec![third, second]
    );
    drop(repository);
}

#[test]
fn commit_log_zero_limit_returns_empty_without_reading_head() {
    let test_repository = TestRepository::new("commit-log-zero-limit");
    Repository::init(test_repository.path()).required("initialize repository");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert!(discovered
        .list_commits(None, 0)
        .required("list zero commits")
        .is_empty());
}

#[test]
fn commit_log_rejects_missing_and_non_commit_starts() {
    let (test_repository, repository) = committed_test_repository("commit-log-invalid-start");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing object ID");

    let missing_error = discovered
        .list_commits(Some(missing), 1)
        .required_err("missing commit start must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let blob = repository
        .blob(b"not a commit")
        .required("create blob object");
    let non_commit_error = discovered
        .list_commits(Some(blob), 1)
        .required_err("non-commit start must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn commit_log_rejects_an_unborn_head() {
    let test_repository = TestRepository::new("commit-log-unborn");
    Repository::init(test_repository.path()).required("initialize repository");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let error = discovered
        .list_commits(None, 1)
        .required_err("unborn HEAD must fail");
    assert!(matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "UnbornHead"
    ));
}

#[test]
fn count_commits_counts_explicit_start_and_head_without_mutating_refs() {
    let (test_repository, repository) = committed_test_repository("count-commits-valid");
    commit_file(&repository, "tracked.txt", "second");
    let second = repository
        .head()
        .required("read second count-commits HEAD")
        .target()
        .required("read second count-commits HEAD target");
    commit_file(&repository, "tracked.txt", "third");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = discovered.info().head.clone();
    let before_head_name = discovered.info().head_name.clone();
    let before_references = discovered
        .list_references("refs/")
        .required("read count-commits references before");

    assert_eq!(
        discovered
            .count_commits(Some(second))
            .required("count commits from explicit start"),
        2
    );
    assert_eq!(
        discovered
            .count_commits(None)
            .required("count commits from HEAD"),
        3
    );
    assert_eq!(discovered.info().head, before_head);
    assert_eq!(discovered.info().head_name, before_head_name);
    assert_eq!(
        discovered
            .list_references("refs/")
            .required("read count-commits references after"),
        before_references
    );
}

#[test]
fn count_commits_rejects_missing_non_commit_and_unborn_head() {
    let (test_repository, repository) = committed_test_repository("count-commits-invalid");
    let commit = repository
        .head()
        .required("read count-commits valid commit")
        .target()
        .required("read count-commits valid commit target");
    let blob = repository
        .blob(b"not a commit")
        .required("create count-commits non-commit");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create count-commits missing object ID");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let missing_error = discovered
        .count_commits(Some(missing))
        .required_err("missing count-commits start must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let non_commit_error = discovered
        .count_commits(Some(blob))
        .required_err("non-commit count-commits start must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    assert_eq!(
        discovered
            .count_commits(Some(commit))
            .required("count valid count-commits start"),
        1
    );
    drop(repository);

    let unborn_repository = TestRepository::new("count-commits-unborn");
    Repository::init(unborn_repository.path()).required("initialize unborn repository");
    let discovered_unborn =
        GitRepository::discover(unborn_repository.path()).required("discover unborn");
    let unborn_error = discovered_unborn
        .count_commits(None)
        .required_err("unborn count-commits HEAD must fail");
    assert!(matches!(
        unborn_error,
        GitRepositoryError::Reference(details) if details.code == "UnbornHead"
    ));
}

#[test]
fn first_commit_returns_root_of_linear_history() {
    let (test_repository, repository) = committed_test_repository("first-commit-root");
    let root = repository
        .head()
        .required("read first-commit root HEAD")
        .target()
        .required("read first-commit root HEAD target");
    commit_file(&repository, "tracked.txt", "second");
    commit_file(&repository, "tracked.txt", "third");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered.first_commit().required("find first commit"),
        Some(root)
    );
}

#[test]
fn first_commit_returns_last_root_from_merge_history() {
    let (test_repository, repository) = committed_test_repository("first-commit-merge-roots");
    let first_root = repository
        .head()
        .required("read first-commit merge HEAD")
        .peel_to_commit()
        .required("read first-commit merge root");
    let signature = Signature::new(
        "Soda Test",
        "soda-test@example.invalid",
        &git2::Time::new(1, 0),
    )
    .required("create first-commit merge side signature");
    let tree_id = repository
        .treebuilder(None)
        .required("create first-commit merge tree builder")
        .write()
        .required("write first-commit merge tree");
    let tree = repository
        .find_tree(tree_id)
        .required("find first-commit merge tree");
    let second_root = repository
        .commit(
            Some("refs/heads/first-commit-side"),
            &signature,
            &signature,
            "side root",
            &tree,
            &[],
        )
        .required("create first-commit merge side root");
    let second_root_commit = repository
        .find_commit(second_root)
        .required("find first-commit merge side root");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "merge roots",
            &tree,
            &[&first_root, &second_root_commit],
        )
        .required("create first-commit merge commit");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .first_commit()
            .required("find first commit from merge roots"),
        Some(second_root)
    );
}

#[test]
fn first_commit_does_not_mutate_refs_or_head() {
    let (test_repository, repository) = committed_test_repository("first-commit-state");
    commit_file(&repository, "tracked.txt", "second");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = discovered.info().head.clone();
    let before_head_name = discovered.info().head_name.clone();
    let before_references = discovered
        .list_references("refs/")
        .required("read first-commit references before");

    discovered
        .first_commit()
        .required("find first commit without mutation");

    assert_eq!(discovered.info().head, before_head);
    assert_eq!(discovered.info().head_name, before_head_name);
    assert_eq!(
        discovered
            .list_references("refs/")
            .required("read first-commit references after"),
        before_references
    );
}

#[test]
fn first_commit_rejects_an_unborn_head() {
    let test_repository = TestRepository::new("first-commit-unborn");
    Repository::init(test_repository.path()).required("initialize repository");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let error = discovered
        .first_commit()
        .required_err("unborn first-commit HEAD must fail");
    assert!(matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "UnbornHead"
    ));
}

#[test]
fn first_commit_rejects_a_non_commit_head_object() {
    let (test_repository, repository) = committed_test_repository("first-commit-invalid");
    let branch = repository
        .head()
        .required("read first-commit invalid HEAD")
        .name()
        .required("read first-commit invalid HEAD name")
        .to_owned();
    let blob = repository
        .blob(b"not a commit")
        .required("create first-commit non-commit");
    repository
        .reference(&branch, blob, true, "set invalid first-commit HEAD")
        .required("set invalid first-commit HEAD");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let error = discovered
        .first_commit()
        .required_err("non-commit first-commit HEAD must fail");
    assert!(matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
}

#[test]
fn tree_listing_returns_all_nested_entries_in_path_order_with_metadata() {
    let (test_repository, repository) = committed_test_repository("tree-listing-order");
    commit_file(&repository, "z.txt", "z");
    fs::create_dir_all(
        repository
            .workdir()
            .required("test repository has a worktree")
            .join("nested"),
    )
    .required("create nested test directory");
    commit_file(&repository, "nested/b.txt", "b");
    commit_file(&repository, "nested/a.txt", "a");
    commit_file(&repository, "a.txt", "a-root");
    let head = repository
        .head()
        .required("read tree-listing test HEAD")
        .target()
        .required("read tree-listing test HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let entries = discovered.list_tree(head).required("list commit tree");

    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        vec!["a.txt", "nested", "nested/a.txt", "nested/b.txt", "z.txt",]
    );
    assert_eq!(entries[0].mode, 0o100644);
    assert_eq!(entries[0].kind, Some(git2::ObjectType::Blob));
    assert_eq!(entries[1].mode, 0o040000);
    assert_eq!(entries[1].kind, Some(git2::ObjectType::Tree));
    assert_eq!(entries[2].mode, 0o100644);
    assert_eq!(entries[2].kind, Some(git2::ObjectType::Blob));
    assert_eq!(entries[3].mode, 0o100644);
    assert_eq!(entries[3].kind, Some(git2::ObjectType::Blob));
    assert_eq!(entries[4].mode, 0o100644);
    assert_eq!(entries[4].kind, Some(git2::ObjectType::Blob));

    assert_eq!(
        entries
            .iter()
            .find(|entry| entry.path == "nested/a.txt")
            .required("find nested file entry")
            .oid,
        repository
            .blob(b"a")
            .required("create expected nested blob")
    );
    drop(repository);
}

#[test]
fn tree_listing_rejects_missing_and_non_commit_objects() {
    let (test_repository, repository) = committed_test_repository("tree-listing-invalid");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing object ID");

    let missing_error = discovered
        .list_tree(missing)
        .required_err("missing tree-listing start must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let blob = repository
        .blob(b"not a commit")
        .required("create non-commit tree-listing object");
    let non_commit_error = discovered
        .list_tree(blob)
        .required_err("non-commit tree-listing start must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn tree_path_returns_nested_file_and_directory_entries() {
    let (test_repository, repository) = committed_test_repository("tree-path-entries");
    fs::create_dir_all(
        repository
            .workdir()
            .required("test repository has a worktree")
            .join("nested"),
    )
    .required("create nested test directory");
    commit_file(&repository, "nested/file.txt", "contents");
    let head = repository
        .head()
        .required("read tree-path test HEAD")
        .target()
        .required("read tree-path test HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let file = discovered
        .tree_path(head, Path::new("nested/file.txt"))
        .required("look up nested file")
        .required("nested file entry must exist");
    assert_eq!(file.path, "nested/file.txt");
    assert_eq!(
        file.oid,
        repository
            .blob(b"contents")
            .required("create expected blob")
    );
    assert_eq!(file.mode, 0o100644);
    assert_eq!(file.kind, Some(git2::ObjectType::Blob));

    let directory = discovered
        .tree_path(head, Path::new("nested"))
        .required("look up nested directory")
        .required("nested directory entry must exist");
    assert_eq!(directory.path, "nested");
    assert_eq!(directory.mode, 0o040000);
    assert_eq!(directory.kind, Some(git2::ObjectType::Tree));
    drop(repository);
}

#[test]
fn tree_path_returns_none_for_a_missing_entry() {
    let (test_repository, repository) = committed_test_repository("tree-path-missing");
    let head = repository
        .head()
        .required("read tree-path missing-entry HEAD")
        .target()
        .required("read tree-path missing-entry HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert!(discovered
        .tree_path(head, Path::new("missing/file.txt"))
        .required("look up missing tree path")
        .is_none());
    drop(repository);
}

#[test]
fn tree_path_rejects_missing_and_non_commit_objects() {
    let (test_repository, repository) = committed_test_repository("tree-path-invalid");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing object ID");

    let missing_error = discovered
        .tree_path(missing, Path::new("file.txt"))
        .required_err("missing tree-path start must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let blob = repository
        .blob(b"not a commit")
        .required("create non-commit tree-path object");
    let non_commit_error = discovered
        .tree_path(blob, Path::new("file.txt"))
        .required_err("non-commit tree-path start must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn lookup_tree_entries_at_batch_returns_sorted_unique_typed_entries_and_preserves_refs() {
    let (test_repository, repository) = committed_test_repository("lookup-tree-entries-at-batch");
    fs::create_dir_all(
        repository
            .workdir()
            .required("test repository has a worktree")
            .join("nested"),
    )
    .required("create nested test directory");
    commit_file(&repository, "nested/file.txt", "contents");
    let head = repository
        .head()
        .required("read lookup-tree-entries-at-batch HEAD")
        .target()
        .required("read lookup-tree-entries-at-batch HEAD target");
    let expected_blob = repository
        .blob(b"contents")
        .required("create expected lookup-tree-entries-at-batch blob");
    let expected_directory = repository
        .find_commit(head)
        .required("find lookup-tree-entries-at-batch commit")
        .tree()
        .required("read lookup-tree-entries-at-batch tree")
        .get_path(Path::new("nested"))
        .required("find lookup-tree-entries-at-batch directory")
        .id();
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = discovered.info().head.clone();
    let before_head_name = discovered.info().head_name.clone();
    let before_references = discovered
        .list_references("refs/")
        .required("read lookup-tree-entries-at-batch references before");

    assert!(discovered
        .lookup_tree_entries_at_batch(head, &[])
        .required("look up an empty tree-entry batch")
        .is_empty());

    let paths = vec![
        PathBuf::from("nested/file.txt"),
        PathBuf::from("missing.txt"),
        PathBuf::from("nested"),
        PathBuf::from("nested/file.txt"),
        PathBuf::from("a-missing.txt"),
    ];
    let result = discovered
        .lookup_tree_entries_at_batch(head, &paths)
        .required("look up tree entries at commit in a batch");

    assert_eq!(
        result.keys().cloned().collect::<Vec<_>>(),
        vec![
            PathBuf::from("a-missing.txt"),
            PathBuf::from("missing.txt"),
            PathBuf::from("nested"),
            PathBuf::from("nested/file.txt"),
        ]
    );
    assert_eq!(result.len(), 4);
    assert_eq!(
        result[Path::new("nested/file.txt")],
        Some(GitTreeEntry {
            path: "nested/file.txt".to_owned(),
            oid: expected_blob,
            mode: 0o100644,
            kind: Some(git2::ObjectType::Blob),
        })
    );
    assert_eq!(
        result[Path::new("nested")],
        Some(GitTreeEntry {
            path: "nested".to_owned(),
            oid: expected_directory,
            mode: 0o040000,
            kind: Some(git2::ObjectType::Tree),
        })
    );
    assert_eq!(result[Path::new("missing.txt")], None);
    assert_eq!(result[Path::new("a-missing.txt")], None);
    assert_eq!(discovered.info().head, before_head);
    assert_eq!(discovered.info().head_name, before_head_name);
    assert_eq!(
        discovered
            .list_references("refs/")
            .required("read lookup-tree-entries-at-batch references after"),
        before_references
    );
    drop(repository);
}

#[test]
fn lookup_tree_entries_at_batch_rejects_missing_and_non_commit_objects() {
    let (test_repository, repository) =
        committed_test_repository("lookup-tree-entries-at-batch-invalid");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing lookup-tree-entries-at-batch object ID");

    let missing_error = discovered
        .lookup_tree_entries_at_batch(missing, &[PathBuf::from("file.txt")])
        .required_err("missing lookup-tree-entries-at-batch commit must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let blob = repository
        .blob(b"not a commit")
        .required("create non-commit lookup-tree-entries-at-batch object");
    let non_commit_error = discovered
        .lookup_tree_entries_at_batch(blob, &[PathBuf::from("file.txt")])
        .required_err("non-commit lookup-tree-entries-at-batch start must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn lookup_blob_at_returns_blob_oid_and_none_for_directories_and_missing_paths() {
    let (test_repository, repository) = committed_test_repository("lookup-blob-at-entries");
    fs::create_dir_all(
        repository
            .workdir()
            .required("test repository has a worktree")
            .join("nested"),
    )
    .required("create nested test directory");
    commit_file(&repository, "nested/file.txt", "contents");
    let head = repository
        .head()
        .required("read lookup-blob-at HEAD")
        .target()
        .required("read lookup-blob-at HEAD target");
    let expected_blob = repository
        .blob(b"contents")
        .required("create expected lookup-blob-at blob");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = discovered.info().head.clone();
    let before_head_name = discovered.info().head_name.clone();
    let before_references = discovered
        .list_references("refs/")
        .required("read lookup-blob-at references before");

    assert_eq!(
        discovered
            .lookup_blob_at(head, Path::new("nested/file.txt"))
            .required("look up blob at commit"),
        Some(expected_blob)
    );
    assert_eq!(
        discovered
            .lookup_blob_at(head, Path::new("nested"))
            .required("look up directory at commit"),
        None
    );
    assert_eq!(
        discovered
            .lookup_blob_at(head, Path::new("missing/file.txt"))
            .required("look up missing path at commit"),
        None
    );
    assert_eq!(discovered.info().head, before_head);
    assert_eq!(discovered.info().head_name, before_head_name);
    assert_eq!(
        discovered
            .list_references("refs/")
            .required("read lookup-blob-at references after"),
        before_references
    );
    drop(repository);
}

#[test]
fn lookup_blob_at_rejects_missing_and_non_commit_objects() {
    let (test_repository, repository) = committed_test_repository("lookup-blob-at-invalid");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing lookup-blob-at object ID");

    let missing_error = discovered
        .lookup_blob_at(missing, Path::new("file.txt"))
        .required_err("missing lookup-blob-at commit must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let blob = repository
        .blob(b"not a commit")
        .required("create non-commit lookup-blob-at object");
    let non_commit_error = discovered
        .lookup_blob_at(blob, Path::new("file.txt"))
        .required_err("non-commit lookup-blob-at start must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn head_blob_reads_exact_bytes_and_returns_none_for_missing_paths() {
    let (test_repository, repository) = committed_test_repository("head-blob-basic");
    commit_file(&repository, "tracked.txt", "stored bytes\0exact");
    let expected_head = repository
        .head()
        .required("read head-blob HEAD")
        .target()
        .required("read head-blob HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered.head_commit().required("resolve head commit"),
        expected_head
    );
    assert_eq!(
        discovered
            .read_blob_at_head(Path::new("tracked.txt"))
            .required("read HEAD blob"),
        Some(b"stored bytes\0exact".to_vec())
    );
    assert_eq!(
        discovered
            .read_blob_at_head(Path::new("missing.txt"))
            .required("read missing HEAD blob"),
        None
    );
    drop(repository);
}

#[test]
fn head_blob_rejects_invalid_and_unborn_heads() {
    let unborn_repository = TestRepository::new("head-blob-unborn");
    Repository::init(unborn_repository.path()).required("initialize unborn repository");
    let discovered_unborn =
        GitRepository::discover(unborn_repository.path()).required("discover unborn");

    let unborn_error = discovered_unborn
        .read_blob_at_head(Path::new("tracked.txt"))
        .required_err("unborn HEAD blob must fail");
    assert!(matches!(
        unborn_error,
        GitRepositoryError::Reference(details) if details.code == "UnbornHead"
    ));

    let (test_repository, repository) = committed_test_repository("head-blob-invalid");
    let branch = repository
        .head()
        .required("read invalid head-blob HEAD")
        .name()
        .required("read invalid head-blob HEAD name")
        .to_owned();
    let blob = repository
        .blob(b"not a commit")
        .required("create invalid head-blob HEAD object");
    repository
        .reference(&branch, blob, true, "set invalid head-blob HEAD")
        .required("set invalid head-blob HEAD");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let invalid_error = discovered
        .read_blob_at_head(Path::new("tracked.txt"))
        .required_err("invalid HEAD blob must fail");
    assert!(matches!(
        invalid_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}
