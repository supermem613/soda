use git2::{Oid, Repository, Signature};
use serde_json::Value;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

struct Fixture {
    root: PathBuf,
    origin: PathBuf,
    home: PathBuf,
    main: Oid,
    topic: Oid,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        let root = std::env::temp_dir().join(format!("soda-branch-workflows-{}", Uuid::new_v4()));
        let origin = root.join("origin.git");
        let home = root.join("home");
        fs::create_dir_all(&home)?;
        fs::write(home.join("gitconfig"), b"[core]\n\tautocrlf = false\n")?;
        let repository = Repository::init(&origin)?;
        repository.config()?.set_bool("core.autocrlf", false)?;
        let main = commit(&repository, "refs/heads/main", b"main", &[])?;
        let topic = commit(&repository, "refs/heads/feature/topic", b"topic", &[main])?;
        repository.set_head("refs/heads/main")?;
        repository.checkout_head(None)?;
        Ok(Self {
            root,
            origin,
            home,
            main,
            topic,
        })
    }

    fn cli(&self, cwd: &Path, args: &[&str]) -> TestResult<Value> {
        let (code, value) = self.output(cwd, args)?;
        assert_eq!(code, Some(0), "{args:?}: {value}");
        Ok(value)
    }

    fn output(&self, cwd: &Path, args: &[&str]) -> TestResult<(Option<i32>, Value)> {
        let (code, stdout, _stderr) =
            crate::support::native_cli::run_in_process_cli(cwd, &self.home, args);
        let value: Value = serde_json::from_str(&stdout)?;
        Ok((Some(code), value))
    }

    fn client(&self) -> TestResult<PathBuf> {
        let client = self.root.join("client");
        self.cli(
            &self.root,
            &[
                "clone",
                self.origin.to_str().ok_or("origin path")?,
                client.to_str().ok_or("client path")?,
            ],
        )?;
        self.cli(&client, &["stream", "bind", "origin/main"])?;
        Ok(client)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn commit(
    repository: &Repository,
    reference: &str,
    content: &[u8],
    parents: &[Oid],
) -> TestResult<Oid> {
    let blob = repository.blob(content)?;
    let mut builder = repository.treebuilder(None)?;
    builder.insert("tracked.txt", blob, 0o100644)?;
    let tree = repository.find_tree(builder.write()?)?;
    let signature = Signature::now("Soda branch fixture", "branch@example.invalid")?;
    let parents = parents
        .iter()
        .map(|id| repository.find_commit(*id))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(repository.commit(
        Some(reference),
        &signature,
        &signature,
        "branch fixture",
        &tree,
        &parents.iter().collect::<Vec<_>>(),
    )?)
}

#[test]
fn clone_selects_and_binds_the_requested_branch() -> TestResult {
    let fixture = Fixture::new()?;
    let destination = fixture.root.join("selected");
    fixture.cli(
        &fixture.root,
        &[
            "clone",
            "-b",
            "feature/topic",
            fixture.origin.to_str().ok_or("origin path")?,
            destination.to_str().ok_or("destination path")?,
        ],
    )?;
    let repository = Repository::open(&destination)?;
    assert_eq!(repository.head()?.target(), Some(fixture.topic));
    assert_eq!(repository.head()?.name()?, "refs/heads/feature/topic");
    assert_eq!(fs::read(destination.join("tracked.txt"))?, b"topic");
    let status = fixture.cli(&destination, &["status"])?;
    assert_eq!(status["data"]["summary"]["stream"], "default");
    assert_eq!(status["data"]["summary"]["remoteBranch"], "feature/topic");
    assert_eq!(status["data"]["summary"]["clean"], true);

    let default = fixture.root.join("default");
    fixture.cli(
        &fixture.root,
        &[
            "clone",
            fixture.origin.to_str().ok_or("origin path")?,
            default.to_str().ok_or("destination path")?,
        ],
    )?;
    assert_eq!(
        Repository::open(&default)?.head()?.target(),
        Some(fixture.main)
    );
    assert_eq!(fs::read(default.join("tracked.txt"))?, b"main");
    Ok(())
}

#[test]
fn default_upstream_after_plain_clone() -> TestResult {
    let fixture = Fixture::new()?;
    let origin = Repository::open(&fixture.origin)?;
    origin
        .find_branch("main", git2::BranchType::Local)?
        .rename("master", false)?;
    origin.set_head("refs/heads/master")?;
    let client = fixture.root.join("plain-clone");
    fixture.cli(
        &fixture.root,
        &[
            "clone",
            fixture.origin.to_str().ok_or("origin path")?,
            client.to_str().ok_or("client path")?,
        ],
    )?;
    assert_default_upstream(&fixture, &client, "master")?;
    let state: Value = serde_json::from_slice(&fs::read(client.join(".sd").join("streams.json"))?)?;
    assert_eq!(state["defaultBranch"], "master");
    assert_eq!(state["streams"]["default"]["remote"], "origin");
    assert_eq!(state["streams"]["default"]["remoteBranch"], "master");
    Ok(())
}

#[test]
fn default_upstream_after_git_clone_and_init() -> TestResult {
    let fixture = Fixture::new()?;
    let client = fixture.root.join("adopted-clone");
    Repository::clone(fixture.origin.to_str().ok_or("origin path")?, &client)?;
    fixture.cli(&client, &["init"])?;
    assert_default_upstream(&fixture, &client, "main")
}

#[test]
fn default_upstream_after_legacy_adoption_is_read_only() -> TestResult {
    let fixture = Fixture::new()?;
    let client = fixture.client()?;
    let repository = Repository::open(&client)?;
    repository.remote("upstream", fixture.origin.to_str().ok_or("origin path")?)?;
    repository
        .config()?
        .set_str("branch.main.remote", "upstream")?;
    repository.reference(
        "refs/remotes/upstream/main",
        fixture.main,
        false,
        "fixture upstream",
    )?;
    let path = client.join(".sd").join("streams.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let entry = state["streams"]["default"]
        .as_object_mut()
        .ok_or("default stream")?;
    entry.remove("remote");
    entry.remove("remoteBranch");
    let legacy = serde_json::to_vec(&state)?;
    fs::write(&path, &legacy)?;
    assert_default_upstream(&fixture, &client, "main")?;
    assert_eq!(fs::read(&path)?, legacy);
    fixture.cli(&client, &["stream", "create", "local"])?;
    let persisted: Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(persisted["streams"]["default"]["remote"], "upstream");
    assert_eq!(persisted["streams"]["default"]["remoteBranch"], "main");
    Ok(())
}

#[test]
fn default_upstream_after_detached_adoption_requires_a_recorded_baseline() -> TestResult {
    let fixture = Fixture::new()?;
    let client = fixture.client()?;
    Repository::open(&client)?.set_head_detached(fixture.main)?;
    let path = client.join(".sd").join("streams.json");
    fs::remove_file(&path)?;
    let status = fixture.cli(&client, &["status", "-s"])?;
    let summary = &status["data"]["summary"];
    assert_eq!(
        serde_json::json!([
            summary["stream"],
            summary["head"],
            summary["attachedRef"],
            summary["remote"],
            summary["remoteBranch"],
            summary["remoteUrl"],
            summary["upstream"]
        ]),
        serde_json::json!(["default", fixture.main.to_string(), null, "", "", null, ""]),
        "{status}"
    );
    fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 4,
            "streams": {"default": {"name": "default", "createdAt": "fixture"}},
            "current": {"main": "default"},
            "defaultBranch": "main"
        }))?,
    )?;
    assert_default_upstream(&fixture, &client, "main")
}

