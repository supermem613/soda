use std::fs;
use std::path::{Path, PathBuf};

use git2::{IndexAddOption, Oid, Repository, RepositoryInitOptions, Signature};
use serde_json::Value;
use soda_rs::{render_at, sidequest_fold, sidequest_start, workspace_init};
use uuid::Uuid;

const NAME: &str = "root-cause-protobufjs-policy";
const FILES: [(&str, &[u8]); 3] = [
    ("pnpm-workspace.yaml", b"reviewed lifecycle policy\n"),
    (
        "docs/architecture/08-build-and-release.md",
        b"reviewed lifecycle documentation\n",
    ),
    (
        "scripts/pnpm-build-policy.test.mjs",
        b"reviewed policy test\n",
    ),
];

struct Fixture {
    root: PathBuf,
    origin: PathBuf,
    home: PathBuf,
    child: PathBuf,
    base: Oid,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("soda-sidequest-workflow-{}", Uuid::new_v4()));
        let origin = root.join("origin");
        let home = root.join("home");
        let hooks = root.join("reviewed-hooks");
        fs::create_dir_all(&home).expect("create isolated home");
        fs::create_dir_all(&hooks).expect("create isolated prior hooks");
        let pre_commit = hooks.join("pre-commit");
        fs::write(&pre_commit, b"#!/bin/sh\nexit 0\n").expect("write successful prior guard hook");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&pre_commit, fs::Permissions::from_mode(0o755))
                .expect("make fixture guard executable");
        }
        fs::create_dir_all(origin.join("docs/architecture")).expect("create fixture directories");
        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = Repository::init_opts(&origin, &options).expect("initialize origin");
        {
            let mut config = repository.config().expect("open fixture configuration");
            config
                .set_str("user.name", "Soda Test")
                .expect("configure fixture author");
            config
                .set_str("user.email", "soda-test@example.invalid")
                .expect("configure fixture email");
            config
                .set_bool("core.autocrlf", false)
                .expect("configure deterministic fixture checkout");
            config
                .set_str(
                    "core.hooksPath",
                    hooks.to_str().expect("fixture hooks path"),
                )
                .expect("configure successful prior guard");
        }
        for (relative, _) in &FILES[..2] {
            fs::write(origin.join(relative), b"baseline\n").expect("write tracked baseline");
        }
        let base = {
            let mut index = repository.index().expect("open fixture index");
            index
                .add_all(["*"], IndexAddOption::DEFAULT, None)
                .expect("stage baseline");
            index.write().expect("persist the clean origin index");
            let tree_id = index.write_tree().expect("write baseline tree");
            let tree = repository.find_tree(tree_id).expect("read baseline tree");
            let signature = Signature::now("Soda Test", "soda-test@example.invalid")
                .expect("fixture signature");
            repository
                .commit(Some("HEAD"), &signature, &signature, "baseline", &tree, &[])
                .expect("commit baseline")
        };
        workspace_init::initialize(&origin, "sidequest-workflow").expect("adopt origin");
        let started = sidequest_start::run(
            &["start".into(), NAME.into(), "-s".into(), "off".into()],
            &origin,
            &home,
        )
        .expect("start public native sidequest with bootstrap disabled");
        assert_eq!(started[0]["stream"], NAME);
        assert_eq!(started[0]["bootstrapStatus"], "skipped");
        let child = PathBuf::from(started[0]["path"].as_str().expect("created child path"));
        // The recorded incident passes its guard hook before submit refuses.
        // Keep that premise separate from linked-worktree hook admission.
        Repository::open(&child)
            .expect("open child hook configuration")
            .config()
            .expect("read child hook configuration")
            .set_str(
                "core.hooksPath",
                hooks.to_str().expect("fixture hooks path"),
            )
            .expect("configure the incident's successful guard premise");
        fs::create_dir_all(child.join("scripts")).expect("create added-file directory");
        for (relative, bytes) in FILES {
            fs::write(child.join(relative), bytes).expect("write reviewed pending content");
        }
        Self {
            root,
            origin,
            home,
            child,
            base,
        }
    }

    fn status(&self) -> Value {
        successful(&self.child, &["status"])
    }

    fn assert_pending_content(&self) {
        for (relative, bytes) in FILES {
            assert_eq!(
                fs::read(self.child.join(relative)).expect("read pending file"),
                bytes,
                "preserve pending bytes for {relative}"
            );
        }
        let status = self.status();
        let files = status["data"]["files"]
            .as_array()
            .expect("pending file rows");
        assert_eq!(files.len(), FILES.len());
        for (relative, _) in FILES {
            let row = files
                .iter()
                .find(|row| row["path"] == relative)
                .expect("retain each pending path");
            assert_eq!(row["cl"], "default");
        }
        self.assert_origin();
    }

    fn assert_origin(&self) {
        let repository = Repository::open(&self.origin).expect("open origin");
        assert_eq!(
            repository.head().expect("origin HEAD").target(),
            Some(self.base)
        );
        assert_eq!(
            repository
                .head()
                .expect("origin attachment")
                .name()
                .expect("origin reference name"),
            "refs/heads/main"
        );
        for (relative, _) in &FILES[..2] {
            assert_eq!(
                fs::read(self.origin.join(relative)).expect("read origin baseline"),
                b"baseline\n"
            );
        }
        assert_eq!(
            successful(&self.origin, &["status"])["data"]["summary"]["clean"],
            true
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.root) {
            eprintln!(
                "fixture cleanup failed for {}: {error}",
                self.root.display()
            );
        }
    }
}

