use super::{conflict_record, finalize_completed_remote_pull_index, MergeError};
use crate::conflicts::SideRef;
use crate::git_engine::{
    GitMergeConflict, GitMergeSide, GitRepository, TestBeforeIndexLockHookGuard,
};
use git2::{Repository, RepositoryInitOptions, Signature};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use uuid::Uuid;

struct UniqueTempRepository {
    root: PathBuf,
}

impl UniqueTempRepository {
    fn new() -> Result<Self, std::io::Error> {
        let root = std::env::temp_dir()
            .join("soda-merge-test")
            .join(Uuid::new_v4().to_string());
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    fn path(&self) -> &Path {
        &self.root
    }
}

impl Drop for UniqueTempRepository {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn completed_pull_recovery_rechecks_index_after_lock_boundary(
) -> Result<(), Box<dyn std::error::Error>> {
    let temp_repo = UniqueTempRepository::new()?;
    let root = temp_repo.path();

    let mut options = RepositoryInitOptions::new();
    options.initial_head("main");
    let repo = Repository::init_opts(root, &options)?;
    let mut config = repo.config()?;
    config.set_str("core.autocrlf", "false")?;
    config.set_str("core.eol", "lf")?;
    config.set_str("core.safecrlf", "false")?;
    config.set_str("user.name", "Relay Merge Regression")?;
    config.set_str("user.email", "relay-recovery@example.invalid")?;

    fs::write(root.join("conflicted.txt"), b"candidate conflicted bytes\n")?;
    fs::write(root.join("unrelated.txt"), b"stable unrelated\n")?;
    let mut index = repo.index()?;
    index.add_path(Path::new("conflicted.txt"))?;
    index.add_path(Path::new("unrelated.txt"))?;
    index.write()?;
    let candidate_tree = repo.find_tree(index.write_tree()?)?;
    let signature = Signature::now("Relay Merge Regression", "relay-recovery@example.invalid")?;
    let candidate = repo.commit(
        Some("refs/heads/main"),
        &signature,
        &signature,
        "completed pull candidate",
        &candidate_tree,
        &[],
    )?;
    repo.set_head("refs/heads/main")?;
    repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))?;

    let index_path = root.join(".git").join("index");
    let index_before = fs::read(&index_path)?;
    let candidate_index_tree = GitRepository::discover(root)?.write_tree()?;
    let candidate_tree_id = candidate_index_tree;
    assert_ne!(candidate, git2::Oid::ZERO_SHA1);
    assert_eq!(repo.refname_to_id("refs/heads/main")?, candidate);
    assert_eq!(repo.head()?.target(), Some(candidate));

    let cleanup_marker = root.join("merge-cleanup-marker");
    fs::write(&cleanup_marker, b"cleanup remains unchanged\n")?;
    let cleanup_marker_before = fs::read(&cleanup_marker)?;
    let mut cleanup_called = false;

    let engine = GitRepository::discover(root)?;
    let injected = Rc::new(RefCell::new(None::<(Vec<u8>, git2::Oid)>));
    let hook_error = Rc::new(RefCell::new(None::<String>));
    let hook_root = root.to_path_buf();
    let injected_by_hook = Rc::clone(&injected);
    let hook_error_by_hook = Rc::clone(&hook_error);
    let _hook_guard = TestBeforeIndexLockHookGuard::new(move || {
        let operation: Result<(), Box<dyn std::error::Error>> = (|| {
            fs::write(
                hook_root.join("conflicted.txt"),
                b"later staged index bytes\n",
            )?;
            let hook_repo = Repository::open(&hook_root)?;
            let mut changed_index = hook_repo.index()?;
            changed_index.add_path(Path::new("conflicted.txt"))?;
            changed_index.write()?;
            let injected_bytes = fs::read(hook_root.join(".git").join("index"))?;
            let injected_tree = GitRepository::discover(&hook_root)?.write_tree()?;
            injected_by_hook.replace(Some((injected_bytes, injected_tree)));
            Ok(())
        })();
        if let Err(error) = operation {
            hook_error_by_hook.replace(Some(error.to_string()));
        }
    });
    let proved = finalize_completed_remote_pull_index(
        &engine,
        "main",
        candidate,
        candidate_tree_id,
        candidate_tree_id,
        &["conflicted.txt".to_owned()],
        || {
            cleanup_called = true;
            fs::remove_file(&cleanup_marker).map_err(|error| {
                MergeError::Failed(format!("could not remove cleanup marker: {error}"))
            })
        },
    )?;

