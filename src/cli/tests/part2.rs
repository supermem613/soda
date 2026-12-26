use super::*;

#[test]
fn unsubmit_single_tip_reopens_changed_paths_and_moves_head() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open unsubmit repository");
    let parent = git
        .head()
        .required("read unsubmit parent")
        .target()
        .required("unsubmit parent has a target");

    fs::write(root.join("src/main.rs"), b"a\nB\nc\n").required("write unsubmit change");
    let mut index = git.index().required("read unsubmit index");
    index
        .add_path(Path::new("src/main.rs"))
        .required("stage unsubmit change");
    let tree_id = index.write_tree().required("write unsubmit tree");
    index.write().required("persist unsubmit index");
    let tree = git.find_tree(tree_id).required("find unsubmit tree");
    let signature = Signature::new(
        "Unsubmit Author",
        "unsubmit@example.invalid",
        &Time::new(1_700_010_000, 0),
    )
    .required("create unsubmit signature");
    let old_tip = git
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "unsubmit target",
            &tree,
            &[&git
                .find_commit(parent)
                .required("read unsubmit parent commit")],
        )
        .required("create unsubmit target");

    let output = assert_success(&render_at(root, ["unsubmit"]), "unsubmit");
    assert_eq!(output["data"]["oldTip"], old_tip.to_string());
    assert_eq!(output["data"]["newTip"], parent.to_string());
    assert_eq!(output["data"]["parent"], parent.to_string());
    assert_eq!(
        output["data"]["reopened"],
        json!({
            "add": 0,
            "edit": 1,
            "delete": 0,
            "total": 1,
        })
    );
    let head = Repository::open(root)
        .required("reopen unsubmit repository")
        .head()
        .required("read unsubmit result head")
        .target()
        .required("unsubmit result head has a target");
    assert_eq!(head, parent);
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read unsubmit worktree"),
        b"a\nB\nc\n"
    );
    let workspace = crate::workspace_init::cli_workspace(root, "verify")
        .required("reopen completed unsubmit workspace");
    assert!(!workspace
        .store
        .lock_path()
        .join("unsubmit-transaction.json")
        .exists());
    let recovery_ref = output["data"]["recoveryRef"]
        .as_str()
        .required("unsubmit recovery ref");
    assert_eq!(
        Repository::open(root)
            .required("reopen repository for unsubmit recovery")
            .find_reference(recovery_ref)
            .required("read unsubmit recovery ref")
            .target(),
        Some(old_tip)
    );
    let pending = workspace
        .store
        .read("verify")
        .required("read completed unsubmit pending state");
    let changelist = output["data"]["changelist"]
        .as_str()
        .required("unsubmit changelist");
    assert_eq!(pending.changelists[changelist].files.len(), 1);
    assert_eq!(pending.changelists[changelist].files[0].action, "edit");
    assert_eq!(
        sidecar::read_state(
            &workspace.store.lock_path().join("state.json"),
            WorkspaceState {
                version: STATE_VERSION,
                last_known_head: None,
                last_reconcile_at: None,
                stale_checkout: None,
            },
        )
        .value
        .last_known_head,
        Some(parent.to_string())
    );
}

#[test]
fn unsubmit_resumes_existing_prepared_transaction() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open unsubmit recovery repository");
    let parent = git
        .head()
        .required("read unsubmit recovery parent")
        .target()
        .required("unsubmit recovery parent has a target");
    let parent_commit = git
        .find_commit(parent)
        .required("read unsubmit recovery parent commit");
    let signature = Signature::now("Soda Recovery", "soda-recovery@example.invalid")
        .required("create unsubmit recovery signature");
    let old_tip = git
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "unsubmit recovery target",
            &parent_commit.tree().required("read unsubmit recovery tree"),
            &[&parent_commit],
        )
        .required("create unsubmit recovery target");
    let target_ref = git
        .head()
        .required("read unsubmit recovery target ref")
        .name()
        .required("unsubmit recovery target ref has a name")
        .to_owned();
    let recovery_ref = "refs/sd/recovery/unsubmit/seed-operation";
    git.reference(recovery_ref, old_tip, true, "seed unsubmit recovery ref")
        .required("write unsubmit recovery ref");
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open unsubmit recovery workspace");
    let transaction = json!({
        "version": 1,
        "operationId": "seed-operation",
        "targetRef": target_ref,
        "stream": null,
        "oldTip": old_tip.to_string(),
        "parent": parent.to_string(),
        "expected": [],
        "changelist": "unsubmit-seed-operation",
        "recoveryRef": recovery_ref,
        "phase": "prepared",
        "createdAt": "seed",
        "updatedAt": "seed"
    });
    fs::write(
        context.store.lock_path().join("unsubmit-transaction.json"),
        serde_json::to_vec(&transaction).required("serialize recovery transaction"),
    )
    .required("write recovery transaction");

    let output = assert_success(&render_at(root, ["unsubmit"]), "unsubmit");
    assert_eq!(output["data"]["oldTip"], old_tip.to_string());
    assert_eq!(output["data"]["newTip"], parent.to_string());
    assert_eq!(
        Repository::open(root)
            .required("reopen unsubmit recovery repository")
            .head()
            .required("read resumed unsubmit head")
            .target(),
        Some(parent)
    );
    assert!(!context
        .store
        .lock_path()
        .join("unsubmit-transaction.json")
        .exists());
}

