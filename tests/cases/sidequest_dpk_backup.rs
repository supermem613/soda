use git2::{IndexAddOption, Oid, Repository, RepositoryInitOptions, Signature};
use serde_json::Value;
use soda_rs::dpk::{read_archive, DpkAction};
use soda_rs::{render_at, sidequest_start, workspace_init};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const NAME: &str = "backup-target";

fn success(root: &Path, args: &[String]) -> Value {
    let output = render_at(root, args.iter().map(String::as_str));
    let value: Value = serde_json::from_str(&output.stdout).expect("public JSON output");
    assert_eq!(output.exit_code, 0, "{args:?}: {value}");
    assert_eq!(value["ok"], true, "{args:?}: {value}");
    value
}

fn command(root: &Path, args: &[&str]) -> Value {
    success(
        root,
        &args.iter().map(|value| (*value).into()).collect::<Vec<_>>(),
    )
}

fn inventory(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn visit(root: &Path, directory: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(directory).expect("read fixture directory") {
            let entry = entry.expect("read fixture entry");
            if entry.file_name() == ".git" || entry.file_name() == ".sd" {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                visit(root, &path, files);
            } else {
                let relative = path
                    .strip_prefix(root)
                    .expect("fixture-relative path")
                    .to_str()
                    .expect("ASCII fixture path")
                    .replace('\\', "/");
                files.insert(relative, fs::read(path).expect("read fixture bytes"));
            }
        }
    }
    let mut files = BTreeMap::new();
    visit(root, root, &mut files);
    files
}

#[derive(Debug, Eq, PartialEq)]
struct Snapshot {
    head: Oid,
    refs: BTreeMap<String, String>,
    index: Vec<u8>,
    pending: Option<Vec<u8>>,
    files: BTreeMap<String, Vec<u8>>,
}

fn snapshot(root: &Path, pending_path: &Path) -> Snapshot {
    let repository = Repository::open(root).expect("open source snapshot");
    let refs = repository
        .references()
        .expect("read source refs")
        .map(|reference| {
            let reference = reference.expect("read source ref");
            (
                reference.name().expect("fixture ref name").to_owned(),
                reference
                    .target()
                    .map(|oid| oid.to_string())
                    .or_else(|| {
                        reference
                            .symbolic_target()
                            .expect("symbolic target")
                            .map(str::to_owned)
                    })
                    .expect("fixture ref target"),
            )
        })
        .collect();
    let head = repository
        .head()
        .expect("source HEAD")
        .target()
        .expect("source tip");
    Snapshot {
        head,
        refs,
        index: fs::read(repository.path().join("index")).expect("read raw source index"),
        pending: match fs::read(pending_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => panic!("read pending and chunk assignments: {error}"),
        },
        files: inventory(root),
    }
}

