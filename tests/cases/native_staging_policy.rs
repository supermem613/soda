use git2::{Repository, RepositoryInitOptions, Signature};
use serde_json::Value;
use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

struct Fixture {
    directory: PathBuf,
    root: PathBuf,
    home: PathBuf,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        let directory =
            std::env::temp_dir().join(format!("Soda-Staging-Policy-{}", Uuid::new_v4()));
        let home = directory.join("home");
        fs::create_dir_all(&home)?;
        fs::write(home.join("gitconfig"), b"")?;
        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = Repository::init_opts(directory.join("repo"), &options)?;
        let root = directory.join("repo");
        repository.config()?.set_bool("core.autocrlf", false)?;
        fs::write(root.join("tracked.txt"), b"baseline\n")?;
        let mut index = repository.index()?;
        index.add_path(std::path::Path::new("tracked.txt"))?;
        index.write()?;
        let tree = repository.find_tree(index.write_tree()?)?;
        let signature = Signature::now("Soda staging fixture", "staging@example.invalid")?;
        repository.commit(Some("HEAD"), &signature, &signature, "Seed", &tree, &[])?;
        let fixture = Self {
            directory,
            root,
            home,
        };
        fixture.success(&["init"])?;
        Ok(fixture)
    }

    fn run(&self, args: &[&str]) -> TestResult<Output> {
        Ok(Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(args)
            .current_dir(&self.root)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("GIT_CONFIG_GLOBAL", self.home.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()?)
    }

    fn success(&self, args: &[&str]) -> TestResult<Value> {
        let output = self.run(args)?;
        assert!(
            output.status.success(),
            "{args:?}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let json: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(json["ok"], true);
        Ok(json)
    }

    fn stage(&self) -> TestResult<Vec<u8>> {
        fs::write(self.root.join("tracked.txt"), b"staged-only bytes\n")?;
        let repository = Repository::open(&self.root)?;
        let mut index = repository.index()?;
        index.add_path(std::path::Path::new("tracked.txt"))?;
        index.write()?;
        fs::write(self.root.join("tracked.txt"), b"working bytes\n")?;
        Ok(fs::read(self.root.join(".git").join("index"))?)
    }

    fn assert_unstaged(&self) -> TestResult {
        let repository = Repository::open(&self.root)?;
        let tree = repository.head()?.peel_to_tree()?;
        let index = repository.index()?;
        assert_eq!(
            index
                .get_path(std::path::Path::new("tracked.txt"), 0)
                .ok_or("missing index entry")?
                .id,
            tree.get_name("tracked.txt")
                .ok_or("missing tree entry")?
                .id()
        );
        Ok(())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.directory) {
            eprintln!(
                "staging fixture cleanup failed at {}: {error}",
                self.directory.display()
            );
        }
    }
}

#[test]
fn mutation_classification_handles_change_named_list() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.stage()?;
    fixture.success(&["change", "list"])?;
    fixture.assert_unstaged()
}

#[test]
fn mutation_classification_handles_option_value_named_n() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.stage()?;
    fixture.success(&["reword", "-c", "default", "-d", "-n"])?;
    fixture.assert_unstaged()
}

#[test]
fn commit_reword_accepts_omitted_and_explicit_head() -> TestResult {
    let fixture = Fixture::new()?;
    let repository = Repository::open(&fixture.root)?;
    let before = repository.head()?.peel_to_commit()?;
    let tree = before.tree_id();
    let parents: Vec<_> = before.parent_ids().collect();
    let author = (
        before.author().name().unwrap_or("").to_owned(),
        before.author().email().unwrap_or("").to_owned(),
        before.author().when().seconds(),
        before.author().when().offset_minutes(),
    );
    let committer = (
        before.committer().name().unwrap_or("").to_owned(),
        before.committer().email().unwrap_or("").to_owned(),
        before.committer().when().seconds(),
        before.committer().when().offset_minutes(),
    );
    let worktree = fs::read(fixture.root.join("tracked.txt"))?;

    let mut failures = Vec::new();
    for (args, description) in [
        (
            vec!["reword", "-d", "Rewritten seed via omitted HEAD"],
            "Rewritten seed via omitted HEAD",
        ),
        (
            vec!["reword", "HEAD", "-d", "Rewritten seed via explicit HEAD"],
            "Rewritten seed via explicit HEAD",
        ),
    ] {
        let output = fixture.run(&args)?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !output.status.success() {
            failures.push(format!(
                "{args:?}: status={:?}, stdout={stdout:?}, stderr={stderr:?}",
                output.status.code()
            ));
            continue;
        }
        let json: Value = serde_json::from_slice(&output.stdout)?;
        if json["ok"] != true {
            failures.push(format!("{args:?}: stdout={stdout:?}, stderr={stderr:?}",));
            continue;
        }
        let repository = Repository::open(&fixture.root)?;
        let rewritten = repository.head()?.peel_to_commit()?;
        assert_eq!(rewritten.message()?, description);
    }

    assert!(
        failures.is_empty(),
        "documented reword forms must succeed and rewrite HEAD:\n{}",
        failures.join("\n")
    );

    let repository = Repository::open(&fixture.root)?;
    let after = repository.head()?.peel_to_commit()?;
    assert_eq!(after.tree_id(), tree);
    assert_eq!(after.parent_ids().collect::<Vec<_>>(), parents);
    assert_eq!(
        (
            after.author().name().unwrap_or(""),
            after.author().email().unwrap_or(""),
            after.author().when().seconds(),
            after.author().when().offset_minutes(),
        ),
        (author.0.as_str(), author.1.as_str(), author.2, author.3,)
    );
    assert_eq!(
        (
            after.committer().name().unwrap_or(""),
            after.committer().email().unwrap_or(""),
            after.committer().when().seconds(),
            after.committer().when().offset_minutes(),
        ),
        (
            committer.0.as_str(),
            committer.1.as_str(),
            committer.2,
            committer.3,
        )
    );
    assert_eq!(fs::read(fixture.root.join("tracked.txt"))?, worktree);
    Ok(())
}

