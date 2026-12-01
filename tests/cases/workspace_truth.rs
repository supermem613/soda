use git2::{IndexAddOption, Oid, Repository, RepositoryInitOptions, Signature};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use uuid::Uuid;

const MAIN_BASE: &[u8] = b"a\nb\nc\n";
const DELETED_BASE: &[u8] = b"tracked deletion baseline\n";

struct Workspace {
    root: PathBuf,
    fixture_root: PathBuf,
    home: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let fixture_root =
            std::env::temp_dir().join(format!("soda-workspace-truth-{}", Uuid::new_v4()));
        let root = fixture_root.join("repo");
        let home = fixture_root.join("home");
        fs::create_dir_all(&root).expect("create fixture repository root");
        fs::create_dir_all(&home).expect("create isolated fixture home");
        fs::write(home.join("empty.gitconfig"), "").expect("write isolated Git config");

        let repository =
            Repository::init_opts(&root, RepositoryInitOptions::new().initial_head("main"))
                .expect("initialize fixture repository");
        repository
            .config()
            .expect("open fixture Git config")
            .set_bool("core.autocrlf", false)
            .expect("disable fixture line-ending conversion");
        fs::create_dir_all(root.join("src")).expect("create fixture source directory");
        fs::write(root.join("src/main.rs"), MAIN_BASE).expect("write tracked fixture file");
        fs::write(root.join("tracked-delete.txt"), DELETED_BASE)
            .expect("write tracked deletion fixture");
        let mut index = repository.index().expect("open fixture index");
        index
            .add_all(["*"], IndexAddOption::DEFAULT, None)
            .expect("stage fixture baseline");
        index.write().expect("persist fixture index");
        let tree = repository
            .find_tree(index.write_tree().expect("write fixture tree"))
            .expect("read fixture tree");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").expect("fixture signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "fixture baseline",
                &tree,
                &[],
            )
            .expect("commit fixture baseline");
        drop(tree);
        drop(index);
        drop(repository);

        let fixture = Self {
            root,
            fixture_root: fs::canonicalize(fixture_root).expect("resolve fixture root"),
            home,
        };
        fixture.adopt();
        fixture
    }

    fn run_sd(&self, args: &[&str]) -> Output {
        crate::support::native_cli::run_in_process_output(&self.root, &self.home, args)
    }

    fn ok(&self, args: &[&str]) -> Value {
        let output = self.run_sd(args);
        let result: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "parse fixture CLI JSON: {error}\nstdout={}\nstderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        assert!(
            output.status.success(),
            "CLI command must succeed: {result}\nstderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(result["ok"], true, "CLI must report success: {result}");
        result
    }

    fn adopt(&self) {
        self.ok(&["init"]);
        let meta_path = self.root.join(".sd").join("meta.json");
        let mut meta: Value =
            serde_json::from_slice(&fs::read(&meta_path).expect("read fixture metadata"))
                .expect("parse fixture metadata");
        meta["repoPath"] = json!(self.root);
        fs::write(
            meta_path,
            serde_json::to_vec(&meta).expect("serialize fixture metadata"),
        )
        .expect("write consistent fixture metadata");
        self.ok(&["change", "fixture-setup"]);
    }

    fn pending_path(&self) -> PathBuf {
        let status = self.ok(&["status"]);
        let identity = status["data"]["summary"]["worktree"]
            .as_str()
            .expect("status worktree identity");
        self.root
            .join(".sd")
            .join("worktrees")
            .join(identity)
            .join("pending.json")
    }

    fn pending(&self) -> Value {
        serde_json::from_slice(&fs::read(self.pending_path()).expect("read pending sidecar"))
            .expect("parse pending sidecar")
    }

    fn commit_worktree(&self, deleted: &[&str], message: &str) -> Oid {
        let repository = Repository::open(&self.root).expect("open fixture repository");
        let mut index = repository.index().expect("open fixture index");
        index
            .add_all(["*"], IndexAddOption::DEFAULT, None)
            .expect("stage fixture worktree");
        for path in deleted {
            index
                .remove_path(Path::new(path))
                .expect("stage fixture deletion");
        }
        index.write().expect("persist fixture index");
        let tree = repository
            .find_tree(index.write_tree().expect("write fixture tree"))
            .expect("read fixture tree");
        let parent = repository
            .head()
            .expect("read fixture HEAD")
            .peel_to_commit()
            .expect("read fixture parent commit");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").expect("fixture signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                message,
                &tree,
                &[&parent],
            )
            .expect("commit fixture worktree")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.fixture_root) {
            eprintln!(
                "workspace truth fixture cleanup failed at {}: {error}",
                self.fixture_root.display()
            );
        }
    }
}