struct Fixture {
    root: PathBuf,
    origin: PathBuf,
    child: PathBuf,
    output: PathBuf,
    home: PathBuf,
    base: Oid,
    pending_path: PathBuf,
    baseline: BTreeMap<String, Vec<u8>>,
    expected: BTreeMap<String, Vec<u8>>,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("soda-sidequest-dpk-{}", Uuid::new_v4()));
        let origin = root.join("origin");
        let home = root.join("home");
        let hooks = root.join("user-hooks");
        let output = root.join("output");
        fs::create_dir_all(&origin).expect("create origin");
        fs::create_dir_all(&home).expect("create isolated home");
        fs::create_dir_all(&hooks).expect("create empty prior hooks");
        fs::create_dir_all(&output).expect("create external output directory");
        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = Repository::init_opts(&origin, &options).expect("initialize origin");
        {
            let mut config = repository.config().expect("fixture configuration");
            config
                .set_str("user.name", "Soda Test")
                .expect("fixture author");
            config
                .set_str("user.email", "soda-test@example.invalid")
                .expect("fixture email");
            config
                .set_bool("core.autocrlf", false)
                .expect("fixture EOL policy");
            config
                .set_str(
                    "core.hooksPath",
                    hooks.to_str().expect("fixture hooks path"),
                )
                .expect("fixture prior hooks");
        }
        let baseline: BTreeMap<String, Vec<u8>> = [
            (".gitignore", b".sd/\nignored/\n".as_slice()),
            ("edit.txt", b"base edit\n"),
            ("delete.txt", b"base delete\n"),
            ("resurrect.txt", b"base resurrect\n"),
            ("revert.txt", b"unchanged\n"),
            ("binary.bin", b"\0base\xff"),
        ]
        .into_iter()
        .map(|(path, bytes)| (path.to_owned(), bytes.to_vec()))
        .collect();
        for (path, bytes) in &baseline {
            fs::write(origin.join(path), bytes).expect("write baseline");
        }
        let base = {
            let mut index = repository.index().expect("fixture index");
            index
                .add_all(["*"], IndexAddOption::DEFAULT, None)
                .expect("stage baseline");
            index.write().expect("persist baseline index");
            let tree_id = index.write_tree().expect("baseline tree");
            let tree = repository.find_tree(tree_id).expect("read baseline tree");
            let signature = Signature::now("Soda Test", "soda-test@example.invalid")
                .expect("fixture signature");
            repository
                .commit(Some("HEAD"), &signature, &signature, "baseline", &tree, &[])
                .expect("baseline commit")
        };
        workspace_init::initialize(&origin, "fixture").expect("adopt origin");
        fs::write(
            origin.join(".sd").join("config.json"),
            serde_json::to_vec(
                &serde_json::json!({ "version": 1, "profileDir": home.join(".sd") }),
            )
            .expect("serialize isolated profile route"),
        )
        .expect("record isolated profile route");
        let started = sidequest_start::run(
            &["start".into(), NAME.into(), "-s".into(), "off".into()],
            &origin,
            &home,
        )
        .expect("start registered sidequest");
        let child = PathBuf::from(started[0]["path"].as_str().expect("child path"));
        for (path, bytes) in [
            ("submitted-add.txt", b"submitted add\n".as_slice()),
            ("edit.txt", b"submitted edit\n"),
            ("revert.txt", b"temporary edit\n"),
            ("binary.bin", b"\0submitted\xff"),
        ] {
            fs::write(child.join(path), bytes).expect("write submitted changes");
        }
        for path in ["delete.txt", "resurrect.txt"] {
            fs::remove_file(child.join(path)).expect("write submitted deletion");
        }
        command(
            &child,
            &[
                "assign",
                "-c",
                "default",
                "submitted-add.txt",
                "edit.txt",
                "revert.txt",
                "binary.bin",
                "delete.txt",
                "resurrect.txt",
            ],
        );
        command(
            &child,
            &["submit", "-c", "default", "-d", "submitted fixture"],
        );

        let mut expected = baseline.clone();
        expected.remove("delete.txt");
        expected.insert("edit.txt".into(), b"final raw edit\n".to_vec());
        expected.insert("binary.bin".into(), b"\0final raw\xff".to_vec());
        expected.insert("submitted-add.txt".into(), b"final pending add\n".to_vec());
        expected.insert(
            "resurrect.txt".into(),
            b"final pending resurrect\n".to_vec(),
        );
        for (path, bytes) in &expected {
            fs::write(child.join(path), bytes).expect("write final state");
        }
        command(&child, &["change", "first"]);
        command(&child, &["change", "second"]);
        command(&child, &["assign", "-c", "first", "submitted-add.txt"]);
        command(
            &child,
            &["assign", "-c", "second", "resurrect.txt", "revert.txt"],
        );
        for index in 0..103 {
            let path = format!("raw-{index:03}.txt");
            let bytes = format!("raw final {index}\n").into_bytes();
            fs::write(child.join(&path), &bytes).expect("write raw unassigned add");
            expected.insert(path, bytes);
        }
        fs::create_dir_all(child.join("ignored")).expect("create ignored directory");
        fs::write(child.join("ignored/kept.bin"), b"\0ignored").expect("write ignored bytes");
        let pending_path = workspace_init::cli_workspace(&child, "snapshot")
            .expect("open fixture workspace before snapshot")
            .store
            .pending_path();
        Self {
            root,
            origin,
            child,
            output,
            home,
            base,
            pending_path,
            baseline,
            expected,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).expect("clean isolated fixture");
    }
}

