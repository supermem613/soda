use git2::{IndexAddOption, Repository, RepositoryInitOptions, Signature};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

struct Fixture {
    base: PathBuf,
    root: PathBuf,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        let base = std::env::temp_dir().join(format!("Soda-Diff-Compact-{}", Uuid::new_v4()));
        let root = base.join("repo");
        let home = base.join("home");
        fs::create_dir_all(&root)?;
        fs::create_dir_all(&home)?;
        fs::write(home.join("gitconfig"), "")?;
        fs::write(root.join("text.txt"), "old\nmiddle\nold tail\n")?;
        fs::write(root.join("rename.txt"), "rename me\n")?;
        fs::write(root.join("binary.bin"), [b'A', 0, b'B'])?;
        fs::write(root.join("other.txt"), "other base\n")?;
        fs::write(root.join("-v"), "literal base\n")?;

        let repository =
            Repository::init_opts(&root, RepositoryInitOptions::new().initial_head("main"))?;
        let mut config = repository.config()?;
        config.set_str("user.name", "Soda compact diff fixture")?;
        config.set_str("user.email", "compact-diff@example.invalid")?;
        config.set_bool("core.autocrlf", false)?;

        let fixture = Self { base, root };
        fixture.commit("Seed compact diff fixture")?;
        fixture.cli(&["init"])?;
        Ok(fixture)
    }

    fn commit(&self, message: &str) -> TestResult<String> {
        let repository = Repository::open(&self.root)?;
        let mut index = repository.index()?;
        index.add_all(
            ["text.txt", "rename.txt", "binary.bin", "other.txt", "-v"],
            IndexAddOption::DEFAULT,
            None,
        )?;
        index.write()?;
        let tree = repository.find_tree(index.write_tree()?)?;
        let signature =
            Signature::now("Soda compact diff fixture", "compact-diff@example.invalid")?;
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

    fn output(&self, args: &[&str]) -> Output {
        crate::support::native_cli::run_in_process_output(&self.root, &self.base.join("home"), args)
    }

    fn cli(&self, args: &[&str]) -> TestResult<Value> {
        let output = self.output(args);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let envelope: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(envelope["ok"], true);
        Ok(envelope["data"].clone())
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

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.base) {
            eprintln!(
                "failed to remove compact diff fixture {}: {error}",
                self.base.display()
            );
        }
    }
}

fn rows(records: &Value) -> TestResult<&Vec<Value>> {
    records
        .as_array()
        .ok_or_else(|| "diff data must be a record array".into())
}

fn file_rows(records: &Value) -> TestResult<Vec<&Value>> {
    Ok(rows(records)?
        .iter()
        .filter(|row| row["kind"] == "file")
        .collect())
}

fn exact_keys(record: &Value, expected: &[&str]) -> TestResult {
    let object = record
        .as_object()
        .ok_or("diff file record must be a JSON object")?;
    let actual: BTreeSet<_> = object.keys().map(String::as_str).collect();
    let expected: BTreeSet<_> = expected.iter().copied().collect();
    assert_eq!(actual, expected);
    Ok(())
}

fn assert_stat_record(record: &Value, dpk: bool) -> TestResult {
    let keys = if dpk {
        vec![
            "kind",
            "path",
            "action",
            "oldPath",
            "newPath",
            "type",
            "additions",
            "deletions",
        ]
    } else {
        vec![
            "kind",
            "path",
            "action",
            "oldPath",
            "newPath",
            "type",
            "additions",
            "deletions",
            "cl",
        ]
    };
    exact_keys(record, &keys)
}

fn assert_patch_record(record: &Value, dpk: bool) -> TestResult {
    let keys = if dpk {
        vec![
            "kind",
            "path",
            "action",
            "oldPath",
            "newPath",
            "type",
            "additions",
            "deletions",
            "format",
            "diff",
        ]
    } else {
        vec![
            "kind",
            "path",
            "action",
            "oldPath",
            "newPath",
            "type",
            "additions",
            "deletions",
            "cl",
            "format",
            "diff",
        ]
    };
    exact_keys(record, &keys)
}

fn assert_auxiliary_records_preserved(full: &Value, projected: &Value) -> TestResult {
    for kind in ["meta", "chunk"] {
        let full_records: Vec<_> = rows(full)?
            .iter()
            .filter(|row| row["kind"] == kind)
            .collect();
        for record in full_records {
            assert!(
                rows(projected)?.iter().any(|candidate| candidate == record),
                "{kind} record must be preserved by compact projection"
            );
        }
    }
    Ok(())
}