fn assert_default_upstream(fixture: &Fixture, client: &Path, branch: &str) -> TestResult {
    let repository = Repository::open(client)?;
    let remote = repository.branch_upstream_remote(&format!("refs/heads/{branch}"))?;
    let remote = remote.as_str()?;
    let url = repository.find_remote(remote)?.url()?.to_owned();
    commit(&repository, "HEAD", b"local change", &[fixture.main])?;
    repository.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))?;
    let status = fixture.cli(client, &["status", "-s"])?;
    let summary = &status["data"]["summary"];
    assert_eq!(
        serde_json::json!([
            summary["defaultBranch"],
            summary["remote"],
            summary["remoteBranch"],
            summary["remoteUrl"],
            summary["mainRepo"]["remoteUrl"],
            summary["upstream"],
            summary["ahead"],
            summary["behind"]
        ]),
        serde_json::json!([
            branch,
            remote,
            branch,
            url,
            url,
            fixture.main.to_string(),
            1,
            0
        ]),
        "{status}"
    );
    Ok(())
}

#[test]
fn bind_only_changes_the_remote_target() -> TestResult {
    for named in [false, true] {
        let fixture = Fixture::new()?;
        let client = fixture.client()?;
        if named {
            fixture.cli(&client, &["stream", "create", "work"])?;
        }
        fixture.cli(&client, &["stream", "bind", "origin/feature/topic"])?;
        let repository = Repository::open(&client)?;
        let status = fixture.cli(&client, &["status"])?;
        assert_eq!(
            (
                repository.head()?.target(),
                repository.head_detached()?,
                fs::read(client.join("tracked.txt"))?,
                status["data"]["summary"]["remoteBranch"].as_str(),
            ),
            (
                Some(fixture.main),
                named,
                b"main".to_vec(),
                Some("feature/topic"),
            )
        );
    }
    Ok(())
}