    if let Some(error) = hook_error.borrow().clone() {
        return Err(std::io::Error::other(error).into());
    }
    assert!(!proved);
    let index_after = fs::read(&index_path)?;
    let tree_after = GitRepository::discover(root)?.write_tree()?;
    let (injected_index, injected_tree) = injected.borrow().clone().ok_or_else(|| {
        std::io::Error::other("before-index hook must capture injected index and tree")
    })?;
    assert_eq!(index_after, injected_index);
    assert_eq!(tree_after, injected_tree);
    assert_ne!(index_after, index_before);
    assert_ne!(tree_after, candidate_tree_id);
    let unresolved = engine
        .list_index_entries()?
        .into_iter()
        .filter(|entry| (1..=3).contains(&entry.stage))
        .count();
    assert_eq!(unresolved, 0);
    assert_eq!(repo.refname_to_id("refs/heads/main")?, candidate);
    assert_eq!(repo.head()?.target(), Some(candidate));
    assert_eq!(fs::read(&cleanup_marker)?, cleanup_marker_before);
    assert!(!cleanup_called);
    Ok(())
}

fn side_ref(name: &str, current: bool) -> SideRef {
    SideRef {
        r#ref: format!("refs/heads/{name}"),
        name: name.to_owned(),
        kind: "branch".to_owned(),
        location: "local".to_owned(),
        current,
        commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        extra: BTreeMap::new(),
    }
}

#[test]
fn conflict_marker_scan_requires_marker_lines() {
    assert!(!crate::conflicts::contains_conflict_marker(
        b"let marker = b\"<<<<<<< current\\n\";\n"
    ));
    assert!(!crate::conflicts::contains_conflict_marker(
        b"marker.extend_from_slice(b\">>>>>>> incoming\\n\");\n"
    ));
    assert!(crate::conflicts::contains_conflict_marker(
        b"<<<<<<< current\nline\n=======\nother\n>>>>>>> incoming\n"
    ));
    assert!(crate::conflicts::contains_conflict_marker(
        b"<<<<<<< current\r\nline\r\n=======\r\nother\r\n>>>>>>> incoming\r\n"
    ));
}

#[test]
fn conflict_record_reports_unsupported_mode_before_serialization() {
    let conflict = GitMergeConflict {
        path: "tracked.txt".to_owned(),
        base: GitMergeSide {
            oid: None,
            mode: Some(0o100664),
            bytes: Some(b"base\n".to_vec()),
        },
        ours: GitMergeSide {
            oid: None,
            mode: Some(0o100644),
            bytes: Some(b"ours\n".to_vec()),
        },
        theirs: GitMergeSide {
            oid: None,
            mode: Some(0o100644),
            bytes: Some(b"theirs\n".to_vec()),
        },
        marker_bytes: b"markers\n".to_vec(),
    };

    let error = conflict_record(
        &conflict,
        side_ref("main", true),
        side_ref("topic", false),
        "triple".to_owned(),
        "stream-merge",
        "2026-09-29T00:00:00.000Z",
    )
    .expect_err("unsupported mode must not produce a conflict record");
    assert!(matches!(
        error,
        MergeError::Failed(message)
            if message == "cannot serialize base conflict file mode: unsupported Git file mode 100664"
    ));
}
