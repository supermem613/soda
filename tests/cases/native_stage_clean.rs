use crate::disposable_fixture::{DisposableFixture, FileState};
use git2::{IndexEntry, Oid, Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::{
    checkout_form::CheckoutFormError,
    git_engine::{GitRepository, GitRepositoryError},
};
use std::{collections::BTreeMap, fs, path::Path};

const TEXT: &str = "hello \u{e9}\n";
const FORMS: &[&str] = &[
    "plain",
    "crlf",
    "utf16le",
    "utf16be",
    "utf16bom",
    "oneshot",
    "process",
    "required_failure",
    "encoding_failure",
];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn input(form: &str) -> (String, Vec<u8>) {
    let attributes = match form {
        "crlf" => "text eol=crlf",
        "utf16le" | "encoding_failure" => "text eol=lf working-tree-encoding=UTF-16LE",
        "utf16be" => "text eol=lf working-tree-encoding=UTF-16BE",
        "utf16bom" => "text eol=lf working-tree-encoding=UTF-16",
        "oneshot" | "process" | "required_failure" => "filter=owned",
        _ => "-text",
    };
    let bytes = match form {
        "encoding_failure" => vec![0x61],
        "utf16le" | "utf16be" | "utf16bom" => {
            let mut bytes = if form == "utf16bom" {
                vec![0xfe, 0xff]
            } else {
                Vec::new()
            };
            for unit in TEXT.encode_utf16() {
                bytes.extend(if form == "utf16le" {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
            bytes
        }
        "crlf" => TEXT.replace('\n', "\r\n").into_bytes(),
        "oneshot" | "process" | "required_failure" => {
            [b"WORK:".as_slice(), TEXT.as_bytes()].concat()
        }
        _ => TEXT.as_bytes().to_vec(),
    };
    (format!("tracked.txt {attributes}\n"), bytes)
}

fn seed(fixture: &DisposableFixture, form: &str) -> (Oid, Oid) {
    let repository = Repository::open(&fixture.cwd).expect("SETUP repository");
    let mut parent = repository.head().unwrap().target().unwrap();
    let mut commits = Vec::new();
    for (bytes, time) in [
        (b"before \xc3\xa9\n".as_slice(), 1_700_000_010),
        (TEXT.as_bytes(), 1_700_000_011),
    ] {
        let parent_commit = repository.find_commit(parent).unwrap();
        let tree = parent_commit.tree().unwrap();
        let mut builder = repository.treebuilder(Some(&tree)).unwrap();
        for (path, bytes) in [
            ("tracked.txt", bytes),
            (".gitattributes", input(form).0.as_bytes()),
            ("protected.txt", b"protected canonical\n".as_slice()),
        ] {
            builder
                .insert(path, repository.blob(bytes).unwrap(), 0o100644)
                .unwrap();
        }
        let tree = repository.find_tree(builder.write().unwrap()).unwrap();
        let signature = Signature::new(
            "Marcus Markiewicz",
            "audit@example.invalid",
            &Time::new(time, 0),
        )
        .unwrap();
        parent = repository
            .commit(
                None,
                &signature,
                &signature,
                "SDK fixture",
                &tree,
                &[&parent_commit],
            )
            .unwrap();
        commits.push(parent);
    }
    let (start, target) = (commits[0], commits[1]);
    for (name, oid) in [("main", start), ("target", target)] {
        repository
            .reference(&format!("refs/heads/{name}"), oid, true, "fixture")
            .unwrap();
    }
    repository.set_head("refs/heads/main").unwrap();
    let tree = repository.find_commit(start).unwrap().tree().unwrap();
    let mut index = repository.index().unwrap();
    index.read_tree(&tree).unwrap();
    index.write().unwrap();
    let (attributes, bytes) = input(form);
    fs::write(fixture.cwd.join(".gitattributes"), attributes).unwrap();
    fs::write(fixture.cwd.join("tracked.txt"), bytes).unwrap();
    fs::write(fixture.cwd.join("protected.txt"), b"protected canonical\n").unwrap();
    fs::write(fixture.cwd.join("untracked.keep"), b"unrelated untracked\n").unwrap();
    if ["oneshot", "process", "required_failure"].contains(&form) {
        let filter = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs");
        let prefix = format!("node \"{}\"", filter.to_string_lossy().replace('\\', "/"));
        let mut config = repository.config().unwrap();
        config.set_bool("filter.owned.required", true).unwrap();
        if form == "process" {
            config
                .set_str("filter.owned.process", &format!("{prefix} process"))
                .unwrap();
        } else {
            for direction in ["clean", "smudge"] {
                let mode = if form == "required_failure" {
                    "fail"
                } else {
                    direction
                };
                config
                    .set_str(
                        &format!("filter.owned.{direction}"),
                        &format!("{prefix} {mode}"),
                    )
                    .unwrap();
            }
        }
    }
    (start, target)
}

fn projection(fixture: &DisposableFixture, start: Oid, target: Oid) -> Value {
    let repository = Repository::open(&fixture.cwd).unwrap();
    let label = |oid: Oid| {
        if oid == start {
            "start".to_owned()
        } else if oid == target {
            "target".to_owned()
        } else {
            oid.to_string()
        }
    };
    let head = repository.head().unwrap();
    let refs: BTreeMap<_, _> = repository
        .references()
        .unwrap()
        .map(|reference| {
            let reference = reference.unwrap();
            (
                reference.name().unwrap().to_owned(),
                label(reference.target().unwrap()),
            )
        })
        .collect();
    let entries: BTreeMap<_, _> = repository
        .index()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                String::from_utf8(entry.path).unwrap(),
                json!({
                    "hex": hex(repository.find_blob(entry.id).unwrap().content()),
                    "mode": entry.mode, "stage": (entry.flags >> 12) & 3,
                }),
            )
        })
        .collect();
    json!({
        "head": label(head.target().unwrap()), "attachment": head.name().unwrap(),
        "refs": refs, "index": entries,
        "trackedHex": hex(&fs::read(fixture.cwd.join("tracked.txt")).unwrap()),
    })
}

fn entry_state(entry: &IndexEntry) -> Value {
    json!({
        "ctime": [entry.ctime.seconds(), entry.ctime.nanoseconds()],
        "mtime": [entry.mtime.seconds(), entry.mtime.nanoseconds()],
        "dev": entry.dev, "ino": entry.ino, "mode": entry.mode,
        "uid": entry.uid, "gid": entry.gid, "size": entry.file_size,
        "id": entry.id.to_string(), "flags": entry.flags,
        "extended": entry.flags_extended, "path": entry.path,
    })
}

fn disk_entry(fixture: &DisposableFixture) -> IndexEntry {
    Repository::open(&fixture.cwd)
        .unwrap()
        .index()
        .unwrap()
        .get_path(Path::new("tracked.txt"), 0)
        .unwrap()
}

fn native_stage_entry(fixture: &DisposableFixture) -> IndexEntry {
    let path = fixture.cwd.join(".git").join("index");
    let original = fs::read(&path).unwrap();
    let repository = Repository::open(&fixture.cwd).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("tracked.txt")).unwrap();
    index.write().unwrap();
    let entry = disk_entry(fixture);
    fs::write(path, original).unwrap();
    entry
}