#[test]
fn branch_pack_restores_commits_and_all_working_changes_without_mutating_source() {
    let fixture = Fixture::new();
    let root = &fixture.origin;
    let restore = fixture.root.join("recipient");
    let recipient = git2::build::RepoBuilder::new()
        .with_checkout({
            let mut checkout = git2::build::CheckoutBuilder::new();
            checkout.disable_filters(true);
            checkout
        })
        .clone(root.to_str().expect("origin"), &restore)
        .expect("clone base");
    recipient
        .config()
        .expect("config")
        .set_bool("core.autocrlf", false)
        .expect("match source EOL policy");
    workspace_init::initialize(&restore, "recipient").expect("adopt recipient");
    assert_eq!(inventory(&restore), fixture.baseline);
    for (path, bytes) in [("edit.txt", "first\n"), ("committed.txt", "second\n")] {
        fs::write(root.join(path), bytes).expect("local edit");
        command(root, &["assign", "-c", "default", path]);
        command(root, &["submit", "-c", "default", "-d", path]);
    }
    fs::write(root.join("edit.txt"), "first\nworking\n").expect("working edit");
    fs::remove_file(root.join("delete.txt")).expect("working deletion");
    for (cl, path) in [("one", "edit.txt"), ("two", "delete.txt")] {
        command(root, &["change", cl]);
        command(root, &["assign", "-c", cl, path]);
    }
    fs::write(root.join("new.bin"), b"\0raw\xff").expect("untracked");
    let pending = workspace_init::cli_workspace(root, "snapshot")
        .expect("workspace")
        .store
        .pending_path();
    let before = snapshot(root, &pending);
    let output = fixture.output.join("work.dpk");
    let file = output.to_str().expect("archive");
    let packed = command(
        root,
        &["pack", "-u", "-r", &fixture.base.to_string(), "-o", file],
    );
    assert_eq!(packed["data"][0]["base"], fixture.base.to_string());
    assert_eq!(packed["data"][0]["head"], before.head.to_string());
    assert_eq!(snapshot(root, &pending), before);
    command(&restore, &["apply", file]);
    assert_eq!(inventory(&restore), before.files);
}

