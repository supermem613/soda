use super::*;

#[test]
fn clean_committed_repository_has_empty_worktree_status() {
    let (test_repository, repository) = committed_test_repository("status-clean");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert!(discovered
        .worktree_status()
        .required("read worktree status")
        .is_empty());
    drop(repository);
}

#[test]
fn fast_clean_status_repository_marks_clean_entries_and_preserves_dirty_cr_ident_and_index() {
    let (test_repository, repository) = committed_test_repository("fast-clean-status");
    commit_file(&repository, "clean.txt", "clean lf line\n");
    commit_file(&repository, "modified.txt", "before\n");
    commit_file(&repository, "deleted.txt", "gone\n");
    commit_file(&repository, "crlf.txt", "line\r\n");
    commit_file(
        &repository,
        "ident.txt",
        "$Id: 0123456789abcdef0123456789abcdef01234567 $\n",
    );

    // WHY: Zero index stat cache via clear + read_tree to force stat misses on every tracked entry.
    let head_tree = repository
        .head()
        .required("head")
        .peel_to_tree()
        .required("head tree");
    let mut index = repository.index().required("open index");
    index.clear().required("clear index");
    index.read_tree(&head_tree).required("read head tree");
    index.write().required("write zeroed stat index");
    drop(index);
    drop(head_tree);

    fs::write(test_repository.path().join("modified.txt"), "after\n").required("modify file");
    fs::remove_file(test_repository.path().join("deleted.txt")).required("delete file");
    fs::write(test_repository.path().join("untracked.txt"), "new\n").required("untracked file");
    fs::write(test_repository.path().join("staged.txt"), "staged\n").required("staged file");
    let mut index = repository.index().required("reopen index");
    index
        .add_path(Path::new("staged.txt"))
        .required("stage new file");
    index.write().required("write index with staged file");
    drop(index);

    let index_path = repository.path().join("index");
    let index_bytes_before = fs::read(&index_path).required("read index before");

    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let fast_repo = discovered
        .open_fast_clean_status_repository_with_thresholds(1, 1)
        .required("open fast clean repo")
        .required("fast clean repo should activate on stat-mismatched clean entries");

    let fast_index = fast_repo.index().required("open fast mem index");
    let clean_entry = fast_index
        .get_path(Path::new("clean.txt"), 0)
        .required("clean.txt in index");
    assert_ne!(
        clean_entry.flags & git2::IndexEntryFlag::VALID.bits(),
        0,
        "clean LF entry without $Id: must be marked VALID in memory"
    );
    for unguarded in ["crlf.txt", "ident.txt", "modified.txt", "deleted.txt"] {
        let entry = fast_index
            .get_path(Path::new(unguarded), 0)
            .required("entry in index");
        assert_eq!(
            entry.flags & git2::IndexEntryFlag::VALID.bits(),
            0,
            "{unguarded} must NOT be marked VALID"
        );
    }

    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .no_refresh(true);
    let statuses = fast_repo
        .statuses(Some(&mut opts))
        .required("fast statuses");
    let reported: BTreeMap<String, LibgitStatus> = statuses
        .iter()
        .map(|entry| {
            (
                std::str::from_utf8(entry.path_bytes())
                    .required("utf8 path")
                    .to_owned(),
                entry.status(),
            )
        })
        .collect();
    assert_eq!(
        reported.get("modified.txt").copied(),
        Some(LibgitStatus::WT_MODIFIED)
    );
    assert_eq!(
        reported.get("deleted.txt").copied(),
        Some(LibgitStatus::WT_DELETED)
    );
    assert_eq!(
        reported.get("untracked.txt").copied(),
        Some(LibgitStatus::WT_NEW)
    );
    assert_eq!(
        reported.get("staged.txt").copied(),
        Some(LibgitStatus::INDEX_NEW)
    );
    assert!(!reported.contains_key("clean.txt"));

    assert_eq!(
        fs::read(&index_path).required("read index after"),
        index_bytes_before,
        "fast clean status must never modify .git/index on disk"
    );
    drop(repository);
}