#[test]
fn stage_clean_forms_preserve_canonical_bytes_and_rollback() {
    for form in FORMS {
        let mut fixture = DisposableFixture::new(true);
        let initialization = fixture.run_native_at("init", &["init".into()], &fixture.cwd);
        assert!(initialization.success, "SETUP init: {initialization:?}");
        let (start, target) = seed(&fixture, form);
        let before = fixture.snapshot_origin();
        let state_before = projection(&fixture, start, target);
        let config = fs::read(fixture.cwd.join(".git").join("config")).unwrap();
        let repository = Repository::open(&fixture.cwd).unwrap();
        let prior = entry_state(&disk_entry(&fixture));
        let mut native_entry = native_stage_entry(&fixture);
        let sdk = GitRepository::discover(&fixture.cwd).unwrap();
        let result = sdk.stage_path("tracked.txt");
        let state = projection(&fixture, start, target);
        let after = fixture.snapshot_origin();
        assert_eq!(after.profile, before.profile, "PROTECTION profile {form}");
        assert_eq!(
            after.registry, before.registry,
            "PROTECTION registry {form}"
        );
        assert_eq!(
            after.worktree, before.worktree,
            "PROTECTION all worktree/metadata {form}"
        );
        assert_eq!(
            fs::read(fixture.cwd.join(".git").join("config")).unwrap(),
            config
        );
        for path in [".gitattributes", "protected.txt"] {
            assert_eq!(
                state["index"][path], state_before["index"][path],
                "PROTECTION index {path} ({form})"
            );
        }
        match *form {
            "required_failure" => {
                assert!(
                    matches!(
                        result.as_ref().err(),
                        Some(GitRepositoryError::CheckoutForm(CheckoutFormError::FilterFailed {
                            filter,
                            operation,
                            reason,
                        })) if filter == "owned"
                            && operation == "clean"
                            && reason == "exit 23: owned required filter failed"
                    ),
                    "expected required filter error, got: {result:?}"
                );
                assert_eq!(after.index, before.index, "failure preserves raw index");
                let rollback = sdk.stage_path("protected.txt").unwrap();
                assert_eq!(projection(&fixture, start, target), state_before);
                sdk.rollback_stage(rollback).unwrap();
            }
            "encoding_failure" => {
                assert!(
                    matches!(
                        result.as_ref().err(),
                        Some(GitRepositoryError::CheckoutForm(
                            CheckoutFormError::MalformedWorkingTreeEncoding { encoding, reason }
                        )) if encoding == "UTF-16LE"
                            && reason
                                == "The input was malformed and could not be decoded as 'UTF-16LE'"
                    ),
                    "expected malformed UTF-16LE error, got: {result:?}"
                );
                assert_eq!(after.index, before.index, "failure preserves raw index");
                let rollback = sdk.stage_path("protected.txt").unwrap();
                assert_eq!(projection(&fixture, start, target), state_before);
                sdk.rollback_stage(rollback).unwrap();
            }
            _ => {
                let rollback = result
                    .unwrap_or_else(|error| panic!("stage_path({form}) should succeed: {error}"));
                let staged = disk_entry(&fixture);
                assert_eq!(
                    repository.find_blob(staged.id).unwrap().content(),
                    TEXT.as_bytes(),
                    "canonical blob bytes for {form}"
                );
                native_entry.id = staged.id;
                assert_eq!(
                    entry_state(&staged),
                    entry_state(&native_entry),
                    "PROTECTION native mode/stat/flags ({form})"
                );
                sdk.rollback_stage(rollback).unwrap();
                assert_eq!(
                    projection(&fixture, start, target),
                    state_before,
                    "ROLLBACK projection ({form})"
                );
                assert_eq!(
                    entry_state(&disk_entry(&fixture)),
                    prior,
                    "ROLLBACK exact entry ({form})"
                );
            }
        }
        drop(sdk);
        drop(repository);
        fixture.cleanup().expect("CLEANUP owned fixture");
    }
}

