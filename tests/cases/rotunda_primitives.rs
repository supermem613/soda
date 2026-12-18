use git2::{Oid, Repository, RepositoryInitOptions, Signature};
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

        git2::build::RepoBuilder::new()
            .clone(origin.to_string_lossy().as_ref(), &client)
            .map_err(io::Error::other)?;
        let client_repository = Repository::open(&client).map_err(io::Error::other)?;
        {
            let mut config = client_repository.config().map_err(io::Error::other)?;
            config
                .set_str("user.name", "Soda Rotunda Remote")
                .map_err(io::Error::other)?;
            config
                .set_str("user.email", "rotunda-remote@example.invalid")
                .map_err(io::Error::other)?;
            config
                .set_bool("core.autocrlf", false)
                .map_err(io::Error::other)?;
        }
        drop(client_repository);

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

        Ok(Self {
            root,
            origin,
            c0,
            cleanup_complete: false,
        })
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
