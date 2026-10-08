use git2::{Repository, Signature};
use serde_json::{json, Value};
use soda_rs::{render_at, CliOutput, SUCCESS_EXIT_CODE};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const OLD_DOTFILE: &str = "{\"fixture\":1}\n";
const NEW_DOTFILE: &str = "{\"fixture\":2}\n";
const OLD_OWNED: &str = "ordinary owned fixture v1\n";
const NEW_OWNED: &str = "ordinary owned fixture v2\n";

struct TestRepository {
    root: PathBuf,
    cleanup_complete: bool,
}

impl TestRepository {
    fn new() -> io::Result<Self> {
        let root = std::env::temp_dir().join(format!("soda-relay-auto-diff-{}", Uuid::new_v4()));
        let fixture = Self {
            root,
            cleanup_complete: false,
        };
        fs::create_dir_all(&fixture.root)?;
        fixture.create_git_repository()?;
        fixture.initialize_workspace()?;
        Ok(fixture)
    }

    fn create_git_repository(&self) -> io::Result<()> {
        fs::write(self.root.join(".fallowrc.json"), OLD_DOTFILE)?;
        fs::write(self.root.join("owned.txt"), OLD_OWNED)?;

        let repository = Repository::init(&self.root).map_err(io::Error::other)?;
        let mut index = repository.index().map_err(io::Error::other)?;
        index
            .add_path(Path::new(".fallowrc.json"))
            .map_err(io::Error::other)?;
        index
            .add_path(Path::new("owned.txt"))
            .map_err(io::Error::other)?;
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
                "Create relay diff fixture",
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

#[derive(Debug, Eq, PartialEq)]
struct AutoSnapshot {
    product: Vec<u8>,
    head: Vec<u8>,
    branch_reference: Vec<u8>,
    index: Vec<u8>,
    pending_ownership: Option<Vec<u8>>,
}

fn optional_file_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn auto_snapshot(root: &Path) -> io::Result<AutoSnapshot> {
    let repository = Repository::open(root).map_err(io::Error::other)?;
    let head_reference = repository.head().map_err(io::Error::other)?;
    let branch_name = head_reference.name().map_err(io::Error::other)?;
    let git_dir = repository.path();
    Ok(AutoSnapshot {
        product: fs::read(root.join(".fallowrc.json"))?,
        head: fs::read(git_dir.join("HEAD"))?,
        branch_reference: fs::read(git_dir.join(branch_name))?,
        index: fs::read(git_dir.join("index"))?,
        pending_ownership: optional_file_bytes(&root.join(".sd/worktrees/main/pending.json"))?,
    })
}

fn expect_success_json(output: &CliOutput, command: &str) -> Value {
    assert_eq!(
        output.exit_code, SUCCESS_EXIT_CODE,
        "{command} setup failed\nstdout:\n{}\nstderr:\n{}",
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

fn unique_path_record<'a>(value: &'a Value, path: &str) -> &'a Value {
    fn collect<'a>(value: &'a Value, path: &str, matches: &mut Vec<&'a Value>) {
        match value {
            Value::Object(object) => {
                if object.get("path").and_then(Value::as_str) == Some(path) {
                    matches.push(value);
                    return;
                }
                for nested in object.values() {
                    collect(nested, path, matches);
                }
            }
            Value::Array(values) => {
                for nested in values {
                    collect(nested, path, matches);
                }
            }
            _ => {}
        }
    }

    let mut matches = Vec::new();
    collect(value, path, &mut matches);
    assert_eq!(
        matches.len(),
        1,
        "expected exactly one record for {path}, found {} in {value}",
        matches.len()
    );
    matches[0]
}

fn unique_diff_file_record<'a>(value: &'a Value, path: &str) -> &'a Value {
    let records = value.as_array().expect("diff data must be an array");
    let matches: Vec<&Value> = records
        .iter()
        .filter(|record| record["kind"] == "file" && record["path"] == path)
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "expected exactly one diff file record for {path}, found {} in {value}",
        matches.len()
    );
    matches[0]
}

fn chunk_records_for_path<'a>(value: &'a Value, path: &str) -> Vec<&'a Value> {
    value
        .as_array()
        .expect("selected diff data must be an array")
        .iter()
        .filter(|record| record["kind"] == "chunk" && record["path"] == path)
        .collect()
}

