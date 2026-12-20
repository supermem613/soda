use git2::{Oid, Repository, RepositoryInitOptions, Signature};
use serde_json::Value;
use sha2::{Digest, Sha256};
use soda_rs::{render_at, CliOutput, SUCCESS_EXIT_CODE};
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use uuid::Uuid;

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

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

fn render_at_with_stdin(root: &Path, args: &[&str], stdin_bytes: &[u8]) -> io::Result<CliOutput> {
    let output = run_sd(root, args, Some(stdin_bytes))?;
    Ok(CliOutput {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        exit_code: output
            .status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .unwrap_or(1),
    })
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

fn submit_record(data: &Value) -> io::Result<&Value> {
    data.as_array()
        .and_then(|items| items.first())
        .ok_or_else(|| io::Error::other(format!("submit data must contain one record: {data}")))
}

fn collect_changelist_names(value: &Value) -> BTreeSet<String> {
    fn visit(value: &Value, names: &mut BTreeSet<String>) {
        match value {
            Value::Array(items) => {
                for item in items {
                    visit(item, names);
                }
            }
            Value::Object(object) => {
                for key in ["name", "id", "cl", "changelist", "changelistName"] {
                    if let Some(Value::String(name)) = object.get(key) {
                        names.insert(name.clone());
                    }
                }
                if let Some(changelists) = object.get("changelists") {
                    match changelists {
                        Value::Array(items) => {
                            for item in items {
                                visit(item, names);
                            }
                        }
                        Value::Object(changelists) => {
                            for name in changelists.keys() {
                                names.insert(name.clone());
                            }
                        }
                        _ => {}
                    }
                }
                for (key, item) in object {
                    if key != "changelists" {
                        visit(item, names);
                    }
                }
            }
            _ => {}
        }
    }

    let mut names = BTreeSet::new();
    visit(value, &mut names);
    names
}

struct RotundaRemoteFixture {
    root: PathBuf,
    origin: PathBuf,
    c0: Oid,
    cleanup_complete: bool,
}

impl RotundaRemoteFixture {
    fn new() -> io::Result<Self> {
        let root =
            std::env::temp_dir().join(format!("soda-rotunda-submit-push-{}", Uuid::new_v4()));
        fs::create_dir_all(&root)?;
        let origin = root.join("origin.git");
        let client = root.join("client");

        let origin_repository = Repository::init_bare(&origin).map_err(io::Error::other)?;
        {
            let mut config = origin_repository.config().map_err(io::Error::other)?;
            config
                .set_bool("core.autocrlf", false)
                .map_err(io::Error::other)?;
        }
        let c0;
        {
            let blob = origin_repository
                .blob(b"base\n")
                .map_err(io::Error::other)?;
            let mut builder = origin_repository
                .treebuilder(None)
                .map_err(io::Error::other)?;
            builder
                .insert("a.txt", blob, 0o100644)
                .map_err(io::Error::other)?;
            let tree_id = builder.write().map_err(io::Error::other)?;
            drop(builder);
            let tree = origin_repository
                .find_tree(tree_id)
                .map_err(io::Error::other)?;
            let signature = Signature::now("Soda Rotunda Remote", "rotunda-remote@example.invalid")
                .map_err(io::Error::other)?;
            c0 = origin_repository
                .commit(
                    Some("refs/heads/main"),
                    &signature,
                    &signature,
                    "rotunda c0",
                    &tree,
                    &[],
                )
                .map_err(io::Error::other)?;
            origin_repository
                .set_head("refs/heads/main")
                .map_err(io::Error::other)?;
        }
        drop(origin_repository);

        let fixture = Self {
            root,
            origin,
            c0,
            cleanup_complete: false,
        };
        let client_repository = git2::build::RepoBuilder::new()
            .remote_create(|repository, name, url| {
                repository.config()?.set_bool("core.autocrlf", false)?;
                repository.remote(name, url)
            })
            .clone(fixture.origin.to_string_lossy().as_ref(), &client)
            .map_err(io::Error::other)?;
        {
            let mut config = client_repository.config().map_err(io::Error::other)?;
            config
                .set_str("user.name", "Soda Rotunda Remote")
                .map_err(io::Error::other)?;
            config
                .set_str("user.email", "rotunda-remote@example.invalid")
                .map_err(io::Error::other)?;
        }
        drop(client_repository);

        assert_eq!(
            fs::read(client.join("a.txt"))?,
            b"base\n",
            "initial checkout must preserve the LF blob before Soda opens the fixture"
        );
        let initialized = render_at(&client, ["init"]);
        let _ = expect_success_json(&initialized, "init remote fixture")?;
        let _ = expect_success_json(
            &render_at(&client, ["status"]),
            "warm remote fixture status",
        )?;
        let _ = expect_success_json(
            &render_at(&client, ["stream", "bind", "origin/main"]),
            "bind remote fixture",
        )?;

        Ok(fixture)
    }

    fn client(&self) -> PathBuf {
        self.root.join("client")
    }
}

impl Drop for RotundaRemoteFixture {
    fn drop(&mut self) {
        if !self.cleanup_complete {
            match fs::remove_dir_all(&self.root) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => eprintln!(
                    "failed to clean up rotunda remote fixture {}: {error}",
                    self.root.display()
                ),
            }
        }
    }
}

#[test]
fn submit_returns_parents_committed_paths_and_remaining_opened(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaFixture::new(&[
        ("a.txt", "a-base\n"),
        ("b.txt", "b-base\n"),
        ("chunk.txt", "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\n"),
        ("unrelated.txt", "unrelated-base\n"),
    ])?;
    let c0 = Repository::open(fixture.root())?
        .head()?
        .peel_to_commit()?
        .id();

    fixture.write("a.txt", "a-modified\n")?;
    fixture.write("b.txt", "b-modified\n")?;
    fixture.write("unrelated.txt", "unrelated-modified\n")?;

    let other = render_at(fixture.root(), ["assign", "-c", "other", "unrelated.txt"]);
    let _ = expect_success_json(&other, "assign unrelated file")?;

    let submitted = run_sd(fixture.root(), &["submit", "-d", "fully consumed"], None)?;
    let submitted_data = expect_binary_success(&submitted, "normal submit")?;
    let record = submit_record(&submitted_data)?;
    assert_eq!(record["parents"], serde_json::json!([c0.to_string()]));
    assert_eq!(
        record["committedPaths"],
        serde_json::json!(["a.txt", "b.txt"]),
        "normal submit must report sorted committed repo-relative paths"
    );
    assert_eq!(
        record["remainingOpened"],
        serde_json::json!([]),
        "unrelated dirty files in other CLs must not appear in remainingOpened"
    );

    fixture.write(
        "chunk.txt",
        "l1\nl2-modified\nl3\nl4\nl5-modified\nl6\nl7\nl8\n",
    )?;
    let chunk_one = render_at(fixture.root(), ["chunk", "-c", "cl-one", "chunk.txt:2-2"]);
    let _ = expect_success_json(&chunk_one, "assign first chunk")?;
    let chunk_two = render_at(fixture.root(), ["chunk", "-c", "cl-two", "chunk.txt:5-5"]);
    let _ = expect_success_json(&chunk_two, "assign second chunk")?;

    let submitted_chunk = run_sd(
        fixture.root(),
        &["submit", "-c", "cl-one", "-d", "split chunk"],
        None,
    )?;
    let chunk_data = expect_binary_success(&submitted_chunk, "submit one chunk")?;
    let chunk_record = submit_record(&chunk_data)?;
    assert_eq!(
        chunk_record["committedPaths"],
        serde_json::json!(["chunk.txt"])
    );
    assert_eq!(
        chunk_record["remainingOpened"],
        serde_json::json!(["chunk.txt"]),
        "a chunk-split file must remain opened when another CL still owns hunks"
    );

    Ok(())
}

