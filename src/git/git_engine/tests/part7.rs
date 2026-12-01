use super::*;

#[test]
fn merge_ff_only_updates_an_attached_head_and_hard_resets_the_worktree() {
    let (test_repository, repository) = committed_test_repository("merge-ff-only-attached");
    commit_file(&repository, "tracked.txt", "base");
    let current = repository
        .head()
        .required("read attached merge current HEAD")
        .target()
        .required("attached merge current HEAD has a target");
    let target = child_commit(&repository, current, "target");
    let branch_name = repository
        .head()
        .required("read attached merge branch")
        .name()
        .required("attached merge HEAD has a branch name")
        .to_owned();
    fs::write(test_repository.path().join("tracked.txt"), "staged")
        .required("write attached merge staged change");
    let mut index = repository.index().required("read attached merge index");
    index
        .add_path(Path::new("tracked.txt"))
        .required("stage attached merge change");
    index.write().required("write attached merge index");
    fs::write(test_repository.path().join("tracked.txt"), "working")
        .required("write attached merge working change");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .merge_ff_only(target)
        .required("merge attached fast-forward");

    assert!(!repository
        .head_detached()
        .required("read attached merge HEAD state"));
    assert_eq!(
        repository
            .head()
            .required("read attached merge HEAD")
            .name()
            .required("attached merge HEAD has a name"),
        branch_name
    );
    assert_eq!(
        repository
            .head()
            .required("read attached merge target")
            .target(),
        Some(target)
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read attached merge worktree"),
        "target"
    );
    assert!(discovered
        .worktree_status()
        .required("read attached merge status")
        .is_empty());
}

#[test]
fn merge_ff_only_updates_a_detached_head_without_moving_its_branch() {
    let (test_repository, repository) = committed_test_repository("merge-ff-only-detached");
    commit_file(&repository, "tracked.txt", "base");
    let current = repository
        .head()
        .required("read detached merge current HEAD")
        .target()
        .required("detached merge current HEAD has a target");
    let branch_name = repository
        .head()
        .required("read detached merge branch")
        .name()
        .required("detached merge branch has a name")
        .to_owned();
    let target = child_commit(&repository, current, "target");
    repository
        .set_head_detached(current)
        .required("detach merge test HEAD");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .merge_ff_only(target)
        .required("merge detached fast-forward");

    assert!(repository
        .head_detached()
        .required("read detached merge HEAD state"));
    assert_eq!(
        repository
            .head()
            .required("read detached merge HEAD")
            .name()
            .required("detached merge HEAD has a name"),
        "HEAD"
    );
    assert_eq!(
        repository
            .head()
            .required("read detached merge target")
            .target(),
        Some(target)
    );
    assert_eq!(
        repository
            .find_reference(&branch_name)
            .required("read detached merge branch")
            .target(),
        Some(current)
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read detached merge worktree"),
        "target"
    );
    assert!(discovered
        .worktree_status()
        .required("read detached merge status")
        .is_empty());
}

#[test]
fn merge_ff_only_treats_an_equal_tip_as_a_no_op() {
    let (test_repository, repository) = committed_test_repository("merge-ff-only-equal");
    commit_file(&repository, "tracked.txt", "current");
    let current = repository
        .head()
        .required("read equal merge HEAD")
        .target()
        .required("equal merge HEAD has a target");
    fs::write(test_repository.path().join("tracked.txt"), "working")
        .required("write equal merge working change");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_status = discovered
        .worktree_status()
        .required("read equal merge status");

    discovered
        .merge_ff_only(current)
        .required("merge equal fast-forward");

    assert_eq!(
        repository
            .head()
            .required("read equal merge target")
            .target(),
        Some(current)
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read unchanged equal merge status"),
        before_status
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read unchanged equal merge worktree"),
        "working"
    );
}

