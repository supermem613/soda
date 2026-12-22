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
    pending: Vec<u8>,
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
        pending: fs::read(pending_path).expect("read pending and chunk assignments"),
        files: inventory(root),
    }
}

struct Fixture {
    root: PathBuf,
    origin: PathBuf,
    child: PathBuf,
    output: PathBuf,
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