#[test]
fn submit_scoped_paths_and_stdin_commits_only_selected_files_without_temp_cl(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaFixture::new(&[
        ("skills/a/one.txt", "one-base\n"),
        ("skills/b/two.txt", "two-base\n"),
        ("skills/c...d/three.txt", "three-base\n"),
        ("unrelated.txt", "unrelated-base\n"),
        ("unmodified.txt", "unmodified\n"),
    ])?;
    fixture.write("skills/a/one.txt", "one-modified\n")?;
    fixture.write("skills/b/two.txt", "two-modified\n")?;
    fixture.write("skills/c...d/three.txt", "three-modified\n")?;
    fixture.write("unrelated.txt", "unrelated-modified\n")?;

    let named = run_sd(
        fixture.root(),
        &["assign", "-c", "user-wip", "skills/b/two.txt"],
        None,
    )?;
    let _ = expect_binary_success(&named, "assign user-wip named file")?;

    let nul_paths = b"skills/a/one.txt\0skills/b/two.txt\0skills/c...d/three.txt\0unmodified.txt\0";
    let scoped = run_sd(
        fixture.root(),
        &["submit", "-d", "scoped", "-f", "-", "-0", "-o", "-i"],
        Some(nul_paths),
    )?;
    let scoped_data = expect_binary_success(&scoped, "scoped submit stdin")?;
    let scoped_record = submit_record(&scoped_data)?;
    assert_eq!(
        scoped_record["committedPaths"],
        serde_json::json!(["skills/a/one.txt", "skills/c...d/three.txt"]),
        "scoped submit must commit only selected default-owned, dirty, opened files"
    );
    assert_eq!(
        scoped_record["remainingOpened"],
        serde_json::json!([]),
        "scoped submit must fully consume the selected files"
    );

    let opened_named = render_at(fixture.root(), ["opened", "-c", "user-wip"]);
    let named_data = expect_success_json(&opened_named, "opened user-wip")?;
    assert_eq!(
        collect_opened_paths(&named_data),
        BTreeSet::from(["skills/b/two.txt".to_owned()])
    );
    let opened_default = render_at(fixture.root(), ["opened", "-c", "default"]);
    let default_data = expect_success_json(&opened_default, "opened default")?;
    assert_eq!(
        collect_opened_paths(&default_data),
        BTreeSet::from(["unrelated.txt".to_owned()])
    );

    let opened_all = render_at(fixture.root(), ["opened"]);
    let all_data = expect_success_json(&opened_all, "opened after scoped submit")?;
    assert_eq!(
        collect_changelist_names(&all_data),
        BTreeSet::from(["default".to_owned(), "user-wip".to_owned()]),
        "scoped submit must not leave a temporary changelist"
    );

    let positional = run_sd(
        fixture.root(),
        &["submit", "-d", "pos", "unrelated.txt"],
        None,
    )?;
    let positional_data = expect_binary_success(&positional, "positional scoped submit")?;
    let positional_record = submit_record(&positional_data)?;
    assert_eq!(
        positional_record["committedPaths"],
        serde_json::json!(["unrelated.txt"])
    );
    assert_eq!(positional_record["remainingOpened"], serde_json::json!([]));

    let no_file_output = run_sd(fixture.root(), &["submit", "-d", "bad", "-0"], None)?;
    assert_eq!(
        no_file_output.status.code(),
        Some(1),
        "sd submit -0 without -f must exit 1"
    );

    Ok(())
}

#[test]
fn recovery_missing_bound_remote_is_an_inspection_failure() -> Result<(), Box<dyn std::error::Error>>
{
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    Repository::open(&client)?.remote_delete("origin")?;
    for args in [
        &["history", "-o", "-B"][..],
        &["files", "-s", "-p", "-B", "a.txt"],
        &["submit", "-p", "-n", "-f", "-"],
    ] {
        let output = run_sd(&client, args, args.contains(&"-f").then_some(b"a.txt\n"))?;
        let error: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(
            error["detail"]["code"], "inspectionFailed",
            "{args:?}: {error}"
        );
        assert_eq!(output.status.code(), Some(1));
    }
    Ok(())
}

#[test]
fn publication_binding_requires_stored_or_tracked_destination(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    let streams = client.join(".sd").join("streams.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&streams)?)?;
    state["streams"]["default"]["remote"] = Value::Null;
    state["streams"]["default"]["remoteBranch"] = Value::Null;
    let before = serde_json::to_vec(&state)?;
    fs::write(&streams, &before)?;
    let inspect = || run_sd(&client, &["files", "-s", "-p", "-B", "a.txt"], None);
    let tracked = expect_binary_success(&inspect()?, "branch tracking")?;
    assert_eq!(tracked["remoteTip"], fixture.c0.to_string());
    let history = expect_binary_success(
        &run_sd(&client, &["history", "-o", "-B", "-a"], None)?,
        "tracked history",
    )?;
    assert_eq!(history["base"], tracked["remoteTip"]);
    assert_eq!(history["pushEndpointId"], tracked["pushEndpointId"]);
    assert_eq!(fs::read(&streams)?, before);

    let repository = Repository::open(&client)?;
    repository.remote_set_url("origin", &client.join("missing.git").to_string_lossy())?;
    let mismatch = run_sd(
        &client,
        &["files", "-s", "-p", "-B", "-b", "origin/other", "a.txt"],
        None,
    )?;
    assert!(String::from_utf8(mismatch.stdout)?.contains("binding mismatch"));
    let failed = run_sd(&client, &["history", "-o", "-B"], None)?;
    assert_eq!(
        serde_json::from_slice::<Value>(&failed.stdout)?["detail"]["code"],
        "inspectionFailed"
    );
    let mut config = repository.config()?;
    config.remove("branch.main.remote")?;
    config.remove("branch.main.merge")?;
    let preview = run_sd(
        &client,
        &["submit", "-p", "-n", "-f", "-"],
        Some(b"a.txt\n"),
    )?;
    let history = run_sd(&client, &["history", "-o", "-B", "-a"], None)?;
    for output in [history, inspect()?, preview] {
        assert_eq!(output.status.code(), Some(1));
        let message = String::from_utf8(output.stdout)?;
        assert_eq!(
            serde_json::from_str::<Value>(&message)?["detail"]["code"],
            "unbound",
            "{message}"
        );
        assert!(message.contains("no publication binding"), "{message}");
    }
    Ok(())
}

#[test]
fn recovery_strict_http() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    let repo = Repository::open(&client)?;
    repo.config()?.set_bool("soda.noRedirects", true)?;
    for change_port in [false, true] {
        let server = TcpListener::bind("127.0.0.1:0")?;
        let peer = TcpListener::bind("127.0.0.1:0")?;
        let address = server.local_addr()?;
        let moved = if change_port {
            peer.local_addr()?
        } else {
            address
        };
        repo.remote_set_url("origin", &format!("http://{address}/original.git"))?;
        let worker = std::thread::spawn(move || -> io::Result<String> {
            let (mut socket, _) = server.accept()?;
            let mut request = BufReader::new(&socket).lines();
            let first = request
                .next()
                .ok_or_else(|| io::Error::other("missing request"))??;
            for line in request {
                if line?.is_empty() {
                    break;
                }
            }
            let path = if change_port {
                "original.git"
            } else {
                "other.git"
            };
            write!(socket, "HTTP/1.1 302 Found\r\nLocation: http://{moved}/{path}/info/refs?service=git-upload-pack\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
            drop(peer);
            Ok(first)
        });
        let output = run_sd(&client, &["push", "-n"], None)?;
        let value: Value = serde_json::from_slice(&output.stdout)?;
        assert!(
            value["error"]
                .as_str()
                .is_some_and(|s| s.contains("redirect refused")),
            "{value}"
        );
        assert!(worker
            .join()
            .map_err(|_| "HTTP fixture")??
            .starts_with("GET /original.git/info/refs?service=git-upload-pack "));
    }
    Ok(())
}

#[test]
fn recovery_first_publish() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    let repo = Repository::open(&client)?;
    let remote = Repository::open_bare(&fixture.origin)?;
    repo.find_reference("refs/heads/main")?.delete()?;
    remote.find_reference("refs/heads/main")?.delete()?;
    fs::write(client.join("new.txt"), b"first\n")?;
    let paths = Some(b"new.txt\0".as_slice());
    let unguarded = run_sd(&client, &["submit", "-p", "-n", "-f", "-", "-0"], paths)?;
    assert_eq!(
        serde_json::from_slice::<Value>(&unguarded.stdout)?["detail"]["code"],
        "unborn"
    );
    let recovery = expect_binary_success(
        &run_sd(&client, &["files", "-s", "-p", "-B", "-H", "new.txt"], None)?,
        "unborn recovery",
    )?;
    assert_eq!(recovery["headState"], "unborn");
    assert_eq!(recovery["commits"], serde_json::json!([]));
    assert_eq!(recovery["files"][0]["tracked"], false);
    let review = [
        "submit", "-p", "-n", "-s", "none", "-e", "none", "-f", "-", "-0",
    ];
    let view = expect_binary_success(&run_sd(&client, &review, paths)?, "unborn preview")?;
    assert_eq!(view["headState"], "unborn");
    assert_eq!(view["head"], Value::Null);
    assert_eq!(view["destinationExists"], false);
    let token = view["approvalToken"].as_str().ok_or("first token")?;
    let publish = || {
        run_sd(
            &client,
            &[
                "submit", "-p", "-A", token, "-s", "none", "-e", "none", "-f", "-", "-0", "-d",
                "first",
            ],
            paths,
        )
    };
    repo.reference("refs/heads/main", fixture.c0, false, "race")?;
    assert_eq!(
        serde_json::from_slice::<Value>(&publish()?.stdout)?["detail"]["code"],
        "refused"
    );
    assert_eq!(repo.head()?.target(), Some(fixture.c0));
    repo.find_reference("refs/heads/main")?.delete()?;
    remote.reference("refs/heads/main", fixture.c0, false, "race")?;
    assert_eq!(
        serde_json::from_slice::<Value>(&publish()?.stdout)?["detail"]["code"],
        "refused"
    );
    assert_eq!(
        repo.head().err().ok_or("expected unborn")?.code(),
        git2::ErrorCode::UnbornBranch
    );
    remote.find_reference("refs/heads/main")?.delete()?;
    let result = expect_binary_success(&publish()?, "first publish")?;
    let receipt = submit_record(&result)?;
    let commit = remote.find_commit(remote.refname_to_id("refs/heads/main")?)?;
    assert_eq!(receipt["commit"], commit.id().to_string());
    assert_eq!(receipt["parents"], serde_json::json!([]));
    assert_eq!(receipt["committedPaths"], serde_json::json!(["new.txt"]));
    assert_eq!(commit.parent_count(), 0);
    assert_eq!(commit.tree_id().to_string(), view["tree"]);
    assert_eq!(commit.tree()?.len(), 1);
    Ok(())
}