#[test]
fn merge_ff_only_rejects_backward_and_divergent_targets_without_mutation() {
    let (test_repository, repository) = committed_test_repository("merge-ff-only-order");
    commit_file(&repository, "tracked.txt", "base");
    let base = repository
        .head()
        .required("read ordered merge base HEAD")
        .target()
        .required("ordered merge base HEAD has a target");
    let divergent = child_commit(&repository, base, "divergent");
    commit_file(&repository, "tracked.txt", "current");
    let current = repository
        .head()
        .required("read ordered merge current HEAD")
        .target()
        .required("ordered merge current HEAD has a target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_status = discovered
        .worktree_status()
        .required("read ordered merge status");

    for (target, label) in [(base, "backward"), (divergent, "divergent")] {
        let error = discovered
            .merge_ff_only(target)
            .required_err("non-fast-forward merge must fail");
        assert!(
            matches!(
                error,
                GitRepositoryError::Reference(details) if details.code == "FastForwardRequired"
            ),
            "{label} merge returned an unexpected error"
        );
        assert_eq!(
            repository
                .head()
                .required("read unchanged ordered merge HEAD")
                .target(),
            Some(current)
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read unchanged ordered merge status"),
            before_status
        );
    }
}

#[test]
fn merge_ff_only_rejects_invalid_targets_without_mutation() {
    let (test_repository, repository) = committed_test_repository("merge-ff-only-invalid");
    commit_file(&repository, "tracked.txt", "current");
    let current = repository
        .head()
        .required("read invalid merge HEAD")
        .target()
        .required("invalid merge HEAD has a target");
    let invalid = repository
        .blob(b"not a commit")
        .required("create invalid merge target");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing merge target");
    fs::write(test_repository.path().join("tracked.txt"), "working")
        .required("write invalid merge working change");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_status = discovered
        .worktree_status()
        .required("read invalid merge status");
    let before_contents = fs::read_to_string(test_repository.path().join("tracked.txt"))
        .required("read invalid merge worktree");

    for (target, expected_code) in [(invalid, "InvalidCommitStart"), (missing, "NotFound")] {
        let error = discovered
            .merge_ff_only(target)
            .required_err("invalid merge target must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == expected_code
        ));
        assert_eq!(
            repository
                .head()
                .required("read unchanged invalid merge HEAD")
                .target(),
            Some(current)
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read unchanged invalid merge status"),
            before_status
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read unchanged invalid merge worktree"),
            before_contents
        );
    }
}

#[test]
fn annotated_tag_creates_a_tag_object_at_committed_head() {
    let (test_repository, repository) = committed_test_repository("annotated-tag-head");
    let head_oid = repository
        .head()
        .required("read test HEAD")
        .target()
        .required("read test HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let signature = TagSignature {
        name: "Release Bot".to_owned(),
        email: "release@example.invalid".to_owned(),
        timestamp_seconds: 1_725_000_000,
        offset_minutes: -240,
    };

    let created = discovered
        .create_annotated_tag("v1.0.0", None, &signature, "release v1.0.0")
        .required("create annotated tag");

    assert_eq!(created.name, "refs/tags/v1.0.0");
    let tag_oid = created.target.required("read annotated tag object target");
    let tag = repository
        .find_tag(tag_oid)
        .required("read annotated tag object");
    assert_eq!(
        tag.target()
            .required("read annotated tag target")
            .peel_to_commit()
            .required("peel annotated tag target to commit")
            .id(),
        head_oid
    );
    assert_eq!(
        tag.message().required("read annotated tag message"),
        Some("release v1.0.0")
    );
    let tagger = tag.tagger().required("read annotated tag signature");
    assert_eq!(
        tagger.name().required("read annotated tagger name"),
        signature.name
    );
    assert_eq!(
        tagger.email().required("read annotated tagger email"),
        signature.email
    );
    assert_eq!(tagger.when().seconds(), signature.timestamp_seconds);
    assert_eq!(tagger.when().offset_minutes(), signature.offset_minutes);
}

#[test]
fn annotated_tag_preserves_an_explicit_target_and_signature() {
    let (test_repository, repository) = committed_test_repository("annotated-tag-target");
    let target = repository
        .head()
        .required("read test HEAD")
        .target()
        .required("read test HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let signature = TagSignature {
        name: "Snapshot Publisher".to_owned(),
        email: "publisher@example.invalid".to_owned(),
        timestamp_seconds: 1_700_000_123,
        offset_minutes: 330,
    };

    let created = discovered
        .create_annotated_tag(
            "before-release",
            Some(target),
            &signature,
            "annotated target",
        )
        .required("create annotated tag at explicit target");
    let tag_oid = created.target.required("read annotated tag object target");
    let tag = repository
        .find_tag(tag_oid)
        .required("read annotated tag object");

    assert_eq!(
        tag.target()
            .required("read annotated tag target")
            .peel_to_commit()
            .required("peel annotated tag target to commit")
            .id(),
        target
    );
    let tagger = tag.tagger().required("read annotated tag signature");
    assert_eq!(
        tagger.name().required("read annotated tagger name"),
        signature.name
    );
    assert_eq!(
        tagger.email().required("read annotated tagger email"),
        signature.email
    );
    assert_eq!(tagger.when().seconds(), signature.timestamp_seconds);
    assert_eq!(tagger.when().offset_minutes(), signature.offset_minutes);
}

