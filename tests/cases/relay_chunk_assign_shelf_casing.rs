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
            std::env::temp_dir().join(format!("soda-relay-chunk-shelf-casing-{}", Uuid::new_v4()));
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
                "Create relay chunk and shelf fixture",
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

fn expect_failure_json(output: &CliOutput, command: &str) -> Value {
    assert_ne!(
        output.exit_code, SUCCESS_EXIT_CODE,
        "{command} unexpectedly succeeded\nstdout:\n{}\nstderr:\n{}",
        output.stdout, output.stderr
    );
    let response: Value = serde_json::from_str(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{command} emitted invalid failure JSON: {error}\n{}",
            output.stdout
        )
    });
    assert_eq!(
        response["ok"],
        Value::Bool(false),
        "{command} did not emit a failing CLI envelope: {}",
        output.stdout
    );
    response
}

fn response_data(response: &Value) -> &Value {
    response
        .get("data")
        .expect("successful CLI envelope must contain data")
}

fn array_field<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn chunk_records(value: &Value) -> Vec<&Value> {
    fn search(value: &Value) -> Vec<&Value> {
        match value {
            Value::Array(array) => {
                if !array.is_empty()
                    && array.iter().all(|record| {
                        record.is_object()
                            && record.get("cl").is_some()
                            && record.get("path").is_some()
                    })
                {
                    array.iter().collect()
                } else {
                    array.iter().flat_map(search).collect()
                }
            }
            Value::Object(object) => object.values().flat_map(search).collect(),
            _ => Vec::new(),
        }
    }

    search(value)
}

fn head_file(root: &Path, relative: &str) -> String {
    let repository = Repository::open(root).expect("open fixture repository");
    let commit = repository
        .head()
        .expect("fixture HEAD exists")
        .peel_to_commit()
        .expect("fixture HEAD is a commit");
    let tree = commit.tree().expect("HEAD commit has a tree");
    let entry = tree
        .get_path(Path::new(relative))
        .expect("HEAD tree contains requested file");
    let object = entry
        .to_object(&repository)
        .expect("requested HEAD tree object exists");
    let blob = object.as_blob().expect("requested HEAD entry is a blob");
    String::from_utf8(blob.content().to_vec()).expect("HEAD file is UTF-8")
}

fn rewrite_lines(content: &str, replacements: &[(&str, &str)]) -> String {
    let mut lines = content.lines().collect::<Vec<_>>();
    for (one_based, replacement) in replacements {
        let index = one_based.parse::<usize>().expect("line number") - 1;
        lines[index] = replacement;
    }
    format!("{}\n", lines.join("\n"))
}

fn rewrite_mixed_case_pending(value: &mut Value) -> bool {
    let mut rewrote = false;
    match value {
        Value::Object(object) => {
            let record_is_guide = object.iter().any(|(_, field)| {
                field.as_str().is_some_and(|text| {
                    text.eq_ignore_ascii_case("Docs/Guide.MD")
                        || text.eq_ignore_ascii_case("//Docs/Guide.MD")
                        || text.eq_ignore_ascii_case("//depot/Docs/Guide.MD")
                })
            });
            if record_is_guide {
                if let Some(workspace) = object.get_mut("workspacePath") {
                    *workspace = Value::String("docs/guide.md".to_string());
                    rewrote = true;
                }
                if let Some(depot) = object.get_mut("depotPath") {
                    *depot = Value::String("//depot/docs/guide.md".to_string());
                    rewrote = true;
                }
            }
            for child in object.values_mut() {
                rewrote |= rewrite_mixed_case_pending(child);
            }
        }
        Value::Array(array) => {
            for child in array {
                rewrote |= rewrite_mixed_case_pending(child);
            }
        }
        _ => {}
    }
    rewrote
}