#[test]
fn unsubmit_resumes_after_state_update_without_duplicate_pending() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let (parent, old_tip, transaction_path) =
        seed_changed_unsubmit_transaction(&repository, "state-updated");

    let output = assert_success(&render_at(root, ["unsubmit"]), "unsubmit");
    assert_eq!(output["data"]["oldTip"], old_tip.to_string());
    assert_eq!(output["data"]["newTip"], parent.to_string());
    assert!(!transaction_path.exists());

    let context = crate::workspace_init::cli_workspace(root, "verify")
        .required("open resumed state workspace");
    let pending = context
        .store
        .read("verify")
        .required("read resumed state pending");
    let changelist = output["data"]["changelist"]
        .as_str()
        .required("resumed state changelist");
    assert_eq!(pending.changelists[changelist].files.len(), 1);
    assert_eq!(pending.changelists[changelist].files[0].action, "edit");
}

#[test]
fn unsubmit_resumes_after_each_intermediate_phase() {
    for phase in ["ref-moved", "index-restored", "pending-recorded"] {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let (parent, old_tip, transaction_path) =
            seed_changed_unsubmit_transaction(&repository, phase);

        let output = assert_success(&render_at(root, ["unsubmit"]), "unsubmit");
        assert_eq!(output["data"]["oldTip"], old_tip.to_string());
        assert_eq!(output["data"]["newTip"], parent.to_string());
        assert!(!transaction_path.exists());
        assert_eq!(
            Repository::open(root)
                .required("reopen intermediate recovery repository")
                .head()
                .required("read intermediate recovery head")
                .target(),
            Some(parent)
        );
    }
}

#[test]
fn unsubmit_recovery_refuses_worktree_drift() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let (parent, old_tip, transaction_path) =
        seed_changed_unsubmit_transaction(&repository, "prepared");
    fs::write(root.join("src/main.rs"), b"drift\n").required("write recovery drift");

    let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
    assert!(output["error"]
        .as_str()
        .required("worktree drift error")
        .contains("src/main.rs"));
    assert_eq!(
        Repository::open(root)
            .required("reopen worktree drift repository")
            .head()
            .required("read worktree drift head")
            .target(),
        Some(old_tip)
    );
    assert_ne!(parent, old_tip);
    assert!(transaction_path.exists());
}

#[test]
fn unsubmit_recovery_refuses_index_drift() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let (parent, old_tip, transaction_path) =
        seed_changed_unsubmit_transaction(&repository, "index-restored");
    let git = Repository::open(root).required("open index drift repository");
    let mut index = git.index().required("read index drift index");
    index
        .remove_path(Path::new("src/main.rs"))
        .required("remove index drift path");
    index.write().required("write index drift index");

    let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
    assert!(output["error"]
        .as_str()
        .required("index drift error")
        .contains("index no longer matches"));
    assert_eq!(
        Repository::open(root)
            .required("reopen index drift repository")
            .head()
            .required("read index drift head")
            .target(),
        Some(parent)
    );
    assert_ne!(parent, old_tip);
    assert!(transaction_path.exists());
}

#[test]
fn unsubmit_recovery_refuses_ref_moved_worktree_drift_before_index_restore() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let (parent, old_tip, transaction_path) =
        seed_changed_unsubmit_transaction(&repository, "ref-moved");
    fs::write(root.join("src/main.rs"), b"drift\n").required("write ref-moved recovery drift");

    let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
    assert!(output["error"]
        .as_str()
        .required("ref-moved drift error")
        .contains("src/main.rs"));
    assert_eq!(
        Repository::open(root)
            .required("reopen ref-moved drift repository")
            .head()
            .required("read ref-moved drift head")
            .target(),
        Some(parent)
    );
    assert_ne!(parent, old_tip);
    assert!(transaction_path.exists());
}