fn normalized_path(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_owned()
}

fn path_matches(actual: &str, expected: &str) -> bool {
    let actual = normalized_path(actual);
    actual == expected || actual.ends_with(&format!("/{expected}"))
}

fn value_has_path(value: &Value, expected: &str) -> bool {
    match value {
        Value::String(actual) => path_matches(actual, expected),
        Value::Array(values) => values.iter().any(|value| value_has_path(value, expected)),
        Value::Object(values) => values.values().any(|value| value_has_path(value, expected)),
        _ => false,
    }
}

fn normalize_action(action: &str) -> Option<&'static str> {
    match action.to_ascii_lowercase().as_str() {
        "add" | "added" => Some("add"),
        "edit" | "edited" | "modified" => Some("edit"),
        "delete" | "deleted" | "remove" | "removed" => Some("delete"),
        _ => None,
    }
}

fn collect_path_actions(value: &Value, found: &mut Vec<(String, String)>) {
    match value {
        Value::Array(values) => {
            for value in values {
                collect_path_actions(value, found);
            }
        }
        Value::Object(values) => {
            let path = ["path", "workspacePath", "workspace_path", "relativePath"]
                .iter()
                .find_map(|key| values.get(*key).and_then(Value::as_str));
            let action = ["action", "status", "changeType", "kind"]
                .iter()
                .find_map(|key| values.get(*key).and_then(Value::as_str))
                .and_then(normalize_action);
            if let (Some(path), Some(action)) = (path, action) {
                found.push((normalized_path(path), action.to_owned()));
            }
            for value in values.values() {
                collect_path_actions(value, found);
            }
        }
        _ => {}
    }
}

fn collect_opened(
    value: &Value,
    inherited_cl: Option<&str>,
    found: &mut Vec<(String, String, String)>,
) {
    match value {
        Value::Array(values) => {
            for value in values {
                collect_opened(value, inherited_cl, found);
            }
        }
        Value::Object(values) => {
            let current_cl = ["cl", "name", "changelist"]
                .iter()
                .find_map(|key| values.get(*key).and_then(Value::as_str))
                .or(inherited_cl);
            let path = ["path", "workspacePath", "workspace_path", "relativePath"]
                .iter()
                .find_map(|key| values.get(*key).and_then(Value::as_str));
            let action = values
                .get("action")
                .and_then(Value::as_str)
                .and_then(normalize_action);
            if let (Some(path), Some(action), Some(cl)) = (path, action, current_cl) {
                found.push((normalized_path(path), action.to_owned(), cl.to_owned()));
            }
            for value in values.values() {
                collect_opened(value, current_cl, found);
            }
        }
        _ => {}
    }
}

fn assert_path_actions(result: &Value, expected: &[(&str, &str)]) {
    let mut actual = Vec::new();
    collect_path_actions(result, &mut actual);
    actual.sort();
    actual.dedup();
    let mut projected = actual
        .iter()
        .map(|(path, action)| {
            let (expected_path, _) = expected
                .iter()
                .find(|(expected_path, _)| path_matches(path, expected_path))
                .unwrap_or_else(|| panic!("unexpected path/action {path}/{action}: {result}"));
            ((*expected_path).to_owned(), action.clone())
        })
        .collect::<Vec<_>>();
    let mut expected = expected
        .iter()
        .map(|(path, action)| ((*path).to_owned(), (*action).to_owned()))
        .collect::<Vec<_>>();
    projected.sort();
    expected.sort();
    assert_eq!(
        projected, expected,
        "exact path/action set must be reported: {result}"
    );
}

fn pending_records(workspace: &Workspace) -> Vec<(String, String, String)> {
    let pending = workspace.pending();
    let changelists = pending["changelists"]
        .as_object()
        .expect("pending changelists object");
    let mut records = Vec::new();
    for (cl, changelist) in changelists {
        let files = changelist["files"]
            .as_array()
            .unwrap_or_else(|| panic!("pending changelist files for {cl}: {pending}"));
        for file in files {
            let mut path_actions = Vec::new();
            collect_path_actions(file, &mut path_actions);
            records.extend(path_actions.into_iter().map(|(path, action)| {
                let path = Path::new(&path);
                let repository_path = if path.is_absolute() {
                    path.strip_prefix(&workspace.root).unwrap_or_else(|_| {
                        panic!("pending path outside repository: {}", path.display())
                    })
                } else {
                    path
                };
                let repository_path = repository_path.to_str().unwrap_or_else(|| {
                    panic!("pending path is not UTF-8: {}", repository_path.display())
                });
                (cl.clone(), normalized_path(repository_path), action)
            }));
        }
    }
    records.sort();
    records
}