#[test]
fn shelf_save_stale_chunk_refuses_without_publishing_orphan_shelf() {
    let alpha = "a1\na2\na3\na4\na5\na6\na7\na8\n";
    let fixture = TestRepository::new(&[("alpha.txt", alpha)]).expect("create stale shelf fixture");

    fs::write(
        fixture.root().join("alpha.txt"),
        rewrite_lines(alpha, &[("2", "stale_v1"), ("7", "default_F")]),
    )
    .expect("edit stale shelf source");

    let chunk = render_at(fixture.root(), ["chunk", "-c", "stale", "alpha.txt:2-2"]);
    expect_success_json(&chunk, "create stale chunk");

    fs::write(
        fixture.root().join("alpha.txt"),
        rewrite_lines(alpha, &[("7", "default_F")]),
    )
    .expect("restore stale chunk source");

    let shelf = render_at(fixture.root(), ["shelf", "save", "stale"]);
    expect_failure_json(&shelf, "save stale shelf");

    let disk = fs::read_to_string(fixture.root().join("alpha.txt"))
        .expect("read alpha.txt after stale shelf save");
    assert!(
        disk.contains("default_F"),
        "stale shelf save changed the worktree unexpectedly: {disk}"
    );

    let list_output = render_at(fixture.root(), ["shelf", "list"]);
    let list = expect_success_json(&list_output, "list shelves");
    let shelves = response_data(&list)
        .as_array()
        .expect("shelf list data must be an array");
    assert!(
        shelves.is_empty(),
        "stale shelf save published an orphan shelf: {shelves:?}"
    );

    fixture.cleanup().expect("clean up stale shelf fixture");
}

#[test]
fn assign_whole_file_clears_partial_chunk_ownership_before_submit() {
    let multi = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";
    let fixture =
        TestRepository::new(&[("multi.txt", multi)]).expect("create whole-file assign fixture");

    fs::write(
        fixture.root().join("multi.txt"),
        rewrite_lines(
            multi,
            &[("2", "l2_edit"), ("5", "l5_edit"), ("9", "l9_edit")],
        ),
    )
    .expect("edit all whole-file hunks");

    let partial = render_at(fixture.root(), ["chunk", "-c", "cl1", "multi.txt:5-5"]);
    expect_success_json(&partial, "assign partial multi.txt chunk");

    let assign = render_at(fixture.root(), ["assign", "-c", "cl1", "multi.txt"]);
    expect_success_json(&assign, "assign whole multi.txt");

    let submit = render_at(
        fixture.root(),
        ["submit", "-c", "cl1", "-d", "Submit all hunks"],
    );
    expect_success_json(&submit, "submit whole multi.txt");

    let committed = head_file(fixture.root(), "multi.txt");
    assert!(
        committed.contains("l2_edit")
            && committed.contains("l5_edit")
            && committed.contains("l9_edit"),
        "whole-file submit omitted hunks from HEAD: {committed}"
    );

    let status_output = render_at(fixture.root(), ["status"]);
    let status = expect_success_json(&status_output, "post-submit status");
    let files = array_field(response_data(&status), "files");
    assert_eq!(
        files.len(),
        0,
        "post-submit status should contain no files: {files:?}"
    );

    fixture
        .cleanup()
        .expect("clean up whole-file assign fixture");
}

#[test]
fn chunk_preserves_prior_named_owner_on_unselected_hunks() {
    let owner = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";
    let fixture = TestRepository::new(&[("owner.txt", owner)]).expect("create named-owner fixture");

    fs::write(
        fixture.root().join("owner.txt"),
        rewrite_lines(
            owner,
            &[("2", "l2_edit"), ("5", "l5_edit"), ("9", "l9_edit")],
        ),
    )
    .expect("edit named-owner hunks");

    let assign = render_at(fixture.root(), ["assign", "-c", "owner", "owner.txt"]);
    expect_success_json(&assign, "assign owner.txt");

    let before_output = render_at(fixture.root(), ["chunks", "owner.txt"]);
    let before = expect_success_json(&before_output, "list initial owner chunks");
    let before_chunks = chunk_records(response_data(&before));
    assert_eq!(
        before_chunks.len(),
        3,
        "owner.txt should expose 3 chunks: {before_chunks:?}"
    );
    assert!(
        before_chunks
            .iter()
            .all(|chunk| chunk["cl"].as_str() == Some("owner")),
        "every initial chunk should retain owner: {before_chunks:?}"
    );

    let slice = render_at(fixture.root(), ["chunk", "-c", "slice", "owner.txt:5-5"]);
    expect_success_json(&slice, "select middle named-owner chunk");

    let after_output = render_at(fixture.root(), ["chunks", "owner.txt"]);
    let after = expect_success_json(&after_output, "list split owner chunks");
    let after_chunks = chunk_records(response_data(&after));
    let owners = after_chunks
        .iter()
        .filter_map(|chunk| chunk["cl"].as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        owners,
        vec!["owner", "slice", "owner"],
        "named ownership was lost or replaced: {after_chunks:?}"
    );

    let submit = render_at(
        fixture.root(),
        ["submit", "-c", "owner", "-d", "Submit owner hunks"],
    );
    expect_success_json(&submit, "submit named owner");

    let committed = head_file(fixture.root(), "owner.txt");
    assert!(
        committed.contains("l2_edit"),
        "owner submit omitted line 2 from HEAD: {committed}"
    );
    assert!(
        committed.contains("l9_edit"),
        "owner submit omitted line 9 from HEAD: {committed}"
    );
    assert!(
        committed.contains("\nl5\n"),
        "owner submit incorrectly committed line 5: {committed}"
    );
    assert!(
        !committed.contains("l5_edit"),
        "slice should remain outside the owner submit: {committed}"
    );

    let worktree =
        fs::read_to_string(fixture.root().join("owner.txt")).expect("read owner.txt worktree");
    assert!(
        worktree.contains("l5_edit"),
        "slice edit should remain in the worktree: {worktree}"
    );

    fixture.cleanup().expect("clean up named-owner fixture");
}