#[test]
fn status_uses_the_bound_stream_remote_for_divergence() -> TestResult {
    let fixture = Fixture::new()?;
    let client = fixture.client()?;
    fixture.cli(&client, &["stream", "bind", "origin/feature/topic"])?;
    fixture.cli(&client, &["pull", "-e"])?;

    let status = fixture.cli(&client, &["status"])?;
    let summary = &status["data"]["summary"];
    let upstream = fixture.topic.to_string();
    assert_eq!(
        (
            summary["remote"].as_str(),
            summary["remoteBranch"].as_str(),
            summary["upstream"].as_str(),
            summary["ahead"].as_u64(),
            summary["behind"].as_u64(),
        ),
        (
            Some("origin"),
            Some("feature/topic"),
            Some(upstream.as_str()),
            Some(0),
            Some(1),
        )
    );
    Ok(())
}

#[test]
fn bind_only_preserves_unpublished_and_pending_work_for_new_remote_branches() -> TestResult {
    for named in [false, true] {
        let fixture = Fixture::new()?;
        let client = fixture.client()?;
        if named {
            fixture.cli(&client, &["stream", "create", "work"])?;
        }
        let repository = Repository::open(&client)?;
        let local = commit(&repository, "HEAD", b"unpublished", &[fixture.main])?;
        if named {
            repository.reference(
                "refs/sd/streams/work",
                local,
                true,
                "record unpublished fixture tip",
            )?;
        }
        repository.reset(
            &repository.find_object(local, None)?,
            git2::ResetType::Hard,
            None,
        )?;
        fs::write(client.join("tracked.txt"), b"staged local work")?;
        let mut index = repository.index()?;
        index.add_path(Path::new("tracked.txt"))?;
        index.write()?;
        fs::write(client.join("tracked.txt"), b"unstaged local work")?;
        fs::write(client.join("new.txt"), b"new local file")?;
        let expected_index = fs::read(repository.path().join("index"))?;

        let (code, response) =
            fixture.output(&client, &["stream", "bind", "origin/new-publication"])?;
        assert_eq!(
            (
                code,
                response["data"][0]["remoteBranch"].as_str(),
                Repository::open(&client)?.head()?.target(),
                fs::read(repository.path().join("index"))?,
                fs::read(client.join("tracked.txt"))?,
                fs::read(client.join("new.txt"))?,
            ),
            (
                Some(0),
                Some("new-publication"),
                Some(local),
                expected_index,
                b"unstaged local work".to_vec(),
                b"new local file".to_vec(),
            ),
            "{response}"
        );
    }
    Ok(())
}