#[test]
fn annotated_tag_rejects_duplicate_creation_without_overwriting_the_original() {
    let (test_repository, repository) = committed_test_repository("annotated-tag-duplicate");
    let target = repository
        .head()
        .required("read test HEAD")
        .target()
        .required("read test HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let signature = TagSignature {
        name: "Release Bot".to_owned(),
        email: "release@example.invalid".to_owned(),
        timestamp_seconds: 1_725_000_000,
        offset_minutes: 0,
    };
    let created = discovered
        .create_annotated_tag("stable", Some(target), &signature, "first")
        .required("create initial annotated tag");

    let error = discovered
        .create_annotated_tag("stable", Some(target), &signature, "second")
        .required_err("duplicate annotated tag must fail");

    assert!(matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "AlreadyExists"
    ));
    assert_eq!(
        discovered
            .resolve_reference("refs/tags/stable")
            .required("resolve original annotated tag")
            .target,
        created.target
    );
    drop(repository);
}

#[test]
fn annotated_tag_rejects_an_unborn_head_when_no_target_is_supplied() {
    let test_repository = TestRepository::new("annotated-tag-unborn");
    Repository::init(test_repository.path()).required("initialize repository");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let signature = TagSignature {
        name: "Release Bot".to_owned(),
        email: "release@example.invalid".to_owned(),
        timestamp_seconds: 1_725_000_000,
        offset_minutes: 0,
    };

    let error = discovered
        .create_annotated_tag("future", None, &signature, "future release")
        .required_err("unborn HEAD must reject implicit annotated tag target");

    assert!(matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "UnbornHead"
    ));
    assert!(discovered
        .list_references("refs/tags/")
        .required("list tags after unborn-head rejection")
        .is_empty());
}

fn normalized_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_start_matches("//?/")
        .trim_end_matches('/')
        .to_owned()
}

#[test]
fn discovers_nested_path_and_reports_committed_head_and_clean_state() {
    let test_repository = TestRepository::new("committed");
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    commit(&repository);
    let nested_path = test_repository.path().join("nested");
    fs::create_dir(&nested_path).required("create nested path");

    let discovered = GitRepository::discover(&nested_path).required("discover repository");
    let info: &RepositoryInfo = discovered.info();

    assert_eq!(
        normalized_path(&info.git_dir),
        normalized_path(
            &fs::canonicalize(test_repository.path().join(".git")).required("canonicalize git dir")
        )
    );
    let expected_worktree = normalized_path(
        &fs::canonicalize(test_repository.path()).required("canonicalize worktree"),
    );
    assert_eq!(
        info.worktree.as_deref().map(normalized_path),
        Some(expected_worktree)
    );
    assert!(!info.bare);
    assert_eq!(info.object_format, ObjectFormat::Sha1);
    let head = info.head.as_deref().required("committed HEAD is present");
    assert_eq!(head.len(), 40);
    assert!(head.chars().all(|character| character.is_ascii_hexdigit()));
    assert_eq!(info.state, RepositoryState::Clean);
}

