use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use git2::{Oid, Repository, Signature};
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde_json::Value;
use uuid::Uuid;

use super::{parse_pull, parse_push, parse_sync, Outcome};

trait ClassifiedFailure<T> {
    fn classified(self, context: &str) -> T;
}

impl<T> ClassifiedFailure<T> for Option<T> {
    fn classified(self, context: &str) -> T {
        match self {
            Some(value) => value,
            None => panic!("{context}"),
        }
    }
}

impl<T, E: std::fmt::Debug> ClassifiedFailure<T> for Result<T, E> {
    fn classified(self, context: &str) -> T {
        match self {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error:?}"),
        }
    }
}

const HTTPS_TEST_HOST: &str = "127.0.0.1";

fn public_shape_outcome(status: &str, stream: &str) -> Result<Outcome, git2::Error> {
    Ok(Outcome {
        status: status.to_owned(),
        stream: stream.to_owned(),
        remote: "origin".to_owned(),
        branch: "topic".to_owned(),
        target_ref: "refs/heads/topic".to_owned(),
        previous_tip: Oid::from_str("0000000000000000000000000000000000000001")?,
        mine: Oid::from_str("1111111111111111111111111111111111111111")?,
        other: Some(Oid::from_str("2222222222222222222222222222222222222222")?),
        ahead: 2,
        behind: 3,
        pulled: 3,
        pushed: 2,
        conflicts: 0,
        commits: vec![super::PulledCommit {
            sha: "2222222222222222222222222222222222222222".to_owned(),
            subject: "remote change".to_owned(),
        }],
        files_changed: 4,
        action: None,
        integration: None,
    })
}

#[test]
fn fetch_only_public_shape_preserves_tip_and_missing_remote_variants() -> Result<(), git2::Error> {
    let mut outcome = public_shape_outcome("fetched", super::DEFAULT_STREAM)?;
    let mut expected = serde_json::json!([{
        "status": "fetched",
        "remote": "origin",
        "upstream": "origin/topic",
        "commit": "1111111111111111111111111111111111111111",
        "fetched": "2222222222222222222222222222222222222222",
        "ahead": 2,
        "behind": 3,
        "commits": [{ "sha": "2222222222222222222222222222222222222222", "subject": "remote change" }],
        "filesChanged": 4,
        "worktreeUpdated": false,
        "published": false,
    }]);
    assert_eq!(outcome.pull_value(true), expected);

    outcome.status = "no-remote".to_owned();
    outcome.other = None;
    outcome.ahead = 0;
    outcome.behind = 0;
    outcome.commits.clear();
    outcome.files_changed = 0;
    outcome.action = Some("missing".to_owned());
    expected[0]["status"] = serde_json::json!("up-to-date");
    expected[0]["fetched"] = Value::Null;
    expected[0]["ahead"] = serde_json::json!(0);
    expected[0]["behind"] = serde_json::json!(0);
    expected[0]["commits"] = serde_json::json!([]);
    expected[0]["filesChanged"] = serde_json::json!(0);
    assert_eq!(outcome.pull_value(true), expected);

    outcome.action = Some("no-remote".to_owned());
    assert_eq!(
        outcome.pull_value(true),
        serde_json::json!([{
            "status": "up-to-date",
            "remote": "origin",
            "upstream": "origin/topic",
            "commit": "1111111111111111111111111111111111111111",
            "ahead": 0,
            "behind": 0,
            "commits": [],
            "filesChanged": 0,
            "worktreeUpdated": false,
            "published": false,
        }])
    );
    Ok(())
}

#[test]
fn default_fast_forward_public_shape_reports_single_checkout_without_merge(
) -> Result<(), git2::Error> {
    let outcome = public_shape_outcome("fast-forward", super::DEFAULT_STREAM)?;
    assert_eq!(
        outcome.pull_value(false),
        serde_json::json!([{
            "status": "fast-forward",
            "branch": "topic",
            "remote": "origin",
            "upstream": "origin/topic",
            "previousTip": "0000000000000000000000000000000000000001",
            "commit": "1111111111111111111111111111111111111111",
            "remoteTip": "2222222222222222222222222222222222222222",
            "ahead": 2,
            "behind": 3,
            "worktree": true,
            "attempts": 1,
            "unioned": 0,
            "combined": 0,
            "pulled": 3,
            "commits": [{ "sha": "2222222222222222222222222222222222222222", "subject": "remote change" }],
            "filesChanged": 4,
        }])
    );
    Ok(())
}

#[test]
fn named_publication_public_shape_preserves_binding_and_commit() -> Result<(), git2::Error> {
    let outcome = public_shape_outcome("published", "topic-stream")?;
    assert_eq!(
        outcome.push_value(),
        serde_json::json!([{
            "status": "published",
            "stream": "topic-stream",
            "branch": "topic",
            "remote": "origin",
            "upstream": "origin/topic",
            "previousTip": "2222222222222222222222222222222222222222",
            "commit": "1111111111111111111111111111111111111111",
            "remoteTip": "1111111111111111111111111111111111111111",
            "ahead": 2,
            "behind": 3,
            "pushed": 2,
            "commits": [{ "sha": "2222222222222222222222222222222222222222", "subject": "remote change" }],
            "filesChanged": 4,
        }])
    );
    let pulled = outcome.pull_value(false);
    assert_eq!(
        pulled[0]["previousTip"],
        "0000000000000000000000000000000000000001"
    );
    assert_eq!(pulled[0]["pulled"], 3);
    assert_eq!(pulled[0]["filesChanged"], 4);
    let default = public_shape_outcome("published", super::DEFAULT_STREAM)?;
    assert_eq!(default.push_value()[0]["pushed"], 2);
    assert_eq!(
        default.push_value()[0]["previousTip"],
        "2222222222222222222222222222222222222222"
    );
    assert_eq!(
        default.push_value()[0]["remoteTip"],
        "1111111111111111111111111111111111111111"
    );
    Ok(())
}

struct TempRepository(PathBuf);

impl TempRepository {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soda-remote-sync-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).classified("create remote sync test directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempRepository {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn init_repository(path: &Path) -> Repository {
    let repository = Repository::init(path).classified("initialize test repository");
    repository
        .set_head("refs/heads/main")
        .classified("set test repository HEAD");
    let mut config = repository
        .config()
        .classified("open test repository config");
    config
        .set_str("user.name", "Soda Phase 12")
        .classified("set test user name");
    config
        .set_str("user.email", "phase12@example.test")
        .classified("set test user email");
    repository
}

fn commit_file(repository: &Repository, path: &str, contents: &str, message: &str) -> Oid {
    let worktree = repository.workdir().classified("test repository worktree");
    let file = worktree.join(path);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).classified("create test file parent");
    }
    fs::write(&file, contents).classified("write test file");

    let mut index = repository.index().classified("open test index");
    index
        .add_path(Path::new(path))
        .classified("stage test file in index");
    index.write().classified("write test index");
    let tree_id = index.write_tree().classified("write test tree");
    let tree = repository.find_tree(tree_id).classified("read test tree");
    let signature =
        Signature::now("Soda Phase 12", "phase12@example.test").classified("create test signature");
    let parent = repository
        .head()
        .ok()
        .and_then(|head| head.target())
        .and_then(|target| repository.find_commit(target).ok());
    let parents = parent.iter().collect::<Vec<_>>();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &parents,
        )
        .classified("create test commit")
}

fn push_branch(repository: &Repository, branch: &str) {
    let mut remote = repository
        .find_remote("origin")
        .classified("find test origin");
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    remote
        .push(&[refspec.as_str()], None)
        .classified("push test branch");
}

fn push_block_fixture(
) -> Result<(TempRepository, Repository, Repository, PathBuf), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let bare = Repository::init_bare(&bare_path)?;
    let client = init_repository(&client_path);
    client.remote("origin", bare_path.to_str().ok_or("policy remote path")?)?;
    commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    bare.set_head("refs/heads/main")?;
    crate::workspace_init::initialize(&client_path, "push-block-test")?;
    Ok((temporary, bare, client, client_path))
}

fn assert_pull_index_lock_preserves(
    named: bool,
    diverged: bool,
    pull: &[&str],
    expected: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    fn saved(path: &Path) -> Result<Option<Vec<u8>>, std::io::Error> {
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
    let (temporary, bare, client, root) = push_block_fixture()?;
    client.config()?.set_bool("core.autocrlf", false)?;
    if named {
        policy_cli(&root, &["stream", "create", "topic"])?;
        policy_cli(&root, &["stream", "bind", "origin/main"])?;
    }
    if diverged {
        fs::write(root.join("local.txt"), b"local\n")?;
        policy_cli(&root, &["submit", "-d", "Local change"])?;
    }
    let other = git2::build::RepoBuilder::new()
        .remote_create(|repository, name, url| {
            repository.config()?.set_bool("core.autocrlf", false)?;
            repository.remote(name, url)
        })
        .clone(
            bare.path().to_str().ok_or("remote path")?,
            &temporary.path().join("other"),
        )?;
    commit_file(&other, "incoming.txt", "incoming\n", "Incoming change");
    push_branch(&other, "main");
    let context = crate::workspace_init::cli_workspace_for_transaction_recovery(
        &root,
        "pull-index-publication",
    )?;
    let target =
        super::resolve_target(&context, "pull-index-publication", None, None, false, true)?;
    let old_head = client.head()?.target();
    let old_ref = client.refname_to_id(&target.target_ref)?;
    let old_index = fs::read(client.path().join("index"))?;
    let old_bytes = fs::read(root.join("README.md"))?;
    let paths = crate::workspace_paths::WorkspacePaths::new(context.store.workspace_root());
    let transaction_path = paths.merge_transaction_path(&context.worktree);
    let conflict_path = paths.conflicts_path(&context.worktree);
    let old_transaction = saved(&transaction_path)?;
    let old_conflicts = saved(&conflict_path)?;
    let lock_path = client.path().join("index.lock");
    fs::write(&lock_path, b"another index writer\n")?;
    let output = crate::render_at(&root, pull.iter().copied());
    assert_eq!(
        output.exit_code,
        crate::COMMAND_ERROR_EXIT_CODE,
        "{}",
        output.stdout
    );
    assert!(output.stdout.contains("locked"), "{}", output.stdout);
    assert_eq!(client.head()?.target(), old_head);
    assert_eq!(client.refname_to_id(&target.target_ref)?, old_ref);
    assert_eq!(fs::read(client.path().join("index"))?, old_index);
    assert_eq!(fs::read(root.join("README.md"))?, old_bytes);
    assert_eq!(saved(&transaction_path)?, old_transaction);
    assert_eq!(saved(&conflict_path)?, old_conflicts);
    assert_eq!(fs::read(&lock_path)?, b"another index writer\n");
    assert_eq!(
        policy_cli(&root, &["status"])?["data"]["summary"]["clean"],
        true
    );
    fs::remove_file(&lock_path)?;
    let outcome = policy_cli(&root, pull)?;
    assert_eq!(outcome["data"][0]["status"], expected);
    assert_eq!(fs::read(root.join("incoming.txt"))?, b"incoming\n");
    if diverged {
        assert_eq!(fs::read(root.join("local.txt"))?, b"local\n");
    }
    Ok(())
}

#[test]
fn pull_index_lock_preserves_default_fast_forward() -> Result<(), Box<dyn std::error::Error>> {
    assert_pull_index_lock_preserves(false, false, &["pull"], "fast-forward")
}

#[test]
fn pull_index_lock_preserves_default_merge() -> Result<(), Box<dyn std::error::Error>> {
    assert_pull_index_lock_preserves(false, true, &["pull", "-M", "merge"], "merged")
}

#[test]
fn pull_index_lock_preserves_default_rebase() -> Result<(), Box<dyn std::error::Error>> {
    assert_pull_index_lock_preserves(false, true, &["pull"], "rebased")
}

/// The branch update is the last step, so the index and the worktree must go back.
#[test]
fn pull_rebase_restores_the_checkout_when_the_branch_update_fails(
) -> Result<(), Box<dyn std::error::Error>> {
    let (temporary, bare, client, root) = push_block_fixture()?;
    let local = commit_file(&client, "local.txt", "local\n", "local");
    let other = Repository::clone(
        bare.path().to_str().ok_or("remote path")?,
        temporary.path().join("other"),
    )?;
    commit_file(&other, "incoming.txt", "incoming\n", "incoming");
    push_branch(&other, "main");
    policy_cli(&root, &["pull", "-e"])?;
    // The rollback may drop the tree cache of the index, so compare what the index records.
    let index_entries = || -> Result<Vec<_>, git2::Error> {
        let mut index = client.index()?;
        index.read(true)?;
        Ok(index
            .iter()
            .map(|entry| (entry.path, entry.id, entry.mode, entry.flags >> 12))
            .collect())
    };
    let index = index_entries()?;

    let failure = crate::git_engine::TestFailRefCommitGuard::arm();
    let refused = crate::render_at(&root, ["pull"]);
    drop(failure);
    assert_eq!(
        refused.exit_code,
        crate::COMMAND_ERROR_EXIT_CODE,
        "{}",
        refused.stdout
    );
    assert_eq!(policy_tip(&client, "refs/heads/main")?, local);
    assert_eq!(client.head()?.name()?, "refs/heads/main");
    assert_eq!(index_entries()?, index);
    assert_eq!(fs::read_to_string(root.join("local.txt"))?, "local\n");
    assert!(!root.join("incoming.txt").exists());

    let pulled = policy_cli(&root, &["pull"])?;
    assert_eq!(pulled["data"][0]["status"], "rebased", "{pulled}");
    assert_eq!(
        policy_cli(&root, &["status"])?["data"]["summary"]["clean"],
        true
    );
    Ok(())
}

#[test]
fn pull_index_lock_preserves_named_fast_forward() -> Result<(), Box<dyn std::error::Error>> {
    assert_pull_index_lock_preserves(true, false, &["pull"], "fast-forward")
}

#[test]
fn pull_index_lock_preserves_named_merge() -> Result<(), Box<dyn std::error::Error>> {
    assert_pull_index_lock_preserves(true, true, &["pull"], "merged")
}

#[test]
fn remote_commands_report_progress_phases() -> Result<(), Box<dyn std::error::Error>> {
    let (temporary, bare, client, source_root) = push_block_fixture()?;
    let root = temporary.path().join("progress-client");
    let source = source_root.to_str().ok_or("remote path")?;
    let destination = root.to_str().ok_or("clone destination")?;
    let (cloned, phases) = crate::progress::capture("clone", || {
        crate::render_at(temporary.path(), ["clone", source, destination])
    });
    assert_eq!(
        phases,
        ["Cloning repository", "Initializing workspace"],
        "{}",
        cloned.stdout
    );
    assert_eq!(cloned.exit_code, 0, "{}", cloned.stdout);
    let repository = Repository::open(&root)?;
    repository.remote_set_url("origin", bare.path().to_str().ok_or("bare remote path")?)?;

    let incoming = commit_file(&client, "incoming.txt", "incoming\n", "incoming");
    push_branch(&client, "main");
    let (pulled, phases) = crate::progress::capture("pull", || crate::render_at(&root, ["pull"]));
    assert_eq!(
        phases,
        [
            "Inspecting workspace",
            "Fetching remote changes",
            "Comparing local and remote history",
            "Updating worktree",
        ]
    );
    assert_eq!(pulled.exit_code, 0, "{}", pulled.stdout);
    assert_eq!(repository.head()?.target(), Some(incoming));

    let local = commit_file(&repository, "local.txt", "local\n", "local");
    let (pushed, phases) = crate::progress::capture("push", || crate::render_at(&root, ["push"]));
    assert_eq!(
        phases,
        [
            "Inspecting workspace",
            "Fetching remote changes",
            "Comparing local and remote history",
            "Running pre-push hooks",
            "Pushing local changes",
        ]
    );
    assert_eq!(pushed.exit_code, 0, "{}", pushed.stdout);
    assert_eq!(
        bare.find_reference("refs/heads/main")?.target(),
        Some(local)
    );

    let synced = commit_file(&repository, "sync.txt", "sync\n", "sync");
    let (output, phases) = crate::progress::capture("sync", || crate::render_at(&root, ["sync"]));
    assert_eq!(
        phases,
        [
            "Inspecting workspace",
            "Fetching remote changes",
            "Comparing local and remote history",
            "Comparing local and remote history",
            "Running pre-push hooks",
            "Pushing local changes",
        ]
    );
    assert_eq!(output.exit_code, 0, "{}", output.stdout);
    assert_eq!(
        bare.find_reference("refs/heads/main")?.target(),
        Some(synced)
    );
    Ok(())
}

fn policy_cli(root: &Path, args: &[&str]) -> Result<Value, Box<dyn std::error::Error>> {
    let output = crate::render_at(root, args.iter().copied());
    assert_eq!(output.exit_code, 0, "{}", output.stdout);
    Ok(serde_json::from_str(&output.stdout)?)
}

fn policy_tip(repository: &Repository, reference: &str) -> Result<Oid, Box<dyn std::error::Error>> {
    Ok(repository
        .find_reference(reference)?
        .target()
        .ok_or("policy ref tip")?)
}

fn policy_sidecars(root: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>, Box<dyn std::error::Error>> {
    let context = crate::workspace_init::cli_workspace(root, "policy-snapshot")?;
    let pending = context.store.pending_path();
    let directory = pending.parent().ok_or("policy worktree directory")?;
    let mut snapshot = BTreeMap::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            snapshot.insert(PathBuf::from(entry.file_name()), fs::read(entry.path())?);
        }
    }
    Ok(snapshot)
}