#[test]
fn chunk_chunks_and_shelf_save_preserve_mixed_case_paths() {
    let cargo = "package\nname = \"a\"\nversion = \"0.1\"\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n";
    let guide = "title\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";
    let fixture = TestRepository::new(&[("rust/Cargo.toml", cargo), ("Docs/Guide.MD", guide)])
        .expect("create mixed-case fixture");

    fs::write(
        fixture.root().join("rust/Cargo.toml"),
        rewrite_lines(cargo, &[("2", "name = \"b\""), ("9", "line9_edit")]),
    )
    .expect("edit mixed-case Cargo.toml");

    let chunks_output = render_at(fixture.root(), ["chunks"]);
    let chunks_response = expect_success_json(&chunks_output, "list all chunks");
    let chunks = chunk_records(response_data(&chunks_response));
    assert_eq!(
        chunks.len(),
        2,
        "mixed-case Cargo.toml should expose 2 chunks: {chunks:?}"
    );
    assert!(
        chunks
            .iter()
            .all(|chunk| chunk["path"].as_str() == Some("rust/Cargo.toml")),
        "mixed-case chunk paths changed: {chunks:?}"
    );

    let chunk = render_at(
        fixture.root(),
        ["chunk", "-c", "cl1", "rust/Cargo.toml:2-2"],
    );
    expect_success_json(&chunk, "assign mixed-case Cargo.toml chunk");

    let cargo_chunks_output = render_at(fixture.root(), ["chunks", "rust/Cargo.toml"]);
    let cargo_chunks_response =
        expect_success_json(&cargo_chunks_output, "list mixed-case Cargo.toml chunks");
    let cargo_chunks = chunk_records(response_data(&cargo_chunks_response));
    assert_eq!(
        cargo_chunks.len(),
        2,
        "mixed-case Cargo.toml should expose 2 chunks: {cargo_chunks:?}"
    );
    assert_eq!(
        cargo_chunks[0]["cl"].as_str(),
        Some("cl1"),
        "first mixed-case chunk lost cl1: {cargo_chunks:?}"
    );
    assert_eq!(
        cargo_chunks[1]["cl"].as_str(),
        Some("default"),
        "second mixed-case chunk should remain default: {cargo_chunks:?}"
    );

    fs::write(
        fixture.root().join("Docs/Guide.MD"),
        rewrite_lines(guide, &[("2", "edited_guide")]),
    )
    .expect("edit mixed-case guide");

    let guide_assign = render_at(fixture.root(), ["assign", "-c", "mixed", "Docs/Guide.MD"]);
    expect_success_json(&guide_assign, "assign mixed-case guide");

    if cfg!(windows) {
        let pending_path = fixture
            .root()
            .join(".sd")
            .join("worktrees")
            .join("main")
            .join("pending.json");
        let mut pending: Value = serde_json::from_slice(
            &fs::read(&pending_path).expect("read pending.json for mixed-case rewrite"),
        )
        .expect("pending.json is valid JSON");
        assert!(
            rewrite_mixed_case_pending(&mut pending),
            "rewrite_mixed_case_pending must rewrite at least one pending.json entry"
        );
        fs::write(
            &pending_path,
            serde_json::to_vec_pretty(&pending).expect("serialize rewritten pending.json"),
        )
        .expect("rewrite mixed-case pending.json");
    }

    let shelf = render_at(fixture.root(), ["shelf", "save", "mixed"]);
    expect_success_json(&shelf, "save mixed-case shelf");

    fixture.cleanup().expect("clean up mixed-case fixture");
}
