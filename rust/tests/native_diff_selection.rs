use git2::{IndexAddOption, Repository, RepositoryInitOptions, Signature};
use serde_json::Value;
use sha2::{Digest, Sha256};
use soda_rs::review_providers::{create_review_providers, ReviewProviderOptions};
use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

struct Fixture {
    base: PathBuf,
    root: PathBuf,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        Self::with_config("old config\n", "new config\n")
    }

    fn with_config(original: &str, changed: &str) -> TestResult<Self> {
        Self::with_contents(original, changed, "old other\n", "new other\n")
    }

    fn with_contents(
        original: &str,
        changed: &str,
        original_other: &str,
        changed_other: &str,
    ) -> TestResult<Self> {
        let base = std::env::temp_dir().join(format!("Soda-Diff-Selection-{}", Uuid::new_v4()));
        let fixture = Self {
            root: base.join("repo"),
            base,
        };
        fs::create_dir_all(fixture.root.join("docs"))?;
        fs::create_dir(fixture.base.join("home"))?;
        fs::write(fixture.base.join("home").join("gitconfig"), "")?;
        fs::write(fixture.root.join("Cargo.lock"), "old lock\n")?;
        fs::write(fixture.root.join("docs").join("CONFIG.md"), original)?;
        fs::write(fixture.root.join("other.txt"), original_other)?;
        let repository = Repository::init_opts(
            &fixture.root,
            RepositoryInitOptions::new().initial_head("main"),
        )?;
        let mut config = repository.config()?;
        config.set_str("user.name", "Soda diff fixture")?;
        config.set_str("user.email", "diff-fixture@example.invalid")?;
        config.set_bool("core.autocrlf", false)?;
        fixture.commit("Seed diff fixture")?;
        fixture.cli(&["init"])?;
        fixture.cli(&["change", "named"])?;
        fs::write(fixture.root.join("Cargo.lock"), "new lock\n")?;
        fs::write(fixture.root.join("docs").join("CONFIG.md"), changed)?;
        fs::write(fixture.root.join("other.txt"), changed_other)?;
        fixture.cli(&["assign", "-c", "named", "Cargo.lock", "docs/CONFIG.md"])?;
        Ok(fixture)
    }

    fn commit(&self, message: &str) -> TestResult<String> {
        let repository = Repository::open(&self.root)?;
        let mut index = repository.index()?;
        index.add_all(
            ["Cargo.lock", "docs/CONFIG.md", "other.txt"],
            IndexAddOption::DEFAULT,
            None,
        )?;
        index.write()?;
        let tree = repository.find_tree(index.write_tree()?)?;
        let signature = Signature::now("Soda diff fixture", "diff-fixture@example.invalid")?;
        let parent = match repository.head() {
            Ok(head) => Some(head.peel_to_commit()?),
            Err(error) if error.code() == git2::ErrorCode::UnbornBranch => None,
            Err(error) => return Err(error.into()),
        };
        let parents: Vec<_> = parent.iter().collect();
        Ok(repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                message,
                &tree,
                &parents,
            )?
            .to_string())
    }

    fn output(&self, args: &[&str]) -> TestResult<Output> {
        let home = self.base.join("home");
        Ok(Command::new(env!("CARGO_BIN_EXE_sd"))
            .current_dir(&self.root)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("LOCALAPPDATA", &home)
            .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
            .env("GIT_CONFIG_SYSTEM", home.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(args)
            .output()?)
    }

    fn cli(&self, args: &[&str]) -> TestResult<Value> {
        let output = self.output(args)?;
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}\n{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        let response: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(response["ok"], true);
        Ok(response["data"].clone())
    }

    fn snapshot(&self) -> TestResult<Vec<(String, String)>> {
        [
            ".git/HEAD",
            ".git/refs/heads/main",
            ".git/index",
            ".sd/worktrees/main/pending.json",
            ".sd/worktrees/main/state.json",
            "Cargo.lock",
            "docs/CONFIG.md",
            "other.txt",
        ]
        .into_iter()
        .map(|path| {
            let bytes = fs::read(self.root.join(path))?;
            let hash = Sha256::digest(bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            Ok((path.to_owned(), hash))
        })
        .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.base) {
            eprintln!(
                "failed to remove diff fixture {}: {error}",
                self.base.display()
            );
        }
    }
}

#[test]
fn plain_diff_preserves_status_owners_for_git_case_spelling() -> TestResult {
    let fixture = Fixture::new()?;
    let status = fixture.cli(&["status"])?;
    let before = fixture.snapshot()?;
    let records = fixture.cli(&["diff"])?;
    let files: Vec<_> = records
        .as_array()
        .ok_or("diff must emit a record array")?
        .iter()
        .filter(|row| row["kind"] == "file")
        .collect();
    let owners: Vec<_> = files.iter().map(|row| row["cl"].clone()).collect();
    let expected: Vec<_> = files
        .iter()
        .map(|row| {
            let path = row["path"].as_str().unwrap_or_default();
            status["files"]
                .as_array()
                .and_then(|rows| {
                    rows.iter().find(|file| {
                        file["path"]
                            .as_str()
                            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(path))
                    })
                })
                .map(|file| file["cl"].clone())
                .ok_or("each diff file must have a status owner")
        })
        .collect::<Result<_, _>>()?;
    assert_eq!(owners, expected);
    assert_eq!(fixture.snapshot()?, before);
    Ok(())
}

