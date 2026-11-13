use git2::{IndexAddOption, Repository, RepositoryInitOptions, Signature};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use soda_rs::review_captured_input::read_review_diff_json;
use soda_rs::review_providers::{create_review_providers, ReviewProviderOptions};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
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

    fn head(&self) -> TestResult<String> {
        let repository = Repository::open(&self.root)?;
        let head = repository.head()?.peel_to_commit()?.id().to_string();
        Ok(head)
    }

    fn output(&self, args: &[&str]) -> TestResult<Output> {
        self.output_from(&self.root, args)
    }

    fn output_from(&self, cwd: &Path, args: &[&str]) -> TestResult<Output> {
        let home = self.base.join("home");
        Ok(Command::new(env!("CARGO_BIN_EXE_sd"))
            .current_dir(cwd)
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
        let mut paths: Vec<String> = [
            ".git/HEAD",
            ".git/refs/heads/main",
            ".git/index",
            ".sd/worktrees/main/pending.json",
            ".sd/worktrees/main/state.json",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        collect_workfiles(&self.root, &self.root, &mut paths)?;
        paths.sort();
        paths
            .into_iter()
            .map(|path| {
                let bytes = fs::read(self.root.join(&path))?;
                let hash = Sha256::digest(bytes)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                Ok((path, hash))
            })
            .collect()
    }
}

fn collect_workfiles(root: &Path, directory: &Path, paths: &mut Vec<String>) -> TestResult {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let relative = path
            .strip_prefix(root)?
            .to_string_lossy()
            .replace('\\', "/");
        if path.parent() == Some(root) && (relative == ".git" || relative == ".sd") {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect_workfiles(root, &path, paths)?;
        } else if kind.is_file() {
            paths.push(relative);
        }
    }
    Ok(())
}

fn status_summary(status: &Value) -> TestResult<Value> {
    let status = status
        .get("summary")
        .and_then(Value::as_object)
        .ok_or("status data must be an object")?;
    let mut summary = serde_json::Map::new();
    for field in [
        "branch",
        "head",
        "remote",
        "remoteBranch",
        "upstream",
        "stream",
        "worktree",
        "attachedRef",
    ] {
        summary.insert(
            field.to_owned(),
            status
                .get(field)
                .ok_or("status data must include stable summary fields")?
                .clone(),
        );
    }
    Ok(Value::Object(summary))
}