#[test]
fn unsubmit_recovery_refuses_workspace_state_drift() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let (parent, old_tip, transaction_path) =
        seed_changed_unsubmit_transaction(&repository, "state-updated");
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open state drift workspace");
    sidecar::write_state(
        &context.store.lock_path().join("state.json"),
        &WorkspaceState {
            version: STATE_VERSION,
            last_known_head: Some("1111111111111111111111111111111111111111".to_owned()),
            last_reconcile_at: Some("drift".to_owned()),
            stale_checkout: None,
        },
    )
    .required("write state drift");

    let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
    assert!(output["error"]
        .as_str()
        .required("state drift error")
        .contains("completed unsubmit transaction"));
    assert_eq!(
        Repository::open(root)
            .required("reopen state drift repository")
            .head()
            .required("read state drift head")
            .target(),
        Some(parent)
    );
    assert_ne!(parent, old_tip);
    assert!(transaction_path.exists());
}

#[test]
fn unsubmit_range_reopens_unpublished_commits_to_the_upstream_merge_base() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open range unsubmit repository");
    let initial = git
        .head()
        .required("read range unsubmit initial HEAD")
        .target()
        .required("range unsubmit initial HEAD has a target");
    let head_ref = git
        .head()
        .required("read range unsubmit branch")
        .name()
        .required("range unsubmit branch has a name")
        .to_owned();
    let branch_name = head_ref
        .strip_prefix("refs/heads/")
        .required("range unsubmit local branch name");
    let remote_path = root.with_file_name(format!(
        "{}-remote",
        root.file_name()
            .and_then(|name| name.to_str())
            .required("range unsubmit repository name")
    ));
    Repository::clone(
        root.to_str().required("range unsubmit source path"),
        &remote_path,
    )
    .required("clone range unsubmit upstream");
    let mut config = git.config().required("read range unsubmit config");
    config
        .set_str(
            "remote.origin.url",
            remote_path.to_str().required("range unsubmit remote path"),
        )
        .required("configure range unsubmit remote URL");
    config
        .set_str("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*")
        .required("configure range unsubmit fetch refspec");
    config
        .set_str(&format!("branch.{branch_name}.remote"), "origin")
        .required("configure range unsubmit remote");
    config
        .set_str(
            &format!("branch.{branch_name}.merge"),
            &format!("refs/heads/{branch_name}"),
        )
        .required("configure range unsubmit merge branch");

    let upstream_ref = format!("refs/remotes/origin/{branch_name}");
    let discovered = GitRepository::discover(root).required("discover range unsubmit remote");
    let initial_refspec = format!("+refs/heads/{branch_name}:refs/remotes/origin/{branch_name}");
    assert_eq!(
        discovered
            .fetch_remote("origin", &[initial_refspec.as_str()])
            .required("fetch initial range unsubmit upstream"),
        Some(initial)
    );
    drop(discovered);

    let first = commit_child(&git, root, "src/main.rs", b"a\nB\nc\n");
    let second = commit_child(&git, root, "src/main.rs", b"a\nB\nC\n");
    assert_ne!(first, second);

    let remote_git = Repository::open(&remote_path).required("open range unsubmit upstream");
    let remote_tip = commit_child(&remote_git, &remote_path, "src/upstream.txt", b"upstream\n");
    assert_ne!(remote_tip, initial);
    assert_eq!(
        Repository::open(root)
            .required("reopen stale range unsubmit repository")
            .find_reference(&upstream_ref)
            .required("read stale range unsubmit upstream")
            .target(),
        Some(initial)
    );

    let before_git = Repository::open(root).required("reopen range unsubmit preview repository");
    let before_head = before_git
        .head()
        .required("read range unsubmit preview branch")
        .target()
        .required("range unsubmit preview branch has a target");
    let before_index = before_git
        .index()
        .required("read range unsubmit preview index")
        .write_tree()
        .required("write range unsubmit preview index tree");
    let before_worktree =
        fs::read(root.join("src/main.rs")).required("read range unsubmit preview worktree");
    let before_context =
        crate::workspace_init::cli_workspace(root, "verify").required("open range workspace");
    let read_optional = |path: &Path, label: &str| match fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => panic!("{label}: {error:?}"),
    };
    let pending_path = before_context.store.pending_path();
    let state_path = before_context.store.lock_path().join("state.json");
    let transaction_path = before_context
        .store
        .lock_path()
        .join("unsubmit-transaction.json");
    let pending_before = read_optional(&pending_path, "read range preview pending");
    let state_before = read_optional(&state_path, "read range preview state");
    let transaction_before = read_optional(&transaction_path, "read range preview transaction");

    let preview = assert_success(&render_at(root, ["unsubmit", "-a", "-n"]), "unsubmit");
    assert_eq!(preview["data"]["mode"], "range");
    assert_eq!(preview["data"]["dryRun"], true);
    assert_eq!(preview["data"]["oldTip"], second.to_string());
    assert_eq!(preview["data"]["base"], initial.to_string());
    assert_eq!(preview["data"]["newTip"], Value::Null);
    let preview_git = Repository::open(root).required("reopen range preview repository");
    assert_eq!(
        preview_git
            .head()
            .required("read range preview HEAD")
            .target(),
        Some(before_head)
    );
    assert_eq!(
        preview_git
            .find_reference(&head_ref)
            .required("read range preview branch ref")
            .target(),
        Some(before_head)
    );
    assert_eq!(
        preview_git
            .index()
            .required("read range preview index after")
            .write_tree()
            .required("write range preview index tree after"),
        before_index
    );
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read range preview worktree after"),
        before_worktree
    );
    assert_eq!(
        preview_git
            .find_reference(&upstream_ref)
            .required("read refreshed range unsubmit upstream")
            .target(),
        Some(remote_tip)
    );
    let after_context =
        crate::workspace_init::cli_workspace(root, "verify").required("reopen range workspace");
    assert_eq!(
        read_optional(
            &after_context.store.pending_path(),
            "read range preview pending after"
        ),
        pending_before
    );
    assert_eq!(
        read_optional(
            &after_context.store.lock_path().join("state.json"),
            "read range preview state after"
        ),
        state_before
    );
    assert_eq!(
        read_optional(
            &after_context
                .store
                .lock_path()
                .join("unsubmit-transaction.json"),
            "read range preview transaction after"
        ),
        transaction_before
    );

    let output = assert_success(&render_at(root, ["unsubmit", "-a"]), "unsubmit");
    assert_eq!(output["data"]["mode"], "range");
    assert_eq!(output["data"]["oldTip"], second.to_string());
    assert_eq!(output["data"]["newTip"], initial.to_string());
    assert_eq!(output["data"]["removedCommits"], 2);
    assert_eq!(output["data"]["reopened"]["edit"], 1);
    assert_eq!(output["data"]["reopened"]["total"], 1);

    let reopened = Repository::open(root).required("reopen range unsubmit repository");
    assert_eq!(
        reopened
            .head()
            .required("read range unsubmit result HEAD")
            .target(),
        Some(initial)
    );
    assert_eq!(
        fs::read(root.join("src/main.rs")).required("read range unsubmit worktree"),
        b"a\nB\nC\n"
    );
    let context =
        crate::workspace_init::cli_workspace(root, "verify").required("open range workspace");
    let pending = sidecar::read_pending(
        &context.store.lock_path().join("pending.json"),
        default_pending_state("verify".to_owned()),
    )
    .required("read range unsubmit pending")
    .0;
    let changelist = output["data"]["changelist"]
        .as_str()
        .required("range unsubmit changelist");
    assert_eq!(
        pending.changelists[changelist].files[0].workspace_path,
        "src/main.rs"
    );
    assert!(!context
        .store
        .lock_path()
        .join("unsubmit-transaction.json")
        .exists());
    fs::remove_dir_all(remote_path).required("remove range unsubmit upstream");
}

