use git2::{build::CheckoutBuilder, Repository, RepositoryInitOptions, Signature};
use serde_json::Value;
use soda_rs::conflicts;
use soda_rs::git_engine::{GitRepository, GitRepositoryError};
use soda_rs::merge::MergeTransaction;
use soda_rs::sidecar;
use soda_rs::workspace_paths::WorkspacePaths;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

const TEST_TIMESTAMP: &str = "2026-11-24T14:50:38.000Z";
const LOCK_SENTINEL: &[u8] = b"relay merge owned index lock\n";

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    paths: WorkspacePaths,
}

#[derive(Clone)]
struct MergeFixture {
    current: git2::Oid,
    incoming: git2::Oid,
    resolved: git2::Oid,
}

impl Fixture {
    fn new() -> TestResult<(Self, MergeFixture)> {
        Self::with_dependent_change(false)
    }

    fn with_dependent_change(dependent: bool) -> TestResult<(Self, MergeFixture)> {
        Self::with_changes(dependent, true)
    }

    fn with_changes(dependent: bool, conflicted: bool) -> TestResult<(Self, MergeFixture)> {
        Self::with_dependent_mode(dependent, conflicted, 0o100644)
    }

    fn with_dependent_mode(
        dependent: bool,
        conflicted: bool,
        mode: i32,
    ) -> TestResult<(Self, MergeFixture)> {
        let root = std::env::temp_dir().join(format!("soda-relay-56f3-{}", Uuid::new_v4()));
        fs::create_dir_all(&root)?;
        let home = root.join("home");
        fs::create_dir_all(&home)?;
        let global_config = home.join("gitconfig");
        fs::write(&global_config, b"")?;
        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repo = Repository::init_opts(&root, &options)?;
        let mut config = repo.config()?;
        config.set_str("core.autocrlf", "false")?;
        config.set_str("core.eol", "lf")?;
        config.set_str("core.safecrlf", "false")?;
        config.set_str("user.name", "Relay Merge Regression")?;
        config.set_str("user.email", "relay-recovery@example.invalid")?;

        fs::write(root.join("conflicted.txt"), b"base conflict\n")?;
        fs::write(root.join("unrelated.txt"), b"stable unrelated\n")?;
        let mut index = repo.index()?;
        index.add_path(Path::new("conflicted.txt"))?;
        index.add_path(Path::new("unrelated.txt"))?;
        index.write()?;
        let base_tree = repo.find_tree(index.write_tree()?)?;
        let signature = Signature::now("Relay Merge Regression", "relay-recovery@example.invalid")?;
        let base = repo.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "base",
            &base_tree,
            &[],
        )?;

        let current = commit_from_base(&repo, base, b"current side\n", "current", None)?;
        let incoming = commit_from_base(
            &repo,
            base,
            if conflicted {
                b"incoming side\n"
            } else {
                b"base conflict\n"
            },
            "incoming",
            dependent.then_some((&b"incoming dependency\n"[..], mode)),
        )?;
        repo.reference("refs/heads/main", current, true, "set main")?;
        repo.reference(
            "refs/remotes/origin/main",
            incoming,
            true,
            "set origin main",
        )?;
        repo.set_head("refs/heads/main")?;
        repo.checkout_head(Some(CheckoutBuilder::new().force()))?;

        let paths = WorkspacePaths::from_repo_root(&root);
        let fixture = Self {
            root: root.clone(),
            home,
            paths,
        };
        let output = fixture.public(&["init"])?;
        assert_eq!(
            output.status.code(),
            Some(0),
            "soda init failed: {}",
            output_text(&output)
        );

        let engine = GitRepository::discover(&root)?;
        let merge_base = engine.merge_base(current, incoming)?;
        assert_eq!(merge_base, base);
        let result = engine.merge_commits(merge_base, current, incoming)?;
        assert_eq!(result.conflicts.len(), usize::from(conflicted));
        engine.read_tree(result.partial_tree)?;
        for write in &result.writes {
            let path = root.join(&write.path);
            if let Some(bytes) = &write.bytes {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(path, bytes)?;
            } else {
                let _ = fs::remove_file(path);
            }
        }
        let partial_tree = repo.find_tree(result.partial_tree)?;
        let mut resolved_builder = repo.treebuilder(Some(&partial_tree))?;
        if conflicted {
            fs::write(root.join("conflicted.txt"), b"resolved relay bytes\n")?;
            engine.add_worktree_path("conflicted.txt", 0o100644)?;
            let resolved_blob = repo.blob(b"resolved relay bytes\n")?;
            resolved_builder.insert("conflicted.txt", resolved_blob, 0o100644)?;
        }
        let resolved = resolved_builder.write()?;
        assert_eq!(engine.write_tree()?, resolved);