fn assert_pending_records(workspace: &Workspace, expected: &[(&str, &str, &str)]) {
    let actual = pending_records(workspace);
    let mut expected = expected
        .iter()
        .map(|(cl, path, action)| ((*cl).to_owned(), (*path).to_owned(), (*action).to_owned()))
        .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(
        actual, expected,
        "exact pending owner/path/action records must match"
    );
}

fn reverted_record(result: &Value, path: &str, cl: &str, was: &str) {
    let record = result["data"]
        .as_array()
        .expect("revert records")
        .iter()
        .find(|record| {
            record["path"]
                .as_str()
                .is_some_and(|actual| path_matches(actual, path))
        })
        .unwrap_or_else(|| panic!("revert result must include {path}: {result}"));
    assert_eq!(record["action"], "reverted");
    assert_eq!(record["cl"], cl);
    assert_eq!(record["was"], was);
}

fn seed_live_changes(workspace: &Workspace) {
    fs::write(workspace.root.join("src/main.rs"), b"live edit\n").expect("write raw edit");
    fs::write(workspace.root.join("raw-add.txt"), b"raw addition\n").expect("write raw addition");
    fs::remove_file(workspace.root.join("tracked-delete.txt")).expect("remove raw deletion");
}

fn assert_zero_counts(value: &Value) {
    fn visit(value: &Value, found: &mut usize) {
        match value {
            Value::Array(values) => {
                for value in values {
                    visit(value, found);
                }
            }
            Value::Object(values) => {
                for (key, value) in values {
                    let key = key.to_ascii_lowercase();
                    if [
                        "add", "added", "edit", "edited", "modified", "delete", "deleted",
                    ]
                    .contains(&key.as_str())
                    {
                        if let Some(count) = value.as_i64() {
                            assert_eq!(count, 0, "live action count must be zero: {value}");
                            *found += 1;
                        }
                    }
                    visit(value, found);
                }
            }
            _ => {}
        }
    }
    let mut found = 0;
    visit(value, &mut found);
    assert!(found > 0, "status must expose action counts: {value}");
}

fn assert_has_nonempty_chunks(value: &Value) {
    let chunks = value["data"]
        .as_array()
        .unwrap_or_else(|| panic!("chunks data must be an array: {value}"));
    assert!(
        chunks.iter().any(|record| {
            record["path"]
                .as_str()
                .is_some_and(|path| path_matches(path, "src/main.rs"))
                && record["cl"] == "default"
                && [
                    "index",
                    "worktreeStart",
                    "worktreeLines",
                    "headStart",
                    "headLines",
                ]
                .iter()
                .all(|field| record.get(*field).is_some_and(Value::is_number))
        }),
        "chunks must include a default src/main.rs record with numeric range fields: {value}"
    );
}

#[test]
fn revert_restores_a_clean_workspace_with_tracked_files_and_additions() {
    let workspace = Workspace::new();
    let addition = b"pending addition bytes\n";
    let addition_path = workspace.root.join("raw-add.txt");
    fs::write(&addition_path, addition).expect("write addition");
    fs::write(
        workspace.root.join("src/main.rs"),
        b"changed tracked edit\n",
    )
    .expect("write tracked edit");
    fs::remove_file(workspace.root.join("tracked-delete.txt")).expect("delete tracked file");
    workspace.ok(&["opened"]);
    let before_pending = workspace.pending_path();
    let result = workspace.ok(&["revert", "."]);

    assert_eq!(workspace.ok(&["status"])["data"]["summary"]["clean"], true);
    assert_eq!(
        fs::read(workspace.root.join("src/main.rs")).expect("read restored tracked edit"),
        MAIN_BASE
    );
    assert_eq!(
        fs::read(workspace.root.join("tracked-delete.txt")).expect("read restored tracked delete"),
        DELETED_BASE
    );
    reverted_record(&result, "raw-add.txt", "default", "add");
    reverted_record(&result, "src/main.rs", "default", "edit");
    reverted_record(&result, "tracked-delete.txt", "default", "delete");
    let pending: Value =
        serde_json::from_slice(&fs::read(before_pending).expect("read canceled pending state"))
            .expect("parse canceled pending state");
    let mut canceled_records = Vec::new();
    let changelists = pending["changelists"]
        .as_object()
        .expect("canceled pending changelists object");
    for (cl, changelist) in changelists {
        let files = changelist["files"]
            .as_array()
            .unwrap_or_else(|| panic!("canceled pending changelist files for {cl}: {pending}"));
        for file in files {
            let mut path_actions = Vec::new();
            collect_path_actions(file, &mut path_actions);
            canceled_records.extend(
                path_actions
                    .into_iter()
                    .map(|(path, action)| (cl.clone(), path, action)),
            );
        }
    }
    canceled_records.sort();
    assert_eq!(
        canceled_records,
        Vec::<(String, String, String)>::new(),
        "reverted ownership must be canceled in the stored pending state: {pending}"
    );
}