#[test]
fn commit_block_refuses_remote_merge_before_local_mutation(
) -> Result<(), Box<dyn std::error::Error>> {
    for args in [
        vec!["pull"],
        vec!["pull", "-M", "merge"],
        vec!["pull", "-M", "merge", "-k"],
        vec!["sync", "-f", "-k"],
    ] {
        let (temporary, bare, client, root) = push_block_fixture()?;
        let other = Repository::clone(
            bare.path().to_str().ok_or("remote merge path")?,
            temporary.path().join("other"),
        )?;
        let local = commit_file(&client, "local.txt", "local\n", "local divergence");
        let incoming = commit_file(&other, "incoming.txt", "incoming\n", "remote divergence");
        push_branch(&other, "main");
        policy_cli(&root, &["config", "set", "commit.blocked", "true"])?;
        let before = policy_sidecars(&root)?;
        let index = fs::read(client.path().join("index"))?;
        let readme = fs::read(root.join("README.md"))?;
        let preview = policy_cli(&root, &["pull", "-n"])?;
        assert_eq!(preview["data"][0]["status"], "preview");
        let refusal = crate::render_at(&root, args.iter().copied());
        assert!(
            refusal.stdout.contains("commit.blocked=true"),
            "{}",
            refusal.stdout
        );
        assert_eq!(refusal.exit_code, crate::COMMAND_ERROR_EXIT_CODE);
        assert_eq!(policy_tip(&client, "refs/heads/main")?, local);
        assert_eq!(fs::read(client.path().join("index"))?, index);
        assert_eq!(fs::read(root.join("README.md"))?, readme);
        assert_eq!(fs::read_to_string(root.join("local.txt"))?, "local\n");
        assert_eq!(policy_sidecars(&root)?, before);
        assert_eq!(policy_tip(&client, "refs/remotes/origin/main")?, incoming);
        policy_cli(&root, &["config", "set", "commit.blocked", "false"])?;
        let merged = policy_cli(&root, &["pull", "-M", "merge"])?;
        assert_eq!(merged["data"][0]["status"], "merged");
        let commit = client.find_commit(policy_tip(&client, "refs/heads/main")?)?;
        assert_eq!(commit.parent_id(0)?, local);
        assert_eq!(commit.parent_id(1)?, incoming);
    }
    Ok(())
}

#[test]
fn commit_block_allows_conflict_resolution_and_abort_but_refuses_continuation(
) -> Result<(), Box<dyn std::error::Error>> {
    for args in [
        vec!["continue"],
        vec!["submit", "-d", "Continue blocked merge"],
    ] {
        let (temporary, bare, client, root) = push_block_fixture()?;
        let other = Repository::clone(
            bare.path().to_str().ok_or("remote conflict path")?,
            temporary.path().join("other"),
        )?;
        let local = commit_file(&client, "README.md", "local\n", "local conflict");
        let incoming = commit_file(&other, "README.md", "incoming\n", "remote conflict");
        push_branch(&other, "main");
        policy_cli(&root, &["config", "set", "commit.blocked", "true"])?;
        let prepared = policy_cli(&root, &["pull", "-M", "merge"])?;
        assert_eq!(prepared["data"][0]["status"], "conflicted");
        policy_cli(&root, &["resolve", "README.md", "-r", "other"])?;
        let before = policy_sidecars(&root)?;
        let index = fs::read(client.path().join("index"))?;
        let refusal = crate::render_at(&root, args.iter().copied());
        assert!(
            refusal.stdout.contains("commit.blocked=true"),
            "{}",
            refusal.stdout
        );
        assert_eq!(refusal.exit_code, crate::COMMAND_ERROR_EXIT_CODE);
        assert_eq!(policy_tip(&client, "refs/heads/main")?, local);
        assert_eq!(fs::read_to_string(root.join("README.md"))?, "incoming\n");
        assert_eq!(fs::read(client.path().join("index"))?, index);
        assert_eq!(policy_sidecars(&root)?, before);
        policy_cli(&root, &["abort"])?;
        assert_eq!(policy_tip(&client, "refs/heads/main")?, local);
        assert_eq!(fs::read_to_string(root.join("README.md"))?, "local\n");
        let prepared = policy_cli(&root, &["pull", "-M", "merge"])?;
        assert_eq!(prepared["data"][0]["status"], "conflicted");
        policy_cli(&root, &["resolve", "README.md", "-r", "other"])?;
        policy_cli(&root, &["config", "set", "commit.blocked", "false"])?;
        policy_cli(&root, &args)?;
        let merged = client.find_commit(policy_tip(&client, "refs/heads/main")?)?;
        assert_eq!(merged.parent_id(0)?, local);
        assert_eq!(merged.parent_id(1)?, incoming);
    }
    Ok(())
}

#[test]
fn commit_block_allows_publication_and_fast_forward() -> Result<(), Box<dyn std::error::Error>> {
    let (temporary, bare, client, root) = push_block_fixture()?;
    let local = commit_file(&client, "local.txt", "local\n", "existing local commit");
    policy_cli(&root, &["config", "set", "commit.blocked", "true"])?;
    policy_cli(&root, &["push"])?;
    assert_eq!(policy_tip(&bare, "refs/heads/main")?, local);
    let other = Repository::clone(
        bare.path().to_str().ok_or("fast-forward remote")?,
        temporary.path().join("other"),
    )?;
    let incoming = commit_file(
        &other,
        "incoming.txt",
        "incoming\n",
        "existing remote commit",
    );
    push_branch(&other, "main");
    let pulled = policy_cli(&root, &["pull"])?;
    assert_eq!(pulled["data"][0]["status"], "fast-forward");
    assert_eq!(policy_tip(&client, "refs/heads/main")?, incoming);
    assert_eq!(
        fs::read_to_string(root.join("incoming.txt"))?
            .lines()
            .collect::<Vec<_>>(),
        vec!["incoming"]
    );
    let noop = policy_cli(&root, &["sync"])?;
    assert_eq!(policy_tip(&client, "refs/heads/main")?, incoming);
    assert!(noop["data"].is_array());
    policy_cli(&root, &["config", "set", "push.blocked", "true"])?;
    let refusal = crate::render_at(&root, ["push"]);
    assert!(refusal.stdout.contains("push.blocked=true"));
    assert_eq!(refusal.exit_code, crate::COMMAND_ERROR_EXIT_CODE);
    Ok(())
}

#[test]
fn carried_pending_publication_rolls_back_when_stream_ref_is_locked(
) -> Result<(), Box<dyn std::error::Error>> {
    let (temporary, bare, client, root) = push_block_fixture()?;
    let other = Repository::clone(
        bare.path().to_str().ok_or("carried rollback remote")?,
        temporary.path().join("other"),
    )?;
    policy_cli(&root, &["stream", "create", "topic"])?;
    fs::write(root.join("README.md"), "carried work\n")?;
    policy_cli(&root, &["assign", "-c", "default", "README.md"])?;
    commit_file(&other, "README.md", "incoming work\n", "advance default");
    push_branch(&other, "main");

    let paths = crate::workspace_paths::WorkspacePaths::from_repo_root(&root);
    let context = crate::workspace_init::cli_workspace(&root, "rollback-snapshot")?;
    let pending_path = context.store.pending_path();
    let conflicts_path = paths.conflicts_path(&context.worktree);
    let pending = fs::read(&pending_path)?;
    let conflicts = super::read_optional_file(&conflicts_path)?;
    let head = client.head()?.target();
    let index_entries = || -> Result<Vec<_>, git2::Error> {
        let mut index = client.index()?;
        index.read(true)?;
        Ok(index
            .iter()
            .map(|entry| (entry.path, entry.id, entry.mode))
            .collect())
    };
    let index = index_entries()?;
    let reference = "refs/sd/streams/topic";
    let tip = policy_tip(&client, reference)?;
    let reference_lease = client
        .path()
        .join("refs")
        .join("sd")
        .join("streams")
        .join("topic.lock");
    fs::write(&reference_lease, b"foreign reference lease")?;

    let output = crate::render_at(&root, ["pull"]);
    assert_eq!(
        output.exit_code,
        crate::COMMAND_ERROR_EXIT_CODE,
        "{}",
        output.stdout
    );
    assert!(
        output
            .stdout
            .contains("could not update the named-stream reference after rebase"),
        "{}",
        output.stdout
    );
    assert_eq!(fs::read(&pending_path)?, pending);
    assert_eq!(super::read_optional_file(&conflicts_path)?, conflicts);
    assert_eq!(client.head()?.target(), head);
    assert_eq!(policy_tip(&client, reference)?, tip);
    assert_eq!(index_entries()?, index);
    assert_eq!(fs::read(root.join("README.md"))?, b"carried work\n");
    assert_eq!(fs::read(&reference_lease)?, b"foreign reference lease");
    Ok(())
}

#[test]
fn commit_block_refuses_named_rebase_before_carried_work_changes(
) -> Result<(), Box<dyn std::error::Error>> {
    for diverged in [false, true] {
        let (temporary, bare, client, root) = push_block_fixture()?;
        let other = Repository::clone(
            bare.path().to_str().ok_or("named rebase remote")?,
            temporary.path().join("other"),
        )?;
        policy_cli(&root, &["stream", "create", "topic"])?;
        if diverged {
            fs::write(root.join("topic.txt"), "topic\n")?;
            policy_cli(&root, &["submit", "-d", "Topic commit"])?;
        }
        let old_tip = client.head()?.target().ok_or("named stream HEAD")?;
        fs::write(root.join("README.md"), "carried work\n")?;
        let incoming = commit_file(&other, "incoming.txt", "incoming\n", "new default base");
        push_branch(&other, "main");
        policy_cli(&root, &["config", "set", "commit.blocked", "true"])?;
        let before = policy_sidecars(&root)?;
        let index = fs::read(client.path().join("index"))?;
        let output = crate::render_at(&root, ["pull"]);
        if diverged {
            assert!(
                output.stdout.contains("commit.blocked=true"),
                "{}",
                output.stdout
            );
            assert_eq!(output.exit_code, crate::COMMAND_ERROR_EXIT_CODE);
            assert_eq!(client.head()?.target(), Some(old_tip));
            assert_eq!(fs::read(client.path().join("index"))?, index);
            assert_eq!(policy_sidecars(&root)?, before);
            assert_eq!(
                fs::read_to_string(root.join("README.md"))?,
                "carried work\n"
            );
            policy_cli(&root, &["config", "set", "commit.blocked", "false"])?;
            policy_cli(&root, &["pull"])?;
        } else {
            assert_eq!(
                output.exit_code,
                crate::SUCCESS_EXIT_CODE,
                "{}",
                output.stdout
            );
            assert_eq!(client.head()?.target(), Some(incoming));
        }
        let new_tip = client.head()?.target().ok_or("reconciled named tip")?;
        assert!(new_tip == incoming || client.graph_descendant_of(new_tip, incoming)?);
        assert_eq!(
            fs::read_to_string(root.join("README.md"))?,
            "carried work\n"
        );
    }
    Ok(())
}

#[test]
fn push_block_refuses_all_publishing_commands_before_mutation(
) -> Result<(), Box<dyn std::error::Error>> {
    for args in [
        vec!["push"],
        vec!["push", "-n"],
        vec!["sync"],
        vec!["sync", "-f"],
        vec!["sync", "-f", "-k"],
        vec!["sync", "-n"],
        vec!["repair", "-p"],
        vec!["repair", "-p", "-n"],
    ] {
        let (temporary, bare, client, root) = push_block_fixture()?;
        let base = policy_tip(&bare, "refs/heads/main")?;
        let local = commit_file(&client, "local.txt", "local\n", "local");
        let remote = if args[0] == "sync" {
            let other = Repository::clone(
                bare.path().to_str().ok_or("clone policy remote")?,
                temporary.path().join("other"),
            )?;
            let tip = commit_file(&other, "remote.txt", "remote\n", "remote");
            push_branch(&other, "main");
            tip
        } else {
            base
        };
        let tracking = policy_tip(&client, "refs/remotes/origin/main")?;
        policy_cli(&root, &["config", "set", "push.blocked", "true"])?;
        let output = crate::render_at(&root, args.iter().copied());
        assert_eq!(
            output.exit_code,
            crate::COMMAND_ERROR_EXIT_CODE,
            "{args:?}: {}",
            output.stdout
        );
        assert!(
            output.stdout.contains("push.blocked=true"),
            "{args:?}: {}",
            output.stdout
        );
        assert_eq!(policy_tip(&bare, "refs/heads/main")?, remote);
        assert_eq!(policy_tip(&client, "refs/heads/main")?, local);
        assert_eq!(policy_tip(&client, "refs/remotes/origin/main")?, tracking);
        assert_eq!(fs::read_to_string(root.join("local.txt"))?, "local\n");
    }
    Ok(())
}

#[test]
fn push_block_allows_pull_resolution_local_commits_and_unblocking(
) -> Result<(), Box<dyn std::error::Error>> {
    let (temporary, bare, client, root) = push_block_fixture()?;
    let other = Repository::clone(
        bare.path().to_str().ok_or("clone policy remote")?,
        temporary.path().join("other"),
    )?;
    let incoming = commit_file(&other, "README.md", "incoming\n", "incoming");
    push_branch(&other, "main");
    policy_cli(&root, &["config", "set", "push.blocked", "true"])?;
    let pulled = policy_cli(&root, &["pull"])?;
    assert_eq!(pulled["data"][0]["status"], "fast-forward");
    assert_eq!(policy_tip(&client, "refs/heads/main")?, incoming);
    fs::write(root.join("README.md"), "local\n")?;
    let submitted = policy_cli(&root, &["submit", "-d", "Local work"])?;
    let local = Oid::from_str(
        submitted["data"][0]["commit"]
            .as_str()
            .ok_or("local commit ID")?,
    )?;
    assert_eq!(policy_tip(&client, "refs/heads/main")?, local);
    assert_eq!(policy_tip(&bare, "refs/heads/main")?, incoming);
    let incoming = commit_file(
        &other,
        "README.md",
        "resolved incoming\n",
        "remote conflict",
    );
    push_branch(&other, "main");
    let pulled = policy_cli(&root, &["pull", "-M", "merge"])?;
    assert_eq!(pulled["data"][0]["status"], "conflicted");
    policy_cli(&root, &["resolve", "README.md", "-r", "other"])?;
    policy_cli(&root, &["continue"])?;
    let merged = client.find_commit(policy_tip(&client, "refs/heads/main")?)?;
    assert_eq!(merged.parent_count(), 2);
    assert_eq!(
        fs::read_to_string(root.join("README.md"))?,
        "resolved incoming\n"
    );
    assert_eq!(policy_tip(&bare, "refs/heads/main")?, incoming);
    policy_cli(&root, &["config", "set", "push.blocked", "false"])?;
    policy_cli(&root, &["push"])?;
    assert_eq!(policy_tip(&bare, "refs/heads/main")?, merged.id());
    Ok(())
}

#[test]
fn push_block_covers_linked_worktrees_and_named_streams() -> Result<(), Box<dyn std::error::Error>>
{
    let (temporary, bare, client, root) = push_block_fixture()?;
    let tip = policy_tip(&bare, "refs/heads/main")?;
    let linked = temporary.path().join("linked");
    client.worktree("linked", &linked, None)?;
    policy_cli(&root, &["config", "set", "push.blocked", "true"])?;
    let output = crate::render_at(&linked, ["push"]);
    assert_eq!(
        output.exit_code,
        crate::COMMAND_ERROR_EXIT_CODE,
        "{}",
        output.stdout
    );
    assert!(
        output.stdout.contains("push.blocked=true"),
        "{}",
        output.stdout
    );
    policy_cli(&root, &["stream", "create", "feature"])?;
    let output = crate::render_at(&root, ["push", "feature"]);
    assert_eq!(
        output.exit_code,
        crate::COMMAND_ERROR_EXIT_CODE,
        "{}",
        output.stdout
    );
    assert!(
        output.stdout.contains("push.blocked=true"),
        "{}",
        output.stdout
    );
    assert_eq!(policy_tip(&bare, "refs/heads/main")?, tip);
    Ok(())
}