#[test]
fn recovery_mixed_split_retry_keeps_rename_source() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    let repo = Repository::open(&client)?;
    let other = fixture.root.join("publish.git");
    let publish = git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.origin.to_str().ok_or("origin path")?, &other)?;
    repo.remote_set_pushurl("origin", Some(other.to_str().ok_or("publish path")?))?;
    repo.remote_set_url(
        "origin",
        fixture
            .root
            .join("missing.git")
            .to_str()
            .ok_or("fetch path")?,
    )?;
    fs::write(client.join("valid.txt"), b"ready\n")?;
    expect_binary_success(
        &run_sd(&client, &["submit", "-d", "pending", "valid.txt"], None)?,
        "outgoing addition",
    )?;
    expect_binary_success(
        &run_sd(&client, &["move", "a.txt", "renamed.txt"], None)?,
        "move",
    )?;
    expect_binary_success(
        &run_sd(&client, &["submit", "-d", "rename"], None)?,
        "outgoing rename",
    )?;
    fs::write(client.join("renamed.txt"), b"drift\n")?;
    let paths = Some(b"a.txt\0valid.txt\0".as_slice());
    let history = expect_binary_success(
        &run_sd(
            &client,
            &["history", "-o", "-B", "-a", "-0", "-f", "-"],
            paths,
        )?,
        "rename history",
    )?;
    let view = expect_binary_success(
        &run_sd(
            &client,
            &["files", "-s", "-p", "-B", "-H", "-0", "-f", "-"],
            paths,
        )?,
        "mixed recovery",
    )?;
    assert_eq!(view["commits"], history["commits"]);
    assert_eq!(view["commits"][0]["files"][0]["oldPath"], "a.txt");
    assert_eq!(view["commits"][0]["files"][0]["path"], "renamed.txt");
    assert_eq!(
        view["commits"][1]["files"][0]["sha256"],
        sha256_hex(b"ready\n")
    );
    assert_eq!(view["files"][0]["remoteExists"], true);
    assert_eq!(view["files"][0]["matchesRemoteTip"], false);
    assert_eq!(view["files"][1]["remoteExists"], false);
    assert_eq!(publish.refname_to_id("refs/heads/main")?, fixture.c0);
    assert_eq!(repo.refname_to_id("refs/remotes/origin/main")?, fixture.c0);
    Ok(())
}

#[test]
fn recovery_remote_restored_deletion() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    fs::remove_file(client.join("a.txt"))?;
    expect_binary_success(
        &run_sd(&client, &["submit", "-p", "-d", "delete", "a.txt"], None)?,
        "publish deletion",
    )?;
    let remote = Repository::open_bare(&fixture.origin)?;
    let deleted = remote.find_commit(remote.refname_to_id("refs/heads/main")?)?;
    let signature = Signature::now("Remote", "remote@example.invalid")?;
    let restored = remote.commit(
        Some("refs/heads/main"),
        &signature,
        &signature,
        "restore",
        &remote.find_commit(fixture.c0)?.tree()?,
        &[&deleted],
    )?;
    let view = expect_binary_success(
        &run_sd(&client, &["files", "-s", "-p", "-B", "-H", "a.txt"], None)?,
        "restored path",
    )?;
    assert_eq!(view["remoteTip"], restored.to_string());
    assert_eq!(view["behind"], 1);
    assert_eq!(view["ahead"], 0);
    assert_eq!(view["files"][0]["remoteExists"], true);
    assert_eq!(view["files"][0]["matchesRemoteTip"], false);
    assert_eq!(view["commits"], serde_json::json!([]));
    let scope = expect_binary_success(
        &run_sd(
            &client,
            &["submit", "-p", "-n", "-f", "-"],
            Some(b"a.txt\n"),
        )?,
        "local absence",
    )?;
    assert_eq!(scope["files"][0]["status"], "alreadyAbsent");
    assert_eq!(scope["remoteTip"], view["remoteTip"]);
    assert_eq!(scope["approvalToken"], Value::Null);
    Ok(())
}

#[test]
fn recovery_with_inherited_autocrlf() -> io::Result<()> {
    // Windows CI checked out a.txt as CRLF before the fixture set its LF policy.
    // Isolate libgit2's global config from the other tests in this process.
    let home = crate::disposable_fixture::OwnedDir::new("soda-rotunda-crlf");
    let config = home.path().join(".gitconfig");
    fs::write(&config, "[core]\n\tautocrlf = true\n")?;
    let case = "rotunda_primitives::recovery_already_absent";
    let output = Command::new(std::env::current_exe()?)
        .args(["--exact", case])
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("GIT_CONFIG_GLOBAL", config)
        .output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains(case),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn recovery_already_absent() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    fs::write(client.join("new.txt"), b"new\n")?;
    let paths = Some(b"absent.txt\0new.txt\0a.txt\0".as_slice());
    let view = expect_binary_success(
        &run_sd(&client, &["submit", "-p", "-n", "-0", "-f", "-"], paths)?,
        "mixed preview",
    )?;
    assert_eq!(view["files"][1]["status"], "alreadyAbsent");
    assert_eq!(view["files"][1]["worktreeExists"], false);
    assert_eq!(
        view["files"][0]["worktreeSha256"],
        sha256_hex(&fs::read(client.join("a.txt"))?)
    );
    let token = view["approvalToken"].as_str().ok_or("mixed token")?;
    let submit = || {
        run_sd(
            &client,
            &["submit", "-p", "-A", token, "-0", "-f", "-", "-d", "mixed"],
            paths,
        )
    };
    fs::write(client.join("absent.txt"), b"late\n")?;
    assert!(!submit()?.status.success());
    fs::remove_file(client.join("absent.txt"))?;
    let result = expect_binary_success(&submit()?, "mixed approval")?;
    assert_eq!(
        submit_record(&result)?["committedPaths"],
        serde_json::json!(["new.txt"])
    );
    Ok(())
}

#[test]
fn approved_submit_requires_both_move_names_and_default_ownership(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    let preview = |paths: &[u8]| {
        expect_binary_success(
            &run_sd(
                &client,
                &["submit", "-p", "-n", "-f", "-", "-0"],
                Some(paths),
            )?,
            "move preview",
        )
    };
    expect_success_json(&render_at(&client, ["move", "a.txt", "moved.txt"]), "move")?;
    let partial = preview(b"moved.txt\0")?;
    assert_eq!(partial["files"][0]["source"], "a.txt");
    assert_eq!(partial["files"][0]["status"], "refused");
    let paths = b"a.txt\0moved.txt\0";
    let complete = preview(paths)?;
    let token = complete["approvalToken"].as_str().ok_or("move token")?;
    assert_eq!(complete["files"][0]["destination"], "moved.txt");
    expect_success_json(&render_at(&client, ["change", "other"]), "change")?;
    expect_success_json(
        &render_at(&client, ["assign", "-c", "other", "moved.txt"]),
        "assign",
    )?;
    let rejected = run_sd(
        &client,
        &["submit", "-p", "-A", token, "-f", "-", "-0", "-d", "move"],
        Some(paths),
    )?;
    assert!(String::from_utf8(rejected.stdout)?.contains("approval mismatch"));
    assert_eq!(
        Repository::open(&client)?.head()?.target(),
        Some(fixture.c0)
    );
    assert_eq!(
        Repository::open_bare(&fixture.origin)?.refname_to_id("refs/heads/main")?,
        fixture.c0
    );
    Ok(())
}