#[test]
fn reverting_explicit_text_and_binary_additions_leaves_a_clean_workspace() {
    let explicit = Workspace::new();
    let bytes = b"explicit addition bytes\n";
    fs::write(explicit.root.join("explicit.txt"), bytes).expect("write explicit addition");
    explicit.ok(&["opened"]);
    let result = explicit.ok(&["revert", "explicit.txt"]);
    assert_eq!(explicit.ok(&["status"])["data"]["summary"]["clean"], true);
    reverted_record(&result, "explicit.txt", "default", "add");

    let binary = Workspace::new();
    let binary_bytes = [0, 255, 1, 128, 0, 42];
    fs::write(binary.root.join("blob.bin"), binary_bytes).expect("write binary addition");
    binary.ok(&["opened"]);
    let result = binary.ok(&["revert", "blob.bin"]);
    assert_eq!(binary.ok(&["status"])["data"]["summary"]["clean"], true);
    reverted_record(&result, "blob.bin", "default", "add");
}

#[test]
fn named_revert_preserves_other_ownership_and_undo_restores_addition_bytes() {
    let workspace = Workspace::new();
    workspace.ok(&["change", "selected"]);
    workspace.ok(&["change", "other"]);
    let selected = b"selected addition bytes\n";
    let other = b"unrelated addition bytes\n";
    fs::write(workspace.root.join("selected.txt"), selected).expect("write selected addition");
    fs::write(workspace.root.join("other.txt"), other).expect("write other addition");
    workspace.ok(&["assign", "-c", "selected", "selected.txt"]);
    workspace.ok(&["assign", "-c", "other", "other.txt"]);

    let result = workspace.ok(&["revert", "-a", "-c", "selected"]);
    assert_eq!(
        fs::read(workspace.root.join("other.txt")).expect("read other addition"),
        other
    );
    reverted_record(&result, "selected.txt", "selected", "add");
    let opened = workspace.ok(&["opened"]);
    let mut records = Vec::new();
    collect_opened(&opened, None, &mut records);
    assert_eq!(
        records,
        vec![("other.txt".to_owned(), "add".to_owned(), "other".to_owned())]
    );
    assert_pending_records(&workspace, &[("other", "other.txt", "add")]);

    let undo_workspace = Workspace::new();
    let undo_bytes = b"undo must restore this addition\n";
    let path = undo_workspace.root.join("undo-add.txt");
    fs::write(&path, undo_bytes).expect("write undo addition");
    undo_workspace.ok(&["opened"]);
    let revert = undo_workspace.ok(&["revert", "undo-add.txt"]);
    reverted_record(&revert, "undo-add.txt", "default", "add");
    assert_eq!(
        undo_workspace.ok(&["status"])["data"]["summary"]["clean"],
        true
    );
    assert_pending_records(&undo_workspace, &[]);

    let undoable = undo_workspace.ok(&["journal", "undoable"]);
    let event_id = undoable["data"]["operations"][0]["eventId"]
        .as_str()
        .expect("public undo journal operation id")
        .to_owned();
    undo_workspace.ok(&["undo", &event_id]);
    assert_eq!(
        fs::read(&path).expect("read addition after undo"),
        undo_bytes
    );
    assert_pending_records(&undo_workspace, &[("default", "undo-add.txt", "add")]);

    let redoable = undo_workspace.ok(&["journal", "redoable"]);
    let redo_id = redoable["data"]["operations"][0]["eventId"]
        .as_str()
        .expect("public redo journal operation id")
        .to_owned();
    undo_workspace.ok(&["redo", &redo_id]);
    assert_eq!(
        undo_workspace.ok(&["status"])["data"]["summary"]["clean"],
        true
    );
    assert_pending_records(&undo_workspace, &[]);
}

