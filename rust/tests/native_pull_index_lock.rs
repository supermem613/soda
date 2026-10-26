use git2::{Repository, Signature};
use serde_json::Value;
use std::error::Error;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

const INDEX_LOCK_SENTINEL: &[u8] = b"owned pull index lock sentinel\n";

struct Fixture {
    base: PathBuf,
    origin: PathBuf,
    client: PathBuf,
    home: PathBuf,
    global_config: PathBuf,
    cleaned: bool,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        let base = std::env::temp_dir().join(format!("Soda-Pull-Index-Lock-{}", Uuid::new_v4()));
        let fixture = Self {
            origin: base.join("origin.git"),
            client: base.join("client"),
            home: base.join("home"),
            global_config: base.join("home").join("gitconfig"),
            base,
            cleaned: false,
        };

        fs::create_dir(&fixture.base)?;
        fs::create_dir_all(&fixture.home)?;
        fs::write(&fixture.global_config, b"")?;

        let origin = Repository::init_bare(&fixture.origin)?;
        let initial_blob = origin.blob(b"origin initial\n")?;
        let mut initial_tree_builder = origin.treebuilder(None)?;
        initial_tree_builder.insert("tracked.txt", initial_blob, 0o100644)?;
        let initial_tree = origin.find_tree(initial_tree_builder.write()?)?;
        drop(initial_tree_builder);
        let signature =
            Signature::now("Soda pull index lock fixture", "pull-lock@example.invalid")?;
        origin.commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "Seed pull index lock fixture",
            &initial_tree,
            &[],
        )?;
        origin.set_head("refs/heads/main")?;
        drop(initial_tree);
        drop(origin);

        let origin_url = fixture.origin.to_string_lossy().into_owned();
        let client_repo = git2::build::RepoBuilder::new()
            .remote_create(|repository, name, url| {
                repository.config()?.set_bool("core.autocrlf", false)?;
                repository.remote(name, url)
            })
            .clone(&origin_url, &fixture.client)?;
        {
            let mut config = client_repo.config()?;
            config.set_str("user.name", "Soda pull index lock fixture")?;
            config.set_str("user.email", "pull-lock@example.invalid")?;
        }
        let head_name = client_repo.head()?.name()?.to_owned();
        assert_eq!(
            head_name,
            "refs/heads/main",
            "fixture client must start on main: {}",
            fixture.base.display()
        );
        drop(client_repo);

        assert_eq!(
            fs::read(fixture.client.join("tracked.txt"))?.as_slice(),
            b"origin initial\n",
            "fixture initial checkout must use the configured LF policy: {}",
            fixture.base.display()
        );
        fixture.successful_cli(&fixture.client, &["init"])?;
        fixture.successful_cli(&fixture.client, &["stream", "bind", "origin/main"])?;

        Ok(fixture)
    }

    fn output(&self, root: &Path, args: &[&str]) -> TestResult<Output> {
        Ok(Command::new(env!("CARGO_BIN_EXE_sd"))
            .current_dir(root)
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

    fn successful_cli(&self, root: &Path, args: &[&str]) -> TestResult<Value> {
        let output = self.output(root, args)?;
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?} failed in fixture {}:\nstdout:\n{}\nstderr:\n{}",
            self.base.display(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        let response: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(
            response.get("ok"),
            Some(&Value::Bool(true)),
            "{args:?} returned an unsuccessful JSON response in fixture {}: {response}",
            self.base.display()
        );
        Ok(response)
    }

    fn advance_origin(&self) -> TestResult<String> {
        let origin = Repository::open_bare(&self.origin)?;
        let parent_id = origin.refname_to_id("refs/heads/main")?;
        let parent = origin.find_commit(parent_id)?;
        let updated_blob = origin.blob(b"origin advanced\n")?;
        let mut tree_builder = origin.treebuilder(None)?;
        tree_builder.insert("tracked.txt", updated_blob, 0o100644)?;
        let tree_id = tree_builder.write()?;
        drop(tree_builder);
        let tree = origin.find_tree(tree_id)?;
        let signature =
            Signature::now("Soda pull index lock fixture", "pull-lock@example.invalid")?;
        let new_tip = origin.commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "Advance pull index lock fixture",
            &tree,
            &[&parent],
        )?;
        drop(tree);
        drop(parent);
        drop(origin);
        Ok(new_tip.to_string())
    }

    fn shelf_files(&self) -> TestResult<Vec<ShelfFile>> {
        let root = self.client.join(".sd").join("shelves");
        let mut files = Vec::new();
        collect_regular_files(&root, &root, &mut files)?;
        files.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(files)
    }

    fn cleanup(&mut self) -> TestResult {
        fs::remove_dir_all(&self.base)?;
        self.cleaned = true;
        Ok(())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if !self.cleaned {
            eprintln!(
                "pull index lock fixture retained at {}",
                self.base.display()
            );
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
struct BindingSnapshot {
    branch: String,
    stream: String,
    remote: String,
    remote_branch: String,
    attached_ref: Option<String>,
}

#[derive(Debug, Eq, PartialEq)]
struct ShelfFile {
    path: PathBuf,
    bytes: Vec<u8>,
}

#[derive(Debug, Eq, PartialEq)]
struct LocalStateSnapshot {
    head: String,
    index_bytes: Vec<u8>,
    tracked_bytes: Vec<u8>,
}

#[derive(Debug, Eq, PartialEq)]
struct PreservationSnapshot {
    head: String,
    index_bytes: Vec<u8>,
    tracked_bytes: Vec<u8>,
    binding: BindingSnapshot,
    shelf_files: Vec<ShelfFile>,
}

fn status_summary(response: &Value) -> TestResult<&Value> {
    response
        .get("data")
        .and_then(|data| data.get("summary"))
        .ok_or_else(|| "status response is missing data.summary".into())
}

fn required_string<'a>(value: &'a Value, field: &str) -> TestResult<&'a str> {
    value
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("status summary is missing string field {field}").into())
}