#[test]
fn unsubmit_refuses_existing_opened_files_before_git_mutation() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context = crate::workspace_init::cli_workspace(root, "seed").required("open workspace");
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
        .required("open pending file");

    let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
    assert!(output["error"]
        .as_str()
        .required("opened-file error")
        .contains("opened file"));
}

#[test]
fn unsubmit_refuses_dirty_worktree() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open dirty unsubmit repository");
    commit_child(&git, root, "src/main.rs", b"a\nB\nc\n");
    fs::write(root.join("src/main.rs"), b"dirty\n").required("write dirty worktree");

    let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
    assert!(output["error"]
        .as_str()
        .required("dirty-worktree error")
        .contains("changes block unsubmit"));
}

#[test]
fn unsubmit_refuses_detached_head() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open detached unsubmit repository");
    let old_tip = commit_child(&git, root, "src/main.rs", b"a\nB\nc\n");
    git.set_head_detached(old_tip)
        .required("detach unsubmit repository");

    let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
    assert!(output["error"]
        .as_str()
        .required("detached-head error")
        .contains("detached HEAD"));
}

#[test]
fn unsubmit_refuses_root_commit() {
    let repository = TestRepository::new();
    let output = assert_failed(
        &render_at(repository.path.clone(), ["unsubmit"]),
        "unsubmit",
    );
    assert!(output["error"]
        .as_str()
        .required("root-commit error")
        .contains("root commit"));
}