#[test]
fn fast_clean_status_repository_preserves_stat_mismatched_staged_entries() {
    let (test_repository, repository) = committed_test_repository("fast-clean-staged-stat-miss");
    commit_file(&repository, "clean.txt", "clean lf line\n");
    commit_file(&repository, "staged_mod.txt", "before\n");
    fs::create_dir_all(test_repository.path().join("nested")).required("create nested directory");
    fs::create_dir_all(test_repository.path().join("newdir")).required("create new directory");
    commit_file(&repository, "nested/clean.txt", "clean nested lf line\n");
    commit_file(&repository, "nested/staged_mod.txt", "before\n");

    fs::write(test_repository.path().join("staged_new.txt"), "staged\n")
        .required("write staged_new");
    fs::write(test_repository.path().join("staged_mod.txt"), "after\n")
        .required("write staged_mod");
    fs::write(
        test_repository.path().join("nested/staged_mod.txt"),
        "after\n",
    )
    .required("write nested staged_mod");
    fs::write(
        test_repository.path().join("newdir/staged_new.txt"),
        "staged\n",
    )
    .required("write new-directory staged file");

    let mut index = repository.index().required("open index");
    index
        .add_path(Path::new("staged_new.txt"))
        .required("stage new");
    index
        .add_path(Path::new("staged_mod.txt"))
        .required("stage mod");
    index
        .add_path(Path::new("nested/staged_mod.txt"))
        .required("stage nested mod");
    index
        .add_path(Path::new("newdir/staged_new.txt"))
        .required("stage file under missing HEAD parent");
    // WHY: Force stat misses on every index entry (matching Linux where btime != st_ctime or
    // Windows after mtime touch) so fast clean status inspects staged entries as well as clean ones.
    let zeroed_entries: Vec<git2::IndexEntry> = index
        .iter()
        .map(|mut entry| {
            entry.ctime = git2::IndexTime::new(0, 0);
            entry.mtime = git2::IndexTime::new(0, 0);
            entry
        })
        .collect();
    index.clear().required("clear index");
    for entry in &zeroed_entries {
        index.add(entry).required("re-add zeroed entry");
    }
    index.write().required("write zeroed staged index");
    drop(index);
    let index_path = repository.path().join("index");
    let index_bytes_before = fs::read(&index_path).required("read staged index before status");

    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let fast_repo = discovered
        .open_fast_clean_status_repository_with_thresholds(1, 1)
        .required("open fast clean repo")
        .required("fast clean repo should activate on clean.txt");

    let fast_index = fast_repo.index().required("open fast index");
    for clean in ["clean.txt", "nested/clean.txt"] {
        let entry = fast_index
            .get_path(Path::new(clean), 0)
            .required("clean index entry");
        assert_ne!(
            entry.flags & git2::IndexEntryFlag::VALID.bits(),
            0,
            "{clean}"
        );
    }
    for staged in [
        "staged_new.txt",
        "staged_mod.txt",
        "nested/staged_mod.txt",
        "newdir/staged_new.txt",
    ] {
        let entry = fast_index
            .get_path(Path::new(staged), 0)
            .required("staged entry");
        assert_eq!(
            entry.flags & git2::IndexEntryFlag::VALID.bits(),
            0,
            "{staged} differs from HEAD and must not be marked VALID"
        );
    }

    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .no_refresh(true);
    let statuses = fast_repo
        .statuses(Some(&mut opts))
        .required("fast statuses");
    let reported: BTreeMap<String, LibgitStatus> = statuses
        .iter()
        .map(|entry| {
            (
                std::str::from_utf8(entry.path_bytes())
                    .required("utf8 path")
                    .to_owned(),
                entry.status(),
            )
        })
        .collect();
    assert_eq!(
        reported.get("staged_new.txt").copied(),
        Some(LibgitStatus::INDEX_NEW)
    );
    assert_eq!(
        reported.get("staged_mod.txt").copied(),
        Some(LibgitStatus::INDEX_MODIFIED)
    );
    assert_eq!(
        reported.get("nested/staged_mod.txt").copied(),
        Some(LibgitStatus::INDEX_MODIFIED)
    );
    assert_eq!(
        reported.get("newdir/staged_new.txt").copied(),
        Some(LibgitStatus::INDEX_NEW)
    );
    assert!(!reported.contains_key("clean.txt"));
    assert!(!reported.contains_key("nested/clean.txt"));
    assert_eq!(
        fs::read(&index_path).required("read staged index after status"),
        index_bytes_before,
        "nested HEAD lookups must not change the on-disk index"
    );
    drop(repository);
}

#[test]
fn tracked_file_modification_is_reported_as_worktree_modified() {
    let (test_repository, repository) = committed_test_repository("status-modified");
    commit_file(&repository, "tracked.txt", "before");
    fs::write(test_repository.path().join("tracked.txt"), "after")
        .required("modify tracked test file");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .worktree_status()
            .required("read worktree status"),
        vec![WorktreeEntry {
            path: "tracked.txt".to_owned(),
            staged: vec![],
            worktree: vec![ChangeKind::Modified],
            conflicted: false,
            ignored: false,
        }]
    );
    drop(repository);
}

#[test]
fn untracked_file_is_reported_as_worktree_new() {
    let (test_repository, repository) = committed_test_repository("status-untracked");
    fs::write(test_repository.path().join("untracked.txt"), "new")
        .required("write untracked test file");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .worktree_status()
            .required("read worktree status"),
        vec![WorktreeEntry {
            path: "untracked.txt".to_owned(),
            staged: vec![],
            worktree: vec![ChangeKind::New],
            conflicted: false,
            ignored: false,
        }]
    );
    drop(repository);
}

#[test]
fn staged_new_file_is_reported_as_index_new() {
    let (test_repository, repository) = committed_test_repository("status-staged-new");
    fs::write(test_repository.path().join("staged.txt"), "staged")
        .required("write staged test file");
    let mut index = repository.index().required("read test index");
    index
        .add_path(Path::new("staged.txt"))
        .required("stage new test file");
    index.write().required("write test index");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .worktree_status()
            .required("read worktree status"),
        vec![WorktreeEntry {
            path: "staged.txt".to_owned(),
            staged: vec![ChangeKind::New],
            worktree: vec![],
            conflicted: false,
            ignored: false,
        }]
    );
    drop(repository);
}

#[test]
fn worktree_status_paths_and_entries_are_sorted_and_repeatable() {
    let (test_repository, repository) = committed_test_repository("status-order");
    fs::write(test_repository.path().join("z.txt"), "z").required("write z test file");
    fs::write(test_repository.path().join("a.txt"), "a").required("write a test file");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let expected = vec![
        WorktreeEntry {
            path: "a.txt".to_owned(),
            staged: vec![],
            worktree: vec![ChangeKind::New],
            conflicted: false,
            ignored: false,
        },
        WorktreeEntry {
            path: "z.txt".to_owned(),
            staged: vec![],
            worktree: vec![ChangeKind::New],
            conflicted: false,
            ignored: false,
        },
    ];

    assert_eq!(
        discovered.worktree_status().required("read first status"),
        expected
    );
    assert_eq!(
        discovered.worktree_status().required("read second status"),
        expected
    );
    drop(repository);
}