#[test]
fn discovers_worktree_git_file_with_external_git_directory() {
    let (test_repository, repository) = committed_test_repository("discover-git-file");
    commit_file(&repository, "tracked.txt", "tracked");
    let linked_path = test_repository.path().with_file_name(format!(
        "{}-linked",
        test_repository
            .path()
            .file_name()
            .required("test repository has a directory name")
            .to_string_lossy()
    ));
    let worktree = repository
        .worktree("linked", &linked_path, None)
        .required("create linked worktree");
    let linked_repository = Repository::open(&linked_path).required("open linked worktree");
    let linked_head = linked_repository
        .head()
        .required("read linked worktree HEAD");
    let expected_head = linked_head
        .target()
        .required("linked worktree HEAD has a target")
        .to_string();
    let linked_detached = linked_repository
        .head_detached()
        .required("read linked worktree detached state");
    let expected_head_name = (!linked_detached).then(|| {
        linked_head
            .name()
            .required("linked worktree HEAD has a name")
            .to_owned()
    });
    let expected_git_dir = normalized_path(
        &fs::canonicalize(linked_repository.path()).required("canonicalize linked git dir"),
    );
    let expected_worktree =
        normalized_path(&fs::canonicalize(&linked_path).required("canonicalize linked worktree"));
    let git_file_contents =
        fs::read_to_string(linked_path.join(".git")).required("read linked worktree git file");
    let git_dir_reference = git_file_contents
        .strip_prefix("gitdir: ")
        .required("linked worktree git file has a gitdir entry")
        .trim();
    let git_dir_from_file = PathBuf::from(git_dir_reference);
    let git_dir_from_file = if git_dir_from_file.is_absolute() {
        git_dir_from_file
    } else {
        linked_path.join(git_dir_from_file)
    };
    assert_eq!(
        normalized_path(
            &fs::canonicalize(git_dir_from_file)
                .required("canonicalize git directory from git file"),
        ),
        expected_git_dir
    );
    assert!(linked_path.join(".git").is_file());
    drop(linked_head);
    drop(linked_repository);
    drop(worktree);
    drop(repository);

    let discovered = GitRepository::discover(&linked_path).required("discover linked worktree");
    let info = discovered.info();
    assert_eq!(normalized_path(&info.git_dir), expected_git_dir);
    assert_eq!(
        info.worktree.as_deref().map(normalized_path),
        Some(expected_worktree)
    );
    assert_eq!(info.head.as_deref(), Some(expected_head.as_str()));
    assert_eq!(info.head_name, expected_head_name);
    assert_eq!(info.detached, linked_detached);
    assert!(!info.bare);
    assert_eq!(info.object_format, ObjectFormat::Sha1);

    drop(discovered);
    fs::remove_dir_all(&linked_path).required("remove linked worktree");
}

#[test]
fn discovers_unborn_head_without_error() {
    let test_repository = TestRepository::new("unborn");
    Repository::init(test_repository.path()).required("initialize repository");

    let discovered =
        GitRepository::discover(test_repository.path()).required("discover repository");

    assert_eq!(discovered.info().head, None);
    assert_eq!(discovered.info().state, RepositoryState::Clean);
}

#[test]
fn reset_hard_updates_an_attached_head_and_hard_resets_the_worktree() {
    let (test_repository, repository) = committed_test_repository("reset-hard-attached");
    commit_file(&repository, "tracked.txt", "base");
    let base = repository
        .head()
        .required("read reset base HEAD")
        .target()
        .required("reset base HEAD has a target");
    commit_file(&repository, "tracked.txt", "target");
    let target = repository
        .head()
        .required("read reset target HEAD")
        .target()
        .required("reset target HEAD has a target");
    let branch_name = repository
        .head()
        .required("read attached reset HEAD")
        .name()
        .required("attached reset HEAD has a name")
        .to_owned();
    fs::write(test_repository.path().join("tracked.txt"), "staged")
        .required("write staged reset change");
    let mut index = repository.index().required("read reset index");
    index
        .add_path(Path::new("tracked.txt"))
        .required("stage reset change");
    index.write().required("write reset index");
    fs::write(test_repository.path().join("tracked.txt"), "working")
        .required("write working reset change");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .reset_hard(base)
        .required("reset attached HEAD to base");

    assert_eq!(
        repository
            .head()
            .required("read reset attached HEAD")
            .name()
            .required("reset attached HEAD has a name"),
        branch_name
    );
    assert!(!repository
        .head_detached()
        .required("read reset attached HEAD state"));
    assert_eq!(
        repository
            .head()
            .required("read reset attached target")
            .target(),
        Some(base)
    );
    assert_ne!(Some(base), Some(target));
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read reset worktree"),
        "base"
    );
    assert!(discovered
        .worktree_status()
        .required("read reset attached status")
        .is_empty());
}