fn binding_snapshot(summary: &Value) -> TestResult<BindingSnapshot> {
    let attached_ref = match summary.get("attachedRef") {
        Some(Value::String(value)) => Some(value.clone()),
        Some(Value::Null) => None,
        Some(value) => {
            return Err(format!("status attachedRef has an invalid value: {value}").into());
        }
        None => return Err("status summary is missing attachedRef".into()),
    };
    Ok(BindingSnapshot {
        branch: required_string(summary, "branch")?.to_owned(),
        stream: required_string(summary, "stream")?.to_owned(),
        remote: required_string(summary, "remote")?.to_owned(),
        remote_branch: required_string(summary, "remoteBranch")?.to_owned(),
        attached_ref,
    })
}

fn capture_local_state(client: &Path) -> TestResult<LocalStateSnapshot> {
    let repository = Repository::open(client)?;
    let head = repository
        .head()?
        .target()
        .ok_or("client HEAD does not resolve to a commit")?
        .to_string();
    let index_bytes = fs::read(repository.path().join("index"))?;
    drop(repository);
    let tracked_bytes = fs::read(client.join("tracked.txt"))?;
    Ok(LocalStateSnapshot {
        head,
        index_bytes,
        tracked_bytes,
    })
}

fn capture_snapshot(fixture: &Fixture) -> TestResult<PreservationSnapshot> {
    let local_state = capture_local_state(&fixture.client)?;
    let status = fixture.successful_cli(&fixture.client, &["status"])?;
    let binding = binding_snapshot(status_summary(&status)?)?;
    Ok(PreservationSnapshot {
        head: local_state.head,
        index_bytes: local_state.index_bytes,
        tracked_bytes: local_state.tracked_bytes,
        binding,
        shelf_files: fixture.shelf_files()?,
    })
}

fn collect_regular_files(root: &Path, directory: &Path, files: &mut Vec<ShelfFile>) -> TestResult {
    if !directory.exists() {
        if directory == root {
            return Ok(());
        }
        return Err(format!("shelf directory disappeared: {}", directory.display()).into());
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_regular_files(root, &entry.path(), files)?;
        } else if file_type.is_file() {
            let path = entry.path();
            files.push(ShelfFile {
                path: path.strip_prefix(root)?.to_path_buf(),
                bytes: fs::read(path)?,
            });
        }
    }
    Ok(())
}