#[test]
fn unsubmit_refuses_merge_commit() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open merge unsubmit repository");
    let first_parent = git
        .head()
        .required("read merge unsubmit root")
        .target()
        .required("merge unsubmit root has a target");
    let signature = Signature::new(
        "Merge Author",
        "merge@example.invalid",
        &Time::new(1_700_030_000, 0),
    )
    .required("create merge unsubmit signature");
    let root_tree = git
        .find_commit(first_parent)
        .required("find merge unsubmit root commit")
        .tree()
        .required("read merge unsubmit root tree");
    let side_tip = git
        .commit(
            Some("refs/heads/unsubmit-side"),
            &signature,
            &signature,
            "unsubmit side",
            &root_tree,
            &[&git
                .find_commit(first_parent)
                .required("read merge unsubmit side parent")],
        )
        .required("create merge unsubmit side commit");
    drop(root_tree);
    let first_tip = commit_child(&git, root, "src/main.rs", b"a\nB\nc\n");
    let first_tree = git
        .find_commit(first_tip)
        .required("find merge unsubmit first parent")
        .tree()
        .required("read merge unsubmit first parent tree");
    git.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "unsubmit merge",
        &first_tree,
        &[
            &git.find_commit(first_tip)
                .required("read merge unsubmit first parent commit"),
            &git.find_commit(side_tip)
                .required("read merge unsubmit second parent commit"),
        ],
    )
    .required("create merge unsubmit commit");

    let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
    assert!(output["error"]
        .as_str()
        .required("merge-commit error")
        .contains("merge commit"));
}

#[test]
fn unsubmit_refuses_published_tip() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open published unsubmit repository");
    let old_tip = commit_child(&git, root, "src/main.rs", b"a\nB\nc\n");
    git.reference(
        "refs/remotes/origin/main",
        old_tip,
        false,
        "publish unsubmit tip",
    )
    .required("create published unsubmit remote ref");

    let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
    assert!(output["error"]
        .as_str()
        .required("published-tip error")
        .contains("published or reachable"));
}

#[test]
fn unsubmit_refuses_invalid_existing_transaction() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open transaction workspace");
    let transaction_path = context.store.lock_path().join("unsubmit-transaction.json");
    fs::write(
        &transaction_path,
        br#"{
            "version": 1,
            "operationId": "existing-operation",
            "targetRef": "refs/heads/master",
            "stream": null,
            "oldTip": "0000000000000000000000000000000000000000",
            "parent": "0000000000000000000000000000000000000000",
            "expected": [],
            "changelist": "unsubmit-existing",
            "recoveryRef": "refs/sd/recovery/unsubmit/existing-operation",
            "phase": "prepared",
            "createdAt": "seed",
            "updatedAt": "seed"
        }"#,
    )
    .required("write existing unsubmit transaction");

    let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
    assert!(output["error"]
        .as_str()
        .required("invalid-transaction error")
        .contains("drifted"));
}

#[test]
fn unsubmit_refuses_active_merge_transaction() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context = crate::workspace_init::cli_workspace(root, "seed")
        .required("open merge transaction workspace");
    let merge_path = context.store.lock_path().join("merge-transaction.json");
    fs::write(&merge_path, b"{}").required("write active merge transaction");

    let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
    assert!(output["error"]
        .as_str()
        .required("active-merge error")
        .contains("merge transaction is in progress"));
}

#[test]
fn unsubmit_refuses_unsupported_transaction_version() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let context =
        crate::workspace_init::cli_workspace(root, "seed").required("open version workspace");
    let transaction_path = context.store.lock_path().join("unsubmit-transaction.json");
    fs::write(&transaction_path, br#"{"version":2}"#)
        .required("write unsupported unsubmit transaction");

    let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
    assert!(output["error"]
        .as_str()
        .required("unsupported-version error")
        .contains("unsupported unsubmit transaction version"));
}