#[test]
fn reset_hard_preserves_a_detached_head_and_hard_resets_the_worktree() {
    let (test_repository, repository) = committed_test_repository("reset-hard-detached");
    commit_file(&repository, "tracked.txt", "base");
    let base = repository
        .head()
        .required("read detached reset base HEAD")
        .target()
        .required("detached reset base HEAD has a target");
    commit_file(&repository, "tracked.txt", "target");
    let target = repository
        .head()
        .required("read detached reset target HEAD")
        .target()
        .required("detached reset target HEAD has a target");
    let branch_name = repository
        .head()
        .required("read original detached branch")
        .name()
        .required("original detached branch has a name")
        .to_owned();
    repository
        .set_head_detached(target)
        .required("detach reset test HEAD");
    fs::write(test_repository.path().join("tracked.txt"), "working")
        .required("write detached reset change");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .reset_hard(base)
        .required("reset detached HEAD to base");

    assert!(repository
        .head_detached()
        .required("read reset detached HEAD state"));
    assert_eq!(
        repository
            .head()
            .required("read reset detached HEAD")
            .name()
            .required("reset detached HEAD has a name"),
        "HEAD"
    );
    assert_eq!(
        repository
            .head()
            .required("read reset detached target")
            .target(),
        Some(base)
    );
    assert_eq!(
        repository
            .find_reference(&branch_name)
            .required("read original detached branch")
            .target(),
        Some(target)
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read detached reset worktree"),
        "base"
    );
    assert!(discovered
        .worktree_status()
        .required("read reset detached status")
        .is_empty());
}

