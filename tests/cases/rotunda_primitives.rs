use git2::{Repository, RepositoryInitOptions, Signature};
use serde_json::Value;
use soda_rs::{render_at, CliOutput, SUCCESS_EXIT_CODE};
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use uuid::Uuid;

struct RotundaFixture {
    root: PathBuf,
    cleanup_complete: bool,
}

impl RotundaFixture {
    fn new(initial_files: &[(&str, &str)]) -> io::Result<Self> {
        let root = std::env::temp_dir().join(format!("soda-rotunda-primitives-{}", Uuid::new_v4()));
        fs::create_dir_all(&root)?;

        let fixture = Self {
            root,
            cleanup_complete: false,
        };
        fixture.create_repository(initial_files)?;
        fixture.initialize_workspace()?;
        Ok(fixture)
    }

    fn create_repository(&self, initial_files: &[(&str, &str)]) -> io::Result<()> {
        for (relative, content) in initial_files {
            let full = self.root.join(relative);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(full, content)?;
        }

        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = Repository::init_opts(&self.root, &options).map_err(io::Error::other)?;
        {
            let mut config = repository.config().map_err(io::Error::other)?;
            config
                .set_str("user.name", "Soda Rotunda Test")
                .map_err(io::Error::other)?;
            config
                .set_str("user.email", "rotunda-test@example.invalid")
                .map_err(io::Error::other)?;
            config
                .set_bool("core.autocrlf", false)
                .map_err(io::Error::other)?;
        }

        let mut index = repository.index().map_err(io::Error::other)?;
        for (relative, _) in initial_files {
            index
                .add_path(Path::new(relative))
                .map_err(io::Error::other)?;
        }
        index.write().map_err(io::Error::other)?;
        let tree_id = index.write_tree().map_err(io::Error::other)?;
        let tree = repository.find_tree(tree_id).map_err(io::Error::other)?;
        let signature = Signature::now("Soda Rotunda Test", "rotunda-test@example.invalid")
            .map_err(io::Error::other)?;
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "initial rotunda fixture",
                &tree,
                &[],
            )
            .map_err(io::Error::other)?;
        Ok(())
    }

    fn initialize_workspace(&self) -> io::Result<()> {
        let initialized = render_at(&self.root, ["init"]);
        let _ = expect_success_json(&initialized, "init")?;

        let profile_dir = self.root.join(".sd").join("test-profile");
        fs::create_dir_all(&profile_dir)?;
        let config = serde_json::json!({
            "profileDir": profile_dir.to_string_lossy()
        });
        fs::write(
            self.root.join(".sd").join("config.json"),
            serde_json::to_vec(&config).map_err(io::Error::other)?,
        )?;

        let warm = render_at(&self.root, ["status"]);
        let _ = expect_success_json(&warm, "warm status")?;
        Ok(())
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn write(&self, relative: &str, content: &str) -> io::Result<()> {
        let full = self.root.join(relative);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(full, content)
    }
}

impl Drop for RotundaFixture {
    fn drop(&mut self) {
        if !self.cleanup_complete {
            match fs::remove_dir_all(&self.root) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => eprintln!(
                    "failed to clean up rotunda fixture {}: {error}",
                    self.root.display()
                ),
            }
        }
    }
}

fn expect_success_json(output: &CliOutput, label: &str) -> io::Result<Value> {
    if output.exit_code != SUCCESS_EXIT_CODE {
        return Err(io::Error::other(format!(
            "{label} failed (exit {}): stdout={} stderr={}",
            output.exit_code, output.stdout, output.stderr
        )));
    }
    let envelope: Value = serde_json::from_str(&output.stdout).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{label} produced invalid JSON: {error}\nstdout={}",
                output.stdout
            ),
        )
    })?;
    if envelope.get("ok") != Some(&Value::Bool(true)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{label} envelope was not successful: {envelope}"),
        ));
    }
    Ok(envelope.get("data").cloned().unwrap_or(Value::Null))
}

fn expect_binary_success(output: &Output, label: &str) -> io::Result<Value> {
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "{label} failed (status {}): stdout={} stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    let stdout = String::from_utf8(output.stdout.clone()).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{label} emitted invalid UTF-8: {error}"),
        )
    })?;
    let envelope: Value = serde_json::from_str(&stdout).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{label} emitted invalid JSON: {error}\nstdout={stdout}"),
        )
    })?;
    if envelope.get("ok") != Some(&Value::Bool(true)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{label} emitted a failing envelope: {envelope}"),
        ));
    }
    Ok(envelope.get("data").cloned().unwrap_or(Value::Null))
}

fn run_sd(root: &Path, args: &[&str], stdin_bytes: Option<&[u8]>) -> io::Result<Output> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sd"));
    command
        .args(args)
        .current_dir(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_bytes.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }

    let mut child = command.spawn()?;
    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(bytes)?;
        }
    }
    child.wait_with_output()
}