#[test]
fn approved_submit_binds_deletion_to_parent_tip_and_endpoint(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    let local = Repository::open(&client)?;
    let origin = Repository::open_bare(&fixture.origin)?;
    let other = fixture.root.join("other.git");
    let alternate = git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.origin.to_string_lossy().as_ref(), &other)?;
    fs::remove_file(client.join("a.txt"))?;
    expect_success_json(&render_at(&client, ["status"]), "discover deletion")?;
    let paths = Some(b"a.txt\n".as_slice());
    let preview = expect_binary_success(
        &run_sd(&client, &["submit", "-p", "-n", "-f", "-"], paths)?,
        "review deletion",
    )?;
    assert_eq!(preview["files"][0]["action"], "delete");
    let token = preview["approvalToken"].as_str().ok_or("deletion token")?;
    let reject = |head, remote| -> Result<(), Box<dyn std::error::Error>> {
        let result = run_sd(
            &client,
            &["submit", "-p", "-A", token, "-f", "-", "-d", "delete"],
            paths,
        )?;
        let error = String::from_utf8(result.stdout)?;
        assert_eq!(result.status.code(), Some(1), "{error}");
        assert!(error.contains("approval mismatch"), "{error}");
        assert_eq!(local.refname_to_id("HEAD")?, head);
        assert_eq!(origin.refname_to_id("refs/heads/main").ok(), remote);
        assert_eq!(alternate.refname_to_id("refs/heads/main")?, fixture.c0);
        Ok(())
    };
    fs::write(client.join("a.txt"), b"restored after approval\n")?;
    reject(fixture.c0, Some(fixture.c0))?;
    assert_eq!(
        fs::read(client.join("a.txt"))?,
        b"restored after approval\n"
    );
    fs::remove_file(client.join("a.txt"))?;
    local.remote_set_pushurl("origin", Some(&other.to_string_lossy().replace('\\', "/")))?;
    reject(fixture.c0, Some(fixture.c0))?;
    local.remote_set_pushurl("origin", None)?;
    origin.find_reference("refs/heads/main")?.delete()?;
    reject(fixture.c0, None)?;
    origin.reference("refs/heads/main", fixture.c0, false, "restore tip")?;
    fs::write(client.join("other.txt"), "new parent\n")?;
    expect_binary_success(
        &run_sd(&client, &["submit", "-d", "other", "other.txt"], None)?,
        "advance HEAD",
    )?;
    let new_head = local.refname_to_id("HEAD")?;
    assert_ne!(new_head, fixture.c0);
    reject(new_head, Some(fixture.c0))
}

#[test]
fn guarded_batch_persists_only_the_approved_tree() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    fs::create_dir_all(client.join("nested/sub"))?;
    fs::write(client.join("nested/sub/new.txt"), b"reviewed")?;
    fs::remove_file(client.join("a.txt"))?;
    let paths = Some(b"a.txt\0nested/sub/new.txt".as_slice());
    let preview = expect_binary_success(
        &run_sd(&client, &["submit", "-p", "-n", "-f", "-", "-0"], paths)?,
        "preview batch",
    )?;
    let token = preview["approvalToken"].as_str().ok_or("batch approval")?;
    let publish = || {
        run_sd(
            &client,
            &["submit", "-p", "-A", token, "-f", "-", "-0", "-d", "batch"],
            paths,
        )
    };
    let rejected = b"unreviewed";
    fs::write(client.join("nested/sub/new.txt"), rejected)?;
    let refusal = publish()?;
    assert_eq!(refusal.status.code(), Some(1));
    assert!(String::from_utf8(refusal.stdout)?.contains("approval mismatch"));
    let blob = Oid::hash_object(git2::ObjectType::Blob, rejected)?;
    assert!(!Repository::open(&client)?.odb()?.exists(blob));

    fs::write(client.join("nested/sub/new.txt"), b"reviewed")?;
    let receipt = expect_binary_success(&publish()?, "publish reviewed batch")?;
    let tip = Oid::from_str(
        submit_record(&receipt)?["commit"]
            .as_str()
            .ok_or("commit")?,
    )?;
    for repo in [
        Repository::open(&client)?,
        Repository::open_bare(&fixture.origin)?,
    ] {
        let tree = repo.find_commit(tip)?.tree()?;
        assert_eq!(tree.id().to_string(), preview["tree"]);
        let entry = tree.get_path(Path::new("nested/sub/new.txt"))?;
        assert_eq!(repo.find_blob(entry.id())?.content(), b"reviewed");
        assert!(tree.get_name("a.txt").is_none());
    }
    Ok(())
}

#[test]
fn approved_submit_rejects_same_path_rewrite() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    let path = client.join("[v1].txt");
    fs::write(client.join("a.txt"), b"temporary edit\n")?;
    expect_success_json(
        &render_at(&client, ["assign", "-c", "default", "a.txt"]),
        "open edit",
    )?;
    fs::write(client.join("a.txt"), b"base\n")?;
    let large_list = b"[v1].txt\0a.txt\0ignored.log\0./[v1].txt\0".repeat(1024);
    let paths = large_list.as_slice();
    fs::write(client.join(".gitignore"), b"*.log\n")?;
    fs::write(client.join("ignored.log"), b"skip\n")?;
    fs::write(client.join("v.txt"), b"unrelated\n")?;
    fs::write(client.join(".gitattributes"), b"*.txt text eol=lf\n")?;
    fs::write(&path, b"reviewed\r\n")?;
    let index = client.join(".git").join("index");
    let before = fs::read(&index)?;
    let preview = expect_binary_success(
        &run_sd(
            &client,
            &["submit", "-p", "-n", "-f", "-", "-0"],
            Some(paths),
        )?,
        "literal submit preflight",
    )?;
    let token = preview["approvalToken"].as_str().ok_or("approval token")?;
    let tree = Oid::from_str(preview["tree"].as_str().ok_or("tree")?)?;
    assert!(!Repository::open(&client)?.odb()?.exists(tree));
    assert_eq!(fs::read(&index)?, before);
    let rows = preview["files"].as_array().ok_or("files")?;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["worktreeSha256"], sha256_hex(b"reviewed\r\n"));
    assert_eq!(rows[0]["sha256"], sha256_hex(b"reviewed\n"));
    assert_eq!(rows[1]["status"], "unchanged");
    assert_eq!(rows[2]["status"], "ignored");
    let publish = || {
        run_sd(
            &client,
            &[
                "submit", "-p", "-A", token, "-f", "-", "-0", "-d", "reviewed",
            ],
            Some(paths),
        )
    };
    fs::write(client.join(".gitattributes"), b"*.txt -text\n")?;
    let error = String::from_utf8(publish()?.stdout)?;
    assert!(error.contains("approval mismatch"), "{error}");
    fs::write(client.join(".gitattributes"), b"*.txt text eol=lf\n")?;
    for replacement in ["replaced\n", "reviewed\n"] {
        fs::write(&path, replacement)?;
        let rejected = publish()?;
        let error = String::from_utf8(rejected.stdout)?;
        assert!(error.contains("approval mismatch"), "{error}");
    }
    let origin = Repository::open_bare(&fixture.origin)?;
    assert_eq!(
        Repository::open(&client)?.head()?.target(),
        Some(fixture.c0)
    );
    assert_eq!(origin.refname_to_id("refs/heads/main")?, fixture.c0);
    fs::write(&path, b"reviewed\r\n")?;
    let data = expect_binary_success(&publish()?, "approved submit")?;
    let tip = origin.refname_to_id("refs/heads/main")?;
    assert_eq!(submit_record(&data)?["commit"], tip.to_string());
    assert_eq!(
        submit_record(&data)?["committedPaths"],
        serde_json::json!(["[v1].txt"])
    );
    assert_eq!(
        origin.find_commit(tip)?.tree_id().to_string(),
        preview["tree"]
    );
    Ok(())
}

#[test]
fn files_push_preview_supplies_scoped_submit_leases() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    fs::write(client.join("[v1].txt"), b"publish\n")?;
    fs::write(client.join("v.txt"), b"leave pending\n")?;
    let paths = b"[v1].txt\0";
    let preview = expect_binary_success(
        &run_sd(
            &client,
            &["files", "-s", "-p", "-f", "-", "-0"],
            Some(paths),
        )?,
        "literal publication preview",
    )?;
    assert_eq!(preview["head"], fixture.c0.to_string());
    assert_eq!(preview["remoteTip"], fixture.c0.to_string());
    assert_eq!(preview["files"].as_array().ok_or("files")?.len(), 1);
    assert_eq!(preview["files"][0]["path"], "[v1].txt");
    assert_eq!(
        preview["files"][0]["owners"],
        serde_json::json!(["default"])
    );
    let binding = format!(
        "{}/{}",
        preview["remote"].as_str().ok_or("remote")?,
        preview["remoteBranch"].as_str().ok_or("branch")?
    );
    let submitted = run_sd(
        &client,
        &[
            "submit",
            "-d",
            "publish literal",
            "-p",
            "-f",
            "-",
            "-0",
            "-s",
            preview["head"].as_str().ok_or("head")?,
            "-e",
            preview["remoteTip"].as_str().ok_or("tip")?,
            "-b",
            &binding,
            "-E",
            preview["pushEndpointId"].as_str().ok_or("endpoint")?,
        ],
        Some(paths),
    )?;
    let data = expect_binary_success(&submitted, "guarded literal publication")?;
    let record = submit_record(&data)?;
    assert_eq!(record["committedPaths"], serde_json::json!(["[v1].txt"]));
    let origin = Repository::open_bare(&fixture.origin)?;
    assert_eq!(
        record["commit"],
        origin.refname_to_id("refs/heads/main")?.to_string()
    );
    Ok(())
}

