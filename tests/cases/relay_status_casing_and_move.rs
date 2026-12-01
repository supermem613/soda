use git2::{Repository, Signature};
use serde_json::{json, Value};
use soda_rs::{render_at, CliOutput, SUCCESS_EXIT_CODE};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

struct TestRepository {
    root: PathBuf,
    cleanup_complete: bool,
}

impl TestRepository {
    fn new(initial_files: &[(&str, &str)]) -> io::Result<Self> {
        let root =
            std::env::temp_dir().join(format!("soda-relay-status-casing-move-{}", Uuid::new_v4()));
        let fixture = Self {
            root,
            cleanup_complete: false,
        };
        fs::create_dir_all(&fixture.root)?;
        fixture.create_git_repository(initial_files)?;
        fixture.initialize_workspace()?;
        Ok(fixture)
    }

    fn create_git_repository(&self, initial_files: &[(&str, &str)]) -> io::Result<()> {
        for (relative, content) in initial_files {
            let full = self.root.join(relative);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(full, content)?;
        }

        let repository = Repository::init(&self.root).map_err(io::Error::other)?;
        let mut config = repository.config().map_err(io::Error::other)?;
        config
            .set_str("user.name", "Soda relay fixture")
            .map_err(io::Error::other)?;
        config
            .set_str("user.email", "relay-fixture@example.invalid")
            .map_err(io::Error::other)?;
        let mut index = repository.index().map_err(io::Error::other)?;
        for (relative, _) in initial_files {
            index
                .add_path(Path::new(relative))
                .map_err(io::Error::other)?;
        }
        index.write().map_err(io::Error::other)?;
        let tree_id = index.write_tree().map_err(io::Error::other)?;
        let tree = repository.find_tree(tree_id).map_err(io::Error::other)?;
        let signature = Signature::now("Soda relay fixture", "relay-fixture@example.invalid")
            .map_err(io::Error::other)?;
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "Create relay status fixture",
                &tree,
                &[],
            )
            .map_err(io::Error::other)?;
        Ok(())
    }

    fn initialize_workspace(&self) -> io::Result<()> {
        let initialized = render_at(&self.root, ["init"]);
        expect_success_json(&initialized, "init");

        let profile_dir = self.root.join(".sd").join("test-profile");
        fs::create_dir_all(&profile_dir)?;
        let config = json!({ "profileDir": profile_dir.to_string_lossy() });
        fs::write(
            self.root.join(".sd").join("config.json"),
            serde_json::to_vec(&config).map_err(io::Error::other)?,
        )?;

        let warm = render_at(&self.root, ["status"]);
        expect_success_json(&warm, "warm status");
        Ok(())
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn cleanup(mut self) -> io::Result<()> {
        remove_owned_root(&self.root)?;
        self.cleanup_complete = true;
        Ok(())
    }
}