#[test]
fn filelog_command_returns_newest_first_file_revisions_and_rejects_invalid_arity() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open filelog test repository");
    let initial = git
        .head()
        .required("read filelog test HEAD")
        .peel_to_commit()
        .required("read filelog test parent");

    fs::write(root.join("src/history.txt"), b"one\n").required("write filelog history");
    let mut index = git.index().required("read filelog first index");
    index
        .add_path(Path::new("src/history.txt"))
        .required("stage filelog history");
    let first_tree_id = index.write_tree().required("write filelog first tree");
    index.write().required("persist filelog first index");
    let first_tree = git
        .find_tree(first_tree_id)
        .required("find filelog first tree");
    let first_signature = Signature::new(
        "Soda Test",
        "soda-test@example.invalid",
        &Time::new(1_700_000_000, 0),
    )
    .required("create filelog first signature");
    let first = git
        .commit(
            Some("HEAD"),
            &first_signature,
            &first_signature,
            "add history file",
            &first_tree,
            &[&initial],
        )
        .required("create filelog first commit");

    fs::write(root.join("src/history.txt"), b"two\n").required("update filelog history");
    let mut index = git.index().required("read filelog second index");
    index
        .add_path(Path::new("src/history.txt"))
        .required("stage filelog update");
    let second_tree_id = index.write_tree().required("write filelog second tree");
    index.write().required("persist filelog second index");
    let second_tree = git
        .find_tree(second_tree_id)
        .required("find filelog second tree");
    let first_parent = git.find_commit(first).required("read filelog first commit");
    let second_signature = Signature::new(
        "Soda Test",
        "soda-test@example.invalid",
        &Time::new(1_700_000_600, 0),
    )
    .required("create filelog second signature");
    let second = git
        .commit(
            Some("HEAD"),
            &second_signature,
            &second_signature,
            "update history file",
            &second_tree,
            &[&first_parent],
        )
        .required("create filelog second commit");

    let output = assert_success(&render_at(root, ["filelog", "src/history.txt"]), "filelog");
    assert_eq!(
        output["data"],
        json!({
            "files": [{
                "path": "src/history.txt",
                "revisions": [
                    {
                        "cl": second.to_string(),
                        "date": "2023-11-14T22:23:20.000Z",
                        "description": "update history file",
                    },
                    {
                        "cl": first.to_string(),
                        "date": "2023-11-14T22:13:20.000Z",
                        "description": "add history file",
                    },
                ],
            }],
        })
    );
    assert_invalid(&render_at(root, ["filelog"]), "filelog");
    assert_invalid(
        &render_at(root, ["filelog", "src/history.txt", "extra"]),
        "filelog",
    );
}

#[test]
fn conflicts_command_returns_sorted_native_whole_file_conflicts() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open conflicts test repository");
    let base = git.blob(b"base\n").required("create base conflict blob");
    let ours = git.blob(b"ours\n").required("create ours conflict blob");
    let theirs = git
        .blob(b"theirs\n")
        .required("create theirs conflict blob");
    let mut index = git.index().required("read conflicts test index");
    let path = Path::new("conflict.txt");
    index
        .remove_path(path)
        .required("remove stage zero conflict entry");
    for (stage, oid) in [(1, base), (2, ours), (3, theirs)] {
        index
            .add(&IndexEntry {
                ctime: IndexTime::new(0, 0),
                mtime: IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o100644,
                uid: 0,
                gid: 0,
                file_size: 0,
                id: oid,
                flags: (stage << 12) as u16,
                flags_extended: 0,
                path: path.as_os_str().as_encoded_bytes().to_vec(),
            })
            .required("add conflict index entry");
    }
    index.write().required("write conflicts test index");

    let value = assert_success(&render_at(root, ["conflicts"]), "conflicts");

    assert_eq!(
        value["data"],
        serde_json::json!([{
            "path": "conflict.txt",
            "cls": [],
            "currentRef": null,
            "otherRef": null,
            "base": "YmFzZQo=",
            "ours": "b3Vycwo=",
            "theirs": "dGhlaXJzCg==",
        }])
    );
    assert!(!root.join(".sd").exists());
    assert_invalid(&render_at(root, ["conflicts", "extra"]), "conflicts");
}