#[test]
fn reverted_addition_leaves_clean_state_before_new_addition_is_discovered() {
    let workspace = Workspace::new();
    let bytes = b"new addition after revert\n";
    let path = workspace.root.join("retained.txt");
    fs::write(&path, bytes).expect("write retained addition");
    workspace.ok(&["opened"]);
    workspace.ok(&["revert", "retained.txt"]);
    assert_eq!(workspace.ok(&["status"])["data"]["summary"]["clean"], true);
    assert_pending_records(&workspace, &[]);

    fs::write(&path, bytes).expect("write new addition after revert");
    let opened = workspace.ok(&["opened"]);
    let mut records = Vec::new();
    collect_opened(&opened, None, &mut records);
    assert_eq!(
        records,
        vec![(
            "retained.txt".to_owned(),
            "add".to_owned(),
            "default".to_owned()
        )],
        "new addition after revert must be discovered as a default add: {opened}"
    );
    assert_eq!(
        fs::read(&path).expect("read rediscovered addition"),
        bytes,
        "rediscovery must preserve byte-identical addition contents"
    );
}

#[test]
fn status_uses_live_changes_instead_of_stale_pending_records() {
    let workspace = Workspace::new();
    seed_live_changes(&workspace);
    workspace.ok(&["opened"]);
    workspace.ok(&[
        "assign",
        "-c",
        "default",
        "raw-add.txt",
        "src/main.rs",
        "tracked-delete.txt",
    ]);
    assert_pending_records(
        &workspace,
        &[
            ("default", "raw-add.txt", "add"),
            ("default", "src/main.rs", "edit"),
            ("default", "tracked-delete.txt", "delete"),
        ],
    );
    let pending_path = workspace.pending_path();
    let pending_before = fs::read(&pending_path).expect("save persisted pending records");
    workspace.commit_worktree(&["tracked-delete.txt"], "commit live workspace state");
    let repository = Repository::open(&workspace.root).expect("open clean fixture repository");
    assert_eq!(
        repository
            .status_file(Path::new("src/main.rs"))
            .expect("check clean tracked edit"),
        git2::Status::CURRENT
    );
    assert_eq!(
        repository
            .status_file(Path::new("raw-add.txt"))
            .expect("check clean committed addition"),
        git2::Status::CURRENT
    );
    assert_eq!(
        repository
            .status_file(Path::new("tracked-delete.txt"))
            .expect_err("committed deletion has no worktree file")
            .code(),
        git2::ErrorCode::NotFound,
        "committed deletion should be absent from the worktree"
    );

    let status = workspace.ok(&["status"]);
    assert_eq!(
        status["data"]["summary"]["clean"], true,
        "status must reflect live clean state: {status}"
    );
    assert_zero_counts(&status);
    let pending_after_status = fs::read(&pending_path).expect("read pending after status");
    assert_eq!(
        pending_after_status, pending_before,
        "status must not rewrite the persisted pending sidecar"
    );

    let diff = workspace.ok(&["diff"]);
    let mut diff_actions = Vec::new();
    collect_path_actions(&diff, &mut diff_actions);
    assert_eq!(
        diff_actions,
        Vec::<(String, String)>::new(),
        "read-only meta-only diff must agree with the clean live workspace: {diff}"
    );
    let opened = workspace.ok(&["opened"]);
    let mut opened_files = Vec::new();
    collect_opened(&opened, None, &mut opened_files);
    assert_eq!(
        opened_files,
        Vec::<(String, String, String)>::new(),
        "opened must return empty file grouping for a live-clean workspace: {opened}"
    );
}