#[test]
fn force_pull_replaces_local_work_and_recovers_it_from_the_backup() -> TestResult {
    for named in [false, true] {
        let fixture = Fixture::new()?;
        let client = fixture.client()?;
        if named {
            fixture.cli(&client, &["stream", "create", "work"])?;
        }
        let repository = Repository::open(&client)?;
        repository.config()?.set_str("user.name", "Branch Test")?;
        repository
            .config()?
            .set_str("user.email", "branch@example.test")?;
        fs::write(client.join("tracked.txt"), b"unpublished")?;
        fixture.cli(&client, &["submit", "-d", "Create unpublished local work"])?;
        let local = Repository::open(&client)?
            .head()?
            .target()
            .ok_or("local HEAD")?;
        fs::write(client.join("tracked.txt"), b"staged local work")?;
        let mut index = repository.index()?;
        index.add_path(Path::new("tracked.txt"))?;
        index.write()?;
        fs::write(client.join("tracked.txt"), b"unstaged local work")?;
        fs::write(client.join("new.txt"), b"new local file")?;
        fixture.cli(&client, &["stream", "bind", "origin/feature/topic"])?;

        let response = fixture.cli(&client, &["pull", "-f"])?;
        assert_eq!(
            (
                Repository::open(&client)?.head()?.target(),
                fs::read(client.join("tracked.txt"))?,
                response["data"][0]["status"].as_str(),
            ),
            (Some(fixture.topic), b"topic".to_vec(), Some("replaced"))
        );
        let backup = response["data"][0]["backup"]
            .as_str()
            .ok_or("force pull backup path")?;
        fixture.cli(&client, &["recovery", "import", "-i", backup])?;
        let restored = Repository::open(&client)?;
        let staged = restored
            .index()?
            .get_path(Path::new("tracked.txt"), 0)
            .ok_or("restored staged file")?
            .id;
        assert_eq!(
            (
                restored.head()?.target(),
                restored.head_detached()?,
                restored.find_blob(staged)?.content().to_vec(),
                fs::read(client.join("tracked.txt"))?,
                fs::read(client.join("new.txt"))?,
            ),
            (
                Some(local),
                named,
                b"staged local work".to_vec(),
                b"unstaged local work".to_vec(),
                b"new local file".to_vec(),
            )
        );
    }
    Ok(())
}

#[test]
fn force_pull_stops_before_changing_local_work_when_the_backup_cannot_be_written() -> TestResult {
    let fixture = Fixture::new()?;
    let client = fixture.client()?;
    let repository = Repository::open(&client)?;
    fixture.cli(&client, &["stream", "bind", "origin/feature/topic"])?;
    fs::write(client.join("tracked.txt"), b"keep local work")?;
    let recovery = client.join(".sd").join("recovery");
    fs::create_dir_all(&recovery)?;
    fs::write(recovery.join("force-pull"), b"blocked backup directory")?;
    let (code, response) = fixture.output(&client, &["pull", "-f"])?;
    assert_eq!(
        (
            code,
            response["error"]
                .as_str()
                .map(|message| message.contains("backup")),
            Repository::open(&client)?.head()?.target(),
            fs::read(client.join("tracked.txt"))?,
            repository.refname_to_id("refs/heads/main")?,
        ),
        (
            Some(1),
            Some(true),
            Some(fixture.main),
            b"keep local work".to_vec(),
            fixture.main,
        ),
        "{response}"
    );
    Ok(())
}

#[test]
fn force_push_uses_a_lease_for_fast_forward_and_new_branches() -> TestResult {
    for existing in [true, false] {
        let fixture = Fixture::new()?;
        let client = fixture.client()?;
        let bare_path = fixture.root.join("push.git");
        let mut builder = git2::build::RepoBuilder::new();
        builder.bare(true);
        let bare = builder.clone(fixture.origin.to_str().ok_or("origin path")?, &bare_path)?;
        let repository = Repository::open(&client)?;
        repository.remote_set_url("origin", bare_path.to_str().ok_or("push remote")?)?;
        let local = commit(&repository, "HEAD", b"local work", &[fixture.main])?;
        if !existing {
            bare.find_reference("refs/heads/main")?.delete()?;
        }
        let preview = fixture.cli(&client, &["push", "-f", "-n"])?;
        assert_eq!(preview["data"][0]["action"], "force-with-lease");
        fixture.cli(&client, &["push", "-f"])?;
        assert_eq!(bare.refname_to_id("refs/heads/main")?, local);
    }
    Ok(())
}