#[test]
fn selects_automatic_default_dotfile_from_status() {
    let fixture = TestRepository::new().expect("create automatic-selection fixture");
    fs::write(fixture.root().join(".fallowrc.json"), NEW_DOTFILE)
        .expect("edit tracked default dotfile");

    let status_output = render_at(fixture.root(), ["status"]);
    let status = expect_success_json(&status_output, "automatic status");
    let status_file = unique_path_record(&response_data(&status)["files"], ".fallowrc.json");
    assert_eq!(status_file["path"], ".fallowrc.json");
    assert_eq!(status_file["cl"], "default");
    assert_eq!(status_file["action"], "edit");
    assert_eq!(status_file["auto"], true);

    let before = auto_snapshot(fixture.root()).expect("snapshot automatic diff preservation state");
    let diff_output = render_at(fixture.root(), ["diff", ".fallowrc.json"]);
    let after = auto_snapshot(fixture.root()).expect("snapshot after automatic selected diff");
    assert_eq!(
        diff_output.exit_code, SUCCESS_EXIT_CODE,
        "AUTO_DIFF_CONTRACT: automatic status-visible dotfile must be selectable by read-only diff; \
         expected diagnostic if refused: no opened files match .fallowrc.json\nstdout:\n{}\nstderr:\n{}",
        diff_output.stdout, diff_output.stderr
    );
    assert_eq!(
        after, before,
        "selected automatic diff changed product bytes, HEAD/ref/index, or pending ownership"
    );

    let response = expect_success_json(&diff_output, "automatic selected diff");
    let record = unique_diff_file_record(response_data(&response), ".fallowrc.json");
    assert_eq!(record["path"], ".fallowrc.json");
    assert_eq!(record["cl"], "default");
    assert_eq!(record["action"], "edit");
    assert_eq!(record["readOnly"], true);
    assert_eq!(record["oldContent"], OLD_DOTFILE);
    assert_eq!(record["newContent"], NEW_DOTFILE);
    let patch = record["diff"]
        .as_str()
        .expect("automatic selected diff must include a unified hunk");
    assert!(!patch.trim().is_empty());
    assert!(patch.contains("+{\"fixture\":2}"));
    fixture
        .cleanup()
        .expect("clean up automatic-selection fixture");
}

#[test]
fn plain_diff_reports_the_explicit_named_owner() {
    let fixture = TestRepository::new().expect("create named-owner fixture");
    fs::write(fixture.root().join("owned.txt"), NEW_OWNED).expect("edit explicitly owned file");

    let assign_output = render_at(fixture.root(), ["assign", "-c", "preserved", "owned.txt"]);
    expect_success_json(&assign_output, "assign named owner");
    let status_output = render_at(fixture.root(), ["status"]);
    let status = expect_success_json(&status_output, "named-owner status");
    let status_file = unique_path_record(&response_data(&status)["files"], "owned.txt");
    assert_eq!(status_file["path"], "owned.txt");
    assert_eq!(status_file["cl"], "preserved");

    let plain_output = render_at(fixture.root(), ["diff"]);
    let plain_response = expect_success_json(&plain_output, "plain diff");
    let plain_record = unique_diff_file_record(response_data(&plain_response), "owned.txt");
    assert_eq!(
        plain_record["cl"], "preserved",
        "NAMED_DIFF_OWNER_CONTRACT: expected cl=preserved for owned.txt, observed {:?}\n\
         stdout:\n{}\nstderr:\n{}",
        plain_record["cl"], plain_output.stdout, plain_output.stderr
    );
    assert_eq!(plain_record["path"], "owned.txt");
    assert_eq!(plain_record["oldContent"], OLD_OWNED);
    assert_eq!(plain_record["newContent"], NEW_OWNED);

    let selected_output = render_at(fixture.root(), ["diff", "owned.txt"]);
    let selected_response = expect_success_json(&selected_output, "selected named-owner diff");
    let selected_record = unique_diff_file_record(response_data(&selected_response), "owned.txt");
    assert_eq!(selected_record["path"], "owned.txt");
    assert_eq!(selected_record["readOnly"], false);
    assert_eq!(selected_record["oldContent"], OLD_OWNED);
    assert_eq!(selected_record["newContent"], NEW_OWNED);
    let owner_chunks = chunk_records_for_path(response_data(&selected_response), "owned.txt");
    assert!(
        !owner_chunks.is_empty(),
        "selected diff must include owned.txt chunk ownership rows"
    );
    for chunk in owner_chunks {
        assert_eq!(chunk["cl"], "preserved");
    }

    let opened_output = render_at(fixture.root(), ["opened"]);
    let opened_response = expect_success_json(&opened_output, "opened named-owner output");
    let opened_record = unique_path_record(response_data(&opened_response), "owned.txt");
    assert_eq!(opened_record["cl"], "preserved");
    assert_eq!(opened_record["path"], "owned.txt");
    fixture.cleanup().expect("clean up named-owner fixture");
}