#[test]
fn public_sidequest_pack_restores_net_state_and_preserves_source() {
    let fixture = Fixture::new();
    let before = snapshot(&fixture.child, &fixture.pending_path);
    let archive_path = fixture.output.join("backup.dpk");
    let packed = success(
        &fixture.origin,
        &[
            "pack".into(),
            "-s".into(),
            NAME.into(),
            "-o".into(),
            archive_path.to_str().expect("archive path").into(),
        ],
    );
    assert_eq!(packed["data"][0]["fileCount"], 108);
    let archive = read_archive(&archive_path).expect("read sidequest backup");
    assert_eq!(archive.manifest.version, 7);
    assert_eq!(archive.manifest.records.len(), 108);
    assert_eq!(archive.manifest.provenance["sourceSidequest"], NAME);
    assert_eq!(
        archive.manifest.provenance["sourceBase"],
        fixture.base.to_string()
    );
    assert_eq!(
        archive.manifest.provenance["sourceHead"],
        before.head.to_string()
    );
    let expected_changes: BTreeMap<_, _> = fixture
        .expected
        .iter()
        .filter(|(path, bytes)| fixture.baseline.get(*path) != Some(*bytes))
        .map(|(path, bytes)| (path.clone(), Some(bytes.clone())))
        .chain(std::iter::once(("delete.txt".into(), None)))
        .collect();
    let actual_changes: BTreeMap<_, _> = archive
        .manifest
        .records
        .iter()
        .map(|record| {
            let path = record
                .depot_path
                .strip_prefix("//depot/")
                .expect("depot path");
            let expected_action = match (fixture.baseline.get(path), fixture.expected.get(path)) {
                (None, Some(_)) => DpkAction::Add,
                (Some(_), None) => DpkAction::Delete,
                (Some(_), Some(_)) => DpkAction::Edit,
                (None, None) => panic!("unexpected archive path"),
            };
            assert_eq!(record.action, expected_action, "{path}");
            if record.action == DpkAction::Edit {
                assert_eq!(record.orig.as_ref(), fixture.baseline.get(path), "{path}");
            }
            (path.to_owned(), record.changed.clone())
        })
        .collect();
    assert_eq!(actual_changes, expected_changes);
    assert_eq!(snapshot(&fixture.child, &fixture.pending_path), before);

    let restore_path = fixture.root.join("restore");
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.disable_filters(true);
    let restored_repo = git2::build::RepoBuilder::new()
        .with_checkout(checkout)
        .clone(fixture.origin.to_str().expect("origin path"), &restore_path)
        .expect("clone available base repository");
    restored_repo
        .config()
        .expect("restore config")
        .set_bool("core.autocrlf", false)
        .expect("restore checkout policy");
    let object = restored_repo
        .find_object(fixture.base, None)
        .expect("available base");
    restored_repo
        .checkout_tree(&object, Some(git2::build::CheckoutBuilder::new().force()))
        .expect("checkout correct base");
    restored_repo
        .set_head_detached(fixture.base)
        .expect("restore base HEAD");
    workspace_init::initialize(&restore_path, "restore").expect("adopt restore repository");
    assert_eq!(inventory(&restore_path), fixture.baseline);
    command(
        &restore_path,
        &["apply", archive_path.to_str().expect("archive path")],
    );
    assert_eq!(inventory(&restore_path), fixture.expected);
    assert_eq!(snapshot(&fixture.child, &fixture.pending_path), before);

    let current_path = fixture.output.join("current.dpk");
    success(
        &fixture.child,
        &[
            "pack".into(),
            "-s".into(),
            ".".into(),
            "-o".into(),
            current_path.to_str().expect("current archive path").into(),
        ],
    );
    let current = read_archive(&current_path).expect("read current sidequest archive");
    assert_eq!(current.manifest.records, archive.manifest.records);
    assert_eq!(snapshot(&fixture.child, &fixture.pending_path), before);
}

#[derive(Debug, Eq, PartialEq)]
struct PublicFileRow {
    action: String,
    diff: String,
    file_type: String,
    additions: u64,
    deletions: u64,
    old_path: String,
    new_path: String,
}

fn public_diff_rows(diff: &Value) -> BTreeMap<String, PublicFileRow> {
    diff["data"]
        .as_array()
        .expect("public diff envelope data")
        .iter()
        .filter(|record| record["kind"] == "file")
        .map(|record| {
            let path = record["path"]
                .as_str()
                .expect("public diff file path")
                .to_owned();
            (
                path,
                PublicFileRow {
                    action: record["action"]
                        .as_str()
                        .expect("public diff file action")
                        .to_owned(),
                    diff: record["diff"]
                        .as_str()
                        .expect("public diff text")
                        .to_owned(),
                    file_type: record["type"]
                        .as_str()
                        .expect("public diff file type")
                        .to_owned(),
                    additions: record["additions"].as_u64().expect("public diff additions"),
                    deletions: record["deletions"].as_u64().expect("public diff deletions"),
                    old_path: record["oldPath"]
                        .as_str()
                        .expect("public diff old path")
                        .to_owned(),
                    new_path: record["newPath"]
                        .as_str()
                        .expect("public diff new path")
                        .to_owned(),
                },
            )
        })
        .collect()
}

type Payload = BTreeMap<String, (DpkAction, Option<Vec<u8>>, Option<Vec<u8>>)>;