#[test]
fn submit_with_leased_push_pushes_and_attaches_push_payload(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    fs::write(client.join("a.txt"), b"modified\n")?;

    let c0 = fixture.c0.to_string();
    let submitted = run_sd(
        &client,
        &[
            "submit",
            "-d",
            "push it",
            "-p",
            "-e",
            c0.as_str(),
            "-b",
            "origin/main",
            "a.txt",
        ],
        None,
    )?;
    let data = expect_binary_success(&submitted, "submit with leased push")?;
    let record = submit_record(&data)?;
    assert_eq!(
        record["parents"],
        serde_json::json!([fixture.c0.to_string()])
    );
    assert_eq!(record["committedPaths"], serde_json::json!(["a.txt"]));

    let repository = Repository::open(&client).map_err(io::Error::other)?;
    let new_sha = repository.head()?.peel_to_commit()?.id();
    assert_eq!(
        record["push"]["remote"],
        serde_json::json!("origin"),
        "submit push payload must name origin"
    );
    assert_eq!(
        record["push"]["branch"],
        serde_json::json!("main"),
        "submit push payload must name main"
    );
    assert_eq!(
        record["push"]["commit"],
        serde_json::json!(new_sha.to_string()),
        "submit push payload must attach the new commit"
    );

    let bare = Repository::open_bare(&fixture.origin).map_err(io::Error::other)?;
    assert_eq!(
        bare.refname_to_id("refs/heads/main")
            .map_err(io::Error::other)?,
        new_sha,
        "bare origin main must advance to the submitted commit"
    );

    Ok(())
}

#[test]
fn submit_push_binding_mismatch_fails_before_creating_local_commit(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    fs::write(client.join("a.txt"), b"dirty\n")?;

    let mismatched = run_sd(
        &client,
        &["submit", "-d", "bad", "-p", "-b", "origin/wrong", "a.txt"],
        None,
    )?;
    assert_eq!(
        mismatched.status.code(),
        Some(1),
        "submit push binding mismatch must exit 1"
    );
    let mismatch_stdout = String::from_utf8_lossy(&mismatched.stdout);
    assert!(
        mismatch_stdout.contains("binding mismatch"),
        "submit -b mismatch must report binding mismatch in its JSON error: {mismatch_stdout}"
    );

    let repository = Repository::open(&client).map_err(io::Error::other)?;
    assert_eq!(
        repository.head()?.peel_to_commit()?.id(),
        fixture.c0,
        "binding mismatch must leave HEAD at c0"
    );

    let opened = render_at(&client, ["opened", "-c", "default"]);
    let opened_data = expect_success_json(&opened, "opened after mismatch")?;
    assert_eq!(
        collect_opened_paths(&opened_data),
        BTreeSet::from(["a.txt".to_owned()]),
        "binding mismatch must leave a.txt opened"
    );

    let c0 = fixture.c0.to_string();
    let e_without_p = run_sd(
        &client,
        &["submit", "-d", "bad", "-e", c0.as_str(), "a.txt"],
        None,
    )?;
    assert_eq!(
        e_without_p.status.code(),
        Some(1),
        "sd submit -e without -p must exit 1"
    );

    let b_without_p = run_sd(
        &client,
        &["submit", "-d", "bad", "-b", "origin/main", "a.txt"],
        None,
    )?;
    assert_eq!(
        b_without_p.status.code(),
        Some(1),
        "sd submit -b without -p must exit 1"
    );

    Ok(())
}

#[test]
fn push_preview_resolves_live_remote_tip_and_absent_branch(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();

    let bare = Repository::open_bare(&fixture.origin).map_err(io::Error::other)?;
    let base_commit = bare.find_commit(fixture.c0).map_err(io::Error::other)?;
    let base_tree = base_commit.tree().map_err(io::Error::other)?;
    let remote_blob = bare
        .blob(b"advanced remote tip\n")
        .map_err(io::Error::other)?;
    let mut tree_builder = bare
        .treebuilder(Some(&base_tree))
        .map_err(io::Error::other)?;
    tree_builder
        .insert("a.txt", remote_blob, 0o100644)
        .map_err(io::Error::other)?;
    let new_tree_id = tree_builder.write().map_err(io::Error::other)?;
    drop(tree_builder);
    let new_tree = bare.find_tree(new_tree_id).map_err(io::Error::other)?;
    let signature = Signature::now("Soda Rotunda Remote", "rotunda-remote@example.invalid")
        .map_err(io::Error::other)?;
    let new_origin_oid = bare
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "advance origin main live",
            &new_tree,
            &[&base_commit],
        )
        .map_err(io::Error::other)?;
    drop(new_tree);
    drop(base_tree);
    drop(base_commit);
    drop(bare);

    let client_repository = Repository::open(&client).map_err(io::Error::other)?;
    assert_eq!(
        client_repository
            .refname_to_id("refs/remotes/origin/main")
            .map_err(io::Error::other)?,
        fixture.c0,
        "the local origin/main tracking ref must remain stale"
    );
    drop(client_repository);

    let preview = render_at(&client, ["push", "-n"]);
    let preview_data = expect_success_json(&preview, "push preview")?;
    let preview_item = preview_data
        .as_array()
        .and_then(|items| items.first())
        .ok_or_else(|| io::Error::other("push preview data must be a non-empty array"))?;
    assert_eq!(
        preview_item["remoteTip"],
        serde_json::json!(new_origin_oid.to_string())
    );
    assert_eq!(preview_item["behind"], serde_json::json!(1));
    assert_eq!(preview_item["branch"], serde_json::json!("main"));
    assert_eq!(preview_item["upstream"], serde_json::json!("origin/main"));

    let absent_binding = render_at(&client, ["push", "-n", "-b", "origin/other"]);
    assert_ne!(
        absent_binding.exit_code, SUCCESS_EXIT_CODE,
        "push preview with an absent binding must fail"
    );

    let help = render_at(&client, ["help", "push"]);
    let help_text = format!("{}{}", help.stdout, help.stderr).to_ascii_lowercase();
    assert!(
        help_text.contains("live"),
        "sd help push must mention live remote tip resolution: {help_text}"
    );
    let schema = render_at(&client, ["schema", "push"]);
    let schema_text = format!("{}{}", schema.stdout, schema.stderr).to_ascii_lowercase();
    assert!(
        schema_text.contains("live"),
        "sd schema push must mention live remote tip resolution: {schema_text}"
    );

    let created = render_at(&client, ["stream", "create", "feat"]);
    let _ = expect_success_json(&created, "create feat stream")?;
    let bound = render_at(&client, ["stream", "bind", "origin/new-branch"]);
    let _ = expect_success_json(&bound, "bind absent new-branch")?;
    let absent_preview = render_at(&client, ["push", "-n"]);
    let absent_data = expect_success_json(&absent_preview, "absent branch push preview")?;
    let absent_item = absent_data
        .as_array()
        .and_then(|items| items.first())
        .ok_or_else(|| io::Error::other("absent push preview data must be a non-empty array"))?;
    assert!(
        absent_item.get("remoteTip").is_none() || absent_item["remoteTip"].is_null(),
        "absent remote branch must not report an existing remoteTip: {absent_item}"
    );
    assert_eq!(absent_item["status"], serde_json::json!("preview"));
    assert_eq!(
        absent_item["upstream"],
        serde_json::json!("origin/new-branch")
    );

    Ok(())
}

#[test]
fn endpoint_lease_rejects_equal_tip_redirect_before_push() -> Result<(), Box<dyn std::error::Error>>
{
    check_equal_tip_redirect(false)
}

#[test]
fn endpoint_lease_rejects_equal_tip_redirect_before_submit(
) -> Result<(), Box<dyn std::error::Error>> {
    check_equal_tip_redirect(true)
}

fn check_equal_tip_redirect(submit: bool) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    let other = fixture.root.join("other.git");
    let redirected = git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.origin.to_string_lossy().as_ref(), &other)?;
    let repository = Repository::open(&client)?;
    fs::write(client.join("a.txt"), b"selected edit\n")?;
    if !submit {
        expect_binary_success(
            &run_sd(&client, &["submit", "-d", "outgoing", "a.txt"], None)?,
            "create unpublished commit",
        )?;
    }
    let history = expect_success_json(&render_at(&client, ["history", "-o"]), "inspect A")?;
    let id = history["pushEndpointId"]
        .as_str()
        .ok_or("missing live endpoint ID")?;
    let preview = expect_success_json(&render_at(&client, ["push", "-n"]), "preview A")?;
    assert_eq!(preview[0]["pushEndpointId"], id);
    let head = repository.head()?.peel_to_commit()?.id();
    let source = head.to_string();
    let tip = fixture.c0.to_string();
    let mut args = if submit {
        vec!["submit", "-p", "-d", "publish", "a.txt"]
    } else {
        vec!["push"]
    };
    args.extend(["-s", &source, "-e", &tip, "-b", "origin/main", "-E", id]);
    repository.remote_set_pushurl("origin", Some(&other.to_string_lossy().replace('\\', "/")))?;
    let output = run_sd(&client, &args, None)?;
    let response: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(output.status.code(), Some(1), "{response}");
    assert!(
        response["error"]
            .as_str()
            .is_some_and(|e| e.contains("push endpoint mismatch")),
        "{response}"
    );
    assert!(response["detail"]["submit"].is_null());
    assert_eq!(repository.refname_to_id("HEAD")?, head);
    let inspected = Repository::open_bare(&fixture.origin)?;
    assert_eq!(inspected.refname_to_id("refs/heads/main")?, fixture.c0);
    assert_eq!(redirected.refname_to_id("refs/heads/main")?, fixture.c0);
    if submit {
        let opened = expect_success_json(&render_at(&client, ["opened"]), "pending edit")?;
        assert_eq!(
            collect_opened_paths(&opened),
            BTreeSet::from(["a.txt".to_owned()])
        );
    }
    repository.remote_set_pushurl("origin", None)?;
    expect_binary_success(&run_sd(&client, &args, None)?, "publish to inspected A")?;
    let published = inspected.refname_to_id("refs/heads/main")?;
    assert_ne!(published, fixture.c0);
    assert_eq!(published, repository.refname_to_id("HEAD")?);
    assert_eq!(redirected.refname_to_id("refs/heads/main")?, fixture.c0);
    Ok(())
}