#[test]
fn resolve_current_index_conflict_selects_ours_and_clears_conflict() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = Repository::open(root).required("open resolve test repository");
    let base = git.blob(b"base\n").required("create resolve base blob");
    let ours = git.blob(b"ours\n").required("create resolve ours blob");
    let theirs = git.blob(b"theirs\n").required("create resolve theirs blob");
    let path = Path::new("conflict.txt");
    let mut index = git.index().required("read resolve conflict index");
    index
        .remove_path(path)
        .required("remove resolve stage zero entry");
    for (stage, oid) in [(1, base), (2, ours), (3, theirs)] {
        index
            .add(&IndexEntry {
                ctime: IndexTime::new(0, 0),
                mtime: IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o100644,
                uid: 0,
                gid: 0,
                file_size: 0,
                id: oid,
                flags: (stage << 12) as u16,
                flags_extended: 0,
                path: path.as_os_str().as_encoded_bytes().to_vec(),
            })
            .required("add resolve conflict stage");
    }
    index.write().required("write resolve conflict index");
    fs::write(root.join(path), b"<<<<<<< ours\nconflict\n").required("write resolve markers");

    let output = render_at(root, ["resolve", "conflict.txt", "-u"]);
    let value = assert_success(&output, "resolve");
    assert_eq!(
        value["data"],
        json!([{
            "status": "resolved",
            "path": "conflict.txt",
            "accepted": "current",
        }])
    );
    assert_eq!(
        fs::read(root.join(path)).required("read resolved worktree"),
        b"ours\n"
    );
    let entries = Repository::open(root)
        .required("reopen resolved repository")
        .index()
        .required("read resolved index")
        .iter()
        .filter(|entry| entry.path == b"conflict.txt")
        .collect::<Vec<_>>();
    assert_eq!(entries.len(), 1);
    assert_eq!((entries[0].flags >> 12) & 0x3, 0);
    assert_eq!(entries[0].id, ours);
}

#[test]
fn resolve_index_conflict_selects_incoming_and_base() {
    for (flags, accepted, expected) in [
        (&["-i"][..], "incoming", b"theirs\n".as_slice()),
        (&["-r", "base"], "base", b"base\n".as_slice()),
    ] {
        let repository = TestRepository::new();
        let (base, _ours, theirs) = seed_index_conflict(&repository);
        let selected = if accepted == "incoming" { theirs } else { base };

        let value = assert_success(
            &render_at(
                repository.path.as_path(),
                ["resolve", "conflict.txt"].iter().chain(flags).copied(),
            ),
            "resolve",
        );
        assert_eq!(
            value["data"],
            json!([{
                "status": "resolved",
                "path": "conflict.txt",
                "accepted": accepted,
            }])
        );
        assert_eq!(
            fs::read(repository.path.join("conflict.txt")).required("read selected side"),
            expected
        );
        let entries = Repository::open(&repository.path)
            .required("reopen selected-side repository")
            .index()
            .required("read selected-side index")
            .iter()
            .filter(|entry| entry.path == b"conflict.txt")
            .collect::<Vec<_>>();
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].flags >> 12) & 0x3, 0);
        assert_eq!(entries[0].id, selected);
    }
}

#[test]
fn resolve_refuses_invalid_operand_and_non_conflicted_path() {
    let repository = TestRepository::new();
    assert_invalid(
        &render_at(repository.path.as_path(), ["resolve", "src/main.rs", "-x"]),
        "resolve",
    );
    let error = assert_failed(
        &render_at(repository.path.as_path(), ["resolve", "src/main.rs", "-u"]),
        "resolve",
    );
    assert!(error["error"]
        .as_str()
        .required("resolve missing-conflict error")
        .contains("no unresolved index conflict"));
}

#[test]
fn print_command_returns_native_head_text() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();

    let output = assert_success(&render_at(root, ["print", "src/main.rs"]), "print");

    assert_eq!(
        output["data"],
        serde_json::json!([{
            "path": "src/main.rs",
            "content": "a\nb\nc\n",
        }])
    );
    assert!(!root.join(".sd").exists());
}

#[test]
fn version_exception_renders_text_and_succeeds() {
    assert_eq!(
        render(["-V"]),
        CliOutput {
            stdout: format!("sd v{VERSION}\n"),
            stderr: String::new(),
            exit_code: SUCCESS_EXIT_CODE,
        }
    );
}

#[test]
fn missing_command_renders_usage_and_exit_code_two() {
    let output = render(std::iter::empty::<&str>());

    assert_eq!(output.exit_code, INVALID_INPUT_EXIT_CODE);
    assert!(output
        .stdout
        .starts_with(&format!("sd v{VERSION} (soda)\n\n")));
    assert!(output.stdout.contains("Usage:\n  sd [options] [command]"));
    assert!(output
        .stdout
        .contains("Run 'sd help <command>' for details"));
}

#[test]
fn status_command_returns_a_read_only_native_snapshot() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let expected_head = Repository::open(root)
        .required("open status test repository")
        .head()
        .required("read status test HEAD")
        .target()
        .required("status test HEAD has an object id")
        .to_string();

    let output = render_at(root, ["status"]);
    let value = assert_success(&output, "status");
    let summary = &value["data"]["summary"];

    assert!(crate::interlock::paths_equal(
        Path::new(summary["repoRoot"].as_str().unwrap_or_default()),
        root
    ));
    assert_eq!(summary["initialized"], false);
    assert_eq!(summary["head"], expected_head);
    assert_eq!(summary["clean"], true);
    assert_eq!(value["data"]["files"], serde_json::json!([]));
    assert_eq!(value["data"]["conflicts"], serde_json::json!([]));
    assert!(!root.join(".sd").exists());
}