#[test]
fn force_pull_recovery_preserves_streams_created_after_the_backup() -> TestResult {
    let fixture = Fixture::new()?;
    let client = fixture.client()?;
    fixture.cli(&client, &["stream", "bind", "origin/feature/topic"])?;
    let pulled = fixture.cli(&client, &["pull", "-f"])?;
    let backup = pulled["data"][0]["backup"].as_str().ok_or("backup path")?;
    fixture.cli(&client, &["stream", "create", "retained"])?;
    fixture.cli(&client, &["stream", "switch", "default"])?;
    fixture.cli(&client, &["recovery", "import", "-i", backup])?;
    let streams = fixture.cli(&client, &["stream"])?;
    assert_eq!(
        streams["data"]
            .as_array()
            .ok_or("stream list")?
            .iter()
            .find(|entry| entry["name"] == "retained")
            .and_then(|entry| entry["name"].as_str()),
        Some("retained")
    );
    Ok(())
}

#[test]
fn force_pull_recovery_preserves_commits_made_after_replacement() -> TestResult {
    let fixture = Fixture::new()?;
    let client = fixture.client()?;
    fixture.cli(&client, &["stream", "bind", "origin/feature/topic"])?;
    let pulled = fixture.cli(&client, &["pull", "-f"])?;
    let backup = pulled["data"][0]["backup"].as_str().ok_or("backup path")?;
    let repository = Repository::open(&client)?;
    let later = commit(&repository, "HEAD", b"later local commit", &[fixture.topic])?;
    repository.reset(
        &repository.find_object(later, None)?,
        git2::ResetType::Hard,
        None,
    )?;
    let (code, response) = fixture.output(&client, &["recovery", "import", "-i", backup])?;
    assert_eq!(
        (
            code,
            response["error"]
                .as_str()
                .map(|message| message.contains("later commits")),
            Repository::open(&client)?.head()?.target(),
            fs::read(client.join("tracked.txt"))?,
        ),
        (
            Some(1),
            Some(true),
            Some(later),
            b"later local commit".to_vec(),
        ),
        "{response}"
    );
    Ok(())
}

#[test]
fn force_pull_preserves_ignored_files_that_collide_with_remote_files() -> TestResult {
    let fixture = Fixture::new()?;
    let client = fixture.client()?;
    let origin = Repository::open(&fixture.origin)?;
    let parent = origin.find_commit(fixture.topic)?;
    let mut tree = origin.treebuilder(Some(&parent.tree()?))?;
    tree.insert("cache.txt", origin.blob(b"remote cache")?, 0o100644)?;
    let signature = Signature::now("Branch Test", "branch@example.test")?;
    origin.commit(
        Some("refs/heads/feature/topic"),
        &signature,
        &signature,
        "Add remote cache",
        &origin.find_tree(tree.write()?)?,
        &[&parent],
    )?;
    let repository = Repository::open(&client)?;
    let exclude_path = repository.path().join("info").join("exclude");
    let mut exclude = fs::read_to_string(&exclude_path)?;
    exclude.push_str("\ncache.txt\n");
    fs::write(exclude_path, exclude)?;
    fs::write(client.join("cache.txt"), b"keep ignored local data")?;
    fixture.cli(&client, &["stream", "bind", "origin/feature/topic"])?;
    let (code, response) = fixture.output(&client, &["pull", "-f"])?;
    assert_eq!(
        (
            code,
            response["error"]
                .as_str()
                .map(|message| message.contains("ignored file")),
            Repository::open(&client)?.head()?.target(),
            fs::read(client.join("cache.txt"))?,
        ),
        (
            Some(1),
            Some(true),
            Some(fixture.main),
            b"keep ignored local data".to_vec(),
        ),
        "{response}"
    );
    Ok(())
}