fn expected_payload(fixture: &Fixture) -> Payload {
    fixture
        .baseline
        .iter()
        .filter_map(|(path, old)| match fixture.expected.get(path) {
            Some(new) if old == new => None,
            Some(new) => Some((
                path.clone(),
                (DpkAction::Edit, Some(old.clone()), Some(new.clone())),
            )),
            None => Some((path.clone(), (DpkAction::Delete, Some(old.clone()), None))),
        })
        .chain(
            fixture
                .expected
                .iter()
                .filter(|(path, _)| !fixture.baseline.contains_key(*path))
                .map(|(path, new)| (path.clone(), (DpkAction::Add, None, Some(new.clone())))),
        )
        .collect()
}

fn archive_payload(archive: &soda_rs::dpk::DpkArchive) -> Payload {
    archive
        .manifest
        .records
        .iter()
        .map(|record| {
            let path = record
                .depot_path
                .strip_prefix("//depot/")
                .expect("depot path")
                .to_owned();
            (
                path,
                (
                    record.action.clone(),
                    record.orig.clone(),
                    record.changed.clone(),
                ),
            )
        })
        .collect()
}

fn assert_child_pending_payload(diff: &Value, expected: &Payload) {
    let actual = public_diff_rows(diff);
    assert!(
        actual.contains_key("raw-000.txt"),
        "missing child pending payload: raw-000.txt"
    );
    for (path, (action, _, _)) in expected {
        let row = actual
            .get(path)
            .unwrap_or_else(|| panic!("missing child pending payload: {path}"));
        assert_eq!(
            row.action,
            action.as_str(),
            "missing child pending payload: {path}"
        );
    }
}

fn assert_sidequest_diff_meta(
    diff: &Value,
    name: &str,
    base: Oid,
    child_tip: Oid,
    origin_ref: &str,
    origin_tip: Oid,
    stale: bool,
) {
    let data = diff["data"].as_array().expect("public diff envelope data");
    let meta = data
        .first()
        .and_then(Value::as_object)
        .expect("public diff meta");
    let sidequest = meta
        .get("sidequest")
        .and_then(Value::as_object)
        .expect("missing meta.sidequest");
    assert_eq!(sidequest["name"].as_str(), Some(name));
    assert_eq!(sidequest["base"].as_str(), Some(base.to_string().as_str()));
    assert_eq!(
        sidequest["childTip"].as_str(),
        Some(child_tip.to_string().as_str())
    );
    assert_eq!(sidequest["originRef"].as_str(), Some(origin_ref));
    assert_eq!(
        sidequest["originTip"].as_str(),
        Some(origin_tip.to_string().as_str())
    );
    assert_eq!(sidequest["stale"].as_bool(), Some(stale));
    assert_eq!(sidequest["readOnly"].as_bool(), Some(true));
}

fn fixture_origin_ref(fixture: &Fixture) -> String {
    let registry_path = fixture.home.join(".sd").join("sidequests.json");
    let registry: Value =
        serde_json::from_slice(&fs::read(registry_path).expect("read sidequest registry"))
            .expect("parse sidequest registry");
    registry["sidequests"][NAME]["originRef"]
        .as_str()
        .expect("sidequest originRef")
        .to_owned()
}

fn commit_origin(root: &Path, message: &str) -> Oid {
    let repository = Repository::open(root).expect("open origin for divergence commit");
    let mut index = repository.index().expect("origin divergence index");
    index
        .add_all(["*"], IndexAddOption::DEFAULT, None)
        .expect("stage origin divergence");
    index.write().expect("persist origin divergence index");
    let tree_id = index.write_tree().expect("origin divergence tree");
    let tree = repository
        .find_tree(tree_id)
        .expect("read origin divergence tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .expect("origin divergence signature");
    let parent = repository
        .head()
        .expect("origin divergence HEAD")
        .peel_to_commit()
        .expect("origin divergence parent");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &[&parent],
        )
        .expect("origin divergence commit")
}