#[test]
fn stages_and_rolls_back_an_untracked_file() {
    let (test_repository, repository) = committed_test_repository("stage-untracked");
    fs::write(test_repository.path().join("new.txt"), "new").required("write untracked test file");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    assert_eq!(
        discovered.worktree_status().required("read initial status"),
        vec![WorktreeEntry {
            path: "new.txt".to_owned(),
            staged: vec![],
            worktree: vec![ChangeKind::New],
            conflicted: false,
            ignored: false,
        }]
    );

    let rollback = discovered
        .stage_path(Path::new("new.txt"))
        .required("stage file");
    assert_eq!(
        discovered.worktree_status().required("read staged status"),
        vec![WorktreeEntry {
            path: "new.txt".to_owned(),
            staged: vec![ChangeKind::New],
            worktree: vec![],
            conflicted: false,
            ignored: false,
        }]
    );
    discovered
        .rollback_stage(rollback)
        .required("roll back staged file");
    assert_eq!(
        discovered
            .worktree_status()
            .required("read rolled back status"),
        vec![WorktreeEntry {
            path: "new.txt".to_owned(),
            staged: vec![],
            worktree: vec![ChangeKind::New],
            conflicted: false,
            ignored: false,
        }]
    );
    drop(repository);
}

#[test]
fn rolls_back_a_staged_modification_to_the_prior_index_entry() {
    let (test_repository, repository) = committed_test_repository("stage-modified");
    commit_file(&repository, "tracked.txt", "before");
    fs::write(test_repository.path().join("tracked.txt"), "after")
        .required("modify tracked test file");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let rollback = discovered
        .stage_path(Path::new("tracked.txt"))
        .required("stage modified file");
    assert_eq!(
        discovered.worktree_status().required("read staged status"),
        vec![WorktreeEntry {
            path: "tracked.txt".to_owned(),
            staged: vec![ChangeKind::Modified],
            worktree: vec![],
            conflicted: false,
            ignored: false,
        }]
    );
    discovered
        .rollback_stage(rollback)
        .required("roll back staged modification");
    assert_eq!(
        discovered
            .worktree_status()
            .required("read rolled back status"),
        vec![WorktreeEntry {
            path: "tracked.txt".to_owned(),
            staged: vec![],
            worktree: vec![ChangeKind::Modified],
            conflicted: false,
            ignored: false,
        }]
    );
    drop(repository);
}