#[test]
fn force_pull_preserves_ignored_files_inside_replaced_directories() -> TestResult {
    for tracked_directory in [true, false] {
        let fixture = Fixture::new()?;
        let origin = Repository::open(&fixture.origin)?;
        let signature = Signature::now("Branch Test", "branch@example.test")?;
        let parent = origin.find_commit(fixture.main)?;
        let mut directory = origin.treebuilder(None)?;
        directory.insert("tracked.txt", origin.blob(b"tracked cache")?, 0o100644)?;
        let mut tree = origin.treebuilder(Some(&parent.tree()?))?;
        let (cache, mode) = if tracked_directory {
            (directory.write()?, 0o040000)
        } else {
            (origin.blob(b"tracked cache")?, 0o100644)
        };
        tree.insert("cache", cache, mode)?;
        let main = origin.commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "Add tracked directory",
            &origin.find_tree(tree.write()?)?,
            &[&parent],
        )?;
        let client = fixture.client()?;
        if !tracked_directory {
            fs::remove_file(client.join("cache"))?;
            fs::create_dir(client.join("cache"))?;
        }
        let parent = origin.find_commit(fixture.topic)?;
        let mut tree = origin.treebuilder(Some(&parent.tree()?))?;
        tree.insert("cache", origin.blob(b"remote file")?, 0o100644)?;
        origin.commit(
            Some("refs/heads/feature/topic"),
            &signature,
            &signature,
            "Replace directory with file",
            &origin.find_tree(tree.write()?)?,
            &[&parent],
        )?;
        let repository = Repository::open(&client)?;
        let exclude_path = repository.path().join("info").join("exclude");
        let mut exclude = fs::read_to_string(&exclude_path)?;
        exclude.push_str("\ncache/local.bin\n");
        fs::write(exclude_path, exclude)?;
        let local = client.join("cache").join("local.bin");
        fs::write(&local, b"keep ignored local data")?;
        fs::write(client.join("tracked.txt"), b"keep local staged data")?;
        let mut index = repository.index()?;
        index.add_path(Path::new("tracked.txt"))?;
        index.write()?;
        fs::write(client.join("tracked.txt"), b"keep local unstaged data")?;
        fixture.cli(&client, &["stream", "bind", "origin/feature/topic"])?;
        let (code, response) = fixture.output(&client, &["pull", "-f"])?;
        assert_eq!(
            (
                code,
                response["error"]
                    .as_str()
                    .map(|message| message.contains("ignored file")),
                Repository::open(&client)?.head()?.target(),
                fs::read(&local).ok(),
                fs::read(client.join("tracked.txt"))?,
            ),
            (
                Some(1),
                Some(true),
                Some(main),
                Some(b"keep ignored local data".to_vec()),
                b"keep local unstaged data".to_vec(),
            ),
            "{response}"
        );
    }
    Ok(())
}

#[test]
fn force_push_lease_refuses_remote_movement_and_concurrent_branch_creation() -> TestResult {
    for existing in [true, false] {
        let fixture = Fixture::new()?;
        let client = fixture.client()?;
        let bare_path = fixture.root.join("push.git");
        let mut builder = git2::build::RepoBuilder::new();
        builder.bare(true);
        let bare = builder.clone(fixture.origin.to_str().ok_or("origin path")?, &bare_path)?;
        let repository = Repository::open(&client)?;
        repository.remote_set_url("origin", bare_path.to_str().ok_or("push remote")?)?;
        commit(&repository, "HEAD", b"local work", &[fixture.main])?;
        let moved = commit(&bare, "refs/heads/main", b"remote moved", &[fixture.main])?;
        let expected = if existing {
            fixture.main
        } else {
            Oid::ZERO_SHA1
        };
        let engine = soda_rs::git_engine::GitRepository::discover(&client)?;
        let error = engine
            .push_remote_with_lease(
                "origin",
                &["+HEAD:refs/heads/main"],
                "refs/heads/main",
                expected,
            )
            .err()
            .ok_or("lease must refuse a changed remote")?;
        assert_eq!(
            (
                error.to_string().contains("moved since it was fetched"),
                bare.refname_to_id("refs/heads/main")?,
            ),
            (true, moved)
        );
    }
    Ok(())
}