#[test]
fn endpoint_lease_rechecks_after_submit_hooks() -> Result<(), Box<dyn std::error::Error>> {
    for (name, expected_phases) in [
        ("pre-commit", "pre-commit\n"),
        ("reference-transaction", "prepared\naborted\n"),
        ("pre-push", "origin\n"),
    ] {
        let fixture = RotundaRemoteFixture::new()?;
        let client = fixture.client();
        let repository = Repository::open(&client)?;
        let redirected = git2::build::RepoBuilder::new().bare(true).clone(
            fixture.origin.to_string_lossy().as_ref(),
            &fixture.root.join("other.git"),
        )?;
        let preview = expect_success_json(&render_at(&client, ["push", "-n"]), "preview A")?;
        let id = preview[0]["pushEndpointId"]
            .as_str()
            .ok_or("missing endpoint ID")?;
        fs::write(client.join("a.txt"), b"selected edit\n")?;
        let hook = repository.path().join("hooks").join(name);
        fs::write(
            &hook,
            br#"#!/bin/sh
printf '%s\n' "${1:-pre-commit}" >> .git/endpoint-phases
if [ "$1" != aborted ] && [ "$1" != committed ]; then
    printf '\n[remote "origin"]\n\tpushurl = ../other.git\n' >> .git/config
fi
"#,
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
        }
        let output = run_sd(
            &client,
            &["submit", "-p", "-E", id, "-d", "guard", "a.txt"],
            None,
        )?;
        let response: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(output.status.code(), Some(1), "{name}: {response}");
        let head = repository.refname_to_id("HEAD")?;
        let phases = repository.path().join("endpoint-phases");
        assert_eq!(fs::read_to_string(&phases)?, expected_phases, "{response}");
        if name != "pre-push" {
            assert_eq!(head, fixture.c0, "{response}");
            assert!(
                response["error"]
                    .as_str()
                    .is_some_and(|e| e.contains("push endpoint mismatch")),
                "{response}"
            );
            assert!(response["detail"]["submit"].is_null());
        } else {
            assert_ne!(head, fixture.c0);
            assert_eq!(response["detail"]["submit"]["commit"], head.to_string());
            assert!(
                response["error"]
                    .as_str()
                    .is_some_and(|e| e.contains("push endpoint changed")),
                "{response}"
            );
        }
        assert_eq!(
            Repository::open_bare(&fixture.origin)?.refname_to_id("refs/heads/main")?,
            fixture.c0
        );
        assert_eq!(redirected.refname_to_id("refs/heads/main")?, fixture.c0);
    }
    Ok(())
}

#[test]
fn relay_publish_endpoint_uses_push_endpoint() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    let second = fixture.root.join("push.git");
    let second_bare = git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.origin.to_string_lossy().as_ref(), &second)?;
    let push_tip = second_bare.refname_to_id("refs/heads/main")?;
    drop(second_bare);

    let origin_bare = Repository::open_bare(&fixture.origin)?;
    let origin_c0 = origin_bare.find_commit(fixture.c0)?;
    let origin_tree = origin_c0.tree()?;
    let fetch_signature = Signature::now("Soda Rotunda Fetch", "rotunda-fetch@example.invalid")?;
    let fetch_oid = origin_bare.commit(
        Some("refs/heads/main"),
        &fetch_signature,
        &fetch_signature,
        "advance configured fetch destination",
        &origin_tree,
        &[&origin_c0],
    )?;
    drop(origin_tree);
    drop(origin_c0);
    drop(origin_bare);

    fs::write(client.join("a.txt"), b"outgoing edit\n")?;
    let submitted = run_sd(
        &client,
        &["submit", "-d", "outgoing publish endpoint edit", "a.txt"],
        None,
    )?;
    let _ = expect_binary_success(&submitted, "submit outgoing endpoint edit")?;
    let outgoing_repository = Repository::open(&client)?;
    let outgoing_oid = outgoing_repository.head()?.peel_to_commit()?.id();
    let second_text = second.to_string_lossy().replace('\\', "/");
    outgoing_repository.remote_set_pushurl("origin", Some(second_text.as_str()))?;
    drop(outgoing_repository);

    let preview = render_at(&client, ["push", "-n", "-b", "origin/main"]);
    let preview_data = expect_success_json(&preview, "push endpoint preview")?;
    let preview_item = preview_data
        .as_array()
        .and_then(|items| items.first())
        .ok_or_else(|| io::Error::other("push endpoint preview missing its record"))?;

    let history = render_at(&client, ["history", "-o", "-b", "origin/main"]);
    let history_data = expect_success_json(&history, "push endpoint history")?;
    let recovery = expect_binary_success(
        &run_sd(
            &client,
            &["files", "-s", "-p", "-B", "-H", "-f", "-", "-0"],
            Some(b"a.txt\0b.txt\0"),
        )?,
        "combined recovery",
    )?;
    assert_eq!(recovery["commits"], history_data["commits"]);
    assert_eq!(recovery["remoteTip"], push_tip.to_string());
    assert_eq!(recovery["destinationExists"], true);
    assert_eq!(recovery["files"][0]["matchesRemoteTip"], false);
    assert_eq!(recovery["pushEndpointId"], history_data["pushEndpointId"]);
    let history_commits = history_data["commits"]
        .as_array()
        .ok_or_else(|| io::Error::other("push endpoint history missing commits"))?;
    let stale_repository = Repository::open(&client)?;
    let stale_oid = stale_repository.refname_to_id("refs/remotes/origin/main")?;
    drop(stale_repository);
    let push_tip_text = push_tip.to_string();
    let outgoing_oid_text = outgoing_oid.to_string();
    let preview_endpoint = preview_item["pushEndpoint"].as_str();
    let history_endpoint = history_data["pushEndpoint"].as_str();
    let preview_tip = preview_item["remoteTip"].as_str();
    let history_tip = history_data["base"].as_str();
    let history_has_outgoing = history_commits
        .iter()
        .any(|record| record["commit"].as_str() == Some(outgoing_oid_text.as_str()));
    let first_behavior = preview_tip == Some(push_tip_text.as_str())
        && history_tip == Some(push_tip_text.as_str())
        && history_has_outgoing
        && preview_endpoint == Some(second_text.as_str())
        && history_endpoint == Some(second_text.as_str())
        && stale_oid == fixture.c0
        && push_tip == fixture.c0
        && fetch_oid != fixture.c0;

    let configured_repository = Repository::open(&client)?;
    {
        let mut config = configured_repository.config()?;
        config.set_str(
            "remote.origin.pushurl",
            &fixture.origin.to_string_lossy().replace('\\', "/"),
        )?;
        config.set_multivar("remote.origin.pushurl", "^$", second_text.as_str())?;
    }
    drop(configured_repository);

    let preview_ambiguous = run_sd(&client, &["push", "-n", "-b", "origin/main"], None)?;
    let history_ambiguous = run_sd(&client, &["history", "-o", "-b", "origin/main"], None)?;
    let preview_error = format!(
        "{}{}",
        String::from_utf8_lossy(&preview_ambiguous.stdout),
        String::from_utf8_lossy(&preview_ambiguous.stderr)
    );
    let history_error = format!(
        "{}{}",
        String::from_utf8_lossy(&history_ambiguous.stdout),
        String::from_utf8_lossy(&history_ambiguous.stderr)
    );
    let preview_json_error = serde_json::from_slice::<Value>(&preview_ambiguous.stdout)
        .ok()
        .is_some_and(|value| value.get("ok") == Some(&Value::Bool(false)));
    let history_json_error = serde_json::from_slice::<Value>(&history_ambiguous.stdout)
        .ok()
        .is_some_and(|value| value.get("ok") == Some(&Value::Bool(false)));
    let preview_is_error = preview_json_error
        && preview_ambiguous.status.code() == Some(1)
        && preview_error
            .contains("publish inspection must use exactly one effective push endpoint");
    let history_is_error = history_json_error
        && history_ambiguous.status.code() == Some(1)
        && history_error
            .contains("publish inspection must use exactly one effective push endpoint");

    assert!(
        first_behavior && preview_is_error && history_is_error,
        "publish inspection must use exactly one effective push endpoint; preview remoteTip={preview_tip:?}, pushEndpoint={preview_endpoint:?}; history base={history_tip:?}, pushEndpoint={history_endpoint:?}; pushTip={push_tip_text}, fetchTip={fetch_oid}, outgoingCommit={outgoing_oid_text}, staleTracking={stale_oid}"
    );

    Ok(())
}