#[test]
fn raw_filesystem_changes_are_discovered_by_each_read_view_and_chunks() {
    for command in ["status", "opened", "diff"] {
        let workspace = Workspace::new();
        seed_live_changes(&workspace);
        let result = workspace.ok(&[command]);
        assert_path_actions(
            &result,
            &[
                ("raw-add.txt", "add"),
                ("src/main.rs", "edit"),
                ("tracked-delete.txt", "delete"),
            ],
        );
        if command == "opened" {
            let mut opened = Vec::new();
            collect_opened(&result, None, &mut opened);
            assert!(
                opened.iter().all(|(_, _, cl)| cl == "default"),
                "unassigned live changes must use the default changelist: {result}"
            );
        }
    }

    let workspace = Workspace::new();
    seed_live_changes(&workspace);
    let chunks = workspace.ok(&["chunks", "src/main.rs"]);
    assert_has_nonempty_chunks(&chunks);
    assert!(
        value_has_path(&chunks, "src/main.rs"),
        "raw edit chunks must identify their discovered path: {chunks}"
    );
}

#[test]
fn stale_addition_records_follow_live_edit_state_and_named_ownership() {
    for command in ["status", "opened", "diff"] {
        let workspace = Workspace::new();
        workspace.ok(&["change", "feature"]);
        fs::write(workspace.root.join("stale.txt"), b"committed add\n")
            .expect("write stale addition");
        workspace.ok(&["assign", "-c", "feature", "stale.txt"]);
        let repository = Repository::open(&workspace.root).expect("open stale-action repository");
        let mut index = repository.index().expect("open stale-action index");
        index
            .add_path(Path::new("stale.txt"))
            .expect("stage stale addition");
        index.write().expect("persist stale-action index");
        let tree = repository
            .find_tree(index.write_tree().expect("write stale-action tree"))
            .expect("read stale-action tree");
        let parent = repository
            .head()
            .expect("read stale-action HEAD")
            .peel_to_commit()
            .expect("read stale-action parent");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .expect("stale-action signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "commit previously opened addition",
                &tree,
                &[&parent],
            )
            .expect("commit stale addition");
        fs::write(workspace.root.join("stale.txt"), b"actual tracked edit\n")
            .expect("edit committed addition");

        let result = workspace.ok(&[command]);
        assert_path_actions(&result, &[("stale.txt", "edit")]);
        let mut actions = Vec::new();
        collect_path_actions(&result, &mut actions);
        actions.sort();
        actions.dedup();
        let projected = actions
            .iter()
            .map(|(path, action)| {
                (
                    if path_matches(path, "stale.txt") {
                        "stale.txt".to_owned()
                    } else {
                        path.clone()
                    },
                    action.clone(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            projected,
            vec![("stale.txt".to_owned(), "edit".to_owned())],
            "a committed path's live edit must not retain its stale add action: {result}"
        );
        if command == "opened" {
            let mut opened = Vec::new();
            collect_opened(&result, None, &mut opened);
            assert!(
                opened.iter().any(|(path, action, cl)| {
                    path_matches(path, "stale.txt") && action == "edit" && cl == "feature"
                }),
                "valid explicit named ownership must survive live action correction: {result}"
            );
        }
    }
}

#[test]
fn staged_index_only_work_remains_visible_with_its_diagnostic() {
    let workspace = Workspace::new();
    let path = workspace.root.join("src/main.rs");
    fs::write(&path, b"staged-only version\n").expect("write staged-only version");
    let repository = Repository::open(&workspace.root).expect("open staged-only repository");
    let mut index = repository.index().expect("open staged-only index");
    index
        .add_path(Path::new("src/main.rs"))
        .expect("stage index-only edit");
    index.write().expect("persist index-only edit");
    fs::write(&path, MAIN_BASE).expect("restore worktree to HEAD bytes");
    let index_path = repository.path().join("index");
    let index_before = fs::read(&index_path).expect("save staged index bytes");

    let output = workspace.run_sd(&["status"]);
    let json: Value = serde_json::from_slice(&output.stdout).expect("parse staged status JSON");
    assert!(
        output.status.success() && json["ok"] == true,
        "status must report index-only work: {json}"
    );
    let diagnostic = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
    .to_ascii_lowercase();
    assert!(
        diagnostic.contains("staged") && diagnostic.contains("src/main.rs"),
        "index-only work must remain visible with its staged diagnostic: {diagnostic}"
    );
    assert_eq!(
        fs::read(index_path).expect("read staged index after status"),
        index_before,
        "live-state filtering must not erase real index-only work"
    );
}

#[test]
fn automatic_owners_are_live_until_explicit_same_owner_assign() {
    let workspace = Workspace::new();
    let pending_path = workspace.pending_path();
    let state_path = pending_path.with_file_name("state.json");
    seed_live_changes(&workspace);

    let pending_before = fs::read(&pending_path).expect("snapshot pending sidecar");
    let state_before = fs::read(&state_path).expect("snapshot state sidecar");
    let repository = Repository::open(&workspace.root).expect("open ownership fixture");
    let git_dir = repository.path().to_path_buf();
    let head = repository.head().expect("read fixture HEAD");
    let head_ref = head.name().expect("fixture HEAD ref name").to_owned();
    let commit = head.peel_to_commit().expect("read fixture HEAD commit");
    let tracked_rev = |path: &str| {
        commit
            .tree()
            .expect("read fixture HEAD tree")
            .get_path(Path::new(path))
            .expect("find tracked fixture blob")
            .id()
            .to_string()
    };
    let edited_rev = tracked_rev("src/main.rs");
    let deleted_rev = tracked_rev("tracked-delete.txt");
    let protected_paths = [
        git_dir.join("HEAD"),
        git_dir.join(head_ref),
        git_dir.join("index"),
        git_dir.join("config"),
        workspace.root.join("raw-add.txt"),
        workspace.root.join("src/main.rs"),
    ];
    let snapshot = |paths: &[PathBuf]| {
        paths
            .iter()
            .map(|path| fs::read(path).expect("snapshot immutable bytes"))
            .collect::<Vec<_>>()
    };
    let protected_before = snapshot(&protected_paths);
    let expected_actions = [
        ("raw-add.txt", "add"),
        ("src/main.rs", "edit"),
        ("tracked-delete.txt", "delete"),
    ];
    let assert_views = || {
        let status = workspace.ok(&["status"]);
        assert_path_actions(&status, &expected_actions);
        let files = status["data"]["files"]
            .as_array()
            .expect("status file records");
        assert_eq!(files.len(), 3);
        assert!(files.iter().all(|file| file["cl"] == "default"));
        let opened = workspace.ok(&["opened", "-a"]);
        assert!(opened["data"]["changelists"].is_array());
        assert_path_actions(&opened, &expected_actions);
        let mut records = Vec::new();
        collect_opened(&opened, None, &mut records);
        records.sort();
        let expected = [
            ("raw-add.txt", "add", "default"),
            ("src/main.rs", "edit", "default"),
            ("tracked-delete.txt", "delete", "default"),
        ]
        .map(|(path, action, cl)| (path.to_owned(), action.to_owned(), cl.to_owned()));
        assert_eq!(records, expected);
    };

    assert_views();
    assert_eq!(
        fs::read(&pending_path).expect("read pending after public views"),
        pending_before
    );
    assert_eq!(
        fs::read(&state_path).expect("read state after public views"),
        state_before
    );
    assert_eq!(snapshot(&protected_paths), protected_before);

    let args = if cfg!(windows) {
        ["RAW-ADD.TXT", "SRC/MAIN.RS", "TRACKED-DELETE.TXT"]
    } else {
        ["raw-add.txt", "src/main.rs", "tracked-delete.txt"]
    };
    let assigned = workspace.ok(&["assign", "-c", "default", args[0], args[1], args[2]]);
    let mut rows = assigned["data"]
        .as_array()
        .expect("assignment result rows")
        .iter()
        .map(|row| {
            let path = normalized_path(row["path"].as_str().expect("assignment row path"));
            (
                if cfg!(windows) {
                    path.to_lowercase()
                } else {
                    path
                },
                row["action"]
                    .as_str()
                    .expect("assignment row action")
                    .to_owned(),
                row["cl"].as_str().expect("assignment row owner").to_owned(),
            )
        })
        .collect::<Vec<_>>();
    rows.sort();
    let expected_rows = [
        ("raw-add.txt", "already", "default"),
        ("src/main.rs", "already", "default"),
        ("tracked-delete.txt", "already", "default"),
    ]
    .map(|(path, action, cl)| (path.to_owned(), action.to_owned(), cl.to_owned()))
    .to_vec();
    assert_eq!(rows, expected_rows);

    let normalize_identity = |path: &str| {
        let path = Path::new(path);
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            workspace.root.join(path)
        };
        let path = normalized_path(path.to_string_lossy().as_ref());
        if cfg!(windows) {
            path.to_lowercase()
        } else {
            path
        }
    };
    let expected_saved = [
        ("raw-add.txt", "add", "0"),
        ("src/main.rs", "edit", edited_rev.as_str()),
        ("tracked-delete.txt", "delete", deleted_rev.as_str()),
    ];
    let pending_after_assign = fs::read(&pending_path).expect("read assigned pending sidecar");
    let pending: Value =
        serde_json::from_slice(&pending_after_assign).expect("parse assigned pending sidecar");
    let files = pending["changelists"]["default"]["files"]
        .as_array()
        .expect("saved default file records");
    assert_eq!(files.len(), 3);
    let mut saved = files
        .iter()
        .map(|file| {
            (
                normalize_identity(
                    file["workspacePath"]
                        .as_str()
                        .expect("saved workspace filesystem identity"),
                ),
                file["action"]
                    .as_str()
                    .expect("saved file action")
                    .to_owned(),
                file["haveRev"]
                    .as_str()
                    .expect("saved file revision")
                    .to_owned(),
            )
        })
        .collect::<Vec<_>>();
    saved.sort();
    let mut expected = expected_saved
        .iter()
        .map(|(path, action, revision)| {
            (
                normalize_identity(path),
                (*action).to_owned(),
                (*revision).to_owned(),
            )
        })
        .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(saved, expected);

    assert_eq!(snapshot(&protected_paths), protected_before);
    let state_after_assign = fs::read(&state_path).expect("snapshot assigned state sidecar");
    assert_views();
    assert_eq!(
        fs::read(&pending_path).expect("read pending after repeated views"),
        pending_after_assign
    );
    assert_eq!(
        fs::read(&state_path).expect("read state after repeated views"),
        state_after_assign
    );
    assert_eq!(snapshot(&protected_paths), protected_before);
}

#[test]
fn remove_selector_recursive_preview_from_subdirectory() {
    let workspace = Workspace::new();
    fs::create_dir_all(workspace.root.join("src/scratch"))
        .expect("create recursive selector directory");
    fs::create_dir_all(workspace.root.join("src/scratch-old"))
        .expect("create recursive selector sibling");
    fs::write(workspace.root.join(".gitignore"), "/src/scratch/*.local\n")
        .expect("write recursive selector ignore rule");
    fs::write(workspace.root.join("src/scratch/a.txt"), b"a\n")
        .expect("write recursive selector first file");
    fs::write(workspace.root.join("src/scratch/b.txt"), b"b\n")
        .expect("write recursive selector second file");
    fs::write(
        workspace.root.join("src/scratch-old/sibling.txt"),
        b"sibling\n",
    )
    .expect("write recursive selector sibling file");
    workspace.commit_worktree(&[], "commit recursive selector fixture");
    fs::write(
        workspace.root.join("src/scratch/untracked.local"),
        b"ignored\n",
    )
    .expect("write recursive selector ignored file");

    let (code, stdout, stderr) = crate::support::native_cli::run_in_process_cli(
        &workspace.root.join("src"),
        &workspace.home,
        ["remove", "-n", "scratch/...", "scratch/a.txt"],
    );
    let result: Value = serde_json::from_str(&stdout).unwrap_or_else(|error| {
        panic!("parse remove recursive preview JSON: {error}\nstdout={stdout}\nstderr={stderr}")
    });
    assert_eq!(
        code, 0,
        "remove recursive preview must succeed: {result}\nstdout={stdout}\nstderr={stderr}"
    );
    assert_eq!(result["ok"], true, "remove recursive preview: {result}");
    assert_eq!(
        result["data"]["files"],
        serde_json::json!(["src/scratch/a.txt", "src/scratch/b.txt"]),
        "remove recursive preview files: {result}"
    );
    assert_eq!(result["data"]["dryRun"], true);
}

#[test]
fn remove_selector_empty_operand_is_invalid() {
    let workspace = Workspace::new();
    let (code, stdout, stderr) = crate::support::native_cli::run_in_process_cli(
        &workspace.root,
        &workspace.home,
        ["remove", "-n", ""],
    );
    let result: Value = serde_json::from_str(&stdout).unwrap_or_else(|error| {
        panic!("parse remove empty operand JSON: {error}\nstdout={stdout}\nstderr={stderr}")
    });
    assert_eq!(
        result["error"], "soda: remove path must not be empty",
        "remove empty operand: {result}"
    );
    assert_eq!(
        code,
        i32::from(soda_rs::INVALID_INPUT_EXIT_CODE),
        "remove empty operand exit code: {result}"
    );
    assert_eq!(result["ok"], false, "remove empty operand: {result}");
    assert_eq!(
        result["command"], "remove",
        "remove empty operand: {result}"
    );
}