fn diagnostic(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn diff_compact_projection_full_and_default_are_identical() -> TestResult {
    let fixture = Fixture::new()?;
    fs::write(fixture.root.join("text.txt"), "old\nmiddle\nnew tail\n")?;
    fs::write(fixture.root.join("binary.bin"), [b'A', 0, b'C'])?;
    fixture.cli(&["change", "named"])?;
    fixture.cli(&["assign", "-c", "named", "text.txt", "binary.bin"])?;
    fixture.cli(&["chunk", "-c", "named", "text.txt:3-3"])?;

    let default_output = fixture.output(&["diff"]);
    assert_eq!(default_output.status.code(), Some(0));
    let default: Value = serde_json::from_slice(&default_output.stdout)?;
    let default = default["data"].clone();

    let full_output = fixture.output(&["diff", "-v", "full"]);
    assert_eq!(
        full_output.status.code(),
        Some(0),
        "{}",
        diagnostic(&full_output)
    );
    let full: Value = serde_json::from_slice(&full_output.stdout)?;
    let full = full["data"].clone();

    let mut full_files: Vec<_> = file_rows(&full)?.into_iter().cloned().collect();
    let mut default_files: Vec<_> = file_rows(&default)?.into_iter().cloned().collect();
    for file in full_files.iter_mut().chain(default_files.iter_mut()) {
        let produced_at = file
            .pointer("/source/producedAt")
            .and_then(Value::as_str)
            .ok_or("diff file source.producedAt must be a string")?;
        assert!(
            !produced_at.is_empty(),
            "diff file source.producedAt must be non-empty"
        );
        let produced_at = file
            .pointer_mut("/source/producedAt")
            .ok_or("diff file source.producedAt must exist")?;
        *produced_at = Value::String("<TS>".to_string());
    }
    assert_eq!(full_files, default_files);
    for file in file_rows(&full)? {
        let object = file
            .as_object()
            .ok_or("full diff file record must be an object")?;
        for key in [
            "oldContent",
            "newContent",
            "orig",
            "changed",
            "context",
            "source",
            "diff",
        ] {
            assert!(object.contains_key(key), "full record omitted {key}");
        }
    }
    Ok(())
}

#[test]
fn diff_compact_projection_stat_across_source_modes() -> TestResult {
    let fixture = Fixture::new()?;
    let base = fixture.head()?;
    fs::write(fixture.root.join("text.txt"), "old\nmiddle\nnew tail\n")?;
    fs::write(fixture.root.join("binary.bin"), [b'A', 0, b'C'])?;
    fixture.cli(&["change", "named"])?;
    fixture.cli(&["assign", "-c", "named", "text.txt", "binary.bin"])?;
    fixture.cli(&["chunk", "-c", "named", "text.txt:3-3"])?;
    let package = fixture.base.join("compact.dpk");
    let package_name = package.to_string_lossy().into_owned();
    fixture.cli(&["pack", "named", "-o", &package_name])?;
    let tip = fixture.commit("Tip compact diff fixture")?;

    fs::write(
        fixture.root.join("text.txt"),
        "worktree\nmiddle\nworktree tail\n",
    )?;
    fs::write(fixture.root.join("binary.bin"), [b'A', 0, b'D'])?;
    fixture.cli(&["chunk", "-c", "named", "text.txt:3-3"])?;

    let before = fixture.snapshot()?;
    let modes: Vec<(Vec<&str>, bool)> = vec![
        (vec!["diff", "-v", "stat"], false),
        (vec!["diff", "-v", "stat", "text.txt"], false),
        (vec!["diff", "-c", "named", "-v", "stat"], false),
        (vec!["diff", "-c", &tip, "-v", "stat"], false),
        (vec!["diff", "-i", &base, "-t", &tip, "-v", "stat"], false),
        (vec!["diff", "-p", &package_name, "-v", "stat"], true),
    ];

    for (args, dpk) in modes {
        let stat_output = fixture.output(&args);
        assert_eq!(
            stat_output.status.code(),
            Some(0),
            "{args:?}: {}",
            diagnostic(&stat_output)
        );
        let stat: Value = serde_json::from_slice(&stat_output.stdout)?;
        let stat = stat["data"].clone();
        for file in file_rows(&stat)? {
            assert_stat_record(file, dpk)?;
        }

        let mut full_args = args.clone();
        if let Some(value) = full_args.iter_mut().find(|value| **value == "stat") {
            *value = "full";
        }
        let full_output = fixture.output(&full_args);
        assert_eq!(
            full_output.status.code(),
            Some(0),
            "{full_args:?}: {}",
            diagnostic(&full_output)
        );
        let full: Value = serde_json::from_slice(&full_output.stdout)?;
        let full = full["data"].clone();
        assert!(
            stat_output.stdout.len() < full_output.stdout.len(),
            "{args:?}: stat output must be smaller than full output"
        );
        assert_auxiliary_records_preserved(&full, &stat)?;
    }

    let pending = fixture.output(&["diff", "-v", "stat", "text.txt"]);
    assert_eq!(pending.status.code(), Some(0));
    let pending: Value = serde_json::from_slice(&pending.stdout)?;
    let pending = pending["data"].clone();
    let text = file_rows(&pending)?
        .into_iter()
        .find(|file| file["path"] == "text.txt")
        .ok_or("pending path stat must include text.txt")?;
    assert_eq!(text["cl"], "named");
    let chunks: Vec<_> = rows(&pending)?
        .iter()
        .filter(|row| row["kind"] == "chunk")
        .collect();
    assert!(
        chunks.iter().any(|chunk| chunk["cl"] == "named"),
        "pending path stat must preserve the named chunk record"
    );

    let dpk_output = fixture.output(&["diff", "-v", "stat", "-p", &package_name]);
    assert_eq!(
        dpk_output.status.code(),
        Some(0),
        "{}",
        diagnostic(&dpk_output)
    );
    let dpk: Value = serde_json::from_slice(&dpk_output.stdout)?;
    let dpk = dpk["data"].clone();
    for file in file_rows(&dpk)? {
        assert_stat_record(file, true)?;
        assert!(file.get("cl").is_none(), "DPK file record must omit cl");
    }

    assert_eq!(fixture.snapshot()?, before);
    Ok(())
}

#[test]
fn diff_compact_projection_patch_across_source_modes() -> TestResult {
    let fixture = Fixture::new()?;
    let base = fixture.head()?;
    fs::write(fixture.root.join("text.txt"), "old\nmiddle\nnew tail\n")?;
    fixture.cli(&["change", "named"])?;
    fixture.cli(&["assign", "-c", "named", "text.txt"])?;
    fixture.cli(&["chunk", "-c", "named", "text.txt:3-3"])?;
    let package = fixture.base.join("compact-patch.dpk");
    let package_name = package.to_string_lossy().into_owned();
    fixture.cli(&["pack", "named", "-o", &package_name])?;
    let tip = fixture.commit("Tip patch compact diff fixture")?;
    fs::write(
        fixture.root.join("text.txt"),
        "worktree\nmiddle\nworktree tail\n",
    )?;

    let modes: Vec<(Vec<&str>, bool)> = vec![
        (vec!["diff", "-v", "patch"], false),
        (vec!["diff", "-v", "patch", "text.txt"], false),
        (vec!["diff", "-c", "named", "-v", "patch"], false),
        (vec!["diff", "-c", &tip, "-v", "patch"], false),
        (vec!["diff", "-i", &base, "-t", &tip, "-v", "patch"], false),
        (vec!["diff", "-p", &package_name, "-v", "patch"], true),
    ];

    for (args, dpk) in modes {
        let output = fixture.output(&args);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}",
            diagnostic(&output)
        );
        let response: Value = serde_json::from_slice(&output.stdout)?;
        let records = response["data"].clone();
        for file in file_rows(&records)? {
            assert_patch_record(file, dpk)?;
            let diff = file["diff"]
                .as_str()
                .ok_or("patch file record must include unified diff text")?;
            if file["type"] == "text" {
                assert!(diff.contains("@@"), "text patch must contain a hunk");
            }
            assert!(file["format"].is_string());
            for omitted in [
                "oldContent",
                "newContent",
                "orig",
                "changed",
                "context",
                "source",
                "ocd",
                "depotSpec",
                "baseRev",
                "mappedSpec",
                "readOnly",
                "passthrough",
            ] {
                assert!(
                    file.get(omitted).is_none(),
                    "patch record must omit {omitted}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn diff_compact_projection_stat_omits_forbidden_fields() -> TestResult {
    let fixture = Fixture::new()?;
    fs::write(fixture.root.join("text.txt"), "old\nmiddle\nnew tail\n")?;
    fixture.cli(&["change", "named"])?;
    fixture.cli(&["assign", "-c", "named", "text.txt"])?;
    let output = fixture.output(&["diff", "-v", "stat"]);
    assert_eq!(output.status.code(), Some(0));
    let response: Value = serde_json::from_slice(&output.stdout)?;
    let records = response["data"].clone();
    for file in file_rows(&records)? {
        assert_stat_record(file, false)?;
        for omitted in [
            "diff",
            "format",
            "oldContent",
            "newContent",
            "orig",
            "changed",
            "context",
            "source",
            "ocd",
            "depotSpec",
            "baseRev",
            "mappedSpec",
            "readOnly",
            "passthrough",
        ] {
            assert!(
                file.get(omitted).is_none(),
                "stat record must omit {omitted}"
            );
        }
    }
    Ok(())
}

#[test]
fn diff_compact_projection_edges_binary_rename_and_read_only() -> TestResult {
    let binary_fixture = Fixture::new()?;
    fs::write(
        binary_fixture.root.join("binary.bin"),
        [b'A', 0, b'C', b'N', b'U', b'L'],
    )?;
    binary_fixture.cli(&["change", "named"])?;
    binary_fixture.cli(&["assign", "-c", "named", "binary.bin"])?;
    let binary_output = binary_fixture.output(&["diff", "-c", "named", "-v", "stat"]);
    assert_eq!(binary_output.status.code(), Some(0));
    let binary: Value = serde_json::from_slice(&binary_output.stdout)?;
    let binary = binary["data"].clone();
    let record = file_rows(&binary)?
        .into_iter()
        .find(|file| file["path"] == "binary.bin")
        .ok_or("binary diff must include binary.bin")?;
    assert_eq!(record["type"], "binary");

    let rename_fixture = Fixture::new()?;
    rename_fixture.cli(&["change", "named"])?;
    rename_fixture.cli(&["move", "-c", "named", "rename.txt", "renamed.txt"])?;
    let rename_output = rename_fixture.output(&["diff", "-c", "named", "-v", "stat"]);
    assert_eq!(rename_output.status.code(), Some(0));
    let rename: Value = serde_json::from_slice(&rename_output.stdout)?;
    let rename = rename["data"].clone();
    let record = file_rows(&rename)?
        .into_iter()
        .find(|file| file["path"] == "renamed.txt")
        .ok_or("rename diff must include renamed.txt")?;
    assert_eq!(record["action"], "move");
    assert_eq!(record["oldPath"], "rename.txt");
    assert_eq!(record["newPath"], "renamed.txt");

    let readonly_fixture = Fixture::new()?;
    fs::write(
        readonly_fixture.root.join("text.txt"),
        "old\nmiddle\nread only tail\n",
    )?;
    readonly_fixture.cli(&["change", "named"])?;
    readonly_fixture.cli(&["assign", "-c", "named", "text.txt"])?;
    let before = readonly_fixture.snapshot()?;
    let stat = readonly_fixture.output(&["diff", "-v", "stat"]);
    assert_eq!(stat.status.code(), Some(0));
    let patch = readonly_fixture.output(&["diff", "-v", "patch"]);
    assert_eq!(patch.status.code(), Some(0));
    assert_eq!(readonly_fixture.snapshot()?, before);
    Ok(())
}

#[test]
fn diff_compact_projection_argument_and_literal_edge_cases() -> TestResult {
    let fixture = Fixture::new()?;
    fs::write(fixture.root.join("-v"), "literal changed\n")?;

    for args in [
        vec!["diff", "-v"],
        vec!["diff", "-v", "--", "other.txt"],
        vec!["diff", "-v", "raw"],
        vec!["diff", "-v", ""],
        vec!["diff", "-v", "stat", "-v", "patch"],
        vec!["diff", "-v", "stat", "-v", "stat"],
        vec!["diff", "-c", "-v"],
    ] {
        let output = fixture.output(&args);
        assert_ne!(
            output.status.code(),
            Some(0),
            "{args:?} must be rejected: {}",
            diagnostic(&output)
        );
    }

    let literal = fixture.output(&["diff", "--", "-v"]);
    assert_eq!(literal.status.code(), Some(0), "{}", diagnostic(&literal));
    let literal: Value = serde_json::from_slice(&literal.stdout)?;
    let literal = literal["data"].clone();
    assert!(
        file_rows(&literal)?.iter().any(|file| file["path"] == "-v"),
        "-- -v must select the literal filename"
    );
    Ok(())
}

#[test]
fn diff_pending_path_preserves_unassigned_default_chunk_ownership() -> TestResult {
    let fixture = Fixture::new()?;
    fs::write(
        fixture.root.join("text.txt"),
        "changed first\nmiddle\nchanged tail\n",
    )?;
    fixture.cli(&["status"])?;
    fixture.cli(&["change", "named"])?;
    fixture.cli(&["chunk", "-c", "named", "text.txt:3-3"])?;

    for args in [
        vec!["diff", "text.txt"],
        vec!["diff", "-v", "full", "text.txt"],
        vec!["diff", "-v", "stat", "text.txt"],
    ] {
        let output = fixture.output(&args);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}",
            diagnostic(&output)
        );
        let response: Value = serde_json::from_slice(&output.stdout)?;
        let data = response["data"].clone();
        let chunks: Vec<_> = rows(&data)?
            .iter()
            .filter(|row| row["kind"] == "chunk")
            .collect();
        assert_eq!(
            chunks.len(),
            2,
            "{args:?}: pending path diff must contain two chunk records"
        );

        let mut owners: Vec<_> = chunks
            .iter()
            .filter_map(|chunk| chunk["cl"].as_str())
            .collect();
        owners.sort_unstable();
        assert_eq!(
            owners,
            vec!["default", "named"],
            "{args:?}: unassigned default chunk must preserve cl=default"
        );
    }

    Ok(())
}