#[test]
fn commit_object_reads_main_repository_policy_from_a_linked_checkout() {
    let (test_repository, repository) = committed_test_repository("commit-policy-linked");
    let linked_path = test_repository.path().join("linked-checkout");
    repository
        .worktree("policy-linked", &linked_path, None)
        .required("create linked checkout");
    let policy_path = test_repository.path().join(".sd").join("config.json");
    fs::create_dir_all(policy_path.parent().required("policy directory"))
        .required("create policy directory");
    fs::write(&policy_path, r#"{"version":1,"commit":{"blocked":"true"}}"#)
        .required("block main repository commits");
    let discovered = GitRepository::discover(&linked_path).required("discover linked checkout");
    let parent = repository
        .head()
        .required("read HEAD")
        .peel_to_commit()
        .required("read parent");
    let signature = GitSignature {
        name: "Policy Test".to_owned(),
        email: "policy@example.invalid".to_owned(),
        timestamp_seconds: parent.time().seconds(),
        offset_minutes: 0,
    };

    let error = discovered
        .commit_object(
            parent.tree_id(),
            &[parent.id()],
            "blocked linked commit",
            &signature,
            &signature,
        )
        .required_err("repository policy must refuse commit creation");
    assert!(error.to_string().contains("commit.blocked"));
    assert!(error.to_string().contains("config.json"));
    let linked_policy = linked_path.join(".sd").join("config.json");
    fs::create_dir_all(linked_policy.parent().required("linked policy directory"))
        .required("create linked policy directory");
    fs::write(
        &linked_policy,
        r#"{"version":1,"commit":{"blocked":"false"}}"#,
    )
    .required("write checkout-local override");
    discovered
        .require_commit_allowed()
        .required_err("checkout-local false must not bypass main repository policy");

    fs::write(
        &policy_path,
        r#"{"version":1,"commit":{"blocked":"false"}}"#,
    )
    .required("allow main repository commits");
    let allowed = discovered
        .commit_object(
            parent.tree_id(),
            &[parent.id()],
            "allowed linked commit",
            &signature,
            &signature,
        )
        .required("same repository handle reads updated permission");
    assert_eq!(
        repository
            .find_commit(allowed)
            .required("read allowed commit")
            .message()
            .required("read allowed commit message"),
        "allowed linked commit"
    );
    fs::write(&policy_path, r#"{"version":1,"commit":{"blocked":"true"}}"#)
        .required("block main repository again");
    discovered
        .require_commit_allowed()
        .required_err("permission is not cached");
}

#[test]
fn commit_object_creates_a_root_commit_without_updating_unborn_head() {
    let test_repository = TestRepository::new("commit-object-root");
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    let tree_id = repository
        .treebuilder(None)
        .required("create root commit tree builder")
        .write()
        .required("write root commit tree");
    let head_before = {
        let head = repository
            .find_reference("HEAD")
            .required("read unborn root commit HEAD");
        (
            head.name()
                .required("read unborn root commit HEAD name")
                .to_owned(),
            head.target(),
        )
    };
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let author = GitSignature {
        name: "Root Author".to_owned(),
        email: "root-author@example.invalid".to_owned(),
        timestamp_seconds: 1_700_000_001,
        offset_minutes: -300,
    };
    let committer = GitSignature {
        name: "Root Committer".to_owned(),
        email: "root-committer@example.invalid".to_owned(),
        timestamp_seconds: 1_700_000_002,
        offset_minutes: 60,
    };

    let oid = discovered
        .commit_object(tree_id, &[], "root commit", &author, &committer)
        .required("create root commit object");
    let commit = repository
        .find_commit(oid)
        .required("read root commit object");

    assert_eq!(commit.tree_id(), tree_id);
    assert_eq!(commit.parent_count(), 0);
    assert_eq!(
        commit.message().required("read root commit message"),
        "root commit"
    );
    assert_eq!(
        commit.author().name().required("read root author name"),
        author.name
    );
    assert_eq!(
        commit
            .committer()
            .name()
            .required("read root committer name"),
        committer.name
    );
    let head_after = repository
        .find_reference("HEAD")
        .required("read unchanged root commit HEAD");
    assert_eq!(
        head_after
            .name()
            .required("read unchanged root commit HEAD name"),
        head_before.0
    );
    assert_eq!(head_after.target(), head_before.1);
}

#[test]
fn commit_object_preserves_ordered_parents_and_explicit_metadata() {
    let (test_repository, repository) = committed_test_repository("commit-object-parent");
    let tree_id = repository
        .head()
        .required("read parent commit HEAD")
        .peel_to_commit()
        .required("read parent commit")
        .tree_id();
    let tree = repository
        .find_tree(tree_id)
        .required("find parent commit tree");
    let parent_signature =
        Signature::now("Parent", "parent@example.invalid").required("create parent signature");
    let first_parent = repository
        .commit(
            None,
            &parent_signature,
            &parent_signature,
            "first parent",
            &tree,
            &[],
        )
        .required("create first parent object");
    let second_parent = repository
        .commit(
            None,
            &parent_signature,
            &parent_signature,
            "second parent",
            &tree,
            &[],
        )
        .required("create second parent object");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let author = GitSignature {
        name: "Explicit Author".to_owned(),
        email: "explicit-author@example.invalid".to_owned(),
        timestamp_seconds: 1_701_234_567,
        offset_minutes: 330,
    };
    let committer = GitSignature {
        name: "Explicit Committer".to_owned(),
        email: "explicit-committer@example.invalid".to_owned(),
        timestamp_seconds: 1_701_234_890,
        offset_minutes: -480,
    };

    let oid = discovered
        .commit_object(
            tree_id,
            &[first_parent, second_parent],
            "explicit parent commit",
            &author,
            &committer,
        )
        .required("create parent commit object");
    let commit = repository
        .find_commit(oid)
        .required("read parent commit object");

    assert_eq!(
        commit.parent_ids().collect::<Vec<_>>(),
        vec![first_parent, second_parent]
    );
    assert_eq!(commit.tree_id(), tree_id);
    assert_eq!(
        commit.message().required("read parent commit message"),
        "explicit parent commit"
    );
    let actual_author = commit.author();
    assert_eq!(
        actual_author.name().required("read explicit author name"),
        author.name
    );
    assert_eq!(
        actual_author.email().required("read explicit author email"),
        author.email
    );
    assert_eq!(actual_author.when().seconds(), author.timestamp_seconds);
    assert_eq!(actual_author.when().offset_minutes(), author.offset_minutes);
    let actual_committer = commit.committer();
    assert_eq!(
        actual_committer
            .name()
            .required("read explicit committer name"),
        committer.name
    );
    assert_eq!(
        actual_committer
            .email()
            .required("read explicit committer email"),
        committer.email
    );
    assert_eq!(
        actual_committer.when().seconds(),
        committer.timestamp_seconds
    );
    assert_eq!(
        actual_committer.when().offset_minutes(),
        committer.offset_minutes
    );
    drop(actual_author);
    drop(actual_committer);
    drop(commit);
    drop(tree);
    drop(repository);
}

#[test]
fn commit_object_preserves_empty_email_metadata() {
    let (fixture, repository) = committed_test_repository("commit-object-empty-email");
    let parent = repository
        .head()
        .required("HEAD")
        .peel_to_commit()
        .required("parent");
    let tree = parent.tree_id();
    let second_parent = repository
        .commit(
            None,
            &parent.author(),
            &parent.committer(),
            "second parent",
            &parent.tree().required("parent tree"),
            &[&parent],
        )
        .required("second parent object");
    let before = repository_snapshot(&repository);
    let discovered = GitRepository::discover(fixture.path()).required("discover");
    for (author_email, committer_email) in [
        ("", "committer@example.invalid"),
        ("author@example.invalid", ""),
        ("", ""),
    ] {
        let author = GitSignature {
            name: "Empty Email Author".to_owned(),
            email: author_email.to_owned(),
            timestamp_seconds: 1_701_234_567,
            offset_minutes: 330,
        };
        let committer = GitSignature {
            name: "Empty Email Committer".to_owned(),
            email: committer_email.to_owned(),
            timestamp_seconds: 1_701_234_890,
            offset_minutes: -30,
        };
        for parents in [vec![], vec![parent.id(), second_parent]] {
            let oid = discovered
                .commit_object(tree, &parents, "empty email metadata", &author, &committer)
                .required("G9_EMPTY_EMAIL_COMMIT_OBJECT");
            let commit = repository
                .find_commit(oid)
                .required("read empty-email commit");
            assert_eq!(commit.tree_id(), tree);
            assert_eq!(commit.parent_ids().collect::<Vec<_>>(), parents);
            assert_eq!(commit.message().required("message"), "empty email metadata");
            for (actual, expected) in [(commit.author(), &author), (commit.committer(), &committer)]
            {
                assert_eq!(actual.name().required("identity name"), expected.name);
                assert_eq!(actual.email().required("identity email"), expected.email);
                assert_eq!(actual.when().seconds(), expected.timestamp_seconds);
                assert_eq!(actual.when().offset_minutes(), expected.offset_minutes);
            }
            assert_eq!(repository_snapshot(&repository), before);
        }
    }
    drop(parent);
    drop(repository);
}

#[test]
fn commit_object_empty_email_retains_validation_and_commit_policy() {
    let (fixture, repository) = committed_test_repository("commit-object-empty-email-policy");
    let parent = repository
        .head()
        .required("HEAD")
        .peel_to_commit()
        .required("parent");
    let discovered = GitRepository::discover(fixture.path()).required("discover");
    let mut signature = GitSignature {
        name: "Empty Email Policy".to_owned(),
        email: String::new(),
        timestamp_seconds: parent.time().seconds(),
        offset_minutes: 0,
    };
    let before = repository_snapshot(&repository);
    for name in [
        "",
        "\0name",
        "name<invalid>",
        "name\ninjected",
        "name\rinjected",
    ] {
        signature.name = name.to_owned();
        let error = discovered
            .commit_object(
                parent.tree_id(),
                &[parent.id()],
                "validation",
                &signature,
                &signature,
            )
            .required_err("invalid identity must refuse");
        assert!(error.to_string().contains("signature"), "{error}");
        assert_eq!(repository_snapshot(&repository), before);
    }
    signature.name = "Empty Email Policy".to_owned();
    let error = discovered
        .commit_object(
            parent.tree_id(),
            &[parent.id()],
            "message\0invalid",
            &signature,
            &signature,
        )
        .required_err("NUL message must refuse");
    assert!(error.to_string().contains("NUL"), "{error}");
    assert_eq!(repository_snapshot(&repository), before);
    let policy_path = fixture.path().join(".sd").join("config.json");
    fs::create_dir_all(policy_path.parent().required("policy parent")).required("policy directory");
    fs::write(&policy_path, r#"{"version":1,"commit":{"blocked":"true"}}"#)
        .required("block commits");
    let protected = repository_snapshot(&repository);
    let error = discovered
        .commit_object(
            parent.tree_id(),
            &[parent.id()],
            "blocked",
            &signature,
            &signature,
        )
        .required_err("empty email must retain commit policy");
    assert!(error.to_string().contains("commit.blocked"), "{error}");
    assert_eq!(repository_snapshot(&repository), protected);
    fs::write(
        &policy_path,
        r#"{"version":1,"commit":{"blocked":"false"}}"#,
    )
    .required("allow commits");
    let oid = discovered
        .commit_object(
            parent.tree_id(),
            &[parent.id()],
            "allowed",
            &signature,
            &signature,
        )
        .required("updated policy permits empty email");
    assert_eq!(
        repository
            .find_commit(oid)
            .required("allowed commit")
            .author()
            .email()
            .required("email"),
        ""
    );
    drop(parent);
    drop(repository);
}

#[test]
fn commit_object_rejects_invalid_tree_parent_and_signature_inputs() {
    let (test_repository, repository) = committed_test_repository("commit-object-invalid");
    let tree_id = repository
        .head()
        .required("read invalid commit-object HEAD")
        .peel_to_commit()
        .required("read invalid commit-object commit")
        .tree_id();
    let blob_id = repository
        .blob(b"not a tree or commit")
        .required("create invalid commit-object blob");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing commit-object ID");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let signature = GitSignature {
        name: "Commit Object Test".to_owned(),
        email: "commit-object@example.invalid".to_owned(),
        timestamp_seconds: 1_700_000_000,
        offset_minutes: 0,
    };

    let invalid_tree = discovered
        .commit_object(blob_id, &[], "invalid tree", &signature, &signature)
        .required_err("non-tree commit-object input must fail");
    assert!(matches!(
        invalid_tree,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitTree"
    ));

    let missing_parent = discovered
        .commit_object(
            tree_id,
            &[missing],
            "missing parent",
            &signature,
            &signature,
        )
        .required_err("missing commit-object parent must fail");
    assert!(matches!(
        missing_parent,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let invalid_parent = discovered
        .commit_object(
            tree_id,
            &[blob_id],
            "invalid parent",
            &signature,
            &signature,
        )
        .required_err("non-commit parent must fail");
    assert!(matches!(
        invalid_parent,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitParent"
    ));

    let invalid_signature = GitSignature {
        name: String::new(),
        ..signature.clone()
    };
    let signature_error = discovered
        .commit_object(
            tree_id,
            &[],
            "invalid signature",
            &invalid_signature,
            &signature,
        )
        .required_err("invalid commit-object signature must fail");
    assert!(matches!(signature_error, GitRepositoryError::Reference(_)));
    drop(repository);
}

#[test]
fn commit_object_does_not_mutate_existing_references_or_head() {
    let (test_repository, repository) = committed_test_repository("commit-object-refs");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_references = discovered
        .list_references("refs/")
        .required("list references before commit-object write");
    let before_head = {
        let head = repository
            .head()
            .required("read commit-object reference HEAD");
        (
            head.name()
                .required("read commit-object reference HEAD name")
                .to_owned(),
            head.target()
                .required("read commit-object reference HEAD target"),
        )
    };
    let tree_id = repository
        .find_commit(before_head.1)
        .required("read commit-object reference parent")
        .tree_id();
    let signature = GitSignature {
        name: "Reference Test".to_owned(),
        email: "reference-test@example.invalid".to_owned(),
        timestamp_seconds: 1_700_000_100,
        offset_minutes: 0,
    };

    let oid = discovered
        .commit_object(
            tree_id,
            &[before_head.1],
            "reference-preserving commit",
            &signature,
            &signature,
        )
        .required("create reference-preserving commit object");

    assert!(repository.find_commit(oid).is_ok());
    assert_eq!(
        discovered
            .list_references("refs/")
            .required("list references after commit-object write"),
        before_references
    );
    let after_head = repository
        .head()
        .required("read unchanged commit-object reference HEAD");
    assert_eq!(
        after_head
            .name()
            .required("read unchanged commit-object reference HEAD name"),
        before_head.0
    );
    assert_eq!(
        after_head
            .target()
            .required("read unchanged commit-object reference HEAD target"),
        before_head.1
    );
    assert_eq!(discovered.info().head, Some(before_head.1.to_string()));
    drop(after_head);
    drop(repository);
}

#[test]
fn refuses_to_roll_back_after_an_intervening_stage() {
    let (test_repository, repository) = committed_test_repository("stage-drift");
    commit_file(&repository, "tracked.txt", "before");
    fs::write(test_repository.path().join("tracked.txt"), "first")
        .required("write first test modification");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let first_rollback = discovered
        .stage_path(Path::new("tracked.txt"))
        .required("stage first modification");
    fs::write(test_repository.path().join("tracked.txt"), "second")
        .required("write second test modification");
    let second_rollback = discovered
        .stage_path(Path::new("tracked.txt"))
        .required("stage second modification");
    let second_entry_id = second_rollback.expected_entry.id;

    let error = discovered
        .rollback_stage(first_rollback)
        .required_err("intervening stage must block rollback");

    assert!(matches!(
        error,
        GitRepositoryError::Rollback(details) if details.code == "RollbackConflict"
    ));
    let current_entry = discovered
        ._repository
        .index()
        .required("read current test index")
        .get_path(Path::new("tracked.txt"), 0)
        .required("second staged entry remains present");
    assert_eq!(current_entry.id, second_entry_id);
    drop(repository);
}

#[test]
fn failed_stage_returns_an_index_error_without_a_rollback_token() {
    let (test_repository, repository) = committed_test_repository("stage-failed");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let result = discovered.stage_path(Path::new("missing.txt"));

    assert!(matches!(result, Err(GitRepositoryError::Index(_))));
    assert!(discovered
        .worktree_status()
        .required("read status after failed stage")
        .is_empty());
    drop(repository);
}

#[test]
fn index_listing_returns_staged_entries_sorted_with_metadata() {
    let (test_repository, repository) = committed_test_repository("index-listing-order");
    fs::create_dir_all(test_repository.path().join("nested"))
        .required("create nested index-listing directory");
    fs::write(test_repository.path().join("z.txt"), "z").required("write z index-listing file");
    fs::write(test_repository.path().join("nested").join("a.txt"), "a")
        .required("write nested index-listing file");
    let mut index = repository.index().required("read index-listing index");
    index
        .add_path(Path::new("z.txt"))
        .required("stage z index-listing file");
    index
        .add_path(Path::new("nested/a.txt"))
        .required("stage nested index-listing file");
    index.write().required("write index-listing index");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let entries = discovered
        .list_index_entries()
        .required("list index entries");

    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        vec!["nested/a.txt", "z.txt"]
    );
    assert_eq!(
        entries,
        vec![
            GitIndexEntry {
                path: "nested/a.txt".to_owned(),
                oid: repository
                    .blob(b"a")
                    .required("create expected nested index blob"),
                mode: 0o100644,
                stage: 0,
            },
            GitIndexEntry {
                path: "z.txt".to_owned(),
                oid: repository
                    .blob(b"z")
                    .required("create expected z index blob"),
                mode: 0o100644,
                stage: 0,
            },
        ]
    );
    drop(repository);
}

#[test]
fn index_read_tree_replaces_the_current_index() {
    let (test_repository, repository) = committed_test_repository("index-read-tree");
    fs::write(test_repository.path().join("stale.txt"), "stale").required("write stale index file");
    let mut index = repository.index().required("read stale index");
    index
        .add_path(Path::new("stale.txt"))
        .required("stage stale index file");
    index.write().required("write stale index");

    let mut tree_builder = repository.treebuilder(None).required("create source tree");
    let tree_blob = repository.blob(b"tree").required("create source tree blob");
    tree_builder
        .insert("tree.txt", tree_blob, 0o100644)
        .required("add source tree entry");
    let tree_id = tree_builder.write().required("write source tree");
    drop(tree_builder);
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .read_tree(tree_id)
        .required("read tree into index");

    assert_eq!(
        discovered
            .list_index_entries()
            .required("list index after read-tree"),
        vec![GitIndexEntry {
            path: "tree.txt".to_owned(),
            oid: tree_blob,
            mode: 0o100644,
            stage: 0,
        }]
    );
    drop(repository);
}

#[test]
fn index_write_tree_returns_the_current_index_tree() {
    let (test_repository, repository) = committed_test_repository("index-write-tree");
    fs::write(test_repository.path().join("written.txt"), "written")
        .required("write current index file");
    let mut index = repository.index().required("read current index");
    index
        .add_path(Path::new("written.txt"))
        .required("stage current index file");
    index.write().required("write current index");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let tree_id = discovered.write_tree().required("write current index tree");
    let tree = repository
        .find_tree(tree_id)
        .required("find current index tree");

    assert_eq!(
        tree.get_path(Path::new("written.txt"))
            .required("read current index tree entry")
            .id(),
        repository
            .blob(b"written")
            .required("create expected current index blob")
    );
    drop(tree);
    drop(repository);
}

#[test]
fn index_add_cacheinfo_inserts_a_typed_entry() {
    let (test_repository, repository) = committed_test_repository("index-cacheinfo");
    let blob = repository
        .blob(b"cacheinfo")
        .required("create cacheinfo blob");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .add_cacheinfo(0o100644, blob, Path::new("cacheinfo.txt"))
        .required("add cacheinfo entry");

    assert_eq!(
        discovered
            .list_index_entries()
            .required("list cacheinfo entry"),
        vec![GitIndexEntry {
            path: "cacheinfo.txt".to_owned(),
            oid: blob,
            mode: 0o100644,
            stage: 0,
        }]
    );
    drop(repository);
}

#[test]
fn index_remove_path_removes_the_requested_entry() {
    let (test_repository, repository) = committed_test_repository("index-remove-path");
    commit_file(&repository, "remove.txt", "remove");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .remove_path(Path::new("remove.txt"))
        .required("remove index path");

    assert!(discovered
        .list_index_entries()
        .required("list index after remove")
        .is_empty());
    drop(repository);
}

#[test]
fn index_synchronize_cacheinfo_updates_many_paths_without_touching_unrelated_entries() {
    let (test_repository, repository) = committed_test_repository("index-sync-cacheinfo");
    commit_file(&repository, "change.txt", "before-change");
    commit_file(&repository, "remove.txt", "remove");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let unrelated = repository
        .blob(b"unrelated")
        .required("create unrelated blob");
    discovered
        .add_cacheinfo(0o100644, unrelated, Path::new("unrelated.txt"))
        .required("stage unrelated entry");
    let changed = repository
        .blob(b"after-change")
        .required("create changed blob");
    let added = repository.blob(b"added").required("create added blob");

    discovered
        .synchronize_cacheinfo(&[
            (PathBuf::from("change.txt"), Some((0o100755, changed))),
            (PathBuf::from("remove.txt"), None),
            (PathBuf::from("added.txt"), Some((0o100644, added))),
        ])
        .required("synchronize cacheinfo updates");

    assert_eq!(
        discovered
            .list_index_entries()
            .required("list synchronized entries"),
        vec![
            GitIndexEntry {
                path: "added.txt".to_owned(),
                oid: added,
                mode: 0o100644,
                stage: 0,
            },
            GitIndexEntry {
                path: "change.txt".to_owned(),
                oid: changed,
                mode: 0o100755,
                stage: 0,
            },
            GitIndexEntry {
                path: "unrelated.txt".to_owned(),
                oid: unrelated,
                mode: 0o100644,
                stage: 0,
            },
        ]
    );
    drop(repository);
}

#[test]
fn index_synchronize_cacheinfo_validates_all_paths_before_writing() {
    let (test_repository, repository) = committed_test_repository("index-sync-cacheinfo-invalid");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let blob = repository.blob(b"valid").required("create valid blob");

    let error = discovered
        .synchronize_cacheinfo(&[
            (PathBuf::from("valid.txt"), Some((0o100644, blob))),
            (PathBuf::from("../outside"), Some((0o100644, blob))),
        ])
        .required_err("invalid batch path");

    assert!(error.to_string().contains("repository-relative"));
    assert!(discovered
        .list_index_entries()
        .required("list unchanged entries")
        .is_empty());
    drop(repository);
}

#[test]
fn index_helpers_reject_invalid_paths_and_translate_tree_errors() {
    let (test_repository, repository) = committed_test_repository("index-invalid-input");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    for path in [
        Path::new(""),
        Path::new("../outside"),
        Path::new("/absolute"),
    ] {
        let error = discovered
            .remove_path(path)
            .required_err("invalid index path must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Index(details) if details.code == "InvalidPath"
        ));
    }

    let error = discovered
        .read_tree(Oid::from_bytes(&[0; 20]).required("create missing tree oid"))
        .required_err("missing tree must fail as an index error");
    assert!(matches!(error, GitRepositoryError::Index(_)));
    drop(repository);
}

#[test]
fn sparse_checkout_init_cone_sets_local_config_and_baseline_patterns() {
    let (test_repository, repository) = committed_test_repository("sparse-init");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .sparse_checkout_init_cone()
        .required("initialize cone sparse checkout");

    assert_eq!(
        discovered
            .local_config_value("core.sparseCheckout")
            .required("read sparse checkout config"),
        Some("true".to_owned())
    );
    assert_eq!(
        discovered
            .local_config_value("core.sparseCheckoutCone")
            .required("read sparse checkout cone config"),
        Some("true".to_owned())
    );
    assert_eq!(
        fs::read_to_string(repository.path().join("info").join("sparse-checkout"))
            .required("read baseline sparse checkout patterns"),
        "/*\n!/*/\n"
    );
}

#[test]
fn sparse_checkout_set_cone_materializes_selected_entries_and_preserves_head() {
    let (test_repository, repository) = sparse_test_repository("sparse-set");
    let target = repository
        .head()
        .required("read sparse fixture HEAD")
        .target()
        .required("read sparse fixture target");
    let main = GitRepository::discover(test_repository.path()).required("discover main");
    let main_head = main.info().head.clone();
    let linked_path = test_repository
        .path()
        .parent()
        .required("find sparse fixture parent")
        .join("sparse-set-linked");
    if linked_path.exists() {
        fs::remove_dir_all(&linked_path).required("remove stale sparse linked worktree");
    }
    main.worktree_prune()
        .required("prune stale sparse linked worktree metadata");
    main.worktree_add_no_checkout(&linked_path, target)
        .required("create no-checkout linked worktree");
    let main_references = main
        .list_references("refs/heads")
        .required("list main references after linked worktree creation");
    let linked_repository =
        Repository::open(&linked_path).required("open no-checkout linked worktree");
    let linked = GitRepository::discover(&linked_path).required("discover linked worktree");
    let linked_head = linked.info().head.clone();

    linked
        .sparse_checkout_init_cone()
        .required("initialize linked sparse checkout");
    linked
        .sparse_checkout_set_cone(&["src"])
        .required("set linked sparse checkout");

    assert_eq!(
        fs::read_to_string(
            linked_repository
                .path()
                .join("info")
                .join("sparse-checkout")
        )
        .required("read linked sparse checkout patterns"),
        "/*\n!/*/\n/src/\n"
    );
    assert!(linked_path.join("README.md").is_file());
    assert!(linked_path.join("src").join("main.rs").is_file());
    assert!(!linked_path.join("docs").exists());
    assert_eq!(linked.info().head, linked_head);
    assert_eq!(main.info().head, main_head);
    assert_eq!(
        main.list_references("refs/heads")
            .required("list main references after sparse checkout"),
        main_references
    );

    let index = linked_repository
        .index()
        .required("read linked sparse checkout index");
    let root_entry = index
        .get_path(Path::new("README.md"), 0)
        .required("read root sparse checkout entry");
    let selected_entry = index
        .get_path(Path::new("src/main.rs"), 0)
        .required("read selected sparse checkout entry");
    let excluded_entry = index
        .get_path(Path::new("docs/readme.md"), 0)
        .required("read excluded sparse checkout entry");
    assert_eq!(root_entry.flags & IndexEntryFlag::EXTENDED.bits(), 0);
    assert_eq!(
        root_entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits(),
        0
    );
    assert_eq!(selected_entry.flags & IndexEntryFlag::EXTENDED.bits(), 0);
    assert_eq!(
        selected_entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits(),
        0
    );
    assert_ne!(excluded_entry.flags & IndexEntryFlag::EXTENDED.bits(), 0);
    assert_ne!(
        excluded_entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits(),
        0
    );
    drop(index);
    drop(linked);
    drop(linked_repository);
    fs::remove_dir_all(&linked_path).required("remove sparse linked worktree");
}

#[test]
fn sparse_worktree_status_preserves_staged_changes_and_real_deletions() {
    let (fixture, repository) = sparse_test_repository("sparse-status");
    let sdk = GitRepository::discover(fixture.path()).required("discover sparse status fixture");
    sdk.sparse_checkout_init_cone()
        .required("initialize sparse status");
    sdk.sparse_checkout_set_cone(&["src"])
        .required("select sparse src");
    let head = repository.head().required("read sparse HEAD").target();
    let mut index = repository.index().required("read sparse index");
    let mut entry = index
        .get_path(Path::new("docs/readme.md"), 0)
        .required("read skipped entry");
    entry.id = repository
        .blob(b"staged documentation\n")
        .required("stage sparse blob");
    index.add(&entry).required("preserve skipped staged entry");
    index.write().required("write sparse staged index");
    drop(index);
    fs::remove_file(fixture.path().join("README.md")).required("delete selected file");
    fs::write(
        fixture.path().join("src").join("main.rs"),
        b"local change\n",
    )
    .required("edit selected file");
    let index_bytes = fs::read(repository.path().join("index")).required("capture sparse index");

    let actual: Vec<_> = sdk
        .worktree_status()
        .required("read normalized sparse status")
        .into_iter()
        .map(|entry| (entry.path, entry.staged, entry.worktree))
        .collect();
    assert_eq!(
        actual,
        vec![
            ("README.md".to_owned(), vec![], vec![ChangeKind::Deleted]),
            (
                "docs/readme.md".to_owned(),
                vec![ChangeKind::Modified],
                vec![]
            ),
            ("src/main.rs".to_owned(), vec![], vec![ChangeKind::Modified]),
        ]
    );
    assert_eq!(
        fs::read(repository.path().join("index")).required("read preserved sparse index"),
        index_bytes
    );
    assert_eq!(
        repository.head().required("read preserved HEAD").target(),
        head
    );
}