#[test]
fn push_block_transport_refuses_force_after_policy_changes(
) -> Result<(), Box<dyn std::error::Error>> {
    let (_temporary, bare, client, root) = push_block_fixture()?;
    let remote = policy_tip(&bare, "refs/heads/main")?;
    let local = commit_file(&client, "local.txt", "local\n", "local");
    let context =
        crate::workspace_init::cli_workspace_for_transaction_recovery(&root, "transport-policy")?;
    let target = super::StreamTarget {
        stream: "default".to_owned(),
        remote: "origin".to_owned(),
        branch: "main".to_owned(),
        target_ref: "refs/heads/main".to_owned(),
        source_ref: "refs/heads/main".to_owned(),
        mine: local,
        last_pushed_tip: Some(remote),
        lease_allowed: true,
    };
    policy_cli(&root, &["config", "set", "push.blocked", "true"])?;
    for lease in [None, Some(remote)] {
        let error = super::push_ref(&context, &target, lease.is_some(), lease)
            .err()
            .classified("transport must recheck policy");
        assert!(error.to_string().contains("push.blocked=true"));
        assert_eq!(policy_tip(&bare, "refs/heads/main")?, remote);
        assert_eq!(policy_tip(&client, "refs/heads/main")?, local);
    }
    Ok(())
}

#[test]
fn push_ref_does_not_publish_unapproved_commit_added_after_target_capture(
) -> Result<(), Box<dyn std::error::Error>> {
    let (_temporary, bare, client, root) = push_block_fixture()?;
    let remote = policy_tip(&bare, "refs/heads/main")?;
    let approved = commit_file(&client, "approved.txt", "approved\n", "approved");
    let unapproved = commit_file(&client, "unapproved.txt", "unapproved\n", "unapproved");
    assert_ne!(approved, unapproved);

    let context =
        crate::workspace_init::cli_workspace_for_transaction_recovery(&root, "pinned-push-oid")?;
    // Target was captured and pre-push approved at `approved`, while local
    // `refs/heads/main` already moved to `unapproved`.
    let target = super::StreamTarget {
        stream: "default".to_owned(),
        remote: "origin".to_owned(),
        branch: "main".to_owned(),
        target_ref: "refs/heads/main".to_owned(),
        source_ref: "refs/heads/main".to_owned(),
        mine: approved,
        last_pushed_tip: Some(remote),
        lease_allowed: true,
    };

    let result = super::push_ref(&context, &target, false, None);
    let bare_tip = policy_tip(&bare, "refs/heads/main")?;
    assert_ne!(
        bare_tip, unapproved,
        "push must never publish an unapproved commit past target.mine"
    );
    match result {
        Ok(()) => assert_eq!(
            bare_tip, approved,
            "successful push must publish the exact hook-approved OID"
        ),
        Err(_) => assert_eq!(
            bare_tip, remote,
            "refused push must leave the remote branch untouched"
        ),
    }
    Ok(())
}

fn status(value: &Value) -> &str {
    value
        .as_array()
        .and_then(|records| records.first())
        .and_then(|record| record.get("status"))
        .and_then(Value::as_str)
        .classified("remote sync status")
}

#[test]
fn endpoint_lease_identifies_the_git_address_before_same_host_redirects(
) -> Result<(), Box<dyn std::error::Error>> {
    let (_temporary, bare, client, root) = push_block_fixture()?;
    let server = HttpsGitServer::new(bare.path()).classified("start local HTTPS server");
    let _pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    let moved = server.url.replace("/remote.git", "/moved.git");
    client.remote_set_url("origin", &moved)?;
    let preview = policy_cli(&root, &["push", "-n"])?;
    let id = preview["data"][0]["pushEndpointId"]
        .as_str()
        .ok_or("HTTPS ID")?;
    let guarded = policy_cli(&root, &["push", "-n", "-E", id])?;
    assert_eq!(guarded["data"][0]["pushEndpoint"], moved);
    assert_eq!(
        guarded["data"][0]["remoteTip"],
        policy_tip(&bare, "refs/heads/main")?.to_string()
    );
    client.remote_set_url("origin", &server.url)?;
    let direct = policy_cli(&root, &["push", "-n"])?;
    assert_ne!(
        direct["data"][0]["pushEndpointId"]
            .as_str()
            .ok_or("direct ID")?,
        id
    );
    Ok(())
}

#[test]
fn strict_http_shared_read_and_guarded_push() -> Result<(), Box<dyn std::error::Error>> {
    for redirect in [false, true] {
        let (_temporary, bare, client, root) = push_block_fixture()?;
        let base = policy_tip(&bare, "refs/heads/main")?;
        let server = HttpsGitServer::with_auth_behavior(
            bare.path(),
            None,
            HttpsAuthBehavior::PlainHttp { redirect },
        )
        .classified("start smart HTTP server");
        client.remote_set_pushurl("origin", Some(&server.url))?;
        client.config()?.set_bool("soda.noRedirects", true)?;
        policy_cli(&root, &["stream", "bind", "origin/main"])?;
        commit_file(&client, "local.txt", "local\n", "local ahead");
        let local = policy_tip(&client, "refs/heads/main")?;
        let view = policy_cli(&root, &["files", "-s", "-p", "-B", "-H", "local.txt"])?;
        assert_eq!(view["data"]["commits"][0]["commit"], local.to_string());
        assert_eq!(view["data"]["remoteTip"], base.to_string());
        assert_eq!(
            server
                .counts
                .lock()
                .classified("request counts")
                .upload_advertisement,
            1
        );
        let id = view["data"]["pushEndpointId"].as_str().ok_or("strict ID")?;
        client.config()?.set_bool("soda.noRedirects", false)?;
        let mismatch = crate::render_at(&root, ["push", "-n", "-E", id]);
        assert!(
            mismatch.stdout.contains("endpoint mismatch"),
            "{}",
            mismatch.stdout
        );
        client.config()?.set_bool("soda.noRedirects", true)?;
        let push = crate::render_at(
            &root,
            [
                "push",
                "-E",
                id,
                "-s",
                &local.to_string(),
                "-e",
                &base.to_string(),
            ],
        );
        let counts = server.stop_with_counts().classified("stop smart HTTP");
        assert_eq!(counts.receive_pack, 1, "{} {counts:?}", push.stdout);
        if redirect {
            assert!(
                push.exit_code == 1 && push.stdout.contains("redirect refused"),
                "{}",
                push.stdout
            );
            assert_eq!(policy_tip(&bare, "refs/heads/main")?, base);
        } else {
            assert_eq!(push.exit_code, 0, "{}", push.stdout);
            assert_eq!(policy_tip(&bare, "refs/heads/main")?, local);
        }
    }
    Ok(())
}

#[test]
fn endpoint_lease_refuses_offsite_inspection() -> Result<(), Box<dyn std::error::Error>> {
    check_offsite_redirect("service=git-upload-pack")
}

#[test]
fn endpoint_lease_refuses_offsite_transfer() -> Result<(), Box<dyn std::error::Error>> {
    check_offsite_redirect("service=git-receive-pack")
}

fn check_offsite_redirect(service: &'static str) -> Result<(), Box<dyn std::error::Error>> {
    let (_temporary, bare, client, root) = push_block_fixture()?;
    let base = policy_tip(&bare, "refs/heads/main")?;
    let server = HttpsGitServer::with_auth_behavior(
        bare.path(),
        None,
        HttpsAuthBehavior::RedirectAfterPreview(service),
    )
    .classified("start local HTTPS server");
    let _pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    client.remote_set_url("origin", &server.url)?;
    commit_file(&client, "local.txt", "local\n", "local ahead");
    let preview = policy_cli(&root, &["push", "-n"])?;
    let id = preview["data"][0]["pushEndpointId"]
        .as_str()
        .ok_or("HTTPS ID")?;
    let result = crate::render_at(&root, ["push", "-E", id]);
    let counts = server
        .stop_with_counts()
        .classified("stop local HTTPS server");
    assert!(
        result.exit_code == 1 && result.stdout.contains("cannot redirect from"),
        "{} {counts:?}",
        result.stdout
    );
    assert_eq!(counts.upload_advertisement, 2);
    assert_eq!(
        counts.receive_advertisement,
        usize::from(service == "service=git-receive-pack")
    );
    assert_eq!(policy_tip(&bare, "refs/heads/main")?, base);
    Ok(())
}

#[derive(Clone, Debug, Default)]
struct RequestCounts {
    accepted_requests: usize,
    responded_requests: usize,
    authenticated_requests: usize,
    upload_advertisement: usize,
    upload_pack: usize,
    upload_pack_wants: Vec<String>,
    upload_pack_depths: Vec<u32>,
    receive_advertisement: usize,
    receive_pack: usize,
    tls_requests: usize,
    server_error: Option<String>,
}

struct HttpsGitServer {
    address: SocketAddr,
    stopping: Arc<AtomicBool>,
    counts: Arc<Mutex<RequestCounts>>,
    url: String,
    certificate_der: Vec<u8>,
    thread: Option<JoinHandle<Result<(), Box<dyn std::error::Error + Send + Sync>>>>,
}

#[derive(Clone, Copy)]
enum HttpsAuthBehavior {
    Accept,
    PlainHttp {
        redirect: bool,
    },
    #[cfg(windows)]
    Reject,
    #[cfg(windows)]
    Redirect,
    RedirectAfterPreview(&'static str),
    RejectUpdate,
    RotateDetachedHeadOnSecondAdvertisement(Oid),
}

impl HttpsGitServer {
    fn new(bare_path: &Path) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Self::with_challenge(bare_path, None)
    }

    fn with_challenge(
        bare_path: &Path,
        challenge: Option<&'static str>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Self::with_auth_behavior(bare_path, challenge, HttpsAuthBehavior::Accept)
    }

    fn with_auth_behavior(
        bare_path: &Path,
        challenge: Option<&'static str>,
        auth_behavior: HttpsAuthBehavior,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let mut ca_params = CertificateParams::default();
        ca_params
            .distinguished_name
            .push(DnType::CommonName, "Soda HTTPS test CA");
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca_key_pair = KeyPair::generate()?;
        let ca_certificate = ca_params.self_signed(&ca_key_pair)?;
        let server_params = CertificateParams::new(vec![HTTPS_TEST_HOST.to_owned()])?;
        let server_key_pair = KeyPair::generate()?;
        let server_certificate =
            server_params.signed_by(&server_key_pair, &ca_certificate, &ca_key_pair)?;
        let certificate_der = server_certificate.der().as_ref().to_vec();
        let server_config = ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(certificate_der.clone())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(server_key_pair.serialize_der())),
        )?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let plain = matches!(auth_behavior, HttpsAuthBehavior::PlainHttp { .. });
        let scheme = if plain { "http" } else { "https" };
        let url = format!("{scheme}://{address}/remote.git");
        let counts = Arc::new(Mutex::new(RequestCounts::default()));
        let worker_bare_path = bare_path.to_owned();
        let worker_counts = Arc::clone(&counts);
        let stopping = Arc::new(AtomicBool::new(false));
        let worker_stopping = Arc::clone(&stopping);
        let server_config = Arc::new(server_config);
        let thread = thread::spawn(
            move || -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
                loop {
                    let (socket, _) = listener.accept()?;
                    if worker_stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let serve = |mut socket: TcpStream| {
                        if plain {
                            return serve_git_request(
                                &mut socket,
                                address,
                                &worker_bare_path,
                                worker_counts.as_ref(),
                                challenge,
                                auth_behavior,
                            );
                        }
                        let connection = ServerConnection::new(Arc::clone(&server_config))?;
                        serve_git_request(
                            &mut StreamOwned::new(connection, socket),
                            address,
                            &worker_bare_path,
                            worker_counts.as_ref(),
                            challenge,
                            auth_behavior,
                        )
                    };
                    if let Err(error) = serve(socket) {
                        let mut counts = worker_counts.lock().map_err(|error| {
                            std::io::Error::other(format!("record HTTPS server error: {error}"))
                        })?;
                        counts.server_error = Some(error.to_string());
                    }
                }
                Ok(())
            },
        );
        Ok(Self {
            address,
            stopping,
            counts,
            url,
            certificate_der,
            thread: Some(thread),
        })
    }

    fn assert_sync_published(&self) {
        let counts = self
            .counts
            .lock()
            .classified("lock final HTTPS request counts");
        assert!(counts.upload_advertisement > 0);
        assert!(counts.upload_pack > 0);
        assert!(counts.receive_advertisement > 0);
        assert!(counts.receive_pack > 0);
        assert_eq!(
            counts.tls_requests,
            counts.upload_advertisement
                + counts.upload_pack
                + counts.receive_advertisement
                + counts.receive_pack
        );
    }

    fn stop(mut self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.stop_and_join()
    }

    fn stop_with_counts(
        mut self,
    ) -> Result<RequestCounts, Box<dyn std::error::Error + Send + Sync>> {
        self.stop_and_join()?;
        let counts = self
            .counts
            .lock()
            .map_err(|error| {
                std::io::Error::other(format!("lock final HTTPS request counts: {error}"))
            })?
            .to_owned();
        Ok(counts)
    }

    fn stop_and_join(&mut self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.stopping.store(true, Ordering::Release);
        TcpStream::connect(self.address)?;
        let thread = self
            .thread
            .take()
            .ok_or_else(|| std::io::Error::other("test HTTPS server thread is missing"))?;
        thread
            .join()
            .map_err(|_| std::io::Error::other("test HTTPS server thread panicked"))??;
        Ok(())
    }
}

impl Drop for HttpsGitServer {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.stopping.store(true, Ordering::Release);
            let _ = TcpStream::connect(self.address);
            let _ = thread.join();
        }
    }
}