#[test]
fn sidequest_status_preserves_staging() -> TestResult {
    let fixture = Fixture::new()?;
    let staged = fixture.stage()?;
    let output = fixture.run(&["sidequest", "status"])?;
    assert_eq!(fs::read(fixture.root.join(".git").join("index"))?, staged);
    assert!(String::from_utf8(output.stderr)?.contains("warning:"));
    Ok(())
}

#[test]
fn materialize_preserves_staging() -> TestResult {
    let fixture = Fixture::new()?;
    let staged = fixture.stage()?;
    let output = fixture.run(&["materialize", "tracked.txt"])?;
    assert_eq!(fs::read(fixture.root.join(".git").join("index"))?, staged);
    assert!(String::from_utf8(output.stderr)?.contains("warning:"));
    let json: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(json["ok"], true);
    Ok(())
}

#[test]
fn read_only_commands_warn_on_stderr_and_preserve_staging() -> TestResult {
    let fixture = Fixture::new()?;
    let staged = fixture.stage()?;
    for args in [
        vec!["status"],
        vec!["opened"],
        vec!["diff"],
        vec!["doctor"],
        vec!["unsubmit", "-a", "-n"],
    ] {
        let output = fixture.run(&args)?;
        let stderr = String::from_utf8(output.stderr)?;
        assert!(
            stderr.contains("warning:") && stderr.contains("staged"),
            "{args:?} must warn on stderr: {stderr:?}"
        );
        let json: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(json["command"], args[0]);
        assert_eq!(json["schemaVersion"], 2);
        assert_eq!(fs::read(fixture.root.join(".git").join("index"))?, staged);
        assert_eq!(
            fs::read(fixture.root.join("tracked.txt"))?,
            b"working bytes\n"
        );
    }
    Ok(())
}

#[test]
fn mutating_command_unstages_all_with_recoverable_index_backup() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.stage()?;
    fs::write(fixture.root.join("unselected.txt"), b"unselected staged\n")?;
    let repository = Repository::open(&fixture.root)?;
    let mut index = repository.index()?;
    index.add_path(std::path::Path::new("unselected.txt"))?;
    index.write()?;
    fs::write(fixture.root.join("unselected.txt"), b"unselected working\n")?;
    let staged = fs::read(repository.path().join("index"))?;
    fixture.success(&["assign", "-c", "recovered", "tracked.txt"])?;
    let repository = Repository::open(&fixture.root)?;
    let tree = repository.head()?.peel_to_tree()?;
    let index = repository.index()?;
    assert_eq!(index.len(), tree.len());
    assert_eq!(
        index
            .get_path(std::path::Path::new("tracked.txt"), 0)
            .ok_or("missing index entry")?
            .id,
        tree.get_name("tracked.txt")
            .ok_or("missing tree entry")?
            .id()
    );
    assert_eq!(
        fs::read(fixture.root.join("tracked.txt"))?,
        b"working bytes\n"
    );
    assert_eq!(
        fs::read(fixture.root.join("unselected.txt"))?,
        b"unselected working\n"
    );
    let backup = fs::read_dir(repository.path())?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("index.doctor-") && name.ends_with(".backup"))
        })
        .ok_or("missing original-index backup")?;
    assert_eq!(fs::read(&backup)?, staged);
    let saved = git2::Index::open(&backup)?;
    let entry = saved
        .get_path(std::path::Path::new("tracked.txt"), 0)
        .ok_or("missing backed-up staged entry")?;
    assert_eq!(
        repository.find_blob(entry.id)?.content(),
        b"staged-only bytes\n"
    );
    let entry = saved
        .get_path(std::path::Path::new("unselected.txt"), 0)
        .ok_or("missing unselected staged entry in backup")?;
    assert_eq!(
        repository.find_blob(entry.id)?.content(),
        b"unselected staged\n"
    );
    Ok(())
}

#[test]
fn automatic_unstaging_respects_an_existing_index_lock() -> TestResult {
    let fixture = Fixture::new()?;
    let staged = fixture.stage()?;
    let lock = fixture.root.join(".git").join("index.lock");
    fs::write(&lock, b"another writer owns this lock\n")?;
    let output = fixture.run(&["assign", "-c", "recovered", "tracked.txt"])?;
    assert_eq!(output.status.code(), Some(1));
    let json: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(json["ok"], false);
    assert!(
        json["error"]
            .as_str()
            .ok_or("missing staging preparation error")?
            .contains("locked"),
        "{json}"
    );
    assert_eq!(fs::read(&lock)?, b"another writer owns this lock\n");
    assert_eq!(fs::read(fixture.root.join(".git").join("index"))?, staged);
    assert_eq!(
        fs::read(fixture.root.join("tracked.txt"))?,
        b"working bytes\n"
    );
    Ok(())
}