#[test]
fn named_diff_accepts_flag_order_and_path_filters_without_mutation() -> TestResult {
    let fixture = Fixture::new()?;
    let before = fixture.snapshot()?;
    for args in [
        vec!["diff", "-c", "named"],
        vec!["diff", ".", "-c", "named"],
        vec!["diff", "-c", "named", "."],
    ] {
        let records = fixture.cli(&args)?;
        let files: Vec<_> = records
            .as_array()
            .ok_or("diff must emit a record array")?
            .iter()
            .filter(|row| row["kind"] == "file")
            .collect();
        assert_eq!(files.len(), 2);
        for row in files {
            assert_eq!(row["cl"], "named");
            assert_eq!(row["context"]["pendingCl"], "named");
            assert_eq!(row["readOnly"], true);
        }
    }
    for path in ["Cargo.lock", "docs/..."] {
        let records = fixture.cli(&["diff", path, "-c", "named"])?;
        let files: Vec<_> = records
            .as_array()
            .ok_or("diff must emit a record array")?
            .iter()
            .filter(|row| row["kind"] == "file")
            .collect();
        assert_eq!(files.len(), 1);
        let expected = if path == "Cargo.lock" {
            ("Cargo.lock", "old lock\n", "new lock\n")
        } else {
            ("docs/CONFIG.md", "old config\n", "new config\n")
        };
        assert_eq!(files[0]["path"], expected.0);
        assert_eq!(files[0]["orig"]["content"], expected.1);
        assert_eq!(files[0]["changed"]["content"], expected.2);
    }
    let records = fixture.cli(&["diff", "-c", "default"])?;
    let files: Vec<_> = records
        .as_array()
        .ok_or("diff must emit a record array")?
        .iter()
        .filter(|row| row["kind"] == "file")
        .collect();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], "other.txt");
    assert_eq!(files[0]["cl"], "default");
    assert_eq!(files[0]["changed"]["content"], "new other\n");
    assert_eq!(fixture.snapshot()?, before);
    Ok(())
}

#[test]
fn selected_changelists_materialize_only_their_owned_chunks() -> TestResult {
    let original = "first\n2\n3\n4\n5\n6\n7\n8\n9\nlast\n";
    let fixture = Fixture::with_contents(
        "old config\n",
        "new config\n",
        original,
        "named first\n2\n3\n4\n5\n6\n7\n8\n9\nother last\n",
    )?;
    fixture.cli(&["change", "other-chunks"])?;
    fixture.cli(&["chunk", "-c", "named", "other.txt:1-1"])?;
    fixture.cli(&["chunk", "-c", "other-chunks", "other.txt:10-10"])?;
    let before = fixture.snapshot()?;
    for (cl, projected) in [
        ("named", "named first\n2\n3\n4\n5\n6\n7\n8\n9\nlast\n"),
        (
            "other-chunks",
            "first\n2\n3\n4\n5\n6\n7\n8\n9\nother last\n",
        ),
    ] {
        let records = fixture.cli(&["diff", "-c", cl, "other.txt"])?;
        let rows = records.as_array().ok_or("diff must emit a record array")?;
        let files: Vec<_> = rows.iter().filter(|row| row["kind"] == "file").collect();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["cl"], cl);
        assert_eq!(files[0]["orig"]["content"], original);
        assert_eq!(files[0]["changed"]["content"], projected);
        let chunks: Vec<_> = rows.iter().filter(|row| row["kind"] == "chunk").collect();
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0]["cl"], cl);
    }
    assert_eq!(fixture.snapshot()?, before);
    Ok(())
}

