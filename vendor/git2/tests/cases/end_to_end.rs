//! Tests for some end-to-end logic about certain operations
use git2::{ReferenceType, Repository, RepositoryInitOptions, StashFlags, Status, StatusOptions};

use std::fs;
use std::path::Path;

use tempfile::TempDir;

#[test]
fn stash_length() {
    let _serial = crate::git2_test_lock()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Test that reflog() and len() allow tracking the number of stashed entries
    let td = TempDir::new().unwrap();
    let path = td.path();

    let mut opts = RepositoryInitOptions::new();
    opts.initial_head("main");
    let mut repo = Repository::init_opts(path, &opts).unwrap();

    let initial_reflog = repo.reflog("refs/stash").expect("Should work");
    assert_eq!(0, initial_reflog.len());

    let mut config = repo.config().unwrap();
    config.set_str("user.name", "name").unwrap();
    config.set_str("user.email", "email").unwrap();
    let sig = repo.signature().unwrap();

    // Need an initial commit before changes can be stashed
    let mut index = repo.index().unwrap();
    let id = index.write_tree().unwrap();
    {
        let tree = repo.find_tree(id).unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "initial\n\nbody", &tree, &[])
            .unwrap();
    }

    fs::write(path.join("README.md"), "README content").unwrap();
    repo.stash_save(&sig, "Stashed", Some(StashFlags::INCLUDE_UNTRACKED))
        .unwrap();

    // Existing reflog references are not updated
    assert_eq!(0, initial_reflog.len());

    let after_stash1 = repo.reflog("refs/stash").expect("Should work");
    assert_eq!(1, after_stash1.len());

    fs::write(path.join("README.md2"), "README content").unwrap();
    repo.stash_save(&sig, "Stashed2", Some(StashFlags::INCLUDE_UNTRACKED))
        .unwrap();

    assert_eq!(0, initial_reflog.len());
    assert_eq!(1, after_stash1.len());

    let after_stash2 = repo.reflog("refs/stash").expect("Should work");
    assert_eq!(2, after_stash2.len());

    repo.stash_drop(1).expect("Should succeed");

    assert_eq!(0, initial_reflog.len());
    assert_eq!(1, after_stash1.len());
    assert_eq!(2, after_stash2.len());
    let after_drop1 = repo.reflog("refs/stash").expect("Should work");
    assert_eq!(1, after_drop1.len());

    repo.stash_drop(0).expect("Should succeed");

    assert_eq!(0, initial_reflog.len());
    assert_eq!(1, after_stash1.len());
    assert_eq!(2, after_stash2.len());
    assert_eq!(1, after_drop1.len());
    let after_drop2 = repo.reflog("refs/stash").expect("Should work");
    assert_eq!(0, after_drop2.len());
}

#[test]
fn branch_name_on_init() {
    let _serial = crate::git2_test_lock()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Confirm that the branch name is available via find_reference() even when
    // no commits are made yet and the branch doesn't exist
    // Test with "main"
    {
        let td = TempDir::new().unwrap();
        let path = td.path();

        let mut opts = RepositoryInitOptions::new();
        opts.initial_head("main");
        let repo = Repository::init_opts(path, &opts).unwrap();

        let head_ref = repo.find_reference("HEAD").unwrap();
        assert_eq!(Some(ReferenceType::Symbolic), head_ref.kind());
        assert_eq!(Ok("HEAD"), head_ref.name());

        let target = head_ref.symbolic_target();
        assert_eq!(Ok(Some("refs/heads/main")), target);
    }
    // Test with "somerandombranchnamehere"
    {
        let td = TempDir::new().unwrap();
        let path = td.path();

        let mut opts = RepositoryInitOptions::new();
        opts.initial_head("somerandombranchnamehere");
        let repo = Repository::init_opts(path, &opts).unwrap();

        let head_ref = repo.find_reference("HEAD").unwrap();
        assert_eq!(Some(ReferenceType::Symbolic), head_ref.kind());
        assert_eq!(Ok("HEAD"), head_ref.name());

        let target = head_ref.symbolic_target();
        assert_eq!(Ok(Some("refs/heads/somerandombranchnamehere")), target);
    }
}

#[test]
fn repo_status_clean() {
    let _serial = crate::git2_test_lock()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let td = TempDir::new().unwrap();
    let path = td.path();

    let mut opts = RepositoryInitOptions::new();
    opts.initial_head("main");
    let repo = Repository::init_opts(path, &opts).unwrap();

    let mut config = repo.config().unwrap();
    config.set_str("user.name", "name").unwrap();
    config.set_str("user.email", "email").unwrap();

    // Create some files
    fs::write(path.join("MyFile"), "content").unwrap();

    let mut index = repo.index().unwrap();
    index.add_path(&Path::new("MyFile")).unwrap();

    let id = index.write_tree().unwrap();

    let tree = repo.find_tree(id).unwrap();
    let sig = repo.signature().unwrap();
    repo.commit(Some("HEAD"), &sig, &sig, "Initial files", &tree, &[])
        .unwrap();

    // A repo status is "clean" if
    // - there are no untracked files
    // - there are no modified files, in either the index or worktree
    let mut opts = StatusOptions::new();
    opts.include_untracked(true);

    // Repo is clean:
    {
        let status = repo.statuses(Some(&mut opts)).unwrap();
        assert_eq!(0, status.len());
    }

    fs::write(path.join("OtherFile"), "content").unwrap();

    // Repo is dirty due to the untracked file
    {
        let status = repo.statuses(Some(&mut opts)).unwrap();
        assert_eq!(1, status.len());
        let entry = status.get(0).unwrap();
        assert_eq!(Ok("OtherFile"), entry.path());
        assert_eq!(Status::WT_NEW, entry.status());
    }

    // Add it to the index
    index.add_path(&Path::new("OtherFile")).unwrap();

    // Still dirty
    {
        let status = repo.statuses(Some(&mut opts)).unwrap();
        assert_eq!(1, status.len());
        let entry = status.get(0).unwrap();
        assert_eq!(Ok("OtherFile"), entry.path());
        assert_eq!(Status::INDEX_NEW, entry.status());
    }

    // Remove the file,
    fs::remove_file(path.join("OtherFile")).unwrap();

    // Still dirty because it is in the index
    {
        let status = repo.statuses(Some(&mut opts)).unwrap();
        assert_eq!(1, status.len());
        let entry = status.get(0).unwrap();
        assert_eq!(Ok("OtherFile"), entry.path());
        assert_eq!(Status::INDEX_NEW | Status::WT_DELETED, entry.status());
    }

    // After removing from the index, it should be clean again
    index.remove_path(&Path::new("OtherFile")).unwrap();

    {
        let status = repo.statuses(Some(&mut opts)).unwrap();
        assert_eq!(0, status.len());
    }
}
