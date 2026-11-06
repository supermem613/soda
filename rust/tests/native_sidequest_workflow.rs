use std::fs;
use std::path::{Path, PathBuf};

use git2::{IndexAddOption, Oid, Repository, RepositoryInitOptions, Signature};
use serde_json::Value;
use soda_rs::{render_at, sidequest_start, workspace_init};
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