fn serve_git_request(
    stream: &mut (impl Read + Write),
    address: SocketAddr,
    bare_path: &Path,
    counts: &Mutex<RequestCounts>,
    challenge: Option<&str>,
    auth_behavior: HttpsAuthBehavior,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut reader = BufReader::new(&mut *stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut request_parts = request_line.split_whitespace();
    let method = request_parts.next().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "missing HTTP method")
    })?;
    let target = request_parts.next().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "missing HTTP target")
    })?;
    request_parts.next().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "missing HTTP version")
    })?;

    let mut content_length = 0;
    let mut chunked = false;
    let mut authenticated = false;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "incomplete HTTP headers",
            )
            .into());
        }
        if header == "\r\n" || header == "\n" {
            break;
        }
        let (name, value) = header.split_once(':').ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid HTTP header")
        })?;
        if name.eq_ignore_ascii_case("content-length") {
            content_length = value.trim().parse::<usize>()?;
        } else if name.eq_ignore_ascii_case("authorization") {
            authenticated = value.trim() == "Basic c29kYTpmaXh0dXJl";
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if !value.trim().eq_ignore_ascii_case("chunked") {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "unsupported Git request transfer encoding",
                )
                .into());
            }
            chunked = true;
        }
    }

    let body = if chunked {
        read_chunked_body(&mut reader)?
    } else {
        let mut body = vec![0; content_length];
        reader.read_exact(&mut body)?;
        body
    };
    drop(reader);

    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let redirect = {
        let mut counts = counts.lock().map_err(|error| {
            std::io::Error::other(format!("lock HTTPS request counts: {error}"))
        })?;
        counts.accepted_requests += 1;
        counts.tls_requests += 1;
        if authenticated {
            counts.authenticated_requests += 1;
        }
        match (method, path, query) {
            ("GET", "/remote.git/info/refs", "service=git-upload-pack") => {
                counts.upload_advertisement += 1;
            }
            ("POST", "/remote.git/git-upload-pack", "") => counts.upload_pack += 1,
            ("GET", "/remote.git/info/refs", "service=git-receive-pack") => {
                counts.receive_advertisement += 1;
            }
            ("POST", "/remote.git/git-receive-pack", "") => counts.receive_pack += 1,
            _ => {}
        }
        matches!(auth_behavior, HttpsAuthBehavior::RedirectAfterPreview(service)
            if query == service && counts.upload_advertisement > 1)
    };

    #[cfg(windows)]
    let reject_auth = matches!(auth_behavior, HttpsAuthBehavior::Reject);
    #[cfg(not(windows))]
    let reject_auth = false;
    if let Some(challenge) = challenge.filter(|_| !authenticated || reject_auth) {
        write!(
            stream,
            "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: {challenge}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
        stream.flush()?;
        counts
            .lock()
            .map_err(|error| {
                std::io::Error::other(format!("lock HTTPS challenge response count: {error}"))
            })?
            .responded_requests += 1;
        return Ok(());
    }

    #[cfg(windows)]
    if authenticated && matches!(auth_behavior, HttpsAuthBehavior::Redirect) {
        let port = address.port();
        write!(
            stream,
            "HTTP/1.1 302 Found\r\nLocation: https://localhost:{port}/remote.git/info/refs\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
        stream.flush()?;
        counts
            .lock()
            .map_err(|error| {
                std::io::Error::other(format!("lock HTTPS redirect response count: {error}"))
            })?
            .responded_requests += 1;
        return Ok(());
    }

    if matches!(
        auth_behavior,
        HttpsAuthBehavior::PlainHttp { redirect: true }
    ) && path == "/remote.git/git-receive-pack"
    {
        write!(stream,"HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{address}/other.git/git-receive-pack\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        return Ok(());
    }
    if redirect || (method == "GET" && path == "/moved.git/info/refs") {
        let mut address = address;
        if redirect {
            address.set_ip([127, 0, 0, 2].into());
        }
        write!(
            stream,
            "HTTP/1.1 302 Found\r\nLocation: https://{address}/remote.git/info/refs?{query}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
        stream.flush()?;
        return Ok(());
    }
    let repository = Repository::open_bare(bare_path)?;
    if let HttpsAuthBehavior::RotateDetachedHeadOnSecondAdvertisement(next_head) = auth_behavior {
        if method == "GET" && path == "/remote.git/info/refs" && query == "service=git-upload-pack"
        {
            let advertisement_count = counts
                .lock()
                .map_err(|error| std::io::Error::other(format!("lock HTTPS adv count: {error}")))?
                .upload_advertisement;
            if advertisement_count >= 2 {
                repository.set_head_detached(next_head)?;
            }
        }
    }
    let (status, content_type, response_body) = match (method, path, query) {
        ("GET", "/remote.git/info/refs", "service=git-upload-pack") => (
            200,
            "application/x-git-upload-pack-advertisement",
            advertisement(&repository, "git-upload-pack"),
        ),
        ("POST", "/remote.git/git-upload-pack", "") => {
            let (wants, depth, pack_response) = upload_pack(&repository, &body);
            let mut counts = counts.lock().map_err(|error| {
                std::io::Error::other(format!("lock HTTPS upload wants: {error}"))
            })?;
            counts.upload_pack_wants.extend(wants);
            if let Some(depth) = depth {
                counts.upload_pack_depths.push(depth);
            }
            (200, "application/x-git-upload-pack-result", pack_response)
        }
        ("GET", "/remote.git/info/refs", "service=git-receive-pack") => (
            200,
            "application/x-git-receive-pack-advertisement",
            advertisement(&repository, "git-receive-pack"),
        ),
        ("POST", "/remote.git/git-receive-pack", "") => (
            200,
            "application/x-git-receive-pack-result",
            if matches!(auth_behavior, HttpsAuthBehavior::RejectUpdate) {
                let mut response = pkt_line(b"unpack ok\n");
                response
                    .extend_from_slice(&pkt_line(b"ng refs/heads/main owned receive refusal\n"));
                response.extend_from_slice(b"0000");
                response
            } else {
                receive_pack(&repository, &body)
            },
        ),
        _ => (404, "text/plain", Vec::new()),
    };
    let status_text = if status == 200 { "OK" } else { "Not Found" };
    write!(
        stream,
        "HTTP/1.1 {status} {status_text}\r\nContent-Length: {}\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n",
        response_body.len()
    )?;
    stream.write_all(&response_body)?;
    stream.flush()?;
    counts
        .lock()
        .map_err(|error| std::io::Error::other(format!("lock HTTPS response count: {error}")))?
        .responded_requests += 1;
    Ok(())
}

fn read_chunked_body(reader: &mut impl BufRead) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut body = Vec::new();
    loop {
        let mut size_line = String::new();
        if reader.read_line(&mut size_line)? == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "incomplete Git request chunk size",
            )
            .into());
        }
        let size_text = size_line
            .trim_end_matches(['\r', '\n'])
            .split(';')
            .next()
            .unwrap_or_default();
        let chunk_size = usize::from_str_radix(size_text, 16)?;
        if chunk_size == 0 {
            loop {
                let mut trailer = String::new();
                if reader.read_line(&mut trailer)? == 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "incomplete Git request trailers",
                    )
                    .into());
                }
                if trailer == "\r\n" || trailer == "\n" {
                    return Ok(body);
                }
            }
        }

        let end = body.len().checked_add(chunk_size).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Git request body length overflow",
            )
        })?;
        let start = body.len();
        body.resize(end, 0);
        reader.read_exact(&mut body[start..])?;
        let mut chunk_ending = [0; 2];
        reader.read_exact(&mut chunk_ending)?;
        if chunk_ending != *b"\r\n" {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid Git request chunk ending",
            )
            .into());
        }
    }
}

fn pkt_line(value: &[u8]) -> Vec<u8> {
    let length = value.len() + 4;
    assert!(length <= 0xfff0, "test Git packet line is too large");
    let mut line = format!("{length:04x}").into_bytes();
    line.extend_from_slice(value);
    line
}

fn advertisement(repository: &Repository, service: &str) -> Vec<u8> {
    let detached_upload_head =
        service == "git-upload-pack" && repository.head_detached().unwrap_or(false);
    let target = if detached_upload_head {
        repository
            .head()
            .classified("read HTTPS advertised detached HEAD")
            .target()
            .classified("HTTPS advertised detached HEAD target")
    } else {
        repository
            .find_reference("refs/heads/main")
            .classified("read HTTPS advertised main")
            .target()
            .classified("HTTPS advertised main target")
    };
    let capabilities = if service == "git-upload-pack" {
        if detached_upload_head {
            "multi_ack_detailed no-done thin-pack side-band-64k ofs-delta shallow"
        } else {
            "multi_ack_detailed no-done thin-pack side-band-64k ofs-delta shallow symref=HEAD:refs/heads/main"
        }
    } else {
        "report-status"
    };
    let first_ref = if service == "git-upload-pack" {
        "HEAD"
    } else {
        "refs/heads/main"
    };
    let mut response = pkt_line(format!("# service={service}\n").as_bytes());
    response.extend_from_slice(b"0000");
    response.extend_from_slice(&pkt_line(
        format!("{target} {first_ref}\0{capabilities}\n").as_bytes(),
    ));
    if service == "git-upload-pack" {
        if !detached_upload_head {
            response.extend_from_slice(&pkt_line(format!("{target} refs/heads/main\n").as_bytes()));
        }
        let mut extra_refs = Vec::new();
        for reference in repository
            .references()
            .classified("list HTTPS advertised references")
        {
            let reference = reference.classified("read HTTPS advertised reference");
            let Ok(name) = reference.name() else {
                continue;
            };
            if !detached_upload_head && name == "refs/heads/main" {
                continue;
            }
            if let Some(oid) = reference.target() {
                extra_refs.push((name.to_owned(), oid));
                if let Ok(tag) = repository.find_tag(oid) {
                    if let Ok(peeled) = tag.peel() {
                        extra_refs.push((format!("{name}^{{}}"), peeled.id()));
                    }
                }
            }
        }
        extra_refs.sort_by(|left, right| left.0.cmp(&right.0));
        for (name, oid) in extra_refs {
            response.extend_from_slice(&pkt_line(format!("{oid} {name}\n").as_bytes()));
        }
    }
    response.extend_from_slice(b"0000");
    response
}

struct ParsedUploadPackRequest {
    wants: Vec<String>,
    depth: Option<u32>,
    has_done: bool,
}

fn parse_upload_pack_request(request: &[u8]) -> ParsedUploadPackRequest {
    let mut wants = Vec::new();
    let mut depth = None;
    let mut has_done = false;
    let mut cursor = request;
    while cursor.len() >= 4 {
        let Ok(length_text) = std::str::from_utf8(&cursor[..4]) else {
            break;
        };
        let Ok(length) = usize::from_str_radix(length_text, 16) else {
            break;
        };
        if length == 0 {
            cursor = &cursor[4..];
            continue;
        }
        if length < 4 || length > cursor.len() {
            break;
        }
        let payload = &cursor[4..length];
        if let Ok(line) = std::str::from_utf8(payload) {
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if let Some(rest) = trimmed.strip_prefix("want ") {
                if let Some(oid) = rest.split_whitespace().next() {
                    wants.push(oid.to_owned());
                }
            } else if let Some(rest) = trimmed.strip_prefix("deepen ") {
                if let Ok(parsed) = rest.trim().parse::<u32>() {
                    depth = Some(parsed);
                }
            } else if trimmed == "done" {
                has_done = true;
            }
        }
        cursor = &cursor[length..];
    }
    ParsedUploadPackRequest {
        wants,
        depth,
        has_done,
    }
}

fn collect_shallow_commits(
    repository: &Repository,
    roots: &[Oid],
    depth: u32,
) -> (Vec<Oid>, Vec<Oid>) {
    let mut included = std::collections::BTreeSet::new();
    let mut shallow_boundaries = std::collections::BTreeSet::new();
    let mut queue = std::collections::VecDeque::new();
    for &root in roots {
        queue.push_back((root, 1u32));
    }
    while let Some((oid, current_depth)) = queue.pop_front() {
        if !included.insert(oid) {
            continue;
        }
        let Ok(commit) = repository.find_commit(oid) else {
            continue;
        };
        if current_depth >= depth {
            if commit.parent_count() > 0 {
                shallow_boundaries.insert(oid);
            }
            continue;
        }
        for parent_id in commit.parent_ids() {
            queue.push_back((parent_id, current_depth + 1));
        }
    }
    (
        included.into_iter().collect(),
        shallow_boundaries.into_iter().collect(),
    )
}

fn upload_pack(repository: &Repository, request: &[u8]) -> (Vec<String>, Option<u32>, Vec<u8>) {
    assert!(request.windows(5).any(|window| window == b"want "));
    let parsed = parse_upload_pack_request(request);
    let wants = parsed.wants;
    let depth = parsed.depth;
    let want_oids: Vec<Oid> = if wants.is_empty() {
        let target = repository
            .find_reference("refs/heads/main")
            .classified("read HTTPS upload target")
            .target()
            .classified("HTTPS upload target");
        vec![target]
    } else {
        wants
            .iter()
            .map(|want| Oid::from_str(want).classified("parse HTTPS upload want oid"))
            .collect()
    };

    let mut response = Vec::new();
    let mut builder = repository
        .packbuilder()
        .classified("create HTTPS upload pack builder");
    if let Some(depth) = depth.filter(|&value| value > 0) {
        let (included_commits, shallow_boundaries) =
            collect_shallow_commits(repository, &want_oids, depth);
        for boundary in &shallow_boundaries {
            response.extend_from_slice(&pkt_line(format!("shallow {boundary}").as_bytes()));
        }
        response.extend_from_slice(b"0000");
        if !parsed.has_done {
            return (wants, Some(depth), response);
        }
        for commit_oid in included_commits {
            builder
                .insert_object(commit_oid, None)
                .classified("insert shallow commit");
            if let Ok(commit) = repository.find_commit(commit_oid) {
                builder
                    .insert_tree(commit.tree_id())
                    .classified("insert shallow commit tree");
            }
        }
    } else if wants.is_empty() {
        let commit = repository
            .find_commit(want_oids[0])
            .classified("read HTTPS upload commit");
        builder
            .insert_commit(commit.id())
            .classified("insert HTTPS upload commit");
    } else {
        let mut inserted = std::collections::BTreeSet::new();
        for oid in want_oids {
            if inserted.insert(oid) {
                if repository.find_commit(oid).is_ok() {
                    builder
                        .insert_commit(oid)
                        .classified("insert HTTPS upload wanted commit");
                } else if let Ok(tag) = repository.find_tag(oid) {
                    builder
                        .insert_object(oid, None)
                        .classified("insert HTTPS upload wanted tag");
                    if let Ok(peeled) = tag.peel() {
                        if repository.find_commit(peeled.id()).is_ok() {
                            builder
                                .insert_commit(peeled.id())
                                .classified("insert HTTPS upload tagged commit");
                        }
                    }
                } else {
                    builder
                        .insert_object(oid, None)
                        .classified("insert HTTPS upload wanted object");
                }
            }
        }
    }
    let mut pack = git2::Buf::new();
    builder
        .write_buf(&mut pack)
        .classified("write HTTPS upload pack");
    let pack: &[u8] = pack.as_ref();
    response.extend_from_slice(&pkt_line(b"NAK\n"));
    response.extend_from_slice(&pkt_line(b"\x02Found objects to send.\n"));
    for chunk in pack.chunks(65_515) {
        let mut sideband = Vec::with_capacity(chunk.len() + 1);
        sideband.push(1);
        sideband.extend_from_slice(chunk);
        response.extend_from_slice(&pkt_line(&sideband));
    }
    response.extend_from_slice(b"0000");
    (wants, depth, response)
}

fn receive_pack(repository: &Repository, request: &[u8]) -> Vec<u8> {
    let (command, pack) = receive_command_and_pack(request);
    let mut fields = command.splitn(3, ' ');
    let old = Oid::from_str(fields.next().classified("HTTPS receive old object"))
        .classified("parse HTTPS receive old object");
    let new = Oid::from_str(fields.next().classified("HTTPS receive new object"))
        .classified("parse HTTPS receive new object");
    let reference = fields
        .next()
        .classified("HTTPS receive reference")
        .split('\0')
        .next()
        .classified("HTTPS receive reference name");
    assert_eq!(reference, "refs/heads/main");
    assert_eq!(
        repository
            .find_reference(reference)
            .classified("read HTTPS receive old reference")
            .target()
            .classified("HTTPS receive old reference target"),
        old
    );
    assert!(pack.starts_with(b"PACK"), "HTTPS receive pack is required");
    index_pack(repository, pack);
    repository
        .reference(reference, new, true, "HTTPS receive-pack update")
        .classified("update HTTPS remote ref after pack");

    let mut response = pkt_line(b"unpack ok\n");
    response.extend_from_slice(&pkt_line(format!("ok {reference}\n").as_bytes()));
    response.extend_from_slice(b"0000");
    response
}

fn receive_command_and_pack(request: &[u8]) -> (&str, &[u8]) {
    let mut offset = 0;
    let mut command = None;
    loop {
        let packet_length = u16::from_str_radix(
            std::str::from_utf8(
                request
                    .get(offset..offset + 4)
                    .classified("HTTPS receive packet length"),
            )
            .classified("HTTPS receive packet length text"),
            16,
        )
        .classified("parse HTTPS receive packet length") as usize;
        offset += 4;
        if packet_length == 0 {
            break;
        }
        let payload_length = packet_length - 4;
        let payload = request
            .get(offset..offset + payload_length)
            .classified("HTTPS receive packet payload");
        offset += payload_length;
        if command.is_none() {
            command = Some(
                std::str::from_utf8(payload)
                    .classified("HTTPS receive command text")
                    .trim_end_matches('\n'),
            );
        }
    }
    (
        command.classified("HTTPS receive command"),
        request.get(offset..).classified("HTTPS receive pack"),
    )
}

fn index_pack(repository: &Repository, pack: &[u8]) {
    let pack_path = repository.path().join("objects").join("pack");
    let odb = repository
        .odb()
        .classified("open HTTPS remote object database");
    let mut indexer =
        git2::Indexer::new(Some(&odb), &pack_path, 0, true).classified("create HTTPS pack indexer");
    indexer
        .write_all(pack)
        .classified("ingest HTTPS receive pack");
    indexer.commit().classified("commit HTTPS receive pack");
}

#[test]
fn native_https_clone_accepts_authenticated_challenges(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for challenge in [
        None,
        Some("Basic realm=\"GitHub\""),
        Some("Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\""),
    ] {
        for existing_destination in [false, true] {
            let temporary = TempRepository::new();
            let bare_path = temporary.path().join("remote.git");
            let seed_path = temporary.path().join("seed");
            let destination = temporary.path().join("clone");
            let bare = Repository::init_bare(&bare_path)?;
            let seed = init_repository(&seed_path);
            seed.remote("origin", bare_path.to_str().ok_or("clone remote path")?)?;
            let expected = commit_file(&seed, "README.md", "clone\n", "clone");
            push_branch(&seed, "main");
            bare.set_head("refs/heads/main")?;
            if existing_destination {
                std::fs::create_dir(&destination)?;
            }
            let server = HttpsGitServer::with_challenge(&bare_path, challenge)?;
            let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
                HTTPS_TEST_HOST,
                &server.certificate_der,
            );
            let source = server.url.clone();
            let credential_url = source.clone();
            let provider = crate::git_engine::GitCredentialProvider::new(move |url, _, allowed| {
                assert_eq!(url, credential_url);
                assert!(allowed.contains(git2::CredentialType::USER_PASS_PLAINTEXT));
                Ok(crate::git_engine::GitCredential::UsernamePassword {
                    username: "soda".to_owned(),
                    password: "fixture".to_owned(),
                })
            });
            let result = crate::git_engine::GitRepository::clone_repository_authenticated(
                &source,
                &destination,
                Some(provider),
            );
            let counts = server.stop_with_counts()?;
            let cloned = result.map_err(|error| {
                format!("authenticated clone failed: {error}; counts: {counts:?}")
            })?;
            assert_eq!(
                cloned.resolve_reference("refs/heads/main")?.target,
                Some(expected)
            );
            assert_eq!(
                std::fs::read_to_string(destination.join("README.md"))?
                    .lines()
                    .collect::<Vec<_>>(),
                ["clone"]
            );
            let repository = Repository::open(&destination)?;
            assert_eq!(repository.head()?.name()?, "refs/heads/main");
            assert_eq!(repository.find_remote("origin")?.url()?, source);
            assert!(counts.upload_advertisement > 0);
            assert!(counts.upload_pack > 0);
            if challenge.is_some() {
                assert!(counts.authenticated_requests > 0);
            }
        }
    }
    Ok(())
}