#[test]
fn history_outgoing_full_history_includes_merge_side_branch_and_content_hashes(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    let client_repository = Repository::open(&client).map_err(io::Error::other)?;
    let base_commit = client_repository
        .find_commit(fixture.c0)
        .map_err(io::Error::other)?;
    let base_tree = base_commit.tree().map_err(io::Error::other)?;

    let secret_blob = client_repository
        .blob(b"line1\nline2\n")
        .map_err(io::Error::other)?;
    let binary_blob = client_repository
        .blob(&[0xff, 0x00, 0x0a])
        .map_err(io::Error::other)?;
    let mut side_directory = client_repository
        .treebuilder(None)
        .map_err(io::Error::other)?;
    side_directory
        .insert("secret.txt", secret_blob, 0o100644)
        .map_err(io::Error::other)?;
    side_directory
        .insert("bin.dat", binary_blob, 0o100644)
        .map_err(io::Error::other)?;
    let side_directory_id = side_directory.write().map_err(io::Error::other)?;
    drop(side_directory);
    let mut side_builder = client_repository
        .treebuilder(Some(&base_tree))
        .map_err(io::Error::other)?;
    side_builder
        .insert("side", side_directory_id, 0o040000)
        .map_err(io::Error::other)?;
    let side_tree_id = side_builder.write().map_err(io::Error::other)?;
    drop(side_builder);
    let side_tree = client_repository
        .find_tree(side_tree_id)
        .map_err(io::Error::other)?;
    let signature = Signature::now("Soda Rotunda Remote", "rotunda-remote@example.invalid")
        .map_err(io::Error::other)?;
    let side_oid = client_repository
        .commit(
            None,
            &signature,
            &signature,
            "side branch commit",
            &side_tree,
            &[&base_commit],
        )
        .map_err(io::Error::other)?;
    let side_commit = client_repository
        .find_commit(side_oid)
        .map_err(io::Error::other)?;

    let merge_oid = client_repository
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "merge side branch",
            &base_tree,
            &[&base_commit, &side_commit],
        )
        .map_err(io::Error::other)?;
    drop(side_tree);
    drop(base_tree);
    drop(side_commit);
    drop(base_commit);

    let merge_commit = client_repository
        .find_commit(merge_oid)
        .map_err(io::Error::other)?;
    client_repository
        .reset(merge_commit.as_object(), git2::ResetType::Hard, None)
        .map_err(io::Error::other)?;
    drop(merge_commit);
    drop(client_repository);

    let history = render_at(&client, ["history", "-o"]);
    let data = expect_success_json(&history, "full outgoing history")?;
    assert_eq!(data["head"], serde_json::json!(merge_oid.to_string()));
    assert_eq!(data["base"], serde_json::json!(fixture.c0.to_string()));
    assert_eq!(data["fullHistory"], serde_json::json!(true));
    assert_eq!(data["remote"], serde_json::json!("origin"));
    assert_eq!(data["remoteBranch"], serde_json::json!("main"));

    let commits = data["commits"]
        .as_array()
        .ok_or_else(|| io::Error::other("history data.commits must be an array"))?;

    fn commit_oid(record: &Value) -> Option<&str> {
        for key in ["oid", "sha", "id", "commit"] {
            if let Some(value) = record.get(key).and_then(Value::as_str) {
                return Some(value);
            }
        }
        None
    }

    fn find_commit<'a>(commits: &'a [Value], oid: &str) -> Option<&'a Value> {
        commits
            .iter()
            .find(|record| commit_oid(record) == Some(oid))
    }

    let side_record = find_commit(commits, &side_oid.to_string())
        .ok_or_else(|| io::Error::other(format!("history omitted side commit {side_oid}")))?;
    let merge_record = find_commit(commits, &merge_oid.to_string())
        .ok_or_else(|| io::Error::other(format!("history omitted merge commit {merge_oid}")))?;
    assert_eq!(
        merge_record["parents"],
        serde_json::json!([fixture.c0.to_string(), side_oid.to_string()])
    );

    let side_files = side_record["files"]
        .as_array()
        .ok_or_else(|| io::Error::other("side commit data.files must be an array"))?;
    let secret = side_files
        .iter()
        .find(|file| file["path"] == serde_json::json!("side/secret.txt"))
        .ok_or_else(|| io::Error::other("side/secret.txt missing from side commit"))?;
    assert_eq!(secret["status"], serde_json::json!("added"));
    let secret_blob_oid = secret["blobOid"]
        .as_str()
        .ok_or_else(|| io::Error::other("side/secret.txt blobOid missing"))?;
    assert_eq!(secret_blob_oid.len(), 40);
    assert!(secret_blob_oid.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(
        secret["sha256"],
        serde_json::json!(sha256_hex(b"line1\nline2\n"))
    );
    assert_eq!(
        secret["crlfSha256"],
        serde_json::json!(sha256_hex(b"line1\r\nline2\r\n"))
    );

    let binary = side_files
        .iter()
        .find(|file| file["path"] == serde_json::json!("side/bin.dat"))
        .ok_or_else(|| io::Error::other("side/bin.dat missing from side commit"))?;
    assert_eq!(binary["status"], serde_json::json!("added"));
    let binary_blob_oid = binary["blobOid"]
        .as_str()
        .ok_or_else(|| io::Error::other("side/bin.dat blobOid missing"))?;
    assert_eq!(binary_blob_oid.len(), 40);
    assert!(binary_blob_oid.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(
        binary["sha256"],
        serde_json::json!(sha256_hex(&[0xff, 0x00, 0x0a]))
    );
    assert!(binary.get("crlfSha256").is_none());

    let line_history = render_at(&client, ["history", "-o", "-l"]);
    let line_data = expect_success_json(&line_history, "line-history outgoing history")?;
    let line_commits = line_data["commits"]
        .as_array()
        .ok_or_else(|| io::Error::other("line history data.commits must be an array"))?;

    let range_history = render_at(
        &client,
        ["history", "-o", "-r", fixture.c0.to_string().as_str()],
    );
    let range_data = expect_success_json(&range_history, "range outgoing history")?;
    let range_commits = range_data["commits"]
        .as_array()
        .ok_or_else(|| io::Error::other("range history data.commits must be an array"))?;

    let collect = |items: &[Value]| {
        items
            .iter()
            .filter_map(commit_oid)
            .map(str::to_owned)
            .collect::<BTreeSet<String>>()
    };
    let expected_commits = BTreeSet::from([merge_oid.to_string(), side_oid.to_string()]);
    assert_eq!(collect(commits), expected_commits);
    assert_eq!(collect(line_commits), expected_commits);
    assert_eq!(collect(range_commits), expected_commits);

    Ok(())
}

#[test]
fn history_outgoing_supports_path_list_stdin_binding_guard_and_none_base(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();
    fs::create_dir_all(client.join("docs"))?;
    fs::write(client.join("docs/[v1].md"), b"alpha\n")?;
    let commit_one = run_sd(&client, &["submit", "-d", "add literal filename"], None)?;
    let _ = expect_binary_success(&commit_one, "submit literal filename")?;

    fs::write(client.join("other.txt"), b"beta\n")?;
    let commit_two = run_sd(&client, &["submit", "-d", "add other file"], None)?;
    let _ = expect_binary_success(&commit_two, "submit other filename")?;

    let filtered = render_at_with_stdin(
        &client,
        &["history", "-o", "-f", "-", "-0"],
        b"docs/[v1].md\0",
    )?;
    let filtered_data = expect_success_json(&filtered, "literal history path filter")?;
    let filtered_commits = filtered_data["commits"]
        .as_array()
        .ok_or_else(|| io::Error::other("filtered data.commits must be an array"))?;
    assert_eq!(filtered_commits.len(), 1);
    let filtered_files = filtered_commits[0]["files"]
        .as_array()
        .ok_or_else(|| io::Error::other("filtered commit files must be an array"))?;
    assert_eq!(filtered_files.len(), 1);
    assert_eq!(filtered_files[0]["path"], serde_json::json!("docs/[v1].md"));

    let none_history = render_at(&client, ["history", "-o", "-r", "none"]);
    let none_data = expect_success_json(&none_history, "history with no base")?;
    assert_eq!(none_data["base"], Value::Null);
    let none_commits = none_data["commits"]
        .as_array()
        .ok_or_else(|| io::Error::other("none-base data.commits must be an array"))?;
    assert!(
        none_commits.len() >= 3,
        "none base must include the initial root and both submit commits"
    );

    let wrong_binding = run_sd(&client, &["history", "-o", "-b", "origin/wrong"], None)?;
    assert_ne!(
        wrong_binding.status.code(),
        Some(SUCCESS_EXIT_CODE as i32),
        "history binding mismatch must fail"
    );
    let binding_error = format!(
        "{}{}",
        String::from_utf8_lossy(&wrong_binding.stdout),
        String::from_utf8_lossy(&wrong_binding.stderr)
    );
    assert!(
        binding_error.contains("binding mismatch"),
        "history -b mismatch must mention binding mismatch: {binding_error}"
    );

    Ok(())
}

#[test]
fn files_status_reports_tracked_ignored_opened_changelist_and_stdin_literals(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();

    fs::write(client.join(".gitignore"), b"*.log\n")?;
    fs::create_dir_all(client.join("docs"))?;
    fs::write(client.join("docs/[v1].md"), b"clean\n")?;
    let submitted = run_sd(
        &client,
        &[
            "submit",
            "-d",
            "add ignore and tracked literal path",
            ".gitignore",
            "docs/[v1].md",
        ],
        None,
    )?;
    let _ = expect_binary_success(&submitted, "submit files status baseline")?;
    let pushed = run_sd(&client, &["push"], None)?;
    let _ = expect_binary_success(&pushed, "push files status baseline")?;

    fs::write(client.join("debug.log"), b"ignored\n")?;
    fs::write(client.join("new.txt"), b"new\n")?;
    fs::write(client.join("a.txt"), b"dirty\n")?;

    let changed = render_at(&client, ["change", "feat-cl"]);
    let _ = expect_success_json(&changed, "create feat-cl")?;
    let assigned = run_sd(&client, &["assign", "-c", "feat-cl", "a.txt"], None)?;
    let _ = expect_binary_success(&assigned, "assign a.txt to feat-cl")?;

    let status = render_at_with_stdin(
        &client,
        &["files", "-s", "-f", "-", "-0"],
        b"docs/[v1].md\0debug.log\0new.txt\0a.txt\0missing.txt\0",
    )?;
    let data = expect_success_json(&status, "files status literal stdin paths")?;
    let items = data
        .as_array()
        .ok_or_else(|| io::Error::other("files status data must be an array"))?;
    assert_eq!(items.len(), 5);

    let find = |path: &str| {
        items
            .iter()
            .find(|item| item["path"] == serde_json::json!(path))
            .ok_or_else(|| io::Error::other(format!("files status omitted {path}")))
    };

    assert_eq!(
        find("docs/[v1].md")?,
        &serde_json::json!({
            "path": "docs/[v1].md",
            "tracked": true,
            "ignored": false,
            "opened": false,
            "changelist": null,
            "remoteExists": null,
            "matchesRemoteTip": null
        })
    );
    assert_eq!(
        find("debug.log")?,
        &serde_json::json!({
            "path": "debug.log",
            "tracked": false,
            "ignored": true,
            "opened": false,
            "changelist": null,
            "remoteExists": null,
            "matchesRemoteTip": null
        })
    );
    assert_eq!(
        find("new.txt")?,
        &serde_json::json!({
            "path": "new.txt",
            "tracked": false,
            "ignored": false,
            "opened": true,
            "changelist": "default",
            "remoteExists": null,
            "matchesRemoteTip": null
        })
    );
    assert_eq!(
        find("a.txt")?,
        &serde_json::json!({
            "path": "a.txt",
            "tracked": true,
            "ignored": false,
            "opened": true,
            "changelist": "feat-cl",
            "remoteExists": null,
            "matchesRemoteTip": null
        })
    );
    assert_eq!(
        find("missing.txt")?,
        &serde_json::json!({
            "path": "missing.txt",
            "tracked": false,
            "ignored": false,
            "opened": false,
            "changelist": null,
            "remoteExists": null,
            "matchesRemoteTip": null
        })
    );

    Ok(())
}

#[test]
fn files_status_compares_against_live_remote_tip_explicit_rev_and_binding_guard(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = RotundaRemoteFixture::new()?;
    let client = fixture.client();

    fs::write(client.join("clean.txt"), b"v1\n")?;
    fs::write(client.join("ahead.txt"), b"v1\n")?;
    let submitted = run_sd(
        &client,
        &[
            "submit",
            "-d",
            "push clean and ahead baseline",
            "clean.txt",
            "ahead.txt",
        ],
        None,
    )?;
    let _ = expect_binary_success(&submitted, "submit remote-tip baseline")?;
    let pushed = run_sd(&client, &["push"], None)?;
    let _ = expect_binary_success(&pushed, "push remote-tip baseline")?;

    let client_repository = Repository::open(&client).map_err(io::Error::other)?;
    let pushed_oid = client_repository.head()?.peel_to_commit()?.id();
    drop(client_repository);

    fs::write(client.join("ahead.txt"), b"v2\n")?;
    let local_submit = run_sd(
        &client,
        &["submit", "-d", "locally advance ahead", "ahead.txt"],
        None,
    )?;
    let _ = expect_binary_success(&local_submit, "submit local ahead commit")?;

    let bare = Repository::open_bare(&fixture.origin).map_err(io::Error::other)?;
    let base_commit = bare.find_commit(pushed_oid).map_err(io::Error::other)?;
    let base_tree = base_commit.tree().map_err(io::Error::other)?;
    let remote_blob = bare.blob(b"remote-v2\n").map_err(io::Error::other)?;
    let mut tree_builder = bare
        .treebuilder(Some(&base_tree))
        .map_err(io::Error::other)?;
    tree_builder
        .insert("clean.txt", remote_blob, 0o100644)
        .map_err(io::Error::other)?;
    let remote_tree_id = tree_builder.write().map_err(io::Error::other)?;
    drop(tree_builder);
    let remote_tree = bare.find_tree(remote_tree_id).map_err(io::Error::other)?;
    let signature = Signature::now("Soda Rotunda Remote", "rotunda-remote@example.invalid")
        .map_err(io::Error::other)?;
    let remote_oid = bare
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "advance origin clean.txt",
            &remote_tree,
            &[&base_commit],
        )
        .map_err(io::Error::other)?;
    drop(remote_tree);
    drop(base_tree);
    drop(base_commit);
    drop(bare);

    let live = render_at(
        &client,
        [
            "files",
            "-s",
            "-u",
            "-b",
            "origin/main",
            "clean.txt",
            "ahead.txt",
        ],
    );
    let live_data = expect_success_json(&live, "files status live remote tip")?;
    let live_items = live_data
        .as_array()
        .ok_or_else(|| io::Error::other("live files status data must be an array"))?;
    let clean_live = live_items
        .iter()
        .find(|item| item["path"] == serde_json::json!("clean.txt"))
        .ok_or_else(|| io::Error::other("live files status omitted clean.txt"))?;
    let ahead_live = live_items
        .iter()
        .find(|item| item["path"] == serde_json::json!("ahead.txt"))
        .ok_or_else(|| io::Error::other("live files status omitted ahead.txt"))?;
    assert_eq!(clean_live["remoteExists"], true);
    assert_eq!(clean_live["matchesRemoteTip"], serde_json::json!(false));
    assert_eq!(ahead_live["matchesRemoteTip"], serde_json::json!(false));

    let pushed_oid_text = pushed_oid.to_string();
    let explicit = render_at(
        &client,
        [
            "files",
            "-s",
            "-r",
            pushed_oid_text.as_str(),
            "clean.txt",
            "ahead.txt",
        ],
    );
    let explicit_data = expect_success_json(&explicit, "files status explicit rev")?;
    let explicit_items = explicit_data
        .as_array()
        .ok_or_else(|| io::Error::other("explicit files status data must be an array"))?;
    let clean_explicit = explicit_items
        .iter()
        .find(|item| item["path"] == serde_json::json!("clean.txt"))
        .ok_or_else(|| io::Error::other("explicit files status omitted clean.txt"))?;
    let ahead_explicit = explicit_items
        .iter()
        .find(|item| item["path"] == serde_json::json!("ahead.txt"))
        .ok_or_else(|| io::Error::other("explicit files status omitted ahead.txt"))?;
    assert_eq!(clean_explicit["matchesRemoteTip"], serde_json::json!(true));
    assert_eq!(ahead_explicit["matchesRemoteTip"], serde_json::json!(false));

    let none = render_at(&client, ["files", "-s", "-r", "none", "clean.txt"]);
    let none_data = expect_success_json(&none, "files status none rev")?;
    let none_items = none_data
        .as_array()
        .ok_or_else(|| io::Error::other("none files status data must be an array"))?;
    let clean_none = none_items
        .iter()
        .find(|item| item["path"] == serde_json::json!("clean.txt"))
        .ok_or_else(|| io::Error::other("none files status omitted clean.txt"))?;
    assert_eq!(clean_none["matchesRemoteTip"], serde_json::json!(false));

    let wrong_binding = run_sd(
        &client,
        &["files", "-s", "-u", "-b", "origin/wrong", "clean.txt"],
        None,
    )?;
    assert_ne!(
        wrong_binding.status.code(),
        Some(SUCCESS_EXIT_CODE as i32),
        "files status binding mismatch must fail"
    );
    let binding_error = format!(
        "{}{}",
        String::from_utf8_lossy(&wrong_binding.stdout),
        String::from_utf8_lossy(&wrong_binding.stderr)
    );
    assert!(
        binding_error.contains("binding mismatch"),
        "files -b mismatch must mention binding mismatch: {binding_error}"
    );

    let bare = Repository::open_bare(&fixture.origin).map_err(io::Error::other)?;
    assert_eq!(
        bare.refname_to_id("refs/heads/main")
            .map_err(io::Error::other)?,
        remote_oid,
        "test setup must advance bare origin main"
    );

    Ok(())
}