#[test]
fn sidequest_payload_named_and_current_match_saved_pack() {
    let fixture = Fixture::new();
    let expected = expected_payload(&fixture);
    let origin_ref = fixture_origin_ref(&fixture);

    for (variant, diverged) in [("equal", false), ("diverged", true)] {
        let mut origin_tip = fixture.base;
        if diverged {
            fs::remove_file(fixture.origin.join("caller-dirty.txt")).expect("remove caller edit");
            fs::write(
                fixture.origin.join("origin-only.txt"),
                b"origin diverged committed payload",
            )
            .expect("write diverged origin payload");
            origin_tip = commit_origin(&fixture.origin, "diverge origin");
        }
        let origin_pending =
            workspace_init::cli_workspace(&fixture.origin, format!("{variant}-origin"))
                .expect("open origin workspace")
                .store
                .pending_path();
        fs::write(
            fixture.origin.join("caller-dirty.txt"),
            b"caller-local untracked payload",
        )
        .expect("write caller dirty file");
        let origin_before = snapshot(&fixture.origin, &origin_pending);
        let child_before = snapshot(&fixture.child, &fixture.pending_path);
        assert!(
            origin_before.files.contains_key("caller-dirty.txt"),
            "caller dirty isolation file missing"
        );

        let archive_path = fixture.output.join(format!("{variant}.dpk"));
        let packed = success(
            &fixture.origin,
            &[
                "pack".into(),
                "-s".into(),
                NAME.into(),
                "-o".into(),
                archive_path.to_str().expect("archive path").into(),
            ],
        );
        assert_eq!(packed["data"][0]["fileCount"], expected.len());
        let archive = read_archive(&archive_path).expect("read sidequest backup");
        assert_eq!(archive_payload(&archive), expected);

        let named = success(
            &fixture.origin,
            &[
                "diff".into(),
                "-s".into(),
                NAME.into(),
                "-v".into(),
                "full".into(),
            ],
        );
        let current = success(
            &fixture.child,
            &[
                "diff".into(),
                "-s".into(),
                ".".into(),
                "-v".into(),
                "full".into(),
            ],
        );
        let dpk = success(
            &fixture.origin,
            &[
                "diff".into(),
                "-v".into(),
                "full".into(),
                "-p".into(),
                archive_path.to_str().expect("archive path").into(),
            ],
        );

        assert_child_pending_payload(&named, &expected);
        assert_child_pending_payload(&current, &expected);
        assert_child_pending_payload(&dpk, &expected);

        let named_rows = public_diff_rows(&named);
        let current_rows = public_diff_rows(&current);
        let dpk_rows = public_diff_rows(&dpk);
        assert_eq!(
            named_rows, dpk_rows,
            "{variant}: named and saved-pack rows differ"
        );
        assert_eq!(
            current_rows, dpk_rows,
            "{variant}: current and saved-pack rows differ"
        );

        for rows in [&named_rows, &current_rows, &dpk_rows] {
            assert!(
                !rows.contains_key("caller-dirty.txt"),
                "{variant}: caller payload leaked"
            );
            assert!(
                !rows.contains_key("origin-only.txt"),
                "{variant}: origin payload leaked"
            );
            assert!(
                !rows.contains_key("ignored/kept.bin"),
                "{variant}: ignored payload leaked"
            );
            assert!(
                !rows.contains_key("revert.txt"),
                "{variant}: net reversion remained"
            );
        }

        for diff in [&named, &current] {
            assert_sidequest_diff_meta(
                diff,
                NAME,
                fixture.base,
                child_before.head,
                &origin_ref,
                origin_tip,
                diverged,
            );
        }
        assert_eq!(
            snapshot(&fixture.child, &fixture.pending_path),
            child_before
        );
        assert_eq!(snapshot(&fixture.origin, &origin_pending), origin_before);
    }
}