#[test]
fn force_push_rewrites_the_remote_branch_with_a_lease() -> TestResult {
    let fixture = Fixture::new()?;
    let client = fixture.client()?;
    let bare_path = fixture.root.join("push.git");
    let bare = Repository::init_bare(&bare_path)?;
    bare.remote_anonymous(fixture.origin.to_str().ok_or("origin path")?)?
        .fetch(&["refs/heads/main:refs/heads/main"], None, None)?;
    let remote = commit(&bare, "refs/heads/main", b"remote work", &[fixture.main])?;
    let repository = Repository::open(&client)?;
    repository.remote_set_url("origin", bare_path.to_str().ok_or("push remote")?)?;
    let local = commit(&repository, "HEAD", b"local work", &[fixture.main])?;
    repository.reset(
        &repository.find_object(local, None)?,
        git2::ResetType::Hard,
        None,
    )?;
    let preview = fixture.cli(&client, &["push", "-f", "-n"])?;
    assert_eq!(
        (
            preview["data"][0]["action"].as_str(),
            bare.refname_to_id("refs/heads/main")?,
        ),
        (Some("force-with-lease"), remote)
    );
    fixture.cli(&client, &["push", "-f"])?;
    assert_eq!(bare.refname_to_id("refs/heads/main")?, local);
    Ok(())
}

#[test]
fn force_pull_loads_the_bound_branch_without_changing_stream_attachment() -> TestResult {
    for named in [false, true] {
        let fixture = Fixture::new()?;
        let client = fixture.client()?;
        let stream = if named {
            fixture.cli(&client, &["stream", "create", "work"])?;
            "work"
        } else {
            "default"
        };
        fixture.cli(&client, &["stream", "bind", "origin/feature/topic"])?;
        fixture.cli(&client, &["pull", "-f"])?;
        let repository = Repository::open(&client)?;
        assert_eq!(repository.head()?.target(), Some(fixture.topic));
        assert_eq!(repository.head_detached()?, named);
        assert_eq!(fs::read(client.join("tracked.txt"))?, b"topic");
        assert_eq!(
            repository.refname_to_id("refs/heads/main")?,
            if named { fixture.main } else { fixture.topic }
        );
        let status = fixture.cli(&client, &["status"])?;
        assert_eq!(status["data"]["summary"]["stream"], stream);
        assert_eq!(status["data"]["summary"]["remote"], "origin");
        assert_eq!(status["data"]["summary"]["remoteBranch"], "feature/topic");
        assert_eq!(status["data"]["summary"]["clean"], true);
        if named {
            assert_eq!(
                repository.refname_to_id("refs/sd/streams/work")?,
                fixture.topic
            );
        } else {
            assert_eq!(repository.head()?.name()?, "refs/heads/main");
            fixture.cli(&client, &["stream", "create", "temporary"])?;
            fixture.cli(&client, &["stream", "switch", "default"])?;
            assert_eq!(
                Repository::open(&client)?.head()?.target(),
                Some(fixture.topic)
            );
        }

        fixture.cli(&client, &["stream", "bind", "origin/main"])?;
        fixture.cli(&client, &["pull", "-f"])?;
        assert_eq!(
            Repository::open(&client)?.head()?.target(),
            Some(fixture.main)
        );
        assert_eq!(fs::read(client.join("tracked.txt"))?, b"main");
        let status = fixture.cli(&client, &["status"])?;
        assert_eq!(status["data"]["summary"]["stream"], stream);
        assert_eq!(status["data"]["summary"]["remoteBranch"], "main");
        assert_eq!(status["data"]["summary"]["clean"], true);
    }
    Ok(())
}