#[test]
fn stage_clean_ident_combinations_match_git() {
    for form in [
        "crlf", "utf16le", "utf16be", "utf16bom", "oneshot", "process",
    ] {
        let mut fixture = DisposableFixture::new(true);
        assert!(
            fixture
                .run_native_at("init", &["init".into()], &fixture.cwd)
                .success
        );
        seed(&fixture, form);
        let attributes = match form {
            "utf16le" => "ident text eol=crlf working-tree-encoding=UTF-16LE",
            "utf16be" => "ident text eol=crlf working-tree-encoding=UTF-16BE",
            "utf16bom" => "ident text eol=crlf working-tree-encoding=UTF-16",
            "oneshot" | "process" => "ident text eol=crlf filter=owned",
            _ => "ident text eol=crlf",
        };
        fs::write(
            fixture.cwd.join(".gitattributes"),
            format!("tracked.txt {attributes}\n"),
        )
        .unwrap();
        let text = "$Id: 0123456789012345678901234567890123456789 $\r\nhello \u{e9}\r\n$Id$\r\n";
        let bytes = match form {
            "utf16le" | "utf16be" | "utf16bom" => {
                let mut bytes = if form == "utf16bom" {
                    vec![0xfe, 0xff]
                } else {
                    Vec::new()
                };
                for unit in text.encode_utf16() {
                    bytes.extend(if form == "utf16le" {
                        unit.to_le_bytes()
                    } else {
                        unit.to_be_bytes()
                    });
                }
                bytes
            }
            "oneshot" | "process" => [b"WORK:".as_slice(), text.as_bytes()].concat(),
            _ => text.as_bytes().to_vec(),
        };
        fs::write(fixture.cwd.join("tracked.txt"), &bytes).unwrap();
        let output = std::process::Command::new("git")
            .args(["hash-object", "-w", "--path=tracked.txt", "tracked.txt"])
            .current_dir(&fixture.cwd)
            .env("HOME", &fixture.home)
            .env("USERPROFILE", &fixture.home)
            .env("GIT_CONFIG_GLOBAL", fixture.home.join("empty.gitconfig"))
            .env("GIT_CONFIG_SYSTEM", fixture.home.join("empty.gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "IDENT Git oracle {form}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected = Oid::from_str(String::from_utf8(output.stdout).unwrap().trim()).unwrap();
        let repository = Repository::open(&fixture.cwd).unwrap();
        assert_eq!(
            repository.find_blob(expected).unwrap().content(),
            b"$Id$\nhello \xc3\xa9\n$Id$\n",
            "IDENT independent canonical bytes {form}"
        );
        let before = fixture.snapshot_origin();
        let prior = entry_state(&disk_entry(&fixture));
        let sdk = GitRepository::discover(&fixture.cwd).unwrap();
        let rollback = sdk.stage_path("tracked.txt").unwrap();
        let staged = disk_entry(&fixture);
        let actual = staged.id;
        sdk.rollback_stage(rollback).unwrap();
        assert_eq!(entry_state(&disk_entry(&fixture)), prior);
        assert_eq!(fixture.snapshot_origin().worktree, before.worktree);
        drop(sdk);
        drop(repository);
        fixture.cleanup().expect("CLEANUP ident stage");
        assert_eq!(actual, expected, "IDENT canonical stage {form}");
    }
}

#[test]
fn stage_clean_link_placeholder_and_conflict_controls() {
    let mut fixture = DisposableFixture::new(true);
    assert!(
        fixture
            .run_native_at("init", &["init".into()], &fixture.cwd)
            .success
    );
    seed(&fixture, "required_failure");
    let repository = Repository::open(&fixture.cwd).unwrap();
    repository
        .config()
        .unwrap()
        .set_bool("core.symlinks", false)
        .unwrap();
    fs::write(fixture.cwd.join("tracked.txt"), b"protected.txt").unwrap();
    let mut index = repository.index().unwrap();
    let mut entry = index.get_path(Path::new("tracked.txt"), 0).unwrap();
    entry.mode = 0o120000;
    entry.id = repository.blob(b"previous-target").unwrap();
    index.add(&entry).unwrap();
    index.write().unwrap();
    let native = native_stage_entry(&fixture);
    assert_eq!(native.mode, 0o120000, "SETUP native symlink placeholder");
    let sdk = GitRepository::discover(&fixture.cwd).unwrap();
    let rollback = sdk.stage_path("tracked.txt").unwrap();
    let staged = disk_entry(&fixture);
    assert_eq!(entry_state(&staged), entry_state(&native));
    assert_eq!(
        repository.find_blob(staged.id).unwrap().content(),
        b"protected.txt"
    );
    sdk.rollback_stage(rollback).unwrap();
    assert_eq!(entry_state(&disk_entry(&fixture)), entry_state(&entry));
    drop(sdk);
    index.remove_path(Path::new("tracked.txt")).unwrap();
    for stage in 1..=3 {
        entry.flags = (entry.flags & !0x3000) | (stage << 12);
        index.add(&entry).unwrap();
    }
    index.write().unwrap();
    let sdk = GitRepository::discover(&fixture.cwd).unwrap();
    let before = fixture.snapshot_origin();
    let error = match sdk.stage_path("tracked.txt") {
        Err(error) => error,
        Ok(_) => panic!("CONFLICT refusal"),
    };
    assert!(
        error
            .to_string()
            .contains("cannot stage a path with unresolved index conflicts"),
        "CONFLICT diagnostic: {error}"
    );
    let after = fixture.snapshot_origin();
    assert_eq!(after, before, "CONFLICT protected complete state");
    drop(sdk);
    drop(repository);
    fixture.cleanup().expect("CLEANUP link/conflict");
}

#[test]
fn stage_clean_symlink_retains_native_index_semantics() {
    let mut fixture = DisposableFixture::new(true);
    assert!(
        fixture
            .run_native_at("init", &["init".into()], &fixture.cwd)
            .success
    );
    seed(&fixture, "required_failure");
    fs::remove_file(fixture.cwd.join("tracked.txt")).unwrap();
    #[cfg(windows)]
    let created =
        std::os::windows::fs::symlink_file("protected.txt", fixture.cwd.join("tracked.txt"));
    #[cfg(unix)]
    let created = std::os::unix::fs::symlink("protected.txt", fixture.cwd.join("tracked.txt"));
    if let Err(error) = created {
        #[cfg(windows)]
        if error.raw_os_error() == Some(1314) {
            fixture.cleanup().expect("CLEANUP symlink limitation");
            return;
        }
        panic!("SETUP symlink: {error}");
    }
    let repository = Repository::open(&fixture.cwd).unwrap();
    repository
        .config()
        .unwrap()
        .set_bool("core.symlinks", true)
        .unwrap();
    let native = native_stage_entry(&fixture);
    let sdk = GitRepository::discover(&fixture.cwd).unwrap();
    let rollback = sdk.stage_path("tracked.txt").unwrap();
    let staged = repository
        .index()
        .unwrap()
        .get_path(Path::new("tracked.txt"), 0)
        .unwrap();
    assert_eq!(entry_state(&staged), entry_state(&native));
    assert_eq!(staged.mode, 0o120000);
    assert_eq!(
        repository.find_blob(staged.id).unwrap().content(),
        b"protected.txt"
    );
    sdk.rollback_stage(rollback).unwrap();
    assert_eq!(
        fs::read(fixture.cwd.join("protected.txt")).unwrap(),
        b"protected canonical\n"
    );
    drop(sdk);
    drop(repository);
    fixture.cleanup().expect("CLEANUP symlink");
}

#[test]
fn stage_clean_driver_mutation_keeps_a_detectable_worktree_change() {
    let mut fixture = DisposableFixture::new(true);
    assert!(
        fixture
            .run_native_at("init", &["init".into()], &fixture.cwd)
            .success
    );
    let (start, target) = seed(&fixture, "oneshot");
    let driver = fixture.home.join("mutating-clean.mjs");
    let log = fixture.home.join("mutating-clean.log");
    fs::write(
        &driver,
        format!(
            r#"import fs from 'node:fs';
const chunks = [];
for await (const chunk of process.stdin) chunks.push(chunk);
const input = Buffer.concat(chunks);
fs.appendFileSync({:?}, 'clean\n');
fs.writeFileSync('tracked.txt', 'WORK:changed by clean driver\n');
process.stdout.write(input.subarray(Buffer.byteLength('WORK:')));
"#,
            log.to_string_lossy().replace('\\', "/"),
        ),
    )
    .unwrap();
    let repository = Repository::open(&fixture.cwd).unwrap();
    repository
        .config()
        .unwrap()
        .set_str(
            "filter.owned.clean",
            &format!("node \"{}\"", driver.to_string_lossy().replace('\\', "/")),
        )
        .unwrap();
    drop(repository);
    let before = fixture.snapshot_origin();
    let state_before = projection(&fixture, start, target);
    let config = fs::read(fixture.cwd.join(".git").join("config")).unwrap();
    GitRepository::discover(&fixture.cwd)
        .unwrap()
        .stage_path("tracked.txt")
        .unwrap();
    let repository = Repository::open(&fixture.cwd).unwrap();
    let after = fixture.snapshot_origin();
    let state = projection(&fixture, start, target);
    assert_eq!(after.profile, before.profile, "MUTATION protected profile");
    assert_eq!(
        after.registry, before.registry,
        "MUTATION protected registry"
    );
    let unrelated = |files: &BTreeMap<String, FileState>| {
        files
            .iter()
            .filter(|(path, _)| path.as_str() != "tracked.txt")
            .map(|(path, value)| (path.clone(), value.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(
        unrelated(&after.worktree),
        unrelated(&before.worktree),
        "MUTATION unrelated worktree/metadata"
    );
    assert_eq!(
        fs::read(fixture.cwd.join(".git").join("config")).unwrap(),
        config
    );
    for field in ["head", "attachment", "refs"] {
        assert_eq!(
            state[field], state_before[field],
            "MUTATION protected {field}"
        );
    }
    for path in [".gitattributes", "protected.txt"] {
        assert_eq!(
            state["index"][path], state_before["index"][path],
            "MUTATION protected index {path}"
        );
    }
    let entry = disk_entry(&fixture);
    let staged = repository.find_blob(entry.id).unwrap().content().to_vec();
    let modified = repository
        .status_file(Path::new("tracked.txt"))
        .unwrap()
        .contains(git2::Status::WT_MODIFIED);
    assert_eq!(staged, TEXT.as_bytes(), "SNAPSHOT original canonical input");
    assert_eq!(
        fs::read(fixture.cwd.join("tracked.txt")).unwrap(),
        b"WORK:changed by clean driver\n"
    );
    assert_eq!(entry.mode, 0o100644);
    assert_eq!(
        fs::read_to_string(&log).unwrap().lines().count(),
        1,
        "DRIVER clean exactly once"
    );
    assert!(
        modified,
        "staged input must not have newer worktree stat after driver mutates worktree"
    );
    drop(repository);
    fixture.cleanup().expect("CLEANUP mutating driver");
}