        fs::create_dir_all(fixture.paths.worktree_dir("main"))?;
        let transaction = MergeTransaction {
            version: 2,
            id: Uuid::new_v4().to_string(),
            origin: "remote-pull".to_owned(),
            current_commit: current.to_string(),
            incoming_commit: incoming.to_string(),
            base: base.to_string(),
            partial_tree: result.partial_tree.to_string(),
            conflict_paths: result.conflicts.iter().map(|c| c.path.clone()).collect(),
            resolution_paths: Vec::new(),
            target_ref: "refs/heads/main".to_owned(),
            source_stream: Some("refs/remotes/origin/main".to_owned()),
            touched_paths: result.touched_paths,
            created_at: TEST_TIMESTAMP.to_owned(),
            sidequest_name: None,
            publish_remote: None,
            replay: None,
        };
        sidecar::write_json_atomic(&fixture.paths.merge_transaction_path("main"), &transaction)?;
        conflicts::write_conflict_store(&fixture.paths.conflicts_path("main"), Vec::new())?;
        Ok((
            fixture,
            MergeFixture {
                current,
                incoming,
                resolved,
            },
        ))
    }

    fn public(&self, args: &[&str]) -> TestResult<Output> {
        Ok(crate::support::native_cli::run_in_process_output(
            &self.root, &self.home, args,
        ))
    }

    fn complete(&self, merge: &MergeFixture) -> TestResult<git2::Oid> {
        let repo = Repository::open(&self.root)?;
        let tree = repo.find_tree(merge.resolved)?;
        let ours = repo.find_commit(merge.current)?;
        let theirs = repo.find_commit(merge.incoming)?;
        let signature = Signature::now("Relay Merge Regression", "relay-recovery@example.invalid")?;
        let completed = repo.commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "Merge refs/remotes/origin/main",
            &tree,
            &[&ours, &theirs],
        )?;
        drop(tree);
        drop(theirs);
        drop(ours);
        drop(repo);
        let engine = GitRepository::discover(&self.root)?;
        fs::write(self.root.join(".git").join("index.lock"), LOCK_SENTINEL)?;
        let error = engine
            .checkout_branch("main")
            .expect_err("checkout must fail with the owned index lock");
        match error {
            GitRepositoryError::Index(details) => {
                assert_eq!(details.code, "Locked");
                assert!(details.message.contains("the index is locked"));
            }
            other => panic!("checkout returned wrong error: {other}"),
        }
        assert_eq!(
            fs::read(self.root.join(".git").join("index.lock"))?,
            LOCK_SENTINEL
        );
        fs::remove_file(self.root.join(".git").join("index.lock"))?;
        Ok(completed)
    }

    fn transaction_bytes(&self) -> TestResult<Vec<u8>> {
        Ok(fs::read(self.paths.merge_transaction_path("main"))?)
    }
    fn conflict_bytes(&self) -> TestResult<Vec<u8>> {
        Ok(fs::read(self.paths.conflicts_path("main"))?)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn commit_from_base(
    repo: &Repository,
    base: git2::Oid,
    conflicted: &[u8],
    message: &str,
    dependent: Option<(&[u8], i32)>,
) -> TestResult<git2::Oid> {
    let parent = repo.find_commit(base)?;
    let parent_tree = parent.tree()?;
    let mut builder = repo.treebuilder(Some(&parent_tree))?;
    let blob = repo.blob(conflicted)?;
    builder.insert("conflicted.txt", blob, 0o100644)?;
    if let Some((bytes, mode)) = dependent {
        builder.insert("unrelated.txt", repo.blob(bytes)?, mode)?;
    }
    let tree = repo.find_tree(builder.write()?)?;
    let signature = Signature::now("Relay Merge Regression", "relay-recovery@example.invalid")?;
    Ok(repo.commit(None, &signature, &signature, message, &tree, &[&parent])?)
}

fn output_text(output: &Output) -> String {
    format!(
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn continue_preserves_unrelated_staged_and_worktree_edits() -> TestResult {
    let (fixture, merge) = Fixture::new()?;
    let engine = GitRepository::discover(&fixture.root)?;
    fs::write(
        fixture.root.join("unrelated.txt"),
        b"unrelated staged work\n",
    )?;
    engine.add_worktree_path("unrelated.txt", 0o100644)?;
    let index_tree = engine.write_tree()?;
    let bytes = b"unrelated user work\n";
    fs::write(fixture.root.join("unrelated.txt"), bytes)?;
    let untracked = b"untracked user work\n";
    fs::write(fixture.root.join("untracked.txt"), untracked)?;

    let output = fixture.public(&["continue"])?;
    let response: Value = serde_json::from_slice(&output.stdout)?;
    let commit = response["data"][0]["commit"]
        .as_str()
        .ok_or_else(|| format!("missing completed commit: {}", output_text(&output)))?;
    let repo = Repository::open(&fixture.root)?;
    let committed_tree = repo.find_commit(git2::Oid::from_str(commit)?)?.tree_id();
    assert_eq!(
        (
            output.status.code(),
            response["data"][0]["status"].as_str(),
            committed_tree,
            GitRepository::discover(&fixture.root)?.write_tree()?,
            fs::read(fixture.root.join("unrelated.txt"))?,
            fs::read(fixture.root.join("untracked.txt"))?,
        ),
        (
            Some(0),
            Some("completed"),
            merge.resolved,
            index_tree,
            bytes.to_vec(),
            untracked.to_vec(),
        ),
        "continuation must commit the resolution and retain separate user work: {}",
        output_text(&output)
    );
    Ok(())
}

#[test]
fn continue_includes_explicitly_accepted_dependent_edits() -> TestResult {
    let (fixture, merge) = Fixture::with_dependent_change(true)?;
    let bytes = b"coordinated resolution\n";
    fs::write(fixture.root.join("unrelated.txt"), bytes)?;

    let accepted = fixture.public(&["resolve", "unrelated.txt"])?;
    assert_eq!(
        accepted.status.code(),
        Some(0),
        "reviewed dependent edits must be accepted: {}",
        output_text(&accepted)
    );
    let output = fixture.public(&["continue"])?;
    let response: Value = serde_json::from_slice(&output.stdout)?;
    let commit = response["data"][0]["commit"]
        .as_str()
        .ok_or_else(|| format!("missing completed commit: {}", output_text(&output)))?;
    let repo = Repository::open(&fixture.root)?;
    let commit = repo.find_commit(git2::Oid::from_str(commit)?)?;
    let tree = commit.tree()?;
    let dependent = tree.get_path(Path::new("unrelated.txt"))?;
    let blob = repo.find_blob(dependent.id())?;
    assert_eq!(
        (
            output.status.code(),
            commit.parent_id(0)?,
            commit.parent_id(1)?,
            blob.content(),
            fs::read(fixture.root.join("unrelated.txt"))?,
        ),
        (
            Some(0),
            merge.current,
            merge.incoming,
            bytes.as_slice(),
            bytes.to_vec(),
        ),
        "the merge must contain exactly the reviewed dependent value"
    );
    Ok(())
}

#[test]
fn continue_preserves_unrelated_staged_additions_and_deletions() -> TestResult {
    let (fixture, merge) = Fixture::new()?;
    let engine = GitRepository::discover(&fixture.root)?;
    fs::write(fixture.root.join("added.txt"), b"staged addition\n")?;
    engine.add_worktree_path("added.txt", 0o100644)?;
    engine.remove_path("unrelated.txt")?;
    let index_tree = engine.write_tree()?;
    let added = b"working edit after staged addition\n";
    let deleted = b"working edit after staged deletion\n";
    fs::write(fixture.root.join("added.txt"), added)?;
    fs::write(fixture.root.join("unrelated.txt"), deleted)?;

    let output = fixture.public(&["continue"])?;
    let response: Value = serde_json::from_slice(&output.stdout)?;
    let commit = response["data"][0]["commit"]
        .as_str()
        .ok_or_else(|| format!("missing completed commit: {}", output_text(&output)))?;
    let repo = Repository::open(&fixture.root)?;
    assert_eq!(
        (
            output.status.code(),
            repo.find_commit(git2::Oid::from_str(commit)?)?.tree_id(),
            GitRepository::discover(&fixture.root)?.write_tree()?,
            fs::read(fixture.root.join("added.txt"))?,
            fs::read(fixture.root.join("unrelated.txt"))?,
        ),
        (
            Some(0),
            merge.resolved,
            index_tree,
            added.to_vec(),
            deleted.to_vec(),
        ),
        "continuation must retain staged additions and deletions as pending work"
    );
    Ok(())
}

#[test]
fn merge_continue_recovers_staged_work_after_commit() -> TestResult {
    let (fixture, merge) = Fixture::new()?;
    let engine = GitRepository::discover(&fixture.root)?;
    fs::write(
        fixture.root.join("unrelated.txt"),
        b"staged recovery work\n",
    )?;
    engine.add_worktree_path("unrelated.txt", 0o100644)?;
    let index_tree = engine.write_tree()?;
    let completed = fixture.complete(&merge)?;
    let bytes = b"working recovery work\n";
    fs::write(fixture.root.join("unrelated.txt"), bytes)?;

    let output = fixture.public(&["continue"])?;
    let response: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(
        (
            output.status.code(),
            response["data"][0]["commit"].as_str(),
            GitRepository::discover(&fixture.root)?.write_tree()?,
            fs::read(fixture.root.join("unrelated.txt"))?,
        ),
        (
            Some(0),
            Some(completed.to_string().as_str()),
            index_tree,
            bytes.to_vec(),
        ),
        "completed-commit recovery must retain staged and working edits: {}",
        output_text(&output)
    );
    Ok(())
}

#[test]
fn continue_clean_transaction_preserves_pending_user_edits() -> TestResult {
    let (fixture, merge) = Fixture::with_changes(true, false)?;
    let engine = GitRepository::discover(&fixture.root)?;
    fs::write(
        fixture.root.join("added.txt"),
        b"staged unrelated addition\n",
    )?;
    engine.add_worktree_path("added.txt", 0o100644)?;
    let index_tree = engine.write_tree()?;
    let bytes = b"unaccepted working dependency edit\n";
    fs::write(fixture.root.join("unrelated.txt"), bytes)?;

    let output = fixture.public(&["continue"])?;
    let response: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(
        (
            output.status.code(),
            response["data"][0]["status"].as_str(),
            GitRepository::discover(&fixture.root)?.write_tree()?,
            fs::read(fixture.root.join("unrelated.txt"))?,
        ),
        (Some(0), Some("completed"), index_tree, bytes.to_vec(),),
        "clean-transaction replay must preserve staged and working edits: {}",
        output_text(&output)
    );
    let repo = Repository::open(&fixture.root)?;
    let commit = repo.head()?.peel_to_commit()?;
    assert_eq!(commit.tree_id(), merge.resolved);
    Ok(())
}

#[test]
fn resolve_rejects_non_regular_dependent_modes_without_mutation() -> TestResult {
    let (fixture, _) = Fixture::with_dependent_mode(true, true, 0o120000)?;
    fs::remove_file(fixture.root.join("unrelated.txt"))?;
    let transaction = fixture.transaction_bytes()?;
    let index = GitRepository::discover(&fixture.root)?.write_tree()?;

    let output = fixture.public(&["resolve", "unrelated.txt"])?;
    let response: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(
        (
            output.status.code(),
            response["error"].as_str().is_some_and(|error| {
                error.contains("unsupported merge resolution mode 120000 at unrelated.txt")
            }),
            fixture.transaction_bytes()?,
            GitRepository::discover(&fixture.root)?.write_tree()?,
        ),
        (Some(1), true, transaction, index),
        "unsupported resolution modes must retain the transaction and index: {}",
        output_text(&output)
    );
    Ok(())
}

#[test]
fn continue_rejects_non_regular_modes_after_acceptance_without_mutation() -> TestResult {
    let (fixture, merge) = Fixture::with_dependent_change(true)?;
    let output = fixture.public(&["resolve", "unrelated.txt"])?;
    assert_eq!(output.status.code(), Some(0), "{}", output_text(&output));
    let engine = GitRepository::discover(&fixture.root)?;
    engine.add_worktree_path("unrelated.txt", 0o120000)?;
    fs::remove_file(fixture.root.join("unrelated.txt"))?;
    let transaction = fixture.transaction_bytes()?;
    let index = engine.write_tree()?;

    let output = fixture.public(&["continue"])?;
    let response: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(
        (
            output.status.code(),
            response["error"].as_str().is_some_and(|error| {
                error.contains("unsupported merge resolution mode 120000 at unrelated.txt")
            }),
            Repository::open(&fixture.root)?.head()?.target(),
            fs::read(fixture.paths.merge_transaction_path("main")).ok(),
            GitRepository::discover(&fixture.root)?.write_tree()?,
        ),
        (Some(1), true, Some(merge.current), Some(transaction), index),
        "continuation must retain accepted work if its mode changes: {}",
        output_text(&output)
    );
    Ok(())
}

#[test]
fn continue_advances_automatic_paths_and_preserves_user_staging() -> TestResult {
    check_automatic_index_advancement(false)
}

#[test]
fn continue_advances_automatic_paths_during_completed_recovery() -> TestResult {
    check_automatic_index_advancement(true)
}

#[test]
fn continue_keeps_same_size_edits_to_automatic_paths_visible() -> TestResult {
    let (fixture, merge) = Fixture::with_dependent_change(true)?;
    let repo = Repository::open(&fixture.root)?;
    GitRepository::discover(&fixture.root)?
        .read_tree(repo.find_commit(merge.current)?.tree_id())?;
    let path = Path::new("unrelated.txt");
    let mut bytes = fs::read(fixture.root.join(path))?;
    bytes[0] = b'X';
    fs::write(fixture.root.join(path), bytes)?;

    let output = fixture.public(&["continue"])?;
    assert_eq!(output.status.code(), Some(0), "{}", output_text(&output));
    let repo = Repository::open(&fixture.root)?;
    assert_eq!(repo.head()?.peel_to_commit()?.tree_id(), merge.resolved);
    assert_eq!(repo.status_file(path)?, git2::Status::WT_MODIFIED);
    Ok(())
}

fn check_automatic_index_advancement(completed: bool) -> TestResult {
    let (fixture, merge) = Fixture::with_dependent_change(true)?;
    let repo = Repository::open(&fixture.root)?;
    let engine = GitRepository::discover(&fixture.root)?;
    engine.read_tree(repo.find_commit(merge.current)?.tree_id())?;
    engine.add_worktree_path("conflicted.txt", 0o100644)?;
    let staged = b"staged unrelated addition\n";
    fs::write(fixture.root.join("added.txt"), staged)?;
    engine.add_worktree_path("added.txt", 0o100644)?;
    let staged_blob = repo.blob(staged)?;
    let resolved_tree = repo.find_tree(merge.resolved)?;
    let mut expected = repo.treebuilder(Some(&resolved_tree))?;
    expected.insert("added.txt", staged_blob, 0o100644)?;
    let expected_index = expected.write()?;
    if completed {
        fixture.complete(&merge)?;
    }
    let working = b"later working addition\n";
    fs::write(fixture.root.join("added.txt"), working)?;

    let output = fixture.public(&["continue"])?;
    let response: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(
        (
            output.status.code(),
            response["data"][0]["status"].as_str(),
            GitRepository::discover(&fixture.root)?.write_tree()?,
            fs::read(fixture.root.join("added.txt"))?,
            fs::read(fixture.root.join("unrelated.txt"))?,
        ),
        (
            Some(0),
            Some("completed"),
            expected_index,
            working.to_vec(),
            b"incoming dependency\n".to_vec(),
        ),
        "automatic paths must advance without changing staged or working user edits: {}",
        output_text(&output)
    );
    let index = Repository::open(&fixture.root)?.index()?;
    let automatic = index
        .get_path(Path::new("unrelated.txt"), 0)
        .ok_or("missing automatic merge entry")?;
    assert_eq!(
        u64::from(automatic.file_size),
        fs::metadata(fixture.root.join("unrelated.txt"))?.len(),
        "continue must cache the verified worktree size for a clean automatic merge"
    );
    Ok(())
}

fn reachable_count(root: &Path) -> TestResult<usize> {
    let repo = Repository::open(root)?;
    let mut walk = repo.revwalk()?;
    walk.push_head()?;
    Ok(walk.count())
}

fn read_transaction(fixture: &Fixture) -> TestResult<MergeTransaction> {
    Ok(serde_json::from_slice(&fs::read(
        fixture.paths.merge_transaction_path("main"),
    )?)?)
}

fn write_transaction(fixture: &Fixture, transaction: &MergeTransaction) -> TestResult {
    Ok(sidecar::write_json_atomic(
        &fixture.paths.merge_transaction_path("main"),
        transaction,
    )?)
}

fn wrong_completed_tree(repo: &Repository, resolved: git2::Oid) -> TestResult<git2::Oid> {
    let tree = repo.find_tree(resolved)?;
    let mut builder = repo.treebuilder(Some(&tree))?;
    let blob = repo.blob(b"wrong completed candidate tree\n")?;
    builder.insert("conflicted.txt", blob, 0o100644)?;
    Ok(builder.write()?)
}

#[test]
fn merge_continue_recovers_post_commit_checkout_failure() -> TestResult {
    let (fixture, merge) = Fixture::new()?;
    let completed = fixture.complete(&merge)?;
    let count_before_retry = reachable_count(&fixture.root)?;
    fs::write(
        fixture.root.join("unrelated.txt"),
        b"later dirty unrelated repair\n",
    )?;
    fs::write(
        fixture.root.join("conflicted.txt"),
        b"later dirty conflict repair\n",
    )?;
    fs::write(
        fixture.root.join("later-untracked.txt"),
        b"later untracked bytes\n",
    )?;

    let recovery = fixture.public(&["continue"])?;
    assert_eq!(
        recovery.status.code(),
        Some(0),
        "completed merge retry must succeed; {}",
        output_text(&recovery)
    );
    let response: Value = serde_json::from_slice(&recovery.stdout)?;
    let row = response["data"]
        .as_array()
        .and_then(|rows| rows.first())
        .ok_or("missing merge output")?;
    assert_eq!(row["status"], "completed");
    assert_eq!(row["commit"].as_str(), Some(completed.to_string().as_str()));
    assert_eq!(
        row["parents"].as_array().ok_or("missing parents")?[0].as_str(),
        Some(merge.current.to_string().as_str())
    );
    assert_eq!(
        row["parents"].as_array().ok_or("missing parents")?[1].as_str(),
        Some(merge.incoming.to_string().as_str())
    );

    let repo = Repository::open(&fixture.root)?;
    assert_eq!(repo.head()?.target(), Some(completed));
    assert_eq!(repo.refname_to_id("refs/heads/main")?, completed);
    let engine = GitRepository::discover(&fixture.root)?;
    assert_eq!(engine.write_tree()?, merge.resolved);
    assert_eq!(
        fs::read(fixture.root.join("unrelated.txt"))?,
        b"later dirty unrelated repair\n"
    );
    assert_eq!(
        fs::read(fixture.root.join("conflicted.txt"))?,
        b"later dirty conflict repair\n"
    );
    assert_eq!(
        fs::read(fixture.root.join("later-untracked.txt"))?,
        b"later untracked bytes\n"
    );
    let (store, _) = conflicts::read_conflict_store(&fixture.paths.conflicts_path("main"))?;
    assert!(store.conflicts.is_empty());

    let assign = fixture.public(&["assign", "-c", "relay-recovered", "unrelated.txt"])?;
    assert_eq!(
        assign.status.code(),
        Some(0),
        "assign state-clear failed: {}",
        output_text(&assign)
    );
    let again = fixture.public(&["continue"])?;
    assert_ne!(again.status.code(), Some(0));
    assert!(output_text(&again).contains("no merge in progress to continue"));
    assert_eq!(
        Repository::open(&fixture.root)?.head()?.target(),
        Some(completed)
    );
    assert_eq!(reachable_count(&fixture.root)?, count_before_retry);
    drop(repo);
    Ok(())
}

#[test]
fn merge_continue_reversed_parents_retain_state() -> TestResult {
    let (fixture, merge) = Fixture::new()?;
    let completed = fixture.complete(&merge)?;
    let mut tx = read_transaction(&fixture)?;
    tx.current_commit = merge.incoming.to_string();
    tx.incoming_commit = merge.current.to_string();
    tx.source_stream = None;
    write_transaction(&fixture, &tx)?;
    let tx_before = fixture.transaction_bytes()?;
    let conflict_before = fixture.conflict_bytes()?;
    let retry = fixture.public(&["continue"])?;
    assert_ne!(retry.status.code(), Some(0));
    assert!(output_text(&retry).contains("merge target refs/heads/main changed"));
    assert_eq!(fixture.transaction_bytes()?, tx_before);
    assert_eq!(fixture.conflict_bytes()?, conflict_before);
    assert_eq!(
        Repository::open(&fixture.root)?.head()?.target(),
        Some(completed)
    );
    Ok(())
}

#[test]
fn merge_continue_wrong_completed_tree_retain_state() -> TestResult {
    let (fixture, merge) = Fixture::new()?;
    let completed = fixture.complete(&merge)?;
    let repo = Repository::open(&fixture.root)?;
    let tx_before = fixture.transaction_bytes()?;
    let conflict_before = fixture.conflict_bytes()?;
    assert_eq!(
        GitRepository::discover(&fixture.root)?.write_tree()?,
        merge.resolved
    );

    let wrong_tree = wrong_completed_tree(&repo, merge.resolved)?;
    let ours = repo.find_commit(merge.current)?;
    let theirs = repo.find_commit(merge.incoming)?;
    let signature = Signature::now("Relay Merge Regression", "relay-recovery@example.invalid")?;
    let candidate = repo.commit(
        None,
        &signature,
        &signature,
        "wrong completed candidate",
        &repo.find_tree(wrong_tree)?,
        &[&ours, &theirs],
    )?;
    repo.reference_matching(
        "refs/heads/main",
        candidate,
        true,
        completed,
        "set wrong completed candidate",
    )?;
    drop(theirs);
    drop(ours);

    let retry = fixture.public(&["continue"])?;
    assert_ne!(retry.status.code(), Some(0));
    assert!(output_text(&retry).contains("merge target refs/heads/main changed"));
    assert_eq!(fixture.transaction_bytes()?, tx_before);
    assert_eq!(fixture.conflict_bytes()?, conflict_before);
    assert_eq!(repo.refname_to_id("refs/heads/main")?, candidate);
    assert_eq!(repo.head()?.target(), Some(candidate));
    assert_ne!(candidate, completed);
    assert_eq!(
        GitRepository::discover(&fixture.root)?.write_tree()?,
        merge.resolved
    );
    Ok(())
}

#[test]
fn merge_continue_index_lock_retains_and_recovers() -> TestResult {
    let (fixture, merge) = Fixture::new()?;
    let completed = fixture.complete(&merge)?;
    let count_before_retry = reachable_count(&fixture.root)?;
    let tx_before = fixture.transaction_bytes()?;
    let conflict_before = fixture.conflict_bytes()?;
    let lock = fixture.root.join(".git").join("index.lock");
    fs::write(&lock, LOCK_SENTINEL)?;
    let locked = fixture.public(&["continue"])?;
    assert_ne!(locked.status.code(), Some(0));
    assert!(output_text(&locked).contains("the index is locked"));
    assert_eq!(fs::read(&lock)?, LOCK_SENTINEL);
    assert_eq!(fixture.transaction_bytes()?, tx_before);
    assert_eq!(fixture.conflict_bytes()?, conflict_before);
    fs::remove_file(&lock)?;
    let recovered = fixture.public(&["continue"])?;
    assert_eq!(
        recovered.status.code(),
        Some(0),
        "index-lock retry recovery failed: {}",
        output_text(&recovered)
    );
    let response: Value = serde_json::from_slice(&recovered.stdout)?;
    let row = response["data"]
        .as_array()
        .and_then(|rows| rows.first())
        .ok_or("missing merge output")?;
    assert_eq!(row["status"], "completed");
    assert_eq!(row["commit"].as_str(), Some(completed.to_string().as_str()));
    assert_eq!(
        row["parents"].as_array().ok_or("missing parents")?[0].as_str(),
        Some(merge.current.to_string().as_str())
    );
    assert_eq!(
        row["parents"].as_array().ok_or("missing parents")?[1].as_str(),
        Some(merge.incoming.to_string().as_str())
    );
    let repo = Repository::open(&fixture.root)?;
    assert_eq!(repo.head()?.target(), Some(completed));
    assert_eq!(repo.refname_to_id("refs/heads/main")?, completed);
    assert_eq!(
        GitRepository::discover(&fixture.root)?.write_tree()?,
        merge.resolved
    );
    let (store, _) = conflicts::read_conflict_store(&fixture.paths.conflicts_path("main"))?;
    assert!(store.conflicts.is_empty());
    let again = fixture.public(&["continue"])?;
    assert_ne!(again.status.code(), Some(0));
    assert!(output_text(&again).contains("no merge in progress to continue"));
    assert_eq!(
        Repository::open(&fixture.root)?.head()?.target(),
        Some(completed)
    );
    assert_eq!(
        Repository::open(&fixture.root)?.refname_to_id("refs/heads/main")?,
        completed
    );
    assert_eq!(reachable_count(&fixture.root)?, count_before_retry);
    Ok(())
}