#[test]
fn sidequest_payload_viewers_switch_sources_without_switching_checkout() {
    use soda_rs::review_native_session::{NativeReviewSession, SourceIdentity};
    let fixture = Fixture::new();
    let before = snapshot(&fixture.child, &fixture.pending_path);
    let expected = expected_payload(&fixture);
    let label = format!("Sidequest: {NAME}");
    for (root, selector) in [(&fixture.origin, NAME), (&fixture.child, ".")] {
        let args = ["-s".to_owned(), selector.to_owned()];
        let text = soda_rs::review_tdiff::run(&args, root, None).expect("terminal preview");
        assert!(
            text.contains("raw-000.txt"),
            "terminal omitted untracked sidequest payload"
        );
        let mut session = NativeReviewSession::open_live(root, &args).expect("native preview");
        let state = session.snapshot();
        assert!(!session.supports_actions());
        assert_eq!(
            state.source_identity,
            SourceIdentity::Sidequest { name: NAME.into() }
        );
        assert_eq!(state.bound_history_oid, None);
        assert_eq!(state.files.len(), expected.len());
        for file in &state.files {
            let (action, old, new) = &expected[&file.path];
            assert_eq!(file.action, action.as_str());
            assert!(session.select_file(&file.path, Some(&file.cl)));
            let body = session
                .hydrate_selected(state.generation)
                .expect("hydrate")
                .expect("review image");
            if body["type"] == "text" {
                for (field, image) in [("oldContent", old), ("newContent", new)] {
                    assert_eq!(
                        body[field].as_str().expect("text image").as_bytes(),
                        image.as_deref().unwrap_or_default(),
                        "{} {field}",
                        file.path
                    );
                }
            }
        }
    }
    let mut session = NativeReviewSession::open_live(&fixture.origin, &[]).expect("Working");
    assert_eq!(
        session.snapshot().source_identity,
        SourceIdentity::WorkingSet
    );
    session.refresh_history_catalogue().expect("picker");
    assert_eq!(session.snapshot().sources[0].label, label);
    let working = session.snapshot().files;
    session
        .select_sidequest_source(NAME)
        .expect("select sidequest");
    assert_eq!(session.snapshot().files.len(), expected.len());
    assert!(session
        .inspect_file_actions()
        .expect_err("read-only")
        .to_string()
        .contains("read-only"));
    assert!(session
        .request_history_source(&format!("sidequest:{NAME}"))
        .is_err());
    session.refresh().expect("stay on sidequest");
    assert_eq!(
        session.snapshot().source_identity,
        SourceIdentity::Sidequest { name: NAME.into() }
    );
    session
        .restore_history_working_set()
        .expect("restore Working");
    assert_eq!(session.snapshot().files, working);
    assert!(session.supports_actions());
    assert_eq!(snapshot(&fixture.child, &fixture.pending_path), before);
}

#[test]
fn sidequest_payload_missing_and_ambiguous_sources_never_show_the_caller() {
    let fixture = Fixture::new();
    let registry_path = fixture.home.join(".sd").join("sidequests.json");
    let mut registry: Value =
        serde_json::from_slice(&fs::read(&registry_path).expect("registry")).expect("JSON");
    let mut duplicate = registry["sidequests"][NAME].clone();
    duplicate["name"] = "other".into();
    registry["sidequests"]["other"] = duplicate;
    fs::write(
        &registry_path,
        serde_json::to_vec(&registry).expect("registry"),
    )
    .expect("duplicate");
    let ambiguous = render_at(&fixture.child, ["diff", "-s", "."]);
    assert_eq!(ambiguous.exit_code, 1);
    assert!(
        ambiguous.stdout.contains("ambiguous"),
        "{}",
        ambiguous.stdout
    );
    registry["sidequests"]
        .as_object_mut()
        .expect("entries")
        .remove("other");
    registry["sidequests"][NAME]["path"] = fixture
        .root
        .join("missing")
        .to_string_lossy()
        .as_ref()
        .into();
    fs::write(
        &registry_path,
        serde_json::to_vec(&registry).expect("registry"),
    )
    .expect("missing path");
    let missing = render_at(&fixture.origin, ["diff", "-s", NAME]);
    assert_eq!(missing.exit_code, 1);
    assert!(missing.stdout.contains("missing"), "{}", missing.stdout);
}