fn remove_owned_root(root: &Path) -> io::Result<()> {
    match fs::remove_dir_all(root) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

impl Drop for TestRepository {
    fn drop(&mut self) {
        if !self.cleanup_complete {
            if let Err(error) = remove_owned_root(&self.root) {
                eprintln!(
                    "failed to clean up test repository {}: {error}",
                    self.root.display()
                );
            }
        }
    }
}

fn expect_success_json(output: &CliOutput, command: &str) -> Value {
    assert_eq!(
        output.exit_code, SUCCESS_EXIT_CODE,
        "{command} failed\nstdout:\n{}\nstderr:\n{}",
        output.stdout, output.stderr
    );
    let response: Value = serde_json::from_str(&output.stdout).unwrap_or_else(|error| {
        panic!("{command} emitted invalid JSON: {error}\n{}", output.stdout)
    });
    assert_eq!(
        response["ok"],
        Value::Bool(true),
        "{command} did not emit a successful CLI envelope: {}",
        output.stdout
    );
    response
}

fn response_data(response: &Value) -> &Value {
    response
        .get("data")
        .expect("successful CLI envelope must contain data")
}

fn status_file_records(value: &Value) -> Vec<&Value> {
    value
        .get("files")
        .and_then(Value::as_array)
        .expect("status data must contain a files array")
        .iter()
        .collect()
}

fn opened_file_records(value: &Value) -> Vec<&Value> {
    let changelists = value
        .get("changelists")
        .and_then(Value::as_array)
        .expect("opened data must contain a changelists array");
    changelists
        .iter()
        .flat_map(|changelist| {
            changelist
                .get("files")
                .and_then(Value::as_array)
                .expect("opened changelist must contain a files array")
                .iter()
        })
        .collect()
}

fn assert_unique_mixed_case_path(records: &[&Value], expected: &str) {
    let exact_matches = records
        .iter()
        .filter(|record| record["path"].as_str() == Some(expected))
        .count();
    assert_eq!(
        exact_matches, 1,
        "expected exactly one exact-path record for {expected}, observed records: {records:?}"
    );

    let expected_folded = expected.to_lowercase();
    let folded_matches = records
        .iter()
        .filter(|record| {
            record["path"]
                .as_str()
                .is_some_and(|path| path.to_lowercase() == expected_folded)
        })
        .count();
    assert_eq!(
        folded_matches, 1,
        "expected no case-folded duplicate entries for {expected}, observed records: {records:?}"
    );
}

#[test]
fn opened_and_assign_preserve_mixed_case_paths_without_duplicates() {
    let fixture = TestRepository::new(&[
        ("SKILL.md", "# Skill\n\nBase skill content.\n"),
        ("Nested/Guide.MD", "# Guide\n\nBase guide content.\n"),
    ])
    .expect("create mixed-case fixture");

    fs::write(
        fixture.root().join("SKILL.md"),
        "# Skill\n\nModified skill content.\n",
    )
    .expect("modify mixed-case skill");
    fs::write(
        fixture.root().join("NewDoc.MD"),
        "# New document\n\nNew document content.\n",
    )
    .expect("create mixed-case document");

    let skill_assign = render_at(fixture.root(), ["assign", "-c", "docs", "SKILL.md"]);
    expect_success_json(&skill_assign, "assign SKILL.md");
    let new_doc_assign = render_at(fixture.root(), ["assign", "-c", "docs", "NewDoc.MD"]);
    expect_success_json(&new_doc_assign, "assign NewDoc.MD");

    let status_output = render_at(fixture.root(), ["status"]);
    let status = expect_success_json(&status_output, "mixed-case status");
    let status_records = status_file_records(response_data(&status));
    assert_unique_mixed_case_path(&status_records, "SKILL.md");
    assert_unique_mixed_case_path(&status_records, "NewDoc.MD");

    let opened_output = render_at(fixture.root(), ["opened"]);
    let opened = expect_success_json(&opened_output, "mixed-case opened");
    let opened_records = opened_file_records(response_data(&opened));
    assert_unique_mixed_case_path(&opened_records, "SKILL.md");
    assert_unique_mixed_case_path(&opened_records, "NewDoc.MD");

    fixture.cleanup().expect("clean up mixed-case fixture");
}

#[test]
fn status_opened_and_assign_expose_and_pair_auto_detected_move_source() {
    let original = (1..=12)
        .map(|line| format!("{} Design system line {line}\n", "#"))
        .collect::<String>();
    let fixture = TestRepository::new(&[("design-system.md", &original)])
        .expect("create auto-detected move fixture");

    fs::remove_file(fixture.root().join("design-system.md"))
        .expect("remove original design document");
    fs::create_dir_all(fixture.root().join("design")).expect("create moved design directory");
    fs::write(
        fixture.root().join("design").join("system.md"),
        original.as_bytes(),
    )
    .expect("create exact-bytes moved design document");

    let status_output = render_at(fixture.root(), ["status"]);
    let status = expect_success_json(&status_output, "auto-detected move status");
    let status_records = status_file_records(response_data(&status));
    let status_moves: Vec<&Value> = status_records
        .iter()
        .copied()
        .filter(|record| record["path"].as_str() == Some("design/system.md"))
        .collect();
    assert_eq!(
        status_moves.len(),
        1,
        "expected exactly one status move record for design/system.md, observed {status_records:?}"
    );
    assert_eq!(status_moves[0]["action"], "move");
    assert_eq!(status_moves[0]["oldPath"], "design-system.md");

    let opened_output = render_at(fixture.root(), ["opened"]);
    let opened = expect_success_json(&opened_output, "auto-detected move opened");
    let opened_records = opened_file_records(response_data(&opened));
    let opened_moves: Vec<&Value> = opened_records
        .iter()
        .copied()
        .filter(|record| record["path"].as_str() == Some("design/system.md"))
        .collect();
    assert_eq!(
        opened_moves.len(),
        1,
        "expected exactly one opened move record for design/system.md, observed {opened_records:?}"
    );
    assert_eq!(opened_moves[0]["action"], "move");
    assert_eq!(opened_moves[0]["oldPath"], "design-system.md");

    let assign_output = render_at(
        fixture.root(),
        ["assign", "-c", "rotunda", "design/system.md"],
    );
    expect_success_json(&assign_output, "assign auto-detected move");

    let submit_output = render_at(
        fixture.root(),
        ["submit", "-c", "rotunda", "-d", "Move design system doc"],
    );
    expect_success_json(&submit_output, "submit auto-detected move");

    let status_after_output = render_at(fixture.root(), ["status"]);
    let status_after = expect_success_json(&status_after_output, "post-submit status");
    let status_after_records = status_file_records(response_data(&status_after));
    assert_eq!(
        status_after_records.len(),
        0,
        "expected a clean default status after submit, observed {status_after_records:?}"
    );

    fixture
        .cleanup()
        .expect("clean up auto-detected move fixture");
}