#[test]
fn native_https_clone_fetches_only_target_branch_and_reports_live_progress(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let seed_path = temporary.path().join("seed");
    let bare = Repository::init_bare(&bare_path)?;
    let seed = init_repository(&seed_path);
    seed.remote("origin", bare_path.to_str().ok_or("clone remote path")?)?;
    let main_commit = commit_file(&seed, "README.md", "main\n", "main");
    push_branch(&seed, "main");
    bare.set_head("refs/heads/main")?;

    // Populate unrelated remote branches and tags to mirror large remotes (e.g. odsp-web
    // with 71,762 refs/heads/* and 292,131 refs/tags/*).
    let signature = Signature::now("Soda Fixture", "fixture@example.invalid")?;
    let main_tree = bare.find_commit(main_commit)?.tree()?;
    for index in 1..=3 {
        let blob = bare.blob(format!("branch-{index}\n").as_bytes())?;
        let mut tree_builder = bare.treebuilder(Some(&main_tree))?;
        tree_builder.insert("branch.txt", blob, 0o100644)?;
        let tree = bare.find_tree(tree_builder.write()?)?;
        let parent = bare.find_commit(main_commit)?;
        let commit_id = bare.commit(
            Some(&format!("refs/heads/feature/other-{index}")),
            &signature,
            &signature,
            &format!("other branch {index}"),
            &tree,
            &[&parent],
        )?;
        bare.reference(
            &format!("refs/tags/v{index}.0"),
            commit_id,
            true,
            "fixture tag",
        )?;
    }

    let server = HttpsGitServer::new(&bare_path)?;
    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    let destination = temporary.path().join("clone-default");
    let (result, progress_events) = crate::progress::capture_details("clone", || {
        crate::git_engine::GitRepository::clone_repository_authenticated(
            &server.url,
            &destination,
            None,
        )
    });
    let counts = server.stop_with_counts()?;
    let cloned = result.map_err(|error| format!("multi-branch clone failed: {error}"))?;
    assert_eq!(
        cloned.resolve_reference("refs/heads/main")?.target,
        Some(main_commit)
    );
    assert_eq!(
        counts.upload_pack_wants,
        vec![main_commit.to_string()],
        "default clone must negotiate only the target branch OID, not every advertised branch"
    );
    assert!(
        progress_events
            .iter()
            .any(|line| line.contains("remote: Found objects to send.")),
        "clone must emit remote sideband progress: {progress_events:?}"
    );
    assert!(
        progress_events
            .iter()
            .any(|line| line.starts_with("Receiving objects ") && line.contains("(100%, ")),
        "clone must emit object transfer progress with percentage and byte size: {progress_events:?}"
    );
    assert!(
        progress_events
            .iter()
            .any(|line| line.starts_with("Checking out files ") && line.ends_with(" (100%)")),
        "clone must emit checkout progress with percentage: {progress_events:?}"
    );

    let branch_server = HttpsGitServer::new(&bare_path)?;
    let _branch_certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &branch_server.certificate_der,
    );
    let selected_destination = temporary.path().join("clone-branch");
    let expected_branch_commit = bare
        .find_reference("refs/heads/feature/other-2")?
        .target()
        .ok_or("other-2 commit")?;
    let selected =
        crate::git_engine::GitRepository::clone_repository_authenticated_on_branch_for_test(
            &branch_server.url,
            &selected_destination,
            None,
            Some("feature/other-2"),
        )?;
    let branch_counts = branch_server.stop_with_counts()?;
    assert_eq!(
        selected
            .resolve_reference("refs/heads/feature/other-2")?
            .target,
        Some(expected_branch_commit)
    );
    assert_eq!(
        branch_counts.upload_pack_wants,
        vec![expected_branch_commit.to_string()],
        "-b clone must negotiate only the requested branch OID"
    );
    Ok(())
}

/// Verifies default clone fetches the advertised default branch when colliding HEAD refs exist.
#[test]
fn native_https_clone_fetches_default_branch_when_remote_has_colliding_head_refs(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for (case_label, colliding_ref) in [
        ("heads-head", "refs/heads/HEAD"),
        ("tags-head", "refs/tags/HEAD"),
        ("refs-head", "refs/HEAD"),
    ] {
        let temporary = TempRepository::new();
        let bare_path = temporary.path().join("remote.git");
        let seed_path = temporary.path().join("seed");
        let bare = Repository::init_bare(&bare_path)?;
        let seed = init_repository(&seed_path);
        seed.remote("origin", bare_path.to_str().ok_or("clone remote path")?)?;
        let colliding_commit = commit_file(&seed, "README.md", "colliding-head\n", "colliding");
        let main_commit = commit_file(&seed, "README.md", "default-main\n", "default-main");
        push_branch(&seed, "main");
        bare.reference(
            colliding_ref,
            colliding_commit,
            true,
            "seed colliding HEAD ref",
        )?;
        bare.set_head("refs/heads/main")?;

        let server = HttpsGitServer::new(&bare_path)?;
        let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
            HTTPS_TEST_HOST,
            &server.certificate_der,
        );
        let destination = temporary.path().join(format!("clone-{case_label}"));
        let result = crate::git_engine::GitRepository::clone_repository_authenticated(
            &server.url,
            &destination,
            None,
        );
        let counts = server.stop_with_counts()?;
        let cloned = result.map_err(|error| {
            format!("case {case_label} clone failed: {error}; counts: {counts:?}")
        })?;

        assert_eq!(
            counts.upload_advertisement, 1,
            "case {case_label}: default clone should reuse one info/refs advertisement"
        );
        assert_eq!(
            counts.upload_pack_wants,
            vec![main_commit.to_string()],
            "case {case_label}: default clone must negotiate the default branch tip, not {colliding_ref}"
        );
        assert_eq!(
            cloned.resolve_reference("refs/heads/main")?.target,
            Some(main_commit),
            "case {case_label}: refs/heads/main must point to main tip"
        );
        assert_eq!(
            cloned.resolve_reference("refs/remotes/origin/main")?.target,
            Some(main_commit),
            "case {case_label}: refs/remotes/origin/main must point to main tip"
        );
        let raw_cloned = Repository::open(&destination)?;
        assert_eq!(
            raw_cloned
                .find_reference("refs/remotes/origin/HEAD")?
                .symbolic_target()?,
            Some("refs/remotes/origin/main"),
            "case {case_label}: refs/remotes/origin/HEAD must point to origin/main"
        );
        assert_eq!(
            std::fs::read_to_string(destination.join("README.md"))?.replace("\r\n", "\n"),
            "default-main\n",
            "case {case_label}: worktree must check out the default main tip"
        );
    }
    Ok(())
}

#[test]
fn native_https_clone_fetches_detached_head_with_colliding_head_refs(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for (case_label, with_annotated_tag) in [("annotated-tag", true), ("anonymous-head", false)] {
        let temporary = TempRepository::new();
        let bare_path = temporary.path().join("remote.git");
        let seed_path = temporary.path().join("seed");
        let bare = Repository::init_bare(&bare_path)?;
        let seed = init_repository(&seed_path);
        seed.remote("origin", bare_path.to_str().ok_or("clone remote path")?)?;
        let colliding_commit = commit_file(&seed, "README.md", "colliding-head\n", "colliding");
        let detached_commit = commit_file(&seed, "README.md", "detached-head\n", "detached");
        push_branch(&seed, "main");
        bare.reference(
            "refs/heads/HEAD",
            colliding_commit,
            true,
            "seed colliding HEAD ref",
        )?;
        bare.set_head_detached(detached_commit)?;
        bare.find_reference("refs/heads/main")?.delete()?;
        let mut expected_want = detached_commit;
        if with_annotated_tag {
            let signature = git2::Signature::now("Test User", "test@example.com")?;
            let target = bare.find_object(detached_commit, Some(git2::ObjectType::Commit))?;
            expected_want = bare.tag("release", &target, &signature, "release tag", false)?;
        }

        let server = HttpsGitServer::new(&bare_path)?;
        let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
            HTTPS_TEST_HOST,
            &server.certificate_der,
        );
        let destination = temporary.path().join(format!("clone-{case_label}"));
        let result = crate::git_engine::GitRepository::clone_repository_authenticated(
            &server.url,
            &destination,
            None,
        );
        let counts = server.stop_with_counts()?;
        let cloned = result.map_err(|error| {
            format!("case {case_label} clone failed: {error}; counts: {counts:?}")
        })?;

        if with_annotated_tag {
            assert_eq!(
                counts.upload_advertisement, 1,
                "case {case_label}: peeled-tag match should reuse one info/refs advertisement"
            );
        }
        assert_eq!(
            counts.upload_pack_wants,
            vec![expected_want.to_string()],
            "case {case_label}: clone must fetch the detached HEAD target, not refs/heads/HEAD"
        );
        let raw_cloned = Repository::open(&destination)?;
        assert_eq!(
            raw_cloned.head()?.target(),
            Some(detached_commit),
            "case {case_label}: cloned HEAD must point to detached commit"
        );
        assert!(
            raw_cloned.head_detached()?,
            "case {case_label}: cloned HEAD must remain detached"
        );
        drop(cloned);
        assert_eq!(
            std::fs::read_to_string(destination.join("README.md"))?.replace("\r\n", "\n"),
            "detached-head\n",
            "case {case_label}: worktree must check out the detached HEAD commit"
        );
    }

    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote-rotated.git");
    let seed_path = temporary.path().join("seed-rotated");
    let bare = Repository::init_bare(&bare_path)?;
    let seed = init_repository(&seed_path);
    seed.remote("origin", bare_path.to_str().ok_or("clone remote path")?)?;
    let colliding_commit = commit_file(&seed, "README.md", "colliding-head\n", "colliding");
    let stale_detached_commit = commit_file(&seed, "README.md", "stale-head\n", "stale-detached");
    push_branch(&seed, "main");
    let signature = git2::Signature::now("Test User", "test@example.com")?;
    let blob_id = bare.blob(b"rotated-head\n")?;
    let mut tree_builder = bare.treebuilder(None)?;
    tree_builder.insert("README.md", blob_id, 0o100644)?;
    let tree_id = tree_builder.write()?;
    let tree = bare.find_tree(tree_id)?;
    let rotated_detached_commit =
        bare.commit(None, &signature, &signature, "rotated-detached", &tree, &[])?;
    bare.reference(
        "refs/heads/HEAD",
        colliding_commit,
        true,
        "seed colliding HEAD ref",
    )?;
    bare.set_head_detached(stale_detached_commit)?;
    bare.find_reference("refs/heads/main")?.delete()?;

    let server = HttpsGitServer::with_auth_behavior(
        &bare_path,
        None,
        HttpsAuthBehavior::RotateDetachedHeadOnSecondAdvertisement(rotated_detached_commit),
    )?;
    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    let destination = temporary.path().join("clone-anonymous-head-rotated");
    let result = crate::git_engine::GitRepository::clone_repository_authenticated(
        &server.url,
        &destination,
        None,
    );
    let counts = server.stop_with_counts()?;
    let cloned = result.map_err(|error| {
        format!("case anonymous-head-rotated clone failed: {error}; counts: {counts:?}")
    })?;
    assert_eq!(
        counts.upload_pack_wants,
        vec![rotated_detached_commit.to_string()],
        "rotated detached fallback must fetch the second advertisement's HEAD"
    );
    let raw_cloned = Repository::open(&destination)?;
    assert_eq!(
        raw_cloned.head()?.target(),
        Some(rotated_detached_commit),
        "rotated detached fallback must check out the fetched second advertisement HEAD"
    );
    assert!(
        raw_cloned.head_detached()?,
        "rotated detached fallback must remain detached"
    );
    drop(cloned);
    assert_eq!(
        std::fs::read_to_string(destination.join("README.md"))?.replace("\r\n", "\n"),
        "rotated-head\n",
        "rotated detached fallback must check out rotated commit content"
    );
    Ok(())
}

#[test]
fn native_https_clone_supports_shallow_depth(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let bare = Repository::init_bare(&bare_path)?;
    let seed_path = temporary.path().join("seed");
    let seed = Repository::init(&seed_path)?;
    let commit_1 = commit_file(&seed, "README.md", "commit 1\n", "commit 1");
    let commit_2 = commit_file(&seed, "README.md", "commit 2\n", "commit 2");
    let commit_3 = commit_file(&seed, "README.md", "commit 3\n", "commit 3");
    seed.remote("origin", bare_path.to_string_lossy().as_ref())?
        .push(&["refs/heads/master:refs/heads/main"], None)?;
    bare.set_head("refs/heads/main")?;

    // Create a second branch with its own tip to verify -b + -d together.
    let branch_base = bare.find_commit(commit_3)?;
    let mut tree_builder = bare.treebuilder(Some(&branch_base.tree()?))?;
    let branch_blob = bare.blob(b"branch tip\n")?;
    tree_builder.insert("BRANCH.txt", branch_blob, 0o100644)?;
    let branch_tree = bare.find_tree(tree_builder.write()?)?;
    let signature = Signature::now("Test", "test@example.com")?;
    let branch_tip = bare.commit(
        Some("refs/heads/feature/shallow"),
        &signature,
        &signature,
        "branch tip",
        &branch_tree,
        &[&branch_base],
    )?;

    let server = HttpsGitServer::new(&bare_path)?;
    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    let depth_one_dest = temporary.path().join("clone-depth-1");
    let depth_one_out = crate::render_at(
        temporary.path(),
        [
            "clone",
            "-m",
            "1",
            server.url.as_str(),
            depth_one_dest.to_string_lossy().as_ref(),
        ],
    );
    let counts = server.stop_with_counts()?;
    assert_eq!(depth_one_out.exit_code, 0, "{}", depth_one_out.stdout);
    assert!(
        counts.upload_pack_depths.contains(&1),
        "clone -m 1 must negotiate deepen 1: {:?}",
        counts.upload_pack_depths
    );
    let depth_one_repo = Repository::open(&depth_one_dest)?;
    assert!(depth_one_repo.is_shallow(), "clone -m 1 must be shallow");
    assert_eq!(depth_one_repo.head()?.target(), Some(commit_3));
    assert!(depth_one_repo.find_commit(commit_3).is_ok());
    assert!(depth_one_repo.find_commit(commit_2).is_err());
    assert!(depth_one_repo.find_commit(commit_1).is_err());
    assert_eq!(
        fs::read_to_string(depth_one_dest.join("README.md"))?.replace("\r\n", "\n"),
        "commit 3\n"
    );
    let shallow_file = fs::read_to_string(depth_one_dest.join(".git").join("shallow"))?;
    assert!(
        shallow_file.contains(&commit_3.to_string()),
        ".git/shallow must record boundary commit {commit_3}: {shallow_file}"
    );

    // Verify -d 2 fetches 2 commits and truncates before commit 1.
    let server_two = HttpsGitServer::new(&bare_path)?;
    let _certificate_pin_two = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server_two.certificate_der,
    );
    let depth_two_dest = temporary.path().join("clone-depth-2");
    let depth_two_out = crate::render_at(
        temporary.path(),
        [
            "clone",
            "-m",
            "2",
            server_two.url.as_str(),
            depth_two_dest.to_string_lossy().as_ref(),
        ],
    );
    let counts_two = server_two.stop_with_counts()?;
    assert_eq!(depth_two_out.exit_code, 0, "{}", depth_two_out.stdout);
    assert!(counts_two.upload_pack_depths.contains(&2));
    let depth_two_repo = Repository::open(&depth_two_dest)?;
    assert!(depth_two_repo.is_shallow(), "clone -m 2 must be shallow");
    assert!(depth_two_repo.find_commit(commit_3).is_ok());
    assert!(depth_two_repo.find_commit(commit_2).is_ok());
    assert!(depth_two_repo.find_commit(commit_1).is_err());

    // Verify combining -b <branch> and -m 1 works together.
    let server_branch = HttpsGitServer::new(&bare_path)?;
    let _certificate_pin_branch = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server_branch.certificate_der,
    );
    let branch_dest = temporary.path().join("clone-branch-depth-1");
    let branch_out = crate::render_at(
        temporary.path(),
        [
            "clone",
            "-b",
            "feature/shallow",
            "-m",
            "1",
            server_branch.url.as_str(),
            branch_dest.to_string_lossy().as_ref(),
        ],
    );
    let counts_branch = server_branch.stop_with_counts()?;
    assert_eq!(branch_out.exit_code, 0, "{}", branch_out.stdout);
    assert!(counts_branch.upload_pack_depths.contains(&1));
    let branch_repo = Repository::open(&branch_dest)?;
    assert!(branch_repo.is_shallow());
    assert_eq!(branch_repo.head()?.target(), Some(branch_tip));
    assert!(branch_repo.find_commit(branch_tip).is_ok());
    assert!(branch_repo.find_commit(commit_3).is_err());
    assert_eq!(
        fs::read_to_string(branch_dest.join("BRANCH.txt"))?.replace("\r\n", "\n"),
        "branch tip\n"
    );
    Ok(())
}