fn collect_opened_paths(value: &Value) -> BTreeSet<String> {
    fn visit(value: &Value, paths: &mut BTreeSet<String>) {
        match value {
            Value::Array(items) => {
                for item in items {
                    match item {
                        Value::String(path) => {
                            paths.insert(path.clone());
                        }
                        _ => visit(item, paths),
                    }
                }
            }
            Value::Object(object) => {
                for key in ["path", "workspace_path"] {
                    if let Some(Value::String(path)) = object.get(key) {
                        paths.insert(path.clone());
                    }
                }
                for (key, item) in object {
                    if key != "path" && key != "workspace_path" {
                        visit(item, paths);
                    }
                }
            }
            _ => {}
        }
    }

    let mut paths = BTreeSet::new();
    visit(value, &mut paths);
    paths
}

#[test]
fn assign_batch_file_and_stdin_literal_paths() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaFixture::new(&[
        ("skills/a...b/one.txt", "one-base\n"),
        ("skills/plain/two.txt", "two-base\n"),
    ])?;
    fixture.write("skills/a...b/one.txt", "one-modified\n")?;
    fixture.write("skills/plain/two.txt", "two-modified\n")?;

    let newline_list = fixture.root().join("batch-newline.txt");
    fs::write(&newline_list, b"skills/a...b/one.txt\n")?;
    let newline_output = run_sd(
        fixture.root(),
        &[
            "assign",
            "-c",
            "rotunda",
            "-f",
            newline_list.to_string_lossy().as_ref(),
        ],
        None,
    )?;
    let _ = expect_binary_success(&newline_output, "-f newline list")?;

    let nul_output = run_sd(
        fixture.root(),
        &["assign", "-c", "rotunda", "-f", "-", "-0"],
        Some(b"skills/plain/two.txt\0"),
    )?;
    let _ = expect_binary_success(&nul_output, "-f stdin -0")?;

    let opened = render_at(fixture.root(), ["opened", "-c", "rotunda"]);
    let data = expect_success_json(&opened, "opened rotunda")?;
    assert_eq!(
        collect_opened_paths(&data),
        BTreeSet::from([
            "skills/a...b/one.txt".to_owned(),
            "skills/plain/two.txt".to_owned(),
        ]),
        "both literal batch paths must be assigned to rotunda"
    );
    Ok(())
}

#[test]
fn assign_default_only_never_steals_named_cl() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaFixture::new(&[
        ("skills/a/one.txt", "one-base\n"),
        ("skills/b/two.txt", "two-base\n"),
    ])?;
    fixture.write("skills/a/one.txt", "one-modified\n")?;
    fixture.write("skills/b/two.txt", "two-modified\n")?;

    let named = render_at(
        fixture.root(),
        ["assign", "-c", "user-wip", "skills/b/two.txt"],
    );
    let _ = expect_success_json(&named, "assign user-wip named file")?;

    let rotunda = render_at(
        fixture.root(),
        ["assign", "-c", "rotunda", "-o", "skills/..."],
    );
    let data = expect_success_json(&rotunda, "assign default-only under -o")?;
    assert_ne!(
        data,
        Value::Array(Vec::new()),
        "-o should move the default-owned skills/a/one.txt"
    );

    let opened_rotunda = render_at(fixture.root(), ["opened", "-c", "rotunda"]);
    let rotunda_data = expect_success_json(&opened_rotunda, "opened rotunda")?;
    assert_eq!(
        collect_opened_paths(&rotunda_data),
        BTreeSet::from(["skills/a/one.txt".to_owned()]),
        "-o must not steal the named changelist file"
    );

    let opened_named = render_at(fixture.root(), ["opened", "-c", "user-wip"]);
    let named_data = expect_success_json(&opened_named, "opened user-wip")?;
    assert_eq!(
        collect_opened_paths(&named_data),
        BTreeSet::from(["skills/b/two.txt".to_owned()])
    );

    let only_named = render_at(
        fixture.root(),
        ["assign", "-c", "rotunda", "-o", "skills/b/..."],
    );
    let only_named_data = expect_success_json(&only_named, "assign -o with only named matches")?;
    assert_eq!(
        only_named_data,
        Value::Array(Vec::new()),
        "default-only -o must return data: [] when only a named CL matches"
    );
    Ok(())
}

#[test]
fn assign_ignore_unopened_returns_empty_ok() -> Result<(), Box<dyn std::error::Error>> {
    let fixture =
        RotundaFixture::new(&[("unmodified.txt", "unchanged\n"), ("other.txt", "base\n")])?;

    let unmodified = render_at(
        fixture.root(),
        ["assign", "-c", "rotunda", "-i", "unmodified.txt"],
    );
    let unmodified_data = expect_success_json(&unmodified, "assign ignore unmodified file")?;
    assert_eq!(
        unmodified_data,
        Value::Array(Vec::new()),
        "-i must ignore an unmodified file and return data: []"
    );

    let no_match = render_at(
        fixture.root(),
        ["assign", "-c", "rotunda", "-i", "missing/..."],
    );
    let no_match_data = expect_success_json(&no_match, "assign ignore 0-match")?;
    assert_eq!(
        no_match_data,
        Value::Array(Vec::new()),
        "-i must return data: [] for a 0-match selector"
    );

    let no_file_output = run_sd(fixture.root(), &["assign", "-c", "rotunda", "-0"], None)?;
    assert_eq!(
        no_file_output.status.code(),
        Some(1),
        "sd assign -c rotunda -0 without -f must exit 1"
    );
    Ok(())
}