#[test]
fn pull_index_lock_preserves_local_tip() -> TestResult {
    let mut fixture = Fixture::new()?;

    for (name, contents) in [
        ("addition-one.txt", b"local addition one\n".as_slice()),
        ("addition-two.txt", b"local addition two\n".as_slice()),
        ("addition-three.txt", b"local addition three\n".as_slice()),
    ] {
        fs::write(fixture.client.join(name), contents)?;
    }
    fixture.successful_cli(
        &fixture.client,
        &[
            "assign",
            "-c",
            "default",
            "addition-one.txt",
            "addition-two.txt",
            "addition-three.txt",
        ],
    )?;
    fixture.successful_cli(&fixture.client, &["shelf", "save"])?;
    let shelves_after_save = fixture.shelf_files()?;
    assert!(
        !shelves_after_save.is_empty(),
        "sd shelf save must create shelf files in fixture {}",
        fixture.base.display()
    );
    let shelf_status = fixture.successful_cli(&fixture.client, &["status"])?;
    let shelf_summary = status_summary(&shelf_status)?;
    assert_eq!(
        shelf_summary.get("clean").and_then(Value::as_bool),
        Some(true),
        "client must be clean after saving additions in fixture {}: {shelf_summary}",
        fixture.base.display()
    );

    let local_state_before_origin_advance = capture_local_state(&fixture.client)?;
    let new_origin_tip = fixture.advance_origin()?;
    let local_state_after_origin_advance = capture_local_state(&fixture.client)?;
    assert_eq!(
        local_state_after_origin_advance,
        local_state_before_origin_advance,
        "advancing the bare origin must not change client HEAD, index, or worktree in fixture {}",
        fixture.base.display()
    );

    let expected = capture_snapshot(&fixture)?;
    assert_ne!(
        expected.head,
        new_origin_tip,
        "fixture client tip must differ from the advanced origin tip in fixture {}",
        fixture.base.display()
    );

    let repository = Repository::open(&fixture.client)?;
    let index_lock_path = repository.path().join("index.lock");
    drop(repository);
    let mut index_lock = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&index_lock_path)?;
    index_lock.write_all(INDEX_LOCK_SENTINEL)?;
    drop(index_lock);

    let pull_output = fixture.output(&fixture.client, &["pull"])?;
    assert_eq!(
        pull_output.status.code(),
        Some(1),
        "public sd pull must exit 1 in fixture {}:\nstdout:\n{}\nstderr:\n{}",
        fixture.base.display(),
        String::from_utf8_lossy(&pull_output.stdout),
        String::from_utf8_lossy(&pull_output.stderr)
    );
    let pull_response: Value = serde_json::from_slice(&pull_output.stdout)?;
    assert_eq!(
        pull_response.get("ok"),
        Some(&Value::Bool(false)),
        "public sd pull must return JSON ok:false in fixture {}: {pull_response}",
        fixture.base.display()
    );
    let pull_error = pull_response
        .get("error")
        .and_then(Value::as_str)
        .ok_or("public sd pull error response is missing a string error")?;
    assert!(
        pull_error.contains("could not update repository index") && pull_error.contains("locked"),
        "public sd pull must report the expected index-lock error in fixture {}: {pull_error}",
        fixture.base.display()
    );
    assert_eq!(
        fs::read(&index_lock_path)?,
        INDEX_LOCK_SENTINEL,
        "public sd pull must preserve the other writer's index lock in fixture {}",
        fixture.base.display()
    );

    let actual = capture_snapshot(&fixture)?;
    assert_eq!(
        expected,
        actual,
        "pull with a held index lock must preserve the pre-pull local state; old tip {}; new origin tip {}; actual client tip {}; fixture {}",
        expected.head,
        new_origin_tip,
        actual.head,
        fixture.base.display()
    );

    fixture.cleanup()?;
    Ok(())
}