#[test]
fn native_https_transport_trace_is_off_by_default_and_writes_no_files(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let temporary = TempRepository::new();
    let home = temporary.path().join("home");
    fs::create_dir_all(&home)?;
    let bare_path = temporary.path().join("remote.git");
    let bare = Repository::init_bare(&bare_path)?;
    let seed_path = temporary.path().join("seed");
    let seed = Repository::init(&seed_path)?;
    commit_file(&seed, "README.md", "base\n", "seed");
    seed.remote("origin", bare_path.to_string_lossy().as_ref())?
        .push(&["refs/heads/master:refs/heads/main"], None)?;
    bare.set_head("refs/heads/main")?;

    let server = HttpsGitServer::new(&bare_path)?;
    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    let _home_guard = crate::config::TestHomeDirGuard::new(home.clone());

    let resolved = crate::config::ConfigResolver::new(home.clone(), None, BTreeMap::new())
        .resolve(crate::config::ConfigKey::RemoteTraceEnabled)?;
    assert_eq!(
        resolved.as_ref().map(|entry| entry.value.as_str()),
        Some("false")
    );

    let clone_path = temporary.path().join("clone");
    let cloned = crate::git_engine::GitRepository::clone_repository_authenticated(
        &server.url,
        &clone_path,
        None,
    )?;
    cloned.fetch_remote_authenticated(
        "origin",
        &["+refs/heads/main:refs/remotes/origin/main"],
        None,
    )?;
    let _counts = server.stop_with_counts()?;
    assert!(
        !home.join(".sd").join("traces").exists(),
        "default config must not create transport trace files"
    );
    Ok(())
}

#[test]
fn native_https_transport_trace_records_redacted_ndjson_for_clone_fetch_and_push(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let temporary = TempRepository::new();
    let home = temporary.path().join("home");
    let trace_file = temporary.path().join("traces").join("transport.ndjson");
    fs::create_dir_all(home.join(".sd"))?;
    fs::write(
        home.join(".sd").join("config.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "version": 1,
            "remote": {
                "trace": {
                    "enabled": "true",
                    "path": trace_file.to_string_lossy()
                }
            }
        }))?,
    )?;

    let bare_path = temporary.path().join("remote.git");
    let bare = Repository::init_bare(&bare_path)?;
    let seed_path = temporary.path().join("seed");
    let seed = Repository::init(&seed_path)?;
    commit_file(&seed, "README.md", "base\n", "seed");
    seed.remote("origin", bare_path.to_string_lossy().as_ref())?
        .push(&["refs/heads/master:refs/heads/main"], None)?;
    bare.set_head("refs/heads/main")?;

    let server = HttpsGitServer::with_challenge(&bare_path, Some("Basic realm=\"soda\""))?;
    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    let _home_guard = crate::config::TestHomeDirGuard::new(home);

    let url_with_secret = server.url.replacen("https://", "https://soda:fixture@", 1);
    let expected_redacted_url = server.url.replacen("https://", "https://***@", 1);
    let provider = || {
        crate::git_engine::GitCredentialProvider::new(|_, _, _| {
            Ok(crate::git_engine::GitCredential::UsernamePassword {
                username: "soda".to_owned(),
                password: "fixture".to_owned(),
            })
        })
    };

    let secret_clone_path = temporary.path().join("clone-with-secret-url");
    let _secret_cloned = crate::git_engine::GitRepository::clone_repository_authenticated(
        &url_with_secret,
        &secret_clone_path,
        Some(provider()),
    )?;

    let clone_path = temporary.path().join("clone");
    let cloned = crate::git_engine::GitRepository::clone_repository_authenticated(
        &server.url,
        &clone_path,
        Some(provider()),
    )?;
    cloned.fetch_remote_authenticated(
        "origin",
        &["+refs/heads/main:refs/remotes/origin/main"],
        Some(provider()),
    )?;
    let raw_cloned = Repository::open(&clone_path)?;
    commit_file(&raw_cloned, "README.md", "updated\n", "local change");
    cloned.push_remote_authenticated(
        "origin",
        &["refs/heads/main:refs/heads/main"],
        Some(provider()),
    )?;
    let _counts = server.stop_with_counts()?;

    let raw_trace = fs::read_to_string(&trace_file)?;
    let records: Vec<serde_json::Value> = raw_trace
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    assert!(
        !records.is_empty(),
        "enabled transport trace must write NDJSON records"
    );
    for record in &records {
        assert!(record.get("tsMs").and_then(|v| v.as_u64()).is_some());
        assert!(record.get("elapsedMs").and_then(|v| v.as_u64()).is_some());
        assert!(record.get("pid").and_then(|v| v.as_u64()).is_some());
        assert!(record.get("opId").and_then(|v| v.as_str()).is_some());
        assert!(record.get("event").and_then(|v| v.as_str()).is_some());
    }

    for operation in ["clone", "fetch", "push"] {
        assert!(
            records.iter().any(|record| {
                record.get("event").and_then(|v| v.as_str()) == Some("operation_start")
                    && record.get("operation").and_then(|v| v.as_str()) == Some(operation)
            }),
            "trace must contain operation_start for {operation}, got: {records:?}"
        );
        assert!(
            records.iter().any(|record| {
                record.get("event").and_then(|v| v.as_str()) == Some("operation_end")
                    && record.get("operation").and_then(|v| v.as_str()) == Some(operation)
                    && record.get("status").and_then(|v| v.as_str()) == Some("ok")
            }),
            "trace must contain ok operation_end for {operation}, got: {records:?}"
        );
    }
    assert!(records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("operation_start")
            && record.get("operation").and_then(|v| v.as_str()) == Some("clone")
            && record.get("url").and_then(|v| v.as_str()) == Some(expected_redacted_url.as_str())
    }));
    assert!(records
        .iter()
        .any(|record| record.get("event").and_then(|v| v.as_str()) == Some("sideband")));
    assert!(records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("transfer_progress")
    }));
    assert!(records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("refs_advertised")
            && record
                .get("totalRefs")
                .and_then(|v| v.as_u64())
                .unwrap_or(0)
                >= 1
            && record.get("headRefs").and_then(|v| v.as_u64()).unwrap_or(0) >= 1
            && record.get("tagRefs").and_then(|v| v.as_u64()).is_some()
    }));
    assert!(records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("checkout_progress")
    }));
    assert!(records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("credentials_callback")
            && record.get("outcome").and_then(|v| v.as_str()) == Some("provided")
    }));
    assert!(records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("push_update_reference")
            && record.get("status").and_then(|v| v.as_str()) == Some("ok")
    }));

    // Verify production HTTPS certificate_check passthrough tracing (no test pin):
    // an untrusted self-signed certificate is still rejected while recording
    // certificate_check(outcome="passthrough") and operation_end(status="error").
    drop(_certificate_pin);
    let untrusted_server = HttpsGitServer::new(&bare_path)?;
    let untrusted_result = crate::git_engine::GitRepository::clone_repository_authenticated(
        &untrusted_server.url,
        temporary.path().join("clone-untrusted"),
        None,
    );
    let _untrusted_counts = untrusted_server.stop_with_counts()?;
    assert!(
        untrusted_result.is_err(),
        "passthrough certificate_check tracing must preserve TLS rejection"
    );
    let updated_trace = fs::read_to_string(&trace_file)?;
    let updated_records: Vec<serde_json::Value> = updated_trace
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    assert!(updated_records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("certificate_check")
            && record.get("host").and_then(|v| v.as_str()) == Some(HTTPS_TEST_HOST)
            && record.get("outcome").and_then(|v| v.as_str()) == Some("passthrough")
    }));
    assert!(updated_records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("operation_end")
            && record.get("operation").and_then(|v| v.as_str()) == Some("clone")
            && record.get("status").and_then(|v| v.as_str()) == Some("error")
    }));
    Ok(())
}

#[test]
#[cfg(windows)]
fn native_https_clone_reports_compatibility_refusals(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for (behavior, expected_error) in [
        (
            HttpsAuthBehavior::Reject,
            "remote rejected HTTPS Basic credentials for user 'soda'",
        ),
        (HttpsAuthBehavior::Redirect, "redirect"),
    ] {
        let temporary = TempRepository::new();
        let bare_path = temporary.path().join("remote.git");
        let _bare = Repository::init_bare(&bare_path)?;
        let server = HttpsGitServer::with_auth_behavior(
            &bare_path,
            Some("Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\""),
            behavior,
        )?;
        let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
            HTTPS_TEST_HOST,
            &server.certificate_der,
        );
        let provider = crate::git_engine::GitCredentialProvider::new(|_, _, _| {
            Ok(crate::git_engine::GitCredential::UsernamePassword {
                username: "soda".to_owned(),
                password: "fixture".to_owned(),
            })
        });
        let result = crate::git_engine::GitRepository::clone_repository_authenticated(
            &server.url,
            temporary.path().join("clone"),
            Some(provider),
        );
        let counts = server.stop_with_counts()?;
        let error = result
            .err()
            .ok_or("clone must report the authentication refusal")?;
        assert!(
            error.to_string().contains(expected_error),
            "expected {expected_error}: {error}; counts: {counts:?}"
        );
        assert_eq!(counts.authenticated_requests, 1);
    }
    Ok(())
}

#[test]
fn native_https_fetch_accepts_github_enterprise_auth_challenge(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    authenticated_https_transfer(
        false,
        "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
    )
}

#[test]
fn native_https_push_accepts_github_enterprise_auth_challenge(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    authenticated_https_transfer(
        true,
        "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
    )
}

#[test]
fn native_https_fetch_accepts_basic_auth_challenge(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    authenticated_https_transfer(false, "Basic realm=\"GitHub\"")
}

#[test]
fn native_https_push_accepts_basic_auth_challenge(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    authenticated_https_transfer(true, "Basic realm=\"GitHub\"")
}

#[test]
fn native_https_push_reports_receive_rejection(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for challenge in [
        "Basic realm=\"GitHub\"",
        "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
    ] {
        authenticated_https_transfer_case(
            true,
            challenge,
            HttpsAuthBehavior::RejectUpdate,
            true,
            true,
            Some("rejected: owned receive refusal"),
        )?;
    }
    Ok(())
}

fn authenticated_https_transfer(
    push: bool,
    challenge: &'static str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    authenticated_https_transfer_case(push, challenge, HttpsAuthBehavior::Accept, true, true, None)
}

#[test]
#[cfg(windows)]
fn native_https_reports_rejected_compatibility_credentials(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for push in [false, true] {
        authenticated_https_transfer_case(
            push,
            "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
            HttpsAuthBehavior::Reject,
            true,
            true,
            Some("remote rejected HTTPS Basic credentials for user 'soda'"),
        )?;
    }
    Ok(())
}

#[test]
fn native_https_reports_credential_provider_failure(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for push in [false, true] {
        authenticated_https_transfer_case(
            push,
            "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
            HttpsAuthBehavior::Accept,
            false,
            true,
            Some("credential provider rejected the request"),
        )?;
    }
    Ok(())
}

#[test]
#[cfg(windows)]
fn native_https_refuses_authenticated_compatibility_redirects(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for push in [false, true] {
        authenticated_https_transfer_case(
            push,
            "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
            HttpsAuthBehavior::Redirect,
            true,
            true,
            Some("redirect"),
        )?;
    }
    Ok(())
}

#[test]
fn native_https_reports_certificate_rejection(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let expected_error = if cfg!(windows) {
        "user cancelled certificate check"
    } else {
        "test HTTPS certificate pin mismatch"
    };
    for push in [false, true] {
        authenticated_https_transfer_case(
            push,
            "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
            HttpsAuthBehavior::Accept,
            true,
            false,
            Some(expected_error),
        )?;
    }
    Ok(())
}

fn authenticated_https_transfer_case(
    push: bool,
    challenge: &'static str,
    auth_behavior: HttpsAuthBehavior,
    supply_credentials: bool,
    valid_certificate: bool,
    expected_error: Option<&str>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let seed_path = temporary.path().join("seed");
    let client_path = temporary.path().join("client");
    let bare = Repository::init_bare(&bare_path)?;
    let seed = init_repository(&seed_path);
    seed.remote("origin", bare_path.to_str().ok_or("auth remote path")?)?;
    let base = commit_file(&seed, "README.md", "base\n", "base");
    push_branch(&seed, "main");
    bare.set_head("refs/heads/main")?;
    let client = Repository::clone(
        bare_path.to_str().ok_or("auth clone source path")?,
        &client_path,
    )?;
    let expected = if push {
        commit_file(&client, "local.txt", "local\n", "local ahead")
    } else {
        let incoming = commit_file(&seed, "remote.txt", "remote\n", "remote ahead");
        push_branch(&seed, "main");
        incoming
    };
    assert_ne!(base, expected);
    let server = HttpsGitServer::with_auth_behavior(&bare_path, Some(challenge), auth_behavior)?;
    if push {
        client.remote_set_pushurl("origin", Some(&server.url))?;
    } else {
        client.remote_set_url("origin", &server.url)?;
    }
    client.config()?.set_bool("http.sslVerify", true)?;
    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        if valid_certificate {
            &server.certificate_der
        } else {
            b"rejected test certificate"
        },
    );
    let repository = crate::git_engine::GitRepository::discover(&client_path)?;
    let credential_url = server.url.clone();
    let provider = crate::git_engine::GitCredentialProvider::new(move |url, _, allowed| {
        assert_eq!(url, credential_url);
        if supply_credentials && allowed.contains(git2::CredentialType::USER_PASS_PLAINTEXT) {
            Ok(crate::git_engine::GitCredential::UsernamePassword {
                username: "soda".to_owned(),
                password: "fixture".to_owned(),
            })
        } else {
            Err(crate::git_engine::GitAuthenticationError::Provider)
        }
    });
    let result = if push {
        repository.push_remote_authenticated(
            "origin",
            &["refs/heads/main:refs/heads/main"],
            Some(provider),
        )
    } else {
        repository
            .fetch_remote_authenticated(
                "origin",
                &["+refs/heads/main:refs/remotes/origin/main"],
                Some(provider),
            )
            .map(|_| ())
    };
    let counts = server.stop_with_counts()?;
    if let Some(expected_error) = expected_error {
        let error = result
            .err()
            .ok_or("authenticated HTTPS failure was required")?;
        assert!(
            error.to_string().contains(expected_error),
            "expected {expected_error}: {error}; counts: {counts:?}"
        );
        if valid_certificate && supply_credentials {
            if matches!(auth_behavior, HttpsAuthBehavior::RejectUpdate) {
                assert!(counts.authenticated_requests > 0);
                assert_eq!(counts.receive_pack, 1);
            } else {
                assert_eq!(counts.authenticated_requests, 1);
            }
        }
        let unchanged = if push {
            bare.find_reference("refs/heads/main")?.target()
        } else {
            client.find_reference("refs/remotes/origin/main")?.target()
        };
        assert_eq!(unchanged, Some(base));
        return Ok(());
    }
    assert!(
        result.is_ok(),
        "authenticated HTTPS transfer must succeed: {result:?}; counts: {counts:?}"
    );
    assert!(counts.authenticated_requests > 0);
    let target = if push {
        bare.find_reference("refs/heads/main")?.target()
    } else {
        client.find_reference("refs/remotes/origin/main")?.target()
    };
    assert_eq!(target, Some(expected));
    Ok(())
}

#[test]
fn native_sync_uses_https_transport_end_to_end(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let seed_path = temporary.path().join("seed");
    let client_path = temporary.path().join("client");
    let bare = Repository::init_bare(&bare_path).classified("initialize HTTPS bare remote");
    let seed = init_repository(&seed_path);
    seed.remote(
        "origin",
        bare_path.to_str().classified("HTTPS seed remote path"),
    )
    .classified("configure HTTPS seed origin");
    commit_file(&seed, "README.md", "base\n", "base");
    push_branch(&seed, "main");
    bare.set_head("refs/heads/main")
        .classified("set HTTPS bare HEAD");

    Repository::clone(
        bare_path.to_str().classified("HTTPS clone source path"),
        &client_path,
    )
    .classified("clone HTTPS test client");
    let client = Repository::open(&client_path).classified("open HTTPS test client");
    let remote_commit = commit_file(&seed, "remote.txt", "remote\n", "remote ahead");
    push_branch(&seed, "main");
    let server = HttpsGitServer::new(&bare_path)?;
    client
        .remote_set_url("origin", &server.url)
        .classified("set HTTPS client origin");
    let mut client_config = client.config().classified("open HTTPS client config");
    client_config
        .set_bool("http.sslVerify", true)
        .classified("enable TLS verification in test repository");
    client_config
        .set_str("user.name", "Soda Phase 12")
        .classified("set HTTPS client merge user name");
    client_config
        .set_str("user.email", "phase12@example.test")
        .classified("set HTTPS client merge user email");
    crate::workspace_init::initialize(&client_path, "https-sync-test")
        .classified("initialize HTTPS sync workspace");
    commit_file(&client, "local.txt", "local\n", "local ahead");

    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    let result = match super::run("sync", &[], &client_path) {
        Ok(result) => result,
        Err(error) => {
            let counts = match server.stop_with_counts() {
                Ok(counts) => counts,
                Err(stop_error) => {
                    panic!("HTTPS sync: {error}; stopping fixture failed: {stop_error}")
                }
            };
            panic!("HTTPS sync: {error}; fixture request counts: {counts:?}");
        }
    };
    assert_eq!(status(&result), "synced");
    assert_eq!(
        result[0]
            .get("pullStatus")
            .and_then(Value::as_str)
            .classified("HTTPS pull status"),
        "rebased"
    );
    assert_eq!(
        result[0]
            .get("pushStatus")
            .and_then(Value::as_str)
            .classified("HTTPS push status"),
        "published"
    );
    assert_eq!(result[0]["pulled"], 1);
    assert_eq!(result[0]["pushed"], 1);
    assert_eq!(
        bare.find_reference("refs/heads/main")
            .classified("read HTTPS remote main")
            .target()
            .classified("HTTPS remote main target"),
        client
            .head()
            .classified("read HTTPS client HEAD")
            .target()
            .classified("HTTPS client HEAD target")
    );
    assert_eq!(
        client
            .find_commit(remote_commit)
            .classified("read fetched HTTPS remote-only commit")
            .id(),
        remote_commit
    );
    server.assert_sync_published();
    server.stop()?;
    Ok(())
}