fn assert_range_files(records: &Value, expected: &[(&str, &str, &str)]) -> TestResult {
    let rows = records
        .as_array()
        .ok_or("range diff must emit a native record array")?;
    let files: Vec<_> = rows.iter().filter(|row| row["kind"] == "file").collect();
    let mut paths = files
        .iter()
        .map(|file| {
            file["path"]
                .as_str()
                .map(str::to_owned)
                .ok_or("range file record must include a path")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut expected_paths: Vec<_> = expected
        .iter()
        .map(|(path, _, _)| (*path).to_owned())
        .collect();
    paths.sort();
    expected_paths.sort();
    assert_eq!(paths, expected_paths);
    for (path, old_content, new_content) in expected {
        let file = files
            .iter()
            .find(|file| file["path"] == *path)
            .ok_or("range file record must include each selected path")?;
        assert_eq!(file["orig"]["content"], *old_content);
        assert_eq!(file["changed"]["content"], *new_content);
    }
    Ok(())
}

fn assert_range_meta(records: &Value, base: &str, tip: &str) -> TestResult {
    let rows = records
        .as_array()
        .ok_or("range diff must emit a native record array")?;
    let meta = rows
        .iter()
        .find(|row| row["kind"] == "meta")
        .ok_or("range diff must include a meta anchor")?;
    assert_eq!(meta["previewKind"], "range");
    assert_eq!(meta["base"], base);
    assert_eq!(meta["tip"], tip);
    assert_eq!(meta["head"], tip);
    assert_eq!(meta["readOnly"], true);
    Ok(())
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
fn diff_counts_header_like_content_as_hunk_changes() -> TestResult {
    let fixture = Fixture::with_config("---old\n", "+++new\n")?;
    let records = fixture.cli(&["diff", "-c", "named"])?;
    let rows = records.as_array().ok_or("diff must emit a record array")?;
    let file = rows
        .iter()
        .find(|row| row["kind"] == "file" && row["path"] == "docs/CONFIG.md")
        .ok_or("diff must contain docs/CONFIG.md")?;

    assert_eq!(file["additions"], 1);
    assert_eq!(file["deletions"], 1);
    assert!(file["diff"]
        .as_str()
        .ok_or("diff record must contain a patch")?
        .contains("+++new"));
    assert!(file["diff"]
        .as_str()
        .ok_or("diff record must contain a patch")?
        .contains("---old"));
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

#[test]
fn committed_range_uses_selected_endpoints_instead_of_head_or_worktree() -> TestResult {
    let fixture = Fixture::new()?;
    let base = fixture.head()?;
    let tip = fixture.commit("Commit pending fixture contents")?;

    fs::write(fixture.root.join("Cargo.lock"), "later HEAD lock\n")?;
    fs::write(
        fixture.root.join("docs").join("CONFIG.md"),
        "later HEAD config\n",
    )?;
    fs::write(fixture.root.join("other.txt"), "later HEAD other\n")?;
    fixture.commit("Advance HEAD beyond range tip")?;

    fs::write(fixture.root.join("Cargo.lock"), "staged lock change\n")?;
    let repository = Repository::open(&fixture.root)?;
    let mut index = repository.index()?;
    index.add_path(Path::new("Cargo.lock"))?;
    index.write()?;
    fs::write(fixture.root.join("other.txt"), "worktree other change\n")?;

    let status_before = status_summary(&fixture.cli(&["status"])?)?;
    let before = fixture.snapshot()?;
    let args = ["diff", "-i", &base, "-t", &tip];
    let output = fixture.output(&args)?;
    assert_eq!(
        output.status.code(),
        Some(0),
        "{args:?}: {}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let response: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(response["ok"], true);
    assert_eq!(response["command"], "diff");
    let records = response
        .get("data")
        .ok_or("range diff envelope must include data")?;
    assert!(records.is_array(), "range diff data must be a native array");
    assert_range_meta(records, &base, &tip)?;
    let expected = [
        ("Cargo.lock", "old lock\n", "new lock\n"),
        ("docs/CONFIG.md", "old config\n", "new config\n"),
        ("other.txt", "old other\n", "new other\n"),
    ];
    assert_range_files(records, &expected)?;

    let rows = records
        .as_array()
        .ok_or("range diff must emit a native record array")?;
    let files: Vec<_> = rows.iter().filter(|row| row["kind"] == "file").collect();
    assert_eq!(files.len(), 3);
    for file in &files {
        assert_eq!(file["readOnly"], true);
        assert_eq!(file["source"]["origin"], "range");
        assert_eq!(file["cl"], tip);
        assert_eq!(file["context"]["base"], base);
        assert_eq!(file["context"]["tip"], tip);
        assert_eq!(file["context"]["readOnly"], true);
    }
    let docs_file = files
        .iter()
        .find(|file| file["path"] == "docs/CONFIG.md")
        .ok_or("range diff must include docs/CONFIG.md")?;
    let hunk = docs_file["diff"]
        .as_str()
        .ok_or("range file must include its unified hunk")?;
    assert!(hunk.contains("-old config\n"));
    assert!(hunk.contains("+new config\n"));
    assert_eq!(docs_file["additions"], 1);
    assert_eq!(docs_file["deletions"], 1);

    let captured = read_review_diff_json(
        std::str::from_utf8(&output.stdout)?,
        "real committed range CLI output",
    )
    .map_err(|error| format!("captured diff reader rejected CLI output: {error:?}"))?;
    let native_records = records
        .as_array()
        .ok_or("range diff data must be a native array")?;
    assert_eq!(captured, *native_records);
    let captured_value = Value::Array(captured);
    assert_range_files(&captured_value, &expected)?;

    assert_eq!(fixture.snapshot()?, before);
    let status_after = status_summary(&fixture.cli(&["status"])?)?;
    assert_eq!(status_after, status_before);
    Ok(())
}

#[test]
fn committed_range_supports_default_tip_revision_names_and_selectors() -> TestResult {
    type ExpectedRangeFiles<'a> = &'a [(&'a str, &'a str, &'a str)];

    let fixture = Fixture::new()?;
    let base = fixture.head()?;
    let tip = fixture.commit("Commit pending fixture contents")?;
    let repository = Repository::open(&fixture.root)?;
    let base_object = repository.revparse_single(&base)?;
    repository.tag_lightweight("range-base", &base_object, false)?;

    let expected_all = [
        ("Cargo.lock", "old lock\n", "new lock\n"),
        ("docs/CONFIG.md", "old config\n", "new config\n"),
        ("other.txt", "old other\n", "new other\n"),
    ];
    let expected_lock = [("Cargo.lock", "old lock\n", "new lock\n")];
    let expected_docs = [("docs/CONFIG.md", "old config\n", "new config\n")];
    let expected_lock_and_docs = [
        ("Cargo.lock", "old lock\n", "new lock\n"),
        ("docs/CONFIG.md", "old config\n", "new config\n"),
    ];
    let cases: Vec<(Vec<&str>, ExpectedRangeFiles<'_>)> = vec![
        (vec!["diff", "-i", &base], &expected_all),
        (vec!["diff", "-i", "HEAD~1", "-t", &tip], &expected_all),
        (vec!["diff", "-i", "range-base", "-t", &tip], &expected_all),
        (vec!["diff", "-t", &tip, "-i", &base], &expected_all),
        (
            vec!["diff", "-i", &base, "-t", &tip, "Cargo.lock"],
            &expected_lock,
        ),
        (
            vec![
                "diff",
                "-i",
                &base,
                "-t",
                &tip,
                "Cargo.lock",
                "docs/CONFIG.md",
            ],
            &expected_lock_and_docs,
        ),
        (
            vec!["diff", "-i", &base, "-t", &tip, "docs/..."],
            &expected_docs,
        ),
        (
            vec!["diff", "-i", &base, "-t", &tip, "docs\\..."],
            &expected_docs,
        ),
        (
            vec!["diff", "-i", &base, "-t", &tip, "docs/*.md"],
            &expected_docs,
        ),
        (
            vec!["diff", "-i", &base, "-t", &tip, "docs/??????.md"],
            &expected_docs,
        ),
        (
            vec!["diff", "-i", &base, "-t", &tip, "--", "Cargo.lock"],
            &expected_lock,
        ),
    ];
    let before = fixture.snapshot()?;
    for (args, expected) in cases {
        let records = fixture.cli(&args)?;
        assert_range_meta(&records, &base, &tip)?;
        assert_range_files(&records, expected)?;
    }

    let nested_args = ["diff", "-i", &base, "-t", &tip, "."];
    let nested_output = fixture.output_from(&fixture.root.join("docs"), &nested_args)?;
    assert_eq!(
        nested_output.status.code(),
        Some(0),
        "{nested_args:?}: {}\n{}",
        String::from_utf8_lossy(&nested_output.stderr),
        String::from_utf8_lossy(&nested_output.stdout)
    );
    let nested_response: Value = serde_json::from_slice(&nested_output.stdout)?;
    assert_eq!(nested_response["ok"], true);
    let nested_records = nested_response
        .get("data")
        .ok_or("nested range diff envelope must include data")?;
    assert_range_meta(nested_records, &base, &tip)?;
    assert_range_files(nested_records, &expected_docs)?;
    assert_eq!(fixture.snapshot()?, before);
    Ok(())
}

#[test]
fn committed_range_preserves_add_delete_and_binary_images() -> TestResult {
    let fixture = Fixture::new()?;
    let disappearing = fixture.root.join("vanishing.txt");
    fs::write(&disappearing, "departing content\n")?;
    let repository = Repository::open(&fixture.root)?;
    let mut index = repository.index()?;
    index.add_path(Path::new("vanishing.txt"))?;
    index.write()?;
    let base = fixture.commit("Commit text file before deletion")?;

    fs::remove_file(&disappearing)?;
    let binary = [0_u8, 1, 2, 0, 255];
    fs::write(fixture.root.join("arrived.bin"), binary)?;
    let mut index = repository.index()?;
    index.remove_path(Path::new("vanishing.txt"))?;
    index.add_path(Path::new("arrived.bin"))?;
    index.write()?;
    let tip = fixture.commit("Delete text and add binary file")?;

    let before = fixture.snapshot()?;
    let records = fixture.cli(&["diff", "-i", &base, "-t", &tip])?;
    assert_range_meta(&records, &base, &tip)?;
    let rows = records
        .as_array()
        .ok_or("range diff must emit a native record array")?;
    let deleted = rows
        .iter()
        .find(|row| row["kind"] == "file" && row["path"] == "vanishing.txt")
        .ok_or("range diff must include the deleted text file")?;
    assert_eq!(deleted["action"], "delete");
    assert_eq!(deleted["orig"]["content"], "departing content\n");

    let added = rows
        .iter()
        .find(|row| row["kind"] == "file" && row["path"] == "arrived.bin")
        .ok_or("range diff must include the added binary file")?;
    assert_eq!(added["action"], "add");
    assert_eq!(added["type"], "binary");
    assert_eq!(added["changed"]["kind"], "inline");
    assert_eq!(added["changed"]["encoding"], "base64");
    assert_eq!(added["changed"]["content"], "AAECAP8=");
    assert_eq!(added["changed"]["size"], binary.len());
    let expected_sha256: String = Sha256::digest(binary)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(added["changed"]["sha256"], expected_sha256);

    let reverse = fixture.cli(&["diff", "-i", &tip, "-t", &base])?;
    assert_range_meta(&reverse, &tip, &base)?;
    let reverse_rows = reverse
        .as_array()
        .ok_or("reverse range diff must emit a native record array")?;
    let restored = reverse_rows
        .iter()
        .find(|row| row["kind"] == "file" && row["path"] == "vanishing.txt")
        .ok_or("reverse range must include the restored text file")?;
    assert_eq!(restored["action"], "add");
    assert_eq!(restored["changed"]["content"], "departing content\n");
    let removed_binary = reverse_rows
        .iter()
        .find(|row| row["kind"] == "file" && row["path"] == "arrived.bin")
        .ok_or("reverse range must include the removed binary file")?;
    assert_eq!(removed_binary["action"], "delete");
    assert_eq!(removed_binary["orig"]["encoding"], "base64");
    assert_eq!(removed_binary["orig"]["content"], "AAECAP8=");

    let equal = fixture.cli(&["diff", "-i", &tip, "-t", &tip])?;
    assert_eq!(
        equal,
        json!([{
            "kind": "meta",
            "previewKind": "range",
            "base": tip,
            "tip": tip,
            "head": tip,
            "readOnly": true,
        }])
    );
    assert_eq!(fixture.snapshot()?, before);
    Ok(())
}

fn assert_diff_error(fixture: &Fixture, args: &[&str], diagnostic: &str) -> TestResult {
    let output = fixture.output(args)?;
    assert_eq!(
        output.status.code(),
        Some(1),
        "{args:?}: {}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let response: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(response["ok"], false);
    assert_eq!(response["command"], "diff");
    assert!(
        response["error"]
            .as_str()
            .is_some_and(|error| error.contains(diagnostic)),
        "{args:?}: {response}"
    );
    Ok(())
}

#[test]
fn committed_range_reports_invalid_inputs_without_mutation() -> TestResult {
    let fixture = Fixture::new()?;
    let base = fixture.head()?;
    let tip = fixture.commit("Commit pending fixture contents")?;
    let repository = Repository::open(&fixture.root)?;
    let blob = repository.blob(b"not a commit")?.to_string();
    let outside = fixture.base.join("home").to_string_lossy().into_owned();
    let before = fixture.snapshot()?;

    let invalid: Vec<(Vec<&str>, &str)> = vec![
        (vec!["diff", "-t", &tip], "requires -i"),
        (vec!["diff", "-i"], "requires a revision"),
        (vec!["diff", "-t"], "requires a revision"),
        (vec!["diff", "-i", ""], "requires a revision"),
        (vec!["diff", "-t", ""], "requires a revision"),
        (
            vec!["diff", "-i", &base, "-i", &tip, "-t", &tip],
            "usage: diff",
        ),
        (
            vec!["diff", "-i", &base, "-t", &tip, "-t", &base],
            "usage: diff",
        ),
        (
            vec!["diff", "-i", "missing-range-revision", "-t", &tip],
            "cannot resolve revision",
        ),
        (
            vec!["diff", "-i", &blob, "-t", &tip],
            "cannot resolve revision",
        ),
        (
            vec!["diff", "-i", &base, "-t", &tip, "-c", "named"],
            "cannot be combined",
        ),
        (
            vec!["diff", "-i", &base, "-t", &tip, "-s", "default"],
            "cannot be combined",
        ),
        (
            vec!["diff", "-i", &base, "-t", &tip, "-p", "capture.dpk"],
            "cannot be combined",
        ),
        (vec!["diff", "-i", &base, "-t", &tip, "-k"], "usage: diff"),
        (
            vec!["diff", "-i", &base, "-t", &tip, "docs"],
            "bare directory",
        ),
        (
            vec!["diff", "-i", &base, "-t", &tip, &outside],
            "must stay inside the repository",
        ),
    ];
    for (args, diagnostic) in invalid {
        assert_diff_error(&fixture, &args, diagnostic)?;
    }
    assert_eq!(fixture.snapshot()?, before);
    Ok(())
}

#[test]
fn native_diff_path_terminator_preserves_modes_and_state() -> TestResult {
    let committed = Fixture::new()?;
    let commit = committed.commit("Commit changed files")?;
    let repository = Repository::open(&committed.root)?;
    fs::write(
        committed.root.join("docs").join("CONFIG.md"),
        "staged config\n",
    )?;
    let mut index = repository.index()?;
    index.add_path(Path::new("docs/CONFIG.md"))?;
    index.write()?;
    fs::write(
        committed.root.join("docs").join("CONFIG.md"),
        "later worktree config\n",
    )?;
    let committed_before = committed.snapshot()?;
    let committed_config_before = fs::read(committed.root.join(".git").join("config"))?;

    let output = committed.output(&["diff", "-c", commit.as_str(), "--", "docs/CONFIG.md"])?;
    assert_eq!(
        output.status.code(),
        Some(0),
        "committed delimiter diff must succeed: {}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let response: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(response["ok"], true);
    let records = response
        .get("data")
        .ok_or("committed delimiter diff must include data")?;
    let assert_committed_selection = |records: &Value| -> TestResult {
        assert_range_files(
            records,
            &[("docs/CONFIG.md", "old config\n", "new config\n")],
        )?;
        let rows = records
            .as_array()
            .ok_or("committed delimiter diff must emit a native record array")?;
        let meta = rows
            .iter()
            .find(|row| row["kind"] == "meta")
            .ok_or("committed delimiter diff must include commit context")?;
        assert_eq!(meta["head"], commit);
        assert_eq!(meta["previewKind"], "commit");
        let file = rows
            .iter()
            .find(|row| row["kind"] == "file" && row["path"] == "docs/CONFIG.md")
            .ok_or("committed delimiter diff must include docs/CONFIG.md")?;
        assert_eq!(file["cl"], commit);
        assert_eq!(file["readOnly"], true);
        assert_eq!(file["source"]["origin"], "commit");
        assert_eq!(file["context"]["commit"], commit);
        assert_eq!(file["context"]["readOnly"], true);
        Ok(())
    };
    assert_committed_selection(records)?;
    for selector in [commit.as_str(), "HEAD"] {
        let records = committed.cli(&["diff", "-c", selector, "--", "docs/CONFIG.md"])?;
        assert_committed_selection(&records)?;
    }
    let records = committed.cli(&["diff", "-c", commit.as_str(), "--", "docs/..."])?;
    assert_committed_selection(&records)?;
    assert_eq!(committed.snapshot()?, committed_before);
    assert_eq!(
        fs::read(committed.root.join(".git").join("config"))?,
        committed_config_before
    );

    let pending = Fixture::new()?;
    let pending_before = pending.snapshot()?;
    let pending_config_before = fs::read(pending.root.join(".git").join("config"))?;

    let records = pending.cli(&["diff", "-c", "named", "--", "docs/CONFIG.md"])?;
    assert_range_files(
        &records,
        &[("docs/CONFIG.md", "old config\n", "new config\n")],
    )?;
    let rows = records.as_array().ok_or("diff must emit a record array")?;
    let files: Vec<_> = rows.iter().filter(|row| row["kind"] == "file").collect();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["cl"], "named");
    assert_eq!(files[0]["context"]["pendingCl"], "named");
    assert_eq!(files[0]["readOnly"], true);

    let records = pending.cli(&["diff", "--", "other.txt"])?;
    assert_range_files(&records, &[("other.txt", "old other\n", "new other\n")])?;
    let rows = records.as_array().ok_or("diff must emit a record array")?;
    let files: Vec<_> = rows.iter().filter(|row| row["kind"] == "file").collect();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["cl"], "default");

    let records = pending.cli(&["diff", "-c", "named", "--"])?;
    let named_files = [
        ("Cargo.lock", "old lock\n", "new lock\n"),
        ("docs/CONFIG.md", "old config\n", "new config\n"),
    ];
    assert_range_files(&records, &named_files)?;
    let rows = records.as_array().ok_or("diff must emit a record array")?;
    for file in rows.iter().filter(|row| row["kind"] == "file") {
        assert_eq!(file["cl"], "named");
        assert_eq!(file["context"]["pendingCl"], "named");
        assert_eq!(file["readOnly"], true);
    }

    let records = pending.cli(&["diff", "--"])?;
    assert_range_files(
        &records,
        &[
            ("Cargo.lock", "old lock\n", "new lock\n"),
            ("docs/CONFIG.md", "old config\n", "new config\n"),
            ("other.txt", "old other\n", "new other\n"),
        ],
    )?;
    let rows = records.as_array().ok_or("diff must emit a record array")?;
    for (path, owner) in [
        ("Cargo.lock", "named"),
        ("docs/CONFIG.md", "named"),
        ("other.txt", "default"),
    ] {
        let file = rows
            .iter()
            .find(|row| row["kind"] == "file" && row["path"] == path)
            .ok_or("diff must include each dirty file")?;
        assert_eq!(file["cl"], owner);
        assert_eq!(file["readOnly"], true);
    }
    assert_eq!(pending.snapshot()?, pending_before);
    assert_eq!(
        fs::read(pending.root.join(".git").join("config"))?,
        pending_config_before
    );

    fs::write(pending.root.join("-literal.txt"), "literal bytes\n")?;
    let literal_before = pending.snapshot()?;
    let literal_config_before = fs::read(pending.root.join(".git").join("config"))?;
    let assert_literal = |records: &Value| -> TestResult {
        let rows = records
            .as_array()
            .ok_or("literal path diff must emit a native record array")?;
        let files: Vec<_> = rows.iter().filter(|row| row["kind"] == "file").collect();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["path"], "-literal.txt");
        assert_eq!(files[0]["changed"]["content"], "literal bytes\n");
        assert_eq!(files[0]["cl"], "default");
        Ok(())
    };
    let records = pending.cli(&["diff", "-c", "default", "--", "-literal.txt"])?;
    assert_literal(&records)?;
    let records = pending.cli(&["diff", "--", "-literal.txt"])?;
    assert_literal(&records)?;
    assert_eq!(
        fs::read(pending.root.join("-literal.txt"))?,
        b"literal bytes\n"
    );
    assert_eq!(pending.snapshot()?, literal_before);
    assert_eq!(
        fs::read(pending.root.join(".git").join("config"))?,
        literal_config_before
    );
    Ok(())
}
