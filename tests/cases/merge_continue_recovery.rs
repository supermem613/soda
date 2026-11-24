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
use std::process::{Command, Output};
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

const TEST_TIMESTAMP: &str = "2026-11-24T14:50:38.000Z";
const LOCK_SENTINEL: &[u8] = b"relay merge owned index lock\n";

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    global_config: PathBuf,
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
        let root = std::env::current_dir()?
            .join(".sd")
            .join("relay-56f3-fixtures")
            .join(Uuid::new_v4().to_string());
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

        let current = commit_from_base(&repo, base, b"current side\n", "current")?;
        let incoming = commit_from_base(&repo, base, b"incoming side\n", "incoming")?;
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
            global_config,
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
        assert_eq!(result.conflicts.len(), 1);
        assert_eq!(result.conflicts[0].path, "conflicted.txt");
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
        fs::write(root.join("conflicted.txt"), b"resolved relay bytes\n")?;
        engine.add_worktree_path("conflicted.txt", 0o100644)?;
        let partial_tree = repo.find_tree(result.partial_tree)?;
        let mut resolved_builder = repo.treebuilder(Some(&partial_tree))?;
        let resolved_blob = repo.blob(b"resolved relay bytes\n")?;
        resolved_builder.insert("conflicted.txt", resolved_blob, 0o100644)?;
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
            target_ref: "refs/heads/main".to_owned(),
            source_stream: Some("refs/remotes/origin/main".to_owned()),
            touched_paths: result.touched_paths,
            created_at: TEST_TIMESTAMP.to_owned(),
            sidequest_name: None,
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
        Ok(Command::new(env!("CARGO_BIN_EXE_sd"))
            .current_dir(&self.root)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("LOCALAPPDATA", &self.home)
            .env("GIT_CONFIG_GLOBAL", &self.global_config)
            .env("GIT_CONFIG_SYSTEM", &self.global_config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(args)
            .output()?)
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
) -> TestResult<git2::Oid> {
    let parent = repo.find_commit(base)?;
    let parent_tree = parent.tree()?;
    let mut builder = repo.treebuilder(Some(&parent_tree))?;
    let blob = repo.blob(conflicted)?;
    builder.insert("conflicted.txt", blob, 0o100644)?;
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