#[test]
fn diff_command_returns_native_unified_edit_bundle() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    fs::write(root.join("src/main.rs"), b"a\nB\nc\n").required("modify diff test file");

    let value = assert_success(&render_at(root, ["diff"]), "diff");
    let records = value["data"].as_array().required("diff data is an array");
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["kind"], "meta");
    assert_eq!(records[0]["readOnly"], true);

    let file = &records[1];
    assert_eq!(file["kind"], "file");
    assert_eq!(file["path"], "src/main.rs");
    assert_eq!(file["action"], "edit");
    assert_eq!(file["format"], "unified");
    assert_eq!(file["readOnly"], true);
    assert_eq!(file["oldPath"], "src/main.rs");
    assert_eq!(file["newPath"], "src/main.rs");
    assert_eq!(file["additions"], 1);
    assert_eq!(file["deletions"], 1);
    assert!(file["diff"].as_str().required("diff text").contains("@@"));
    assert!(file["diff"].as_str().required("diff text").contains("+B"));
    assert_eq!(file["type"], "text");
    assert_eq!(file["cl"], "default");
    assert_eq!(file["orig"]["kind"], "inline");
    assert_eq!(file["orig"]["encoding"], "utf8");
    assert_eq!(file["orig"]["content"], "a\nb\nc\n");
    assert_eq!(file["changed"]["kind"], "inline");
    assert_eq!(file["changed"]["encoding"], "utf8");
    assert_eq!(file["changed"]["content"], "a\nB\nc\n");
    assert!(file["orig"]["sha256"].as_str().is_some());
    assert!(file["changed"]["sha256"].as_str().is_some());
    assert_eq!(file["oldContent"], "a\nb\nc\n");
    assert_eq!(file["newContent"], "a\nB\nc\n");
}

#[test]
fn files_command_returns_sorted_native_head_paths() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();

    let value = assert_success(&render_at(root, ["files", "..."]), "files");

    assert_eq!(
        value["data"],
        serde_json::json!([{ "path": "src/main.rs" }])
    );
    assert!(!root.join(".sd").exists());
}

#[test]
fn labels_command_returns_sorted_native_tag_names() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = GitRepository::discover(root).required("discover labels test repository");
    git.create_lightweight_tag("z-release", None)
        .required("create z-release");
    git.create_lightweight_tag("a-release", None)
        .required("create a-release");

    let value = assert_success(&render_at(root, ["labels"]), "labels");

    assert_eq!(
        value["data"],
        serde_json::json!([{ "label": "a-release" }, { "label": "z-release" }])
    );
    assert!(!root.join(".sd").exists());
    let filtered = assert_success(&render_at(root, ["labels", "*-release"]), "labels");
    assert_eq!(
        filtered["data"],
        serde_json::json!([{ "label": "a-release" }, { "label": "z-release" }])
    );
}

#[test]
fn label_command_creates_lightweight_and_annotated_tags() {
    let repository = TestRepository::new();
    let root = repository.path.as_path();
    let git = GitRepository::discover(root).required("discover label test repository");
    git.set_local_config_value("user.name", "Label Author")
        .required("configure label author name");
    git.set_local_config_value("user.email", "label@example.invalid")
        .required("configure label author email");

    let lightweight = assert_success(&render_at(root, ["label", "release-lightweight"]), "label");
    assert_eq!(
        lightweight["data"],
        serde_json::json!([{
            "label": "release-lightweight",
            "action": "created",
        }])
    );
    assert_eq!(
        git.resolve_reference("refs/tags/release-lightweight")
            .required("resolve lightweight label")
            .target,
        Some(git.head_commit().required("read label test HEAD"))
    );

    let annotated = assert_success(
        &render_at(root, ["label", "-d", "GA release", "release-annotated"]),
        "label",
    );
    assert_eq!(
        annotated["data"],
        serde_json::json!([{
            "label": "release-annotated",
            "action": "created-annotated",
        }])
    );
    let annotated_target = git
        .resolve_reference("refs/tags/release-annotated")
        .required("resolve annotated label")
        .target
        .required("read annotated label target");
    let annotated_repository = Repository::open(root).required("open annotated label repository");
    let tag = annotated_repository
        .find_tag(annotated_target)
        .required("read annotated label object");
    assert_eq!(tag.message(), Ok(Some("GA release")));
}