fn successful(root: &Path, args: &[&str]) -> Value {
    let output = render_at(root, args.iter().copied());
    assert_eq!(
        output.exit_code, 0,
        "public native command {args:?}: {}{}",
        output.stdout, output.stderr
    );
    serde_json::from_str(&output.stdout).expect("native command JSON")
}

#[test]
fn newly_started_sidequest_submits_all_pending_content_to_its_registered_stream() {
    let fixture = Fixture::new();
    fixture.assert_pending_content();
    let submitted = successful(
        &fixture.child,
        &["submit", "-c", "default", "-d", "reviewed policy"],
    );
    assert_submitted_content(&fixture, submitted);
}

#[test]
fn status_exposes_repo_sidequests_array() {
    let fixture = Fixture::new();
    let status = successful(&fixture.origin, &["status"]);
    let sidequests = status["data"]["sidequests"]
        .as_array()
        .expect("full status must include sidequests");
    assert!(sidequests.is_empty());
}

#[test]
fn refreshed_sidequest_submits_after_fast_forward_and_merge() {
    for (diverged, conflict) in [(false, false), (true, false), (true, true)] {
        let mut fixture = Fixture::new();
        successful(
            &fixture.child,
            &[
                "assign", "-c", "default", FILES[0].0, FILES[1].0, FILES[2].0,
            ],
        );
        let saved = successful(&fixture.child, &["shelf", "save", "default"]);
        let shelf_id = saved["data"][0]["id"].as_str().expect("recovery shelf");
        if diverged {
            let path = if conflict {
                "origin.txt"
            } else {
                "sidequest.txt"
            };
            fs::write(fixture.child.join(path), b"sidequest change\n")
                .expect("write sidequest commit");
            successful(
                &fixture.child,
                &["submit", "-d", "Commit sidequest content before refresh"],
            );
        }
        let origin_tip = {
            fs::write(fixture.origin.join("origin.txt"), b"origin change\n")
                .expect("write origin change");
            let repository = Repository::open(&fixture.origin).expect("open origin");
            let mut index = repository.index().expect("open origin index");
            index
                .add_path(Path::new("origin.txt"))
                .expect("stage origin change");
            index.write().expect("persist origin index");
            let tree_id = index.write_tree().expect("write origin tree");
            let tree = repository.find_tree(tree_id).expect("read origin tree");
            let parent = repository.find_commit(fixture.base).expect("origin parent");
            let signature =
                Signature::now("Soda Test", "soda-test@example.invalid").expect("signature");
            repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "Advance origin",
                    &tree,
                    &[&parent],
                )
                .expect("commit origin change")
        };
        sidequest_fold::run(
            &["refresh".into(), NAME.into()],
            Some(&fixture.child),
            &fixture.home,
        )
        .expect("refresh sidequest");
        if conflict {
            successful(&fixture.child, &["resolve", "origin.txt", "-i"]);
            // Select the fixture home without changing other test threads.
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_sd"))
                .arg("--home")
                .arg(&fixture.home)
                .args(["continue"])
                .current_dir(&fixture.child)
                .env("HOME", &fixture.home)
                .env("USERPROFILE", &fixture.home)
                .output()
                .expect("continue the fixture refresh");
            assert!(
                output.status.success(),
                "continue refresh: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        fixture.base = origin_tip;
        successful(&fixture.child, &["shelf", "restore", shelf_id, "-k"]);
        let submitted = successful(
            &fixture.child,
            &["submit", "-d", "Commit reviewed content after refresh"],
        );
        assert_submitted_content(&fixture, submitted);
    }
}

#[test]
fn up_to_date_refresh_recovers_legacy_tip_without_changing_pending_work() {
    let fixture = Fixture::new();
    let first = successful(&fixture.child, &["submit", "-d", "Commit initial content"]);
    let streams_path = fixture.origin.join(".sd").join("streams.json");
    let mut streams: Value =
        serde_json::from_slice(&fs::read(&streams_path).expect("stream state"))
            .expect("stream JSON");
    streams["streams"][NAME]["tip"] = Value::String(fixture.base.to_string());
    fs::write(
        &streams_path,
        serde_json::to_vec(&streams).expect("legacy state"),
    )
    .expect("restore legacy saved tip");
    fs::write(fixture.child.join("follow-up.txt"), b"pending follow-up\n")
        .expect("write pending follow-up");
    successful(
        &fixture.child,
        &["assign", "-c", "default", "follow-up.txt"],
    );
    let before = fixture.status();

    sidequest_fold::run(
        &["refresh".into(), NAME.into()],
        Some(&fixture.child),
        &fixture.home,
    )
    .expect("recover already-refreshed stream with pending work");

    assert_eq!(
        fs::read(fixture.child.join("follow-up.txt")).expect("pending follow-up"),
        b"pending follow-up\n"
    );
    assert_eq!(fixture.status()["data"]["files"], before["data"]["files"]);
    let streams: Value =
        serde_json::from_slice(&fs::read(&streams_path).expect("recovered stream state"))
            .expect("recovered stream JSON");
    assert_eq!(streams["streams"][NAME]["tip"], first["data"][0]["commit"]);
    let submitted = successful(&fixture.child, &["submit", "-d", "Commit follow-up"]);
    assert_submitted_content(&fixture, submitted);
}

#[test]
fn up_to_date_refresh_preserves_unrelated_metadata_and_mismatched_references() {
    for move_reference in [false, true] {
        let fixture = Fixture::new();
        let repository = Repository::open(&fixture.origin).expect("open origin");
        let tree = repository
            .find_commit(fixture.base)
            .expect("baseline commit")
            .tree()
            .expect("baseline tree");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").expect("signature");
        let unrelated = repository
            .commit(
                None,
                &signature,
                &signature,
                "Unrelated history",
                &tree,
                &[],
            )
            .expect("unrelated commit");
        let streams_path = fixture.origin.join(".sd").join("streams.json");
        let expected = if move_reference {
            repository
                .reference(
                    &format!("refs/sd/streams/{NAME}"),
                    unrelated,
                    true,
                    "fixture drift",
                )
                .expect("move stream reference");
            format!("sidequest HEAD does not match stream {NAME}")
        } else {
            let mut streams: Value =
                serde_json::from_slice(&fs::read(&streams_path).expect("stream state"))
                    .expect("stream JSON");
            streams["streams"][NAME]["tip"] = Value::String(unrelated.to_string());
            fs::write(
                &streams_path,
                serde_json::to_vec(&streams).expect("unrelated state"),
            )
            .expect("write unrelated saved tip");
            format!("stream {NAME} metadata tip is not an ancestor of its refreshed HEAD")
        };
        let before = fs::read(&streams_path).expect("saved stream state");

        let error = sidequest_fold::run(
            &["refresh".into(), NAME.into()],
            Some(&fixture.child),
            &fixture.home,
        )
        .expect_err("refuse inconsistent recovery");

        assert_eq!(error.to_string(), expected);
        assert_eq!(
            fs::read(&streams_path).expect("preserved stream state"),
            before
        );
        fixture.assert_pending_content();
    }
}

fn assert_submitted_content(fixture: &Fixture, submitted: Value) {
    let commit_id = Oid::from_str(
        submitted["data"][0]["commit"]
            .as_str()
            .expect("submitted commit"),
    )
    .expect("submitted object id");
    let repository = Repository::open(&fixture.child).expect("open child");
    let commit = repository
        .find_commit(commit_id)
        .expect("read submitted commit");
    let tree = commit.tree().expect("read submitted tree");
    for (relative, bytes) in FILES {
        let entry = tree.get_path(Path::new(relative)).expect("submitted file");
        let blob = repository.find_blob(entry.id()).expect("submitted blob");
        assert_eq!(blob.content(), bytes);
    }
    assert_eq!(
        repository
            .find_reference(&format!("refs/sd/streams/{NAME}"))
            .expect("registered stream reference")
            .target(),
        Some(commit_id)
    );
    assert_eq!(
        repository.head().expect("child HEAD").target(),
        Some(commit_id)
    );
    assert!(repository
        .head_detached()
        .expect("detached child representation"));
    assert_eq!(fixture.status()["data"]["summary"]["stream"], NAME);
    assert_eq!(fixture.status()["data"]["summary"]["clean"], true);
    fixture.assert_origin();
}

#[test]
fn shelf_round_trip_selects_sidequest_stream_and_preserves_the_submitted_content() {
    let fixture = Fixture::new();
    fixture.assert_pending_content();
    successful(
        &fixture.child,
        &[
            "assign", "-c", "default", FILES[0].0, FILES[1].0, FILES[2].0,
        ],
    );
    let saved = successful(&fixture.child, &["shelf", "save", "default"]);
    assert_eq!(saved["data"][0]["fileCount"], FILES.len());
    let shelf_id = saved["data"][0]["id"]
        .as_str()
        .expect("explicit recovery shelf id");
    assert_eq!(fixture.status()["data"]["summary"]["clean"], true);
    successful(&fixture.child, &["stream", "switch", NAME]);
    successful(&fixture.child, &["shelf", "restore", shelf_id, "-k"]);
    fixture.assert_pending_content();
    assert_eq!(fixture.status()["data"]["summary"]["stream"], NAME);
    assert_eq!(
        fixture.status()["data"]["summary"]["head"],
        fixture.base.to_string()
    );
    successful(&fixture.child, &["shelf", "show", shelf_id]);
    let submitted = successful(
        &fixture.child,
        &["submit", "-c", "default", "-d", "reviewed policy"],
    );
    assert_submitted_content(&fixture, submitted);
}

#[test]
fn selecting_same_tip_sidequest_stream_preserves_tracked_and_added_pending_content() {
    let fixture = Fixture::new();
    fixture.assert_pending_content();
    successful(&fixture.child, &["stream", "switch", NAME]);
    fixture.assert_pending_content();
    let status = fixture.status();
    assert_eq!(status["data"]["summary"]["stream"], NAME);
    assert_eq!(status["data"]["summary"]["head"], fixture.base.to_string());
    let repository = Repository::open(&fixture.child).expect("open child");
    assert!(repository.head_detached().expect("detached named stream"));
    assert_eq!(
        repository
            .find_reference(&format!("refs/sd/streams/{NAME}"))
            .expect("registered stream reference")
            .target(),
        Some(fixture.base)
    );
}