#[test]
fn committed_diff_uses_parent_and_target_images_instead_of_worktree() -> TestResult {
    let fixture = Fixture::new()?;
    let commit = fixture.commit("Commit changed files")?;
    fs::write(
        fixture.root.join("docs").join("CONFIG.md"),
        "later worktree config\n",
    )?;
    let before = fixture.snapshot()?;
    for selector in [commit.as_str(), "HEAD"] {
        let records = fixture.cli(&["diff", "-c", selector])?;
        let rows = records.as_array().ok_or("diff must emit a record array")?;
        let meta = rows
            .iter()
            .find(|row| row["kind"] == "meta")
            .ok_or("committed diff must have a base anchor")?;
        assert_eq!(meta["head"], commit);
        let files: Vec<_> = rows.iter().filter(|row| row["kind"] == "file").collect();
        assert_eq!(files.len(), 3);
        let file = files
            .iter()
            .find(|row| row["path"] == "docs/CONFIG.md")
            .ok_or("committed diff must contain the changed config")?;
        assert_eq!(file["orig"]["content"], "old config\n");
        assert_eq!(file["changed"]["content"], "new config\n");
        assert_eq!(file["cl"], commit);
        assert_eq!(file["readOnly"], true);
        assert_eq!(file["additions"], 1);
        assert_eq!(file["deletions"], 1);
    }
    let records = fixture.cli(&["diff", "docs/...", "-c", &commit])?;
    let files: Vec<_> = records
        .as_array()
        .ok_or("diff must emit a record array")?
        .iter()
        .filter(|row| row["kind"] == "file")
        .collect();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], "docs/CONFIG.md");
    let records = fixture.cli(&["diff", "-c", "HEAD~1"])?;
    let files: Vec<_> = records
        .as_array()
        .ok_or("diff must emit a record array")?
        .iter()
        .filter(|row| row["kind"] == "file")
        .collect();
    assert_eq!(files.len(), 3);
    for file in files {
        assert_eq!(file["action"], "add");
    }
    assert_eq!(fixture.snapshot()?, before);
    Ok(())
}

#[test]
fn committed_review_provider_preserves_the_parent_image() -> TestResult {
    let fixture = Fixture::new()?;
    let commit = fixture.commit("Commit changed files")?;
    let mut options =
        ReviewProviderOptions::for_repository(&fixture.root, fixture.base.join("home"), "main");
    options.active_diff_options.c = Some(commit);
    let records = create_review_providers(options).get_bundle()?;
    let file = records
        .iter()
        .find(|row| row.get("path").and_then(Value::as_str) == Some("docs/CONFIG.md"))
        .ok_or("committed provider must contain the changed config")?;
    assert_eq!(file["oldContent"], "old config\n");
    assert_eq!(file["newContent"], "new config\n");
    Ok(())
}

#[cfg(windows)]
#[test]
fn absolute_windows_aliases_keep_named_ownership_and_path_selection() -> TestResult {
    let fixture = Fixture::new()?;
    let pending_path = fixture.root.join(".sd/worktrees/main/pending.json");
    let mut pending: Value = serde_json::from_slice(&fs::read(&pending_path)?)?;
    let files = pending["changelists"]["named"]["files"]
        .as_array_mut()
        .ok_or("named changelist must have persisted files")?;
    for file in files {
        let relative = file["workspacePath"]
            .as_str()
            .ok_or("opened file must have a workspace path")?;
        file["workspacePath"] =
            Value::String(fixture.root.join(relative).to_string_lossy().to_uppercase());
    }
    fs::write(&pending_path, serde_json::to_vec(&pending)?)?;
    let before = fixture.snapshot()?;
    let records = fixture.cli(&["diff", "-c", "named"])?;
    let files: Vec<_> = records
        .as_array()
        .ok_or("diff must emit a record array")?
        .iter()
        .filter(|row| row["kind"] == "file")
        .collect();
    assert_eq!(files.len(), 2);
    for file in files {
        assert_eq!(file["cl"], "named");
    }
    let absolute = PathBuf::from(fixture.root.to_string_lossy().to_uppercase())
        .join("Cargo.lock")
        .to_string_lossy()
        .into_owned();
    let records = fixture.cli(&["diff", &absolute, "-c", "named"])?;
    let files: Vec<_> = records
        .as_array()
        .ok_or("diff must emit a record array")?
        .iter()
        .filter(|row| row["kind"] == "file")
        .collect();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], "Cargo.lock");
    assert_eq!(files[0]["changed"]["content"], "new lock\n");
    assert_eq!(fixture.snapshot()?, before);
    Ok(())
}

#[test]
fn invalid_selectors_report_explicit_errors_without_mutation() -> TestResult {
    let fixture = Fixture::new()?;
    let outside = fixture.base.join("home").to_string_lossy().into_owned();
    let before = fixture.snapshot()?;
    for (args, message) in [
        (vec!["diff", "-c"], "usage: diff"),
        (
            vec!["diff", "-c", ""],
            "-c requires a changelist or revision",
        ),
        (vec!["diff", "-c", "named", "-c", "default"], "usage: diff"),
        (
            vec!["diff", "-c", "missing-selector"],
            "unknown changelist or revision",
        ),
        (
            vec!["diff", "-c", "named", &outside],
            "must stay inside the repository",
        ),
        (
            vec!["diff", "-c", "named", "docs"],
            "a bare directory is not a selector",
        ),
    ] {
        let output = fixture.output(&args)?;
        assert_eq!(output.status.code(), Some(1));
        let response: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(response["ok"], false);
        assert!(
            response["error"]
                .as_str()
                .is_some_and(|error| error.contains(message)),
            "{args:?}: {response}"
        );
    }
    assert_eq!(fixture.snapshot()?, before);
    Ok(())
}