#[test]
fn remote_command_parsers_reject_missing_values() {
    assert!(parse_pull(&["-R".to_owned()]).is_err());
    assert!(parse_push(&["-t".to_owned()]).is_err());
    assert!(parse_sync(&["file.txt".to_owned()]).is_err());
    for mode in [&["-M"][..], &["-M", "squash"], &["-M", "-n"]] {
        let args = mode.iter().map(|&arg| arg.to_owned()).collect::<Vec<_>>();
        assert!(parse_sync(&args).is_err(), "{args:?}");
        assert!(parse_pull(&args).is_err(), "{args:?}");
    }
}

#[test]
fn pull_preview_preserves_preview_for_changed_and_missing_upstream() {
    let temporary = TempRepository::new();
    let origin_path = temporary.path().join("origin.git");
    let missing_path = temporary.path().join("missing.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let origin = Repository::init_bare(&origin_path).classified("initialize origin bare remote");
    let client = init_repository(&client_path);
    client
        .remote(
            "origin",
            origin_path.to_str().classified("origin remote path"),
        )
        .classified("configure client origin");
    commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    origin
        .set_head("refs/heads/main")
        .classified("set origin default branch");
    crate::workspace_init::initialize(&client_path, "pull-preview-test")
        .classified("initialize soda workspace");

    let equal_tip = super::run("pull", &["-n".to_owned()], &client_path)
        .classified("preview equal upstream tip");
    assert_eq!(status(&equal_tip), "up-to-date");

    Repository::clone(
        origin_path.to_str().classified("origin clone path"),
        &other_path,
    )
    .classified("clone second test client");
    let other = Repository::open(&other_path).classified("open second test client");
    commit_file(&other, "remote.txt", "remote\n", "remote ahead");
    push_branch(&other, "main");

    let before_preview_head = Repository::open(&client_path)
        .classified("open client before changed preview")
        .head()
        .classified("read client HEAD before changed preview")
        .target();
    let changed = super::run("pull", &["-n".to_owned()], &client_path)
        .classified("preview changed upstream tip");
    assert_eq!(status(&changed), "preview");
    assert_eq!(
        Repository::open(&client_path)
            .classified("open client after changed preview")
            .head()
            .classified("read client HEAD after changed preview")
            .target(),
        before_preview_head,
        "fast-forward preview must not change local HEAD"
    );

    Repository::init_bare(&missing_path).classified("initialize missing bare remote");
    client
        .remote(
            "missing",
            missing_path.to_str().classified("missing remote path"),
        )
        .classified("configure missing remote");
    let missing = super::run(
        "pull",
        &["-n".to_owned(), "-R".to_owned(), "missing".to_owned()],
        &client_path,
    )
    .classified("preview missing upstream branch");
    assert_eq!(status(&missing), "preview");
}

#[test]
fn unbound_named_stream_pull_honors_explicit_remote() {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path).classified("initialize bare remote");
    let client = init_repository(&client_path);
    client
        .remote("backup", bare_path.to_str().classified("bare remote path"))
        .classified("configure client backup");
    commit_file(&client, "README.md", "base\n", "base");
    {
        let mut backup = client
            .find_remote("backup")
            .classified("find backup remote");
        backup
            .push(&["refs/heads/main:refs/heads/main"], None)
            .classified("push initial default branch");
    }
    bare.set_head("refs/heads/main")
        .classified("set bare default branch");

    crate::workspace_init::initialize(&client_path, "test").classified("initialize soda workspace");
    crate::stream::run(&["create".to_owned(), "feature".to_owned()], &client_path)
        .classified("create unbound named stream");
    Repository::clone(
        bare_path.to_str().classified("bare remote path"),
        &other_path,
    )
    .classified("clone second test client");
    let other = Repository::open(&other_path).classified("open second test client");
    commit_file(&other, "remote.txt", "remote\n", "advance default");
    push_branch(&other, "main");
    let remote_tip = bare
        .find_reference("refs/heads/main")
        .classified("read advanced default branch")
        .target()
        .classified("advanced default branch tip");

    let _pull = super::run(
        "pull",
        &["-R".to_owned(), "backup".to_owned()],
        &client_path,
    )
    .classified("pull explicit backup remote");
    let refreshed = Repository::open(&client_path).classified("refresh client repository");
    let local_default_tip = refreshed
        .find_reference("refs/heads/main")
        .classified("read local default branch")
        .target()
        .classified("local default branch tip");
    assert_eq!(
        local_default_tip, remote_tip,
        "pull must advance the local default from the explicitly selected remote"
    );
}

#[test]
fn native_remote_sync_covers_stream_publish_fast_forward_merge_and_conflict(
) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path).classified("initialize bare remote");
    let mut client = init_repository(&client_path);
    client.config()?.set_bool("core.autocrlf", true)?;
    client
        .remote("origin", bare_path.to_str().classified("bare remote path"))
        .classified("configure client origin");
    commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    bare.set_head("refs/heads/main").classified("set bare HEAD");

    crate::workspace_init::initialize(&client_path, "test").classified("initialize soda workspace");

    let initial_pull =
        super::run("pull", &[], &client_path).classified("pull initial remote branch");
    assert_eq!(status(&initial_pull), "up-to-date");

    crate::stream::run(&["create".to_owned(), "feature".to_owned()], &client_path)
        .classified("create named stream");
    let published =
        super::run("push", &["feature".to_owned()], &client_path).classified("publish stream");
    assert_eq!(status(&published), "published");
    assert_eq!(published[0]["pushed"], 1);
    assert_eq!(
        bare.find_reference("refs/heads/feature")
            .classified("read published stream")
            .target()
            .classified("published stream tip"),
        client
            .head()
            .classified("read stream HEAD")
            .target()
            .classified("stream tip")
    );

    let preview = super::run("push", &["-n".to_owned()], &client_path)
        .classified("preview named stream push");
    assert_eq!(status(&preview), "preview");

    crate::stream::run(&["switch".to_owned(), "default".to_owned()], &client_path)
        .classified("switch default stream");
    Repository::clone(
        bare_path.to_str().classified("bare remote path"),
        &other_path,
    )
    .classified("clone second test client");
    let other = Repository::open(&other_path).classified("open second test client");
    commit_file(&other, "remote.txt", "remote\n", "remote fast-forward");
    push_branch(&other, "main");

    let before_fast_forward = client.head().classified("read client head").target();
    let fast_forward = super::run("pull", &[], &client_path).classified("pull fast-forward");
    assert_eq!(status(&fast_forward), "fast-forward");
    assert_eq!(fast_forward[0]["pulled"], 1);
    assert_ne!(
        before_fast_forward,
        client
            .head()
            .classified("read fast-forwarded head")
            .target()
    );
    client = Repository::open(&client_path).classified("refresh client after pull");

    commit_file(&client, "local.txt", "local\n", "local divergence");
    commit_file(&other, "remote-2.txt", "remote-2\n", "remote divergence");
    push_branch(&other, "main");
    let preserved_worktree = ["README.md", "local.txt", "remote.txt"]
        .into_iter()
        .map(|path| fs::read(client_path.join(path)).map(|bytes| (path, bytes)))
        .collect::<Result<Vec<_>, _>>()?;
    let merge = ["-M", "merge"].map(str::to_owned);
    let merged = super::run("pull", &merge, &client_path).classified("merge clean divergence");
    assert_eq!(status(&merged), "merged");
    assert_eq!(merged[0]["pulled"], 1);
    let merged_repository = Repository::open(&client_path)?;
    let merged_tip = merged_repository
        .head()?
        .target()
        .ok_or("merged HEAD must have a target")?;
    let merged_tree = merged_repository.head()?.peel_to_tree()?;
    let mut merged_index = merged_repository.index()?;
    merged_index.read(true)?;
    let expected_entries = merged_tree
        .iter()
        .map(|entry| {
            (
                entry.name_bytes().to_vec(),
                (entry.id(), entry.filemode() as u32),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let index_entries = merged_index
        .iter()
        .map(|entry| (entry.path, (entry.id, entry.mode)))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        index_entries, expected_entries,
        "merge publishes its canonical tree to the index"
    );
    assert_eq!(merged_index.write_tree()?, merged_tree.id());
    for (path, expected) in preserved_worktree {
        assert_eq!(fs::read(client_path.join(path))?, expected);
    }
    let incoming = merged_tree.get_path(Path::new("remote-2.txt"))?;
    assert_eq!(
        merged_repository.find_blob(incoming.id())?.content(),
        b"remote-2\n"
    );
    assert_eq!(fs::read(client_path.join("remote-2.txt"))?, b"remote-2\r\n");
    for path in expected_entries.keys() {
        assert_eq!(
            merged_repository.status_file(Path::new(std::str::from_utf8(path)?))?,
            git2::Status::CURRENT
        );
    }
    let repeated_pull = super::run("pull", &[], &client_path)?;
    assert_eq!(status(&repeated_pull), "ahead");
    let context = crate::workspace_init::cli_workspace(&client_path, "verify-merge")?;
    let paths = crate::workspace_paths::WorkspacePaths::from_repo_root(&client_path);
    assert_eq!(context.repository.head_commit()?, merged_tip);
    assert_eq!(
        client
            .head()
            .classified("read merged head")
            .peel_to_commit()
            .classified("read merged commit")
            .parent_count(),
        2
    );

    client = Repository::open(&client_path).classified("refresh client after merge");
    let local_tip = commit_file(&client, "conflict.txt", "local\n", "local conflict");
    let remote_tip = commit_file(&other, "conflict.txt", "remote\n", "remote conflict");
    push_branch(&other, "main");
    let conflicted = super::run("pull", &merge, &client_path).classified("record merge conflict");
    assert_eq!(status(&conflicted), "conflicted");
    assert_eq!(client.head()?.target(), Some(local_tip));
    let (store, _) =
        crate::conflicts::read_conflict_store(&paths.conflicts_path(&context.worktree))?;
    assert_eq!(store.conflicts.len(), 1);
    let conflict = &store.conflicts[0];
    assert_eq!(conflict.path, "conflict.txt");
    assert_eq!(
        conflict.mine,
        Some(crate::conflicts::encode_base64(b"local\n"))
    );
    assert_eq!(
        conflict.other,
        Some(crate::conflicts::encode_base64(b"remote\n"))
    );
    assert_eq!(conflict.view_flushed, Some(true));
    assert_eq!(
        fs::read(client_path.join("conflict.txt"))?,
        b"<<<<<<< mine\nlocal\n=======\nremote\n>>>>>>> other\n"
    );
    let transaction: crate::merge::MergeTransaction =
        serde_json::from_slice(&fs::read(paths.merge_transaction_path(&context.worktree))?)?;
    assert_eq!(transaction.origin, "remote-pull");
    assert_eq!(transaction.target_ref, "refs/heads/main");
    assert_eq!(transaction.mine_commit, local_tip.to_string());
    assert_eq!(transaction.other_commit, remote_tip.to_string());
    assert_eq!(transaction.conflict_paths, ["conflict.txt"]);
    Ok(())
}

#[test]
fn push_runs_pre_push_guard_before_remote_mutation() {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let bare = Repository::init_bare(&bare_path).classified("initialize bare pre-push remote");
    let client = init_repository(&client_path);
    client
        .remote(
            "origin",
            bare_path.to_str().classified("pre-push remote path"),
        )
        .classified("configure pre-push origin");
    commit_file(&client, "README.md", "base\n", "base");
    crate::workspace_init::initialize(&client_path, "pre-push-test")
        .classified("initialize pre-push soda workspace");

    let hooks_dir = client_path.join(".git").join("hooks");
    fs::create_dir_all(&hooks_dir).classified("create pre-push guard hooks directory");
    let hook = hooks_dir.join("pre-push");
    fs::write(
        &hook,
        "#!/bin/sh\nprintf 'blocked by pre-push\\n' >&2\nexit 11\n",
    )
    .classified("write pre-push guard hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&hook)
            .classified("read pre-push guard hook metadata")
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&hook, permissions).classified("make pre-push guard hook executable");
    }

    let error = super::run("push", &[], &client_path)
        .err()
        .classified("failing pre-push hook must block remote mutation");
    assert!(error.to_string().contains("pre-push"));
    assert!(bare.find_reference("refs/heads/main").is_err());
}

#[test]
fn pull_reports_tips_counts_commits_and_files_changed_across_modes(
) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path)?;
    let client = init_repository(&client_path);
    client.remote("origin", bare_path.to_str().ok_or("bare remote path")?)?;
    let base = commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    bare.set_head("refs/heads/main")?;
    crate::workspace_init::initialize(&client_path, "pull-rich-output")?;

    let up_to_date = super::run("pull", &[], &client_path)?;
    assert_eq!(up_to_date[0]["status"], "up-to-date");
    assert_eq!(up_to_date[0]["previousTip"], base.to_string());
    assert_eq!(up_to_date[0]["commit"], base.to_string());
    assert_eq!(up_to_date[0]["remoteTip"], base.to_string());
    assert_eq!(up_to_date[0]["pulled"], 0);
    assert_eq!(up_to_date[0]["commits"], serde_json::json!([]));
    assert_eq!(up_to_date[0]["filesChanged"], 0);

    let up_to_date_preview = super::run("pull", &["-n".to_owned()], &client_path)?;
    assert_eq!(up_to_date_preview[0]["status"], "up-to-date");
    assert_eq!(up_to_date_preview[0]["commit"], base.to_string());
    assert_eq!(up_to_date_preview[0]["remoteTip"], base.to_string());
    assert_eq!(up_to_date_preview[0]["ahead"], 0);
    assert_eq!(up_to_date_preview[0]["behind"], 0);
    assert_eq!(up_to_date_preview[0]["commits"], serde_json::json!([]));
    assert_eq!(up_to_date_preview[0]["filesChanged"], 0);

    Repository::clone(bare_path.to_str().ok_or("bare clone path")?, &other_path)?;
    let other = Repository::open(&other_path)?;
    let remote1 = commit_file(&other, "a.txt", "a1\n", "first remote");
    let remote2 = commit_file(&other, "b.txt", "b1\n", "second remote");
    push_branch(&other, "main");
    let expected_commits = serde_json::json!([
        { "sha": remote2.to_string(), "subject": "second remote" },
        { "sha": remote1.to_string(), "subject": "first remote" },
    ]);

    let preview = super::run("pull", &["-n".to_owned()], &client_path)?;
    assert_eq!(preview[0]["status"], "preview");
    assert_eq!(preview[0]["commit"], base.to_string());
    assert_eq!(preview[0]["remoteTip"], remote2.to_string());
    assert_eq!(preview[0]["ahead"], 0);
    assert_eq!(preview[0]["behind"], 2);
    assert_eq!(preview[0]["commits"], expected_commits);
    assert_eq!(preview[0]["filesChanged"], 2);

    let fetched = super::run("pull", &["-e".to_owned()], &client_path)?;
    assert_eq!(fetched[0]["status"], "fetched");
    assert_eq!(fetched[0]["commit"], base.to_string());
    assert_eq!(fetched[0]["fetched"], remote2.to_string());
    assert_eq!(fetched[0]["ahead"], 0);
    assert_eq!(fetched[0]["behind"], 2);
    assert_eq!(fetched[0]["commits"], expected_commits);
    assert_eq!(fetched[0]["filesChanged"], 2);

    let fast_forward = super::run("pull", &[], &client_path)?;
    assert_eq!(fast_forward[0]["status"], "fast-forward");
    assert_eq!(fast_forward[0]["previousTip"], base.to_string());
    assert_eq!(fast_forward[0]["commit"], remote2.to_string());
    assert_eq!(fast_forward[0]["remoteTip"], remote2.to_string());
    assert_eq!(fast_forward[0]["ahead"], 0);
    assert_eq!(fast_forward[0]["behind"], 2);
    assert_eq!(fast_forward[0]["pulled"], 2);
    assert_eq!(fast_forward[0]["commits"], expected_commits);
    assert_eq!(fast_forward[0]["filesChanged"], 2);

    let client = Repository::open(&client_path)?;
    let local = commit_file(&client, "local.txt", "local\n", "local work");
    let ahead = super::run("pull", &[], &client_path)?;
    assert_eq!(ahead[0]["status"], "ahead");
    assert_eq!(ahead[0]["previousTip"], local.to_string());
    assert_eq!(ahead[0]["commit"], local.to_string());
    assert_eq!(ahead[0]["remoteTip"], remote2.to_string());
    assert_eq!(ahead[0]["ahead"], 1);
    assert_eq!(ahead[0]["behind"], 0);
    assert_eq!(ahead[0]["pulled"], 0);
    assert_eq!(ahead[0]["commits"], serde_json::json!([]));
    assert_eq!(ahead[0]["filesChanged"], 0);

    let remote3 = commit_file(&other, "c.txt", "c1\n", "remote diverged");
    push_branch(&other, "main");
    let merged = super::run("pull", &["-M", "merge"].map(str::to_owned), &client_path)?;
    let merged_tip = Repository::open(&client_path)?
        .head()?
        .target()
        .ok_or("merged head")?;
    assert_eq!(merged[0]["status"], "merged");
    assert_eq!(merged[0]["previousTip"], local.to_string());
    assert_eq!(merged[0]["commit"], merged_tip.to_string());
    assert_eq!(merged[0]["remoteTip"], remote3.to_string());
    assert_eq!(merged[0]["pulled"], 1);
    assert_eq!(
        merged[0]["commits"],
        serde_json::json!([{ "sha": remote3.to_string(), "subject": "remote diverged" }])
    );
    assert_eq!(merged[0]["filesChanged"], 1);
    Ok(())
}