#[test]
fn reset_hard_rejects_invalid_and_missing_targets_without_changing_repository_state() {
    let (test_repository, repository) = committed_test_repository("reset-hard-invalid-input");
    commit_file(&repository, "tracked.txt", "committed");
    fs::write(test_repository.path().join("tracked.txt"), "staged")
        .required("write rejected reset change");
    let mut index = repository.index().required("read rejected reset index");
    index
        .add_path(Path::new("tracked.txt"))
        .required("stage rejected reset change");
    index.write().required("write rejected reset index");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = repository
        .head()
        .required("read rejected reset HEAD")
        .target();
    let before_status = discovered
        .worktree_status()
        .required("read rejected reset status");
    let before_contents = fs::read_to_string(test_repository.path().join("tracked.txt"))
        .required("read rejected reset worktree");
    let invalid = repository
        .blob(b"not a commit")
        .required("create invalid reset target");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing reset target");

    let invalid_error = discovered
        .reset_hard(invalid)
        .required_err("non-commit reset target must fail");
    assert!(matches!(
        invalid_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    assert_eq!(
        repository
            .head()
            .required("read HEAD after invalid reset target")
            .target(),
        before_head
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read status after invalid reset target"),
        before_status
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read worktree after invalid reset target"),
        before_contents
    );

    let missing_error = discovered
        .reset_hard(missing)
        .required_err("missing reset target must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    assert_eq!(
        repository
            .head()
            .required("read HEAD after missing reset target")
            .target(),
        before_head
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read status after missing reset target"),
        before_status
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read worktree after missing reset target"),
        before_contents
    );
}

#[test]
fn rebase_abort_restores_head_worktree_and_index_and_clears_rebase_state() {
    let (test_repository, repository) = committed_test_repository("rebase-abort-success");
    commit_file(&repository, "tracked.txt", "base");
    let base = repository
        .head()
        .required("read rebase base HEAD")
        .target()
        .required("rebase base HEAD has a target");
    repository
        .reference(
            "refs/heads/topic",
            base,
            false,
            "create rebase topic branch",
        )
        .required("create rebase topic branch");
    commit_file(&repository, "upstream.txt", "upstream");
    let upstream = repository
        .head()
        .required("read rebase upstream HEAD")
        .target()
        .required("rebase upstream HEAD has a target");
    repository
        .set_head("refs/heads/topic")
        .required("switch to rebase topic branch");
    let base_commit = repository
        .find_commit(base)
        .required("find rebase topic base commit");
    let mut checkout = CheckoutBuilder::new();
    checkout.force().update_index(true);
    repository
        .checkout_tree(base_commit.as_object(), Some(&mut checkout))
        .required("checkout rebase topic base");
    commit_file(&repository, "topic.txt", "topic");
    let topic = repository
        .head()
        .required("read rebase topic HEAD")
        .target()
        .required("rebase topic HEAD has a target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_status = discovered
        .worktree_status()
        .required("read pre-rebase status");
    let before_index_entries = discovered
        .list_index_entries()
        .required("read pre-rebase index");

    let topic_reference = repository
        .find_reference("refs/heads/topic")
        .required("find rebase topic reference");
    let topic_annotated = repository
        .reference_to_annotated_commit(&topic_reference)
        .required("annotate rebase topic reference");
    let upstream_reference = repository
        .find_reference("refs/heads/master")
        .required("find rebase upstream reference");
    let upstream_annotated = repository
        .reference_to_annotated_commit(&upstream_reference)
        .required("annotate rebase upstream reference");
    let mut rebase = repository
        .rebase(
            Some(&topic_annotated),
            Some(&upstream_annotated),
            None,
            None,
        )
        .required("start on-disk rebase");
    rebase
        .next()
        .required("apply rebase operation")
        .required("rebase has a pending operation");
    drop(rebase);
    assert_ne!(repository.state(), git2::RepositoryState::Clean);

    discovered
        .rebase_abort()
        .required("abort in-progress rebase");

    assert_eq!(repository.state(), git2::RepositoryState::Clean);
    assert_eq!(
        repository
            .head()
            .required("read HEAD after rebase abort")
            .name()
            .required("HEAD after rebase abort has a name"),
        "refs/heads/topic"
    );
    assert_eq!(
        repository
            .head()
            .required("read target after rebase abort")
            .target(),
        Some(topic)
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read status after rebase abort"),
        before_status
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("topic.txt"))
            .required("read topic worktree after rebase abort"),
        "topic"
    );
    assert!(!test_repository.path().join("upstream.txt").exists());
    let refreshed_index = GitRepository::discover(test_repository.path())
        .required("rediscover after rebase abort repository")
        .list_index_entries()
        .required("read index after rebase abort");
    assert_eq!(refreshed_index, before_index_entries);
    assert_ne!(topic, upstream);
}

#[test]
fn rebase_abort_rejects_no_rebase_without_mutating_repository_state() {
    let (test_repository, repository) = committed_test_repository("rebase-abort-no-rebase");
    commit_file(&repository, "tracked.txt", "committed");
    fs::write(test_repository.path().join("tracked.txt"), "staged")
        .required("write no-rebase staged change");
    let mut index = repository.index().required("read no-rebase index");
    index
        .add_path(Path::new("tracked.txt"))
        .required("stage no-rebase change");
    index.write().required("write no-rebase index");
    fs::write(test_repository.path().join("tracked.txt"), "working")
        .required("write no-rebase working change");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = repository.head().required("read no-rebase HEAD").target();
    let before_status = discovered
        .worktree_status()
        .required("read no-rebase status");
    let before_index_tree = repository
        .index()
        .required("read no-rebase index tree")
        .write_tree()
        .required("write no-rebase index tree");
    let before_contents = fs::read_to_string(test_repository.path().join("tracked.txt"))
        .required("read no-rebase worktree");

    let error = discovered
        .rebase_abort()
        .required_err("abort without a rebase must fail");

    assert!(matches!(error, GitRepositoryError::Head(_)));
    assert_eq!(
        repository
            .head()
            .required("read no-rebase HEAD after rejection")
            .target(),
        before_head
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read no-rebase status after rejection"),
        before_status
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read no-rebase worktree after rejection"),
        before_contents
    );
    assert_eq!(
        repository
            .index()
            .required("read no-rebase index after rejection")
            .write_tree()
            .required("write no-rebase index tree after rejection"),
        before_index_tree
    );
}

#[test]
fn rebase_onto_head_rewrites_commits_onto_new_base() {
    let (test_repository, repository) = committed_test_repository("rebase-onto-head");
    commit_file(&repository, "base.txt", "base");
    let old_base = repository
        .head()
        .required("read HEAD before rebase")
        .target()
        .required("rebase old base has a target");
    commit_file(&repository, "new-base.txt", "new base");
    let new_base = repository
        .head()
        .required("read new rebase base HEAD")
        .target()
        .required("rebase new base has a target");
    repository
        .reference(
            "refs/heads/topic",
            old_base,
            false,
            "create rebase topic branch",
        )
        .required("create rebase topic branch");
    repository
        .set_head("refs/heads/topic")
        .required("switch to rebase topic branch");
    let old_base_commit = repository
        .find_commit(old_base)
        .required("find rebase old base commit");
    let mut checkout = CheckoutBuilder::new();
    checkout.force().update_index(true);
    repository
        .checkout_tree(old_base_commit.as_object(), Some(&mut checkout))
        .required("checkout rebase old base");
    commit_file(&repository, "topic.txt", "topic");
    let old_tip = repository
        .head()
        .required("read topic tip before rebase")
        .target()
        .required("topic tip before rebase has a target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let policy_path = test_repository.path().join(".sd").join("config.json");
    fs::create_dir_all(policy_path.parent().required("rebase policy directory"))
        .required("create rebase policy directory");
    fs::write(&policy_path, r#"{"version":1,"commit":{"blocked":"true"}}"#)
        .required("block rebase commits");
    let index_before = fs::read(repository.path().join("index")).required("read original index");
    let refusal = discovered
        .rebase_onto(new_base, old_base, "HEAD")
        .required_err("block direct native rebase");
    assert!(refusal.to_string().contains("commit.blocked=true"));
    assert_eq!(
        repository
            .head()
            .required("read refused rebase HEAD")
            .target(),
        Some(old_tip)
    );
    assert_eq!(repository.state(), git2::RepositoryState::Clean);
    assert_eq!(
        fs::read(repository.path().join("index")).required("read preserved index"),
        index_before
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("topic.txt"))
            .required("read preserved topic"),
        "topic"
    );
    fs::write(
        &policy_path,
        r#"{"version":1,"commit":{"blocked":"false"}}"#,
    )
    .required("allow native rebase");
    discovered
        .rebase_onto(new_base, old_base, "HEAD")
        .required("rebase HEAD onto new base");

    let rebased_tip = repository
        .head()
        .required("read topic tip after rebase")
        .target()
        .required("topic tip after rebase has a target");
    assert_ne!(rebased_tip, old_tip);
    assert_eq!(
        repository
            .find_commit(rebased_tip)
            .required("find rebased topic commit")
            .parent_id(0)
            .required("rebased topic has a parent"),
        new_base
    );
    assert_eq!(
        repository
            .find_commit(rebased_tip)
            .required("find rebased topic message")
            .message()
            .required("read rebased topic message"),
        "test"
    );
    assert_eq!(
        repository
            .find_reference("refs/heads/master")
            .required("find new base reference")
            .target(),
        Some(new_base)
    );
    assert_eq!(repository.state(), git2::RepositoryState::Clean);
}

#[test]
fn rebase_onto_named_branch_updates_only_that_branch() {
    let (test_repository, repository) = committed_test_repository("rebase-onto-named");
    commit_file(&repository, "base.txt", "base");
    let old_base = repository
        .head()
        .required("read named rebase old base")
        .target()
        .required("named rebase old base has a target");
    commit_file(&repository, "new-base.txt", "new base");
    let new_base = repository
        .head()
        .required("read named rebase new base")
        .target()
        .required("named rebase new base has a target");
    repository
        .reference(
            "refs/heads/topic",
            old_base,
            false,
            "create named rebase topic branch",
        )
        .required("create named rebase topic branch");
    repository
        .set_head("refs/heads/topic")
        .required("switch to named rebase topic branch");
    let old_base_commit = repository
        .find_commit(old_base)
        .required("find named rebase old base commit");
    let mut checkout = CheckoutBuilder::new();
    checkout.force().update_index(true);
    repository
        .checkout_tree(old_base_commit.as_object(), Some(&mut checkout))
        .required("checkout named rebase old base");
    commit_file(&repository, "topic.txt", "topic");
    let old_tip = repository
        .head()
        .required("read named topic tip before rebase")
        .target()
        .required("named topic tip before rebase has a target");
    repository
        .set_head("refs/heads/master")
        .required("restore named rebase HEAD");
    let new_base_commit = repository
        .find_commit(new_base)
        .required("find named rebase new base commit");
    checkout.force().update_index(true);
    repository
        .checkout_tree(new_base_commit.as_object(), Some(&mut checkout))
        .required("checkout named rebase new base");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .rebase_onto(new_base, old_base, "topic")
        .required("rebase named branch onto new base");

    let topic_tip = repository
        .find_reference("refs/heads/topic")
        .required("read named topic tip after rebase")
        .target()
        .required("named topic tip after rebase has a target");
    assert_ne!(topic_tip, old_tip);
    assert_eq!(
        repository
            .find_commit(topic_tip)
            .required("find named rebased topic commit")
            .parent_id(0)
            .required("named rebased topic has a parent"),
        new_base
    );
    assert_eq!(
        repository
            .head()
            .required("read HEAD after named branch rebase")
            .name()
            .required("HEAD after named branch rebase has a name"),
        "refs/heads/topic"
    );
    assert_eq!(
        repository
            .head()
            .required("read HEAD target after named branch rebase")
            .target(),
        Some(topic_tip)
    );
    assert_eq!(
        repository
            .find_reference("refs/heads/master")
            .required("read unrelated master reference after rebase")
            .target(),
        Some(new_base)
    );
    assert_eq!(repository.state(), git2::RepositoryState::Clean);
}

#[test]
fn rebase_onto_rejects_invalid_input_without_mutating_repository_state() {
    let (test_repository, repository) = committed_test_repository("rebase-onto-invalid");
    commit_file(&repository, "tracked.txt", "content");
    let before_head = repository
        .head()
        .required("read invalid rebase HEAD")
        .target();
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let invalid = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create invalid rebase object id");

    let error = discovered
        .rebase_onto(
            invalid,
            before_head
                .required("invalid rebase HEAD has a target")
                .to_owned(),
            "HEAD",
        )
        .required_err("invalid rebase input must fail");

    assert!(matches!(error, GitRepositoryError::Reference(_)));
    assert_eq!(
        repository
            .head()
            .required("read invalid rebase HEAD after rejection")
            .target(),
        before_head
    );
    assert_eq!(repository.state(), git2::RepositoryState::Clean);
}

#[test]
fn checkout_branch_updates_symbolic_head_index_and_worktree_from_detached_head() {
    let (test_repository, repository) = committed_test_repository("checkout-branch-success");
    commit_file(&repository, "tracked.txt", "base");
    let base = repository
        .head()
        .required("read checkout branch base HEAD")
        .target()
        .required("checkout branch base HEAD has a target");
    commit_file(&repository, "tracked.txt", "target");
    let target = repository
        .head()
        .required("read checkout branch target HEAD")
        .target()
        .required("checkout branch target HEAD has a target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    discovered
        .create_local_branch("feature", Some(base))
        .required("create checkout branch target");
    repository
        .set_head_detached(target)
        .required("detach checkout branch HEAD");
    fs::write(test_repository.path().join("tracked.txt"), "staged")
        .required("write checkout branch staged change");
    let mut index = repository.index().required("read checkout branch index");
    index
        .add_path(Path::new("tracked.txt"))
        .required("stage checkout branch change");
    index.write().required("write checkout branch index");
    fs::write(test_repository.path().join("tracked.txt"), "working")
        .required("write checkout branch working change");

    discovered
        .checkout_branch("feature")
        .required("checkout existing branch from detached HEAD");

    assert!(!repository
        .head_detached()
        .required("read checkout branch HEAD state"));
    assert_eq!(
        repository
            .head()
            .required("read checkout branch HEAD")
            .name()
            .required("checkout branch HEAD has a name"),
        "refs/heads/feature"
    );
    assert_eq!(
        repository
            .head()
            .required("read checkout branch target")
            .target(),
        Some(base)
    );
    assert_eq!(
        repository
            .find_reference("refs/heads/feature")
            .required("read checkout branch reference")
            .target(),
        Some(base)
    );
    assert_eq!(
        fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read checkout branch worktree"),
        "base"
    );
    let base_tree = repository
        .find_commit(base)
        .required("read checkout branch base commit")
        .tree()
        .required("read checkout branch base tree");
    let refreshed_index = GitRepository::discover(test_repository.path())
        .required("rediscover checkout branch repository")
        .list_index_entries()
        .required("read checkout branch replaced index");
    assert_eq!(
        refreshed_index
            .iter()
            .find(|entry| entry.path == "tracked.txt" && entry.stage == 0)
            .required("checkout branch replaced index has tracked file")
            .oid,
        base_tree
            .get_path(Path::new("tracked.txt"))
            .required("read checkout branch base tree file")
            .id()
    );
    assert!(discovered
        .worktree_status()
        .required("read checkout branch status")
        .is_empty());
}