#[test]
fn force_pull_preserves_a_locked_index_and_local_work() -> TestResult {
    let fixture = Fixture::new()?;
    let client = fixture.client()?;
    fixture.cli(&client, &["stream", "bind", "origin/feature/topic"])?;
    let repository = Repository::open(&client)?;
    fs::write(client.join("tracked.txt"), b"keep working changes")?;
    fs::write(repository.path().join("index.lock"), b"owned lock")?;
    let index = fs::read(repository.path().join("index"))?;
    let (code, response) = fixture.output(&client, &["pull", "-f", "-k"])?;
    assert_eq!(
        (
            code,
            response["error"]
                .as_str()
                .map(|message| message.contains("lock")),
            Repository::open(&client)?.head()?.target(),
            fs::read(repository.path().join("index"))?,
            fs::read(repository.path().join("index.lock"))?,
            fs::read(client.join("tracked.txt"))?,
        ),
        (
            Some(1),
            Some(true),
            Some(fixture.main),
            index,
            b"owned lock".to_vec(),
            b"keep working changes".to_vec(),
        ),
        "{response}"
    );
    Ok(())
}

#[test]
fn force_pull_uses_the_bound_remote() -> TestResult {
    let fixture = Fixture::new()?;
    let client = fixture.client()?;
    let repository = Repository::open(&client)?;
    repository.config()?.set_bool("core.autocrlf", false)?;
    let local = commit(&repository, "HEAD", b"published later", &[fixture.main])?;
    repository.reset(
        &repository.find_object(local, None)?,
        git2::ResetType::Hard,
        None,
    )?;
    let origin = Repository::open(&fixture.origin)?;
    origin
        .remote_anonymous(client.to_str().ok_or("client path")?)?
        .fetch(&["refs/heads/main:refs/heads/main"], None, None)?;
    assert_eq!(origin.refname_to_id("refs/heads/main")?, local);
    repository.remote("upstream", fixture.origin.to_str().ok_or("origin path")?)?;
    fixture.cli(&client, &["stream", "bind", "upstream/feature/topic"])?;
    fixture.cli(&client, &["pull", "-f"])?;
    let status = fixture.cli(&client, &["status"])?;
    assert_eq!(status["data"]["summary"]["remote"], "upstream");
    assert_eq!(status["data"]["summary"]["remoteBranch"], "feature/topic");
    assert_eq!(
        Repository::open(&client)?.head()?.target(),
        Some(fixture.topic)
    );
    assert_eq!(repository.refname_to_id("refs/heads/main")?, fixture.topic);
    Ok(())
}

#[test]
fn force_pull_preserves_a_remote_named_branch_in_another_worktree() -> TestResult {
    let fixture = Fixture::new()?;
    let client = fixture.client()?;
    let repository = Repository::open(&client)?;
    let branch = repository.branch(
        "feature/topic",
        &repository.find_commit(fixture.topic)?,
        false,
    )?;
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let other = fixture.root.join("other-worktree");
    repository.worktree("other", &other, Some(&options))?;
    fixture.cli(&client, &["stream", "bind", "origin/feature/topic"])?;
    fixture.cli(&client, &["pull", "-f"])?;
    assert_eq!(
        Repository::open(&client)?.head()?.target(),
        Some(fixture.topic)
    );
    assert_eq!(
        Repository::open(&other)?.head()?.target(),
        Some(fixture.topic)
    );
    assert_eq!(fs::read(client.join("tracked.txt"))?, b"topic");
    Ok(())
}

#[test]
fn bind_keeps_an_active_sidequest_stream_at_its_original_tip() -> TestResult {
    let fixture = Fixture::new()?;
    let client = fixture.client()?;
    fixture.cli(&client, &["config", "set", "sidequest.enabled", "true"])?;
    fixture.cli(&client, &["stream", "create", "work"])?;
    let started = fixture.cli(&client, &["sidequest", "start", "active", "-s", "off"])?;
    let child = PathBuf::from(
        started["data"][0]["path"]
            .as_str()
            .ok_or("sidequest path")?,
    );
    let response = fixture.cli(&child, &["stream", "bind", "origin/feature/topic"])?;
    assert_eq!(response["data"][0]["remoteBranch"], "feature/topic");
    assert_eq!(
        Repository::open(&child)?.head()?.target(),
        Some(fixture.main)
    );
    assert_eq!(fs::read(child.join("tracked.txt"))?, b"main");
    Ok(())
}