#[test]
fn force_pull_reports_previous_tip_counts_commits_and_files_changed(
) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path)?;
    let client = init_repository(&client_path);
    client.remote("origin", bare_path.to_str().ok_or("bare remote path")?)?;
    commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    bare.set_head("refs/heads/main")?;
    crate::workspace_init::initialize(&client_path, "force-pull-rich-output")?;
    crate::stream::run(&["bind".to_owned(), "origin/main".to_owned()], &client_path)?;

    Repository::clone(bare_path.to_str().ok_or("bare clone path")?, &other_path)?;
    let other = Repository::open(&other_path)?;
    let r1 = commit_file(&other, "r1.txt", "r1\n", "remote one");
    let r2 = commit_file(&other, "r2.txt", "r2\n", "remote two");
    push_branch(&other, "main");
    let local = commit_file(&client, "local.txt", "local\n", "local only");
    let expected_commits = serde_json::json!([
        { "sha": r2.to_string(), "subject": "remote two" },
        { "sha": r1.to_string(), "subject": "remote one" },
    ]);

    let preview = super::run("pull", &["-f".to_owned(), "-n".to_owned()], &client_path)?;
    assert_eq!(preview[0]["status"], "preview");
    assert_eq!(preview[0]["tip"], local.to_string());
    assert_eq!(preview[0]["commit"], local.to_string());
    assert_eq!(preview[0]["remoteTip"], r2.to_string());
    assert_eq!(preview[0]["ahead"], 1);
    assert_eq!(preview[0]["behind"], 2);
    assert_eq!(preview[0]["commits"], expected_commits);
    assert_eq!(preview[0]["filesChanged"], 3);

    let replaced = super::run("pull", &["-f".to_owned()], &client_path)?;
    assert_eq!(replaced[0]["status"], "replaced");
    assert_eq!(replaced[0]["previousTip"], local.to_string());
    assert_eq!(replaced[0]["commit"], r2.to_string());
    assert_eq!(replaced[0]["remoteTip"], r2.to_string());
    assert_eq!(replaced[0]["ahead"], 1);
    assert_eq!(replaced[0]["behind"], 2);
    assert_eq!(replaced[0]["pulled"], 2);
    assert_eq!(replaced[0]["commits"], expected_commits);
    assert_eq!(replaced[0]["filesChanged"], 3);
    Ok(())
}

#[test]
fn unbound_named_stream_pull_reports_previous_tip_commits_and_files_changed(
) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path)?;
    let client = init_repository(&client_path);
    client.remote("origin", bare_path.to_str().ok_or("bare remote path")?)?;
    commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    bare.set_head("refs/heads/main")?;
    crate::workspace_init::initialize(&client_path, "unbound-pull-rich-output")?;
    crate::stream::run(&["create".to_owned(), "feature".to_owned()], &client_path)?;
    fs::write(client_path.join("feature.txt"), "feature\n")?;
    policy_cli(&client_path, &["submit", "-d", "feature work"])?;
    let feature_tip = Repository::open(&client_path)?
        .head()?
        .target()
        .ok_or("feature stream head")?;

    Repository::clone(bare_path.to_str().ok_or("bare clone path")?, &other_path)?;
    let other = Repository::open(&other_path)?;
    let remote_main = commit_file(&other, "main2.txt", "main2\n", "remote main");
    push_branch(&other, "main");

    let preview = super::run("pull", &["-n".to_owned()], &client_path)?;
    assert_eq!(preview[0]["status"], "preview");
    assert_eq!(preview[0]["commit"], feature_tip.to_string());
    assert_eq!(preview[0]["remoteTip"], remote_main.to_string());
    assert_eq!(preview[0]["ahead"], 1);
    assert_eq!(preview[0]["behind"], 1);
    assert_eq!(
        preview[0]["commits"],
        serde_json::json!([{ "sha": remote_main.to_string(), "subject": "remote main" }])
    );
    assert_eq!(preview[0]["filesChanged"], 1);

    let rebased = super::run("pull", &[], &client_path)?;
    let new_tip = Repository::open(&client_path)?
        .head()?
        .target()
        .ok_or("rebased head")?;
    assert_eq!(rebased[0]["status"], "rebased");
    assert_eq!(rebased[0]["previousTip"], feature_tip.to_string());
    assert_eq!(rebased[0]["commit"], new_tip.to_string());
    assert_eq!(rebased[0]["remoteTip"], remote_main.to_string());
    assert_eq!(rebased[0]["pulled"], 1);
    assert_eq!(
        rebased[0]["commits"],
        serde_json::json!([{ "sha": remote_main.to_string(), "subject": "remote main" }])
    );
    assert_eq!(rebased[0]["filesChanged"], 1);
    Ok(())
}

#[test]
fn push_reports_tips_counts_commits_and_files_changed_across_modes(
) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    Repository::init_bare(&bare_path)?;
    let client = init_repository(&client_path);
    client.remote("origin", bare_path.to_str().ok_or("bare remote path")?)?;
    let base = commit_file(&client, "README.md", "base\n", "base");
    crate::workspace_init::initialize(&client_path, "push-rich-output")?;

    let initial_preview = super::run("push", &["-n".to_owned()], &client_path)?;
    assert_eq!(initial_preview[0]["status"], "preview");
    assert_eq!(initial_preview[0]["commit"], base.to_string());
    assert!(initial_preview[0].get("remoteTip").is_none());
    assert_eq!(initial_preview[0]["ahead"], 1);
    assert_eq!(initial_preview[0]["behind"], 0);
    assert_eq!(
        initial_preview[0]["commits"],
        serde_json::json!([{ "sha": base.to_string(), "subject": "base" }])
    );
    assert_eq!(initial_preview[0]["filesChanged"], 1);

    let created = super::run("push", &[], &client_path)?;
    assert_eq!(created[0]["status"], "published");
    assert_eq!(created[0]["action"], "create");
    assert!(created[0].get("previousTip").is_none());
    assert_eq!(created[0]["commit"], base.to_string());
    assert_eq!(created[0]["remoteTip"], base.to_string());
    assert_eq!(created[0]["ahead"], 1);
    assert_eq!(created[0]["behind"], 0);
    assert_eq!(created[0]["pushed"], 1);
    assert_eq!(
        created[0]["commits"],
        serde_json::json!([{ "sha": base.to_string(), "subject": "base" }])
    );
    assert_eq!(created[0]["filesChanged"], 1);

    let local1 = commit_file(&client, "a.txt", "a\n", "local one");
    let local2 = commit_file(&client, "b.txt", "b\n", "local two");
    let expected_commits = serde_json::json!([
        { "sha": local2.to_string(), "subject": "local two" },
        { "sha": local1.to_string(), "subject": "local one" },
    ]);

    let preview = super::run("push", &["-n".to_owned()], &client_path)?;
    assert_eq!(preview[0]["status"], "preview");
    assert_eq!(preview[0]["commit"], local2.to_string());
    assert_eq!(preview[0]["remoteTip"], base.to_string());
    assert_eq!(preview[0]["ahead"], 2);
    assert_eq!(preview[0]["behind"], 0);
    assert_eq!(preview[0]["commits"], expected_commits);
    assert_eq!(preview[0]["filesChanged"], 2);

    let published = super::run("push", &[], &client_path)?;
    assert_eq!(published[0]["status"], "published");
    assert_eq!(published[0]["previousTip"], base.to_string());
    assert_eq!(published[0]["commit"], local2.to_string());
    assert_eq!(published[0]["remoteTip"], local2.to_string());
    assert_eq!(published[0]["ahead"], 2);
    assert_eq!(published[0]["behind"], 0);
    assert_eq!(published[0]["pushed"], 2);
    assert_eq!(published[0]["commits"], expected_commits);
    assert_eq!(published[0]["filesChanged"], 2);

    let up_to_date = super::run("push", &[], &client_path)?;
    assert_eq!(up_to_date[0]["status"], "up-to-date");
    assert_eq!(up_to_date[0]["previousTip"], local2.to_string());
    assert_eq!(up_to_date[0]["commit"], local2.to_string());
    assert_eq!(up_to_date[0]["remoteTip"], local2.to_string());
    assert_eq!(up_to_date[0]["ahead"], 0);
    assert_eq!(up_to_date[0]["behind"], 0);
    assert_eq!(up_to_date[0]["pushed"], 0);
    assert_eq!(up_to_date[0]["commits"], serde_json::json!([]));
    assert_eq!(up_to_date[0]["filesChanged"], 0);
    Ok(())
}

#[test]
fn sync_reports_pull_and_push_tips_counts_commits_and_files_changed(
) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path)?;
    let client = init_repository(&client_path);
    client.remote("origin", bare_path.to_str().ok_or("bare remote path")?)?;
    commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    bare.set_head("refs/heads/main")?;
    crate::workspace_init::initialize(&client_path, "sync-rich-output")?;
    crate::stream::run(&["bind".to_owned(), "origin/main".to_owned()], &client_path)?;

    Repository::clone(bare_path.to_str().ok_or("bare clone path")?, &other_path)?;
    let other = Repository::open(&other_path)?;
    let remote1 = commit_file(&other, "remote.txt", "r1\n", "remote one");
    push_branch(&other, "main");

    let client = Repository::open(&client_path)?;
    let local1 = commit_file(&client, "local.txt", "l1\n", "local one");

    let preview = super::run("sync", &["-n".to_owned()], &client_path)?;
    assert_eq!(preview[0]["status"], "preview");
    assert_eq!(preview[0]["commit"], local1.to_string());
    assert_eq!(preview[0]["remoteTip"], remote1.to_string());
    assert_eq!(preview[0]["behind"], 1);
    assert_eq!(preview[0]["ahead"], 1);
    assert_eq!(
        preview[0]["pullCommits"],
        serde_json::json!([{ "sha": remote1.to_string(), "subject": "remote one" }])
    );
    assert_eq!(
        preview[0]["pushCommits"],
        serde_json::json!([{ "sha": local1.to_string(), "subject": "local one" }])
    );
    assert_eq!(preview[0]["pullFilesChanged"], 1);
    assert_eq!(preview[0]["pushFilesChanged"], 1);

    let synced = super::run("sync", &[], &client_path)?;
    let merged_tip = Repository::open(&client_path)?
        .head()?
        .target()
        .ok_or("synced head")?;
    assert_eq!(synced[0]["status"], "synced");
    assert_eq!(synced[0]["previousTip"], local1.to_string());
    assert_eq!(synced[0]["tip"], merged_tip.to_string());
    assert_eq!(synced[0]["commit"], merged_tip.to_string());
    assert_eq!(synced[0]["remoteTip"], merged_tip.to_string());
    assert_eq!(synced[0]["pullStatus"], "rebased");
    assert_eq!(synced[0]["pushStatus"], "published");
    assert_eq!(synced[0]["behind"], 1);
    assert_eq!(synced[0]["pulled"], 1);
    assert_eq!(synced[0]["ahead"], 1);
    assert_eq!(synced[0]["pushed"], 1);
    assert_eq!(
        synced[0]["pullCommits"],
        serde_json::json!([{ "sha": remote1.to_string(), "subject": "remote one" }])
    );
    assert_eq!(synced[0]["pullFilesChanged"], 1);
    assert_eq!(synced[0]["pushCommits"].as_array().map(Vec::len), Some(1));
    assert_eq!(synced[0]["pushFilesChanged"], 1);

    let up_to_date = super::run("sync", &[], &client_path)?;
    assert_eq!(up_to_date[0]["status"], "synced");
    assert_eq!(up_to_date[0]["previousTip"], merged_tip.to_string());
    assert_eq!(up_to_date[0]["commit"], merged_tip.to_string());
    assert_eq!(up_to_date[0]["remoteTip"], merged_tip.to_string());
    assert_eq!(up_to_date[0]["ahead"], 0);
    assert_eq!(up_to_date[0]["behind"], 0);
    assert_eq!(up_to_date[0]["pulled"], 0);
    assert_eq!(up_to_date[0]["pushed"], 0);
    assert_eq!(up_to_date[0]["pullCommits"], serde_json::json!([]));
    assert_eq!(up_to_date[0]["pushCommits"], serde_json::json!([]));
    assert_eq!(up_to_date[0]["pullFilesChanged"], 0);
    assert_eq!(up_to_date[0]["pushFilesChanged"], 0);
    Ok(())
}

#[test]
fn missing_reference_and_remote_branch_require_typed_error_not_message_substring() {
    let unrelated_remote =
        crate::git_engine::GitRepositoryError::Remote(crate::git_engine::GitErrorDetails {
            code: "GenericError".to_owned(),
            message: "HTTP proxy resource not found".to_owned(),
        });
    assert!(
        !unrelated_remote.is_missing_reference(),
        "generic remote error containing 'not found' must not match missing_reference"
    );
    let typed_missing_ref =
        crate::git_engine::GitRepositoryError::Reference(crate::git_engine::GitErrorDetails {
            code: "NotFound".to_owned(),
            message: "opaque ref error".to_owned(),
        });
    assert!(
        typed_missing_ref.is_missing_reference(),
        "typed NotFound reference error must match missing_reference without English text"
    );
    let typed_missing_remote_branch =
        crate::git_engine::GitRepositoryError::Remote(crate::git_engine::GitErrorDetails {
            code: "RemoteBranchNotFound".to_owned(),
            message: "opaque remote branch error".to_owned(),
        });
    assert!(
        typed_missing_remote_branch.is_missing_remote_branch(),
        "typed RemoteBranchNotFound error must match missing_remote_branch without English text"
    );
}

#[test]
fn sync_fetches_remote_once_for_same_bound_branch() -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path)?;
    let client = init_repository(&client_path);
    client.remote("origin", bare_path.to_str().ok_or("bare remote path")?)?;
    commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    bare.set_head("refs/heads/main")?;
    crate::workspace_init::initialize(&client_path, "sync-single-fetch")?;
    crate::stream::run(&["bind".to_owned(), "origin/main".to_owned()], &client_path)?;

    Repository::clone(bare_path.to_str().ok_or("bare clone path")?, &other_path)?;
    let other = Repository::open(&other_path)?;
    commit_file(&other, "remote.txt", "r1\n", "remote one");
    push_branch(&other, "main");

    let client = Repository::open(&client_path)?;
    commit_file(&client, "local.txt", "l1\n", "local one");

    crate::remote_sync::transport::reset_fetch_branch_calls();
    let preview = super::run("sync", &["-n".to_owned()], &client_path)?;
    assert_eq!(preview[0]["status"], "preview");
    assert_eq!(
        crate::remote_sync::transport::fetch_branch_calls(),
        1,
        "sync -n must fetch origin/main once across pull+push"
    );

    crate::remote_sync::transport::reset_fetch_branch_calls();
    let synced = super::run("sync", &[], &client_path)?;
    assert_eq!(synced[0]["status"], "synced");
    assert_eq!(synced[0]["pushStatus"], "published");
    assert_eq!(
        crate::remote_sync::transport::fetch_branch_calls(),
        1,
        "sync must fetch origin/main once across pull+push"
    );
    Ok(())
}
